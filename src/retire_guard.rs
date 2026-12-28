//! The host's retire against the tracker's words (bsv-stack-lean #66, its
//! tracker charter sections 1 and 5).
//!
//! A retire is the host's act: it writes `failed` for a transaction this
//! wallet built and gives back what the chain vouches for. The tracker
//! allows the host that act on one word only, `built`: a template no
//! broadcaster ever took (`abandoned`, "the host's decision on a template
//! never announced, refused once the word left `built`"; #24, never abort a
//! template already broadcast). A transaction a broadcaster accepted
//! (`announced`, `seen`, or a chain word) stays, re-asked on the cadence,
//! until a proof, a node verdict or a competitor's checked proof decides it.
//!
//! [`broadcaster_took`] reads the wallet's own records for an accepting word:
//! a request past the post (`unfail` included), acceptance retained in its
//! post history, a proof's presence (the
//! request's `proven_tx_id` or a `proven_txs` row), a completed transaction,
//! an accepting broadcast-memory row, or a tracker word past `built`. A
//! proof wins whatever the request's status says (the keeper's rule, #244).
//! Every retire path of the CLI asks it first: the served sweep, the by-hand
//! `reconcile-broadcasts`, the daemon's abandoned-transaction ticker and
//! `cleanup-abandoned`, and the served follow-up after a broadcast. A chain
//! word (a competitor's proof checked against our headers) is not this
//! guard's concern: it is the chain's, and the paths that act on it
//! (`DeadConflict`, the toolbox's competitor step) do not ask.

use anyhow::Result;
use bsv_wallet_toolbox::storage::PostRecord;
use bsv_wallet_toolbox::{AuthId, StorageSqlx, WalletStorageReader};
use sqlx::SqlitePool;

pub mod door;

/// Request statuses the toolbox writes only once a broadcaster accepted the
/// transaction or a status source held it (`unmined`; the legacy `callback`
/// and `unconfirmed`), or a proof landed (`completed`).
/// `unfail` is a request the library is looking at again. That was once
/// always a proof in hand; it no longer is (a payment presented again, a
/// coin's re-check). It stays listed: a guard keeps what it cannot rule out,
/// so a payment being looked at again is never retired under the look.
const TAKEN_REQ_STATUSES: [&str; 5] = ["unmined", "callback", "unconfirmed", "completed", "unfail"];

/// Broadcast-memory rows that are an accepting word (`accepted`) or more
/// (`seen`, `mined`), from any provider or the chain index. `handed` counts
/// too: the wallet library renames every `accepted` row an older version
/// wrote to `handed` the first time it opens the store, so for a payment
/// made before the upgrade `handed` may be the only record of the take.
/// Since then it says a broadcaster took the post without naming this
/// transaction. Either way the bytes are out there, and retiring the payment
/// could spend its coins twice.
const TAKEN_MEMORY_STATUSES: [&str; 4] = ["accepted", "handed", "seen", "mined"];

/// Tracker words past `built` (`maps/tracker.json`: the hint tier upward,
/// and `stale`, which was `mined`).
const TAKEN_TRACKER_WORDS: [&str; 4] = ["announced", "seen", "mined", "stale"];

type ProofRequest = (String, Option<i64>, String);

/// Whether the wallet holds proof evidence for `txid`: the request's proof
/// link, a stored proof, or its `unfail` word (which no longer always means a
/// proof, and is kept here so a guard errs to keeping). A proof wins over every request
/// word (the keeper's rule, #244).
///
/// # Errors
///
/// Propagates a failed request, table, or stored-proof read.
pub async fn proof_present(pool: &SqlitePool, txid: &str) -> Result<bool> {
    let req = proof_request(pool, txid).await?;
    proof_present_with_request(pool, txid, req.as_ref()).await
}

