//! A payment's posts as the wallet library records them on its request's
//! history: the first post's note (`processActionPost`), whose words are the
//! library's own results serialized by the library's own type, and a later
//! offer's note (`sendWaitingHint`) in the form its pass writes. Real
//! SQLite; nothing reaches the network.

use bsv_wallet_toolbox::services::{Holding, PostBeefResult, PostTxResultForTxid, TakenBy};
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
        answers: Default::default(),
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
            holding: if service_error {
                Holding::NotKnown
            } else {
                Holding::DoesNotHold
            },
            taken_by: TakenBy::default(),
            block_hash: None,
            block_height: None,
            notes: Vec::new(),
        }],
        error: None,
        notes: Vec::new(),
    }
}

/// Append `note` to `txid`'s request history, as the library appends one, and
/// keep each service's word about it on the record of its posts (`posts`), as
/// the library does in the report of a post that was out alone.
async fn append(storage: &StorageSqlx, txid: &str, note: Value, words: &[PostBeefResult]) {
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
    history["posts"]["dirty"] = json!(false);
    for word in words {
        let about = word.txid_results.iter().find(|one| one.txid == txid);
        history["posts"]["words"][&word.name] = json!({
            "answer": about.map(|one| &one.status),
            "keepsNothing": about.is_some_and(|one| one.holding == Holding::DoesNotHold),
        });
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
    posted_as(storage, txid, at, &words).await;
}

/// [`posted`] with each broadcaster's result as `words` gives it.
pub(crate) async fn posted_as(
    storage: &StorageSqlx,
    txid: &str,
    at: i64,
    words: &[PostBeefResult],
) {
    let note = json!({"what": "processActionPost", "when": when(at), "reqStatus": "sending",
        "attempts": 0, "words": words});
    append(storage, txid, note, words).await;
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
    offered(storage, txid, at, said, false).await;
}

/// [`offered_again`] with the txid each result is about kept on its entry
/// (`txid`): the form a later offer's word about the payment is read from.
pub(crate) async fn offered_again_naming(
    storage: &StorageSqlx,
    txid: &str,
    at: i64,
    said: &[(&str, Said)],
) {
    offered(storage, txid, at, said, true).await;
}

/// An offer's note and its words on the record.
async fn offered(storage: &StorageSqlx, txid: &str, at: i64, said: &[(&str, Said)], naming: bool) {
    let words: Vec<PostBeefResult> = said
        .iter()
        .map(|(name, said)| result(name, txid, *said))
        .collect();
    append(storage, txid, offer(&words, at, naming), &words).await;
}

/// The `sendWaitingHint` note of an offer, its entries with the txid they
/// are about when `naming`.
fn offer(words: &[PostBeefResult], at: i64, naming: bool) -> Value {
    let words: Vec<Value> = words
        .iter()
        .map(|result| {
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

/// `txid`, an action of ours the store holds, waits a day old with a request
/// and one coin of 1,000 satoshis reserved: what `fail_abandoned` ages out
/// where no post of it is on record.
pub(crate) async fn waits_with_a_coin(storage: &StorageSqlx, txid: &str) {
    let (id, user): (i64, i64) =
        sqlx::query_as("SELECT transaction_id, user_id FROM transactions WHERE txid = ?")
            .bind(txid)
            .fetch_one(storage.pool())
            .await
            .unwrap();
    let basket = storage.find_or_create_default_basket(user).await.unwrap();
    let of = (user, basket.basket_id);
    let funding = crate::test_support::fixture_txid(0x7c);
    let coin = super::coins::coin(storage, of, &funding, false, None, 1_000, 60).await;
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
        .bind(id)
        .bind(coin)
        .write_on(storage)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, \
            created_at, updated_at) \
         SELECT txid, 'unprocessed', 0, '{}', 0, '{}', raw_tx, created_at, updated_at \
         FROM transactions WHERE transaction_id = ?",
    )
    .bind(id)
    .write_on(storage)
    .await
    .unwrap();
}

/// A pass of the library's `fail_abandoned` at each age, over `txid` set back
/// to what the pass looks for (`unprocessed`, a day old), its request too
/// (the pass leaves one that waits to be sent), whatever a post moved them to:
/// what is on record of its posts alone can hold it. Its status after, and whether
/// its coin is still reserved for it.
pub(crate) async fn after_fail_abandoned(storage: &StorageSqlx, txid: &str) -> (String, bool) {
    use bsv_wallet_toolbox::MonitorStorage;
    let old = chrono::Utc::now() - chrono::Duration::days(1);
    sqlx::query("UPDATE transactions SET status = 'unprocessed', created_at = ? WHERE txid = ?")
        .bind(old)
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
    sqlx::query("UPDATE proven_tx_reqs SET status = 'unprocessed' WHERE txid = ?")
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
    for minutes in [60, 5, 0] {
        let age = std::time::Duration::from_secs(minutes * 60);
        storage.abort_abandoned(age).await.unwrap();
    }
    sqlx::query_as(
        "SELECT t.status, EXISTS (SELECT 1 FROM outputs o \
            WHERE o.spent_by = t.transaction_id AND o.spendable = 0) \
         FROM transactions t WHERE t.txid = ?",
    )
    .bind(txid)
    .fetch_one(storage.pool())
    .await
    .unwrap()
}

/// What the library's record holds of `txid`.
pub(crate) async fn record(
    storage: &StorageSqlx,
    txid: &str,
) -> bsv_wallet_toolbox::storage::PostRecord {
    use bsv_wallet_toolbox::{AuthId, WalletStorageReader};
    let (user, identity): (i64, String) = sqlx::query_as(
        "SELECT user_id, identity_key FROM users WHERE user_id = \
            (SELECT user_id FROM transactions WHERE txid = ?)",
    )
    .bind(txid)
    .fetch_one(storage.pool())
    .await
    .unwrap();
    let auth = AuthId::with_user_id(identity, user);
    storage.post_record(&auth, txid).await.unwrap()
}

/// The record of `txid` holds a post's start and `broadcaster`'s answer to
/// it, and `fail_abandoned` leaves the payment and its coin as they are.
pub(crate) async fn stands_on_record(storage: &StorageSqlx, txid: &str, broadcaster: &str) {
    let record = record(storage, txid).await;
    assert!(record.written_as_leaving, "the start: {record:?}");
    assert!(record.last_started_at.is_some(), "the start: {record:?}");
    assert!(!record.unreported, "the report: {record:?}");
    let answered = record.answers.iter().map(|a| a.broadcaster.as_str());
    assert_eq!(answered.collect::<Vec<_>>(), [broadcaster], "{record:?}");
    let after = after_fail_abandoned(storage, txid).await;
    assert_eq!(after, ("unprocessed".to_string(), true), "{record:?}");
}
