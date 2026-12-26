//! The replacements an older version's `respend` left, in the host's own
//! table beside the toolbox's: `respend_links`, one row per replacement,
//! with the payment it replaces (`phantom_id`), its own row
//! (`replacement_id`) and `settled`. This version adds no row and makes no
//! table: a store without one has none. The logic over it is
//! [`crate::respend`].
//!
//! `settled` is 1 once nothing more is owed for the row: the replacement's
//! proof moved the payment's inputs to it, or it was ended without ever
//! being handed over (its transaction then reads `failed`). The columns a
//! later release of the command added (`kind`, `word_at`, `said_at`) are
//! left as they are and not read.

// A sum, a height or an output number that does not fit is refused or read as nothing, never
// wrapped (#751).
#![deny(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use sqlx::{FromRow, SqlitePool};

/// An unsettled replacement and its bytes.
#[derive(Debug, FromRow)]
pub struct Unsettled {
    /// The payment it replaces.
    pub phantom_id: i64,
    /// The replacement's user.
    pub user_id: i64,
    /// The replacement's txid.
    pub txid: String,
    /// The replacement's bytes, from wherever the store keeps them.
    pub raw_tx: Option<Vec<u8>>,
    /// The payment's txid.
    pub payment_txid: String,
    /// The payment's bytes, from its row or its request.
    pub payment_raw_tx: Option<Vec<u8>>,
}

/// A replacement signed and never handed over.
#[derive(Debug, FromRow)]
pub struct Unsent {
    /// The replacement's user.
    pub user_id: i64,
    /// That user's identity key.
    pub identity_key: String,
    /// The action's reference.
    pub reference: String,
    /// The replacement's txid.
    pub txid: String,
}

/// An unsettled replacement whose proof the toolbox holds and whose
/// payment reads `doubleSpend`.
#[derive(Debug, FromRow)]
pub struct Proven {
    /// The payment it replaces.
    pub phantom_id: i64,
    /// The replacement's row.
    pub replacement_id: i64,
    /// The replacement's txid.
    pub txid: String,
    /// The bytes stored with the proof.
    pub raw_tx: Option<Vec<u8>>,
    /// The stored path.
    pub merkle_path: Vec<u8>,
    /// The path's height.
    pub height: i64,
    /// The path's block.
    pub block_hash: String,
}

/// Whether the store has the table.
async fn exists(reader: &SqlitePool) -> Result<bool> {
    super::has_column(reader, "respend_links", "settled").await
}

/// Every unsettled replacement.
///
/// # Errors
///
/// The reader's fault.
pub async fn unsettled(reader: &SqlitePool) -> Result<Vec<Unsettled>> {
    if !exists(reader).await? {
        return Ok(vec![]);
    }
    Ok(sqlx::query_as(
        "SELECT l.phantom_id, t.user_id, COALESCE(t.txid, '') AS txid, \
           COALESCE(t.raw_tx, r.raw_tx, p.raw_tx) AS raw_tx, \
           COALESCE(f.txid, '') AS payment_txid, COALESCE(f.raw_tx, q.raw_tx) AS payment_raw_tx \
         FROM respend_links l JOIN transactions t ON t.transaction_id = l.replacement_id \
         JOIN transactions f ON f.transaction_id = l.phantom_id \
         LEFT JOIN proven_tx_reqs q ON q.txid = f.txid \
         LEFT JOIN proven_tx_reqs r ON r.txid = t.txid \
         LEFT JOIN proven_txs p ON p.proven_tx_id = t.proven_tx_id WHERE l.settled = 0",
    )
    .fetch_all(reader)
    .await?)
}