async fn proof_request(pool: &SqlitePool, txid: &str) -> Result<Option<ProofRequest>> {
    Ok(sqlx::query_as(
        "SELECT status, proven_tx_id, history FROM proven_tx_reqs WHERE txid = ? LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(pool)
    .await?)
}

// The guard already needs the request's word. Reuse that read so its word
// and proof link still come from one query, with the same short circuits.
async fn proof_present_with_request(
    pool: &SqlitePool,
    txid: &str,
    req: Option<&ProofRequest>,
) -> Result<bool> {
    if req.is_some_and(|(s, proof, _)| proof.is_some() || s == "unfail") {
        return Ok(true);
    }
    // The store's reader matches `lower(txid)`; callers pass the toolbox's lowercase hex.
    Ok(table_exists(pool, "proven_txs").await?
        && crate::store::stored_proof(pool, txid).await?.is_some())
}

/// Whether a broadcaster ever took `txid`, by the wallet's own records: its
/// proof request past the post (`unfail` included), acceptance in its post
/// history, or a proof link, a
/// `proven_txs` row, a completed transaction, a broadcast-memory row with an
/// accepting word, or the tracker's stored word past `built` or a take among the
/// hints of its row, which an older release's `conflicted` or `rejected`, written
/// with no proof, can stand before. A missing
/// request row or optional proof, memory or tracker table says nothing.
///
/// The memory alone is not enough: its ladder overwrites a provider's
/// `accepted` with a later `rejected` (toolbox `ladder_step`), so an Arcade
/// that accepted a transaction and then pushed REJECTED leaves only the
/// refusal there. Read the retained post history too, as toolbox beta.1
/// does, even when the current request word is still `sending`.
pub async fn broadcaster_took(pool: &SqlitePool, txid: &str) -> Result<bool> {
    let req = proof_request(pool, txid).await?;
    if req.as_ref().is_some_and(|(s, _, history)| {
        TAKEN_REQ_STATUSES.contains(&s.as_str())
            || serde_json::from_str(history)
                .is_ok_and(|value| history_has_acceptance(&value, txid) || a_post_took(&value))
    }) || proof_present_with_request(pool, txid, req.as_ref()).await?
    {
        return Ok(true);
    }
    let completed: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM transactions WHERE txid = ? AND status = 'completed' LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(pool)
    .await?;
    if completed.is_some() {
        return Ok(true);
    }
    if table_exists(pool, "broadcast_seen").await? {
        let rows: Vec<String> =
            sqlx::query_scalar("SELECT status FROM broadcast_seen WHERE txid = ?")
                .bind(txid)
                .fetch_all(pool)
                .await?;
        if rows
            .iter()
            .any(|s| TAKEN_MEMORY_STATUSES.contains(&s.as_str()))
        {
            return Ok(true);
        }
    }
    if table_exists(pool, "tracker_states").await? {
        let row: Option<(String, String)> =
            sqlx::query_as("SELECT word, hints FROM tracker_states WHERE txid = ?")
                .bind(txid)
                .fetch_optional(pool)
                .await?;
        if row.is_some_and(|(word, hints)| {
            TAKEN_TRACKER_WORDS.contains(&word.as_str())
                || crate::tracker_host::last_take(&hints).is_some()
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a broadcaster's last word in the library's post record is a take: the
/// one record of a payment it took as a parent that a newer one's post carried.
fn a_post_took(history: &serde_json::Value) -> bool {
    let words = history.pointer("/posts/words").and_then(|w| w.as_object());
    words.is_some_and(|words| words.values().any(|word| word["answer"] == "success"))
}

/// The structured post-result paths read by toolbox beta.1's accepting-word
/// guard. A different txid or a sentence quoting a word is not acceptance.
fn history_has_acceptance(value: &serde_json::Value, txid: &str) -> bool {
    match value {
        serde_json::Value::Array(values) => values.iter().any(|v| history_has_acceptance(v, txid)),
        serde_json::Value::Object(fields) => {
            if fields
                .get("txid")
                .and_then(|v| v.as_str())
                .is_some_and(|id| id != txid)
            {
                return false;
            }
            if fields
                .get("status")
                .and_then(|v| v.as_str())
                .is_some_and(|status| {
                    matches!(
                        status,
                        "success"
                            | "accepted"
                            | "announced"
                            | "seen"
                            | "mined"
                            | "stale"
                            | "unproven"
                            | "unmined"
                            | "callback"
                            | "unconfirmed"
                            | "completed"
                    )
                })
            {
                return true;
            }
            [
                "notes",
                "words",
                "sendWithResults",
                "txid_results",
                "txids",
                "results",
            ]
            .iter()
            .filter_map(|key| fields.get(*key))
            .any(|v| history_has_acceptance(v, txid))
        }
        _ => false,
    }
}

/// The first of `txids` a broadcaster took ([`broadcaster_took`]), if any.
#[cfg(test)]
async fn first_taken<'a>(
    pool: &SqlitePool,
    txids: impl IntoIterator<Item = &'a str>,
) -> Result<Option<String>> {
    for txid in txids {
        if broadcaster_took(pool, txid).await? {
            return Ok(Some(txid.to_string()));
        }
    }
    Ok(None)
}

/// Why a payment may still be mined by a broadcaster's doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MayBeMined {
    /// A broadcaster took it.
    Taken,
    /// A broadcaster keeps it beside another that spends the same coin.
    Contended,
    /// Its refusal hold is open.
    Held,
    /// It was posted, and not every broadcaster is known to keep nothing of
    /// it: a post in flight, or one with no answer, among them.
    MayBeHeld,
}

impl MayBeMined {
    /// The reason, as a log line gives it.
    #[must_use]
    pub const fn why(self) -> &'static str {
        match self {
            Self::Taken => {
                "a broadcaster took a transaction of the set; it stays, re-asked, until a proof, \
                 a node verdict or a competitor's checked proof"
            }
            Self::Contended => {
                "a broadcaster keeps a transaction of the set beside another that spends the \
                 same coin; it may still be mined"
            }
            Self::Held => "the hold of a transaction of the set is open; it may still be mined",
            Self::MayBeHeld => {
                "a broadcaster may still hold a transaction of the set; it may still be mined"
            }
        }
    }

    /// Whether the payment has an end of its own short of the network's word:
    /// its refusal by every broadcaster, or, found absent, the hold's release
    /// or (`release`) its own retire. It is ended first, and then what it is
    /// built on.
    #[must_use]
    pub const fn ends_on_its_own(self) -> bool {
        matches!(self, Self::Held | Self::MayBeHeld)
    }
}

/// THE ONE QUESTION of every road that ends a payment, asked of each payment
/// built on it (a broadcaster that was sent one was sent its unproven parents
/// with it): may `txid` still be mined by a broadcaster's doing. A broadcaster
/// took it, its hold is open, or it was posted and one may still hold it
/// ([`may_hold_now`](crate::refusal_hold::release::may_hold_now), the rule a
/// release waits by). One with no post on record was never sent by this
/// wallet. One that every broadcaster which has it keeps only until its parent
/// comes, held here or not, is mined with that parent or not at all: it keeps
/// no parent, which stands or ends by its own record. A `failed` one that a road
/// judged when it ended it ([`judged`]) keeps nobody for its silence. Reads the
/// store alone.
///
/// # Errors
///
/// A failed read.
pub async fn may_be_mined(storage: &StorageSqlx, txid: &str) -> Result<Option<MayBeMined>> {
    use crate::refusal_hold::release::{may_hold_now, Why};
    use crate::server::post_word::answers;
    use crate::store::refusal_hold::beaten::BEATEN;
    let pool = storage.pool();
    if still_taken(storage, txid).await? {
        return Ok(Some(MayBeMined::Taken));
    }
    let hold = crate::store::refusal_hold::open_hold_of(pool, txid).await?;
    let held = hold.is_some();
    if !held && judged(storage, txid).await? && !post_in_flight(storage, txid).await? {
        return Ok(None);
    }
    let beaten = hold.is_some_and(|(_, road, _)| road == BEATEN)
        || held
            && crate::store::refusal_hold::request_word(pool, txid)
                .await?
                .as_deref()
                == Some("doubleSpend");
    // The library's record, or the notes of a version from before it.
    let history = crate::store::history_of(pool, txid).await?;
    let noted = history.is_some_and(|history| !answers::posts(&history, txid).is_empty());
    let record = post_record(storage, txid).await?;
    let posted = noted || record.as_ref().is_some_and(|one| one.written_as_leaving);
    if !held && forgotten(pool, txid).await? {
        return Ok(Some(MayBeMined::MayBeHeld));
    }
    let holding = match posted {
        true => may_hold_now(storage, txid, None).await?,
        false => Vec::new(),
    };
    // Every broadcaster that has it keeps it for want of its parent alone.
    let orphaned = !holding.is_empty() && holding.iter().all(|one| one.why == Why::Orphaned);
    if orphaned && !beaten {
        return Ok(None);
    }
    // A post of the tracker's own is in flight before the library writes a mark.
    let left = record.is_some_and(|record| record.may_have_left());
    Ok(if holding.iter().any(|one| one.why == Why::Contending) {
        Some(MayBeMined::Contended)
    } else if held {
        Some(MayBeMined::Held)
    } else {
        (left || !holding.is_empty()).then_some(MayBeMined::MayBeHeld)
    })
}

/// Whether the store has no word any more of what `txid`, a `failed` payment, was
/// answered: the wallet library's monitor deletes the request of one that failed
/// thirty days ago (its `PurgeTask`, each hour), and with it the post record, the
/// notes and the mark of a judged end. What was forgotten is no refusal: such a one
/// is kept as one nobody answered of, and `release-held` ends it.
async fn forgotten(pool: &SqlitePool, txid: &str) -> Result<bool> {
    // One made since never had a request: it was handed to nobody. (A day less than
    // the purge's own age, for the clocks.)
    let since = bsv_wallet_toolbox::monitor::tasks::PurgeConfig::default().max_age_days - 1;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM transactions t WHERE t.txid = ?1 AND t.status = 'failed' \
           AND COALESCE(julianday(t.created_at), 0) < julianday('now') - ?2 \
           AND NOT EXISTS (SELECT 1 FROM proven_tx_reqs r WHERE r.txid = t.txid))",
    )
    .bind(txid)
    .bind(since)
    .fetch_one(pool)
    .await?)
}

