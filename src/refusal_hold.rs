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
//! 2. `competitor`: another transaction beat the payment, and its checked
//!    proof is at the spend depth ([`crate::competitor_depth::Judge`]).
//!
//! A payment beaten by a competitor (its request `doubleSpend`, the word the
//! library's competitor door writes) is held by the road `beaten`, whatever
//! held it before: its hold lists every coin that it and all that is built on
//! it spend ([`crate::store::refusal_hold::beaten`]). While the competitor is
//! short of the depth no road opens one of them: the gate, `balance` and the
//! 402 read the hold and not the coin's column. Where no proof of the
//! competitor is found the asking stops at its bound and the hold stays open
//! for the operator (`REFUSED_PAYMENT_COINS=hold`), or ends (`release`).
//!
//! A held payment found `failed` by any other road, or gone from the store,
//! is an invariant breach: the row
//! stays open and the pass logs `refusal_hold_breach` at error, once a hold
//! a process and again only when the payment's words change
//! ([`crate::log_once`]).
//! A row of road `upgrade` was `failed` before it was
//! held, so that word alone is no breach for it. One whose payment has been
//! recorded beaten since (its request `doubleSpend`) is judged as any other
//! road's: it waits for its competitor and ends with it at the depth. And so
//! does a hold of any road, whatever the wallet library says of its payment,
//! while that payment's row keeps a competitor's proof and is not `mined`
//! ([`judged_first`]).

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use crate::config::RefusedPaymentCoins;
use crate::store::refusal_hold::beaten::judged_first;
pub use crate::store::refusal_hold::{is_held, open_holds, OpenHold, Opened, Opening};
use crate::tracker_host::TickOptions;

pub mod beaten;
mod preview;
pub mod release;
pub use preview::{hold_preview, preview_when, HoldPreview};
#[cfg(test)]
mod tests;

/// The reason places 1 and 2 record for the definitive absence: the
/// broadcaster's own negative and every voting chain index's clean 404.
pub const ABSENCE_REASON: &str = "refused by the broadcaster, absent from every chain index";

/// The reason the served `createAction` records ([`Road::CreateAction`]):
/// the payment is absent where it was asked for, and a broadcaster that
/// received its bytes did not answer that it keeps nothing: it gave no
/// answer, or said that another transaction spends the same coin.
pub const UNANSWERED_REASON: &str =
    "a broadcaster that received it may still hold it; absent from the broadcaster asked and every chain index";

/// The reason any road records for a payment a broadcaster contends: it is
/// neither refused nor absent.
pub const CONTENDED_REASON: &str =
    "a broadcaster says that another transaction spends the same coin, and may still hold it \
     beside that one; one of the two will be mined";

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
    /// Retired as before (`release`, or a payment that nobody may hold and
    /// that no hold is opened for).
    Retire,
    /// Neither held nor retired, under either value: a broadcaster keeps it
    /// and may still get it mined, and no hold is opened (`release`, a
    /// payment that holds no input of ours, or a row whose hold ended).
    Kept,
}

/// A place's step on the definitive absence of `txid`, a payment no
/// broadcaster took: under `release` nothing, and the place retires as
/// before; under `hold` a hold is opened. A row another caller opened
/// after the place's [`is_held`] read is an open hold ([`AtAbsence::Open`]),
/// never a retire. A payment that holds no input of ours, and that nobody may
/// hold, has nothing to hold, and the place retires it as under `release`. A dry run
/// (`execute` false) reads what the execute would find and writes nothing.
///
/// Never [`AtAbsence::Retire`] where a broadcaster's last word on record is
/// that it keeps the payment ([`release::kept_on_record`]): the absence was
/// answered by the one broadcaster asked, and that word may be another's.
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
    let kept = release::kept_on_record(storage, txid).await?;
    let reason = match kept {
        Some(release::Why::Contending) => CONTENDED_REASON,
        _ => holding.road.reason(),
    };
    let at = hold_for(storage, txid, (holding, reason), (execute, now), proof).await?;
    Ok(unless_kept(at, kept.is_some()))
}

