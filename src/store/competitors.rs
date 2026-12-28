//! What the store records of a payment's competitors: the transactions that
//! spend one of its inputs, by their own bytes, and the proofs the wallet
//! library checked and kept of them. How deep one stands is
//! [`crate::competitor_depth`]'s, and what is withheld meanwhile is the hold
//! record's ([`crate::store::refusal_hold::beaten`]). Reads only.

use std::collections::{HashSet, VecDeque};

use anyhow::Result;
use bsv_sdk::transaction::Transaction;
use sqlx::SqlitePool;

/// A payment and the recorded competitors that beat it.
#[derive(Debug, Clone)]
pub struct Contested {
    /// The payment that lost.
    pub txid: String,
    /// The outpoints the payment spends, by its own bytes.
    pub inputs: Vec<(String, i64)>,
    /// Each recorded competitor that spends one of them: its txid and its
    /// stored merkle path.
    pub competitors: Vec<(String, Option<Vec<u8>>)>,
}

/// The outpoints `raw` spends, `None` when it does not parse.
pub(crate) fn inputs_of(raw: &[u8]) -> Option<Vec<(String, i64)>> {
    let tx = Transaction::from_binary(raw).ok()?;
    Some(
        tx.inputs()
            .iter()
            .filter_map(|i| Some((i.source_txid?.to_string(), i64::from(i.source_output_index))))
            .collect(),
    )
}

/// The SQL condition that a transaction row of any user stands (is not
/// `failed`) on the request `req` (its table's name or alias).
pub fn standing_row(req: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM transactions s \
          WHERE s.txid = {req}.txid AND s.status <> 'failed')"
    )
}

