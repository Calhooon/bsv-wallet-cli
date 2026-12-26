//! A payment's posts as the wallet library records them on its request's
//! history: the post's note (`processActionPost`), whose words are the
//! library's own results serialized by the library's own type, and its post
//! record (`posts`, with the note `submissionStarted`), read back by the
//! library's own `post_record`. Real SQLite; nothing reaches the network.

use bsv_wallet_toolbox::services::{PostBeefResult, PostTxResultForTxid};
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
            block_hash: None,
            block_height: None,
            notes: Vec::new(),
        }],
        error: None,
        notes: Vec::new(),
    }
}

/// Write `change` of `txid`'s request history.
async fn rewrite(storage: &StorageSqlx, txid: &str, change: impl FnOnce(&mut Value)) {
    let history: String = sqlx::query_scalar("SELECT history FROM proven_tx_reqs WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let mut history: Value = serde_json::from_str(&history).unwrap_or_else(|_| json!({}));
    if !history["notes"].is_array() {
        history["notes"] = json!([]);
    }
    change(&mut history);
    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
        .bind(history.to_string())
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
}

/// A post of `txid` made alone at `at` (unix seconds), each broadcaster's
/// answer in `said`: the library's `processActionPost` note, and its post
/// record (`posts`) once the post has reported.
pub(crate) async fn posted(storage: &StorageSqlx, txid: &str, at: i64, said: &[(&str, Said)]) {
    left(storage, txid, at).await;
    let words: Vec<PostBeefResult> = said
        .iter()
        .map(|(name, said)| result(name, txid, *said))
        .collect();
    let note = json!({"what": "processActionPost", "when": when(at), "reqStatus": "sending",
        "attempts": 0, "words": words});
    rewrite(storage, txid, |history| {
        history["notes"].as_array_mut().unwrap().push(note);
        history["posts"]["dirty"] = json!(false);
        for (name, said) in said {
            let (answer, keeps_nothing) = match said {
                Said::Refused => (json!("465"), true),
                Said::Faulted => (json!("serviceError"), false),
                Said::Silent => (Value::Null, false),
            };
            history["posts"]["words"][*name] =
                json!({"answer": answer, "keepsNothing": keeps_nothing});
        }
    })
    .await;
}

/// The start of a post of `txid` at `at` whose words never came back: the
/// library's mark ahead of the bytes, and no more.
pub(crate) async fn left(storage: &StorageSqlx, txid: &str, at: i64) {
    rewrite(storage, txid, |history| {
        let notes = history["notes"].as_array_mut().unwrap();
        if !notes.iter().any(|note| note["what"] == "submissionStarted") {
            notes.push(json!({"what": "submissionStarted", "when": when(at)}));
        }
        if !history["posts"]["words"].is_object() {
            history["posts"] = json!({"words": {}});
        }
        history["posts"]["dirty"] = json!(true);
    })
    .await;
}

/// `at` as the library writes a note's time.
fn when(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap()
        .to_rfc3339()
}