/// The word of `txid`'s request where it says that a broadcaster or a competitor
/// has the payment: a write that ends what is built on it leaves that as it is.
///
/// # Errors
///
/// A failed read.
pub async fn who_has_it(pool: &SqlitePool, txid: &str) -> Result<Option<String>> {
    let word = crate::store::refusal_hold::request_word(pool, txid).await?;
    Ok(word.filter(|word| word == "doubleSpend" || TAKEN_REQ_STATUSES.contains(&word.as_str())))
}

/// Whether a broadcaster took `txid` ([`broadcaster_took`]) and nobody let it go
/// since: one that another transaction beat is released by the operator, or by
/// the setting, whatever a broadcaster said of it, and that word holds on every
/// road, for its coins and for what it is built on. A take that came after the
/// release is no part of what was let go ([`taken_since`]).
async fn still_taken(storage: &StorageSqlx, txid: &str) -> Result<bool> {
    use crate::store::refusal_hold::{beaten, end_of, tx_status};
    let pool = storage.pool();
    if !broadcaster_took(pool, txid).await? {
        return Ok(false);
    }
    if tx_status(pool, txid).await?.as_deref() != Some("failed") {
        return Ok(true);
    }
    let word = crate::store::refusal_hold::request_word(pool, txid).await?;
    if word.is_some_and(|word| TAKEN_REQ_STATUSES.contains(&word.as_str())) {
        return Ok(true);
    }
    let released = end_of(pool, txid).await?.filter(|end| end.by == "operator");
    let Some(end) = released else {
        return Ok(true);
    };
    // Held as refused before its competitor was recorded, that hold stayed on its
    // own road.
    let beaten = end.road == beaten::BEATEN || beaten::written_down_before(pool, txid).await?;
    Ok(!beaten || taken_since(pool, txid, end.at).await?)
}

/// Whether a record says that `txid` was taken at `at` or later: a proof of it,
/// whenever it came; the post record's word, written after the release; a post's
/// note; the broadcast memory's row; or a hint on the tracker's row. In the same
/// second it is taken for later. (A release leaves no take on the request, so one
/// that reads there is later too: [`still_taken`] asks that first.)
async fn taken_since(pool: &SqlitePool, txid: &str, at: i64) -> Result<bool> {
    use crate::server::post_word::answers::{posts, Answer};
    if proof_present(pool, txid).await? {
        return Ok(true);
    }
    if let Some(history) = crate::store::history_of(pool, txid).await? {
        let told = crate::store::refusal_hold::told_since_its_release(&history);
        let words = serde_json::from_str(&history);
        if told && words.is_ok_and(|words| a_post_took(&words)) {
            return Ok(true);
        }
        let took = |(_, answer): &(String, Answer)| *answer == Answer::Took;
        if posts(&history, txid)
            .iter()
            .any(|post| post.at.is_some_and(|then| then >= at) && post.answers.iter().any(took))
        {
            return Ok(true);
        }
    }
    if table_exists(pool, "broadcast_seen").await? {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT status FROM broadcast_seen WHERE txid = ? AND unixepoch(seen_at) >= ?",
        )
        .bind(txid)
        .bind(at)
        .fetch_all(pool)
        .await?;
        let took = |word: &String| TAKEN_MEMORY_STATUSES.contains(&word.as_str());
        if rows.iter().any(took) {
            return Ok(true);
        }
    }
    if !table_exists(pool, "tracker_states").await? {
        return Ok(false);
    }
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT word, hints FROM tracker_states WHERE txid = ?")
            .bind(txid)
            .fetch_optional(pool)
            .await?;
    Ok(row.is_some_and(|(word, hints)| {
        // A block that was checked, whether or not it stands.
        matches!(word.as_str(), "mined" | "stale")
            || crate::tracker_host::last_take(&hints).is_some_and(|then| then >= at)
    }))
}

/// Whether the last words of `txid`, a `failed` payment, were judged when it was
/// ended: by the operator's release, or by a retire of this wallet's under
/// `REFUSED_PAYMENT_COINS=release`, which its request says until a later
/// post or report ([`mark_judged`](crate::store::refusal_hold::mark_judged)).
/// The wallet library fails a payment in passes of its own and judges none of
/// this.
///
/// # Errors
///
/// A failed read.
pub async fn judged(storage: &StorageSqlx, txid: &str) -> Result<bool> {
    let pool = storage.pool();
    if crate::store::refusal_hold::tx_status(pool, txid)
        .await?
        .as_deref()
        != Some("failed")
    {
        return Ok(false);
    }
    match crate::store::refusal_hold::end_of(pool, txid).await? {
        // A word that came after it was judged by nobody.
        Some(end) if end.by == "operator" => {
            let history = crate::store::history_of(pool, txid).await?;
            let told = crate::store::refusal_hold::told_since_its_release;
            return Ok(!history.is_some_and(|one| told(&one)));
        }
        // One beaten before its hold was kept is left as it was, but where a
        // broadcaster keeps it beside the other: notes alone do not tell that
        // word from an orphan's, and with no request nothing tells it.
        Some(end) if end.by == "competitor" => {
            if !end.proven() && forgotten(pool, txid).await? {
                return Ok(false);
            }
            use crate::refusal_hold::release::{kept_on_record, Why};
            let kept = kept_on_record(storage, txid).await?;
            return Ok(!matches!(kept, Some(Why::Contending | Why::Silent)));
        }
        _ => {}
    }
    let history = crate::store::history_of(pool, txid).await?;
    Ok(history.is_some_and(|one| crate::store::refusal_hold::judged_mark(&one)))
}

