//! The upgrade pass's rows in the hold record ([`super`]): its marker, its
//! candidates, the inputs it holds, and the dry runs' read of them.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::SqlitePool;

use super::{
    ensure_schema, insert_inputs, opening_of, readable, row_end, tables_present, Opened, Opening,
    INPUTS, TABLES,
};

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
