//! The hold record of a refused payment's coins (the hold default, the
//! owner's word of 2026-11-28): a refused payment's inputs stay held until a
//! proof or the operator's act ends the hold.
//!
//! This module opens and ends a hold and runs the close step
//! ([`close_ended`]) that ends a hold on evidence alone, on every pass of
//! the served loop (`serve` and `daemon` alike,
//! [`crate::broadcast_reconcile::run_served_pass`]). Its tables and their
//! reads are [`crate::store::refusal_hold`]'s: the reads create no table
//! and take no write lock, and a store written before the record gains the
//! tables only when a writer here needs them.
//!
//! The close step ends an open hold:
//! 1. `proof`: the store's transaction reads `completed`, or the tracker's
//!    checked `mined` word, the reading the spend gate's rule 1 takes
//!    ([`crate::tracker_host::read_creators`], one call over the live
//!    holds per pass): `mined(h)`, our header at `h` carrying the stored
//!    path's root, not suspect, at the spend depth. A `mined` word whose
//!    path our header does not carry ends nothing. The coins stay spent by
//!    the payment.
//! 2. `competitor`: the transaction reads `failed` and its request
//!    `doubleSpend`, the word the library's competitor door writes when a
//!    competitor's proof checks against our headers.
//!
//! A held payment found `failed` by any other road (a request other than
//! `doubleSpend`), or gone from the store, is an invariant breach: the row
//! stays open and the pass logs `refusal_hold_breach` at error, each pass.
//! A row the upgrade pass held (road `upgrade`) was `failed` before it was
//! held, so that word alone is no breach for it.

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use crate::config::RefusedPaymentCoins;
pub use crate::store::refusal_hold::{held_outpoints, is_held, open_holds, OpenHold, Opened};
use crate::tracker_host::TickOptions;

#[cfg(test)]
mod tests;

/// The reason places 1 and 2 record for the definitive absence: the
/// broadcaster's own negative and every voting chain index's clean 404.
pub const ABSENCE_REASON: &str = "refused by the broadcaster, absent from every chain index";

/// What a place does with a refused payment on the definitive absence: the
/// setting it runs under and the road it opens a hold by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holding {
    /// `REFUSED_PAYMENT_COINS`.
    pub coins: RefusedPaymentCoins,
    /// The place's road in the record.
    pub road: Road,
}

impl Holding {
    /// The place `road` under `coins`.
    #[must_use]
    pub const fn new(coins: RefusedPaymentCoins, road: Road) -> Self {
        Self { coins, road }
    }

    /// Whether the place opens a hold (`hold`) rather than retiring
    /// (`release`).
    #[must_use]
    pub const fn holds(self) -> bool {
        matches!(self.coins, RefusedPaymentCoins::Hold)
    }
}

/// A place's step on the definitive absence of `txid`, a payment no
/// broadcaster took and with no open hold: under `release` nothing, and the
/// place retires as before; under `hold` a hold is opened (on a dry run
/// nothing is written and the payment would be held). Answers whether the
/// payment is held, so the place does not retire it. A payment that holds
/// no input of ours has nothing to hold, and the place retires it as under
/// `release`.
///
/// # Errors
///
/// A failed read or write.
pub async fn hold_on_absence(
    storage: &StorageSqlx,
    txid: &str,
    holding: Holding,
    execute: bool,
    now: i64,
) -> Result<bool> {
    if !holding.holds() {
        return Ok(false);
    }
    if !execute {
        return Ok(true);
    }
    Ok(open(storage, txid, holding.road, ABSENCE_REASON, now)
        .await?
        .is_some())
}

/// The road that opened a hold, as the record stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Road {
    /// `reconcile-broadcasts --execute`.
    ReconcileBroadcasts,
    /// `cleanup-abandoned --execute`.
    CleanupAbandoned,
    /// The daemon's abandoned-transaction ticker.
    Daemon,
    /// The upgrade pass, over a row retired before the hold setting.
    Upgrade,
}

impl Road {
    /// The road's word in the record.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReconcileBroadcasts => "reconcile-broadcasts",
            Self::CleanupAbandoned => "cleanup-abandoned",
            Self::Daemon => "daemon",
            Self::Upgrade => "upgrade",
        }
    }
}

/// What ended a hold, as the record stores it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndedBy {
    /// The payment's own proof.
    Proof,
    /// A competitor's checked proof.
    Competitor,
    /// The operator's `release-held`.
    Operator,
}

impl EndedBy {
    /// The end's word in the record.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proof => "proof",
            Self::Competitor => "competitor",
            Self::Operator => "operator",
        }
    }
}

