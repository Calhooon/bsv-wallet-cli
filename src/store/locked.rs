//! The coins the wallet library keeps locked by a failed payment until a chain
//! index vouches for them (its table `locked_input_checks`): whose they are,
//! and when each is looked at next.

use anyhow::Result;
use bsv_wallet_toolbox::{locked_input_backoff_minutes, StorageSqlx, WriteOne};
use sqlx::SqlitePool;

/// The failed payments that keep a coin locked which the library's re-check asks
/// about within ten minutes, taken into its table or not. Not a coin found spent
/// for good: nothing frees it. Of a payment whose hold a competitor's proof at the
/// depth ended, a coin alone that another failed payment spends too: neither the
/// first nor anything built on it can be mined, and that proof says nothing of the
/// other.
///
/// # Errors
///
/// A failed read.
pub async fn due_soon(reader: &SqlitePool) -> Result<Vec<String>> {
    let beaten = if crate::store::refusal_hold::readable(reader).await? {
        let proven = crate::store::refusal_hold::beaten::proven_end("h");
        format!(
            "AND (NOT EXISTS (SELECT 1 FROM refusal_holds h WHERE h.txid = t.txid AND {proven}) \
               OR EXISTS (SELECT 1 FROM tx_inputs i \
                   CROSS JOIN transactions f ON f.txid = i.txid AND f.status = 'failed' \
                 WHERE i.source_txid = s.txid AND i.source_vout = o.vout AND f.txid <> t.txid))"
        )
    } else {
        String::new()
    };
    let asked = if super::has_column(reader, "locked_input_checks", "last_verdict").await? {
        "AND NOT EXISTS (SELECT 1 FROM locked_input_checks c WHERE c.output_id = o.output_id \
           AND (c.last_verdict IN ('spent-proven', 'beside-unreadable') \
             OR datetime(c.next_check_at) >= datetime('now', '+10 minutes')))"
    } else {
        ""
    };
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT t.txid FROM transactions t \
           JOIN outputs o ON o.spent_by = t.transaction_id AND o.spendable = 0 \
           JOIN transactions s ON s.transaction_id = o.transaction_id AND s.status <> 'failed' \
         WHERE t.status = 'failed' AND t.txid IS NOT NULL {beaten} {asked} ORDER BY t.txid"
    )))
    .fetch_all(reader)
    .await?)
}

/// Roots of poisoned chains an earlier verdict left half done: `failed`
/// transactions with unproven spenders of their outputs. One that a competitor's
/// checked proof at the depth ended takes a spender that was never sent by itself
/// too: a broadcaster that took it from inside another's post keeps its owner from
/// aborting it, and it can never be mined.
///
/// # Errors
///
/// A failed read.
pub async fn sweep_roots(pool: &SqlitePool) -> Result<Vec<String>> {
    let dead = match crate::store::refusal_hold::readable(pool).await? {
        true => format!(
            "OR c.txid IS NOT NULL AND c.status IN ('unprocessed', 'nonfinal', 'unfail') \
               AND EXISTS (SELECT 1 FROM refusal_holds h WHERE h.txid = p.txid AND {})",
            crate::store::refusal_hold::beaten::proven_end("h")
        ),
        false => String::new(),
    };
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT p.txid FROM transactions p \
         JOIN outputs o ON o.transaction_id = p.transaction_id \
         JOIN transactions c ON c.transaction_id = o.spent_by \
         WHERE p.status = 'failed' AND p.txid IS NOT NULL \
           AND (c.status IN ('unproven', 'sending', 'nosend') {dead}) \
         GROUP BY p.txid ORDER BY MIN(p.transaction_id)"
    )))
    .fetch_all(pool)
    .await?)
}

/// The failed payments with no post record of the wallet library's, posted
/// before it kept one, that no road has judged, held or found beaten: each with
/// its request's history.
///
/// # Errors
///
/// A failed read.
pub async fn failed_by_notes(reader: &SqlitePool) -> Result<Vec<(String, String)>> {
    let unheld = match crate::store::refusal_hold::readable(reader).await? {
        true => "AND NOT EXISTS (SELECT 1 FROM refusal_holds h WHERE h.txid = t.txid)",
        false => "",
    };
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT DISTINCT r.txid, r.history FROM transactions t \
           JOIN proven_tx_reqs r ON r.txid = t.txid \
         WHERE t.status = 'failed' AND r.status <> 'doubleSpend' {unheld} \
           AND CASE WHEN json_valid(r.history) \
             THEN json_type(r.history, '$.notes') = 'array' \
               AND json_type(r.history, '$.posts') IS NOT 'object' \
               AND json_type(r.history, '$.retired') IS NOT 'true' \
             ELSE 0 END"
    )))
    .fetch_all(reader)
    .await?)
}

