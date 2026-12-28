//! The hold record's three tables, the host's own beside the toolbox's: a
//! refused payment's hold (`refusal_holds`), the inputs it holds
//! (`refusal_hold_inputs`, keyed by the holding txid, so a later hold of an
//! outpoint an ended hold once listed is its own row) and the upgrade
//! pass's marker (`refusal_hold_meta`). The logic over them is
//! [`crate::refusal_hold`].
//!
//! The schema is the writers' alone: an open and an end run
//! [`ensure_schema`] before they write. Every read here reads
//! `sqlite_master` on the reader and answers "no hold" when a table is
//! absent, so a read never creates the schema and never takes the write
//! lock: a store written before the hold record opens unchanged.

// A sum, a height or an output number that does not fit is refused or read as nothing, never
// wrapped (#751).
#![deny(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use std::collections::HashMap;

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use sqlx::{SqliteConnection, SqlitePool};

pub mod beaten;
pub mod beside;
mod released;
#[cfg(test)]
pub use released::seam;
pub use released::{holds_to_close, payment_words, reopen_released};

/// The three tables, as the writers create them.
const SCHEMA: [&str; 3] = [
    "CREATE TABLE IF NOT EXISTS refusal_holds (\
        txid TEXT PRIMARY KEY, \
        opened_at INTEGER NOT NULL, \
        road TEXT NOT NULL, \
        reason TEXT NOT NULL, \
        held_inputs INTEGER NOT NULL, \
        held_satoshis INTEGER NOT NULL, \
        ended_at INTEGER, \
        ended_by TEXT, \
        CHECK (ended_by IS NULL OR ended_by IN ('proof','competitor','operator')))",
    "CREATE TABLE IF NOT EXISTS refusal_hold_inputs (\
        txid TEXT NOT NULL, \
        source_txid TEXT NOT NULL, \
        vout INTEGER NOT NULL, \
        satoshis INTEGER NOT NULL, \
        PRIMARY KEY (txid, source_txid, vout))",
    "CREATE TABLE IF NOT EXISTS refusal_hold_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
];

/// The tables' names.
pub const TABLES: [&str; 3] = ["refusal_holds", "refusal_hold_inputs", "refusal_hold_meta"];

/// An open hold as the record and the store's words read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenHold {
    /// The holding payment's txid.
    pub txid: String,
    /// When the hold was opened (unix seconds).
    pub opened_at: i64,
    /// The road that opened it.
    pub road: String,
    /// Why it was opened, in words.
    pub reason: String,
    /// How many inputs it holds.
    pub held_inputs: i64,
    /// The satoshis of those inputs.
    pub held_satoshis: i64,
    /// The payment's transaction status, `None` when the store holds no row.
    pub tx_status: Option<String>,
    /// The payment's proof request status, `None` when there is none.
    pub req_status: Option<String>,
}

/// What an open recorded: the inputs held and their satoshis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opened {
    /// How many inputs the hold lists.
    pub held_inputs: i64,
    /// Their satoshis.
    pub held_satoshis: i64,
}

/// How many of `names` are tables of the store, read on the reader.
async fn tables_present(reader: &SqlitePool, names: &[&str]) -> Result<usize> {
    tables_present_on(&mut *reader.acquire().await?, names).await
}

/// [`tables_present`] on `conn`: a write reads it inside its own transaction.
async fn tables_present_on(conn: &mut SqliteConnection, names: &[&str]) -> Result<usize> {
    let mut found = 0;
    for name in names {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .bind(name)
        .fetch_one(&mut *conn)
        .await?;
        if n > 0 {
            found += 1;
        }
    }
    Ok(found)
}

/// Whether the hold and its inputs' tables are there to read.
///
/// # Errors
///
/// A failed read.
pub async fn readable(reader: &SqlitePool) -> Result<bool> {
    Ok(tables_present(reader, &TABLES[..2]).await? == 2)
}

