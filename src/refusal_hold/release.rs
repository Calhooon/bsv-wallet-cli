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
//!    record): refused. Then who may still hold it, and since when
//!    ([`may_hold`]); where nobody may, there is no wait. A broadcaster that
//!    never lets the payment go is this wallet's to judge, for the record
//!    never does: until an offer made one age threshold after the latest
//!    moment the bytes may have reached it has gone unanswered too, refused
//!    `post_unanswered`. For a live payment alone: one already `failed` is
//!    never offered again, so it has no such offer to wait for.
//! 4. The definitive absence asked again now
//!    ([`BroadcastVerifier::verify_report`], read as place 1 reads it):
//!    anything but the broadcaster's own negative (its refusal, or its answer
//!    that it has no such transaction) beside every voting chain index's
//!    clean 404, the one verdict every road retires on, is refused, its word that it contends the payment
//!    with another among them (the verdict's own reading).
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

use anyhow::{Context, Result};
use bsv_wallet_toolbox::storage::{PostAnswer, PostRecord};
use bsv_wallet_toolbox::{PoisonOutcome, PoisonReport, StorageSqlx, WalletServices};

use super::{EndedBy, OpenHold, Road};
use crate::broadcast_reconcile::{
    classify, retire_judged, retire_never_announced, unanswered, Guarded, Probe, RetireAct,
};
use crate::broadcast_verify::{
    BroadcastVerification, BroadcastVerifier, ChainIndexAnswer, NetworkEvidence, PresenceReport,
};
use crate::retire_guard::{door, MayBeMined};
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

/// Why a broadcaster may still hold a payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// It took the payment.
    Took,
    /// It received the payment and gave no answer about it.
    Silent,
    /// It answered that another transaction spends the same coin, and did not
    /// say that it let the payment go: ARC and Arcade keep it contending.
    Contending,
    /// It answered that a parent is missing, and did not say that it let the
    /// payment go: ARC and Arcade keep it until the parent comes.
    Orphaned,
    /// A post nobody reported may have reached it, whatever it said before.
    Unreported,
}

/// A broadcaster that may still hold a payment ([`may_hold`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MayHold {
    /// Its name; since when it may have held the payment, unanswered or by
    /// its own word; and the last offer it left unanswered.
    pub wait: Unanswered,
    /// Why it may.
    pub why: Why,
}

/// The broadcasters waited for for one reason, as a sentence names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waits {
    /// Why they may hold the payment.
    pub why: Why,
    /// Their names.
    pub who: String,
    /// The latest moment the bytes may have reached one of them (unix
    /// seconds, where the record has a time).
    pub since: Option<i64>,
}

impl Waits {
    /// `waiting` by its reasons, each in the order it is first met.
    #[must_use]
    pub fn of(waiting: &[MayHold]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for MayHold { wait, why } in waiting {
            if let Some(same) = out.iter_mut().find(|one| one.why == *why) {
                same.who = format!("{}, {}", same.who, wait.broadcaster);
                same.since = same.since.max(wait.since);
            } else {
                out.push(Self {
                    why: *why,
                    who: wait.broadcaster.clone(),
                    since: wait.since,
                });
            }
        }
        out
    }

    /// Why `payment` is waited for, in words.
    fn says(&self, payment: &str) -> String {
        let who = &self.who;
        let at = words_of(self.since).map_or_else(String::new, |at| format!(" at {at}"));
        if who == NOBODY {
            return format!(
                "this wallet has no record of what a broadcaster answered when {payment} was \
                 posted, and one may still hold it"
            );
        }
        match self.why {
            Why::Took => format!("{who} took {payment}{at}, and it may be mined"),
            Why::Silent => {
                format!("{who} received {payment}{at} and never answered, and may still hold it")
            }
            Why::Contending => format!(
                "{who} answered{at} that another transaction spends the same coin as {payment}, \
                 and may still hold {payment} beside it"
            ),
            Why::Orphaned => format!(
                "{who} answered{at} that a transaction {payment} is built on is missing, and may \
                 still hold {payment} until it comes"
            ),
            Why::Unreported => format!(
                "a post of {payment}{at} has no report of what was answered: {who} may have \
                 received it then, and may still hold it"
            ),
        }
    }
}

