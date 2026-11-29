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

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::SqlitePool;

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
    /// The words for the absence, or the upgrade pass's label.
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
    let mut found = 0;
    for name in names {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .bind(name)
        .fetch_one(reader)
        .await?;
        if n > 0 {
            found += 1;
        }
    }
    Ok(found)
}

/// Whether the hold and its inputs' tables are there to read.
async fn readable(reader: &SqlitePool) -> Result<bool> {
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

/// Every outpoint an open hold lists, `(source txid, vout)`, each once.
///
/// # Errors
///
/// A failed read.
pub async fn held_outpoints(reader: &SqlitePool) -> Result<Vec<(String, u32)>> {
    if !readable(reader).await? {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT DISTINCT i.source_txid, i.vout FROM refusal_hold_inputs i \
         JOIN refusal_holds h ON h.txid = i.txid \
         WHERE h.ended_at IS NULL ORDER BY i.source_txid, i.vout",
    )
    .fetch_all(reader)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(txid, vout)| Some((txid, u32::try_from(vout).ok()?)))
        .collect())
}

/// An open hold's row as [`open_holds`] reads it.
type HoldRow = (
    String,
    i64,
    String,
    String,
    i64,
    i64,
    Option<String>,
    Option<String>,
);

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
    let rows: Vec<HoldRow> = sqlx::query_as(
        "SELECT h.txid, h.opened_at, h.road, h.reason, h.held_inputs, h.held_satoshis, \
         (SELECT t.status FROM transactions t WHERE t.txid = h.txid LIMIT 1), \
         (SELECT r.status FROM proven_tx_reqs r WHERE r.txid = h.txid LIMIT 1) \
         FROM refusal_holds h WHERE h.ended_at IS NULL ORDER BY h.opened_at, h.txid",
    )
    .fetch_all(reader)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(txid, opened_at, road, reason, held_inputs, held_satoshis, tx, req)| OpenHold {
                txid,
                opened_at,
                road,
                reason,
                held_inputs,
                held_satoshis,
                tx_status: tx,
                req_status: req,
            },
        )
        .collect())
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
    Opening::Opened(Opened {
        held_inputs: i64::try_from(inputs.len()).unwrap_or(i64::MAX),
        held_satoshis: inputs.iter().map(|(_, _, sats)| *sats).sum(),
    })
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

/// The root of ours whose death by a competitor's checked proof retired the
/// held payment `txid` as a member: the parents its hold lists, followed up
/// through failed parents of ours, to one of ours (`is_outgoing`) `failed`
/// with its request `doubleSpend` (the close step's own competitor
/// reading). A received transaction is never the root, and the walk does
/// not climb through one. `None` when the chain reaches none.
///
/// # Errors
///
/// A failed read.
pub async fn dead_root_of(reader: &SqlitePool, txid: &str) -> Result<Option<String>> {
    if !readable(reader).await? {
        return Ok(None);
    }
    let root: Option<String> = sqlx::query_scalar(
        "WITH RECURSIVE up(txid, depth) AS ( \
           SELECT i.source_txid, 1 FROM refusal_hold_inputs i WHERE i.txid = ? \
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
           JOIN proven_tx_reqs r ON r.txid = up.txid AND r.status = 'doubleSpend' \
         ORDER BY up.depth LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?;
    Ok(root)
}

/// End `txid`'s open hold, `ended_by` one of `proof`, `competitor` or
/// `operator`. Answers whether an open hold was ended; the inputs' rows
/// stay as the record of what it held.
///
/// # Errors
///
/// A failed write, or an `ended_by` the table's check refuses.
pub async fn end(storage: &StorageSqlx, txid: &str, ended_by: &str, now: i64) -> Result<bool> {
    ensure_schema(storage).await?;
    let ended = sqlx::query(
        "UPDATE refusal_holds SET ended_at = ?, ended_by = ? WHERE txid = ? AND ended_at IS NULL",
    )
    .bind(now)
    .bind(ended_by)
    .bind(txid)
    .execute(&mut *crate::store::writer(storage).await?)
    .await?
    .rows_affected();
    Ok(ended > 0)
}

/// The default basket's spendable sum, read from the store: the rows
/// `bsv-wallet balance` counts, which the error line at the share reads
/// beside the held sum ([`crate::refusal_hold::alarm_at_share`]). The toolbox's `list_outputs` (0.12.0) lists an output when
/// `spendable = 1` and its creating transaction is `completed`, `unproven`,
/// `nosend` or `sending`, in the named basket (`is_deleted = 0`); it asks
/// nothing of `spent_by`, so neither does this. The repair passes read it
/// before and after they write, so the line they print is the balance's
/// own move, never a sum of the rows they touched (#53).
///
/// # Errors
///
/// A failed read.
pub async fn default_basket_sats(pool: &SqlitePool) -> Result<u64> {
    let sats: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(o.satoshis), 0) FROM outputs o \
         JOIN transactions t ON t.transaction_id = o.transaction_id \
         JOIN output_baskets b ON b.basket_id = o.basket_id \
         WHERE o.spendable = 1 \
           AND t.status IN ('completed', 'unproven', 'nosend', 'sending') \
           AND b.name = 'default' AND b.is_deleted = 0",
    )
    .fetch_one(pool)
    .await?;
    Ok(sats.max(0) as u64)
}