/// Create the three tables when any is missing (the writers' step): read
/// on the reader, the DDL sent to the writer only when something is absent.
///
/// # Errors
///
/// A failed read or write.
pub async fn ensure_schema(storage: &StorageSqlx) -> Result<()> {
    if tables_present(storage.pool(), &TABLES).await? == TABLES.len() {
        return Ok(());
    }
    let mut tx = storage.write_tx().await?;
    for statement in SCHEMA {
        sqlx::query(statement).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Whether `txid` has an open hold. A store without the tables has none.
///
/// # Errors
///
/// A failed read.
pub async fn is_held(reader: &SqlitePool, txid: &str) -> Result<bool> {
    if !readable(reader).await? {
        return Ok(false);
    }
    let found: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM refusal_holds WHERE txid = ? AND ended_at IS NULL")
            .bind(txid)
            .fetch_optional(reader)
            .await?;
    Ok(found.is_some())
}

/// A hold's row as [`open_holds`] and [`holds_to_close`] read it: the
/// hold, its payment's two words, and its end's time (`None` while open).
type HoldRow = (
    String,
    i64,
    String,
    String,
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<i64>,
);

/// The read of [`hold_rows`]: every open hold, and with `?1` every hold
/// ended `operator`, whenever it ended (its whole life), whose payment is
/// alive again: its transaction reads a word other than `failed`, or its
/// request one other than `invalid` and `doubleSpend` (the filter of
/// `refusal_hold::alive_again`, so a released hold whose payment stays
/// failed is never fetched); by `opened_at` and txid. A hold's sum counts a coin
/// listed at 0, another payment having spent it ([`BY_BYTES`]), once that one has
/// failed: it comes back by the end of this hold. (The road `beaten` lists its
/// coins again at each pass.)
pub(crate) const HOLD_ROWS: &str = "SELECT h.txid, h.opened_at, h.road, h.reason, \
     h.held_inputs, h.held_satoshis + (SELECT COALESCE(SUM(o.satoshis), 0) \
       FROM refusal_hold_inputs i \
         CROSS JOIN transactions s ON s.txid = i.source_txid AND s.status <> 'failed' \
         CROSS JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = i.vout \
         LEFT JOIN transactions q ON q.transaction_id = o.spent_by \
       WHERE i.txid = h.txid AND i.satoshis = 0 AND h.road <> 'beaten' \
         AND (q.txid IS h.txid OR COALESCE(q.status, 'failed') = 'failed')), \
     (SELECT t.status FROM transactions t WHERE t.txid = h.txid LIMIT 1) AS tx, \
     (SELECT r.status FROM proven_tx_reqs r WHERE r.txid = h.txid LIMIT 1) AS req, \
     h.ended_at FROM refusal_holds h WHERE h.ended_at IS NULL \
     OR (?1 AND h.ended_by = 'operator' AND (COALESCE(tx, 'failed') <> 'failed' \
     OR COALESCE(req, 'invalid') NOT IN ('invalid', 'doubleSpend'))) \
     ORDER BY h.opened_at, h.txid";

/// The hold rows: the open holds, and with `released` every hold the
/// operator ended whose payment is alive again, whenever it ended
/// ([`HOLD_ROWS`]).
async fn hold_rows(reader: &SqlitePool, released: bool) -> Result<Vec<HoldRow>> {
    Ok(sqlx::query_as(HOLD_ROWS)
        .bind(released)
        .fetch_all(reader)
        .await?)
}

/// A row as an [`OpenHold`], with its end's time.
fn hold_of(row: HoldRow) -> (OpenHold, Option<i64>) {
    let (txid, opened_at, road, reason, held_inputs, held_satoshis, tx, req, ended_at) = row;
    let hold = OpenHold {
        txid,
        opened_at,
        road,
        reason,
        held_inputs,
        held_satoshis,
        tx_status: tx,
        req_status: req,
    };
    (hold, ended_at)
}

/// Every open hold, the oldest first, with its payment's transaction and
/// request words.
///
/// # Errors
///
/// A failed read.
pub async fn open_holds(reader: &SqlitePool) -> Result<Vec<OpenHold>> {
    if !readable(reader).await? {
        return Ok(Vec::new());
    }
    let rows = hold_rows(reader, false).await?;
    Ok(rows.into_iter().map(|r| hold_of(r).0).collect())
}

/// What an open found: a hold opened, an open row already there, a row
/// already there that ended, or no input of ours to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opening {
    /// The hold is opened (or, read without a write, would be).
    Opened(Opened),
    /// An open row is already there: another caller opened it.
    AlreadyOpen,
    /// A row is already there and its hold ended: `(ended_by, ended_at)`.
    Ended(String, i64),
    /// The payment holds no input of ours: nothing to hold.
    NoInput,
}

impl Opening {
    /// The inputs recorded, when the hold was opened.
    #[must_use]
    pub fn opened(self) -> Option<Opened> {
        match self {
            Self::Opened(o) => Some(o),
            _ => None,
        }
    }
}

/// The payment's inputs as the store marks them spent by it: `(source
/// txid, vout, satoshis)`.
const INPUTS: &str = "SELECT s.txid, o.vout, o.satoshis FROM outputs o \
     JOIN transactions p ON o.spent_by = p.transaction_id \
     JOIN transactions s ON o.transaction_id = s.transaction_id \
     WHERE p.txid = ? AND o.spendable = 0 AND s.txid IS NOT NULL \
     ORDER BY s.txid, o.vout";

/// A hold row's end, `Some((ended_by, ended_at))` once ended; `None`
/// inside when it is open; the outer `None` when there is no row.
type RowEnd = Option<(Option<String>, Option<i64>)>;

/// What an open of `txid` would find, read on the reader alone (the dry
/// run's answer): no table, no write.
///
/// # Errors
///
/// A failed read.
pub async fn would_open(reader: &SqlitePool, txid: &str) -> Result<Opening> {
    if readable(reader).await? {
        if let Some(found) = row_end(reader, txid).await? {
            return Ok(found);
        }
    }
    let inputs: Vec<(String, i64, i64)> =
        sqlx::query_as(INPUTS).bind(txid).fetch_all(reader).await?;
    Ok(opening_of(&inputs))
}

/// The answer a row already there gives: open, or ended.
async fn row_end(reader: &SqlitePool, txid: &str) -> Result<Option<Opening>> {
    let row: RowEnd = sqlx::query_as("SELECT ended_by, ended_at FROM refusal_holds WHERE txid = ?")
        .bind(txid)
        .fetch_optional(reader)
        .await?;
    Ok(row.map(|end| match end {
        (Some(by), Some(at)) => Opening::Ended(by, at),
        _ => Opening::AlreadyOpen,
    }))
}

/// The opening `inputs` make, before any row: none, or the sums.
fn opening_of(inputs: &[(String, i64, i64)]) -> Opening {
    if inputs.is_empty() {
        return Opening::NoInput;
    }
    Opening::Opened(sum_of(inputs))
}

/// Open a hold on `txid`: its inputs are the outputs the store marks not
/// spendable and spent by it. Idempotent: a payment with a hold row (open
/// or ended) or with no such input records nothing, and the answer says
/// which ([`Opening`]).
///
/// # Errors
///
/// A failed read or write.
pub async fn open(
    storage: &StorageSqlx,
    txid: &str,
    road: &str,
    reason: &str,
    now: i64,
) -> Result<Opening> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    // A row already there answers before the inputs: a held payment whose
    // input a library step flipped is still held, never "no input".
    let found: RowEnd =
        sqlx::query_as("SELECT ended_by, ended_at FROM refusal_holds WHERE txid = ?")
            .bind(txid)
            .fetch_optional(&mut *tx)
            .await?;
    match found {
        Some((Some(by), Some(at))) => return Ok(Opening::Ended(by, at)),
        Some(_) => return Ok(Opening::AlreadyOpen),
        None => {}
    }
    let inputs = read_inputs(&mut tx, txid).await?;
    let Opening::Opened(opened) = opening_of(&inputs) else {
        return Ok(Opening::NoInput);
    };
    sqlx::query(
        "INSERT INTO refusal_holds \
         (txid, opened_at, road, reason, held_inputs, held_satoshis) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(txid)
    .bind(now)
    .bind(road)
    .bind(reason)
    .bind(opened.held_inputs)
    .bind(opened.held_satoshis)
    .execute(&mut *tx)
    .await?;
    insert_inputs(&mut tx, txid, &inputs).await?;
    tx.commit().await?;
    Ok(Opening::Opened(opened))
}

/// The inputs of `txid` as the store marks them spent by it ([`INPUTS`]),
/// read inside the writer's transaction.
async fn read_inputs(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    txid: &str,
) -> Result<Vec<(String, i64, i64)>> {
    Ok(sqlx::query_as(INPUTS)
        .bind(txid)
        .fetch_all(&mut **tx)
        .await?)
}

/// List `inputs` as the hold of `txid` holds them.
async fn insert_inputs(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    txid: &str,
    inputs: &[(String, i64, i64)],
) -> Result<()> {
    for (source, vout, satoshis) in inputs {
        sqlx::query(
            "INSERT OR IGNORE INTO refusal_hold_inputs (txid, source_txid, vout, satoshis) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(txid)
        .bind(source)
        .bind(vout)
        .bind(satoshis)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Open again the hold of `txid` that ended on a proof: its end cleared,
/// `opened_at` now, its inputs read again (as the store marks them spent by
/// it, listed in place of the ended hold's). `None` when the row is not
/// one ended `proof`, or the payment holds no input of ours now.
///
/// # Errors
///
/// A failed read or write.
pub async fn reopen(storage: &StorageSqlx, txid: &str, now: i64) -> Result<Option<Opened>> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    let inputs = read_inputs(&mut tx, txid).await?;
    let Opening::Opened(opened) = opening_of(&inputs) else {
        return Ok(None);
    };
    let reopened = sqlx::query(
        "UPDATE refusal_holds SET ended_at = NULL, ended_by = NULL, opened_at = ?, \
         held_inputs = ?, held_satoshis = ? WHERE txid = ? AND ended_by = 'proof'",
    )
    .bind(now)
    .bind(opened.held_inputs)
    .bind(opened.held_satoshis)
    .bind(txid)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if reopened == 0 {
        return Ok(None);
    }
    sqlx::query("DELETE FROM refusal_hold_inputs WHERE txid = ?")
        .bind(txid)
        .execute(&mut *tx)
        .await?;
    insert_inputs(&mut tx, txid, &inputs).await?;
    tx.commit().await?;
    Ok(Some(opened))
}

/// The roots of ours whose death by a competitor's checked proof can have
/// retired the held payment `txid` as a member: the parents its hold lists,
/// followed up through failed parents of ours, to each of ours (`is_outgoing`)
/// `failed` with its request `doubleSpend` (the close step's own competitor
/// reading), or with its own hold ended by its competitor
/// (`cleanup-abandoned`, which leaves the request `invalid`), the nearest
/// first, then by txid. The first step is by the coins its hold lists and by its
/// bytes: a coin that was on offer when the hold opened is not listed. A received transaction is never
/// a root, and the walk does not climb through one. Empty when the chain
/// reaches none.
///
/// # Errors
///
/// A failed read.
pub async fn dead_roots_of(reader: &SqlitePool, txid: &str) -> Result<Vec<String>> {
    if !readable(reader).await? {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE up(txid, depth) AS ( \
           SELECT i.source_txid, 1 FROM refusal_hold_inputs i WHERE i.txid = ?1 \
           UNION \
           SELECT i.source_txid, 1 FROM tx_inputs i WHERE i.txid = ?1 \
           UNION \
           SELECT s.txid, up.depth + 1 FROM up \
             JOIN transactions c ON c.txid = up.txid AND c.status = 'failed' \
               AND c.is_outgoing = 1 \
             JOIN outputs o ON o.spent_by = c.transaction_id \
             JOIN transactions s ON s.transaction_id = o.transaction_id \
             WHERE up.depth < 64 AND s.txid IS NOT NULL) \
         SELECT up.txid FROM up \
           JOIN transactions t ON t.txid = up.txid AND t.status = 'failed' \
             AND t.is_outgoing = 1 \
           JOIN proven_tx_reqs r ON r.txid = up.txid AND (r.status = 'doubleSpend' \
             OR EXISTS (SELECT 1 FROM refusal_holds h \
               WHERE h.txid = up.txid AND h.ended_by = 'competitor')) \
         GROUP BY up.txid ORDER BY MIN(up.depth), up.txid",
    )
    .bind(txid)
    .fetch_all(reader)
    .await?)
}

/// End `txid`'s open hold, `ended_by` one of `proof`, `competitor` or
/// `operator` (a judged competitor's end is [`end_by_competitor`]). Answers whether an open hold was ended; the inputs' rows
/// stay as the record of what it held. A beaten payment's own `proof` locks
/// again, in the same write, what the still failed payments built on it spend
/// ([`beaten::lock_the_failed`]). A `proof` ends nothing while the payment's
/// tracker row keeps a competitor's proof and does not read `mined`: the wallet
/// library's word that the payment is proven can outlive its block, and nothing
/// looks at that proof once the hold is ended (#794).
///
/// # Errors
///
/// A failed write, or an `ended_by` the table's check refuses.
pub async fn end_hold(storage: &StorageSqlx, txid: &str, ended_by: &str, now: i64) -> Result<bool> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    if ended_by == "proof" {
        let beside = beaten::word_beside_a_proof(&mut tx, txid).await?;
        if beside.is_some_and(|word| word != "mined") {
            return Ok(false);
        }
    }
    let ended = end_hold_in(&mut tx, txid, ended_by, now).await?;
    if ended && ended_by == "proof" {
        let coins = beaten::lock_the_failed(&mut tx, txid).await?;
        if coins > 0 {
            tracing::warn!(
                marker = "beaten_family_locked_again",
                txid,
                coins,
                "a beaten payment is proven after all: coins that failed payments built on it \
                 spend are locked again until the re-check frees them"
            );
        }
    }
    tx.commit().await?;
    Ok(ended)
}

/// The end's one statement, in the caller's write.
async fn end_hold_in(
    conn: &mut SqliteConnection,
    txid: &str,
    ended_by: &str,
    now: i64,
) -> Result<bool> {
    let ended = sqlx::query(
        "UPDATE refusal_holds SET ended_at = ?, ended_by = ? WHERE txid = ? AND ended_at IS NULL",
    )
    .bind(now)
    .bind(ended_by)
    .bind(txid)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if ended > 0 && ended_by == "operator" {
        mark_released(conn, txid, now).await?;
    }
    Ok(ended > 0)
}

/// Write beside the request's history of `txid`, let go at `now`, that it was, and
/// the same on the wallet library's post record, whose words carry no time: the
/// library writes that record anew at each post and each report of one, so a word
/// that comes after the release stands on a record without the mark
/// ([`told_since_its_release`]).
async fn mark_released(conn: &mut SqliteConnection, txid: &str, now: i64) -> Result<()> {
    sqlx::query(
        "UPDATE proven_tx_reqs SET history = json_set(CASE json_type(history, '$.posts') \
             WHEN 'object' THEN json_set(history, '$.posts.released', json('true')) \
             ELSE history END, '$.released', ?) \
         WHERE txid = ? AND CASE WHEN json_valid(history) \
           THEN json_type(history) = 'object' ELSE 0 END",
    )
    .bind(now)
    .bind(txid)
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether the wallet library wrote its post record in `history`, a request's,
/// after the payment's hold was let go ([`mark_released`]). A release by a version
/// that marked none says nothing.
#[must_use]
pub fn told_since_its_release(history: &str) -> bool {
    let Ok(history) = serde_json::from_str::<serde_json::Value>(history) else {
        return false;
    };
    let posts = &history["posts"];
    history["released"].is_number() && posts.is_object() && posts["released"] != true
}

/// End `txid`'s open hold `competitor`, on what the row of the beaten payment
/// `beaten` (itself, or the one it is built on) kept when its competitor was
/// `judged`. Read again inside this write: where the row keeps anything else
/// by now (the proof let go, or its block said to be replaced), nothing is
/// ended, and the next look judges afresh. Answers whether an open hold was
/// ended.
///
/// # Errors
///
/// A failed read or write.
pub async fn end_by_competitor(
    storage: &StorageSqlx,
    txid: &str,
    (beaten, judged): (&str, &crate::tracker_host::beaten::Beaten),
    now: i64,
) -> Result<bool> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    if crate::tracker_host::beaten::read_on(&mut tx, beaten).await? != *judged {
        return Ok(false);
    }
    let ended = end_hold_in(&mut tx, txid, "competitor", now).await?;
    tx.commit().await?;
    Ok(ended)
}

/// End `txid`'s open hold where no proof of a competitor was found and the
/// asking is over, by the operator's standing word
/// (`REFUSED_PAYMENT_COINS=release`): `operator`, its reason
/// [`beaten::LET_GO_BY_SETTING`], since no proof says that it cannot be mined.
/// Written only where the row of `of` (itself, or the one it is built on) keeps what was `judged`, as
/// [`end_by_competitor`]. Answers whether an open hold was ended.
///
/// # Errors
///
/// A failed read or write.
pub async fn end_by_setting(
    storage: &StorageSqlx,
    txid: &str,
    (of, judged): (&str, &crate::tracker_host::beaten::Beaten),
    now: i64,
) -> Result<bool> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    if crate::tracker_host::beaten::read_on(&mut tx, of).await? != *judged {
        return Ok(false);
    }
    let ended = end_hold_in(&mut tx, txid, "operator", now).await?;
    if ended {
        // A beaten one is of the road from now on, whatever road held it first:
        // none opens another hold of it for the competitor just let go.
        let own = (txid == of).then_some(beaten::BEATEN);
        sqlx::query("UPDATE refusal_holds SET road = COALESCE(?, road), reason = ? WHERE txid = ?")
            .bind(own)
            .bind(beaten::LET_GO_BY_SETTING)
            .bind(txid)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(ended)
}

/// The store's word for the transaction `txid`, `None` with no row.
///
/// # Errors
///
/// A failed read.
pub async fn tx_status(reader: &SqlitePool, txid: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ? LIMIT 1")
            .bind(txid)
            .fetch_optional(reader)
            .await?,
    )
}

