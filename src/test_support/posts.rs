//! A payment's posts as the wallet library records them on its request's
//! history: the first post's note (`processActionPost`), whose words are the
//! library's own results serialized by the library's own type, and a later
//! offer's note (`sendWaitingHint`) in the form its pass writes. Real
//! SQLite; nothing reaches the network.

use bsv_wallet_toolbox::services::{Holding, PostBeefResult, PostTxResultForTxid};
use bsv_wallet_toolbox::StorageSqlx;
use bsv_wallet_toolbox::WriteOne;
use serde_json::{json, Value};

/// What one broadcaster said of the payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Said {
    /// A definitive refusal (ARC's 465).
    Refused,
    /// A fault: it answered with an error that is no word about the payment.
    Faulted,
    /// Nothing about the payment: its one result names another transaction.
    Silent,
}

/// `name`'s result for `txid`, built as the library's providers build it.
pub(crate) fn result(name: &str, txid: &str, said: Said) -> PostBeefResult {
    let (about, status, service_error) = match said {
        Said::Refused => (txid.to_string(), "465", false),
        Said::Faulted => (txid.to_string(), "error", true),
        Said::Silent => ("0e".repeat(32), "465", false),
    };
    PostBeefResult {
        name: name.to_string(),
        status: "error".to_string(),
        txid_results: vec![PostTxResultForTxid {
            txid: about,
            status: status.to_string(),
            double_spend: false,
            competing_txs: None,
            data: Some("the broadcaster's words".to_string()),
            orphan_mempool: false,
            service_error,
            holding: match said {
                Said::Refused => Holding::DoesNotHold,
                Said::Faulted | Said::Silent => Holding::NotKnown,
            },
            block_hash: None,
            block_height: None,
            notes: Vec::new(),
        }],
        error: None,
        notes: Vec::new(),
    }
}

/// `name`'s definitive refusal of `txid`, in the words `said`.
pub(crate) fn refused(name: &str, txid: &str, said: &str) -> PostBeefResult {
    let mut refused = result(name, txid, Said::Refused);
    refused.txid_results[0].data = Some(said.to_string());
    refused
}

/// Append `note` to `txid`'s request history, as the library appends one.
async fn append(storage: &StorageSqlx, txid: &str, note: Value) {
    let history: String = sqlx::query_scalar("SELECT history FROM proven_tx_reqs WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let mut history: Value = serde_json::from_str(&history).unwrap_or_else(|_| json!({}));
    match history.get_mut("notes").and_then(Value::as_array_mut) {
        Some(notes) => notes.push(note),
        None => history["notes"] = json!([note]),
    }
    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
        .bind(history.to_string())
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
}

/// The first post of `txid` at `at` (unix seconds), each broadcaster's
/// answer in `said`: the library's `processActionPost` note.
pub(crate) async fn posted(storage: &StorageSqlx, txid: &str, at: i64, said: &[(&str, Said)]) {
    let words: Vec<PostBeefResult> = said
        .iter()
        .map(|(name, said)| result(name, txid, *said))
        .collect();
    let note = json!({"what": "processActionPost", "when": when(at), "reqStatus": "sending",
        "attempts": 0, "words": words});
    append(storage, txid, note).await;
}

/// The library's post record of `txid`, on its request's history: `name`
/// answered its last post that another transaction spends the same coin, and
/// keeps it beside that one.
pub(crate) async fn contends_on_record(storage: &StorageSqlx, txid: &str, name: &str) {
    answered_on_record(storage, txid, name, "doubleSpend", false).await;
}

/// The library's post record of `txid`: `name` answered its last post with
/// `answer`, and `keeps_nothing` of it.
pub(crate) async fn answered_on_record(
    storage: &StorageSqlx,
    txid: &str,
    name: &str,
    answer: &str,
    keeps_nothing: bool,
) {
    let word = json!({"answer": answer, "keepsNothing": keeps_nothing});
    record_posts(
        storage,
        txid,
        json!({"dirty": false, "words": {name: word}}),
    )
    .await;
}

/// The library's post record of `txid`: its bytes were written as leaving, and
/// no answer has been reported since.
pub(crate) async fn unanswered_on_record(storage: &StorageSqlx, txid: &str) {
    record_posts(storage, txid, json!({"dirty": true, "words": {}})).await;
}

async fn record_posts(storage: &StorageSqlx, txid: &str, posts: Value) {
    sqlx::query(
        "UPDATE proven_tx_reqs SET history = json_set(history, '$.posts', json(?)) WHERE txid = ?",
    )
    .bind(posts.to_string())
    .bind(txid)
    .write_on(storage)
    .await
    .unwrap();
}

/// A later offer of `txid` at `at`, each broadcaster's answer in `said`:
/// the library's `sendWaitingHint` note, its words in the form its pass
/// writes them (`provider`, `status`, `error`, `txids`). The pass lists every
/// result a broadcaster gave and keeps no txid on any, so a result about
/// another transaction stands there as one about the payment does.
pub(crate) async fn offered_again(
    storage: &StorageSqlx,
    txid: &str,
    at: i64,
    said: &[(&str, Said)],
) {
    append(storage, txid, offer(txid, at, said, false)).await;
}

/// [`offered_again`] with the txid each result is about kept on its entry
/// (`txid`): the form a later offer's word about the payment is read from.
pub(crate) async fn offered_again_naming(
    storage: &StorageSqlx,
    txid: &str,
    at: i64,
    said: &[(&str, Said)],
) {
    append(storage, txid, offer(txid, at, said, true)).await;
}

/// The `sendWaitingHint` note of an offer, its entries with the txid they
/// are about when `naming`.
fn offer(txid: &str, at: i64, said: &[(&str, Said)], naming: bool) -> Value {
    let words: Vec<Value> = said
        .iter()
        .map(|(name, said)| {
            let result = result(name, txid, *said);
            let txids: Vec<Value> = result
                .txid_results
                .iter()
                .map(|one| {
                    let mut entry = json!({"status": one.status, "data": one.data,
                        "serviceError": one.service_error,
                        "orphanMempool": one.orphan_mempool,
                        "doubleSpend": one.double_spend,
                        "competingTxs": one.competing_txs});
                    if naming {
                        entry["txid"] = json!(one.txid);
                    }
                    entry
                })
                .collect();
            json!({"provider": result.name, "status": result.status, "error": result.error,
                "txids": txids})
        })
        .collect();
    json!({"when": when(at), "what": "sendWaitingHint", "attempts": 2,
        "words": words, "nextReaskMinutes": 2})
}

/// `at` as the library writes a note's time.
fn when(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap()
        .to_rfc3339()
}
