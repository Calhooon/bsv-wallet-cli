//! The rows of the payments a `sendWith` names (#147), read for the spend
//! gate (`src/spend_gate/send_with.rs`).

use std::collections::HashSet;

use sqlx::{Row, SqlitePool};

use crate::spend_gate::AllowPending;

/// A named payment the library would hand to a broadcaster.
#[derive(Debug)]
pub struct Unsent {
    /// Its row in `transactions`.
    pub id: i64,
    /// Its txid.
    pub txid: String,
    /// The bytes that would be sent.
    pub raw_tx: Option<Vec<u8>>,
    /// The `allowPending` it was made under, which its labels record.
    pub allow_pending: AllowPending,
}

/// The payments of `named` a send could still hand to a broadcaster: the
/// user's, neither ended nor past the post. The library answers every other
/// txid (`failed`, or `unproven` for one already taken) and posts nothing for
/// it.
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
        "SELECT t.transaction_id, t.txid, r.raw_tx, ( \
             SELECT json_group_array(l.label) \
             FROM tx_labels_map m JOIN tx_labels l ON l.tx_label_id = m.tx_label_id \
             WHERE m.transaction_id = t.transaction_id AND m.is_deleted = 0 \
               AND l.is_deleted = 0 AND l.user_id = t.user_id) AS labels \
         FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid \
         WHERE t.user_id = ? AND t.txid IN (SELECT value FROM json_each(?)) \
           AND t.status NOT IN ('failed', 'completed') \
           AND r.status NOT IN \
               ('unmined', 'callback', 'unconfirmed', 'completed', 'unproven')",
    )
    .bind(user_id)
    .bind(serde_json::Value::from(named).to_string())
    .fetch_all(reader)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let labels: Vec<String> =
                serde_json::from_str(&r.get::<String, _>("labels")).unwrap_or_default();
            Unsent {
                id: r.get("transaction_id"),
                txid: r.get("txid"),
                raw_tx: r.get("raw_tx"),
                allow_pending: AllowPending::of_labels(labels.iter().map(String::as_str)),
            }
        })
        .collect())
}

/// Those of `named` the library may be handed: the user's transactions whose
/// request does not read `invalid` or `doubleSpend`. (Beside a new action the
/// library reads the transaction's word alone, so it would post one that
/// reads `nosend` over such a request.)
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn sendable(
    reader: &SqlitePool,
    user_id: i64,
    named: &[String],
) -> Result<HashSet<String>, sqlx::Error> {
    let known: Vec<String> = sqlx::query_scalar(
        "SELECT t.txid FROM transactions t \
         WHERE t.user_id = ? AND t.txid IN (SELECT value FROM json_each(?)) \
           AND NOT EXISTS (SELECT 1 FROM proven_tx_reqs r WHERE r.txid = t.txid \
                           AND r.status IN ('invalid', 'doubleSpend'))",
    )
    .bind(user_id)
    .bind(serde_json::Value::from(named).to_string())
    .fetch_all(reader)
    .await?;
    Ok(known.into_iter().collect())
}