/// [`objection`] over what is built on `root`, for a road that has judged
/// `root` itself and ends it through a door that ends what is built on it too,
/// or frees its coins: the follow-up of a post, the aborts, the release of a
/// hold whose payment is failed already, `cleanup-abandoned`'s own verdict. A
/// `failed` or mined one that keeps it is asked too ([`ended_kept_above`]).
/// Reads the store alone.
///
/// # Errors
///
/// A failed read.
pub async fn kept_above(storage: &StorageSqlx, root: &str) -> Result<Option<(String, MayBeMined)>> {
    let above = storage.poisoned_descendants(root).await?;
    let ends = above.into_iter().filter(|tx| tx.is_retirable());
    let mut members: Vec<String> = ends.map(|tx| tx.txid).filter(|t| !t.is_empty()).collect();
    members.extend(ended_kept_above(storage, root).await?);
    objection(storage, root, &members).await
}

/// The payments built on `root` that no road ends any more and that keep it all
/// the same: one mined already, which says that `root` is or will be, and a
/// `failed` one that may still be mined ([`may_be_mined`]), whatever failed it: a road of the wallet library's
/// fails a payment and asks none of this. One that waits for no word of the
/// network is held by the road it keeps something from ([`hold_the_keeper`]),
/// and ends there.
///
/// # Errors
///
/// A failed read.
pub async fn ended_kept_above(storage: &StorageSqlx, root: &str) -> Result<Vec<String>> {
    let mut kept = Vec::new();
    for txid in crate::store::refusal_hold::ended_above(storage.pool(), root).await? {
        if may_be_mined(storage, &txid).await?.is_some() && !never_mined(storage, &txid).await? {
            kept.push(txid);
        }
    }
    Ok(kept)
}

/// Why a payment that failed with no answer to its post is held.
pub const FAILED_UNANSWERED: &str =
    "failed while a broadcaster that was sent it had not answered that it keeps nothing";

/// Why one beaten under an earlier version is held.
const BEATEN_AND_HAD: &str = "another transaction beat it, and a broadcaster may still have it";

/// The hold that a payment with none needs, for something to end it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// Nobody answered its post, and it is never offered again: the operator's.
    Silent,
    /// Another transaction beat it, and no road asks for that one any more: a
    /// hold of the road `beaten`, which asks for it, and which the operator ends.
    Beaten,
}

/// The payments that `keeper`, which keeps a coin or a payment from its end, needs
/// held for something to end it: itself, where it is a `failed` one with no hold
/// (no offer of it is ever made again, and no road looks for what beat it); or,
/// where a broadcaster has it, each payment below it that was
/// beaten under an earlier version, whose competitor it waits for and no road
/// asks for any more.
async fn to_hold(storage: &StorageSqlx, keeper: &str) -> Result<Vec<(String, Needs)>> {
    use crate::store::refusal_hold::{beaten::left_beaten, tx_status};
    let pool = storage.pool();
    if let Some(needs) = which_hold(storage, keeper).await? {
        return Ok(vec![(keeper.to_string(), needs)]);
    }
    let word = tx_status(pool, keeper).await?;
    let unmined = !matches!(word.as_deref(), None | Some("completed"));
    let mut below = Vec::new();
    // Any other ends by its own refusal, or its own hold.
    if unmined
        && may_be_mined(storage, keeper)
            .await?
            .is_some_and(|why| !why.ends_on_its_own())
    {
        for one in crate::store::competitors::failed_ancestors(pool, keeper).await? {
            if left_beaten(pool, &one).await? {
                below.push((one, Needs::Beaten));
            }
        }
    }
    Ok(below)
}

/// Whether [`hold_the_keeper`] of `keeper` would open a hold.
///
/// # Errors
///
/// A failed read.
pub async fn needs_a_hold(storage: &StorageSqlx, keeper: &str) -> Result<bool> {
    Ok(!to_hold(storage, keeper).await?.is_empty())
}

async fn which_hold(storage: &StorageSqlx, keeper: &str) -> Result<Option<Needs>> {
    let pool = storage.pool();
    let word = crate::store::refusal_hold::tx_status(pool, keeper).await?;
    if word.as_deref() != Some("failed")
        || crate::store::refusal_hold::is_held(pool, keeper).await?
        || post_in_flight(storage, keeper).await?
    {
        return Ok(None);
    }
    let Some(why) = by_its_words(storage, keeper).await? else {
        return Ok(None);
    };
    let beaten = crate::store::refusal_hold::beaten::left_beaten(pool, keeper).await?;
    Ok(match why {
        _ if beaten => Some(Needs::Beaten),
        MayBeMined::MayBeHeld => Some(Needs::Silent),
        _ => None,
    })
}

/// Hold what `keeper` needs held ([`to_hold`]), so that its competitor is asked for
/// or `release-held` ends it. Asked by a road in the step where `keeper` kept
/// something that the road was about to end or free, and by no pass over what
/// failed before: a payment that keeps nothing is left as it is.
///
/// # Errors
///
/// A failed read or write.
pub async fn hold_the_keeper(storage: &StorageSqlx, keeper: &str, now: i64) -> Result<()> {
    for (txid, needs) in to_hold(storage, keeper).await? {
        let (held, why) = match needs {
            Needs::Beaten => {
                let held = crate::store::refusal_hold::beaten::open_left(storage, &txid, now);
                let held = held.await?.map(|held| (held.coins, held.satoshis));
                (held, BEATEN_AND_HAD)
            }
            Needs::Silent => {
                let road = crate::refusal_hold::Road::Upgrade.as_str();
                let why = (road, FAILED_UNANSWERED);
                let held = crate::store::refusal_hold::open_by_bytes(storage, &txid, why, now);
                let held = held.await?;
                (
                    held.map(|held| (held.held_inputs, held.held_satoshis)),
                    FAILED_UNANSWERED,
                )
            }
        };
        if let Some((held_inputs, held_satoshis)) = held {
            tracing::warn!(
                marker = "refusal_held",
                txid = %txid,
                held_inputs,
                held_satoshis,
                "failed payment held: {why}, and something waits for its end; it stays until its \
                 proof, a competitor's checked proof or the operator (bsv-wallet release-held \
                 {txid} --execute)"
            );
        }
    }
    Ok(())
}

