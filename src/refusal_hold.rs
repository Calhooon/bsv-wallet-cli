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
//! stays open and the pass logs `refusal_hold_breach` at error, once a hold
//! a process and again only when the payment's words change
//! ([`crate::log_once`]).
//! A row the upgrade pass held (road `upgrade`) was `failed` before it was
//! held, so that word alone is no breach for it.

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use crate::config::RefusedPaymentCoins;
pub use crate::store::refusal_hold::{
    held_outpoints, is_held, open_holds, OpenHold, Opened, Opening,
};
use crate::tracker_host::TickOptions;

pub mod release;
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

/// A place's answer on the definitive absence of a payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtAbsence {
    /// Held now (`hold`): opened, or on a dry run it would be.
    Held,
    /// Its hold is open already (another caller opened it): an open hold's
    /// skip, never a retire.
    Open,
    /// Retired as before (`release`, a payment that holds no input of
    /// ours, or a row whose hold ended).
    Retire,
}

/// A place's step on the definitive absence of `txid`, a payment no
/// broadcaster took: under `release` nothing, and the place retires as
/// before; under `hold` a hold is opened. A row another caller opened
/// after the place's [`is_held`] read is an open hold ([`AtAbsence::Open`]),
/// never a retire. A payment that holds no input of ours has nothing to
/// hold, and the place retires it as under `release`. A dry run
/// (`execute` false) reads what the execute would find and writes nothing.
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
    proof: ProofReading<'_>,
) -> Result<AtAbsence> {
    if !holding.holds() {
        return Ok(AtAbsence::Retire);
    }
    let opening = if execute {
        open_or_say(storage, txid, holding.road, ABSENCE_REASON, now).await?
    } else {
        crate::store::refusal_hold::would_open(storage.pool(), txid).await?
    };
    match opening {
        Opening::Opened(_) => Ok(AtAbsence::Held),
        Opening::AlreadyOpen => Ok(AtAbsence::Open),
        Opening::Ended(by, at) if by == EndedBy::Proof.as_str() => {
            ended_on_a_proof(storage, txid, (execute, now), at, proof).await
        }
        Opening::Ended(..) | Opening::NoInput => Ok(AtAbsence::Retire),
    }
}

/// A place's holding with the tracker's reading it asks a hold that ended
/// on a proof by: a bare [`Holding`] asks none.
#[derive(Clone, Copy)]
pub struct HoldingAt<'a>(pub Holding, pub ProofReading<'a>);

impl From<Holding> for HoldingAt<'_> {
    fn from(holding: Holding) -> Self {
        Self(holding, None)
    }
}

/// What the tracker's reading is asked by: the services and the tick's
/// options. `None` where a place has none to ask (the command's injected
/// seam): no reading, so no proof is read as standing.
pub type ProofReading<'a> = Option<(&'a dyn WalletServices, &'a TickOptions)>;

/// Whether the proof a hold ended on still stands: the store's transaction
/// `completed`, or the tracker's checked `mined` word with no fault (the
/// close step's own reading).
async fn proof_stands(storage: &StorageSqlx, txid: &str, proof: ProofReading<'_>) -> Result<bool> {
    let status = crate::store::refusal_hold::tx_status(storage.pool(), txid).await?;
    if status.as_deref() == Some("completed") {
        return Ok(true);
    }
    let Some((services, opts)) = proof else {
        return Ok(false);
    };
    let key = txid.to_ascii_lowercase();
    let pairs = [(key.clone(), None)];
    let readings = crate::tracker_host::read_creators(storage, services, opts, &pairs).await?;
    Ok(readings
        .get(&key)
        .is_some_and(|r| r.word == "mined" && r.fault.is_none() && r.offered()))
}

