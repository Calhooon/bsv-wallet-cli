//! The served doors beside the hold record of a refused payment's coins
//! (`crate::refusal_hold`): the abort of a held payment and the
//! transaction's word. Real SQLite and the toolbox's `MockWalletServices`
//! (the abort is driven through `handlers::abort_guarded`, generic over the
//! services), so nothing reaches the network.

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::AbortActionArgs;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{StorageSqlx, Wallet};
use chrono::Utc;

use crate::refusal_hold::Road;
use crate::test_support::coins::storage_for;
use crate::test_support::fixture_txid;

/// Our refused payment of `seed`, `sending` with its request `unsent` (no
/// broadcaster's accepting word), spending one coin of 4,000 satoshis; its
/// hold opened when `held`. (storage, the payment's txid, its input.)
async fn refused(identity: &str, seed: u8, held: bool) -> (StorageSqlx, String, i64) {
    let (storage, user, basket) = storage_for(identity).await;
    let txid = fixture_txid(seed);
    let source = fixture_txid(seed.wrapping_add(1));
    let mut rows = Vec::new();
    for (t, status) in [(&source, "completed"), (&txid, "sending")] {
        let row = sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
             VALUES (?, ?, ?, 1, 0, 1, 0, 'refused', ?, X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(user)
        .bind(status)
        .bind(format!("ref-{}", &t[..8]))
        .bind(t)
        .execute(storage.writer())
        .await
        .unwrap()
        .last_insert_rowid();
        rows.push(row);
    }
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unsent', 1, '{}', 0, '{}', X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(&txid)
    .execute(storage.writer())
    .await
    .unwrap();
    let input = sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, spent_by, provided_by, purpose, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, 4000, X'76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac', ?, 'P2PKH', 0, 1, ?, 'storage', 'change', 'c', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(rows[0])
    .bind(basket)
    .bind(&source)
    .bind(rows[1])
    .execute(storage.writer())
    .await
    .unwrap()
    .last_insert_rowid();
    if held {
        let now = Utc::now().timestamp();
        let reason = crate::refusal_hold::ABSENCE_REASON;
        let opened = crate::refusal_hold::open(&storage, &txid, Road::Daemon, reason, now);
        assert!(opened.await.unwrap().is_some(), "the hold opened");
    }
    (storage, txid, input)
}

/// The payment's word and its input's `(spendable, spent_by)`.
async fn state(storage: &StorageSqlx, txid: &str, input: i64) -> (String, (i64, Option<i64>)) {
    let word = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let coin = sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
        .bind(input)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    (word, coin)
}

/// The wallet over `storage`, its services the toolbox's mock.
async fn wallet_of(
    storage: StorageSqlx,
    root: PrivateKey,
) -> Wallet<StorageSqlx, MockWalletServices> {
    Wallet::new(Some(root), storage, MockWalletServices::builder().build())
        .await
        .unwrap()
}

/// Place 3's text for a held payment.
fn held_abort_text(txid: &str) -> String {
    format!(
        "Invalid operation: transaction {txid} is held: a broadcaster refused it and no chain \
         index knows it, after its bytes were answered; it is not aborted. It stays until its \
         proof or a competitor's checked proof"
    )
}

/// T23: the abort of a held payment, by its reference and by its txid, is
/// refused 409 `CONFLICT` with place 3's text; nothing is freed.
#[tokio::test]
async fn abort_of_a_held_payment_is_refused_409() {
    let root = PrivateKey::random();
    let (storage, txid, input) = refused(&root.public_key().to_hex(), 0xc1, true).await;
    let before = state(&storage, &txid, input).await;
    let wallet = wallet_of(storage, root).await;
    for reference in [format!("ref-{}", &txid[..8]), txid.clone()] {
        let args = AbortActionArgs { reference };
        let refused = crate::server::handlers::abort_guarded(&wallet, args, "witness.local")
            .await
            .expect_err("refused");
        let response = axum::response::IntoResponse::into_response(refused);
        assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["code"], "CONFLICT");
        assert_eq!(body["message"], held_abort_text(&txid));
        assert_eq!(state(wallet.storage(), &txid, input).await, before);
    }
}

/// T24 (c): the abort of a refused payment with no hold on record is the
/// library's, as before: aborted, the payment `failed`.
#[tokio::test]
async fn abort_of_a_refused_payment_with_no_hold_is_the_librarys() {
    let root = PrivateKey::random();
    let (storage, txid, input) = refused(&root.public_key().to_hex(), 0xc3, false).await;
    let wallet = wallet_of(storage, root).await;
    let args = AbortActionArgs {
        reference: format!("ref-{}", &txid[..8]),
    };
    let aborted = crate::server::handlers::abort_guarded(&wallet, args, "witness.local")
        .await
        .unwrap();
    assert!(aborted.aborted);
    let (word, coin) = state(wallet.storage(), &txid, input).await;
    println!("after the abort: {word}, the input {coin:?}");
    assert_eq!(word, "failed");
}

