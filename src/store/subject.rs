//! The places the store keeps a transaction's bytes, read for the tracker
//! host's one road to a proof (`proof_length::read_subject`, BRC-237). The
//! caller judges which bytes, if any, hash to the txid.

use anyhow::Result;
use sqlx::SqlitePool;

use super::has_column;

/// Every stored copy of `txid`'s bytes, from each table that keeps a
/// transaction's bytes (`transactions`, `proven_txs`, `proven_tx_reqs`),
/// the txid matched in either case. The caller judges which, if any, hash
/// to the txid (`proof_length::read_subject`).
///
/// # Errors
///
/// Propagates a failed read.
pub async fn stored_raws(reader: &SqlitePool, txid: &str) -> Result<Vec<Vec<u8>>> {
    let (lower, upper) = (txid.to_ascii_lowercase(), txid.to_ascii_uppercase());
    sqlx::query_scalar(
        "SELECT raw_tx FROM transactions WHERE txid IN (?1, ?2) AND raw_tx IS NOT NULL \
         UNION ALL SELECT raw_tx FROM proven_txs WHERE txid IN (?1, ?2) AND raw_tx IS NOT NULL \
         UNION ALL SELECT raw_tx FROM proven_tx_reqs WHERE txid IN (?1, ?2) AND raw_tx IS NOT NULL",
    )
    .bind(lower)
    .bind(upper)
    .fetch_all(reader)
    .await
    .map_err(anyhow::Error::from)
}

/// What the tracker's row of `txid` keeps of the transaction beside the
/// store's transaction rows, `(on_accept, reannounce_beef)`: the record
/// the wallet owes itself (its `internalizeAction` arguments, JSON, whose
/// `tx` is a BEEF) and the BEEF it hands the broadcasters again. `None`
/// when there is no row, or no tracker table yet. Reads only.
///
/// # Errors
///
/// Propagates a failed read.
pub async fn tracker_held(
    reader: &SqlitePool,
    txid: &str,
) -> Result<Option<(Option<String>, Option<Vec<u8>>)>> {
    if !has_column(reader, "tracker_states", "on_accept").await? {
        return Ok(None);
    }
    sqlx::query_as("SELECT on_accept, reannounce_beef FROM tracker_states WHERE txid = ?")
        .bind(txid.to_ascii_lowercase())
        .fetch_optional(reader)
        .await
        .map_err(anyhow::Error::from)
}
