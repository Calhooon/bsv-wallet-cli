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

/// Open a hold on `txid`: its inputs are the outputs the store marks not
/// spendable and spent by it. Idempotent: a payment with a hold row (open
/// or ended) or with no such input records nothing and answers `None`.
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
) -> Result<Option<Opened>> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    let inputs: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT s.txid, o.vout, o.satoshis FROM outputs o \
         JOIN transactions p ON o.spent_by = p.transaction_id \
         JOIN transactions s ON o.transaction_id = s.transaction_id \
         WHERE p.txid = ? AND o.spendable = 0 AND s.txid IS NOT NULL \
         ORDER BY s.txid, o.vout",
    )
    .bind(txid)
    .fetch_all(&mut *tx)
    .await?;
    if inputs.is_empty() {
        return Ok(None);
    }
    let opened = Opened {
        held_inputs: i64::try_from(inputs.len())?,
        held_satoshis: inputs.iter().map(|(_, _, sats)| *sats).sum(),
    };
    let added = sqlx::query(
        "INSERT OR IGNORE INTO refusal_holds \
         (txid, opened_at, road, reason, held_inputs, held_satoshis) VALUES (?, ?, ?, ?, ?, ?)",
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
    if added == 0 {
        return Ok(None);
    }
    for (source, vout, satoshis) in &inputs {
        sqlx::query(
            "INSERT OR IGNORE INTO refusal_hold_inputs (txid, source_txid, vout, satoshis) \
             VALUES (?, ?, ?, ?)",
        )
        .bind(txid)
        .bind(source)
        .bind(vout)
        .bind(satoshis)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Some(opened))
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
