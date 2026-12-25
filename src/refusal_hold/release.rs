//! The operator's end of a hold, `bsv-wallet release-held`: the dry run
//! and the five steps of `--execute`, in their order.
//!
//! 1. The close step ([`super::close_ended`]): a proof present (the store's
//!    `completed` or the tracker's checked `mined` word) closes the row
//!    `proof` and frees nothing.
//! 2. The request reads `sending` (a post in flight): refused.
//! 3. A broadcaster took it since it was held
//!    ([`crate::retire_guard::broadcaster_took`]): refused.
//! 4. The definitive absence asked again now
//!    ([`BroadcastVerifier::verify_report`], read as place 1 reads it):
//!    anything but the broadcaster's own negative beside every voting chain
//!    index's clean 404 is refused.
//! 5. On the definitive absence: a live payment is retired by the retire
//!    `release` would have run ([`crate::broadcast_reconcile`]'s guarded
//!    poisoned-chain retire), and nothing wider, its request claimed just
//!    before the library's write so a post started since step 2 is refused
//!    `sending` there. When the retire returns, the payment is read again:
//!    the hold ends only when its request still reads `invalid` and its
//!    transaction `failed`; a payment a post took up while the release ran
//!    is refused `sending` and its hold stands. A retire that faults puts
//!    the claimed request back and releases nothing. A `failed` row (road
//!    `upgrade`, or any payment already failed when the run finds it) is
//!    closed without a retire, its request claimed the same way (a request
//!    reading `sending` is refused `sending`) and the payment read again
//!    the same way, and the locked-input re-check returns its coins on its
//!    rule. Then the hold ends `operator` with the note
//!    `{"what":"operatorRelease"}` on the request
//!    (`"retireAlreadyMade":true` for a payment already failed of a road
//!    other than `upgrade`).
//!
//! `--all` runs step 1 once, before its holds ([`Releaser::close`]): a hold
//! that step ended answers `closed` with what ended it.
//!
//! Every refusal leaves the hold row and every coin as they were. A dry
//! run reads and writes nothing.

use anyhow::Result;
use bsv_wallet_toolbox::{PoisonOutcome, StorageSqlx, WalletServices};

use super::{EndedBy, OpenHold, Road};
use crate::broadcast_reconcile::{
    classify, retire_never_announced, unanswered, Guarded, Probe, RetireAct,
};
use crate::broadcast_verify::{
    BroadcastVerifier, ChainIndexAnswer, NetworkEvidence, PresenceReport,
};
use crate::store::refusal_hold::Claim;
use crate::tracker_host::TickOptions;

/// What the dry run prints after the hold.
pub const RELEASE_WARNING: &str = "Anyone who holds this payment's bytes can still post it. \
     If it is mined after these coins are spent again, the later spend fails. Release only a \
     payment you know was never handed over, or one its recipient has given up.";

/// What the dry run prints after [`RELEASE_WARNING`]: a release cannot be
/// undone.
pub const RELEASE_FINAL: &str = "A release cannot be undone: the payment is failed by it, \
     and its one way back is its own proof.";

/// The dry run's last line.
pub const DRY_RUN_LINE: &str = "dry run: nothing written; add --execute to release";

/// Why `release-held --execute` refused a hold. The hold row and every coin
/// stay as they were.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// No open hold on record.
    NoHold,
    /// The request reads `sending`: a post of it is in flight.
    Sending,
    /// The payment read again after the retire is not retired: a post took
    /// it up while the release ran. `(transaction, request)` as they read.
    PostedWhileReleasing(String, String),
    /// A broadcaster took it since it was held: what took it.
    Taken(String),
    /// It is known now: the verifier's words.
    Seen(String),
    /// Not absent everywhere at this moment: the verifier's words.
    NotAbsent(String),
    /// It is built on this payment, which another transaction beat, and that
    /// one is not at the spend depth yet.
    BelowDepth(String),
    /// A status source did not answer for it (or holds it as an orphan):
    /// which, in words. The library retires nothing until every one answers.
    Unanswered(String),
}