/// Whether a coin of the store is still recorded as spent by the payment
/// `txid`.
///
/// # Errors
///
/// A failed read.
pub async fn still_spends(reader: &SqlitePool, txid: &str) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM outputs o JOIN transactions p ON o.spent_by = p.transaction_id \
         WHERE p.txid = ? LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?;
    Ok(found.is_some())
}

/// The coins the open holds keep, by outpoint: `(source txid lowercased, vout)`.
#[derive(Debug, Default)]
pub struct Kept {
    /// Each coin a hold lists, with every hold that lists it, the oldest
    /// first: the txid of the payment that holds it and its hold's road.
    pub listed: HashMap<(String, i64), Vec<(String, String)>>,
    /// Each output that a payment of our own making in a beaten payment's family
    /// made, with the beaten payment ([`beaten::Produced`]).
    pub produced: HashMap<(String, i64), String>,
}

/// A row of [`open_now`]: an open hold and one coin it lists, or none where it
/// lists none.
#[derive(Debug, Clone, sqlx::FromRow)]
struct OpenRow {
    /// The payment held.
    payment: String,
    /// Its hold's road.
    road: String,
    /// The coin's transaction, as stored, its output and its satoshis.
    source: Option<String>,
    vout: Option<i64>,
    satoshis: Option<i64>,
}