/// The other failed payments whose bytes spend a coin that the failed payment
/// `txid` keeps locked, by the index of what each one's bytes spend.
///
/// # Errors
///
/// A failed read.
pub async fn failed_beside(reader: &SqlitePool, txid: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT f.txid FROM transactions t \
           CROSS JOIN outputs o ON o.spent_by = t.transaction_id AND o.spendable = 0 \
           CROSS JOIN transactions s ON s.transaction_id = o.transaction_id \
           CROSS JOIN tx_inputs i ON i.source_txid = s.txid AND i.source_vout = o.vout \
           CROSS JOIN transactions f ON f.txid = i.txid AND f.status = 'failed' \
         WHERE t.txid = ?1 AND f.txid <> ?1 ORDER BY f.txid",
    )
    .bind(txid)
    .fetch_all(reader)
    .await?)
}

/// Whether the failed payment `txid` can never be mined by what this store alone
/// records: a mined payment of it spends one of the same coins, by the index of
/// what each one's bytes spend.
///
/// # Errors
///
/// A failed read.
pub async fn beaten_by_a_mined_one(reader: &SqlitePool, txid: &str) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM tx_inputs i \
           CROSS JOIN tx_inputs j ON j.source_txid = i.source_txid \
             AND j.source_vout = i.source_vout AND j.txid <> i.txid \
           CROSS JOIN transactions t ON t.txid = j.txid AND t.status = 'completed' \
         WHERE i.txid = lower(?) LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?;
    Ok(found.is_some())
}

/// Whether the failed payment `txid` spent a coin of ours and keeps none locked
/// any more: each it spent, by the columns or by its bytes, is on offer again or
/// another payment's. A coin that a failed payment made is none: it never comes
/// back.
///
/// # Errors
///
/// A failed read.
pub async fn gave_all_back(reader: &SqlitePool, txid: &str) -> Result<bool> {
    // Each coin of ours that its columns or its bytes say it spent: 1 where it
    // is locked by it, or reads off with no spender.
    let spent: Vec<bool> = sqlx::query_scalar(
        "SELECT o.spendable = 0 AND (o.spent_by IS NULL OR o.spent_by = t.transaction_id) \
         FROM transactions t \
           JOIN outputs o ON o.spent_by = t.transaction_id \
           JOIN transactions s ON s.transaction_id = o.transaction_id AND s.status <> 'failed' \
         WHERE t.txid = ?1 \
         UNION \
         SELECT o.spendable = 0 AND (o.spent_by IS NULL OR o.spent_by = t.transaction_id) \
         FROM transactions t \
           CROSS JOIN tx_inputs i ON i.txid = t.txid \
           CROSS JOIN transactions s ON s.txid = i.source_txid AND s.status <> 'failed' \
           CROSS JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = i.source_vout \
             AND o.basket_id IS NOT NULL \
         WHERE t.txid = ?1",
    )
    .bind(txid)
    .fetch_all(reader)
    .await?;
    Ok(!spent.is_empty() && !spent.contains(&true))
}

/// A failed payment with no open hold that keeps coins locked: its txid, how many
/// and their satoshis. Not a coin found spent for good.
///
/// # Errors
///
/// A failed read.
pub async fn locked_unheld(reader: &SqlitePool) -> Result<Vec<(String, i64, i64)>> {
    let unheld = match crate::store::refusal_hold::readable(reader).await? {
        true => {
            "AND NOT EXISTS (SELECT 1 FROM refusal_holds h \
               WHERE h.txid = t.txid AND h.ended_at IS NULL)"
        }
        false => "",
    };
    let asked = if super::has_column(reader, "locked_input_checks", "last_verdict").await? {
        "AND NOT EXISTS (SELECT 1 FROM locked_input_checks c WHERE c.output_id = o.output_id \
           AND c.last_verdict = 'spent-proven')"
    } else {
        ""
    };
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT t.txid, COUNT(*), SUM(o.satoshis) FROM transactions t \
           JOIN outputs o ON o.spent_by = t.transaction_id AND o.spendable = 0 \
           JOIN transactions s ON s.transaction_id = o.transaction_id AND s.status <> 'failed' \
         WHERE t.status = 'failed' AND t.txid IS NOT NULL {unheld} {asked} \
         GROUP BY t.txid ORDER BY MIN(t.transaction_id)"
    )))
    .fetch_all(reader)
    .await?)
}

/// [`put_off`], and later each time, on the library's own cadence for a coin that
/// no answer settles: the coins of `txid` were asked about just now.
///
/// # Errors
///
/// A failed write.
pub async fn put_off_again(storage: &StorageSqlx, txid: &str) -> Result<()> {
    const ITS: &str = "output_id IN (SELECT o.output_id FROM outputs o \
         JOIN transactions t ON t.transaction_id = o.spent_by WHERE t.txid = ?)";
    let asked: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT MAX(attempts) FROM locked_input_checks WHERE {ITS}"
    )))
    .bind(txid)
    .fetch_one(storage.pool())
    .await?;
    let asked = asked.unwrap_or(0).saturating_add(1);
    let minutes = locked_input_backoff_minutes(u32::try_from(asked).unwrap_or(u32::MAX));
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE locked_input_checks SET attempts = ?, next_check_at = datetime('now', ?) \
         WHERE last_verdict IS NOT 'spent-proven' AND {ITS}"
    )))
    .bind(asked)
    .bind(format!("+{} minutes", minutes.max(10)))
    .bind(txid)
    .write_on(storage)
    .await?;
    Ok(())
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
