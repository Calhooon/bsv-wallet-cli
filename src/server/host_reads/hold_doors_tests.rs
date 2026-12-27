//! The served doors beside the hold record of a refused payment's coins
//! (`crate::refusal_hold`): the abort of a held payment and the
//! transaction's word. Real SQLite and the toolbox's `MockWalletServices`
//! (the abort is driven through `handlers::abort_guarded`, generic over the
//! services), so nothing reaches the network.

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::AbortActionArgs;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{StorageSqlx, Wallet};

use crate::test_support::coins::storage_for;
use crate::test_support::fixture_txid;

/// Our refused payment of `seed`, `sending` with its request `unsent` (no
/// broadcaster's accepting word), spending one coin of 4,000 satoshis; its
/// hold opened when `held`. (storage, the payment's txid, its input.)
async fn refused(identity: &str, seed: u8, held: bool) -> (StorageSqlx, String, i64) {
    let (storage, user, basket) = storage_for(identity).await;
    let txid = fixture_txid(seed);
    let source = fixture_txid(seed.wrapping_add(1));
    crate::tracker_host::tests::insert_tx(&storage, user, &source, "completed").await;
    let source_tx: i64 =
        sqlx::query_scalar("SELECT transaction_id FROM transactions WHERE txid = ?")
            .bind(&source)
            .fetch_one(storage.pool())
            .await
            .unwrap();
    let reference = format!("ref-{}", &txid[..8]);
    let payment =
        crate::test_support::holds::refused_payment(&storage, user, &txid, &reference).await;
    let input = sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, spent_by, provided_by, purpose, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, 4000, X'76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac', ?, 'P2PKH', 0, 1, ?, 'storage', 'change', 'c', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(source_tx)
    .bind(basket)
    .bind(&source)
    .bind(payment)
    .write_on(&storage)
    .await
    .unwrap()
    .last_insert_rowid();
    if held {
        crate::test_support::holds::hold_open(&storage, &txid).await;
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
         proof, a competitor's checked proof or the operator's bsv-wallet release-held"
    )
}

/// The abort of `reference` refused 409 `CONFLICT`: its body.
async fn conflict_of<V>(
    wallet: &bsv_wallet_toolbox::Wallet<StorageSqlx, V>,
    reference: String,
) -> serde_json::Value
where
    V: bsv_wallet_toolbox::WalletServices + Send + Sync + 'static,
{
    let args = AbortActionArgs { reference };
    let refused = crate::server::handlers::abort_guarded(wallet, args, "witness.local")
        .await
        .expect_err("refused");
    let response = axum::response::IntoResponse::into_response(refused);
    let (status, _, body) = crate::test_support::response_answer(response).await;
    assert_eq!(status, axum::http::StatusCode::CONFLICT);
    assert_eq!(body["code"], "CONFLICT");
    body
}

