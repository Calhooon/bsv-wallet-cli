//! Refused payments' holds at the command line: `actions`' mark under a
//! held action, `actions --held` and their `--json` keys. Every line and
//! key appears only when a hold is open, so with none `actions` is as
//! before. The record is [`crate::refusal_hold`]'s; an open hold ends by
//! its proof, a competitor's checked proof or `bsv-wallet release-held`.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use serde_json::{json, Value};

use super::prepared::{age_seconds, age_words};
use crate::refusal_hold::release::{may_hold_now, who_may_hold, MayHold, Why};
use crate::refusal_hold::{OpenHold, Road};
use crate::retire_guard::{Keeper, Locked, MayBeMined};

/// An open hold with what is on record of it, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marked {
    /// The hold.
    pub hold: OpenHold,
    /// Why it stands, as the mark says it.
    pub why: String,
}

/// `holds`, each with what the wallet's record says of its payment.
///
/// # Errors
///
/// A failed read.
pub async fn on_record(storage: &StorageSqlx, holds: Vec<OpenHold>) -> Result<Vec<Marked>> {
    let mut marked = Vec::with_capacity(holds.len());
    for hold in holds {
        let waiting = may_hold_now(storage, &hold.txid, Some(&hold)).await?;
        let why = why(&hold, &waiting);
        marked.push(Marked { hold, why });
    }
    Ok(marked)
}

/// Why the hold stands: that its payment was beaten, or what the broadcasters
/// answered, `waiting` those that may still hold it; of road `upgrade`, whose
/// payment had failed before it was held, else the reason it was opened with. Refused is said only of a payment every one
/// of them refused.
fn why(hold: &OpenHold, waiting: &[MayHold]) -> String {
    let contended = waiting.iter().any(|one| one.why == Why::Contending);
    if hold.road == Road::Beaten.as_str() && hold.held_inputs == 0 {
        "another transaction beat it and is not SPEND_DEPTH blocks deep yet; it spent no coin of \
         this wallet, and what it made is not offered"
            .to_string()
    } else if hold.road == Road::Beaten.as_str() {
        "another transaction beat it and is not SPEND_DEPTH blocks deep yet".to_string()
    } else if contended {
        let said = who_may_hold(waiting, "it");
        format!("{said}; one of the two will be mined, and it may be this one")
    } else if waiting.iter().any(|one| one.why == Why::Took) {
        let said = who_may_hold(waiting, "it");
        format!(
            "{said}; its hold stays until its proof"
        )
    } else if hold.reason == crate::refusal_hold::CONTENDED_REASON
        || hold.road == Road::Upgrade.as_str()
    {
        hold.reason.clone()
    } else if waiting.is_empty() {
        "refused by every broadcaster that received it, and absent everywhere".to_string()
    } else {
        format!("not settled: {}", who_may_hold(waiting, "it"))
    }
}

/// A held action's line under its listing.
#[must_use]
pub fn mark(Marked { hold, why }: &Marked, now: i64) -> String {
    format!(
        "      held: {} sats in {} input(s) since {}: {why}; bsv-wallet release-held {}",
        hold.held_satoshis,
        hold.held_inputs,
        age_words(age_seconds(hold.opened_at, now)),
        hold.txid
    )
}

/// The total line, when a hold is open: `held: M payment(s), S sats`, `sats`
/// the open holds' sum with a coin two of them list counted once
/// ([`crate::store::refusal_hold::open_sum`]).
#[must_use]
pub fn total(holds: &[Marked], sats: u64) -> Option<String> {
    (!holds.is_empty()).then(|| format!("held: {} payment(s), {sats} sats", holds.len()))
}

/// A hold's `--json` object: `reason` the words recorded when it was opened,
/// `onRecord` the mark's.
fn object(Marked { hold, why }: &Marked, now: i64) -> Value {
    json!({
        "txid": hold.txid,
        "since": hold.opened_at,
        "ageSeconds": age_seconds(hold.opened_at, now),
        "road": hold.road,
        "reason": hold.reason,
        "onRecord": why,
        "heldInputs": hold.held_inputs,
        "heldSatoshis": hold.held_satoshis,
    })
}

/// `actions --json`'s two ADDED keys, only when a hold is open: `held` on
/// a held action's object and `heldTotal` beside `actions`.
pub fn add_to_listing(shown: &mut Value, holds: &[Marked], sats: u64, now: i64) {
    if holds.is_empty() {
        return;
    }
    if let Some(actions) = shown.get_mut("actions").and_then(Value::as_array_mut) {
        for h in holds {
            let found = actions
                .iter_mut()
                .find(|a| a["txid"].as_str() == Some(h.hold.txid.as_str()));
            if let Some(Value::Object(action)) = found {
                action.insert("held".to_string(), object(h, now));
            }
        }
    }
    if let Some(o) = shown.as_object_mut() {
        let total = json!({"payments": holds.len(), "heldSatoshis": sats});
        o.insert("heldTotal".to_string(), total);
    }
}

