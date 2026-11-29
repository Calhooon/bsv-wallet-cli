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
//!    poisoned-chain retire), and nothing wider; a row of road `upgrade`
//!    (already `failed`) is closed and the locked-input re-check returns
//!    its coins on its rule. Then the hold ends `operator` with the note
//!    `{"what":"operatorRelease"}` on the request.
//!
//! Every refusal leaves the hold row and every coin as they were. A dry
//! run reads and writes nothing.

use anyhow::Result;
use bsv_wallet_toolbox::{PoisonOutcome, StorageSqlx, WalletServices};

use super::{EndedBy, OpenHold, Road};
use crate::broadcast_reconcile::{classify, retire_never_announced, Guarded, Probe};
use crate::broadcast_verify::{
    BroadcastVerifier, ChainIndexAnswer, NetworkEvidence, PresenceReport,
};
use crate::tracker_host::TickOptions;

/// What the dry run prints after the hold.
pub const RELEASE_WARNING: &str = "Anyone who holds this payment's bytes can still post it. \
     If it is mined after these coins are spent again, the later spend fails. Release only a \
     payment you know was never handed over, or one its recipient has given up.";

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
    /// A broadcaster took it since it was held: what took it.
    Taken(String),
    /// It is known now: the verifier's words.
    Seen(String),
    /// Not absent everywhere at this moment: the verifier's words.
    NotAbsent(String),
}

impl Refusal {
    /// The refusal's code, as `--json` carries it.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoHold => "no_hold",
            Self::Sending => "sending",
            Self::Taken(_) => "taken",
            Self::Seen(_) => "seen",
            Self::NotAbsent(_) => "not_absent",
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
        let closed = super::close_ended(self.storage, self.services, self.tick, now).await?;
        if let Some((_, by)) = closed
            .ended
            .iter()
            .find(|(t, _)| t.eq_ignore_ascii_case(txid))
        {
            return Ok(Verdict::Closed(*by));
        }
        let Some(hold) = open_hold(self.storage, txid).await? else {
            return Ok(Verdict::Refused(Refusal::NoHold));
        };
        let txid = hold.txid.clone();
        if hold.req_status.as_deref() == Some("sending") {
            return Ok(Verdict::Refused(Refusal::Sending));
        }
        if crate::retire_guard::broadcaster_took(self.storage.pool(), &txid).await? {
            return Ok(Verdict::Refused(Refusal::Taken(taken_words(&hold))));
        }
        let presence = self.verifier.verify_report(&txid).await;
        let words = presence_words(&presence);
        match classify(&presence) {
            Probe::Fatal => {}
            Probe::Chain(_) | Probe::Absent | Probe::Held => {
                return Ok(Verdict::Refused(Refusal::Seen(words)));
            }
            Probe::Refused | Probe::Inconclusive => {
                return Ok(Verdict::Refused(Refusal::NotAbsent(words)));
            }
        }
        if hold.road != Road::Upgrade.as_str() {
            if let Some(refusal) = self.retire(&txid).await? {
                return Ok(Verdict::Refused(refusal));
            }
        }
        if !crate::store::refusal_hold::end_by_operator(self.storage, &txid, now).await? {
            return Ok(Verdict::Refused(Refusal::NoHold));
        }
        tracing::warn!(
            marker = "refusal_hold_ended",
            txid = %txid,
            ended_by = EndedBy::Operator.as_str(),
            held_inputs = hold.held_inputs,
            held_satoshis = hold.held_satoshis,
            "refused payment's hold ended by the operator (bsv-wallet release-held): its coins \
             are returned on the retire's rules"
        );
        Ok(Verdict::Released(hold))
    }

    /// Step 5 on a live payment: the retire `release` would have run, the
    /// guard over its set first. `Some` refusal when it retired nothing.
    async fn retire(&self, txid: &str) -> Result<Option<Refusal>> {
        let guarded = retire_never_announced(
            self.storage,
            self.services,
            txid,
            true,
            self.absence_minutes,
        )
        .await?;
        Ok(match guarded {
            Guarded::Kept { taken, .. } => Some(Refusal::Taken(format!(
                "the retire's set holds {taken}, which a broadcaster took"
            ))),
            Guarded::Ran(poison) => match poison.outcome {
                PoisonOutcome::Retired => None,
                PoisonOutcome::Alive => Some(Refusal::Seen(
                    "the status service knows it: it is in a mempool or on chain".to_string(),
                )),
                PoisonOutcome::Refused { proven_txid } => Some(Refusal::Seen(format!(
                    "{proven_txid} of its chain is proven"
                ))),
                PoisonOutcome::NotFound => Some(Refusal::NotAbsent(
                    "the store holds no transaction of that txid to retire".to_string(),
                )),
            },
        })
    }
}

/// What took a held payment, in the store's words.
fn taken_words(hold: &OpenHold) -> String {
    format!(
        "the store's words: transaction {}, request {}",
        hold.tx_status.as_deref().unwrap_or("none"),
        hold.req_status.as_deref().unwrap_or("none")
    )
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