impl OpenRow {
    /// The coin's outpoint, its txid lowercased, and its satoshis.
    fn coin(&self) -> Option<((String, i64), i64)> {
        let source = self.source.as_ref()?.to_ascii_lowercase();
        Some(((source, self.vout?), self.satoshis?))
    }

    /// Whether the hold is on road `beaten`.
    fn beaten(&self) -> bool {
        self.road == beaten::BEATEN
    }
}

/// Every open hold with the coins it lists, the oldest first, one that lists
/// none among them: the one reading of what is open, for the gate
/// ([`kept_now`]) and for every sum ([`beside::Beside`]), so the two never
/// part on which payments are held; a coin's satoshis are as [`HOLD_ROWS`] sums
/// them.
async fn open_now(conn: &mut SqliteConnection) -> Result<Vec<OpenRow>> {
    Ok(sqlx::query_as(
        "SELECT h.txid AS payment, h.road, i.source_txid AS source, i.vout, \
           CASE WHEN i.satoshis = 0 AND h.road <> 'beaten' THEN COALESCE((SELECT o.satoshis \
             FROM transactions s \
               CROSS JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = i.vout \
               LEFT JOIN transactions q ON q.transaction_id = o.spent_by \
             WHERE s.txid = i.source_txid AND s.status <> 'failed' \
               AND (q.txid IS h.txid OR COALESCE(q.status, 'failed') = 'failed')), 0) \
             ELSE i.satoshis END AS satoshis \
         FROM refusal_holds h LEFT JOIN refusal_hold_inputs i ON i.txid = h.txid \
         WHERE h.ended_at IS NULL ORDER BY h.opened_at, h.txid",
    )
    .fetch_all(conn)
    .await?)
}