/// A place's step on a payment the broadcaster asked says it contends
/// ([`crate::broadcast_verify::BroadcastVerification::Contended`]): held under
/// `hold`, and never retired under either value.
///
/// # Errors
///
/// A failed read or write.
pub async fn hold_contended(
    storage: &StorageSqlx,
    txid: &str,
    holding: Holding,
    execute: bool,
    now: i64,
    proof: ProofReading<'_>,
) -> Result<AtAbsence> {
    let why = (holding, CONTENDED_REASON);
    let at = hold_for(storage, txid, why, (execute, now), proof).await?;
    Ok(unless_kept(at, true))
}

/// `at`, a retire turned into [`AtAbsence::Kept`] for a payment a broadcaster
/// `kept`.
const fn unless_kept(at: AtAbsence, kept: bool) -> AtAbsence {
    match at {
        AtAbsence::Retire if kept => AtAbsence::Kept,
        at => at,
    }
}

/// The hold of `txid` opened with `reason` where `holding` holds, and what
/// was found.
async fn hold_for(
    storage: &StorageSqlx,
    txid: &str,
    (holding, reason): (Holding, &str),
    (execute, now): (bool, i64),
    proof: ProofReading<'_>,
) -> Result<AtAbsence> {
    if !holding.holds() {
        return Ok(AtAbsence::Retire);
    }
    let opening = if execute {
        open_or_say(storage, txid, holding.road, reason, now).await?
    } else {
        crate::store::refusal_hold::would_open(storage.pool(), txid).await?
    };
    match opening {
        Opening::Opened(_) => Ok(AtAbsence::Held),
        Opening::AlreadyOpen => Ok(AtAbsence::Open),
        Opening::Ended(by, at) if by == EndedBy::Proof.as_str() => {
            let at = ended_on_a_proof(storage, txid, (execute, now), at, proof).await?;
            // One that spends no coin of ours is held as any such payment is.
            match at {
                AtAbsence::Retire => {
                    hold_the_unanswered(storage, txid, (holding, reason), (execute, now)).await
                }
                at => Ok(at),
            }
        }
        Opening::Ended(..) | Opening::NoInput => {
            hold_the_unanswered(storage, txid, (holding, reason), (execute, now)).await
        }
    }
}