/// The payment, `txid` or one built on it, that keeps the coins the failed
/// payment `txid` locks from being freed, and why.
///
/// # Errors
///
/// A failed read.
pub async fn coins_kept_by(
    storage: &StorageSqlx,
    txid: &str,
) -> Result<Option<(String, MayBeMined)>> {
    match root_kept(storage, txid, false).await? {
        Some(why) => Ok(Some((txid.to_string(), why))),
        None => kept_above(storage, txid).await,
    }
}

/// [`coins_kept_by`] of the coins that the failed payment `txid` keeps locked: an
/// earlier failed one that spends one of them keeps it too.
///
/// # Errors
///
/// A failed read.
pub async fn locked_coins_kept_by(
    storage: &StorageSqlx,
    txid: &str,
) -> Result<Option<(String, MayBeMined)>> {
    if let Some(kept) = coins_kept_by(storage, txid).await? {
        return Ok(Some(kept));
    }
    for beside in crate::store::locked::failed_beside(storage.pool(), txid).await? {
        if let Some(kept) = coins_kept_by(storage, &beside).await? {
            return Ok(Some(kept));
        }
    }
    Ok(None)
}

/// The failed payments that the next pass would hold, for a dry run: each keeps a
/// coin that is due from being freed, where a chain index calls that coin unspent,
/// or keeps what the sweep would end. No index is asked here.
///
/// # Errors
///
/// A failed read.
pub async fn would_hold_next(
    storage: &StorageSqlx,
    coins: crate::config::RefusedPaymentCoins,
) -> Result<Vec<String>> {
    let mut held = Vec::new();
    let judged = ended_by_the_setting(storage, coins).await?;
    let mut keepers = Vec::new();
    for payment in crate::store::locked::due_soon(storage.pool()).await? {
        keepers.extend(locked_coins_kept_by(storage, &payment).await?);
    }
    for root in crate::store::locked::sweep_roots(storage.pool()).await? {
        keepers.extend(coins_kept_by(storage, &root).await?);
    }
    for (keeper, _) in keepers {
        for (txid, _) in to_hold(storage, &keeper).await? {
            if !held.contains(&txid) && !judged.contains(&txid) {
                held.push(txid);
            }
        }
    }
    Ok(held)
}

/// A failed payment that keeps coins locked with no hold of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locked {
    /// The payment.
    pub txid: String,
    /// How many coins it locks.
    pub inputs: i64,
    /// Their satoshis.
    pub satoshis: i64,
    /// The payment that keeps them, itself or another.
    pub kept_by: String,
    /// Why that one does.
    pub why: MayBeMined,
    /// How that one stands.
    pub keeper: Keeper,
}

/// How the payment that keeps a [`Locked`] one's coins stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeper {
    /// It is not settled.
    Live,
    /// It failed: no road offers it again.
    Failed,
    /// It failed, beaten under an earlier version, which kept no proof of the
    /// transaction that beat it.
    BeatenBefore,
    /// A proof of it is stored.
    Mined,
}

/// The [`Keeper`] that `txid` is.
async fn keeper(pool: &SqlitePool, txid: &str) -> Result<Keeper> {
    let word = crate::store::refusal_hold::tx_status(pool, txid).await?;
    if word.as_deref() == Some("completed") || proof_present(pool, txid).await? {
        return Ok(Keeper::Mined);
    }
    if word.as_deref() != Some("failed") {
        return Ok(Keeper::Live);
    }
    // One that a proof ended keeps nobody.
    let end = crate::store::refusal_hold::end_of(pool, txid).await?;
    Ok(match end.is_some_and(|end| end.by == "competitor") {
        true => Keeper::BeatenBefore,
        false => Keeper::Failed,
    })
}

/// Every [`Locked`] payment: no hold of it is open, and it, one built on it or an
/// earlier one that spends the same coin may still be mined. Reads the store alone.
///
/// # Errors
///
/// A failed read.
pub async fn locked_with_no_hold(storage: &StorageSqlx) -> Result<Vec<Locked>> {
    let mut locked = Vec::new();
    for (txid, inputs, satoshis) in crate::store::locked::locked_unheld(storage.pool()).await? {
        if let Some((kept_by, why)) = locked_coins_kept_by(storage, &txid).await? {
            let held = crate::store::refusal_hold::is_held(storage.pool(), &kept_by).await?;
            let why = match held && why.ends_on_its_own() {
                true => MayBeMined::Held,
                false => why,
            };
            let keeper = keeper(storage.pool(), &kept_by).await?;
            locked.push(Locked {
                txid,
                inputs,
                satoshis,
                kept_by,
                why,
                keeper,
            });
        }
    }
    Ok(locked)
}

/// Under `REFUSED_PAYMENT_COINS=release`, the failed payments posted before the
/// wallet library kept a post record that no road has marked judged: the
/// setting's own road ended them for nobody's answer, before it left a mark. Not
/// one that a broadcaster took or keeps, nor one that was beaten or ever held.
async fn ended_by_the_setting(
    storage: &StorageSqlx,
    coins: crate::config::RefusedPaymentCoins,
) -> Result<Vec<String>> {
    if coins != crate::config::RefusedPaymentCoins::Release {
        return Ok(Vec::new());
    }
    use crate::server::post_word::answers;
    let mut ended = Vec::new();
    for (txid, history) in crate::store::locked::failed_by_notes(storage.pool()).await? {
        let last = answers::posts(&history, &txid).pop();
        if last.is_some_and(|post| post.holds.is_empty())
            && !answers::every_broadcaster_refused(&history, &txid)
            && !broadcaster_took(storage.pool(), &txid).await?
        {
            ended.push(txid);
        }
    }
    Ok(ended)
}

/// Mark each payment of [`ended_by_the_setting`] judged, ahead of a road that
/// runs under `coins`: nothing is held that the setting's own road ended.
///
/// # Errors
///
/// A failed read or write.
pub async fn judge_by_the_setting(
    storage: &StorageSqlx,
    coins: crate::config::RefusedPaymentCoins,
) -> Result<()> {
    let ended = ended_by_the_setting(storage, coins).await?;
    let ended: Vec<&str> = ended.iter().map(String::as_str).collect();
    crate::store::refusal_hold::mark_judged(storage, &ended).await
}