impl Refusal {
    /// The refusal's code, as `--json` carries it.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoHold => "no_hold",
            Self::Sending | Self::PostedWhileReleasing(..) => "sending",
            Self::Taken(_) => "taken",
            Self::Seen(_) => "seen",
            Self::NotAbsent(_) => "not_absent",
            Self::BelowDepth(_) => "below_depth",
            Self::Unanswered(_) => "not_answered",
        }
    }

    /// The refusal's text for `txid`.
    #[must_use]
    pub fn message(&self, txid: &str) -> String {
        match self {
            Self::NoHold => format!(
                "release-held refused: {txid} has no open hold (bsv-wallet actions --held lists them)"
            ),
            Self::Sending => format!(
                "release-held refused: {txid}'s request reads sending: a post of it is in flight. \
                 Its hold stays; run release-held again after the post's word"
            ),
            Self::PostedWhileReleasing(tx, req) => format!(
                "release-held refused: {txid}'s request reads {req}, its transaction {tx}: a \
                 post of it is in flight. It was taken up by a post while the release ran, and \
                 its hold stands; run release-held again after the post's word"
            ),
            Self::Taken(what) => format!(
                "release-held refused: a broadcaster took {txid} since it was held ({what}). \
                 Its hold stays until its proof or a competitor's checked proof"
            ),
            Self::Seen(words) => format!(
                "release-held refused: {txid} is known now ({words}). Its hold stays until its \
                 proof or a competitor's checked proof"
            ),
            Self::NotAbsent(words) => format!(
                "release-held refused: {txid} is not absent everywhere at this moment ({words}). \
                 Its hold stays; run release-held again when the broadcaster's own negative and \
                 every voting chain index's clean 404 meet"
            ),
            Self::BelowDepth(payment) => format!(
                "release-held refused: {txid} is built on payment {payment}, which another \
                 transaction beat, and that one is not at this wallet's spend depth yet \
                 (SPEND_DEPTH): its block can still be replaced. Its hold stays; run \
                 release-held again when it is"
            ),
            Self::Unanswered(words) => format!(
                "release-held refused: whether {txid} is still on the network could not be read \
                 from every status source ({words}). Its hold stays; run release-held again when \
                 each one answers"
            ),
        }
    }
}

/// What `release-held --execute` did with one hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Released: the hold ended `operator`; the hold as it stood.
    Released(OpenHold),
    /// The close step ended it (its own proof, or a competitor's checked
    /// proof): nothing freed by this command.
    Closed(EndedBy),
    /// Refused: nothing written.
    Refused(Refusal),
}

/// What `release-held` acts with: the store, the services the retire and
/// the tracker's reading ask, the verifier that asks the absence again, the
/// tick's options and `BROADCAST_ABSENCE_MINUTES`.
pub struct Releaser<'a> {
    /// The wallet's store.
    pub storage: &'a StorageSqlx,
    /// The wallet's services.
    pub services: &'a dyn WalletServices,
    /// The broadcast verifier (the broadcaster and the chain indexes).
    pub verifier: &'a BroadcastVerifier,
    /// The tracker's reading's options (`SPEND_DEPTH`).
    pub tick: &'a TickOptions,
    /// `BROADCAST_ABSENCE_MINUTES`.
    pub absence_minutes: i64,
}

/// The open hold of `txid`, read alone (the dry run's read): `None` when
/// there is none. Creates no table.
///
/// # Errors
///
/// A failed read.
pub async fn open_hold(storage: &StorageSqlx, txid: &str) -> Result<Option<OpenHold>> {
    let holds = super::open_holds(storage.pool()).await?;
    Ok(holds
        .into_iter()
        .find(|h| h.txid.eq_ignore_ascii_case(txid)))
}

