//! THE COINS ON OFFER THAT A PAYMENT OF OURS SPENDS (#746): on in the column, no
//! spender named, listed by no open hold, and spent by the bytes of a payment that
//! is not mined. Whether that payment may still be mined is
//! [`crate::retire_guard::door::on_offer`]'s to ask.
//!
//! A coin that was on offer when this version first opened the store is written
//! down (`refusal_hold_meta`, `given_back:<output>:<payment>`) and left: an upgrade withholds
//! nothing that could be spent the day before. The word goes with the first moment
//! that the coin is not on offer; from then on it is a coin as any other.

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use sqlx::SqlitePool;

use super::beside_failed::Shared;

/// The key of the first open's record.
const FIRST_OPEN: &str = "offered_from";

/// The coin `o` of `s` is on offer.
const ON_OFFER: &str = "o.spendable = 1 AND o.spent_by IS NULL AND s.status <> 'failed' \
     AND NOT EXISTS (SELECT 1 FROM refusal_hold_inputs l \
       CROSS JOIN refusal_holds h ON h.txid = l.txid AND h.ended_at IS NULL \
       WHERE l.source_txid = s.txid AND l.vout = o.vout)";

/// Each coin on offer with each payment not mined that spends it, from the coins'
/// side: the index of inputs is by the coin. The library's own words of a payment
/// that spends its coins, and `failed`, which says only that a road ended it here.
fn spent_all_the_same(columns: &str) -> String {
    format!(
        "SELECT DISTINCT {columns} FROM outputs o \
           CROSS JOIN transactions s ON s.transaction_id = o.transaction_id \
           CROSS JOIN tx_inputs i ON i.source_txid = s.txid AND i.source_vout = o.vout \
           CROSS JOIN transactions f ON f.txid = i.txid AND f.status IN ('failed', 'sending', \
             'unproven', 'nosend', 'unprocessed', 'nonfinal', 'unfail') \
         WHERE {ON_OFFER}"
    )
}

/// Write down, once a store, the coins on offer now that a payment spends. Answers
/// whether this call did.
///
/// # Errors
///
/// A failed read or write.
pub async fn mark_first_open(storage: &StorageSqlx) -> Result<bool> {
    if marked(storage.pool()).await? {
        return Ok(false);
    }
    super::refusal_hold::ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    let made = sqlx::query("INSERT OR IGNORE INTO refusal_hold_meta (key, value) VALUES (?, '1')")
        .bind(FIRST_OPEN)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    if made {
        let rows = spent_all_the_same("'given_back:' || o.output_id || ':' || f.txid, '1'");
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT OR IGNORE INTO refusal_hold_meta (key, value) {rows}"
        )))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(made)
}

async fn marked(reader: &SqlitePool) -> Result<bool> {
    if !super::has_column(reader, "refusal_hold_meta", "key").await? {
        return Ok(false);
    }
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM refusal_hold_meta WHERE key = ?")
        .bind(FIRST_OPEN)
        .fetch_optional(reader)
        .await?;
    Ok(found.is_some())
}

/// Each coin on offer that a payment not mined spends, but those that were so at the
/// first open and ever since. None on a store with no first open on record.
///
/// # Errors
///
/// A failed read.
pub async fn contested(reader: &SqlitePool) -> Result<Vec<Shared>> {
    if !marked(reader).await? {
        return Ok(Vec::new());
    }
    let rows = spent_all_the_same("f.txid AS failed, s.txid AS source_txid, o.vout, o.satoshis");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{rows} AND NOT EXISTS \
           (SELECT 1 FROM refusal_hold_meta m WHERE m.key = 'given_back:' || o.output_id || ':' || f.txid) \
         ORDER BY f.txid, s.txid, o.vout"
    )))
    .fetch_all(reader)
    .await?)
}

/// Forget the word of the first open for each coin that is not on offer any more.
///
/// # Errors
///
/// A failed read or write.
pub async fn forget_the_given_back(storage: &StorageSqlx) -> Result<()> {
    if !marked(storage.pool()).await? {
        return Ok(());
    }
    let gone = format!(
        "SELECT m.key FROM refusal_hold_meta m \
         WHERE m.key >= 'given_back:' AND m.key < 'given_back;' AND NOT EXISTS \
           (SELECT 1 FROM outputs o CROSS JOIN transactions s \
              ON s.transaction_id = o.transaction_id \
            WHERE o.output_id = \
                CAST(substr(m.key, 12, instr(substr(m.key, 12), ':') - 1) AS INTEGER) AND {ON_OFFER})"
    );
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{gone} LIMIT 1")))
        .fetch_optional(storage.pool())
        .await?;
    if found.is_some() {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM refusal_hold_meta WHERE key IN ({gone})"
        )))
        .write_on(storage)
        .await?;
    }
    Ok(())
}