/// The upgrade pass's marker key in `refusal_hold_meta`.
const UPGRADE_MARKER: &str = "upgrade_pass";

/// Whether the upgrade pass's marker is on record, read on the reader (a
/// store without the meta table has none).
///
/// # Errors
///
/// A failed read.
pub async fn upgrade_marked(reader: &SqlitePool) -> Result<bool> {
    if tables_present(reader, &TABLES[2..]).await? == 0 {
        return Ok(false);
    }
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM refusal_hold_meta WHERE key = ?")
        .bind(UPGRADE_MARKER)
        .fetch_optional(reader)
        .await?;
    Ok(found.is_some())
}

/// A row retired before the hold setting, as the upgrade pass reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retired {
    /// The payment's txid.
    pub txid: String,
    /// A parent of ours it spends is `failed`.
    pub failed_parent: bool,
    /// Its request's history carries the library's refusal note.
    pub refusal_hint: bool,
}

/// Every outgoing transaction of ours `failed` with its request `invalid`,
/// with at least one input spent by it and not spendable: the upgrade
/// pass's candidates (their proof is read by the caller).
///
/// # Errors
///
/// A failed read.
pub async fn retired_awaiting_recheck(reader: &SqlitePool) -> Result<Vec<Retired>> {
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT t.txid, \
           EXISTS (SELECT 1 FROM outputs o JOIN transactions s ON s.transaction_id = o.transaction_id \
                   WHERE o.spent_by = t.transaction_id AND s.status = 'failed'), \
           (r.history LIKE '%\"sendWaitingHint\"%' OR r.history LIKE '%\"immediateBroadcastHint\"%') \
         FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid \
         WHERE t.is_outgoing = 1 AND t.txid IS NOT NULL AND t.status = 'failed' \
           AND r.status = 'invalid' \
           AND EXISTS (SELECT 1 FROM outputs o WHERE o.spent_by = t.transaction_id AND o.spendable = 0) \
         ORDER BY t.transaction_id",
    )
    .fetch_all(reader)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(txid, parent, hint)| Retired {
            txid,
            failed_parent: parent != 0,
            refusal_hint: hint != 0,
        })
        .collect())
}

/// The inputs of `txid` the upgrade pass holds: as an open reads them,
/// less every input whose locked-input re-check verdict is the terminal
/// spent one (the library's `spent-proven`).
async fn upgrade_inputs<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    txid: &str,
    checks: bool,
) -> Result<Vec<(String, i64, i64)>> {
    let sql = if checks {
        "SELECT s.txid, o.vout, o.satoshis FROM outputs o \
         JOIN transactions p ON o.spent_by = p.transaction_id \
         JOIN transactions s ON o.transaction_id = s.transaction_id \
         WHERE p.txid = ? AND o.spendable = 0 AND s.txid IS NOT NULL \
           AND NOT EXISTS (SELECT 1 FROM locked_input_checks c \
                           WHERE c.output_id = o.output_id AND c.last_verdict = 'spent-proven') \
         ORDER BY s.txid, o.vout"
    } else {
        INPUTS
    };
    Ok(sqlx::query_as(sql).bind(txid).fetch_all(executor).await?)
}

/// Hold each of `txids` by the road `upgrade` with `reason`, its inputs
/// less the terminal spent ones, and write the pass's marker, in one
/// transaction. Answers the holds opened `(txid, held)` and the txids left
/// with no input. A row with a hold row already is left as it is.
///
/// # Errors
///
/// A failed read or write.
pub async fn hold_upgraded(
    storage: &StorageSqlx,
    txids: &[String],
    reason: &str,
    now: i64,
) -> Result<(Vec<(String, Opened)>, Vec<String>)> {
    ensure_schema(storage).await?;
    let checks = tables_present(storage.pool(), &["locked_input_checks"]).await? == 1;
    let mut tx = storage.write_tx().await?;
    let (mut held, mut empty) = (Vec::new(), Vec::new());
    for txid in txids {
        let inputs = upgrade_inputs(&mut *tx, txid, checks).await?;
        let Opening::Opened(opened) = opening_of(&inputs) else {
            empty.push(txid.clone());
            continue;
        };
        let added = sqlx::query(
            "INSERT OR IGNORE INTO refusal_holds \
             (txid, opened_at, road, reason, held_inputs, held_satoshis) \
             VALUES (?, ?, 'upgrade', ?, ?, ?)",
        )
        .bind(txid)
        .bind(now)
        .bind(reason)
        .bind(opened.held_inputs)
        .bind(opened.held_satoshis)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if added == 1 {
            insert_inputs(&mut tx, txid, &inputs).await?;
            held.push((txid.clone(), opened));
        }
    }
    sqlx::query("INSERT OR IGNORE INTO refusal_hold_meta (key, value) VALUES (?, ?)")
        .bind(UPGRADE_MARKER)
        .bind(now.to_string())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((held, empty))
}

