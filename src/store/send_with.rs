//! The rows of the payments a `sendWith` names (#147), read for the spend
//! gate (`src/spend_gate/send_with.rs`).

use sqlx::{Row, SqlitePool};

use crate::spend_gate::RECEIVED_PENDING_LABEL;

/// A named payment the library would hand to a broadcaster.
#[derive(Debug)]
pub struct Unsent {
    /// Its row in `transactions`.
    pub id: i64,
    /// Its txid.
    pub txid: String,
    /// The bytes that would be sent.
    pub raw_tx: Option<Vec<u8>>,
    /// It was made under `allowPending: received`, which its label records.
    pub received: bool,
}

/// The payments of `named` a send would move: the user's, signed, and
/// neither ended nor past the post. The library answers every other txid
/// (`failed`, or `unproven` for one already taken) and posts nothing for it.
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn unsent(
    reader: &SqlitePool,
    user_id: i64,
    named: &[String],
) -> Result<Vec<Unsent>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT t.transaction_id, t.txid, r.raw_tx, EXISTS ( \
             SELECT 1 FROM tx_labels_map m JOIN tx_labels l ON l.tx_label_id = m.tx_label_id \
             WHERE m.transaction_id = t.transaction_id AND m.is_deleted = 0 \
               AND l.is_deleted = 0 AND l.user_id = t.user_id AND l.label = ?) AS received \
         FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid \
         WHERE t.user_id = ? AND t.txid IN (SELECT value FROM json_each(?)) \
           AND t.status NOT IN ('failed', 'completed') \
           AND r.status IN ('nosend', 'unsent', 'sending', 'unprocessed')",
    )
    .bind(RECEIVED_PENDING_LABEL)
    .bind(user_id)
    .bind(serde_json::Value::from(named).to_string())
    .fetch_all(reader)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Unsent {
            id: r.get("transaction_id"),
            txid: r.get("txid"),
            raw_tx: r.get("raw_tx"),
            received: r.get::<i64, _>("received") != 0,
        })
        .collect())
}