/// The definitive absence of a payment whose hold ended on a proof at
/// `earlier_end`: a proof that still stands keeps the payment as it is
/// (never retired, nothing opened); one that no longer stands opens the
/// hold again on the same row and logs `refusal_held` with `reopened` and
/// the earlier end. A dry run (`execute` false) writes nothing and creates
/// no table: it reads the store's `completed` alone (the tracker's reading
/// would create the tracker's tables) and answers held without it.
async fn ended_on_a_proof(
    storage: &StorageSqlx,
    txid: &str,
    (execute, now): (bool, i64),
    earlier_end: i64,
    proof: ProofReading<'_>,
) -> Result<AtAbsence> {
    if !execute {
        // The dry run reads the store's word alone: the tracker's reader
        // ensures its tables, and a dry run creates none.
        let status = crate::store::refusal_hold::tx_status(storage.pool(), txid).await?;
        return Ok(if status.as_deref() == Some("completed") {
            AtAbsence::Open
        } else {
            AtAbsence::Held
        });
    }
    if proof_stands(storage, txid, proof).await? {
        return Ok(AtAbsence::Open);
    }
    let Some(o) = crate::store::refusal_hold::reopen(storage, txid, now).await? else {
        return Ok(AtAbsence::Retire);
    };
    with_breaches(|logged| logged.forget(txid));
    tracing::warn!(
        marker = "refusal_held",
        txid,
        held_inputs = o.held_inputs,
        held_satoshis = o.held_satoshis,
        setting = "hold",
        reopened = true,
        earlier_end,
        "refused payment held again: the proof its hold ended on no longer stands, and it is \
         absent everywhere; its inputs stay locked until its proof, a competitor's checked proof \
         or the operator (bsv-wallet release-held {txid} --execute)"
    );
    Ok(AtAbsence::Held)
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

/// What one run of the close step did. A step that fails part way keeps
/// what it did before the fault: the ends it made and the holds still open.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CloseReport {
    /// Holds still open after the step.
    pub open: usize,
    /// Their held satoshis.
    pub open_satoshis: i64,
    /// The holds the step read open, by txid: the record's, whoever
    /// opened them and whatever time they were stamped with.
    pub read_open: Vec<String>,
    /// Holds this step ended, with what ended them.
    pub ended: Vec<(String, EndedBy)>,
    /// Open holds whose payment is `failed` by another road, or gone.
    pub breaches: Vec<String>,
}

impl CloseReport {
    /// The holds this step read open that `seen` (the txids the previous
    /// step read open) did not hold: the holds opened since, counted from
    /// the record, so a hold another process stamped before the previous
    /// step ran and wrote after it is counted once.
    #[must_use]
    pub fn opened_since(&self, seen: &std::collections::HashSet<String>) -> usize {
        self.read_open.iter().filter(|t| !seen.contains(*t)).count()
    }

    /// The served pass's clause, empty when no hold is open, opened or
    /// ended: `; refusal holds: O open (S sats), a opened, e ended`.
    #[must_use]
    pub fn clause(&self, opened: usize) -> String {
        if self.open == 0 && opened == 0 && self.ended.is_empty() {
            return String::new();
        }
        format!(
            "; refusal holds: {} open ({} sats), {opened} opened, {} ended",
            self.open,
            self.open_satoshis,
            self.ended.len()
        )
    }

    /// Start the step over `holds`, every one open.
    fn start(&mut self, holds: &[OpenHold]) {
        self.open = holds.len();
        self.open_satoshis = holds.iter().map(|h| h.held_satoshis).sum();
        self.read_open = holds.iter().map(|h| h.txid.clone()).collect();
    }

    /// `hold` ended by `by`: no longer open.
    fn ended(&mut self, hold: &OpenHold, by: EndedBy) {
        self.open = self.open.saturating_sub(1);
        self.open_satoshis -= hold.held_satoshis;
        self.ended.push((hold.txid.clone(), by));
        with_breaches(|logged| logged.forget(&hold.txid));
    }
}

/// Open a hold on `txid` (the payment's inputs, as the store marks them
/// spent by it) and log `refusal_held` at warn. `None` when nothing was
/// recorded: a hold row was there already, or the payment holds no input
/// ([`open_or_say`] says which).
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
    Ok(open_or_say(storage, txid, road, reason, now)
        .await?
        .opened())
}