/// The step on a payment that no hold opens for the ordinary way: it spends no
/// coin of ours, or the operator ended its hold and it was posted since. Where
/// a broadcaster may still hold it, it is held all the same, on its row and
/// with what its bytes spend of ours, so that nothing retires it and
/// `release-held` ends it; otherwise there is nothing to wait for.
async fn hold_the_unanswered(
    storage: &StorageSqlx,
    txid: &str,
    (holding, reason): (Holding, &str),
    (execute, now): (bool, i64),
) -> Result<AtAbsence> {
    use crate::retire_guard::{by_its_words, MayBeMined};
    if by_its_words(storage, txid).await? != Some(MayBeMined::MayBeHeld) {
        return Ok(AtAbsence::Retire);
    }
    if !execute {
        return Ok(AtAbsence::Held);
    }
    let road = holding.road.as_str();
    let opened = crate::store::refusal_hold::open_by_bytes(storage, txid, (road, reason), now);
    let Some(held) = opened.await? else {
        return Ok(AtAbsence::Open);
    };
    with_breaches(|logged| logged.forget(txid));
    tracing::warn!(
        marker = "refusal_held",
        txid,
        held_inputs = held.held_inputs,
        held_satoshis = held.held_satoshis,
        road,
        "refused payment held: a broadcaster that received it did not answer that it keeps \
         nothing; it stands until its proof, a competitor's checked proof or the operator \
         (bsv-wallet release-held {txid} --execute)"
    );
    Ok(AtAbsence::Held)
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
    /// The guard's own opener, over a payment that had failed already
    /// ([`crate::retire_guard::hold_the_keeper`]); an earlier prerelease's upgrade
    /// pass, whose word it is.
    Upgrade,
    /// Another transaction beat the payment.
    Beaten,
    /// The served `createAction`: its post drew no accepting word, the
    /// payment was found absent, and a broadcaster that received the bytes
    /// had not answered a definitive refusal
    /// ([`crate::server::broadcast_follow_up`]).
    CreateAction,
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
            Self::Beaten => crate::store::refusal_hold::beaten::BEATEN,
            Self::CreateAction => "createAction",
        }
    }

    /// The words a hold opened by this road on an absence records.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::CreateAction => UNANSWERED_REASON,
            _ => ABSENCE_REASON,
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

    /// Start the step over `holds`, every one open, which keep `sum`
    /// satoshis.
    fn start(&mut self, holds: &[OpenHold], sum: i64) {
        self.open = holds.len();
        self.open_satoshis = sum;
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
pub async fn end_hold(
    storage: &StorageSqlx,
    txid: &str,
    ended_by: EndedBy,
    now: i64,
) -> Result<bool> {
    let ended = crate::store::refusal_hold::end_hold(storage, txid, ended_by.as_str(), now).await?;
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
/// `root` (or `root` itself), a root of ours a competitor's checked proof
/// killed, on what the root's row kept when that one was judged
/// ([`crate::store::refusal_hold::end_by_competitor`]): `competitor`, and
/// `refusal_hold_ended` names the root.
///
/// # Errors
///
/// A failed read or write.
pub async fn end_under_root(
    storage: &StorageSqlx,
    member: &str,
    (root, judged): (&str, &crate::tracker_host::beaten::Beaten),
    now: i64,
) -> Result<bool> {
    let by = EndedBy::Competitor.as_str();
    let on = (root, judged);
    crate::retire_guard::door::before_its_hold_ends(storage, member).await?;
    let ended = crate::store::refusal_hold::end_by_competitor(storage, member, on, now).await?;
    if ended {
        crate::retire_guard::door::on_offer::after_a_road(storage).await;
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
    /// It stays open, nothing to say (an upgrade row's `failed`, its
    /// request not `doubleSpend`).
    Stays,
    /// Another transaction beat it: how deep that one is decides.
    Beaten,
    /// The payment is `failed` by another road, or gone: a breach.
    Breach,
}

fn word_of(hold: &OpenHold) -> Word {
    match (hold.tx_status.as_deref(), hold.req_status.as_deref()) {
        (Some("completed"), _) => Word::Ends(EndedBy::Proof),
        (Some(_), _) if hold.road == Road::Beaten.as_str() => Word::Beaten,
        // An upgrade row was failed before it was held. Recorded beaten
        // since, it is no longer only that: [`close_breached`] judges it by
        // its competitor, as it judges every other road's.
        (Some("failed"), request)
            if hold.road == Road::Upgrade.as_str() && request != Some("doubleSpend") =>
        {
            Word::Stays
        }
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
        "{}",
        breach_words(hold)
    );
}

/// The breach line's words for `hold`: a payment left `failed` with its
/// request `sending` is a release that met a post (`release-held` refused
/// it `sending` after the retire), and says so; any other is failed by a
/// road other than its hold's ends.
fn breach_words(hold: &OpenHold) -> &'static str {
    if hold.tx_status.as_deref() == Some("failed") && hold.req_status.as_deref() == Some("sending")
    {
        "a held payment reads failed with its request sending: a release that met a post; its \
         hold stands"
    } else {
        "a held payment is failed by a road other than its hold's ends; its hold stays open"
    }
}

/// Whether a released hold's payment is alive again: its transaction reads
/// a word other than `failed`, or its request one other than `invalid` (a
/// competitor's `doubleSpend` is a death, not a post).
fn alive_again(hold: &OpenHold) -> bool {
    hold.tx_status.as_deref().is_some_and(|t| t != "failed")
        || hold
            .req_status
            .as_deref()
            .is_some_and(|r| r != "invalid" && r != "doubleSpend")
}

/// Open again every hold of `released` (ended `operator`, with the time of
/// that end) whose payment is alive again: a post that went out after its
/// release. The same row, the inputs it listed, `opened_at` now; one line
/// at error each. A hold whose payment stays failed is left as it is.
/// Answers the holds opened again, as open holds.
async fn reopen_posted_after_release(
    storage: &StorageSqlx,
    released: Vec<(OpenHold, i64)>,
    now: i64,
) -> Result<Vec<OpenHold>> {
    let mut reopened = Vec::new();
    for (hold, earlier_end) in released {
        // The setting's end of a hold retired nothing: no post is later than it.
        let by_setting = hold.reason == crate::store::refusal_hold::beaten::LET_GO_BY_SETTING;
        if by_setting || !alive_again(&hold) {
            continue;
        }
        if !crate::store::refusal_hold::reopen_released(storage, &hold.txid, now).await? {
            continue;
        }
        with_breaches(|logged| logged.forget(&hold.txid));
        tracing::error!(
            marker = "refusal_hold_reopened_after_release",
            txid = %hold.txid,
            tx_status = hold.tx_status.as_deref().unwrap_or("none"),
            req_status = hold.req_status.as_deref().unwrap_or("none"),
            reopened = true,
            earlier_end,
            "refused payment held again: it was posted after the operator released it; its \
             inputs stay locked until its proof, a competitor's checked proof or the operator"
        );
        reopened.push(OpenHold {
            opened_at: now,
            ..hold
        });
    }
    Ok(reopened)
}

/// The close step: read every open hold and end it on evidence alone
/// (the module's list). The same read names every hold the operator ended,
/// whenever it ended (the hold's whole life): one whose payment is alive again
/// is opened again ahead of them ([`reopen_posted_after_release`]), and a
/// payment found beaten since is held first ([`beaten::open`]). Ahead of
/// both, a hold that ended on a competitor's block now gone is opened again
/// ([`crate::competitor_depth::watch`]). A
/// store without the record's tables answers an empty report and creates
/// none; a store with no live hold asks the tracker nothing.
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
    crate::competitor_depth::watch(storage, services, opts, now).await?;
    beaten::open(storage, now).await?;
    crate::retire_guard::judge_by_the_setting(storage, opts.refused_coins).await?;
    let read = crate::store::refusal_hold::holds_to_close(storage.pool());
    let (mut holds, released) = read.await?;
    holds.extend(reopen_posted_after_release(storage, released, now).await?);
    report.start(&holds, open_satoshis(storage).await?);
    settle(storage, services, (opts, now), holds, report).await?;
    // Whether or not a hold ended: a payment's proof, met since the last pass, has
    // the wallet library turn its outputs on, and a failed one may spend them.
    crate::retire_guard::door::on_offer::after_a_road(storage).await;
    if report.open > 0 || !report.ended.is_empty() {
        report.open_satoshis = open_satoshis(storage).await?;
    }
    Ok(())
}

/// End each of the open `holds` its evidence ends, each by its word
/// ([`word_of`]): the one path of the close step and of a spending command's
/// round ([`beaten::close_before_spend`]). A hold of another road than `beaten`
/// whose payment's row keeps a competitor's proof beside a word that is not
/// `mined` is judged by that proof first, whatever the wallet library says of
/// the payment ([`judged_first`]): the proof ends it at the depth, and is let go
/// when its block is gone. Its road's own judgement then runs in the same step.
/// The hold keeps its road and the coins it lists.
async fn settle<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    (opts, now): (&TickOptions, i64),
    holds: Vec<OpenHold>,
    report: &mut CloseReport,
) -> Result<()> {
    let (mut live, mut beaten, mut breached) = (Vec::new(), Vec::new(), Vec::new());
    let mut proven = Vec::new();
    for hold in holds {
        let on_the_road = hold.road == Road::Beaten.as_str();
        let mut waits = !on_the_road && judged_first(storage.pool(), &hold.txid).await?;
        if waits {
            if close_by(storage, services, (opts, now), &hold, &hold.txid, report).await? {
                continue;
            }
            waits = judged_first(storage.pool(), &hold.txid).await?;
        }
        match word_of(&hold) {
            Word::Ends(by) => {
                if end_hold(storage, &hold.txid, by, now).await? {
                    report.ended(&hold, by);
                } else if on_the_road {
                    // Its row keeps a competitor's proof and does not say
                    // `mined`: that proof is looked at first.
                    beaten.push(hold.clone());
                    proven.push((hold, by));
                }
            }
            Word::Live => live.push(hold),
            Word::Beaten => {
                // Beaten while it was live: its own proof may still come.
                if hold.tx_status.as_deref() != Some("failed") {
                    live.push(hold.clone());
                }
                beaten.push(hold);
            }
            // Beaten, and its competitor short of the depth: no breach, and
            // no other payment's competitor ends it.
            Word::Breach | Word::Stays if waits => {}
            Word::Breach | Word::Stays => breached.push(hold),
        }
    }
    // Ahead of the others: a payment held as refused under a beaten one is
    // let go only once that one's own hold is.
    beaten::close(storage, services, opts, now, beaten, report).await?;
    for (hold, by) in proven {
        if end_hold(storage, &hold.txid, by, now).await? {
            report.ended(&hold, by);
        }
    }
    for hold in breached {
        close_breached(storage, services, opts, now, &hold, report).await?;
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
            if mined && end_hold(storage, &hold.txid, EndedBy::Proof, now).await? {
                report.ended(&hold, EndedBy::Proof);
            }
        }
    }
    Ok(())
}