/// Whether `txid` ITSELF may still be mined, by its last words, its hold apart:
/// what a road asks of the payment whose coins it frees. An orphan's word keeps
/// the payment it is said of. A road that has judged a post nobody answered
/// (`release`'s, over a payment found absent) asks [`by_a_word`] instead.
///
/// # Errors
///
/// A failed read.
pub async fn by_its_words(storage: &StorageSqlx, txid: &str) -> Result<Option<MayBeMined>> {
    use crate::server::post_word::answers;
    if let Some(why) = by_a_word(storage, txid).await? {
        return Ok(Some(why));
    }
    let pool = storage.pool();
    if judged(storage, txid).await? || never_mined(storage, txid).await? {
        return Ok(None);
    }
    if forgotten(pool, txid).await? {
        return Ok(Some(MayBeMined::MayBeHeld));
    }
    let history = crate::store::history_of(pool, txid).await?;
    let noted = history.is_some_and(|history| !answers::posts(&history, txid).is_empty());
    let record = post_record(storage, txid).await?;
    if !noted && !record.is_some_and(|one| one.written_as_leaving) {
        return Ok(None);
    }
    let holding = crate::refusal_hold::release::may_hold_now(storage, txid, None).await?;
    Ok((!holding.is_empty()).then_some(MayBeMined::MayBeHeld))
}

/// Whether a word on record says that `txid` itself may still be mined: a post
/// of it is in flight, or a broadcaster took it, contends it or keeps it for
/// want of its parent. Silence is no word.
///
/// # Errors
///
/// A failed read.
pub async fn by_a_word(storage: &StorageSqlx, txid: &str) -> Result<Option<MayBeMined>> {
    use crate::refusal_hold::release::{kept_on_record, Why};
    if post_in_flight(storage, txid).await? {
        return Ok(Some(MayBeMined::MayBeHeld));
    }
    let word = if still_taken(storage, txid).await? {
        Some(MayBeMined::Taken)
    } else if judged(storage, txid).await? {
        None
    } else {
        let kept = kept_on_record(storage, txid).await?;
        kept.map(|why| match why {
            Why::Contending => MayBeMined::Contended,
            _ => MayBeMined::MayBeHeld,
        })
    };
    match word {
        Some(_) if never_mined(storage, txid).await? => Ok(None),
        word => Ok(word),
    }
}

