//! The operator's end of a hold, `bsv-wallet release-held`: the dry run
//! and the five steps of `--execute`, in their order.
//!
//! 1. The close step ([`super::close_ended`]): a proof present (the store's
//!    `completed` or the tracker's checked `mined` word) closes the row
//!    `proof` and frees nothing.
//!    A hold of any road whose payment's row keeps a competitor's checked
//!    proof is refused `below_depth` here, live or failed, as is a refused
//!    payment whose coin the open hold of a beaten one keeps too;
//!    `not_answered` before an ask for that proof was answered. With no proof
//!    standing the
//!    operator may release it: a payment already `failed` skips steps 3 and
//!    4, which ask about an absence that is not its reason.
//! 2. The request reads `sending`, or the wallet library's post record says
//!    a post is in flight in this process: refused.
//! 3. A broadcaster took it since it was held
//!    ([`crate::retire_guard::broadcaster_took`], or a take on the post
//!    record): refused. Then who may still hold it ([`unanswered_post`]): the
//!    post record says who, and nobody ends the wait at once. A broadcaster
//!    that only ever stays silent is this wallet's to judge, for the record
//!    never does: until an offer made one age threshold after the post it
//!    left unanswered has gone unanswered too, refused `post_unanswered`. For
//!    a live payment alone: one already `failed` is never offered again, so
//!    it has no such offer to wait for.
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
use bsv_wallet_toolbox::storage::{PostAnswer, PostRecord};
use bsv_wallet_toolbox::{PoisonOutcome, StorageSqlx, WalletServices};

use super::{EndedBy, OpenHold, Road};
use crate::broadcast_reconcile::{
    classify, retire_never_announced, unanswered, Guarded, Probe, RetireAct,
};
use crate::broadcast_verify::{
    BroadcastVerifier, ChainIndexAnswer, NetworkEvidence, PresenceReport,
};
use crate::server::post_word::answers::{self, Unanswered, NOBODY};
use crate::store::refusal_hold::Claim;
use crate::tracker_host::TickOptions;

/// What the dry run prints after the hold.
pub const RELEASE_WARNING: &str = "Anyone who holds this payment's bytes can still post it. \
     If it is mined after these coins are spent again, the later spend fails. Release only a \
     payment you know was never handed over, or one its recipient has given up.";

/// What the dry run prints for every hold: who asks for the payment's proof
/// once it is released.
pub const RELEASE_ASKING: &str = "After a release the wallet goes on asking for this payment's \
     proof only while `bsv-wallet daemon` runs; under `serve` nothing asks.";

/// What the dry run prints for a payment a broadcaster never answered:
/// that broadcaster may still hold it, and what follows if it is mined after
/// the release.
#[must_use]
pub fn unanswered_warning(silent: &[Unanswered]) -> String {
    let who = names(silent);
    let who = if who == NOBODY {
        "This wallet has no record of what a broadcaster answered when this payment was posted, \
         and one may still hold it"
            .to_string()
    } else {
        format!("{who} received this payment and never answered, and may still hold it")
    };
    format!(
        "{who}. If it is mined \
         after the release, the wallet takes it back, and a payment made meanwhile with a freed \
         coin is beaten. If you pay the same person again with other coins and this one is mined \
         too, they have been paid twice."
    )
}

/// The silent broadcasters' names, in the order the record names them.
fn names(silent: &[Unanswered]) -> String {
    let names: Vec<&str> = silent.iter().map(|s| s.broadcaster.as_str()).collect();
    names.join(", ")
}

/// Whether the held payment is failed already: retired, or ended by a
/// competitor. The wallet never offers such a payment again.
fn already_failed(hold: &OpenHold) -> bool {
    hold.tx_status.as_deref() == Some("failed")
}

/// The broadcasters that may still hold the held payment. Who they are is the
/// wallet library's post record's word ([`PostRecord::left`], by which its
/// `abortAction` refuses); since when each has been silent is on the notes of
/// the posts, for the record keeps no time. None where the record says that
/// nobody holds it.
///
/// A payment posted by a version from before the record has the notes alone:
/// for a live payment a request that is gone, or a history that does not read
/// or records no post, is a post nobody answered, made when the hold opened
/// ([`answers::unanswered_since_held`]); for one already failed it says
/// nothing ([`answers::unanswered`]). Reads only, and creates no table.
///
/// # Errors
///
/// A failed read.
pub async fn unanswered_post(storage: &StorageSqlx, hold: &OpenHold) -> Result<Vec<Unanswered>> {
    let found = crate::store::request_history(storage.pool(), &hold.txid).await?;
    let history = found.map(|(history, _)| history).unwrap_or_default();
    let posts = crate::retire_guard::post_record(storage, &hold.txid).await?;
    Ok(match posts.filter(|posts| posts.written_as_leaving) {
        Some(posts) => may_hold(&posts, answers::unanswered(&history, &hold.txid)),
        None if already_failed(hold) => answers::unanswered(&history, &hold.txid),
        None => answers::unanswered_since_held(&history, &hold.txid, hold.opened_at),
    })
}