/// `actions --held`: every open hold from the oldest, then the total.
#[must_use]
pub fn list(holds: &[Marked], sats: u64, now: i64, json_output: bool) -> String {
    if json_output {
        let rows: Vec<Value> = holds.iter().map(|h| object(h, now)).collect();
        let total = json!({"payments": holds.len(), "heldSatoshis": sats});
        return json!({"held": rows, "heldTotal": total}).to_string();
    }
    let Some(total) = total(holds, sats) else {
        return "No refused payment is held.".to_string();
    };
    let mut lines: Vec<String> = holds
        .iter()
        .flat_map(|h| [format!("  {}", h.hold.txid), mark(h, now)])
        .collect();
    lines.push(total);
    lines.join("\n")
}

/// Why the coins of `locked` stay with it, in words, and what gives them back.
fn cause(locked: &Locked) -> String {
    let which = match locked.kept_by == locked.txid {
        true => "it".to_string(),
        false => locked.kept_by.clone(),
    };
    let own = locked.kept_by == locked.txid;
    if locked.keeper == Keeper::Mined {
        // What is built on a payment is mined after it.
        let mined = match own {
            true => "a proof of it is stored, so it is mined".to_string(),
            false => format!("{which}, built on it, is mined, so it is mined too"),
        };
        return format!("it failed here, but {mined}: its coins are spent and do not come back");
    }
    if locked.why.ends_on_its_own() {
        return ends_by_a_release(locked, &which);
    }
    let had = match locked.why {
        MayBeMined::Contended => "keeps it beside another that spends the same coin",
        _ => "took it",
    };
    let had = had.replacen("it", &which, 1);
    let ends = match (locked.keeper, own) {
        (Keeper::BeatenBefore, _) => format!(
            "{which} was beaten under an earlier version, and once a chain index calls one of \
             these coins unspent {which} is held, by a pass of the running wallet or by bsv-wallet \
             reconcile-broadcasts --execute; what the transaction that beat {which} did not take \
             comes back once that one is {DEEP}, or after bsv-wallet release-held {} --execute",
            locked.kept_by
        ),
        (_, true) if locked.inputs == 1 => format!(
            "if it is, this coin is spent; the coin comes back only once a transaction that takes \
             another input of it instead is {DEEP}"
        ),
        (_, true) => format!(
            "if it is, these coins are spent; if another transaction that takes one of its inputs \
             is mined instead, those it did not take come back once it is {DEEP}"
        ),
        (_, false) => format!(
            "its coins come back once a transaction that takes an input of {which} instead, and \
             none of them, is {DEEP}"
        ),
    };
    format!("it failed here, but a broadcaster {had}, so {which} may still be mined; {ends}")
}

/// How deep a transaction that beat another is before its end is one.
const DEEP: &str = "SPEND_DEPTH blocks deep";

/// The same where the payment that keeps them, `which`, waits for no word of the
/// network, and which act ends it.
fn ends_by_a_release(locked: &Locked, which: &str) -> String {
    let release = format!("bsv-wallet release-held {} --execute", locked.kept_by);
    if locked.why == MayBeMined::Held {
        format!("it failed here, and {which} is held; its coins come back after {release}")
    } else if locked.keeper != Keeper::Live {
        format!(
            "it failed here, and a broadcaster that was sent {which} did not answer that it keeps \
             nothing, so {which} may still be mined; once a chain index calls one of these coins \
             unspent {which} is held, by a pass of the running wallet or by bsv-wallet \
             reconcile-broadcasts --execute, and they come back after {release}"
        )
    } else {
        format!(
            "it failed here, but {which} is not settled and may still be mined; its coins come \
             back once {which} has failed"
        )
    }
}

/// What `actions --held` adds of the failed payments that lock coins with no hold
/// of their own (`locked`): nothing where there is none.
#[must_use]
pub fn add_locked(listing: String, locked: &[Locked], json_output: bool) -> String {
    if locked.is_empty() {
        return listing;
    }
    if json_output {
        let Ok(mut shown) = serde_json::from_str::<Value>(&listing) else {
            return listing;
        };
        let rows = locked.iter().map(|one| {
            json!({
                "txid": one.txid,
                "lockedInputs": one.inputs,
                "lockedSatoshis": one.satoshis,
                "keptBy": one.kept_by,
                "cause": cause(one),
            })
        });
        shown["lockedByFailed"] = rows.collect();
        return shown.to_string();
    }
    let mut lines = vec![listing];
    for one in locked {
        lines.push(format!("  {}", one.txid));
        lines.push(format!(
            "      not held: {} sats in {} input(s) locked: {}",
            one.satoshis,
            one.inputs,
            cause(one)
        ));
    }
    let sats: i64 = locked.iter().map(|one| one.satoshis).sum();
    lines.push(format!(
        "locked with no hold: {} payment(s), {sats} sats",
        locked.len()
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests;