/// What [`hold_upgraded`] would hold of `txids`, read on the reader alone
/// (the dry run's preview): `(txid, held)` for each it would hold, and the
/// txids left with no input. Writes nothing and creates no table.
///
/// # Errors
///
/// A failed read.
pub async fn would_hold_upgraded(
    reader: &SqlitePool,
    txids: &[String],
) -> Result<(Vec<(String, Opened)>, Vec<String>)> {
    let checks = tables_present(reader, &["locked_input_checks"]).await? == 1;
    let (mut held, mut empty) = (Vec::new(), Vec::new());
    for txid in txids {
        if readable(reader).await? && row_end(reader, txid).await?.is_some() {
            continue;
        }
        match opening_of(&upgrade_inputs(reader, txid, checks).await?) {
            Opening::Opened(opened) => held.push((txid.clone(), opened)),
            _ => empty.push(txid.clone()),
        }
    }
    Ok((held, empty))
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

/// Every outpoint an open hold lists, `(source txid lowercased, vout)`, with
/// the txid of the hold that lists it and whether that hold is of road
/// `upgrade` (the gate's place 4). A store without the tables answers none.
///
/// # Errors
///
/// A failed read.
pub async fn held_inputs(
    reader: &SqlitePool,
) -> Result<std::collections::HashMap<(String, i64), (String, bool)>> {
    if !readable(reader).await? {
        return Ok(std::collections::HashMap::new());
    }
    let rows: Vec<(String, i64, String, bool)> = sqlx::query_as(
        "SELECT i.source_txid, i.vout, h.txid, h.road = 'upgrade' FROM refusal_hold_inputs i \
         JOIN refusal_holds h ON h.txid = i.txid \
         WHERE h.ended_at IS NULL ORDER BY h.opened_at, h.txid",
    )
    .fetch_all(reader)
    .await?;
    let mut held = std::collections::HashMap::new();
    for (source, vout, holder, upgrade) in rows {
        held.entry((source.to_ascii_lowercase(), vout))
            .or_insert((holder, upgrade));
    }
    Ok(held)
}

/// The open holds: how many, and the satoshis they hold. A store without
/// the tables answers `(0, 0)`.
///
/// # Errors
///
/// A failed read.
pub async fn open_sum(reader: &SqlitePool) -> Result<(usize, u64)> {
    if !readable(reader).await? {
        return Ok((0, 0));
    }
    let (count, sats): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(held_satoshis), 0) FROM refusal_holds WHERE ended_at IS NULL",
    )
    .fetch_one(reader)
    .await?;
    Ok((
        usize::try_from(count).unwrap_or(0),
        u64::try_from(sats).unwrap_or(0),
    ))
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

/// The default basket's spendable sum ([`default_basket_sats`]) less every
/// coin an open hold lists: the basket beside the held sum, so a held input
/// whose column a library step flipped back is counted once, as held. A
/// store without the record's tables answers the plain sum.
///
/// # Errors
///
/// A failed read.
pub async fn basket_beside_holds(reader: &SqlitePool) -> Result<u64> {
    if !readable(reader).await? {
        return default_basket_sats(reader).await;
    }
    let sats: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(o.satoshis), 0) FROM outputs o \
         JOIN transactions t ON t.transaction_id = o.transaction_id \
         JOIN output_baskets b ON b.basket_id = o.basket_id \
         WHERE o.spendable = 1 \
           AND t.status IN ('completed', 'unproven', 'nosend', 'sending') \
           AND b.name = 'default' AND b.is_deleted = 0 \
           AND NOT EXISTS (SELECT 1 FROM refusal_hold_inputs i \
             JOIN refusal_holds h ON h.txid = i.txid AND h.ended_at IS NULL \
             WHERE i.source_txid = t.txid AND i.vout = o.vout)",
    )
    .fetch_one(reader)
    .await?;
    Ok(u64::try_from(sats).unwrap_or(0))
}

/// End `txid`'s open hold by the operator's `release-held`, and write the
/// note `{"what":"operatorRelease"}` on its request's history, in one
/// transaction; with `retire_already_made` the note says so
/// (`"retireAlreadyMade":true`: an earlier run retired the payment and
/// stopped before the hold's end). Answers whether an open hold was ended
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
    let ended = sqlx::query(
        "UPDATE refusal_holds SET ended_at = ?, ended_by = 'operator' \
         WHERE txid = ? AND ended_at IS NULL",
    )
    .bind(now)
    .bind(txid)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if ended == 0 {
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
/// provider, its word)`: an accepting word (`accepted`, `seen`, `mined`).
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
         WHERE txid = ? AND status IN ('accepted', 'seen', 'mined') ORDER BY provider LIMIT 1",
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
            .execute(&mut *crate::store::writer(storage).await?)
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
        .execute(&mut *crate::store::writer(storage).await?)
        .await?;
    Ok(())
}

/// The word of `txid`'s proof request, `None` with no request.
async fn request_word(reader: &SqlitePool, txid: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT status FROM proven_tx_reqs WHERE txid = ? LIMIT 1")
            .bind(txid)
            .fetch_optional(reader)
            .await?,
    )
}