/// Row 7: the abort of a held payment of road `upgrade` (already `failed`
/// before the hold setting) is refused 409 with the upgrade's words: it
/// ends by `bsv-wallet release-held` or its own proof, and this host never
/// asked the broadcaster or the chain indexes of it.
#[tokio::test]
async fn abort_of_an_upgrade_row_is_refused_409_with_the_upgrade_words() {
    let root = PrivateKey::random();
    let (storage, txid, input) = refused(&root.public_key().to_hex(), 0xc4, false).await;
    let road = crate::refusal_hold::Road::Upgrade;
    let reason = crate::refusal_hold::UPGRADE_REASON;
    crate::refusal_hold::open(&storage, &txid, road, reason, 1_800_000_000)
        .await
        .unwrap()
        .unwrap();
    let before = state(&storage, &txid, input).await;
    let wallet = wallet_of(storage, root).await;
    let body = conflict_of(&wallet, txid.clone()).await;
    assert_eq!(
        body["message"],
        format!(
            "Invalid operation: transaction {txid} is held since the upgrade: retired before the \
             hold setting; its inputs were waiting for the re-check; it is not aborted. It stays \
             until bsv-wallet release-held, or its own proof"
        )
    );
    assert_eq!(state(wallet.storage(), &txid, input).await, before);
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
        let body = conflict_of(&wallet, reference).await;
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
            .write_on(&storage)
            .await
            .unwrap();
        let reads = super::StoreReads { storage: &storage };
        let answered = super::answer_tx_word(&reads, &txid).await;
        let (status, _, body) = crate::test_support::response_answer(answered).await;
        assert_eq!(status, axum::http::StatusCode::OK);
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

/// `GET /health`'s status and body over `storage`.
async fn health_of(storage: &StorageSqlx) -> (axum::http::StatusCode, serde_json::Value) {
    let (status, _, body) =
        crate::test_support::response_answer(super::answer_health(storage).await).await;
    (status, body)
}

/// T27 (change 5): `GET /health` names the open holds and the share: zeros
/// with no hold; with the held sum at a quarter of the basket, `pastShare`
/// true; 200 while another connection holds the write lock. The hold is dated
/// an hour back, so its `since` is the opening time the store has and no
/// reading's own clock (#802).
#[tokio::test]
async fn health_names_the_open_holds_and_the_share() {
    use bsv_wallet_toolbox::WalletStorageWriter;
    use sqlx::Connection;
    let (_dir, db) = crate::test_support::temp_db();
    let storage = StorageSqlx::open(&db).await.unwrap();
    let identity = "02".to_string() + &"ab".repeat(32);
    let zeros = serde_json::json!({"healthy": true, "service": "bsv-wallet",
        "refusalHolds": {"open": 0, "satoshis": 0, "basketSatoshis": 0, "pastShare": false}});
    storage.migrate("health", &identity).await.unwrap();
    let user = {
        storage.make_available().await.unwrap();
        storage.find_or_insert_user(&identity).await.unwrap().0
    };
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
    let dated = sqlx::query("UPDATE refusal_holds SET opened_at = opened_at - 3600");
    dated.write_on(&storage).await.unwrap();
    let since: i64 = sqlx::query_scalar("SELECT opened_at FROM refusal_holds")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let past = serde_json::json!({"healthy": true, "service": "bsv-wallet",
        "refusalHolds": {"open": 1, "satoshis": 4_000, "basketSatoshis": 16_000, "pastShare": true,
            "holds": [{"txid": fixture_txid(0xca), "road": "daemon", "since": since,
                       "heldSatoshis": 4_000}]}});
    assert_eq!(
        health_of(&storage).await,
        (axum::http::StatusCode::OK, past.clone())
    );
    let mut holder = crate::test_support::holds::write_locked(&db, &storage).await;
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
    let row =
        crate::test_support::holds::refused_payment(storage, user, &spender, "ref-health").await;
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
        .bind(row)
        .bind(id)
        .write_on(storage)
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
    crate::test_support::holds::hold_open(storage, &spender).await;
}

/// A payment of ours beaten, its change still marked spendable (#790): the
/// change is named apart, in neither the held sum nor the basket's.
#[tokio::test]
async fn health_names_the_change_of_a_beaten_payment_apart() {
    let (storage, user, basket) = storage_for(&("02".to_string() + &"ab".repeat(32))).await;
    held_beside(&storage, (user, basket)).await;
    let made = "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, \
                  locking_script, txid, type, spendable, change, provided_by, purpose, \
                  output_description, created_at, updated_at) \
                SELECT user_id, transaction_id, ?, 0, 900, X'00', txid, 'P2PKH', 1, 1, 'storage', \
                  'change', 'c', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP \
                FROM transactions WHERE txid = ?";
    let made = sqlx::query(made).bind(basket).bind(fixture_txid(0xca));
    made.write_on(&storage).await.unwrap();
    let read = || async {
        let (_, body) = health_of(&storage).await;
        let holds = &body["refusalHolds"];
        let of = |key: &str| holds[key].as_u64();
        (of("satoshis"), of("basketSatoshis"), of("changeSatoshis"))
    };
    let counted = read().await;
    let beaten = sqlx::query("UPDATE refusal_holds SET road = 'beaten'");
    beaten.write_on(&storage).await.unwrap();
    let held = read().await;
    assert_eq!(counted.2, None, "another road holds no change");
    assert_eq!(held, (Some(4_000), counted.1.map(|b| b - 900), Some(900)));
}

/// The served abort of a payment no broadcaster took, with one built on it that
/// a broadcaster took or may still hold: 409 `CONFLICT` naming the newer, the
/// two and the coin as they were. Once every broadcaster has refused the newer
/// the same call aborts both.
#[tokio::test]
async fn abort_is_refused_409_under_a_payment_that_may_still_be_mined() {
    use crate::test_support::posts;
    let root = PrivateKey::random();
    let identity = root.public_key().to_hex();
    let (storage, txid, input) = refused(&identity, 0xc7, false).await;
    let above = fixture_txid(0xc9);
    let (user, basket, row): (i64, i64, i64) = sqlx::query_as(
        "SELECT o.user_id, o.basket_id, o.spent_by FROM outputs o WHERE o.output_id = ?",
    )
    .bind(input)
    .fetch_one(storage.pool())
    .await
    .unwrap();
    let newer =
        crate::test_support::holds::refused_payment(&storage, user, &above, "ref-above").await;
    sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, spent_by, provided_by, purpose, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, 900, X'76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac', ?, 'P2PKH', 0, 1, ?, 'storage', 'change', 'c', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(row)
    .bind(basket)
    .bind(&txid)
    .bind(newer)
    .write_on(&storage)
    .await
    .unwrap();
    let before = state(&storage, &txid, input).await;
    let wallet = wallet_of(storage, root).await;
    let store = wallet.storage();
    for answer in ["success", "doubleSpend", "none"] {
        match answer {
            "none" => posts::unanswered_on_record(store, &above).await,
            _ => posts::answered_on_record(store, &above, "ArcadeV2", answer, false).await,
        }
        let body = conflict_of(&wallet, txid.clone()).await;
        assert_eq!(
            body["message"],
            format!(
                "Invalid operation: a broadcaster took, or may still hold, transaction {above}, \
                 which is built on this one, and an abort would end both; this one is not aborted"
            ),
            "{answer}"
        );
        assert_eq!(state(store, &txid, input).await, before, "{answer}");
        assert_eq!(state(store, &above, input).await.0, "sending", "{answer}");
    }
    posts::answered_on_record(store, &above, "ArcadeV2", "465", true).await;
    let args = AbortActionArgs {
        reference: txid.clone(),
    };
    let aborted = crate::server::handlers::abort_guarded(&wallet, args, "witness.local").await;
    assert!(aborted.unwrap().aborted);
    assert_eq!(
        state(store, &txid, input).await,
        ("failed".to_string(), (1, None))
    );
    assert_eq!(state(store, &above, input).await.0, "failed");
}