/// Who may hold a payment by its post record `posts`, each with the times of
/// its silence in `silent`, the notes' word. One the notes have no silence of
/// has no times, so only its answer to a later offer, or its silence there
/// and one age on, ends the wait for it.
fn may_hold(posts: &PostRecord, mut silent: Vec<Unanswered>) -> Vec<Unanswered> {
    if !posts.may_have_left() {
        return Vec::new();
    }
    let untimed = |broadcaster: &str| Unanswered {
        broadcaster: broadcaster.to_string(),
        since: None,
        asked_again: None,
    };
    let holding: Vec<&str> = posts
        .answers
        .iter()
        .filter(|one| !one.keeps_nothing)
        .map(|one| one.broadcaster.as_str())
        .collect();
    if holding.is_empty() {
        // Every one on record refused, and a later post has not reported: the
        // notes say whom that post left silent, or nobody knows.
        if silent.is_empty() {
            silent.push(untimed(NOBODY));
        }
        return silent;
    }
    // A refusal the record knows and the notes do not (an explorer's answer
    // reads `error` there) is no silence.
    silent.retain(|one| holding.contains(&one.broadcaster.as_str()));
    for name in holding {
        if !silent.iter().any(|one| one.broadcaster == name) {
            silent.push(untimed(name));
        }
    }
    silent
}

/// What the dry run prints after [`RELEASE_WARNING`]: a release cannot be
/// undone.
pub const RELEASE_FINAL: &str = "A release cannot be undone: the payment is failed by it, \
     and its one way back is its own proof.";

/// What the dry run prints for the hold of a beaten payment, in place of
/// [`RELEASE_WARNING`].
pub const BEATEN_WARNING: &str = "Another transaction beat this payment. While a proof of that \
     one stands short of SPEND_DEPTH blocks this command refuses, and once it is that deep the \
     hold ends by itself. Where no proof of it stands, this payment or the one that beat it may \
     still be mined: if either is after these coins are spent again, the later spend fails.";

/// The words before a release for a hold of `road`.
#[must_use]
pub fn warning(road: &str) -> &'static str {
    if road == Road::Beaten.as_str() {
        BEATEN_WARNING
    } else {
        RELEASE_WARNING
    }
}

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
    /// This process has a post of it out, by the wallet library's post
    /// record, whatever the request reads.
    InFlight,
    /// The payment read again after the retire is not retired: a post took
    /// it up while the release ran. `(transaction, request)` as they read.
    PostedWhileReleasing(String, String),
    /// A broadcaster took it since it was held: what took it.
    Taken(String),
    /// It is known now: the verifier's words.
    Seen(String),
    /// Not absent everywhere at this moment: the verifier's words.
    NotAbsent(String),
    /// This payment (it, or one whose hold keeps a coin of it too) was
    /// beaten by another transaction, and that one is not at the spend depth
    /// yet.
    BelowDepth(String),
    /// It was beaten, and no answered ask for the proof of the transaction
    /// that beat it is on record since.
    NotAsked,
    /// A status source did not answer for it (or holds it as an orphan):
    /// which, in words. The library retires nothing until every one answers.
    Unanswered(String),
    /// A broadcaster that received the payment's bytes never answered, and
    /// no offer made one age threshold after that post has gone unanswered
    /// too: who, when the unanswered post was made (unix seconds, where the
    /// record has a time) and the age threshold in seconds.
    PostUnanswered(String, Option<i64>, u64),
}