/// The satoshis every open hold keeps, a coin two holds list counted once.
async fn open_satoshis(storage: &StorageSqlx) -> Result<i64> {
    let (_, sats) = crate::store::refusal_hold::open_sum(storage.pool()).await?;
    Ok(i64::try_from(sats).unwrap_or(i64::MAX))
}

/// A held payment `failed` by another road, or gone: when beaten payments of
/// ours it is built on took it down, it waits for their competitors and ends
/// with the first that lets it go, since any one of them keeps it from being
/// mined: one that is held, or whose competitor does not end the hold now, is
/// passed over for the next (#818). One beaten itself before this version
/// first opened the store, whose hold is left what it was (the upgrade pass's
/// too), waits for its own. Anything else is a breach, but a payment that had
/// failed before it was held ([`Word::Stays`]).
async fn close_breached<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    now: i64,
    hold: &OpenHold,
    report: &mut CloseReport,
) -> Result<()> {
    let pool = storage.pool();
    let beaten = hold.req_status.as_deref() == Some("doubleSpend");
    let roots = if beaten {
        vec![hold.txid.clone()]
    } else {
        crate::store::refusal_hold::dead_roots_of(pool, &hold.txid).await?
    };
    if roots.is_empty() && !matches!(word_of(hold), Word::Stays) {
        log_breach(hold);
        report.breaches.push(hold.txid.clone());
    }
    for root in &roots {
        if !beaten && is_held(pool, root).await? {
            continue;
        }
        if close_by(storage, services, (opts, now), hold, root, report).await? {
            break;
        }
    }
    Ok(())
}

