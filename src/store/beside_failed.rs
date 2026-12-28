//! The coins that a payment about to end keeps locked and that an EARLIER FAILED
//! payment of this store spends too, by the index of what each one's bytes spend
//! ([`crate::retire_guard::door`]).

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use sqlx::SqlitePool;

/// A coin of a payment about to end, and a failed one that spends it.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Shared {
    /// The failed payment.
    pub failed: String,
    /// The transaction that made the coin.
    pub source_txid: String,
    /// Its place in that transaction.
    pub vout: i64,
    /// Its value.
    pub satoshis: i64,
}

/// No open hold of the failed payment `f` lists the coin `o` of `s`; nothing where
/// the store keeps no holds.
async fn no_hold_of_its_own(reader: &SqlitePool) -> Result<&'static str> {
    Ok(match super::refusal_hold::readable(reader).await? {
        true => {
            "AND NOT EXISTS (SELECT 1 FROM refusal_hold_inputs l \
               CROSS JOIN refusal_holds h ON h.txid = l.txid AND h.ended_at IS NULL \
               WHERE l.txid = f.txid AND l.source_txid = s.txid AND l.vout = o.vout)"
        }
        false => "",
    })
}

/// Each coin that names the row `ends` its spender and that a failed payment
/// spends too, where no open hold of that one lists the coin.
///
/// # Errors
///
/// A failed read.
pub async fn unlisted(reader: &SqlitePool, ends: i64) -> Result<Vec<Shared>> {
    let unheld = no_hold_of_its_own(reader).await?;
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT f.txid AS failed, s.txid AS source_txid, o.vout, o.satoshis \
           FROM transactions t \
           CROSS JOIN outputs o ON o.spent_by = t.transaction_id \
           CROSS JOIN transactions s ON s.transaction_id = o.transaction_id \
           CROSS JOIN tx_inputs i ON i.source_txid = s.txid AND i.source_vout = o.vout \
           CROSS JOIN transactions f ON f.txid = i.txid AND f.status = 'failed' \
         WHERE t.transaction_id = ?1 AND f.txid IS NOT t.txid {unheld} \
         ORDER BY f.txid, s.txid, o.vout"
    )))
    .bind(ends)
    .fetch_all(reader)
    .await?)
}

/// The same of each coin that the hold of `held` lists and that reads on in its
/// column: the end of that hold offers it.
///
/// # Errors
///
/// A failed read.
pub async fn unlisted_under(reader: &SqlitePool, held: &str) -> Result<Vec<Shared>> {
    if !super::refusal_hold::readable(reader).await? {
        return Ok(Vec::new());
    }
    let unheld = no_hold_of_its_own(reader).await?;
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT f.txid AS failed, s.txid AS source_txid, o.vout, o.satoshis \
           FROM refusal_hold_inputs k \
           CROSS JOIN transactions s ON s.txid = k.source_txid \
           CROSS JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = k.vout \
             AND o.spendable = 1 \
           CROSS JOIN tx_inputs i ON i.source_txid = s.txid AND i.source_vout = o.vout \
           CROSS JOIN transactions f ON f.txid = i.txid AND f.status = 'failed' \
         WHERE k.txid = ?1 AND f.txid <> k.txid {unheld} \
         ORDER BY f.txid, s.txid, o.vout"
    )))
    .bind(held)
    .fetch_all(reader)
    .await?)
}

/// List the coin of `one` on the open hold of its failed payment, which withholds
/// it from then on. Answers whether that payment has one.
///
/// # Errors
///
/// A failed read or write.
pub async fn list(storage: &StorageSqlx, one: &Shared) -> Result<bool> {
    if !super::refusal_hold::is_held(storage.pool(), &one.failed).await? {
        return Ok(false);
    }
    let mut tx = storage.write_tx().await?;
    let added = sqlx::query(
        "INSERT OR IGNORE INTO refusal_hold_inputs (txid, source_txid, vout, satoshis) \
         SELECT txid, ?2, ?3, ?4 FROM refusal_holds WHERE txid = ?1 AND ended_at IS NULL",
    )
    .bind(&one.failed)
    .bind(&one.source_txid)
    .bind(one.vout)
    .bind(one.satoshis)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if added > 0 {
        sqlx::query(
            "UPDATE refusal_holds SET held_inputs = held_inputs + 1, \
               held_satoshis = held_satoshis + ?2 WHERE txid = ?1",
        )
        .bind(&one.failed)
        .bind(one.satoshis)
        .execute(&mut *tx)
        .await?;
    }
    let open: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM refusal_holds WHERE txid = ? AND ended_at IS NULL")
            .bind(&one.failed)
            .fetch_optional(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(open.is_some())
}

/// Lock the coin of `one`, which reads on, under the payment that spends it.
///
/// # Errors
///
/// A failed write.
pub async fn lock_under(storage: &StorageSqlx, one: &Shared) -> Result<()> {
    sqlx::query(
        "UPDATE outputs SET spendable = 0, updated_at = CURRENT_TIMESTAMP, spent_by = \
           (SELECT f.transaction_id FROM transactions f \
             WHERE f.txid = ?1 AND f.status <> 'completed' \
             ORDER BY f.user_id = outputs.user_id DESC, f.transaction_id LIMIT 1) \
         WHERE spendable = 1 AND vout = ?3 AND transaction_id IN \
             (SELECT s.transaction_id FROM transactions s WHERE s.txid = ?2) \
           AND EXISTS (SELECT 1 FROM transactions f \
             WHERE f.txid = ?1 AND f.status <> 'completed')",
    )
    .bind(&one.failed)
    .bind(&one.source_txid)
    .bind(one.vout)
    .write_on(storage)
    .await?;
    Ok(())
}

/// The rows of the transaction `txid`: one for each of the store's users.
///
/// # Errors
///
/// A failed read.
pub async fn rows_of(reader: &SqlitePool, txid: &str) -> Result<Vec<i64>> {
    Ok(
        sqlx::query_scalar("SELECT transaction_id FROM transactions WHERE txid = ?")
            .bind(txid)
            .fetch_all(reader)
            .await?,
    )
}

/// The rows that an abort of `reference` could end, a createAction reference or a
/// txid, and the txid, which an action not signed yet has none of.
///
/// # Errors
///
/// A failed read.
pub async fn rows_named(
    reader: &SqlitePool,
    reference: &str,
) -> Result<(Vec<i64>, Option<String>)> {
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT transaction_id, txid FROM transactions WHERE reference = ?1 \
         UNION SELECT transaction_id, txid FROM transactions WHERE txid = lower(?1)",
    )
    .bind(reference)
    .fetch_all(reader)
    .await?;
    let txid = rows.iter().find_map(|(_, txid)| txid.clone());
    Ok((rows.into_iter().map(|(row, _)| row).collect(), txid))
}