impl Refusal {
    /// The refusal's code, as `--json` carries it.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoHold => "no_hold",
            Self::Sending | Self::InFlight | Self::PostedWhileReleasing(..) => "sending",
            Self::Taken(_) => "taken",
            Self::Seen(_) => "seen",
            Self::NotAbsent(_) => "not_absent",
            Self::BelowDepth(_) => "below_depth",
            Self::Unanswered(_) | Self::NotAsked => "not_answered",
            Self::PostUnanswered(..) => "post_unanswered",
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
            Self::InFlight => format!(
                "release-held refused: a post of {txid} is in flight. Its hold stays; run \
                 release-held again after the post's word"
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
            Self::BelowDepth(payment) if payment.eq_ignore_ascii_case(txid) => format!(
                "release-held refused: another transaction beat {txid}, and that one is not at \
                 this wallet's spend depth yet (SPEND_DEPTH): its block can still be replaced. \
                 Its hold stays, and ends by itself when it is"
            ),
            Self::BelowDepth(payment) => format!(
                "release-held refused: a coin of {txid} is held by payment {payment} too, which \
                 another transaction beat, and that one is not at this wallet's spend depth yet \
                 (SPEND_DEPTH): its block can still be replaced. Its hold stays; run \
                 release-held again when it is"
            ),
            Self::NotAsked => format!(
                "release-held refused: whether the transaction that beat {txid} is mined has not \
                 been answered yet. Its hold stays; run release-held again in ten minutes"
            ),
            Self::Unanswered(words) => format!(
                "release-held refused: whether {txid} is still on the network could not be read \
                 from every status source ({words}). Its hold stays; run release-held again when \
                 each one answers"
            ),
            Self::PostUnanswered(who, since, age) => {
                let when = since
                    .and_then(|at| chrono::DateTime::from_timestamp(at, 0))
                    .map(|at| at.format("%Y-%m-%dT%H:%M:%SZ").to_string());
                let (why, after, still) = if who == NOBODY {
                    let why = format!(
                        "this wallet has no record of what a broadcaster answered when {txid} \
                         was posted, and one may still hold it"
                    );
                    let after = when.unwrap_or_else(|| "that post".to_string());
                    (why, after, String::new())
                } else {
                    let at = when.map(|at| format!(" at {at}")).unwrap_or_default();
                    let why = format!(
                        "{who} received {txid}{at} and never answered, and may still hold it"
                    );
                    (why, "that post".to_string(), format!(", still with no answer from {who}"))
                };
                format!(
                    "release-held refused: {why}. Its hold stays. It can be released once the \
                     payment has been offered again at least {age} seconds after \
                     {after}{still}: `bsv-wallet daemon` offers it again on its schedule and \
                     `bsv-wallet tick` once when an offer is due; `serve` never offers it. Then \
                     run release-held again"
                )
            }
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
        let already = already_failed(&hold);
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
            "the payment was already failed when this run found it"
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
            road = %hold.road,
            "held payment's hold ended by the operator (bsv-wallet release-held): {found}; \
             its coins are returned on the retire's rules"
        );
        Ok(Verdict::Released(hold))
    }

    /// Steps 2 to 4: a post in flight, a broadcaster's take since the hold,
    /// anything short of the definitive absence asked again now.
    async fn before_the_retire(&self, hold: &OpenHold) -> Result<Option<Refusal>> {
        let txid = hold.txid.as_str();
        // Or beaten before this version first opened the store, its hold still
        // the refused payment's.
        let beaten =
            hold.road == Road::Beaten.as_str() || hold.req_status.as_deref() == Some("doubleSpend");
        if let Some(refusal) = self.short_of_the_depth(txid, beaten).await? {
            return Ok(Some(refusal));
        }
        let posts = crate::retire_guard::post_record(self.storage, txid).await?;
        if hold.req_status.as_deref() == Some("sending") {
            return Ok(Some(Refusal::Sending));
        }
        if posts.as_ref().is_some_and(|posts| posts.in_flight) {
            return Ok(Some(Refusal::InFlight));
        }
        // Its word came from a competitor, not from an absence: a
        // broadcaster may have taken it, and an index may know it.
        let ended_by_a_competitor = beaten && already_failed(hold);
        if !ended_by_a_competitor
            && crate::retire_guard::broadcaster_took(self.storage.pool(), txid).await?
        {
            return Ok(Some(Refusal::Taken(self.taken_words(hold).await?)));
        }
        if ended_by_a_competitor {
            return Ok(None);
        }
        if let Some(taker) = posts.as_ref().and_then(taker) {
            return Ok(Some(Refusal::Taken(format!(
                "the record of its posts: {taker} took it"
            ))));
        }
        // Whatever road held it: a broadcaster that never answered the post
        // of a live payment may still hold it. One already failed is never
        // offered again, so nothing could lift the wait.
        if !already_failed(hold) {
            if let Some(refusal) = self.post_unanswered(hold).await? {
                return Ok(Some(refusal));
            }
        }
        let presence = self.verifier.verify_report(txid).await;
        let words = presence_words(&presence);
        Ok(match classify(&presence) {
            Probe::Fatal => None,
            Probe::Chain(_) | Probe::Absent | Probe::Held => Some(Refusal::Seen(words)),
            Probe::Refused | Probe::Inconclusive => Some(Refusal::NotAbsent(words)),
        })
    }

    /// The guard on a live payment whose post a broadcaster never answered: it
    /// is not released until one age threshold (`TRACKER_AGE_SECS`) has
    /// passed since the unanswered post and an offer made since then has
    /// gone unanswered by that broadcaster too
    /// ([`Unanswered::asked_again_after`]). A broadcaster that has answered
    /// a definitive refusal since is no longer silent, and one that took the
    /// payment is refused `taken` ahead of this.
    async fn post_unanswered(&self, hold: &OpenHold) -> Result<Option<Refusal>> {
        let age = self.tick.age_threshold;
        let mut waiting = unanswered_post(self.storage, hold).await?;
        waiting.retain(|silent| !silent.asked_again_after(age));
        // The post the wait runs from: the latest of theirs.
        let since = waiting.iter().filter_map(|silent| silent.since).max();
        Ok((!waiting.is_empty()).then(|| Refusal::PostUnanswered(names(&waiting), since, age)))
    }

    /// Nothing is released while a competitor's checked proof stands short of
    /// the depth: this payment's own, whatever road holds it, or that of a
    /// beaten payment whose open hold keeps a coin of this one too. Nor before
    /// one was asked for, nor while the ask made since one was let go has no
    /// answer.
    async fn short_of_the_depth(&self, txid: &str, beaten: bool) -> Result<Option<Refusal>> {
        let row = crate::tracker_host::beaten::read(self.storage, txid).await?;
        if row.proof.is_some() {
            return Ok(Some(Refusal::BelowDepth(txid.to_string())));
        }
        if row.asks == 0 && (beaten || row.next_at.is_some()) {
            return Ok(Some(Refusal::NotAsked));
        }
        if beaten {
            return Ok(None);
        }
        let pool = self.storage.pool();
        let other = crate::store::refusal_hold::beaten::holds_a_coin_of(pool, txid).await?;
        Ok(other.map(Refusal::BelowDepth))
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
        };
        match retire_never_announced(storage, services, txid, &dry).await? {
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

/// The broadcaster whose word kept on the post record is a take.
fn taker(posts: &PostRecord) -> Option<&str> {
    let took = |one: &&PostAnswer| one.answer.as_deref() == Some("success");
    posts
        .answers
        .iter()
        .find(took)
        .map(|one| one.broadcaster.as_str())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A post record of `answers`: each broadcaster, its word (`None`,
    /// silent) and whether it keeps nothing.
    fn record(unanswered: bool, answers: &[(&str, Option<&str>, bool)]) -> PostRecord {
        PostRecord {
            txid: "aa".repeat(32),
            written_as_leaving: true,
            unanswered,
            in_flight: false,
            answers: answers
                .iter()
                .map(|(broadcaster, answer, keeps_nothing)| PostAnswer {
                    broadcaster: (*broadcaster).to_string(),
                    answer: answer.map(str::to_string),
                    keeps_nothing: *keeps_nothing,
                })
                .collect(),
        }
    }

    fn silent(broadcaster: &str) -> Unanswered {
        Unanswered {
            broadcaster: broadcaster.to_string(),
            since: Some(100),
            asked_again: Some(900),
        }
    }

    /// The record says who, the notes since when; and where the two do not
    /// meet the wait stands.
    #[test]
    fn who_may_hold_a_payment_is_the_records_word_and_since_when_the_notes() {
        let noted = || vec![silent("Arcade"), silent("WoC")];
        let refused = [("Arcade", Some("465"), true), ("WoC", Some("error"), true)];

        // Every one refused: nobody, whatever the notes say.
        assert!(may_hold(&record(false, &refused), noted()).is_empty());

        // One fault: that one alone, with the notes' times.
        let fault = [("Arcade", Some("465"), true), ("WoC", Some("error"), false)];
        assert_eq!(may_hold(&record(false, &fault), noted()), [silent("WoC")]);

        // One the notes know nothing of has no times: no age lifts it.
        let held = may_hold(&record(false, &fault), Vec::new());
        assert_eq!(names(&held), "WoC");
        assert!(!held[0].asked_again_after(0));

        // Every one refused once, and a later post never reported: whom the
        // notes say it left silent, or nobody known, and no age lifts that.
        assert_eq!(may_hold(&record(true, &refused), noted()), noted());
        let held = may_hold(&record(true, &refused), Vec::new());
        assert_eq!(names(&held), NOBODY);
        assert!(!held[0].asked_again_after(0));
    }

    #[test]
    fn a_take_on_the_post_record_names_its_broadcaster() {
        let took = [
            ("Arcade", Some("465"), true),
            ("WoC", Some("success"), false),
        ];
        assert_eq!(taker(&record(false, &took)), Some("WoC"));
        let fault = [("Arcade", Some("465"), true), ("WoC", Some("error"), false)];
        assert_eq!(taker(&record(false, &fault)), None);
    }
}