/// [`open`], answering what the open found ([`Opening`]).
///
/// # Errors
///
/// A failed read or write.
pub async fn open_or_say(
    storage: &StorageSqlx,
    txid: &str,
    road: Road,
    reason: &str,
    now: i64,
) -> Result<Opening> {
    let opening =
        crate::store::refusal_hold::open(storage, txid, road.as_str(), reason, now).await?;
    if let Opening::Opened(o) = &opening {
        tracing::warn!(
            marker = "refusal_held",
            txid,
            road = road.as_str(),
            held_inputs = o.held_inputs,
            held_satoshis = o.held_satoshis,
            setting = "hold",
            "refused payment held: its coins stay locked until its proof, a competitor's checked \
             proof or the operator (bsv-wallet release-held {txid} --execute)"
        );
    }
    Ok(opening)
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

/// End the open hold of `member`, a held payment retired as a member of
/// `root`, a root of ours a competitor's checked proof killed: `competitor`,
/// and `refusal_hold_ended` names the root.
async fn end_under_root(storage: &StorageSqlx, member: &str, root: &str, now: i64) -> Result<bool> {
    let by = EndedBy::Competitor.as_str();
    let ended = crate::store::refusal_hold::end(storage, member, by, now).await?;
    if ended {
        tracing::warn!(
            marker = "refusal_hold_ended",
            txid = member,
            ended_by = by,
            root,
            "refused payment's hold ended: a competitor's checked proof killed the root it spends"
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

crate::log_once::memory! {
    /// Each held payment's words the breach line last logged.
    fn with_breaches: (Option<String>, Option<String>)
}

/// Log `hold`'s breach, once a hold a process and again only when the
/// payment's words change.
fn log_breach(hold: &OpenHold) {
    let words = (hold.tx_status.clone(), hold.req_status.clone());
    if !with_breaches(|logged| logged.newly(&hold.txid, words)) {
        return;
    }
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
    let mut report = CloseReport::default();
    close_into(storage, services, opts, now, &mut report).await?;
    Ok(report)
}

/// [`close_ended`] into `report`, which keeps what the step did before a
/// fault (the served pass's report of a step that fails part way).
///
/// # Errors
///
/// As [`close_ended`].
pub async fn close_into<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    now: i64,
    report: &mut CloseReport,
) -> Result<()> {
    let holds = open_holds(storage.pool()).await?;
    report.start(&holds);
    let mut live = Vec::new();
    for hold in holds {
        match word_of(&hold) {
            Word::Ends(by) => {
                if end(storage, &hold.txid, by, now).await? {
                    report.ended(&hold, by);
                }
            }
            Word::Live => live.push(hold),
            Word::Stays => {}
            Word::Breach => {
                let root = crate::store::refusal_hold::dead_root_of(storage.pool(), &hold.txid);
                match root.await? {
                    Some(root) if end_under_root(storage, &hold.txid, &root, now).await? => {
                        report.ended(&hold, EndedBy::Competitor);
                    }
                    Some(_) => {}
                    None => {
                        log_breach(&hold);
                        report.breaches.push(hold.txid.clone());
                    }
                }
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
                report.ended(&hold, EndedBy::Proof);
            }
        }
    }
    Ok(())
}

/// The share of the default basket at which the served pass logs the open
/// holds at error: a quarter.
pub const HELD_SHARE_ALARM: (u64, u64) = (1, 4);

/// Whether `held` satoshis are at least [`HELD_SHARE_ALARM`] of `basket`
/// (the default basket's spendable sum plus `held`); never with none held.
#[must_use]
pub fn past_share(held: u64, basket: u64) -> bool {
    let (part, whole) = HELD_SHARE_ALARM;
    held > 0 && u128::from(held) * u128::from(whole) >= u128::from(basket) * u128::from(part)
}

/// How often the error line at the share is logged again while the held
/// sum stays past it: an hour.
pub const SHARE_LINE_EVERY_SECS: i64 = 3_600;

crate::log_once::memory! {
    /// When the error line at the share was last logged (unix seconds),
    /// under the one subject [`SHARE`]: none while the sum is under it.
    fn with_share: i64
}

/// The share line's one subject in its memory.
const SHARE: &str = "share";

/// The served pass's error line at the share: when the open holds' sum `S`
/// is at least a quarter of the default basket as it stands (`B`, its
/// spendable sum, less any coin an open hold lists, plus `S`), log
/// `refusal_holds_share` at error when the sum crosses the share, then once
/// [`SHARE_LINE_EVERY_SECS`] while it stays past it; the pass that finds it
/// back under the share logs `refusal_holds_under_share` at info, once.
/// Answers whether it logged the error line; with no hold open the basket
/// is not read. `GET /health`'s `pastShare` says the state at every read.
///
/// # Errors
///
/// A failed read of the basket.
pub async fn alarm_at_share(storage: &StorageSqlx, report: &CloseReport, now: i64) -> Result<bool> {
    let held = u64::try_from(report.open_satoshis).unwrap_or(0);
    let basket = if report.open == 0 || held == 0 {
        0
    } else {
        crate::store::refusal_hold::basket_beside_holds(storage.pool()).await? + held
    };
    let last = with_share(|m| m.last(SHARE).copied());
    if !past_share(held, basket) {
        if last.is_some() {
            with_share(|m| m.forget(SHARE));
            tracing::info!(
                marker = "refusal_holds_under_share",
                open = report.open,
                held_satoshis = held,
                basket_satoshis = basket,
                "refused payments hold less than a quarter of the default basket again"
            );
        }
        return Ok(false);
    }
    if last.is_some_and(|at| now - at < SHARE_LINE_EVERY_SECS) {
        return Ok(false);
    }
    with_share(|m| m.newly(SHARE, now));
    tracing::error!(
        marker = "refusal_holds_share",
        open = report.open,
        held_satoshis = held,
        basket_satoshis = basket,
        share = "1/4",
        "refused payments hold {held} of {basket} sats of the default basket, a quarter or \
         more: bsv-wallet actions --held; each stays until its proof, a competitor's checked \
         proof or bsv-wallet release-held"
    );
    Ok(true)
}

/// The upgrade pass's reason for a row it holds.
pub const UPGRADE_REASON: &str =
    "retired before the hold setting; its inputs were waiting for the re-check";

/// What one run of the upgrade pass did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpgradeReport {
    /// The rows it held.
    pub held: Vec<String>,
    /// Skipped: a parent of ours they spend is `failed`.
    pub below_a_failed_parent: Vec<String>,
    /// Skipped: their request's history carries no refusal note.
    pub no_refusal_hint: Vec<String>,
    /// Not held: no input left once the terminal spent ones are out.
    pub no_input_left: Vec<String>,
}

impl UpgradeReport {
    /// The pass's line, `refusal_hold_upgrade`: at warn when it held a row,
    /// else at info.
    fn log(&self) {
        let (held, parent, hint, empty) = (
            self.held.len(),
            self.below_a_failed_parent.len(),
            self.no_refusal_hint.len(),
            self.no_input_left.len(),
        );
        let words = "refusal holds: the upgrade pass over the payments retired before the hold \
                     setting whose inputs were waiting for the re-check";
        if held > 0 {
            tracing::warn!(
                marker = "refusal_hold_upgrade",
                held,
                below_a_failed_parent = parent,
                no_refusal_hint = hint,
                no_input_left = empty,
                "{words}"
            );
        } else {
            tracing::info!(
                marker = "refusal_hold_upgrade",
                held,
                below_a_failed_parent = parent,
                no_refusal_hint = hint,
                no_input_left = empty,
                "{words}"
            );
        }
    }
}

/// The upgrade pass, once a store and under `hold` alone: every payment of
/// ours retired before the hold setting (`failed`, its request `invalid`,
/// no proof on record, an input spent by it and not spendable) is held by
/// the road `upgrade` with [`UPGRADE_REASON`], skipping a row below a failed
/// parent of ours and a row whose request carries no refusal note, and
/// leaving out each input the locked-input re-check found spent for good.
/// The marker `refusal_hold_meta('upgrade_pass')` is then written, which
/// creates the record's tables on a store with nothing to hold. `None`
/// (nothing read, nothing written) under `release` or once marked.
///
/// # Errors
///
/// A failed read or write.
pub async fn upgrade_pass(
    storage: &StorageSqlx,
    coins: RefusedPaymentCoins,
    now: i64,
) -> Result<Option<UpgradeReport>> {
    let pool = storage.pool();
    if !matches!(coins, RefusedPaymentCoins::Hold)
        || crate::store::refusal_hold::upgrade_marked(pool).await?
    {
        return Ok(None);
    }
    let mut report = UpgradeReport::default();
    let mut candidates = Vec::new();
    for row in crate::store::refusal_hold::retired_awaiting_recheck(pool).await? {
        if crate::retire_guard::proof_present(pool, &row.txid).await? {
            continue;
        }
        if row.failed_parent {
            report.below_a_failed_parent.push(row.txid);
        } else if !row.refusal_hint {
            report.no_refusal_hint.push(row.txid);
        } else {
            candidates.push(row.txid);
        }
    }
    let (held, empty) =
        crate::store::refusal_hold::hold_upgraded(storage, &candidates, UPGRADE_REASON, now)
            .await?;
    report.held = held.into_iter().map(|(txid, _)| txid).collect();
    report.no_input_left = empty;
    report.log();
    Ok(Some(report))
}

/// What the upgrade pass would hold on a store it has not run on, read
/// without a write (the dry runs of `cleanup-abandoned` and
/// `reconcile-broadcasts`), so an operator can read it on a copy of a store
/// before an upgrade.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpgradePreview {
    /// The rows it would hold, with their held inputs and satoshis.
    pub would_hold: Vec<(String, Opened)>,
    /// What it would skip or leave out, as [`UpgradeReport`] names them.
    pub skipped: UpgradeReport,
}

impl UpgradePreview {
    /// The satoshis it would hold.
    #[must_use]
    pub fn satoshis(&self) -> i64 {
        self.would_hold.iter().map(|(_, o)| o.held_satoshis).sum()
    }

    /// The dry run's lines: the count and sum, then each row.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "  Upgrade pass (dry run, nothing written): it would hold {} payment(s) retired \
             before the hold setting, {} sats",
            self.would_hold.len(),
            self.satoshis()
        )];
        for (txid, o) in &self.would_hold {
            out.push(format!(
                "    would hold: {txid} ({} sats in {} input(s))",
                o.held_satoshis, o.held_inputs
            ));
        }
        out
    }

    /// `--json`'s `upgradePass` key.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = self
            .would_hold
            .iter()
            .map(|(txid, o)| {
                serde_json::json!({"txid": txid, "heldInputs": o.held_inputs,
                    "heldSatoshis": o.held_satoshis})
            })
            .collect();
        serde_json::json!({
            "dryRun": true,
            "wouldHold": rows,
            "satoshis": self.satoshis(),
            "belowAFailedParent": self.skipped.below_a_failed_parent,
            "noRefusalHint": self.skipped.no_refusal_hint,
            "noInputLeft": self.skipped.no_input_left,
        })
    }
}

