//! The coins the wallet library keeps locked by a failed payment until a chain
//! index vouches for them (its table `locked_input_checks`): whose they are,
//! and when each is looked at next.

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use sqlx::SqlitePool;

/// The failed payments that keep a coin locked and that something is built on,
/// by the outputs of theirs that name a spender or by the index of what each
/// transaction's bytes spend. Not one whose hold a competitor's proof at the
/// depth ended: neither it nor anything built on it can be mined.
///
/// # Errors
///
/// A failed read.
pub async fn built_on(reader: &SqlitePool) -> Result<Vec<String>> {
    let beaten = if crate::store::refusal_hold::readable(reader).await? {
        let proven = crate::store::refusal_hold::beaten::proven_end("h");
        format!("AND NOT EXISTS (SELECT 1 FROM refusal_holds h WHERE h.txid = t.txid AND {proven})")
    } else {
        String::new()
    };
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT t.txid FROM locked_input_checks c \
           JOIN outputs o ON o.output_id = c.output_id \
           JOIN transactions t ON t.transaction_id = o.spent_by \
         WHERE t.status = 'failed' AND t.txid IS NOT NULL \
           AND (EXISTS (SELECT 1 FROM tx_inputs i WHERE i.source_txid = t.txid) \
             OR EXISTS (SELECT 1 FROM outputs m \
                WHERE m.transaction_id = t.transaction_id AND m.spent_by IS NOT NULL)) {beaten} \
         ORDER BY t.txid"
    )))
    .fetch_all(reader)
    .await?)
}

/// The failed payments with no hold, open or ended by the operator or by a
/// competitor, that something waits for: a coin the library keeps locked by
/// one, a coin that reads off and that one spends by its bytes, or a payment of
/// ours, not mined yet, that one is built on.
///
/// # Errors
///
/// A failed read.
pub async fn failed_with_no_hold(reader: &SqlitePool) -> Result<Vec<String>> {
    let held = if crate::store::refusal_hold::readable(reader).await? {
        "AND NOT EXISTS (SELECT 1 FROM refusal_holds h WHERE h.txid = t.txid \
           AND (h.ended_at IS NULL OR h.ended_by IN ('operator', 'competitor')))"
    } else {
        ""
    };
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT t.txid FROM transactions t \
         WHERE t.status = 'failed' AND t.txid IS NOT NULL {held} \
           AND (EXISTS (SELECT 1 FROM outputs o \
                  JOIN locked_input_checks c ON c.output_id = o.output_id \
                  WHERE o.spent_by = t.transaction_id) \
             OR EXISTS (SELECT 1 FROM tx_inputs i \
                  JOIN transactions p ON p.txid = i.source_txid \
                  LEFT JOIN outputs o ON o.transaction_id = p.transaction_id \
                    AND o.vout = i.source_vout AND o.spendable = 0 AND o.spent_by IS NULL \
                    AND o.basket_id IS NOT NULL \
                  WHERE i.txid = t.txid AND (p.status <> 'completed' OR o.output_id IS NOT NULL))) \
         ORDER BY t.txid"
    )))
    .fetch_all(reader)
    .await?)
}

/// Look at the coins the failed payment `txid` keeps locked in ten minutes, not
/// before.
///
/// # Errors
///
/// A failed write.
pub async fn put_off(storage: &StorageSqlx, txid: &str) -> Result<()> {
    sqlx::query(
        "UPDATE locked_input_checks SET next_check_at = datetime('now', '+10 minutes') \
         WHERE datetime(next_check_at) < datetime('now', '+10 minutes') AND output_id IN \
           (SELECT o.output_id FROM outputs o \
              JOIN transactions t ON t.transaction_id = o.spent_by WHERE t.txid = ?)",
    )
    .bind(txid)
    .write_on(storage)
    .await?;
    Ok(())
}