/// The payments of `open` held on road `beaten`, each once: the roots of
/// [`beaten::produced_on`].
fn beaten_of(open: &[OpenRow]) -> Vec<String> {
    let mut roots: Vec<String> = open
        .iter()
        .filter(|row| row.beaten())
        .map(|row| row.payment.clone())
        .collect();
    // The rows of one hold come together.
    roots.dedup();
    roots
}

/// Every coin an open hold keeps (the gate's place 4), after the hold of each
/// payment found beaten is opened ([`beaten`]): so there is no moment between
/// the wallet library's word that a payment is beaten and its coins being
/// withheld. Four reads, however many payments are beaten, and one more while
/// a hold of road `beaten` is open; a write only when a hold is opened. A
/// store without the tables answers none.
///
/// # Errors
///
/// A failed read or write.
pub async fn kept_now(storage: &StorageSqlx, now: i64) -> Result<(Kept, Vec<beaten::Beaten>)> {
    let reader = storage.pool();
    let mut kept = Kept::default();
    if !readable(reader).await? {
        return Ok((kept, Vec::new()));
    }
    let opened = beaten::open_needed(storage, now).await?;
    let conn = &mut *reader.acquire().await?;
    let open = open_now(conn).await?;
    let roots = beaten_of(&open);
    for row in open {
        if let Some((coin, _)) = row.coin() {
            let holds = kept.listed.entry(coin).or_default();
            holds.push((row.payment, row.road));
        }
    }
    for made in beaten::produced_on(conn, &roots).await? {
        let output = (made.txid, made.vout);
        kept.produced.entry(output).or_insert(made.root);
    }
    Ok((kept, opened))
}