/// T26: `GET /tx/{txid}`'s answer carries `held` only on an open hold:
/// `{"since", "road", "reason"}`; with no hold on record the body is the
/// base's.
#[tokio::test]
async fn tx_word_carries_held_only_on_an_open_hold() {
    let identity = "02".to_string() + &"ab".repeat(32);
    for (seed, held) in [(0xc5, false), (0xc7, true)] {
        let (storage, txid, _) = refused(&identity, seed, held).await;
        crate::tracker_host::stored_word(&storage, &txid)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tracker_states (txid, word) VALUES (?, 'built')")
            .bind(&txid)
            .execute(storage.writer())
            .await
            .unwrap();
        let reads = super::StoreReads { storage: &storage };
        let response = super::answer_tx_word(&reads, &txid).await;
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        println!("held {held}: {body}");
        assert_eq!(body["word"], "built");
        if !held {
            assert!(body.get("held").is_none(), "{body}");
            continue;
        }
        assert_eq!(body["held"]["road"], "daemon");
        assert_eq!(body["held"]["reason"], crate::refusal_hold::ABSENCE_REASON);
        assert!(body["held"]["since"].as_i64().unwrap() > 0, "{body}");
    }
}

/// `GET /health`'s body over `storage`.
async fn health_of(storage: &StorageSqlx) -> (axum::http::StatusCode, serde_json::Value) {
    let response = super::answer_health(storage).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// T27 (change 5): `GET /health` names the open holds and the share: zeros
/// with no hold; with the held sum at a quarter of the basket, `pastShare`
/// true; 200 while another connection holds the write lock.
#[tokio::test]
async fn health_names_the_open_holds_and_the_share() {
    use bsv_wallet_toolbox::WalletStorageWriter;
    use sqlx::{ConnectOptions, Connection};
    let (_dir, db) = crate::test_support::temp_db();
    let storage = StorageSqlx::open(&db).await.unwrap();
    let identity = "02".to_string() + &"ab".repeat(32);
    storage.migrate("health", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    let (user, _) = storage.find_or_insert_user(&identity).await.unwrap();
    let zeros = serde_json::json!({"healthy": true, "service": "bsv-wallet",
        "refusalHolds": {"open": 0, "satoshis": 0, "basketSatoshis": 0, "pastShare": false}});
    assert_eq!(
        health_of(&storage).await,
        (axum::http::StatusCode::OK, zeros)
    );
    let basket = storage
        .find_or_create_default_basket(user.user_id)
        .await
        .unwrap()
        .basket_id;
    held_beside(&storage, (user.user_id, basket)).await;
    let past = serde_json::json!({"healthy": true, "service": "bsv-wallet",
        "refusalHolds": {"open": 1, "satoshis": 4_000, "basketSatoshis": 16_000, "pastShare": true}});
    assert_eq!(
        health_of(&storage).await,
        (axum::http::StatusCode::OK, past.clone())
    );
    let mut holder = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&db)
        .connect()
        .await
        .unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .unwrap();
    crate::test_support::no_busy_wait(storage.pool()).await;
    assert_eq!(
        health_of(&storage).await,
        (axum::http::StatusCode::OK, past),
        "under a held write lock"
    );
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    holder.close().await.unwrap();
}

/// A mined coin of 4,000 satoshis spent by our refused payment, whose hold
/// is open, beside a spendable coin of 12,000.
async fn held_beside(storage: &StorageSqlx, (user, basket): (i64, i64)) {
    let (_, id) =
        crate::test_support::coins::mined_coin(storage, (user, basket), 0xc9, 4_000, 900).await;
    let spender = fixture_txid(0xca);
    let row = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'sending', 'ref-health', 1, 0, 1, 0, 'refused', ?, X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(&spender)
    .execute(storage.writer())
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
        .bind(row)
        .bind(id)
        .execute(storage.writer())
        .await
        .unwrap();
    crate::test_support::coins::coin(
        storage,
        (user, basket),
        &fixture_txid(0xcb),
        false,
        Some(900),
        12_000,
        1,
    )
    .await;
    let reason = crate::refusal_hold::ABSENCE_REASON;
    let now = Utc::now().timestamp();
    crate::refusal_hold::open(storage, &spender, Road::Daemon, reason, now)
        .await
        .unwrap()
        .expect("held");
}