/// The upgrade pass read without a write: what [`upgrade_pass`] would hold
/// under `coins` now. `None` under `release`, once the pass's marker is on
/// record, or when it would hold nothing (the dry run's answer is then as
/// before).
///
/// # Errors
///
/// A failed read.
pub async fn upgrade_preview(
    storage: &StorageSqlx,
    coins: RefusedPaymentCoins,
) -> Result<Option<UpgradePreview>> {
    let pool = storage.pool();
    if !matches!(coins, RefusedPaymentCoins::Hold)
        || crate::store::refusal_hold::upgrade_marked(pool).await?
    {
        return Ok(None);
    }
    let mut preview = UpgradePreview::default();
    let mut candidates = Vec::new();
    for row in crate::store::refusal_hold::retired_awaiting_recheck(pool).await? {
        if crate::retire_guard::proof_present(pool, &row.txid).await? {
            continue;
        }
        if row.failed_parent {
            preview.skipped.below_a_failed_parent.push(row.txid);
        } else if !row.refusal_hint {
            preview.skipped.no_refusal_hint.push(row.txid);
        } else {
            candidates.push(row.txid);
        }
    }
    let (held, empty) = crate::store::refusal_hold::would_hold_upgraded(pool, &candidates).await?;
    preview.would_hold = held;
    preview.skipped.no_input_left = empty;
    Ok((!preview.would_hold.is_empty()).then_some(preview))
}

