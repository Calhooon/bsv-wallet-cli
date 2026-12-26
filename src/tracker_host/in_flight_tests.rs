//! This wallet's own two posts, the re-offer of a transaction called not
//! final and the one announce of a stale one, hold the wallet library's
//! abort from before their bytes leave until their answer is on the row
//! (#746). A store in a file, a broadcaster that answers when told to;
//! nothing reaches the network.

use super::tests::{held_not_final, insert_tx, opts, stale_row, FixedClock};
use super::*;
use crate::test_support::coins::{coin, storage_at};
use crate::test_support::fixture_txid;
use crate::test_support::holds::refused_payment;
use crate::test_support::parked::Parked;
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::AbortActionArgs;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::Wallet;

const LOCK: u64 = 2_000_000_000;

/// The payment's word and its coin's `(spendable, spent_by)`.
async fn standing(storage: &StorageSqlx, txid: &str, coin: i64) -> (String, i64, Option<i64>) {
    sqlx::query_as(
        "SELECT t.status, o.spendable, o.spent_by FROM transactions t, outputs o \
         WHERE t.txid = ? AND o.output_id = ?",
    )
    .bind(txid)
    .bind(coin)
    .fetch_one(storage.pool())
    .await
    .unwrap()
}

/// The abort door over `wallet`: the refusal's status and message, or `None`
/// when it aborted.
async fn abort(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    txid: &str,
) -> Option<(axum::http::StatusCode, String)> {
    let args = AbortActionArgs {
        reference: txid.to_string(),
    };
    let refused = crate::server::handlers::abort_guarded(wallet, args, "witness.local")
        .await
        .err()?;
    let response = axum::response::IntoResponse::into_response(refused);
    let (status, _, body) = crate::test_support::response_answer(response).await;
    Some((status, body["message"].as_str().unwrap().to_string()))
}

/// One pass at the lock time whose post is out while `look` runs, answered
/// once it has: the pass's report.
async fn while_out(
    storage: &StorageSqlx,
    services: &Parked,
    look: impl std::future::Future<Output = ()>,
) -> TickReport {
    let (clock, opts) = (FixedClock(LOCK), opts());
    let looking = async {
        services.posted().await;
        look.await;
        services.answer();
    };
    let (report, ()) = tokio::join!(tick(storage, services, &clock, &opts), looking);
    report.unwrap()
}

/// A payment of ours no record says was posted, called not final an hour
/// ago, is offered again by the pass. An abort that arrives while the bytes
/// are out is refused, the payment and its coin as they were. The answer
/// written, the guard is gone: a take is refused by this wallet's own guard,
/// a refusal leaves the payment to be aborted.
#[tokio::test]
async fn an_abort_that_arrives_while_a_re_offer_is_in_flight_is_refused() {
    for taken in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let root = PrivateKey::random();
        let identity = root.public_key().to_hex();
        let (storage, user, basket) = storage_at(&dir.path().join("wallet.db"), &identity).await;
        let txid = fixture_txid(0xe1);
        let row = refused_payment(&storage, user, &txid, "ref-in-flight").await;
        let source = fixture_txid(0xe2);
        let input = coin(&storage, (user, basket), &source, false, None, 4_000, 10).await;
        sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
            .bind(row)
            .bind(input)
            .write_on(&storage)
            .await
            .unwrap();
        held_not_final(&storage, &txid, LOCK).await;

        let mut answer = success_post_beef_result("Arcade", &[&txid]);
        if !taken {
            answer.status = "error".to_string();
            answer.txid_results[0].status = "465".to_string();
        }
        let services = Parked::new(
            MockWalletServices::builder()
                .post_beef_response(MockResponse::Success(vec![answer]))
                .build(),
        );
        let mock = MockWalletServices::new();
        let wallet = Wallet::new(Some(root), storage.clone(), mock)
            .await
            .unwrap();
        let before = standing(&storage, &txid, input).await;
        assert_eq!(before, ("sending".to_string(), 0, Some(row)));

        let report = while_out(&storage, &services, async {
            let (status, message) = abort(&wallet, &txid).await.expect("refused");
            assert_eq!(status, axum::http::StatusCode::CONFLICT, "{message}");
            let left = format!("{txid} was handed to a broadcaster, with no answer on record");
            assert!(message.contains(&left), "{message}");
            assert_eq!(standing(&storage, &txid, input).await, before);
        })
        .await;
        assert_eq!(report.reannounced.len(), usize::from(taken), "{report:?}");

        let after = abort(&wallet, &txid).await;
        if taken {
            let (status, message) = after.expect("refused");
            assert_eq!(status, axum::http::StatusCode::CONFLICT);
            assert!(message.contains("a broadcaster took"), "{message}");
            assert_eq!(standing(&storage, &txid, input).await, before);
        } else {
            assert_eq!(after, None, "aborted");
            let ended = ("failed".to_string(), 1, None);
            assert_eq!(standing(&storage, &txid, input).await, ended);
        }
    }
}

/// The announce of a stale transaction holds the same door. Its word is an
/// accepting one, so the abort is refused without it too: the library's own
/// record says the post is out, and no longer once the answer is written.
#[tokio::test]
async fn the_announce_of_a_stale_transaction_is_in_flight_until_its_answer_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let identity = PrivateKey::random().public_key().to_hex();
    let (storage, user, _) = storage_at(&dir.path().join("wallet.db"), &identity).await;
    let txid = fixture_txid(0xe3);
    insert_tx(&storage, user, &txid, "unproven").await;
    stale_row(&storage, &txid, 900).await;
    let mock = MockWalletServices::builder()
        .broadcaster_statuses(vec![("arcade".to_string(), BroadcastStatus::Unknown)])
        .build();
    let services = Parked::new(mock);
    let unanswered = || async {
        let posts = crate::retire_guard::post_record(&storage, &txid).await;
        posts.unwrap().expect("our payment").unanswered
    };
    assert!(!unanswered().await);
    let report = while_out(&storage, &services, async {
        assert!(unanswered().await, "in flight");
    })
    .await;
    assert_eq!(report.stale_announced, vec![txid.clone()]);
    assert!(!unanswered().await, "answered");
}