impl Releaser<'_> {
    /// `--execute` over the hold of `txid`: the five steps, in order.
    ///
    /// # Errors
    ///
    /// A failed read or write, or the tracker's read in the close step.
    pub async fn release(&self, txid: &str, now: i64) -> Result<Verdict> {
        if open_hold(self.storage, txid).await?.is_none() {
            return Ok(Verdict::Refused(Refusal::NoHold));
        }
        let closed = self.close(now).await?;
        if let Some(by) = closed_by(&closed, txid) {
            return Ok(Verdict::Closed(by));
        }
        self.release_open(txid, now).await
    }

    /// Step 1 alone, the close step, run once: `--all` runs it before its
    /// holds and answers [`closed_by`] for each it ended.
    ///
    /// # Errors
    ///
    /// A failed read or write, or the tracker's read.
    pub async fn close(&self, now: i64) -> Result<super::CloseReport> {
        super::close_ended(self.storage, self.services, self.tick, now).await
    }

    /// Steps 2 to 5 over a hold the close step left open (the caller ran
    /// it at this moment).
    ///
    /// # Errors
    ///
    /// A failed read or write.
    pub async fn release_open(&self, txid: &str, now: i64) -> Result<Verdict> {
        let Some(hold) = open_hold(self.storage, txid).await? else {
            return Ok(Verdict::Refused(Refusal::NoHold));
        };
        let txid = hold.txid.clone();
        if let Some(refusal) = self.before_the_retire(&hold).await? {
            return Ok(Verdict::Refused(refusal));
        }
        // A payment already `failed` when this run finds it (an `upgrade`
        // row, failed before the hold setting, or any other road's) is not
        // retired again: its request is claimed as the retire's is and the
        // payment read again ([`Self::claim_failed`]), and its hold ends on
        // the fresh definitive absence.
        let already = hold.tx_status.as_deref() == Some("failed");
        let refusal = if already {
            self.claim_failed(&txid).await?
        } else {
            self.retire(&txid).await?
        };
        if let Some(refusal) = refusal {
            return Ok(Verdict::Refused(refusal));
        }
        let made = already && hold.road != Road::Upgrade.as_str();
        let store = crate::store::refusal_hold::end_by_operator(self.storage, &txid, now, made);
        if !store.await? {
            return Ok(Verdict::Refused(Refusal::NoHold));
        }
        let found = if already {
            "the payment was already failed when this run found it, and its hold is ended on \
             the fresh definitive absence"
        } else {
            "the payment is retired"
        };
        tracing::warn!(
            marker = "refusal_hold_ended",
            txid = %txid,
            ended_by = EndedBy::Operator.as_str(),
            held_inputs = hold.held_inputs,
            held_satoshis = hold.held_satoshis,
            retire_already_made = made,
            "refused payment's hold ended by the operator (bsv-wallet release-held): {found}; \
             its coins are returned on the retire's rules"
        );
        Ok(Verdict::Released(hold))
    }

    /// Steps 2 to 4: a post in flight, a broadcaster's take since the hold,
    /// anything short of the definitive absence asked again now.
    async fn before_the_retire(&self, hold: &OpenHold) -> Result<Option<Refusal>> {
        let txid = hold.txid.as_str();
        if hold.req_status.as_deref() == Some("sending") {
            return Ok(Some(Refusal::Sending));
        }
        if crate::retire_guard::broadcaster_took(self.storage.pool(), txid).await? {
            return Ok(Some(Refusal::Taken(self.taken_words(hold).await?)));
        }
        let presence = self.verifier.verify_report(txid).await;
        let words = presence_words(&presence);
        Ok(match classify(&presence) {
            Probe::Fatal => None,
            Probe::Chain(_) | Probe::Absent | Probe::Held => Some(Refusal::Seen(words)),
            Probe::Refused | Probe::Inconclusive => Some(Refusal::NotAbsent(words)),
        })
    }

    /// What took a held payment: the broadcast memory's accepting row when
    /// the record has one, else the store's words.
    async fn taken_words(&self, hold: &OpenHold) -> Result<String> {
        let pool = self.storage.pool();
        Ok(
            match crate::store::refusal_hold::memory_taker(pool, &hold.txid).await? {
                Some((provider, word)) => {
                    format!("the broadcast memory's row: {provider} answered {word}")
                }
                None => format!(
                    "the store's words: transaction {}, request {}",
                    hold.tx_status.as_deref().unwrap_or("none"),
                    hold.req_status.as_deref().unwrap_or("none")
                ),
            },
        )
    }

    /// Step 5 on a live payment: the retire `release` would have run, the
    /// guard over its set ahead of it, and the request claimed just before the
    /// library's write ([`claim_request`]): a post started since step 2 is
    /// refused `sending` there. `Some` refusal when it retired nothing.
    ///
    /// [`claim_request`]: crate::store::refusal_hold::claim_request
    async fn retire(&self, txid: &str) -> Result<Option<Refusal>> {
        let (storage, services) = (self.storage, self.services);
        let dry = RetireAct {
            execute: false,
            absence_minutes: self.absence_minutes,
            tick: self.tick,
        };
        match retire_never_announced(storage, services, txid, &dry).await? {
            Guarded::BelowDepth { payment, .. } => {
                return Ok(Some(Refusal::BelowDepth(payment)));
            }
            Guarded::Kept { taken, .. } => return Ok(Some(taken_in_the_set(&taken))),
            Guarded::Unanswered(why) => return Ok(Some(Refusal::Unanswered(why))),
            Guarded::Ran(poison) if poison.outcome != PoisonOutcome::Retired => {
                return Ok(Some(not_retired(&poison.outcome)));
            }
            Guarded::Ran(_) => {}
        }
        match claim(storage, txid).await? {
            Ok(prior) => self.retire_claimed(txid, prior).await,
            Err(refusal) => Ok(Some(refusal)),
        }
    }

    /// Step 5 on a payment already `failed`: no retire, the same claim of
    /// its request ([`claim`]: a request reading `sending` is refused
    /// `sending`), then the payment read again ([`still_retired`]), so what
    /// is released reads `invalid` (or has no request) and `failed`
    /// afterwards. `Some` refusal when it releases nothing.
    async fn claim_failed(&self, txid: &str) -> Result<Option<Refusal>> {
        let storage = self.storage;
        if let Err(refusal) = claim(storage, txid).await? {
            return Ok(Some(refusal));
        }
        still_retired(storage, txid).await
    }

    /// The library's retire over the claimed request (`prior` the word the
    /// claim took, `None` when it took none), then the payment read again
    /// in one read: retired only when its request reads `invalid` (or it has
    /// none) and its transaction `failed`. A post that took it up while the
    /// release ran is refused `sending`, its hold standing. A retire that
    /// faults, or retires nothing, gives the request its word back.
    async fn retire_claimed(&self, txid: &str, prior: Option<String>) -> Result<Option<Refusal>> {
        let storage = self.storage;
        let since = chrono::Utc::now();
        let poison = match self.library_retire(txid).await {
            Ok(poison) => poison,
            Err(e) => {
                let back = prior.as_deref().unwrap_or("as it was");
                if let Some(prior) = &prior {
                    crate::store::refusal_hold::unclaim_request(storage, txid, prior).await?;
                }
                if let Some(why) = unanswered(self.services, since, &e) {
                    return Ok(Some(Refusal::Unanswered(why)));
                }
                return Err(e.context(format!(
                    "release-held: the retire of {txid} failed and nothing was released: its \
                     request is back to {back} and its hold stays open"
                )));
            }
        };
        if poison.outcome != PoisonOutcome::Retired {
            if let Some(prior) = prior {
                crate::store::refusal_hold::unclaim_request(storage, txid, &prior).await?;
            }
            return Ok(Some(not_retired(&poison.outcome)));
        }
        still_retired(storage, txid).await
    }

    /// The library's guarded poisoned-chain retire of `txid` (in test
    /// builds, the seam's fault in its place when one is set).
    async fn library_retire(&self, txid: &str) -> Result<bsv_wallet_toolbox::PoisonReport> {
        #[cfg(test)]
        if crate::store::refusal_hold::seam::take(txid, |at| {
            at == crate::store::refusal_hold::seam::At::RetireFaults
        })
        .is_some()
        {
            anyhow::bail!("the test's retire fault");
        }
        let (storage, services) = (self.storage, self.services);
        Ok(storage
            .retire_poisoned_chain_from(services, txid, "invalid", true, self.absence_minutes)
            .await?)
    }
}