/// Whether `txid` can never be mined, whatever a broadcaster says of it: its
/// hold, or that of a payment it is built on, ended on a competitor's checked
/// proof at the depth, whether or not a pass has failed that one yet; or it is `failed` and it, or a failed payment it
/// is built on, spends a coin that a mined payment of ours spent, or it is
/// [built on a dead one](dead_line).
async fn never_mined(storage: &StorageSqlx, txid: &str) -> Result<bool> {
    let pool = storage.pool();
    let below = crate::store::competitors::unmined_ancestors(pool, txid).await?;
    let all = below.iter().map(|(one, _)| one.as_str());
    for one in std::iter::once(txid).chain(all) {
        let end = crate::store::refusal_hold::end_of(pool, one).await?;
        if end.is_some_and(|end| end.proven()) {
            return Ok(true);
        }
    }
    let word = crate::store::refusal_hold::tx_status(pool, txid).await?;
    if word.as_deref() != Some("failed") {
        return Ok(false);
    }
    let below: Vec<&str> = below
        .iter()
        .filter_map(|(one, failed)| failed.then_some(one.as_str()))
        .collect();
    for one in std::iter::once(txid).chain(below.iter().copied()) {
        if crate::store::locked::beaten_by_a_mined_one(pool, one).await? {
            return Ok(true);
        }
    }
    for one in &below {
        if dead_line(storage, one).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the failed payment `root` is ended and kept by nobody: the coins it
/// spent are given back, its own post is not in flight, no hold of it is open,
/// and nobody says that they have it or anything built on it, which a live one
/// that may still be mined says too. What an earlier version ended for silence is
/// ended: a failed payment built on it waits for nothing.
async fn dead_line(storage: &StorageSqlx, root: &str) -> Result<bool> {
    use crate::refusal_hold::release::{kept_on_record, Why};
    let pool = storage.pool();
    if !crate::store::locked::gave_all_back(pool, root).await? {
        return Ok(false);
    }
    let above = storage.poisoned_descendants(root).await?;
    for live in above.iter().filter(|tx| tx.is_retirable()) {
        if !live.txid.is_empty() && may_be_mined(storage, &live.txid).await?.is_some() {
            return Ok(false);
        }
    }
    let mut asked = crate::store::refusal_hold::ended_above(pool, root).await?;
    asked.push(root.to_string());
    for one in asked {
        if crate::store::refusal_hold::is_held(pool, &one).await?
            || post_in_flight(storage, &one).await?
            || still_taken(storage, &one).await?
            || forgotten(pool, &one).await?
            || kept_on_record(storage, &one).await? == Some(Why::Contending)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The first of `members` that may still be mined by a broadcaster's doing
/// ([`may_be_mined`]), and why its set is kept: one a broadcaster took ahead of
/// the others. Of `origin`, which was judged on its own road (`release-held`'s
/// wait among them) where nothing has judged the others, the take alone is
/// asked.
///
/// # Errors
///
/// A failed read.
pub async fn objection(
    storage: &StorageSqlx,
    origin: &str,
    members: &[String],
) -> Result<Option<(String, MayBeMined)>> {
    for member in members {
        if still_taken(storage, member).await? {
            return Ok(Some((member.clone(), MayBeMined::Taken)));
        }
    }
    for member in members.iter().filter(|member| *member != origin) {
        if let Some(why) = may_be_mined(storage, member).await? {
            return Ok(Some((member.clone(), why)));
        }
    }
    Ok(None)
}

/// Why the host refuses an abort, and of which transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbortRefusal {
    /// A broadcaster took the transaction.
    Taken(String),
    /// The transaction is a held refused payment: its hold is open
    /// ([`crate::refusal_hold`], place 3).
    Held(String),
    /// This transaction, which is built on the one named, may still be mined
    /// by a broadcaster's doing ([`may_be_mined`]), and why: the library's
    /// abort would end both.
    KeptAbove(String, MayBeMined),
    /// The transaction itself may still be held by a broadcaster, by the notes
    /// of a version from before the library's post record, which its own abort
    /// does not read.
    MayBeHeld(String),
    /// An earlier failed payment, the one named or one that it is built on,
    /// spends a coin of the transaction too and may still be mined, and why.
    KeptBeside(String, MayBeMined),
}

impl AbortRefusal {
    /// The refusal for what [`door::beside`] found.
    fn beside((keeper, why): door::Beside) -> Self {
        Self::KeptBeside(keeper, why)
    }
}

/// [`abort_refused_for`], then the same question of what is built on the
/// transaction, which the library's abort ends with it, and of its own old notes. A failed one that keeps
/// it for silence alone is held here ([`hold_the_keeper`]).
///
/// # Errors
///
/// A failed read, or a hold that could not be written.
pub async fn abort_refused(storage: &StorageSqlx, reference: &str) -> Result<Option<AbortRefusal>> {
    let pool = storage.pool();
    if let Some(refused) = abort_refused_for(pool, reference).await? {
        return Ok(Some(refused));
    }
    let Some(txid) = txid_named(pool, reference).await? else {
        return Ok(None);
    };
    // The library aborts no failed payment and says so: nothing of one that was purged
    // is ended here, so nothing is held for it.
    if forgotten(pool, &txid).await? {
        return Ok(None);
    }
    // A post on the library's record, or in flight, its own abort refuses.
    let recorded = post_record(storage, &txid).await?;
    if !recorded.is_some_and(|record| record.written_as_leaving || record.in_flight)
        && by_its_words(storage, &txid).await?.is_some()
    {
        return Ok(Some(AbortRefusal::MayBeHeld(txid)));
    }
    let now = chrono::Utc::now().timestamp();
    // One recorded beaten since a road last looked keeps what it is built on.
    crate::refusal_hold::beaten::open(storage, now).await?;
    let kept = kept_above(storage, &txid).await?;
    if let Some((above, _)) = &kept {
        hold_the_keeper(storage, above, now).await?;
    }
    Ok(kept.map(|(above, why)| AbortRefusal::KeptAbove(above, why)))
}

/// The transaction `reference` names: a createAction reference, or a txid.
async fn txid_named(pool: &SqlitePool, reference: &str) -> Result<Option<String>> {
    let by_reference: Option<Option<String>> =
        sqlx::query_scalar("SELECT txid FROM transactions WHERE reference = ? LIMIT 1")
            .bind(reference)
            .fetch_optional(pool)
            .await?;
    Ok(match by_reference {
        Some(txid) => txid,
        None if reference.len() == 64 && reference.chars().all(|c| c.is_ascii_hexdigit()) => {
            Some(reference.to_ascii_lowercase())
        }
        None => None,
    })
}

/// The transaction an `abortAction` of `reference` (a createAction
/// reference, or a txid) would fail, when a broadcaster took it: the abort
/// is then refused (the tracker's `abandoned` is refused once the word left
/// `built`; #24, never abort a template already broadcast). Toolbox beta.1
/// reads those accepting words too. Its additional status-only refusal of
/// an unproven row without a proof is the named divergence in fixture 124.
/// A transaction whose refusal hold is open is refused too, whatever the
/// setting: the hold ends only by its proof or a competitor's checked proof.
pub async fn abort_refused_for(pool: &SqlitePool, reference: &str) -> Result<Option<AbortRefusal>> {
    let Some(txid) = txid_named(pool, reference).await? else {
        return Ok(None);
    };
    if broadcaster_took(pool, &txid).await? {
        Ok(Some(AbortRefusal::Taken(txid)))
    } else if crate::store::refusal_hold::is_held(pool, &txid).await? {
        Ok(Some(AbortRefusal::Held(txid)))
    } else {
        Ok(None)
    }
}

/// Whether a post of `txid` is in flight now: nothing of it is judged until it
/// is answered. The library's abort asks this itself, its retire does not.
///
/// # Errors
///
/// A failed read.
pub async fn post_in_flight(storage: &StorageSqlx, txid: &str) -> Result<bool> {
    let record = post_record(storage, txid).await?;
    Ok(record.is_some_and(|record| record.in_flight))
}

/// Why `txid`, a root about to be retired, stands whatever its road judged: a
/// post of it is in flight, or it is live and its hold is open. One that a
/// competitor beat is retired under its hold, which goes on keeping its coins.
///
/// # Errors
///
/// A failed read.
pub async fn root_stands(storage: &StorageSqlx, txid: &str) -> Result<Option<MayBeMined>> {
    if post_in_flight(storage, txid).await? {
        return Ok(Some(MayBeMined::MayBeHeld));
    }
    let pool = storage.pool();
    let hold = crate::store::refusal_hold::open_hold_of(pool, txid).await?;
    let held = hold.is_some_and(|(_, road, _)| road != crate::store::refusal_hold::beaten::BEATEN);
    let live = || crate::store::refusal_hold::tx_status(pool, txid);
    Ok((held && live().await?.as_deref() != Some("failed")).then_some(MayBeMined::Held))
}

/// Whether `root`, the payment a road ends or frees the coins of, may itself
/// still be mined by its last words: the question asked of what is built on it,
/// asked of it. An orphan's word keeps it here, for a broadcaster has it. A road
/// that `judged_silence` (`release`'s, over a payment found absent) asks no more
/// of a post nobody answered. One held as beaten goes on being kept by its hold.
///
/// # Errors
///
/// A failed read.
pub async fn root_kept(
    storage: &StorageSqlx,
    root: &str,
    judged_silence: bool,
) -> Result<Option<MayBeMined>> {
    use crate::store::refusal_hold::{beaten::BEATEN, open_hold_of};
    let hold = open_hold_of(storage.pool(), root).await?;
    if hold.is_some_and(|(_, road, _)| road == BEATEN) {
        return Ok(None);
    }
    match judged_silence {
        true => by_a_word(storage, root).await,
        false => by_its_words(storage, root).await,
    }
}

/// What the wallet library records of the posts of our transaction `txid`:
/// whether its bytes were written as leaving, and what each broadcaster said
/// of them. [`PostRecord::left`] is the one judgment of whether a broadcaster
/// may still hold it, the one its `abortAction` refuses by. `None` when the
/// store holds no such transaction. It does not know of the posts the
/// tracker makes itself ([`crate::tracker_host`]): a take one of them drew
/// is [`broadcaster_took`]'s to say. Reads only.
///
/// # Errors
///
/// A failed read.
pub async fn post_record(storage: &StorageSqlx, txid: &str) -> Result<Option<PostRecord>> {
    let Some((identity, user)) = crate::store::owner_of(storage.pool(), txid).await? else {
        return Ok(None);
    };
    let auth = AuthId::with_user_id(identity, user);
    Ok(Some(storage.post_record(&auth, txid).await?))
}

async fn table_exists(pool: &SqlitePool, name: &str) -> Result<bool> {
    let found: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?")
            .bind(name)
            .fetch_optional(pool)
            .await?;
    Ok(found.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In memory: hand-made tables on one pool, one task, no wallet's store.
    async fn pool() -> SqlitePool {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query("CREATE TABLE proven_tx_reqs (txid TEXT, status TEXT, proven_tx_id INTEGER, history TEXT NOT NULL DEFAULT '{}')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE proven_txs (txid TEXT, merkle_root TEXT, height INTEGER)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("CREATE TABLE transactions (txid TEXT, status TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    /// A request being looked at again (`unfail`) reads as proof evidence
    /// with no proof link and no stored proof; another word does not.
    #[tokio::test]
    async fn a_request_under_unfail_reads_as_proof_present() {
        let pool = pool().await;
        for (seed, status, present) in [("a", "unfail", true), ("b", "invalid", false)] {
            let txid = seed.repeat(64);
            sqlx::query("INSERT INTO proven_tx_reqs (txid, status) VALUES (?, ?)")
                .bind(&txid)
                .bind(status)
                .execute(&pool)
                .await
                .unwrap();
            let read = proof_present(&pool, &txid).await.unwrap();
            assert_eq!(read, present, "{status}");
        }
    }

    #[tokio::test]
    async fn a_request_past_the_post_or_an_accepting_row_is_taken_and_a_refusal_alone_is_not() {
        let pool = pool().await;
        let (a, b, c, d) = (
            "a".repeat(64),
            "b".repeat(64),
            "c".repeat(64),
            "d".repeat(64),
        );
        for (txid, req, tx) in [
            (&a, "unmined", "unproven"),
            (&b, "unsent", "sending"),
            (&c, "unsent", "unproven"),
            (&d, "sending", "sending"),
        ] {
            sqlx::query("INSERT INTO proven_tx_reqs (txid, status) VALUES (?, ?)")
                .bind(txid)
                .bind(req)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO transactions VALUES (?, ?)")
                .bind(txid)
                .bind(tx)
                .execute(&pool)
                .await
                .unwrap();
        }
        assert!(broadcaster_took(&pool, &a).await.unwrap(), "unmined");
        assert!(!broadcaster_took(&pool, &b).await.unwrap(), "no record");

        sqlx::query("CREATE TABLE broadcast_seen (txid TEXT, provider TEXT, status TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO broadcast_seen VALUES (?, 'arcade', 'rejected'), (?, 'arcade', 'accepted')")
            .bind(&b)
            .bind(&c)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!broadcaster_took(&pool, &b).await.unwrap(), "a refusal row");
        assert!(
            broadcaster_took(&pool, &c).await.unwrap(),
            "an accepting row"
        );

        sqlx::query("CREATE TABLE tracker_states (txid TEXT, word TEXT, hints TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tracker_states VALUES (?, 'announced', '[]')")
            .bind(&d)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            broadcaster_took(&pool, &d).await.unwrap(),
            "the tracker's word"
        );
        assert_eq!(
            first_taken(&pool, [b.as_str(), d.as_str()]).await.unwrap(),
            Some(d.clone())
        );
    }

    async fn request_is_taken(status: &str, proof_id: Option<i64>, proof_row: bool) -> bool {
        let pool = pool().await;
        sqlx::query(
            "INSERT INTO proven_tx_reqs (txid,status,proven_tx_id) VALUES ('subject', ?, ?)",
        )
        .bind(status)
        .bind(proof_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO proven_txs VALUES (?, 'root', 1)")
            .bind(if proof_row { "subject" } else { "unrelated" })
            .execute(&pool)
            .await
            .unwrap();
        broadcaster_took(&pool, "subject").await.unwrap()
    }

    /// B5: the wallet library renames an older version's `accepted` row to
    /// `handed` when it first opens the store. A payment whose only record of
    /// the take is that row is never retired: a broadcaster has its bytes, and
    /// its coins would be spent twice. The same payment with a refusal is not
    /// kept.
    #[tokio::test]
    async fn an_old_acceptance_renamed_to_handed_is_taken() {
        for (word, taken) in [("handed", true), ("rejected", false)] {
            let pool = pool().await;
            sqlx::query("INSERT INTO proven_tx_reqs (txid, status) VALUES ('subject', 'unsent')")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("CREATE TABLE broadcast_seen (txid TEXT, provider TEXT, status TEXT)")
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO broadcast_seen VALUES ('subject', 'arcade', ?)")
                .bind(word)
                .execute(&pool)
                .await
                .unwrap();
            assert_eq!(
                broadcaster_took(&pool, "subject").await.unwrap(),
                taken,
                "{word}"
            );
            assert_eq!(
                first_taken(&pool, ["subject"]).await.unwrap().is_some(),
                taken,
                "{word}: the set the retire would write failed"
            );
        }
    }

    #[tokio::test]
    async fn an_unfail_request_is_taken() {
        assert!(request_is_taken("unfail", None, false).await);
    }

    #[tokio::test]
    async fn an_acceptance_in_post_history_is_taken_but_is_not_a_proof() {
        let pool = pool().await;
        sqlx::query(
            "INSERT INTO proven_tx_reqs (txid,status,history) VALUES ('subject','sending',?)",
        )
        .bind(r#"{"notes":[{"sendWithResults":[{"txid":"subject","status":"success"}]}]}"#)
        .execute(&pool)
        .await
        .unwrap();
        assert!(broadcaster_took(&pool, "subject").await.unwrap());
        assert!(!proof_present(&pool, "subject").await.unwrap());
    }

    #[tokio::test]
    async fn a_failed_or_invalid_request_with_a_linked_proof_is_taken() {
        let taken = [
            ("failed", request_is_taken("failed", Some(1), false).await),
            ("invalid", request_is_taken("invalid", Some(1), false).await),
        ];
        assert_eq!(taken, [("failed", true), ("invalid", true)]);
    }

    #[tokio::test]
    async fn a_failed_or_invalid_request_with_a_proven_tx_is_taken() {
        let taken = [
            ("failed", request_is_taken("failed", None, true).await),
            ("invalid", request_is_taken("invalid", None, true).await),
        ];
        assert_eq!(taken, [("failed", true), ("invalid", true)]);
    }

    #[tokio::test]
    async fn a_failed_or_invalid_request_without_a_proof_is_not_taken() {
        let taken = [
            ("failed", request_is_taken("failed", None, false).await),
            ("invalid", request_is_taken("invalid", None, false).await),
        ];
        assert_eq!(taken, [("failed", false), ("invalid", false)]);
    }

    #[tokio::test]
    async fn a_missing_proven_txs_table_says_nothing() {
        let pool = pool().await;
        sqlx::query("DROP TABLE proven_txs")
            .execute(&pool)
            .await
            .unwrap();
        assert!(!broadcaster_took(&pool, "no-record").await.unwrap());
    }
}
