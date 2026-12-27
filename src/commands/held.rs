//! Refused payments' holds at the command line: `actions`' mark under a
//! held action, `actions --held` and their `--json` keys. Every line and
//! key appears only when a hold is open, so with none `actions` is as
//! before. The record is [`crate::refusal_hold`]'s; an open hold ends by
//! its proof, a competitor's checked proof or `bsv-wallet release-held`.

use serde_json::{json, Value};

use super::prepared::{age_seconds, age_words};
use crate::refusal_hold::{OpenHold, Road};

/// Why the hold stands, as the mark says it: the absence, or for a row of
/// road `upgrade` the upgrade pass's label, or that it was beaten, or that a
/// broadcaster contends it.
fn why(hold: &OpenHold) -> &str {
    if hold.road == Road::Beaten.as_str() && hold.held_inputs == 0 {
        "another transaction beat it and is not SPEND_DEPTH blocks deep yet; it spent no coin of \
         this wallet, and what it made is not offered"
    } else if hold.road == Road::Beaten.as_str() {
        "another transaction beat it and is not SPEND_DEPTH blocks deep yet"
    } else if hold.road == Road::Upgrade.as_str() {
        crate::refusal_hold::UPGRADE_REASON
    } else if hold.reason == crate::refusal_hold::CONTENDED_REASON {
        crate::refusal_hold::CONTENDED_REASON
    } else {
        "refused and absent everywhere"
    }
}

/// A held action's line under its listing.
#[must_use]
pub fn mark(hold: &OpenHold, now: i64) -> String {
    format!(
        "      held: {} sats in {} input(s) since {}: {}; bsv-wallet release-held {}",
        hold.held_satoshis,
        hold.held_inputs,
        age_words(age_seconds(hold.opened_at, now)),
        why(hold),
        hold.txid
    )
}

/// The total line, when a hold is open: `held: M payment(s), S sats`, `sats`
/// the open holds' sum with a coin two of them list counted once
/// ([`crate::store::refusal_hold::open_sum`]).
#[must_use]
pub fn total(holds: &[OpenHold], sats: u64) -> Option<String> {
    (!holds.is_empty()).then(|| format!("held: {} payment(s), {sats} sats", holds.len()))
}

/// A hold's `--json` object.
fn object(hold: &OpenHold, now: i64) -> Value {
    json!({
        "txid": hold.txid,
        "since": hold.opened_at,
        "ageSeconds": age_seconds(hold.opened_at, now),
        "road": hold.road,
        "reason": hold.reason,
        "heldInputs": hold.held_inputs,
        "heldSatoshis": hold.held_satoshis,
    })
}

/// `actions --json`'s two ADDED keys, only when a hold is open: `held` on
/// a held action's object and `heldTotal` beside `actions`.
pub fn add_to_listing(shown: &mut Value, holds: &[OpenHold], sats: u64, now: i64) {
    if holds.is_empty() {
        return;
    }
    if let Some(actions) = shown.get_mut("actions").and_then(Value::as_array_mut) {
        for h in holds {
            let found = actions
                .iter_mut()
                .find(|a| a["txid"].as_str() == Some(h.txid.as_str()));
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
pub fn list(holds: &[OpenHold], sats: u64, now: i64, json_output: bool) -> String {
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
        .flat_map(|h| [format!("  {}", h.txid), mark(h, now)])
        .collect();
    lines.push(total);
    lines.join("\n")
}

#[cfg(test)]
mod tests;
