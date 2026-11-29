//! `bsv-wallet release-held <txid> | --all [--execute]`: the operator's end
//! of a refused payment's hold ([`crate::refusal_hold::release`]). Without
//! `--execute` it prints each hold and what releasing it means, and writes
//! nothing; `--execute` is the confirmation. A refusal exits non-zero and
//! leaves the hold as it was.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::broadcast_verify::BroadcastVerifier;
use crate::context::WalletContext;
use crate::refusal_hold::release::{
    open_hold, Refusal, Releaser, Verdict, DRY_RUN_LINE, RELEASE_WARNING,
};
use crate::refusal_hold::{open_holds, OpenHold};
use crate::tracker_host::TickOptions;

/// Which holds the command names.
#[derive(Debug, Clone)]
pub enum Target {
    /// The hold of one txid.
    One(String),
    /// Every open hold (`--all`).
    All,
}

/// One hold's answer: its text line(s) and its `--json` object, and
/// whether it was refused.
pub struct Answer {
    /// What a person reads.
    pub text: String,
    /// What `--json` prints.
    pub json: Value,
    /// Refused (the command exits non-zero).
    pub refused: bool,
}

/// The holds `target` names, as the record reads them now; a named txid
/// with no open hold is `Err(txid)`.
async fn named(
    storage: &bsv_wallet_toolbox::StorageSqlx,
    target: &Target,
) -> Result<Vec<Result<OpenHold, String>>> {
    Ok(match target {
        Target::One(txid) => vec![open_hold(storage, txid).await?.ok_or_else(|| txid.clone())],
        Target::All => open_holds(storage.pool())
            .await?
            .into_iter()
            .map(Ok)
            .collect(),
    })
}

/// A hold as the dry run prints it.
#[must_use]
pub fn describe(hold: &OpenHold, now: i64) -> String {
    let age = super::prepared::age_words(super::prepared::age_seconds(hold.opened_at, now));
    format!(
        "hold: {} since {age} (road {}): {}; {} sats in {} input(s)",
        hold.txid, hold.road, hold.reason, hold.held_satoshis, hold.held_inputs
    )
}

/// The dry run's answer for one named hold.
#[must_use]
pub fn dry_answer(found: &Result<OpenHold, String>, now: i64) -> Answer {
    match found {
        Ok(hold) => Answer {
            text: format!("{}\n{RELEASE_WARNING}", describe(hold, now)),
            json: json!({
                "txid": hold.txid, "dryRun": true, "since": hold.opened_at, "road": hold.road,
                "reason": hold.reason, "heldInputs": hold.held_inputs,
                "heldSatoshis": hold.held_satoshis, "warning": RELEASE_WARNING,
            }),
            refused: false,
        },
        Err(txid) => refused(txid, &Refusal::NoHold),
    }
}

/// A refusal's answer.
#[must_use]
pub fn refused(txid: &str, refusal: &Refusal) -> Answer {
    let message = refusal.message(txid);
    Answer {
        json: json!({"txid": txid, "refused": refusal.code(), "message": message}),
        text: message,
        refused: true,
    }
}

/// The answer `--execute` gives for `txid`'s verdict.
#[must_use]
pub fn executed_answer(txid: &str, verdict: &Verdict) -> Answer {
    match verdict {
        Verdict::Released(hold) => Answer {
            text: format!(
                "released: {} ({} sats in {} input(s))",
                hold.txid, hold.held_satoshis, hold.held_inputs
            ),
            json: json!({"txid": hold.txid, "released": true,
                "heldSatoshis": hold.held_satoshis, "heldInputs": hold.held_inputs}),
            refused: false,
        },
        Verdict::Closed(by) => Answer {
            text: format!(
                "closed: {txid}'s hold ended by {} at this moment; nothing was released",
                by.as_str()
            ),
            json: json!({"txid": txid, "closed": by.as_str()}),
            refused: false,
        },
        Verdict::Refused(refusal) => refused(txid, refusal),
    }
}

/// Run `release-held` over `target`, printing each hold's answer; the
/// answers. A dry run writes nothing.
///
/// # Errors
///
/// A failed read or write.
pub async fn answers(
    releaser: &Releaser<'_>,
    target: &Target,
    execute: bool,
    now: i64,
) -> Result<Vec<Answer>> {
    let found = named(releaser.storage, target).await?;
    let mut out = Vec::with_capacity(found.len());
    for one in &found {
        if !execute {
            out.push(dry_answer(one, now));
            continue;
        }
        let txid = match one {
            Ok(hold) => hold.txid.as_str(),
            Err(txid) => txid.as_str(),
        };
        out.push(executed_answer(txid, &releaser.release(txid, now).await?));
    }
    Ok(out)
}

/// Print `answers` as text or `--json`; fails when any was refused.
///
/// # Errors
///
/// Any refused hold.
pub fn print(answers: &[Answer], execute: bool, json_output: bool) -> Result<()> {
    if json_output {
        let rows: Vec<&Value> = answers.iter().map(|a| &a.json).collect();
        println!("{}", json!({"executed": execute, "holds": rows}));
    } else {
        if answers.is_empty() {
            println!("No open hold (bsv-wallet actions --held lists them).");
        }
        for a in answers {
            println!("{}", a.text);
        }
        if !execute && answers.iter().any(|a| !a.refused) {
            println!("{DRY_RUN_LINE}");
        }
    }
    let refused = answers.iter().filter(|a| a.refused).count();
    if refused > 0 {
        bail!("release-held: {refused} hold(s) refused; each stays as it was");
    }
    Ok(())
}

/// `bsv-wallet release-held`.
///
/// # Errors
///
/// A failed read or write, or any refused hold.
pub async fn run(ctx: &WalletContext, target: &Target, execute: bool) -> Result<()> {
    let verifier = BroadcastVerifier::single_pass(ctx.chain, &ctx.config);
    let tick = TickOptions::from_config(&ctx.config);
    let releaser = Releaser {
        storage: ctx.wallet.storage(),
        services: ctx.wallet.services(),
        verifier: &verifier,
        tick: &tick,
        absence_minutes: ctx.config.reconcile.absence_minutes,
    };
    let now = chrono::Utc::now().timestamp();
    let answers = answers(&releaser, target, execute, now).await?;
    print(&answers, execute, ctx.json_output)
}