/// Claim `txid`'s request for the release
/// ([`crate::store::refusal_hold::claim_request`]): `Ok` with the word the
/// claim took (`None` when it took none), or the refusal: `sending` for a
/// post in flight, `taken` for a request that moved at this moment.
///
/// # Errors
///
/// A failed read or write.
async fn claim(storage: &StorageSqlx, txid: &str) -> Result<Result<Option<String>, Refusal>> {
    Ok(
        match crate::store::refusal_hold::claim_request(storage, txid).await? {
            Claim::Sending => Err(Refusal::Sending),
            Claim::Moved(word) => Err(Refusal::Taken(format!(
                "its request turned {word} at this moment"
            ))),
            Claim::Claimed(prior) => Ok(Some(prior)),
            Claim::Unclaimed => Ok(None),
        },
    )
}

/// The payment read again in one read: `None` when it is retired (its
/// transaction `failed`, its request `invalid`, `doubleSpend` (a competitor
/// beat it, short of the spend depth) or absent); otherwise a post
/// took it up while the release ran, refused `sending` with the two words,
/// its hold standing. In test builds the seam's writes of a post land just
/// before the read ([`crate::store::refusal_hold::seam`]).
///
/// # Errors
///
/// A failed read.
async fn still_retired(storage: &StorageSqlx, txid: &str) -> Result<Option<Refusal>> {
    #[cfg(test)]
    crate::store::refusal_hold::seam::after_the_retire(storage, txid).await?;
    let words = crate::store::refusal_hold::payment_words(storage.pool(), txid).await?;
    Ok(match words {
        (Some(tx), None) if tx == "failed" => None,
        (Some(tx), Some(req)) if tx == "failed" && (req == "invalid" || req == "doubleSpend") => {
            None
        }
        (tx, req) => Some(Refusal::PostedWhileReleasing(
            tx.unwrap_or_else(|| "none".to_string()),
            req.unwrap_or_else(|| "none".to_string()),
        )),
    })
}