/// `at` as a refusal prints it.
fn words_of(at: Option<i64>) -> Option<String> {
    let at = chrono::DateTime::from_timestamp(at?, 0)?;
    Some(at.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// Who may still hold `payment` and why, by name: the one wording of it, for
/// the dry run, `actions` and what a payer is told.
#[must_use]
pub fn who_may_hold(waiting: &[MayHold], payment: &str) -> String {
    let untimed = Waits::of(waiting)
        .into_iter()
        .map(|one| Waits { since: None, ..one });
    let who: Vec<String> = untimed.map(|one| one.says(payment)).collect();
    who.join("; ")
}

/// What the dry run prints for a payment a broadcaster may still hold: which
/// and why, and what follows if it is mined after the release.
#[must_use]
pub fn may_hold_warning(waiting: &[MayHold]) -> String {
    let who = who_may_hold(waiting, "this payment");
    // The one sentence that starts with a small letter of its own.
    let mut letters = who.chars();
    let first = letters
        .next()
        .filter(|_| who.starts_with("this ") || who.starts_with("a post"));
    let who = first.map_or_else(
        || who.clone(),
        |first| format!("{}{}", first.to_ascii_uppercase(), letters.as_str()),
    );
    format!(
        "{who}. If it is mined \
         after the release, the wallet takes it back, and a payment made meanwhile with a freed \
         coin is beaten. If you pay the same person again with other coins and this one is mined \
         too, they have been paid twice."
    )
}

/// Whether the held payment is failed already: retired, or ended by a
/// competitor. The wallet never offers such a payment again.
fn already_failed(hold: &OpenHold) -> bool {
    hold.tx_status.as_deref() == Some("failed")
}

/// Whether another transaction beat the held payment: by its hold's road, or,
/// beaten before this version first opened the store, by its request's word.
fn by_a_competitor(hold: &OpenHold) -> bool {
    hold.road == Road::Beaten.as_str() || hold.req_status.as_deref() == Some("doubleSpend")
}

/// The broadcasters that may still hold the payment `txid`, by [`may_hold`]:
/// the one judgment, asked by `release-held` of a held payment (`held`, its
/// hold) and by the served `createAction`'s follow-up of one just posted
/// (`None`), which it retires at once only where there are none.
///
/// A payment posted by a version from before the wallet library's post record
/// has the notes of its posts alone. For a live held payment a request that is
/// gone, or a history that does not read or records no post, is a post nobody
/// answered, made when the hold opened ([`answers::unanswered_since_held`]);
/// for one already failed it says nothing ([`answers::unanswered`]). With no
/// hold the notes clear a payment only where they say that every broadcaster
/// plainly refused it ([`answers::every_broadcaster_refused`]). Reads only,
/// and creates no table.
///
/// # Errors
///
/// A failed read.
pub async fn may_hold_now(
    storage: &StorageSqlx,
    txid: &str,
    held: Option<&OpenHold>,
) -> Result<Vec<MayHold>> {
    let found = crate::store::request_history(storage.pool(), txid).await?;
    let history = found.map(|(history, _)| history).unwrap_or_default();
    let record = crate::retire_guard::post_record(storage, txid).await?;
    if let Some(record) = record.filter(|record| record.written_as_leaving) {
        return Ok(may_hold(&record, &answers::posts(&history, txid)));
    }
    let word = crate::store::refusal_hold::tx_status(storage.pool(), txid).await?;
    let silent = match held {
        Some(hold) if already_failed(hold) => answers::unanswered(&history, txid),
        Some(hold) => answers::unanswered_since_held(&history, txid, hold.opened_at),
        None if answers::every_broadcaster_refused(&history, txid) => Vec::new(),
        None if word.as_deref() == Some("failed") => answers::unanswered(&history, txid),
        None => vec![Unanswered {
            broadcaster: NOBODY.to_string(),
            since: None,
            asked_again: None,
        }],
    };
    let why = Why::Silent;
    Ok(silent
        .into_iter()
        .map(|wait| MayHold { wait, why })
        .collect())
}

/// Whether a broadcaster keeps `txid` by its own last word on this wallet's
/// record, and which word: that another transaction spends the same coin
/// ([`Why::Contending`]) or that a parent is missing ([`Why::Orphaned`]).
/// Such a word stands until that broadcaster refuses a later post, whatever
/// a post nobody reported or another broadcaster says since. Silence is no
/// such word: [`may_hold_now`] judges it. A payment from before the library's
/// post record has its notes alone, which do not keep the two words apart
/// ([`Why::Silent`] then). Reads only, and creates no table.
///
/// # Errors
///
/// A failed read.
pub async fn kept_on_record(storage: &StorageSqlx, txid: &str) -> Result<Option<Why>> {
    // The library keeps the words on the request's history: with none there is
    // no word to read.
    let history = crate::store::history_of(storage.pool(), txid).await?;
    let history = history.unwrap_or_default();
    if matches!(history.trim(), "" | "{}") {
        return Ok(None);
    }
    let record = crate::retire_guard::post_record(storage, txid).await?;
    if let Some(record) = record.filter(|record| record.written_as_leaving) {
        let kept = record.answers.iter().filter(|one| !one.keeps_nothing);
        let words: Vec<Why> = kept.filter_map(word_kept).collect();
        let contending = words.iter().find(|why| **why == Why::Contending);
        return Ok(contending.or_else(|| words.first()).copied());
    }
    let last = answers::posts(&history, txid).pop();
    Ok(last
        .filter(|post| !post.holds.is_empty())
        .map(|_| Why::Silent))
}

/// The word by which a broadcaster says that it keeps a payment, on the post
/// record's `answer`: `None` for any other.
fn word_kept(answer: &PostAnswer) -> Option<Why> {
    match answer.answer.as_deref() {
        Some("doubleSpend") => Some(Why::Contending),
        Some("orphanMempool") => Some(Why::Orphaned),
        _ => None,
    }
}

/// Who may still hold a payment, and since when: the one rule a release waits
/// by. `record` is the wallet library's post record, `noted` the posts on the
/// request's notes, which alone carry times.
///
/// WHO. Every broadcaster whose last answer on record is not that it keeps
/// nothing: it holds the payment, or that is not known, or it was silent. And
/// where a post has not been reported since the last report, every broadcaster
/// this wallet has posted to: that post may have reached any of them,
/// whatever each said before. One that has given no answer of its own since
/// such a post stays, though another's answer has been reported.
///
/// SINCE WHEN. For each, the latest moment the bytes may have reached it
/// ([`answers::silence_of`]): its silence since its last refusal, or the last
/// post nobody reported, or its last word that it keeps the payment,
/// whichever is latest. No silence from before that moment counts. An offer
/// one age on that it refuses or leaves unanswered ends the wait; one it
/// answers with the same word, or that is not reported, starts it again.
///
/// Where the two do not say, the wait stands: a post nobody reported that
/// left no note has no time. A stored silence and such a post read the same on
/// the record (`unanswered`), and there only the notes tell them apart.
fn may_hold(record: &PostRecord, noted: &[answers::Post]) -> Vec<MayHold> {
    // Nobody has reported since `at`, so nothing was asked again.
    let unreported = |name: &str, at: Option<i64>| MayHold {
        wait: Unanswered {
            broadcaster: name.to_string(),
            since: at,
            asked_again: None,
        },
        why: Why::Unreported,
    };
    let noted_names = answers::named(noted);
    let a_silence_is_stored = record.answers.iter().any(|one| one.answer.is_none());
    let last = noted.last().filter(|post| post.answers.is_empty());
    if record.in_flight || (record.unanswered && (last.is_some() || !a_silence_is_stored)) {
        let recorded = record.answers.iter().map(|one| one.broadcaster.as_str());
        let mut names: Vec<&str> = recorded.collect();
        for name in noted_names {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if names.is_empty() {
            names.push(NOBODY);
        }
        let at = last.and_then(|post| post.at);
        return names.into_iter().map(|name| unreported(name, at)).collect();
    }
    let kept = record.answers.iter().filter(|one| !one.keeps_nothing);
    let mut out: Vec<MayHold> = kept
        .map(|one| MayHold {
            wait: answers::silence_of(noted, &one.broadcaster).unwrap_or_else(|| Unanswered {
                broadcaster: one.broadcaster.clone(),
                since: None,
                asked_again: None,
            }),
            why: if took(one) {
                Why::Took
            } else {
                word_kept(one).unwrap_or(Why::Silent)
            },
        })
        .collect();
    // Reported since, but not by these: their last answer is older than a
    // post nobody reported.
    for name in noted_names {
        let own = |post: &answers::Post| post.answers.iter().any(|(one, _)| one == name);
        let mut since = noted.iter().rev().take_while(|post| !own(post));
        if let Some(post) = since.find(|post| post.answers.is_empty()) {
            out.retain(|one| one.wait.broadcaster != name);
            out.push(unreported(name, post.at));
        }
    }
    out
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
    /// A status source has this older payment, which it is built on: the
    /// library retires nothing of their set.
    OlderSeen(String),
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
    /// A broadcaster may still hold the payment, and no offer made one age
    /// threshold after its bytes last reached it has been refused or left
    /// unanswered: who and why, and the age threshold in seconds.
    PostUnanswered(Vec<Waits>, u64),
    /// This payment, which is built on it, may still be mined with it, and has
    /// an end of its own that comes first.
    MayBeMinedAbove(String),
    /// An earlier failed payment, this one or one it is built on, spends a coin
    /// of it too and may still be mined, and why.
    KeptBeside(String, MayBeMined),
}

impl Refusal {
    /// The payment that has to end first, where it has an end of its own.
    #[must_use]
    pub fn waits_for(&self) -> Option<&str> {
        match self {
            Self::MayBeMinedAbove(newer) => Some(newer),
            Self::KeptBeside(keeper, why) if why.ends_on_its_own() => Some(keeper),
            _ => None,
        }
    }

    /// The refusal's code, as `--json` carries it.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoHold => "no_hold",
            Self::Sending | Self::InFlight | Self::PostedWhileReleasing(..) => "sending",
            Self::Taken(_) => "taken",
            Self::Seen(_) | Self::OlderSeen(_) => "seen",
            Self::NotAbsent(_) => "not_absent",
            Self::BelowDepth(_) => "below_depth",
            Self::Unanswered(_) | Self::NotAsked => "not_answered",
            Self::PostUnanswered(..) | Self::MayBeMinedAbove(_) => "post_unanswered",
            Self::KeptBeside(_, why) if why.ends_on_its_own() => "post_unanswered",
            Self::KeptBeside(..) => "taken",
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
            Self::OlderSeen(older) => format!(
                "release-held refused: a status source has {older}, an older payment that {txid} \
                 is built on, in a mempool or on chain. Nothing is released and its hold stays; \
                 run release-held again: it judges {txid} anew"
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
            Self::PostUnanswered(waits, age) => post_unanswered_words(txid, waits, *age),
            Self::MayBeMinedAbove(newer) => format!(
                "release-held refused: {newer}, which is built on {txid}, is held or may still be \
                 held by a broadcaster, and {txid} would be mined with it. Nothing is released and \
                 its hold stays; end {newer} first (bsv-wallet release-held {newer} --execute, \
                 once it is held), then run release-held again"
            ),
            Self::KeptBeside(keeper, why) => {
                let first = match why.ends_on_its_own() {
                    true => format!(
                        "end {keeper} first (bsv-wallet release-held {keeper} --execute, once it \
                         is held), then run release-held again"
                    ),
                    false => format!(
                        "only the network's word ends {keeper}: its proof, or that of a \
                         transaction that takes a coin of it"
                    ),
                };
                format!(
                    "release-held refused: a coin of {txid} is spent by an earlier failed payment \
                     too, and {keeper} may still be mined. Nothing is released and its hold \
                     stays; {first}"
                )
            }
        }
    }
}

/// The text of [`Refusal::PostUnanswered`]: why each is waited for, and what
/// ends the wait.
fn post_unanswered_words(txid: &str, waits: &[Waits], age: u64) -> String {
    let why: Vec<String> = waits.iter().map(|one| one.says(txid)).collect();
    let nobody = waits.iter().any(|one| one.who == NOBODY);
    let latest = words_of(waits.iter().filter_map(|one| one.since).max());
    let (after, still) = match waits {
        _ if nobody => (
            latest.unwrap_or_else(|| "that post".to_string()),
            String::new(),
        ),
        [Waits {
            why: Why::Silent,
            who,
            ..
        }] => (
            "that post".to_string(),
            format!(", still with no answer from {who}"),
        ),
        _ => {
            let who: Vec<&str> = waits.iter().map(|one| one.who.as_str()).collect();
            let after = latest.unwrap_or_else(|| "that post".to_string());
            let still = format!(
                ", that offer was refused or left unanswered by {}, and the payment is found \
                 absent at two status sources",
                who.join(", ")
            );
            (after, still)
        }
    };
    format!(
        "release-held refused: {}. Its hold stays. It can be released once the payment has been \
         offered again at least {age} seconds after {after}{still}: `bsv-wallet daemon` offers \
         it again on its schedule and `bsv-wallet tick` once when an offer is due; `serve` never \
         offers it. Then run release-held again",
        why.join("; ")
    )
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
            self.claim_failed(&hold, now).await?
        } else {
            self.retire(&txid, now).await?
        };
        if let Some(refusal) = refusal {
            return Ok(Verdict::Refused(refusal));
        }
        door::before_its_hold_ends(self.storage, &txid).await?;
        let made = already && hold.road != Road::Upgrade.as_str();
        let store = crate::store::refusal_hold::end_by_operator(self.storage, &txid, now, made);
        if !store.await? {
            return Ok(Verdict::Refused(Refusal::NoHold));
        }
        door::on_offer::after_a_road(self.storage).await;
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
        let beaten = by_a_competitor(hold);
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
        // Whatever road held it: a broadcaster may still hold a live payment. One already failed is never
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
            Probe::Contended | Probe::Refused | Probe::Inconclusive => {
                Some(Refusal::NotAbsent(words))
            }
        })
    }

    /// The guard on a live payment a broadcaster may still hold
    /// ([`may_hold`]): it is not released until an offer made one age
    /// threshold (`TRACKER_AGE_SECS`) after the bytes last reached that
    /// broadcaster has gone unanswered too
    /// ([`Unanswered::asked_again_after`]). One that has refused since is no
    /// longer waited for, and one that took the payment is refused `taken`
    /// ahead of this.
    async fn post_unanswered(&self, hold: &OpenHold) -> Result<Option<Refusal>> {
        let age = self.tick.age_threshold;
        let mut waiting = may_hold_now(self.storage, &hold.txid, Some(hold)).await?;
        waiting.retain(|one| !one.wait.asked_again_after(age));
        Ok((!waiting.is_empty()).then(|| Refusal::PostUnanswered(Waits::of(&waiting), age)))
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
        // One whose own competitor was let go waits for this one's release
        // instead: its hold stands on the coin until then.
        let pool = self.storage.pool();
        for other in crate::store::refusal_hold::beaten::holding_a_coin_of(pool, txid).await? {
            let row = crate::tracker_host::beaten::read(self.storage, &other).await?;
            if row.proof.is_some() || row.asks == 0 {
                return Ok(Some(Refusal::BelowDepth(other)));
            }
        }
        Ok(None)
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
    async fn retire(&self, txid: &str, now: i64) -> Result<Option<Refusal>> {
        let (storage, services) = (self.storage, self.services);
        let dry = RetireAct {
            execute: false,
            absence_minutes: self.absence_minutes,
            tick: self.tick,
        };
        let guarded = retire_never_announced(storage, services, txid, &dry).await?;
        let mut judged = None;
        for part in guarded.parts() {
            match part {
                Guarded::Kept { taken, why, .. } => {
                    return self.kept_by(&taken, why, now).await.map(Some)
                }
                Guarded::Unanswered(why) => return Ok(Some(Refusal::Unanswered(why))),
                Guarded::Ran(poison) if poison.outcome != PoisonOutcome::Retired => {
                    return Ok(Some(not_retired(txid, &poison)));
                }
                // The last one is the set's own.
                Guarded::Ran(poison) => judged = Some(poison),
                Guarded::Parted { .. } => {}
            }
        }
        let judged = judged.context("release-held: the guard named no set to retire")?;
        match claim(storage, txid).await? {
            Ok(prior) => self.retire_claimed(txid, judged, prior).await,
            Err(refusal) => Ok(Some(refusal)),
        }
    }

    /// The refusal for `keeper`, of the set, which may still be mined, and `why`.
    /// Where nothing would end that one, it is held here: the refusal says to
    /// release it first, or its competitor is asked for from now on.
    async fn kept_by(&self, keeper: &str, why: MayBeMined, now: i64) -> Result<Refusal> {
        crate::retire_guard::hold_the_keeper(self.storage, keeper, now).await?;
        Ok(kept_in_the_set(keeper, why))
    }

    /// Step 5 on a payment already `failed`: no retire, the same claim of
    /// its request ([`claim`]: a request reading `sending` is refused
    /// `sending`), then the payment read again ([`still_retired`]), so what
    /// is released reads `invalid` (or has no request) and `failed`
    /// afterwards. The guard is asked of what is built on it here, for no
    /// retire asks it, whatever ended it: that no proof of a competitor stands
    /// says nothing of whether this one may be mined. `Some` refusal when it
    /// releases nothing.
    async fn claim_failed(&self, hold: &OpenHold, now: i64) -> Result<Option<Refusal>> {
        let (storage, txid) = (self.storage, hold.txid.as_str());
        if let Some((above, why)) = crate::retire_guard::kept_above(storage, txid).await? {
            return self.kept_by(&above, why, now).await.map(Some);
        }
        if let Err(refusal) = claim(storage, txid).await? {
            return Ok(Some(refusal));
        }
        still_retired(storage, txid).await
    }

    /// The library's retire of the set the guard `judged`, over the claimed request (`prior` the word the claim took, `None` when it took
    /// none), then the payment read again in one read: retired only when its
    /// request reads `invalid` (or it has none) and its transaction `failed`.
    /// A post that took it up while the release ran is refused `sending`, its
    /// hold standing. A retire that faults, or retires nothing, gives the
    /// request its word back.
    async fn retire_claimed(
        &self,
        txid: &str,
        judged: PoisonReport,
        prior: Option<String>,
    ) -> Result<Option<Refusal>> {
        let storage = self.storage;
        let since = chrono::Utc::now();
        let poison = match self.library_retire(judged).await {
            Ok(Ok(poison)) => poison,
            Ok(Err((keeper, why))) => {
                if let Some(prior) = &prior {
                    crate::store::refusal_hold::unclaim_request(storage, txid, prior).await?;
                }
                return Ok(Some(Refusal::KeptBeside(keeper, why)));
            }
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
            return Ok(Some(not_retired(txid, &poison)));
        }
        still_retired(storage, txid).await
    }

    /// The library's retire of the set the guard `judged`
    /// ([`retire_judged`]; in test builds, the seam's fault in its place when
    /// one is set).
    async fn library_retire(
        &self,
        judged: PoisonReport,
    ) -> Result<Result<PoisonReport, door::Beside>> {
        #[cfg(test)]
        if crate::store::refusal_hold::seam::take(&judged.origin, |at| {
            at == crate::store::refusal_hold::seam::At::RetireFaults
        })
        .is_some()
        {
            anyhow::bail!("the test's retire fault");
        }
        retire_judged(self.storage, self.services, judged, None).await
    }
}

