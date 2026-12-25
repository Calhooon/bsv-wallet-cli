//! What the store records of a payment's competitors: the transactions that
//! spend one of its inputs, by their own bytes, and the proofs the wallet
//! library checked and kept of them ([`crate::competitor_depth`] judges how
//! deep they are), and what was built on the payment ([`family`]). Reads
//! only, but for one write: a coin's re-check put off ([`put_off`]).

use std::collections::{HashSet, VecDeque};

use anyhow::Result;
use bsv_sdk::transaction::Transaction;
use bsv_wallet_toolbox::StorageSqlx;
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
    /// Whether the payment ended on a competitor's proof this store no
    /// longer holds: the library takes the proof out when the competitor's
    /// block is replaced, and asks for it no more.
    pub proof_gone: bool,
}

/// A payment and everything of this store built on it.
#[derive(Debug, Clone, Default)]
pub struct Family {
    /// The txids of the payment and of its descendants.
    pub members: Vec<String>,
    /// The outpoints any of them spends.
    pub coins: HashSet<(String, i64)>,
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
    let proof_gone = competitors.is_empty() && ended_on_a_proof(reader, &txid, &inputs).await?;
    Ok(Contested {
        txid,
        inputs,
        competitors,
        proof_gone,
    })
}

/// Whether the failed payment `txid`, no competitor of which is proven on
/// record now, ended on a competitor's proof: one of its inputs is marked
/// spent by proof, or no row of it is this wallet's own (a broadcaster's
/// word ends only the payer's row, never a received one). Without either it
/// ended on a word alone.
async fn ended_on_a_proof(
    reader: &SqlitePool,
    txid: &str,
    inputs: &[(String, i64)],
) -> Result<bool> {
    let words: Vec<(String, bool)> =
        sqlx::query_as("SELECT status, is_outgoing FROM transactions WHERE txid = ?")
            .bind(txid)
            .fetch_all(reader)
            .await?;
    if words.is_empty() || words.iter().any(|(status, _)| status != "failed") {
        return Ok(false);
    }
    if words.iter().all(|(_, ours)| !ours) {
        return Ok(true);
    }
    for (source, vout) in inputs {
        let marked: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM outputs o JOIN locked_input_checks k ON k.output_id = o.output_id \
             WHERE o.txid = ? AND o.vout = ? AND k.last_verdict = 'spent-proven' LIMIT 1",
        )
        .bind(source)
        .bind(vout)
        .fetch_optional(reader)
        .await?;
        if marked.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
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

/// Every payment whose request a competitor ended (`doubleSpend`) and names
/// it. How deep the competitor is, is never judged here: that takes the
/// chain's tip and headers ([`crate::competitor_depth::shallow`]).
///
/// # Errors
///
/// A failed read.
pub async fn beaten(reader: &SqlitePool) -> Result<Vec<Contested>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT txid, raw_tx, history FROM proven_tx_reqs \
         WHERE status = 'doubleSpend' AND history LIKE '%\"competitorsQueued\"%'",
    )
    .fetch_all(reader)
    .await?;
    let mut found = Vec::with_capacity(rows.len());
    for row in rows {
        found.push(read(reader, row).await?);
    }
    Ok(found)
}

/// The payment `root` and every transaction of this store built on it, with
/// the outpoints they spend: by their bytes, and by the outputs that name
/// them their spender (an action not signed yet has no bytes).
///
/// # Errors
///
/// A failed read.
pub async fn family(reader: &SqlitePool, root: &str) -> Result<Family> {
    let mut found = Family::default();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut next: Vec<i64> =
        sqlx::query_scalar("SELECT transaction_id FROM transactions WHERE txid = ?")
            .bind(root)
            .fetch_all(reader)
            .await?;
    while let Some(id) = next.pop() {
        if !seen.insert(id) {
            continue;
        }
        let (txid, raw): (Option<String>, Option<Vec<u8>>) = sqlx::query_as(
            "SELECT t.txid, COALESCE(t.raw_tx, r.raw_tx) FROM transactions t \
             LEFT JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.transaction_id = ?",
        )
        .bind(id)
        .fetch_one(reader)
        .await?;
        found.members.extend(txid);
        let bytes = raw.as_deref().and_then(inputs_of).unwrap_or_default();
        found.coins.extend(bytes);
        let recorded: Vec<(String, i64)> = sqlx::query_as(
            "SELECT lower(txid), vout FROM outputs WHERE spent_by = ? AND txid IS NOT NULL",
        )
        .bind(id)
        .fetch_all(reader)
        .await?;
        found.coins.extend(recorded);
        let children: Vec<i64> = sqlx::query_scalar(
            "SELECT o.spent_by FROM outputs o \
             WHERE o.transaction_id = ?1 AND o.spent_by IS NOT NULL \
             UNION SELECT c.transaction_id FROM transactions p \
             JOIN tx_inputs i ON i.source_txid = p.txid \
             JOIN transactions c ON c.txid = i.txid WHERE p.transaction_id = ?1",
        )
        .bind(id)
        .fetch_all(reader)
        .await?;
        next.extend(children);
    }
    Ok(found)
}

/// Whether `family` still has something to free: a member that has not
/// failed, or a coin of this store that is open, or locked by a failed
/// transaction and not marked spent by proof. A family with nothing left
/// needs no header read.
///
/// # Errors
///
/// A failed read.
pub async fn unsettled(reader: &SqlitePool, family: &Family) -> Result<bool> {
    for txid in &family.members {
        let live: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM transactions WHERE txid = ? AND status <> 'failed' LIMIT 1",
        )
        .bind(txid)
        .fetch_optional(reader)
        .await?;
        if live.is_some() {
            return Ok(true);
        }
    }
    for (source, vout) in &family.coins {
        let open: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM outputs o JOIN transactions src ON src.transaction_id = o.transaction_id \
             LEFT JOIN transactions s ON s.transaction_id = o.spent_by \
             LEFT JOIN locked_input_checks k ON k.output_id = o.output_id \
             WHERE o.txid = ? AND o.vout = ? AND src.status <> 'failed' \
               AND k.last_verdict IS NOT 'spent-proven' \
               AND (o.spendable = 1 OR s.status = 'failed') LIMIT 1",
        )
        .bind(source)
        .bind(vout)
        .fetch_optional(reader)
        .await?;
        if open.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Put the re-check of each locked coin of `coins` off by ten minutes, so
/// that neither this wallet's sweep nor the library's own task opens it on an
/// explorer's word meanwhile. A coin with no re-check scheduled, or one spent
/// by proof, is left as it is.
///
/// # Errors
///
/// A failed write.
pub async fn put_off<'a>(
    storage: &StorageSqlx,
    coins: impl IntoIterator<Item = &'a (String, i64)>,
) -> Result<()> {
    let mut tx = storage.write_tx().await?;
    for (source, vout) in coins {
        sqlx::query(
            "UPDATE locked_input_checks SET next_check_at = datetime('now', '+10 minutes') \
             WHERE last_verdict IS NOT 'spent-proven' AND output_id IN \
               (SELECT output_id FROM outputs WHERE txid = ? AND vout = ?)",
        )
        .bind(source)
        .bind(vout)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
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