/// The end the close step's `report` made of `txid`'s hold, if it ended it.
#[must_use]
pub fn closed_by(report: &super::CloseReport, txid: &str) -> Option<EndedBy> {
    report
        .ended
        .iter()
        .find(|(t, _)| t.eq_ignore_ascii_case(txid))
        .map(|(_, by)| *by)
}

/// The retire's guard refused: a broadcaster took `taken`, of its set.
fn taken_in_the_set(taken: &str) -> Refusal {
    Refusal::Taken(format!(
        "the retire's set holds {taken}, which a broadcaster took"
    ))
}

/// The library's retire did not retire: why, as a refusal.
fn not_retired(outcome: &PoisonOutcome) -> Refusal {
    match outcome {
        PoisonOutcome::Alive | PoisonOutcome::Retired => {
            Refusal::Seen("the status service knows it: it is in a mempool or on chain".to_string())
        }
        PoisonOutcome::Refused { proven_txid } => {
            Refusal::Seen(format!("{proven_txid} of its chain is proven"))
        }
        PoisonOutcome::NotFound => {
            Refusal::NotAbsent("the store holds no transaction of that txid to retire".to_string())
        }
    }
}

/// The verifier's words for a presence report: the broadcaster's, then the
/// chain indexes'.
#[must_use]
pub fn presence_words(report: &PresenceReport) -> String {
    let broadcaster = if report.broadcaster_fatal {
        "the broadcaster refused it".to_string()
    } else {
        match report.evidence {
            Some(e) => format!("{} has it {}", report.evidence_provider, evidence_word(e)),
            None => "the broadcaster gave no negative of its own".to_string(),
        }
    };
    let index = match report.chain_index {
        ChainIndexAnswer::Present(e) => format!(
            "the chain index {} has it {}",
            report.chain_index_by.unwrap_or("asked"),
            evidence_word(e)
        ),
        ChainIndexAnswer::Absent => "every voting chain index answered a clean 404".to_string(),
        ChainIndexAnswer::Unknown => "a chain index could not look".to_string(),
    };
    format!("{broadcaster}; {index}")
}

/// `seen` or `mined`.
const fn evidence_word(e: NetworkEvidence) -> &'static str {
    match e {
        NetworkEvidence::Seen => "seen",
        NetworkEvidence::Mined => "mined",
    }
}