/// End `hold` by the competitor of the beaten payment `beaten` (its own, or
/// the one it is built on) where that one lets it go ([`beaten::end_judged`]).
/// Answers whether it did.
async fn close_by<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    (opts, now): (&TickOptions, i64),
    hold: &OpenHold,
    beaten: &str,
    report: &mut CloseReport,
) -> Result<bool> {
    let at = u64::try_from(now).unwrap_or(0);
    let mut judge = crate::competitor_depth::Judge::begin(storage, services, opts, at).await?;
    let stands = judge.stands(beaten).await;
    beaten::end_judged(storage, stands, opts, (hold, beaten), now, report).await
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
                "refused and beaten payments hold less than a quarter of the default basket again"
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
        "refused and beaten payments hold {held} of {basket} sats of the default basket, a \
         quarter or more: bsv-wallet actions --held; each stays until its proof, a competitor's \
         checked proof at SPEND_DEPTH or bsv-wallet release-held"
    );
    Ok(true)
}

/// The start line of `serve` and `daemon`: with any open hold, warn
/// `refusal_holds_open`, `M refused or beaten payment(s) held, S sats:
/// bsv-wallet actions --held`. Answers the count and sum it logged; with no hold, or
/// a failed read (logged at warn), none and no line.
pub async fn log_open_at_start(storage: &StorageSqlx) -> Option<(usize, u64)> {
    match crate::store::refusal_hold::open_sum(storage.pool()).await {
        Ok((0, _)) => None,
        Ok((open, sats)) => {
            tracing::warn!(
                marker = "refusal_holds_open",
                open,
                held_satoshis = sats,
                "{open} refused or beaten payment(s) held, {sats} sats: bsv-wallet actions --held"
            );
            Some((open, sats))
        }
        Err(e) => {
            tracing::warn!(error = %e, "refusal holds: the open holds were not read at start");
            None
        }
    }
}
