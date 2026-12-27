//! `abortAction` of a payment a broadcaster may still hold (#746): refused
//! 409 `CONFLICT` while a post of it is in flight, and once it was handed to
//! a broadcaster with no answer on record. The `abort-posts` world holds one
//! payment of each. Recorded last, so no file before them moves.
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageProvider, WriteOne};
use serde_json::json;

use super::recorder::{post, Recorder};
use super::worlds::Rows;

const WORLD: &str = "abort-posts";
/// The payment whose post is in flight.
const IN_FLIGHT: &str = "7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b7b";
/// The payment written as leaving, with no broadcaster's answer.
const UNANSWERED: &str = "7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c7c";

/// The world's rows: two payments of ours (`sending`, their requests
/// `unsent`). [`UNANSWERED`]'s request carries the reference's note of a post
/// started; [`IN_FLIGHT`]'s post is the wallet library's own guard, held for
/// as long as the process lives.
pub(crate) async fn world(storage: &StorageSqlx, identity: &str) {
    let rows = Rows::open(storage, identity).await;
    let started = json!({"notes": [{"what": "submissionStarted"}]}).to_string();
    for (txid, history) in [(IN_FLIGHT, "{}"), (UNANSWERED, started.as_str())] {
        sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
             VALUES (?, 'sending', ?, 1, 0, 1, 0, 'a posted payment', ?, X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(rows.user)
        .bind(format!("ref-{}", &txid[..8]))
        .bind(txid)
        .write_on(&rows.store)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
             VALUES (?, 'unsent', 1, ?, 0, '{}', X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(txid)
        .bind(history)
        .write_on(&rows.store)
        .await
        .unwrap();
    }
    let post = WalletStorageProvider::post_in_flight(storage, &[IN_FLIGHT.to_string()]).await;
    std::mem::forget(post);
}

pub(crate) async fn record(r: &mut Recorder) {
    for (name, txid) in [
        ("abortAction.postInFlight", IN_FLIGHT),
        ("abortAction.postUnanswered", UNANSWERED),
    ] {
        let reference = format!("ref-{}", &txid[..8]);
        let call = post("/abortAction", json!({ "reference": reference }));
        let refused = r.case(name, WORLD, call).await;
        assert_eq!(refused.value("/code"), "CONFLICT");
    }
}

/// The manifest's notes of these rows.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("320-abortAction.postInFlight.json", "#746: the abort of a payment whose post is in flight: 409 CONFLICT in the wallet library's words, with the hint that says how the wait ends; nothing freed. It answered 200 before and had no fixture. New; recorded last, so no file before it moves."),
        ("321-abortAction.postUnanswered.json", "#746: the abort of a payment handed to a broadcaster with no answer on record: 409 CONFLICT, the same words. It answered 200 before and had no fixture. New."),
    ]
    .map(|(file, why)| (file.to_string(), why.to_string()))
    .to_vec()
}