/// The open holds: how many, and the satoshis they hold, a coin two holds
/// list counted once ([`beaten::sums`]). A store without the tables answers
/// `(0, 0)`.
///
/// # Errors
///
/// A failed read.
pub async fn open_sum(reader: &SqlitePool) -> Result<(usize, u64)> {
    Ok(beaten::sums(reader).await?.all())
}

/// The open hold of `txid`: `(opened_at, road, reason)`. A store without
/// the tables answers none.
///
/// # Errors
///
/// A failed read.
pub async fn open_hold_of(
    reader: &SqlitePool,
    txid: &str,
) -> Result<Option<(i64, String, String)>> {
    if !readable(reader).await? {
        return Ok(None);
    }
    Ok(sqlx::query_as(
        "SELECT opened_at, road, reason FROM refusal_holds WHERE txid = ? AND ended_at IS NULL",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}

/// The `failed` and the mined payments built on `txid`, at any distance: by the outputs that
/// name one their spender, by the index of what each transaction's bytes
/// spend, and by the coins its own hold lists (one of the `beaten` road lists
/// its whole family's, so it says nothing of what it is itself built on). The
/// wallet library's own walk leaves out a failed one whose coins were given
/// back. Not one that a competitor's proof at the depth ended, nor anything
/// built on that.
///
/// # Errors
///
/// A failed read.
pub async fn ended_above(reader: &SqlitePool, txid: &str) -> Result<Vec<String>> {
    let proven = beaten::proven_end("h");
    // A store no writer of the holds has opened has no hold to read.
    let (listed, beaten, ended) = match readable(reader).await? {
        true => (
            format!(
                "UNION SELECT h.txid FROM above a \
               CROSS JOIN refusal_hold_inputs i ON i.source_txid = a.txid \
               CROSS JOIN refusal_holds h ON h.txid = i.txid AND h.road <> 'beaten' \
                 AND NOT ({proven})"
            ),
            format!(
                "AND NOT EXISTS (SELECT 1 FROM refusal_holds h \
               WHERE h.txid = c.txid AND {proven})"
            ),
            format!(
                "AND NOT EXISTS (SELECT 1 FROM refusal_holds h \
               WHERE h.txid = a.txid AND {proven})"
            ),
        ),
        false => Default::default(),
    };
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "WITH RECURSIVE above(txid) AS ( \
           SELECT lower(?1) \
           UNION SELECT c.txid FROM above a \
             CROSS JOIN transactions p ON p.txid = a.txid \
             CROSS JOIN outputs o ON o.transaction_id = p.transaction_id \
             CROSS JOIN transactions c ON c.transaction_id = o.spent_by \
             WHERE c.txid IS NOT NULL {beaten} \
           UNION SELECT c.txid FROM above a \
             CROSS JOIN tx_inputs i ON i.source_txid = a.txid \
             CROSS JOIN transactions c ON c.txid = i.txid WHERE true {beaten} \
           {listed}) \
         SELECT DISTINCT a.txid FROM above a \
           CROSS JOIN transactions t ON t.txid = a.txid AND t.status IN ('failed', 'completed') \
         WHERE a.txid <> lower(?1) {ended} ORDER BY a.txid"
    )))
    .bind(txid)
    .fetch_all(reader)
    .await?)
}

/// How a hold ended.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct End {
    /// What ended it: `proof`, `competitor` or `operator`.
    pub by: String,
    /// The hold's road.
    pub road: String,
    /// The words the row keeps.
    pub reason: String,
    /// When it ended (unix seconds).
    pub at: i64,
}

impl End {
    /// Whether a competitor's checked proof at the depth ended it: such a
    /// payment can never be mined ([`beaten::proven_end`]).
    #[must_use]
    pub fn proven(&self) -> bool {
        self.by == "competitor" && !beaten::UNPROVEN.contains(&self.reason.as_str())
    }
}