/// The competitors a request's `history` names, lowercase.
pub(crate) fn queued(history: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(history)
        .ok()
        .and_then(|h| {
            Some(
                h.get("competitorsQueued")?
                    .as_array()?
                    .iter()
                    .filter_map(|c| Some(c.as_str()?.to_ascii_lowercase()))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

/// A request's `(txid, raw_tx, history)`.
type Row = (String, Vec<u8>, String);

/// `row`'s payment with the competitors the store proves: named on its
/// request, held with a proof, and spending one of its inputs by their own
/// bytes. A name alone is never a competitor.
async fn read(reader: &SqlitePool, (txid, raw, history): Row) -> Result<Contested> {
    let inputs = inputs_of(&raw).unwrap_or_default();
    let mut competitors = Vec::new();
    for name in queued(&history) {
        let proven: Option<(Vec<u8>, Option<Vec<u8>>)> =
            sqlx::query_as("SELECT raw_tx, merkle_path FROM proven_txs WHERE txid = ? LIMIT 1")
                .bind(&name)
                .fetch_optional(reader)
                .await?;
        let Some((theirs, path)) = proven else {
            continue;
        };
        if inputs_of(&theirs).is_some_and(|spent| spent.iter().any(|at| inputs.contains(at))) {
            competitors.push((name, path));
        }
    }
    Ok(Contested {
        txid,
        inputs,
        competitors,
    })
}

/// The nearest payment of this store that `txid` is built on and a competitor
/// ended (`doubleSpend`), read through the bytes; `None` when there is none.
///
/// # Errors
///
/// A failed read.
pub async fn beaten_ancestor(reader: &SqlitePool, txid: &str) -> Result<Option<Contested>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut next = VecDeque::from([txid.to_string()]);
    while let Some(at) = next.pop_front() {
        if !seen.insert(at.clone()) {
            continue;
        }
        let row: Option<(String, Vec<u8>, String, String)> = sqlx::query_as(
            "SELECT txid, raw_tx, history, status FROM proven_tx_reqs WHERE txid = ? LIMIT 1",
        )
        .bind(&at)
        .fetch_optional(reader)
        .await?;
        let Some((found, raw, history, status)) = row else {
            continue;
        };
        if at != txid && status == "doubleSpend" {
            return Ok(Some(read(reader, (found, raw, history)).await?));
        }
        let sources = inputs_of(&raw).unwrap_or_default();
        next.extend(sources.into_iter().map(|(source, _)| source));
    }
    Ok(None)
}

/// The `failed` payments of this store that `txid` is built on, at any
/// distance, the nearest first, read through the bytes and no further than a
/// `completed` one.
///
/// # Errors
///
/// A failed read.
pub async fn failed_ancestors(reader: &SqlitePool, txid: &str) -> Result<Vec<String>> {
    let below = unmined_ancestors(reader, txid).await?;
    let failed = below.into_iter().filter(|(_, failed)| *failed);
    Ok(failed.map(|(txid, _)| txid).collect())
}

/// The payments of this store that `txid` is built on and that are not `completed`,
/// as [`failed_ancestors`] reads them: each with whether it is `failed`.
///
/// # Errors
///
/// A failed read.
pub async fn unmined_ancestors(reader: &SqlitePool, txid: &str) -> Result<Vec<(String, bool)>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut next = VecDeque::from([txid.to_string()]);
    let mut below = Vec::new();
    while let Some(at) = next.pop_front() {
        if !seen.insert(at.clone()) {
            continue;
        }
        // One txid may have a row for each of the store's users.
        let rows: Vec<(String, Option<Vec<u8>>)> = sqlx::query_as(
            "SELECT t.status, COALESCE(t.raw_tx, r.raw_tx) FROM transactions t \
             LEFT JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = ?",
        )
        .bind(&at)
        .fetch_all(reader)
        .await?;
        if rows.iter().any(|(status, _)| status == "completed") {
            continue;
        }
        if at != txid && !rows.is_empty() {
            let failed = rows.iter().any(|(status, _)| status == "failed");
            below.push((at, failed));
        }
        let spent = rows.iter().find_map(|(_, raw)| inputs_of(raw.as_ref()?));
        next.extend(spent.into_iter().flatten().map(|(source, _)| source));
    }
    Ok(below)
}

/// Whether a transaction of this store that is not `failed`, other than the
/// row `retired`, spends `source`.`vout`, read from its bytes (the row's, or
/// its proof's once a purge cleared them). The search is for the outpoint's
/// 36 bytes: one found where it is not an input keeps a coin locked, never
/// frees one. An action not signed yet has no bytes; its coins name it as
/// their spender, so they are not the retired payment's.
///
/// # Errors
///
/// A failed read, or a `source` that is not a txid.
pub async fn standing_spend<'e, E>(
    executor: E,
    retired: i64,
    source: &str,
    vout: u32,
) -> Result<bool>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    let mut outpoint = hex::decode(source)?;
    outpoint.reverse();
    outpoint.extend_from_slice(&vout.to_le_bytes());
    let found: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM transactions t LEFT JOIN proven_txs p ON p.txid = t.txid \
         WHERE t.transaction_id <> ?1 AND t.status <> 'failed' \
           AND (instr(t.raw_tx, ?2) > 0 OR instr(p.raw_tx, ?2) > 0) LIMIT 1",
    )
    .bind(retired)
    .bind(outpoint)
    .fetch_optional(executor)
    .await?;
    Ok(found.is_some())
}

/// The `failed` transactions of this store that spend `source`.`vout`, read
/// from their bytes as [`standing_spend`] reads them, or named by the index of
/// what each one's bytes spend.
///
/// # Errors
///
/// A failed read, or a `source` that is not a txid.
pub async fn failed_spends(
    conn: &mut sqlx::SqliteConnection,
    source: &str,
    vout: u32,
) -> Result<Vec<String>> {
    let mut outpoint = hex::decode(source)?;
    outpoint.reverse();
    outpoint.extend_from_slice(&vout.to_le_bytes());
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT t.txid FROM transactions t \
           LEFT JOIN proven_tx_reqs r ON r.txid = t.txid \
         WHERE t.status = 'failed' AND t.txid IS NOT NULL \
           AND (instr(t.raw_tx, ?1) > 0 OR instr(r.raw_tx, ?1) > 0 \
             OR EXISTS (SELECT 1 FROM tx_inputs i WHERE i.txid = t.txid \
                  AND i.source_txid = lower(?2) AND i.source_vout = ?3)) \
         ORDER BY t.txid",
    )
    .bind(outpoint)
    .bind(source)
    .bind(i64::from(vout))
    .fetch_all(conn)
    .await?)
}