/// Whether the post record's `answer` is a take.
fn took(answer: &PostAnswer) -> bool {
    answer.answer.as_deref() == Some("success")
}

/// The broadcaster whose word kept on the post record is a take.
fn taker(posts: &PostRecord) -> Option<&str> {
    posts
        .answers
        .iter()
        .find(|one| took(one))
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
    crate::store::takes::save(storage, &[txid.to_string()]).await?;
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

/// The guard refused: `taken`, of the set, may still be mined, and `why`.
fn kept_in_the_set(taken: &str, why: MayBeMined) -> Refusal {
    if why.ends_on_its_own() {
        return Refusal::MayBeMinedAbove(taken.to_string());
    }
    Refusal::Taken(format!(
        "the retire's set holds {taken}, which a broadcaster took or still keeps"
    ))
}

/// The library's retire for `txid` did not retire: why, as a refusal.
fn not_retired(txid: &str, poison: &PoisonReport) -> Refusal {
    match &poison.outcome {
        PoisonOutcome::Alive if !poison.root.eq_ignore_ascii_case(txid) => {
            Refusal::OlderSeen(poison.root.clone())
        }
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
    let broadcaster = if report.verification == BroadcastVerification::Contended {
        "a broadcaster says that another transaction spends the same coin, and may still hold \
         this one beside it"
            .to_string()
    } else if report.broadcaster_fatal {
        "the broadcaster refused it".to_string()
    } else if report.broadcaster_absent {
        "the broadcaster has no such transaction".to_string()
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

    /// What a broadcaster said to one post in the table below.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Said {
        Refused,
        Holds,
        NotKnown,
        Silent,
    }

    /// What came after the first post.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Later {
        None,
        /// Offered again at [`LATER`], each answering as it did at first.
        Reported,
        /// Offered at [`LATER`] in a call that failed whole, on the notes.
        Unreported,
        /// The record's mark alone, made at [`LATER`]: no note, no time.
        Unnoted,
        InFlight,
    }

    const T: &str = "aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11";
    const ARCADE: &str = "ArcadeV2";
    const BITAILS: &str = "Bitails";
    /// The minute of the later post, and the age in minutes.
    const LATER: i64 = 5;
    const AGE: i64 = 10;

    /// The record and the notes of one payment, kept here by the wallet
    /// library's two rules (its `post_record.rs`, whose writer is private);
    /// through its own writers: `tests/prepared_cli/posts.rs`.
    struct Kept {
        record: PostRecord,
        notes: Vec<serde_json::Value>,
    }

    impl Kept {
        fn new() -> Self {
            Self {
                record: record(false, &[]),
                notes: Vec::new(),
            }
        }

        /// A post at `minute`: `said`, each broadcaster's answer, or `None`
        /// for a call that failed whole.
        fn post(&mut self, minute: i64, said: Option<&[(&str, Said)]>) {
            let at = chrono::DateTime::from_timestamp(minute * 60, 0).unwrap();
            let mut note = serde_json::json!({"what": answers::PROCESS_POST, "words": [],
                "when": at.to_rfc3339()});
            self.record.unanswered = true;
            if let Some(said) = said {
                let mut words = Vec::new();
                for (name, said) in said {
                    let (answer, status) = match said {
                        Said::Refused => (Some("465"), "465"),
                        Said::Holds => (Some("doubleSpend"), "rejected"),
                        Said::NotKnown => (Some("serviceError"), "error"),
                        Said::Silent => (None, "465"),
                    };
                    let about = if *said == Said::Silent { "0e" } else { T };
                    words.push(serde_json::json!({"name": name, "status": "error",
                        "txid_results": [{"txid": about, "status": status,
                            "double_spend": *said == Said::Holds,
                            "service_error": *said == Said::NotKnown}]}));
                    self.record.answers.retain(|one| one.broadcaster != *name);
                    self.record.answers.push(PostAnswer {
                        broadcaster: (*name).to_string(),
                        answer: answer.map(str::to_string),
                        keeps_nothing: *said == Said::Refused,
                    });
                }
                note["words"] = words.into();
                let silent = |one: &PostAnswer| one.answer.is_none();
                self.record.unanswered = self.record.answers.iter().any(silent);
            } else {
                note["serviceError"] = "timed out".into();
            }
            self.notes.push(note);
        }

        fn history(&self) -> String {
            serde_json::json!({ "notes": self.notes }).to_string()
        }

        /// Each that may hold it: its name, why, and the minute it is from.
        fn held(&self) -> Vec<(String, Why, Option<i64>)> {
            let held = may_hold(&self.record, &answers::posts(&self.history(), T));
            let minutes = |at: i64| at / 60;
            held.into_iter()
                .map(|one| (one.wait.broadcaster, one.why, one.wait.since.map(minutes)))
                .collect()
        }

        /// Whether the wait is over, by the rule here.
        fn lets_go(&self) -> bool {
            let age = (AGE * 60).unsigned_abs();
            may_hold(&self.record, &answers::posts(&self.history(), T))
                .iter()
                .all(|one| one.wait.asked_again_after(age))
        }

        /// Whether it was over on beta at `fb201a4b`, which read the notes
        /// alone (the reading a payment with no record still gets).
        fn beta_let_go(&self) -> bool {
            let age = (AGE * 60).unsigned_abs();
            answers::unanswered_since_held(&self.history(), T, 60)
                .iter()
                .all(|one| one.asked_again_after(age))
        }
    }

    /// The states of a payment Arcade refused at minute 0 and Bitails
    /// answered as the first column says, by what came after: who may hold it
    /// and since which minute; then the first minute, from the later post on,
    /// at which the wait is over here and on beta, the payment offered again
    /// each minute after it, Arcade refusing and Bitails not known. No row is
    /// earlier than beta. (Beta here reads a refusal wherever there is one;
    /// one the notes do not carry, an explorer's or a re-offer's, it took for
    /// a silence.)
    #[test]
    fn who_may_hold_a_payment_and_since_when_by_every_state() {
        use Later as L;
        use Said::{Holds, NotKnown, Refused, Silent};
        let own = |why, since| vec![(BITAILS.to_string(), why, Some(since))];
        let all = |since| {
            [ARCADE, BITAILS]
                .map(|name| (name.to_string(), Why::Unreported, since))
                .to_vec()
        };
        let table = [
            (Refused, L::None, vec![], Some(0), Some(0)),
            (Holds, L::None, own(Why::Contending, 0), Some(10), Some(0)),
            (NotKnown, L::None, own(Why::Silent, 0), Some(10), Some(10)),
            (Silent, L::None, own(Why::Silent, 0), Some(10), Some(10)),
            (Refused, L::Reported, vec![], Some(5), Some(5)),
            (
                Holds,
                L::Reported,
                own(Why::Contending, 5),
                Some(15),
                Some(5),
            ),
            (
                NotKnown,
                L::Reported,
                own(Why::Silent, 0),
                Some(10),
                Some(10),
            ),
            (Silent, L::Reported, own(Why::Silent, 0), Some(10), Some(10)),
            (Refused, L::Unreported, all(Some(5)), Some(15), Some(15)),
            (Holds, L::Unreported, all(Some(5)), Some(15), Some(15)),
            (NotKnown, L::Unreported, all(Some(5)), Some(15), Some(10)),
            (Silent, L::Unreported, all(Some(5)), Some(15), Some(10)),
            (Refused, L::Unnoted, all(None), Some(16), Some(5)),
            (Holds, L::Unnoted, all(None), Some(10), Some(5)),
            (NotKnown, L::Unnoted, all(None), Some(10), Some(10)),
            // The record cannot say that a post beside a stored silence was
            // never reported.
            (Silent, L::Unnoted, own(Why::Silent, 0), Some(10), Some(10)),
            // Refused `sending` ahead of the wait, whatever it reads.
            (Refused, L::InFlight, all(None), None, Some(5)),
            (Holds, L::InFlight, all(None), None, Some(5)),
            (NotKnown, L::InFlight, all(None), None, Some(10)),
            (Silent, L::InFlight, all(None), None, Some(10)),
        ];
        for (first, later, held, released, on_beta) in table {
            let row = format!("Bitails {first:?}, later {later:?}");
            let mut kept = Kept::new();
            let said = [(ARCADE, Refused), (BITAILS, first)];
            kept.post(0, Some(&said));
            match later {
                L::None => {}
                L::Reported => kept.post(LATER, Some(&said)),
                L::Unreported => kept.post(LATER, None),
                L::Unnoted => kept.record.unanswered = true,
                L::InFlight => {
                    kept.record.unanswered = true;
                    kept.record.in_flight = true;
                }
            }
            assert_eq!(kept.held(), held, "{row}");
            let from = if later == L::None { 0 } else { LATER };
            let (mut here, mut beta) = (None, None);
            for minute in from..40 {
                if minute > from {
                    let again = [(ARCADE, Refused), (BITAILS, NotKnown)];
                    kept.post(minute, Some(&again));
                }
                here = here.or(kept.lets_go().then_some(minute));
                beta = beta.or(kept.beta_let_go().then_some(minute));
            }
            if later == L::InFlight {
                here = None;
            }
            assert_eq!((here, beta), (released, on_beta), "{row}");
            assert!(here.is_none_or(|here| Some(here) >= beta), "{row}");
        }
    }

    /// Every broadcaster refused, then an offer whose whole call failed: each
    /// is waited for from that offer, and no age lifts it until an offer
    /// reports. With no broadcaster named anywhere, nobody is.
    #[test]
    fn a_post_nobody_reported_is_waited_for_until_one_reports() {
        let refused = [(ARCADE, Said::Refused), (BITAILS, Said::Refused)];
        let mut kept = Kept::new();
        kept.post(0, None);
        assert_eq!(
            kept.held(),
            [(NOBODY.to_string(), Why::Unreported, Some(0))]
        );
        kept.post(20, None);
        assert_eq!(
            kept.held(),
            [(NOBODY.to_string(), Why::Unreported, Some(20))]
        );
        assert!(!kept.lets_go());
        kept.post(21, Some(&refused));
        assert!(kept.held().is_empty());

        for minute in [30, 60] {
            kept.post(minute, None);
            let names: Vec<String> = kept.held().into_iter().map(|one| one.0).collect();
            assert_eq!(names, [ARCADE, BITAILS]);
            assert!(!kept.lets_go());
        }
        // One of them reports: it alone is settled.
        kept.post(61, Some(&refused[..1]));
        assert_eq!(
            kept.held(),
            [(BITAILS.to_string(), Why::Unreported, Some(60))]
        );
        kept.post(62, Some(&refused));
        assert!(kept.held().is_empty() && kept.lets_go());
    }

    /// One the record holds and the notes never name has no time: no age
    /// lifts it.
    #[test]
    fn a_broadcaster_the_notes_do_not_name_is_waited_for_with_no_time() {
        let fault = [("Arcade", Some("465"), true), ("WoC", Some("error"), false)];
        let held = may_hold(&record(false, &fault), &[]);
        assert_eq!(held.len(), 1);
        assert_eq!(
            (held[0].wait.broadcaster.as_str(), held[0].wait.since),
            ("WoC", None)
        );
        assert!(!held[0].wait.asked_again_after(0));
    }

    /// Each reason in its own words, and what ends a wait for several.
    #[test]
    fn a_refusal_says_why_each_broadcaster_is_waited_for() {
        let one = |why, who: &str, since| Waits {
            why,
            who: who.to_string(),
            since,
        };
        let words = |waits: &[Waits]| Refusal::PostUnanswered(waits.to_vec(), 600).message("T");
        let several = words(&[
            one(Why::Contending, "ArcadeV2", Some(0)),
            one(Why::Silent, "Bitails, WhatsOnChain", Some(60)),
        ]);
        for said in [
            "ArcadeV2 answered at 1970-01-01T00:00:00Z that another transaction spends the same \
             coin as T, and may still hold T beside it; Bitails, WhatsOnChain received T at \
             1970-01-01T00:01:00Z and never answered, and may still hold it. Its hold stays",
            "at least 600 seconds after 1970-01-01T00:01:00Z, that offer was refused or left \
             unanswered by ArcadeV2, Bitails, WhatsOnChain, and the payment is found absent at \
             two status sources: `bsv-wallet daemon`",
        ] {
            assert!(several.contains(said), "{said}: {several}");
        }
        let orphaned = words(&[one(Why::Orphaned, "ArcadeV2", None)]);
        assert!(
            orphaned.contains("a transaction T is built on is missing"),
            "{orphaned}"
        );
        let unreported = MayHold {
            wait: Unanswered {
                broadcaster: "Bitails".to_string(),
                since: Some(0),
                asked_again: Some(0),
            },
            why: Why::Unreported,
        };
        let warning = may_hold_warning(&[unreported]);
        assert!(
            warning
                .starts_with("A post of this payment has no report of what was answered: Bitails"),
            "{warning}"
        );
    }

    #[test]
    fn a_take_on_the_post_record_names_its_broadcaster() {
        let took = [
            ("Arcade", Some("465"), true),
            ("WoC", Some("success"), false),
        ];
        assert_eq!(taker(&record(false, &took)), Some("WoC"));
        let held = may_hold(&record(false, &took), &[]);
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].why, Why::Took);
        assert_eq!(
            who_may_hold(&held, "it"),
            "WoC took it, and it may be mined"
        );
        let fault = [("Arcade", Some("465"), true), ("WoC", Some("error"), false)];
        assert_eq!(taker(&record(false, &fault)), None);
        assert_eq!(may_hold(&record(false, &fault), &[])[0].why, Why::Silent);
    }
}