/// How the hold of `txid` ended; `None` where it has none, or an open one.
///
/// # Errors
///
/// A failed read.
pub async fn end_of(reader: &SqlitePool, txid: &str) -> Result<Option<End>> {
    if !readable(reader).await? {
        return Ok(None);
    }
    Ok(sqlx::query_as(
        "SELECT ended_by AS by, road, reason, ended_at AS at FROM refusal_holds WHERE txid = ? AND ended_at IS NOT NULL",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}

/// Write on the wallet library's post record of each of `txids` that a road of
/// this wallet judged its last words and retired it. The library writes that
/// object anew at each post and each report of one, so a word that comes later
/// takes the mark off. A payment posted before the library kept such a record
/// has none, and is marked beside it: [`judged_mark`] reads that mark only for
/// as long as there is no record. Not one that failed under its own open hold: the
/// end of that hold judges it.
///
/// # Errors
///
/// A failed write; one not marked is taken for unjudged, and kept.
pub async fn mark_judged(storage: &StorageSqlx, txids: &[&str]) -> Result<()> {
    for txid in txids {
        if is_held(storage.pool(), txid).await? {
            continue;
        }
        sqlx::query(
            "UPDATE proven_tx_reqs SET history = json_set(history, \
               CASE json_type(history, '$.posts') WHEN 'object' THEN '$.posts.retired' \
                 ELSE '$.retired' END, json('true')) \
             WHERE txid = ? AND CASE WHEN json_valid(history) \
               THEN json_type(history) = 'object' ELSE 0 END",
        )
        .bind(txid)
        .write_on(storage)
        .await?;
    }
    Ok(())
}

/// Whether `history`, a request's, says that a road judged the payment's last
/// words when it retired it ([`mark_judged`]).
#[must_use]
pub fn judged_mark(history: &str) -> bool {
    let Ok(history) = serde_json::from_str::<serde_json::Value>(history) else {
        return false;
    };
    let posts = &history["posts"];
    let at = if posts.is_object() { posts } else { &history };
    at["retired"] == true
}

/// The coins a hold of `?1` lists where no other hold can be opened for it: each
/// coin of ours that its bytes spend, or that its columns name it the spender of.
/// One that will not come back by its end is listed at 0 satoshis, withheld and in
/// no sum: another payment that stands spends it, or a failed one made it. Listed all the
/// same, so that it is not offered when that other payment ends. Never one that is on offer:
/// what was given back stays given back.
const BY_BYTES: &str = "WITH its(output_id) AS ( \
       SELECT o.output_id FROM transactions p \
         JOIN outputs o ON o.spent_by = p.transaction_id AND o.spendable = 0 \
         WHERE p.txid = ?1 \
       UNION \
       SELECT o.output_id FROM tx_inputs i \
         JOIN transactions s ON s.txid = i.source_txid \
         JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = i.source_vout \
         WHERE i.txid = ?1 AND (o.basket_id IS NOT NULL OR o.spent_by IS NOT NULL) \
           AND NOT (o.spendable = 1 AND o.spent_by IS NULL AND s.status <> 'failed')) \
     SELECT s.txid, o.vout, MAX(CASE \
         WHEN s.status = 'failed' OR (q.status <> 'failed' AND q.txid IS NOT ?1) THEN 0 \
         ELSE o.satoshis END) \
       FROM its JOIN outputs o ON o.output_id = its.output_id \
         JOIN transactions s ON s.transaction_id = o.transaction_id AND s.txid IS NOT NULL \
         LEFT JOIN transactions q ON q.transaction_id = o.spent_by \
       GROUP BY s.txid, o.vout";

/// What [`open_by_bytes`] would hold of `txid`, read on the reader alone.
///
/// # Errors
///
/// A failed read.
pub async fn would_open_by_bytes(reader: &SqlitePool, txid: &str) -> Result<Opened> {
    let inputs: Vec<(String, i64, i64)> = sqlx::query_as(BY_BYTES)
        .bind(txid)
        .fetch_all(reader)
        .await?;
    Ok(sum_of(&inputs))
}

/// How many `inputs` there are and their satoshis.
fn sum_of(inputs: &[(String, i64, i64)]) -> Opened {
    Opened {
        held_inputs: i64::try_from(inputs.len()).unwrap_or(i64::MAX),
        held_satoshis: inputs.iter().map(|(_, _, sats)| *sats).sum(),
    }
}

/// Hold `txid` whatever its coins' columns say: a payment that may still be
/// mined, and that no other hold can be opened for. It lists the coins of
/// [`BY_BYTES`]; a payment that spends no coin of ours is held with none, so that
/// `release-held` can end it. A hold that ended is opened again on its row, on
/// the road that opens it now.
/// Answers whether this call opened it.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_by_bytes(
    storage: &StorageSqlx,
    txid: &str,
    (road, reason): (&str, &str),
    now: i64,
) -> Result<Option<Opened>> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    let inputs: Vec<(String, i64, i64)> = sqlx::query_as(BY_BYTES)
        .bind(txid)
        .fetch_all(&mut *tx)
        .await?;
    let opened = sum_of(&inputs);
    let wrote = sqlx::query(
        "INSERT INTO refusal_holds \
           (txid, opened_at, road, reason, held_inputs, held_satoshis) VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(txid) DO UPDATE SET opened_at = excluded.opened_at, \
           road = excluded.road, reason = excluded.reason, held_inputs = excluded.held_inputs, \
           held_satoshis = excluded.held_satoshis, ended_at = NULL, ended_by = NULL \
         WHERE ended_at IS NOT NULL",
    )
    .bind(txid)
    .bind(now)
    .bind(road)
    .bind(reason)
    .bind(opened.held_inputs)
    .bind(opened.held_satoshis)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if wrote == 0 {
        return Ok(None);
    }
    sqlx::query("DELETE FROM refusal_hold_inputs WHERE txid = ?")
        .bind(txid)
        .execute(&mut *tx)
        .await?;
    insert_inputs(&mut tx, txid, &inputs).await?;
    tx.commit().await?;
    Ok(Some(opened))
}

/// The default basket's spendable sum beside the holds: a coin a hold keeps is
/// not in it, whatever its column reads ([`beside::Beside::basket_sats`]).
///
/// # Errors
///
/// A failed read.
pub async fn basket_beside_holds(reader: &SqlitePool) -> Result<u64> {
    beside::Beside::read(reader)
        .await?
        .basket_sats(reader)
        .await
}