/// [`upgrade_preview`] for a command's dry run (`run` false), under the
/// configuration's `REFUSED_PAYMENT_COINS`; a fault is logged at warn and
/// answers none.
pub async fn preview_when(
    run: bool,
    storage: &StorageSqlx,
    config: &crate::config::Config,
) -> Option<UpgradePreview> {
    if run {
        return None;
    }
    match upgrade_preview(storage, config.host.refused_payment_coins).await {
        Ok(preview) => preview,
        Err(e) => {
            tracing::warn!(error = %e, "refusal holds: the upgrade pass's preview was not read");
            None
        }
    }
}

/// [`upgrade_at_start`] when `run` (a command's `--execute`), under the
/// configuration's `REFUSED_PAYMENT_COINS`.
pub async fn upgrade_when(run: bool, storage: &StorageSqlx, config: &crate::config::Config) {
    if run {
        upgrade_at_start(storage, config.host.refused_payment_coins).await;
    }
}

/// [`upgrade_pass`] at a command's start: a fault is logged at warn and the
/// command goes on (the next start runs the pass again, as nothing marked it).
pub async fn upgrade_at_start(storage: &StorageSqlx, coins: RefusedPaymentCoins) {
    let now = chrono::Utc::now().timestamp();
    if let Err(e) = upgrade_pass(storage, coins, now).await {
        tracing::warn!(error = %e, "refusal holds: the upgrade pass failed; it runs again at the next start");
    }
}

/// The start line of `serve` and `daemon`: with any open hold, warn
/// `refusal_holds_open`, `M refused payment(s) held, S sats: bsv-wallet
/// actions --held`. Answers the count and sum it logged; with no hold, or
/// a failed read (logged at warn), none and no line.
pub async fn log_open_at_start(storage: &StorageSqlx) -> Option<(usize, u64)> {
    match crate::store::refusal_hold::open_sum(storage.pool()).await {
        Ok((0, _)) => None,
        Ok((open, sats)) => {
            tracing::warn!(
                marker = "refusal_holds_open",
                open,
                held_satoshis = sats,
                "{open} refused payment(s) held, {sats} sats: bsv-wallet actions --held"
            );
            Some((open, sats))
        }
        Err(e) => {
            tracing::warn!(error = %e, "refusal holds: the open holds were not read at start");
            None
        }
    }
}
