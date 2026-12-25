//! What the store records of a payment's competitors: the transactions that
//! spend one of its inputs, by their own bytes, and the proofs the wallet
//! library checked and kept of them ([`crate::competitor_depth`] judges how
//! deep they are). Reads only.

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
fn inputs_of(raw: &[u8]) -> Option<Vec<(String, i64)>> {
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
fn queued(history: &str) -> Vec<String> {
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

/// The payment `txid` and its recorded competitors, `None` with no request.
///
/// # Errors
///
/// A failed read.
pub async fn of(reader: &SqlitePool, txid: &str) -> Result<Option<Contested>> {
    let row: Option<Row> =
        sqlx::query_as("SELECT txid, raw_tx, history FROM proven_tx_reqs WHERE txid = ? LIMIT 1")
            .bind(txid)
            .fetch_optional(reader)
            .await?;
    match row {
        Some(row) => Ok(Some(read(reader, row).await?)),
        None => Ok(None),
    }
}

/// Every payment ended by a competitor (`doubleSpend`) whose recorded
/// competitor may still be short of `spend_depth`: its block is among the
/// newest `spend_depth` heights this store holds a proof at. The chain's tip
/// is never below those, so any older one is deep enough and is not read.
///
/// # Errors
///
/// A failed read.
pub async fn near_the_tip(reader: &SqlitePool, spend_depth: u32) -> Result<Vec<Contested>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT r.txid, r.raw_tx, r.history FROM proven_tx_reqs r \
         WHERE r.status = 'doubleSpend' AND EXISTS ( \
           SELECT 1 FROM json_each(CASE WHEN json_valid(r.history) \
               THEN json_extract(r.history, '$.competitorsQueued') ELSE '[]' END) c \
             JOIN proven_txs p ON p.txid = lower(c.value) \
           WHERE p.height > (SELECT MAX(height) FROM proven_txs) - ?)",
    )
    .bind(i64::from(spend_depth.max(1)))
    .fetch_all(reader)
    .await?;
    let mut found = Vec::with_capacity(rows.len());
    for row in rows {
        found.push(read(reader, row).await?);
    }
    Ok(found)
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