/// End `txid`'s open hold by the operator's `release-held`, and write the
/// note `{"what":"operatorRelease"}` on its request's history, in one
/// transaction; with `retire_already_made` the note says so
/// (`"retireAlreadyMade":true`: the payment was already failed when this
/// run found it, so the run retired nothing and ended the hold on the
/// fresh definitive absence). Answers whether an open hold was ended
/// (nothing is written when none was).
///
/// # Errors
///
/// A failed read or write.
pub async fn end_by_operator(
    storage: &StorageSqlx,
    txid: &str,
    now: i64,
    retire_already_made: bool,
) -> Result<bool> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    if !end_hold_in(&mut tx, txid, "operator", now).await? {
        return Ok(false);
    }
    let history: Option<String> =
        sqlx::query_scalar("SELECT history FROM proven_tx_reqs WHERE txid = ? LIMIT 1")
            .bind(txid)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(history) = history {
        sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
            .bind(with_note(&history, now, retire_already_made))
            .bind(txid)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// `history` with the operator's release note added to its `notes`, in
/// the library's shape (`what`, `when`); a history that is not an object
/// is kept under `previous`.
fn with_note(history: &str, now: i64, retire_already_made: bool) -> String {
    let mut value: serde_json::Value = serde_json::from_str(history)
        .unwrap_or_else(|_| serde_json::json!({ "previous": history }));
    if !value.is_object() {
        value = serde_json::json!({ "previous": value });
    }
    let when = chrono::DateTime::from_timestamp(now, 0)
        .map(|t| t.to_rfc3339())
        .unwrap_or_default();
    let mut note = serde_json::json!({ "what": "operatorRelease", "when": when });
    if retire_already_made {
        note["retireAlreadyMade"] = serde_json::Value::Bool(true);
    }
    match value.get_mut("notes") {
        Some(serde_json::Value::Array(notes)) => notes.push(note),
        _ => value["notes"] = serde_json::json!([note]),
    }
    value.to_string()
}

/// The broadcast memory's row that says a broadcaster took `txid`, `(the
/// provider, its word)`: an accepting word (`accepted`, `seen`, `mined`), or `handed`,
/// which an older version's `accepted` row is renamed to
/// ([`crate::retire_guard`]).
/// `None` without one, or without the memory's table.
///
/// # Errors
///
/// A failed read.
pub async fn memory_taker(reader: &SqlitePool, txid: &str) -> Result<Option<(String, String)>> {
    if tables_present(reader, &["broadcast_seen"]).await? == 0 {
        return Ok(None);
    }
    Ok(sqlx::query_as(
        "SELECT provider, status FROM broadcast_seen \
         WHERE txid = ? AND status IN ('accepted', 'handed', 'seen', 'mined') ORDER BY provider LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}

/// What [`claim_request`] found of a held payment's request just before the
/// retire writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The request read this word and now reads `invalid`, so no post
    /// starts from it; the retire writes it as before.
    Claimed(String),
    /// Nothing to claim: no request, or it reads `invalid`,
    /// `doubleSpend` or `completed` already.
    Unclaimed,
    /// It reads `sending`: a post of it is in flight.
    Sending,
    /// It moved to this word between the read and the claim.
    Moved(String),
}

/// Claim `txid`'s request for the retire: one compare-and-set from the word
/// it reads to `invalid`, so a post that starts after the claim finds no
/// request to send, and a post that started before it is seen (`sending`).
///
/// # Errors
///
/// A failed read or write.
pub async fn claim_request(storage: &StorageSqlx, txid: &str) -> Result<Claim> {
    let word = request_word(storage.pool(), txid).await?;
    let prior = match word.as_deref() {
        None | Some("invalid" | "doubleSpend" | "completed") => return Ok(Claim::Unclaimed),
        Some("sending") => return Ok(Claim::Sending),
        Some(prior) => prior.to_string(),
    };
    let claimed =
        sqlx::query("UPDATE proven_tx_reqs SET status = 'invalid' WHERE txid = ? AND status = ?")
            .bind(txid)
            .bind(&prior)
            .write_on(storage)
            .await?
            .rows_affected();
    if claimed > 0 {
        return Ok(Claim::Claimed(prior));
    }
    Ok(match request_word(storage.pool(), txid).await?.as_deref() {
        Some("sending") => Claim::Sending,
        moved => Claim::Moved(moved.unwrap_or("none").to_string()),
    })
}

/// Give `txid`'s request back the word [`claim_request`] took from it, when
/// it still reads `invalid` (the retire wrote nothing over it).
///
/// # Errors
///
/// A failed write.
pub async fn unclaim_request(storage: &StorageSqlx, txid: &str, prior: &str) -> Result<()> {
    sqlx::query("UPDATE proven_tx_reqs SET status = ? WHERE txid = ? AND status = 'invalid'")
        .bind(prior)
        .bind(txid)
        .write_on(storage)
        .await?;
    Ok(())
}

/// The word of `txid`'s proof request, `None` with no request.
pub(crate) async fn request_word(reader: &SqlitePool, txid: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT status FROM proven_tx_reqs WHERE txid = ? LIMIT 1")
            .bind(txid)
            .fetch_optional(reader)
            .await?,
    )
}
