//! `bsv-wallet release-held <txid> | --all [--execute]`: the operator's end
//! of a refused payment's hold ([`crate::refusal_hold::release`]). Without
//! `--execute` it prints each hold and what releasing it means, and writes
//! nothing; `--execute` is the confirmation. A refusal exits non-zero and
//! leaves the hold as it was. Each answer is printed as it is made, so a
//! fault on a later hold of `--all` leaves the earlier lines on the screen.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::broadcast_verify::BroadcastVerifier;
use crate::context::WalletContext;
use crate::refusal_hold::release::{
    closed_by, may_hold_now, may_hold_warning, open_hold, warning, MayHold, Refusal, Releaser,
    Verdict, Why, BEATEN_WARNING, DRY_RUN_LINE, RELEASE_ASKING, RELEASE_FINAL,
};
use crate::refusal_hold::{open_holds, OpenHold, Road};
use crate::store::refusal_hold::beaten::judged_first;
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

/// The dry run's answer for one named hold: the hold, what releasing it
/// means, for a payment a broadcaster may still hold (`held_by`) which, why
/// and what follows if it is mined, who asks for its proof afterwards, and
/// that a release cannot be undone. `--json` keeps those that never answered
/// apart from those that may hold it for another reason.
#[must_use]
pub fn dry_answer(found: &Result<OpenHold, String>, held_by: &[MayHold], now: i64) -> Answer {
    match found {
        Ok(hold) => {
            let mut text = format!("{}\n{}", describe(hold, now), warning(&hold.road));
            let mut json = json!({
                "txid": hold.txid, "dryRun": true, "since": hold.opened_at, "road": hold.road,
                "reason": hold.reason, "heldInputs": hold.held_inputs,
                "heldSatoshis": hold.held_satoshis, "warning": warning(&hold.road),
                "asking": RELEASE_ASKING, "cannotBeUndone": RELEASE_FINAL,
            });
            if !held_by.is_empty() {
                text.push('\n');
                text.push_str(&may_hold_warning(held_by));
            }
            let (silent, others): (Vec<MayHold>, Vec<MayHold>) = held_by
                .iter()
                .cloned()
                .partition(|one| one.why == Why::Silent);
            for (these, key, warning) in [
                (silent, "neverAnswered", "neverAnsweredWarning"),
                (others, "mayStillHold", "mayStillHoldWarning"),
            ] {
                if !these.is_empty() {
                    let names = these.iter().map(|one| one.wait.broadcaster.as_str());
                    json[key] = json!(names.collect::<Vec<_>>());
                    json[warning] = json!(may_hold_warning(&these));
                }
            }
            for sentence in [RELEASE_ASKING, RELEASE_FINAL] {
                text.push('\n');
                text.push_str(sentence);
            }
            Answer {
                text,
                json,
                refused: false,
            }
        }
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

/// Run `release-held` over `target`; the answers (the tests' read). A dry
/// run writes nothing.
///
/// # Errors
///
/// A failed read or write.
#[cfg(test)]
pub async fn answers(
    releaser: &Releaser<'_>,
    target: &Target,
    execute: bool,
    now: i64,
) -> Result<Vec<Answer>> {
    let mut out = Vec::new();
    answers_each(releaser, target, execute, now, &mut |a| out.push(a)).await?;
    Ok(out)
}

/// [`answers`], each handed to `each` as it is made, so a fault on a later
/// hold leaves the earlier answers given. `--all` runs the close step once,
/// before its holds: a hold it ended answers `closed`. It then goes round
/// ([`release_all`]).
///
/// # Errors
///
/// A failed read or write.
pub async fn answers_each(
    releaser: &Releaser<'_>,
    target: &Target,
    execute: bool,
    now: i64,
    each: &mut dyn FnMut(Answer),
) -> Result<()> {
    let found = named(releaser.storage, target).await?;
    if execute && matches!(target, Target::All) {
        let holds = found.into_iter().flatten().map(|hold| hold.txid);
        return release_all(releaser, holds.collect(), now, each).await;
    }
    for one in &found {
        if !execute {
            // A read of the payment's own post record; the dry run writes
            // nothing and creates no table.
            let held_by = match one {
                Ok(hold) => may_hold_now(releaser.storage, &hold.txid, Some(hold)).await?,
                Err(_) => Vec::new(),
            };
            let mut answer = dry_answer(one, &held_by, now);
            if let Ok(hold) = one {
                let beaten = hold.road != Road::Beaten.as_str()
                    && judged_first(releaser.storage.pool(), &hold.txid).await?;
                if beaten {
                    answer.text = format!("{}\n{BEATEN_WARNING}", answer.text);
                    answer.json["beatenWarning"] = json!(BEATEN_WARNING);
                }
            }
            each(answer);
            continue;
        }
        let txid = match one {
            Ok(hold) => hold.txid.as_str(),
            Err(txid) => txid.as_str(),
        };
        let verdict = releaser.release(txid, now).await?;
        each(executed_answer(txid, &verdict));
    }
    Ok(())
}

/// `release-held --all --execute`: the close step, then each of `holds`. One that
/// is built on another held one is released first, so a hold refused for the
/// newer payment built on it, or for an earlier one that spends its coin, is asked again once that one is released: one run
/// ends a chain of any length, in whatever order its holds were opened, and
/// each hold is answered once. The run is over when a round releases nothing
/// that another waited for.
async fn release_all(
    releaser: &Releaser<'_>,
    holds: Vec<String>,
    now: i64,
    each: &mut dyn FnMut(Answer),
) -> Result<()> {
    let closed = releaser.close(now).await?;
    let mut asked = holds;
    let mut waiting: Vec<(String, String, Verdict)> = Vec::new();
    loop {
        let mut released = false;
        for txid in std::mem::take(&mut asked) {
            let verdict = match closed_by(&closed, &txid) {
                Some(by) => Verdict::Closed(by),
                None => releaser.release_open(&txid, now).await?,
            };
            if let Verdict::Refused(refusal) = &verdict {
                if let Some(first) = refusal.waits_for() {
                    waiting.push((txid, first.to_string(), verdict));
                    continue;
                }
            }
            released |= matches!(verdict, Verdict::Released(_));
            each(executed_answer(&txid, &verdict));
        }
        if released {
            for (txid, first, verdict) in std::mem::take(&mut waiting) {
                match crate::refusal_hold::is_held(releaser.storage.pool(), &first).await? {
                    true => waiting.push((txid, first, verdict)),
                    false => asked.push(txid),
                }
            }
        }
        if asked.is_empty() {
            break;
        }
    }
    for (txid, _, verdict) in waiting {
        each(executed_answer(&txid, &verdict));
    }
    Ok(())
}

/// Prints each answer as it is made (text) or gathers them (`--json`), and
/// ends the command: the refusals' exit, a fault's after what was given.
pub struct Printer<W: std::io::Write> {
    out: W,
    execute: bool,
    json_output: bool,
    rows: Vec<Value>,
    given: usize,
    refused: usize,
}

impl<W: std::io::Write> Printer<W> {
    /// A printer to `out`.
    pub const fn new(out: W, execute: bool, json_output: bool) -> Self {
        Self {
            out,
            execute,
            json_output,
            rows: Vec::new(),
            given: 0,
            refused: 0,
        }
    }

    /// One answer: its text line(s) at once, or its `--json` row.
    pub fn answer(&mut self, a: &Answer) {
        self.given += 1;
        self.refused += usize::from(a.refused);
        if self.json_output {
            self.rows.push(a.json.clone());
        } else {
            let _ = writeln!(self.out, "{}", a.text);
        }
    }

    /// The command's end after `outcome`: `--json`'s one object (with
    /// `error` after a fault), the dry run's last line, the empty line.
    ///
    /// # Errors
    ///
    /// The fault in `outcome`, or any refused hold.
    pub fn finish(mut self, outcome: Result<()>) -> Result<()> {
        let dry_given = !self.execute && self.given > self.refused;
        if self.json_output {
            let mut doc = json!({"executed": self.execute, "holds": self.rows});
            if let Err(e) = &outcome {
                doc["error"] = Value::String(format!("{e:#}"));
            }
            let _ = writeln!(self.out, "{doc}");
        } else if outcome.is_ok() && self.given == 0 {
            let _ = writeln!(
                self.out,
                "No open hold (bsv-wallet actions --held lists them)."
            );
        } else if outcome.is_ok() && dry_given {
            let _ = writeln!(self.out, "{DRY_RUN_LINE}");
        }
        outcome?;
        if self.refused > 0 {
            bail!(
                "release-held: {} hold(s) refused; each stays as it was",
                self.refused
            );
        }
        Ok(())
    }

    /// What was written (a test's printer over a `Vec<u8>`).
    #[cfg(test)]
    pub fn into_inner(self) -> W {
        self.out
    }
}

/// Print `answers` as text or `--json`; fails when any was refused (the
/// tests' read).
///
/// # Errors
///
/// Any refused hold.
#[cfg(test)]
pub fn print(answers: &[Answer], execute: bool, json_output: bool) -> Result<()> {
    let mut printer = Printer::new(std::io::stdout().lock(), execute, json_output);
    for a in answers {
        printer.answer(a);
    }
    printer.finish(Ok(()))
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
    let mut printer = Printer::new(std::io::stdout(), execute, ctx.json_output);
    let outcome = answers_each(&releaser, target, execute, now, &mut |a| printer.answer(&a)).await;
    printer.finish(outcome)
}