/// What one run of the close step did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CloseReport {
    /// Holds still open after the step.
    pub open: usize,
    /// Their held satoshis.
    pub open_satoshis: i64,
    /// Holds this step ended, with what ended them.
    pub ended: Vec<(String, EndedBy)>,
    /// Open holds whose payment is `failed` by another road, or gone.
    pub breaches: Vec<String>,
}

/// Open a hold on `txid` (the payment's inputs, as the store marks them
/// spent by it) and log `refusal_held` at warn. `None` when nothing was
/// recorded: a hold row was there already, or the payment holds no input.
///
/// # Errors
///
/// A failed read or write.
pub async fn open(
    storage: &StorageSqlx,
    txid: &str,
    road: Road,
    reason: &str,
    now: i64,
) -> Result<Option<Opened>> {
    let opened =
        crate::store::refusal_hold::open(storage, txid, road.as_str(), reason, now).await?;
    if let Some(o) = opened {
        tracing::warn!(
            marker = "refusal_held",
            txid,
            road = road.as_str(),
            held_inputs = o.held_inputs,
            held_satoshis = o.held_satoshis,
            setting = "hold",
            "refused payment held: its coins stay locked until its proof, a competitor's \
             checked proof or the operator (bsv-wallet release-held {txid} --execute)"
        );
    }
    Ok(opened)
}

/// End `txid`'s open hold and log `refusal_hold_ended` at warn. Answers
/// whether an open hold was ended.
///
/// # Errors
///
/// A failed write.
pub async fn end(storage: &StorageSqlx, txid: &str, ended_by: EndedBy, now: i64) -> Result<bool> {
    let ended = crate::store::refusal_hold::end(storage, txid, ended_by.as_str(), now).await?;
    if ended {
        tracing::warn!(
            marker = "refusal_hold_ended",
            txid,
            ended_by = ended_by.as_str(),
            "refused payment's hold ended"
        );
    }
    Ok(ended)
}

/// What the store's words say of an open hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    /// It ends now, by this.
    Ends(EndedBy),
    /// The payment is live: the tracker's checked word decides.
    Live,
    /// It stays open, nothing to say (an upgrade row's `failed`).
    Stays,
    /// The payment is `failed` by another road, or gone: a breach.
    Breach,
}

fn word_of(hold: &OpenHold) -> Word {
    match (hold.tx_status.as_deref(), hold.req_status.as_deref()) {
        (Some("completed"), _) => Word::Ends(EndedBy::Proof),
        (Some("failed"), Some("doubleSpend")) => Word::Ends(EndedBy::Competitor),
        (Some("failed"), _) if hold.road == Road::Upgrade.as_str() => Word::Stays,
        (Some("failed") | None, _) => Word::Breach,
        (Some(_), _) => Word::Live,
    }
}

fn log_breach(hold: &OpenHold) {
    tracing::error!(
        marker = "refusal_hold_breach",
        txid = %hold.txid,
        tx_status = hold.tx_status.as_deref().unwrap_or("none"),
        req_status = hold.req_status.as_deref().unwrap_or("none"),
        "a held payment is failed by a road other than its hold's ends; its hold stays open"
    );
}

/// The close step: read every open hold and end it on evidence alone
/// (the module's list). A store without the record's tables answers an
/// empty report and creates none; a store with no live hold asks the
/// tracker nothing.
///
/// # Errors
///
/// A failed read or write, or the tracker's read of the live holds.
pub async fn close_ended<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    now: i64,
) -> Result<CloseReport> {
    let holds = open_holds(storage.pool()).await?;
    let mut report = CloseReport::default();
    let mut live = Vec::new();
    let mut kept = Vec::new();
    for hold in holds {
        match word_of(&hold) {
            Word::Ends(by) => {
                if end(storage, &hold.txid, by, now).await? {
                    report.ended.push((hold.txid.clone(), by));
                }
            }
            Word::Live => live.push(hold),
            Word::Stays => kept.push(hold),
            Word::Breach => {
                log_breach(&hold);
                report.breaches.push(hold.txid.clone());
                kept.push(hold);
            }
        }
    }
    if !live.is_empty() {
        let pairs: Vec<(String, Option<Vec<u8>>)> = live
            .iter()
            .map(|h| (h.txid.to_ascii_lowercase(), None))
            .collect();
        let readings = crate::tracker_host::read_creators(storage, services, opts, &pairs).await?;
        for hold in live {
            let mined = readings
                .get(&hold.txid.to_ascii_lowercase())
                .is_some_and(|r| r.word == "mined" && r.fault.is_none() && r.offered());
            if mined && end(storage, &hold.txid, EndedBy::Proof, now).await? {
                report.ended.push((hold.txid.clone(), EndedBy::Proof));
            } else {
                kept.push(hold);
            }
        }
    }
    report.open = kept.len();
    report.open_satoshis = kept.iter().map(|h| h.held_satoshis).sum();
    Ok(report)
}