/// Every replacement still `unsigned`.
///
/// # Errors
///
/// The reader's fault.
pub async fn unsent(reader: &SqlitePool) -> Result<Vec<Unsent>> {
    if !exists(reader).await? {
        return Ok(vec![]);
    }
    Ok(sqlx::query_as(
        "SELECT t.user_id, u.identity_key, t.reference, COALESCE(t.txid, '') AS txid \
         FROM respend_links l JOIN transactions t ON t.transaction_id = l.replacement_id \
         JOIN users u ON u.user_id = t.user_id WHERE t.status = 'unsigned'",
    )
    .fetch_all(reader)
    .await?)
}

/// Every unsettled replacement proven against a payment that reads
/// `doubleSpend`.
///
/// # Errors
///
/// The reader's fault.
pub async fn proven(reader: &SqlitePool) -> Result<Vec<Proven>> {
    if !exists(reader).await? {
        return Ok(vec![]);
    }
    Ok(sqlx::query_as(
        "SELECT l.phantom_id, l.replacement_id, COALESCE(t.txid, '') AS txid, p.raw_tx, \
           p.merkle_path, p.height, \
           p.block_hash \
         FROM respend_links l JOIN transactions t ON t.transaction_id = l.replacement_id \
         JOIN transactions f ON f.transaction_id = l.phantom_id \
         JOIN proven_tx_reqs r ON r.txid = f.txid \
         JOIN proven_txs p ON p.proven_tx_id = t.proven_tx_id \
         WHERE l.settled = 0 AND r.status = 'doubleSpend' AND t.status = 'completed'",
    )
    .fetch_all(reader)
    .await?)
}

/// Keep `inputs` of `user_id` spent by the payment `phantom_id`, unless
/// another action spends them.
///
/// # Errors
///
/// The writer's fault.
pub async fn reserve(
    storage: &StorageSqlx,
    phantom_id: i64,
    user_id: i64,
    inputs: &[(String, u32)],
) -> Result<()> {
    for (txid, vout) in inputs {
        sqlx::query(
            "UPDATE outputs SET spendable = 0, spent_by = ? WHERE user_id = ? AND txid = ? \
             AND vout = ? AND (spent_by IS NULL OR spent_by = ?)",
        )
        .bind(phantom_id)
        .bind(user_id)
        .bind(txid)
        .bind(i64::from(*vout))
        .bind(phantom_id)
        .write_on(storage)
        .await?;
    }
    Ok(())
}

/// Close the link of every replacement that ended without being handed
/// over: its transaction reads `failed` and no proof request was ever made
/// for it (the hand-over makes one).
///
/// # Errors
///
/// The reader's or the writer's fault.
pub async fn close_unsent(storage: &StorageSqlx) -> Result<()> {
    if !exists(storage.pool()).await? {
        return Ok(());
    }
    sqlx::query(
        "UPDATE respend_links SET settled = 1 WHERE settled = 0 AND replacement_id IN \
         (SELECT t.transaction_id FROM transactions t WHERE t.status = 'failed' \
          AND NOT EXISTS (SELECT 1 FROM proven_tx_reqs r WHERE r.txid = t.txid))",
    )
    .write_on(storage)
    .await?;
    Ok(())
}

/// Move `inputs` from the payment to its proven replacement and settle the
/// link, in one write transaction.
///
/// # Errors
///
/// The writer's fault; nothing is changed then.
pub async fn settle(storage: &StorageSqlx, row: &Proven, inputs: &[(String, u32)]) -> Result<()> {
    let mut tx = storage.write_tx().await?;
    for (txid, vout) in inputs {
        sqlx::query(
            "UPDATE outputs SET spent_by = ?, spendable = 0 \
             WHERE (spent_by = ? OR spent_by IS NULL) AND txid = ? AND vout = ? \
             AND user_id = (SELECT user_id FROM transactions WHERE transaction_id = ?)",
        )
        .bind(row.replacement_id)
        .bind(row.phantom_id)
        .bind(txid)
        .bind(i64::from(*vout))
        .bind(row.replacement_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE respend_links SET settled = 1 WHERE phantom_id = ?")
        .bind(row.phantom_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
