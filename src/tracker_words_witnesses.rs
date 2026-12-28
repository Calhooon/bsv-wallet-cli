//! The CLI's host acts against the tracker's words, at the toolbox 0.7.4
//! (bsv-stack-lean #66; the tracker charter sections 1, 4 and 5).
//!
//! Each retire path of the CLI is driven twice: on a transaction a
//! broadcaster took (the tracker's `announced` or later: never abandoned or
//! failed, #24) and on one no broadcaster took (`built`: the host may retire
//! it). The `/abortAction` door is driven on a taken transaction. The spend
//! guard is driven on a coin whose transaction's last word is an
//! immediate-refusal hint, then once a status source holds the transaction.
//!
//! Each test uses only what 0.7.2 also has, so the same file runs on 0.7.2
//! (with `retire_guard` and `spend_guard` absent there, stood in by no-ops):
//! there the taken transactions are failed and the held coin is selected.
//!
//! Real SQLite storage (migrated, in a temporary directory),
//! the toolbox's mock services, local HTTP fixtures; random throwaway keys;
//! nothing reaches the network and nothing is broadcast.

use bsv_wallet_toolbox::WriteOne;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use bsv_sdk::primitives::{hash160, PrivateKey};
use bsv_sdk::script::{LockingScript, UnlockingScript};
use bsv_sdk::transaction::{Transaction, TransactionInput, TransactionOutput};
use bsv_sdk::wallet::{
    Counterparty, CreateActionArgs, CreateActionOptions, CreateActionOutput, KeyDeriverApi,
    ProtoWallet, Protocol, SecurityLevel, WalletInterface,
};
use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::{
    GetStatusForTxidsResult, PoisonOutcome, StorageSqlx, TxStatusDetail, Wallet,
    WalletStorageProvider, WalletStorageWriter, BROADCAST_STATUS_ACCEPTED,
    BROADCAST_STATUS_REJECTED, PROVIDER_ARCADE_V2,
};
use chrono::Utc;

use crate::broadcast_reconcile::{run_pass, run_sweep, ReconcileOptions, DEFAULT_ABSENCE_MINUTES};
use crate::broadcast_verify::{
    BroadcastVerification, BroadcastVerifier, ChainIndexAnswer, NetworkEvidence, PresenceReport,
};
use crate::commands::cleanup_abandoned::{reconcile_with, InputSpend};
use crate::config::RefusedPaymentCoins;
use crate::refusal_hold::{Holding, Road};

mod back_on_replaced;
mod cleanup_above;
mod cleanup_beaten;
mod cleanup_depth;
mod library_passes;
// A header at a height with a merkle root, for the tests of phase (c).
pub(crate) use cleanup_depth::header;
mod release_held;
mod unanswered_post;

const OLD: &str = "2026-01-01T00:00:00+00:00";

/// A migrated wallet storage for `identity`: (storage, user id,
/// default basket id).
async fn storage_for(identity: &str) -> (StorageSqlx, i64, i64) {
    crate::test_support::coins::storage_for_named(identity, "witness-073").await
}

async fn insert_tx(storage: &StorageSqlx, user_id: i64, txid: &str, status: &str) -> i64 {
    sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, ?, ?, 1, 0, 1, 0, 'witness', ?, X'01000000', ?, ?)",
    )
    .bind(user_id)
    .bind(status)
    .bind(format!("ref-{}", &txid[..8]))
    .bind(txid)
    .bind(OLD)
    .bind(Utc::now())
    .write_on(storage)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn insert_req(storage: &StorageSqlx, txid: &str, status: &str, history: &str) {
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, ?, 1, ?, 0, '{}', X'01000000', ?, ?)",
    )
    .bind(txid)
    .bind(status)
    .bind(history)
    .bind(OLD)
    .bind(OLD)
    .write_on(storage)
    .await
    .unwrap();
}

async fn insert_output(
    storage: &StorageSqlx,
    user_id: i64,
    basket: i64,
    tx_row: i64,
    txid: &str,
    spendable: bool,
    spent_by: Option<i64>,
) -> i64 {
    let lock = hex::decode("76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac").unwrap();
    sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, spent_by, provided_by, purpose, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, 5000, ?, ?, 'P2PKH', ?, 1, ?, 'storage', 'change', 'c', ?, ?)",
    )
    .bind(user_id)
    .bind(tx_row)
    .bind(basket)
    .bind(&lock)
    .bind(txid)
    .bind(spendable as i64)
    .bind(spent_by)
    .bind(Utc::now())
    .bind(Utc::now())
    .write_on(storage)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn tx_status(storage: &StorageSqlx, txid: &str) -> String {
    sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

pub(crate) async fn output_state(storage: &StorageSqlx, id: i64) -> (i64, Option<i64>) {
    sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
        .bind(id)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// A completed parent G whose coin is locked by our transaction T
/// (`t_status`, its request `req_status`): (storage, G's coin, T's row).
async fn spent_coin_fixture(t: &str, t_status: &str, req_status: &str) -> (StorageSqlx, i64, i64) {
    let (storage, user_id, basket) = storage_for(&("02".to_string() + &"ab".repeat(32))).await;
    let g = insert_tx(&storage, user_id, &"11".repeat(32), "completed").await;
    let t_row = insert_tx(&storage, user_id, t, t_status).await;
    insert_req(&storage, t, req_status, "{}").await;
    let coin = insert_output(
        &storage,
        user_id,
        basket,
        g,
        &"11".repeat(32),
        false,
        Some(t_row),
    )
    .await;
    insert_output(&storage, user_id, basket, t_row, t, true, None).await;
    (storage, coin, t_row)
}

fn seen_by_arcade_absent_from_chain() -> PresenceReport {
    PresenceReport {
        verification: BroadcastVerification::Confirmed,
        evidence: Some(NetworkEvidence::Seen),
        evidence_provider: PROVIDER_ARCADE_V2,
        chain_index: ChainIndexAnswer::Absent,
        chain_index_by: None,
        broadcaster_fatal: false,
        broadcaster_absent: false,
        network_absent: true,
    }
}

fn absent_everywhere() -> PresenceReport {
    PresenceReport {
        verification: BroadcastVerification::Rejected,
        evidence: None,
        evidence_provider: bsv_wallet_toolbox::BROADCAST_PROVIDER_NETWORK,
        chain_index: ChainIndexAnswer::Absent,
        chain_index_by: None,
        broadcaster_fatal: false,
        broadcaster_absent: true,
        network_absent: true,
    }
}

/// A local server answering every lookup path with `code` and `body`.
async fn answering(code: StatusCode, body: &'static str) -> String {
    let handler = move |uri: axum::http::Uri| async move {
        let body = crate::test_support::named(body, uri.path());
        let mut resp = axum::response::Response::new(axum::body::Body::from(body));
        *resp.status_mut() = code;
        resp.headers_mut().insert(
            reqwest::header::CONTENT_TYPE.as_str(),
            "application/json".parse().unwrap(),
        );
        resp
    };
    let app = Router::new()
        .route("/tx/{txid}", get(handler))
        .route("/v1/tx/{txid}", get(handler))
        .route("/tx/hash/{txid}", get(handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    format!("http://{}", addr)
}

// ---------------------------------------------------------------------------
// The daemon's abandoned-transaction ticker and `cleanup-abandoned`
// ---------------------------------------------------------------------------

/// `cleanup-abandoned --execute` (the ticker's pass) under `holding`, every
/// candidate absent everywhere and every input unspent.
async fn absent_pass(
    storage: &StorageSqlx,
    holding: Holding,
) -> crate::commands::cleanup_abandoned::ReconcileReport {
    reconcile_with(
        storage,
        holding,
        0,
        30,
        true,
        |_txid| async { absent_everywhere() },
        |_src, _vout| async { InputSpend::Unspent },
    )
    .await
    .unwrap()
}

/// RED at 0.7.2: Arcade accepted T (its request `unmined`) and still holds
/// it; the chain index has not seen it for longer than the threshold. 0.7.2
/// abandoned it (`failed`, its coin released). The rule: a broadcaster took
/// it, so it stays, its coin locked.
#[tokio::test]
async fn the_daemon_keeps_an_announced_transaction_absent_past_the_threshold() {
    let t = "a1".repeat(32);
    let (storage, coin, _) = spent_coin_fixture(&t, "unproven", "unmined").await;
    let report = reconcile_with(
        &storage,
        HOLD,
        0,
        30,
        true,
        |_txid| async { seen_by_arcade_absent_from_chain() },
        |_src, _vout| async { InputSpend::Unspent },
    )
    .await
    .unwrap();
    assert!(report.dead_txids().is_empty(), "{:?}", report.dead_txids());
    assert_eq!(tx_status(&storage, &t).await, "unproven");
    assert_eq!(
        output_state(&storage, coin).await.0,
        0,
        "the coin stays locked"
    );
}

/// RED at 0.7.2: a broadcaster took T (`unmined`), then neither it nor the
/// chain index could find it. 0.7.2 abandoned it. The rule: kept.
#[tokio::test]
async fn the_daemon_keeps_an_announced_transaction_absent_everywhere() {
    let t = "a2".repeat(32);
    let (storage, coin, _) = spent_coin_fixture(&t, "unproven", "unmined").await;
    let report = absent_pass(&storage, HOLD).await;
    assert!(report.abandoned.is_empty(), "{:?}", report.abandoned);
    assert_eq!(tx_status(&storage, &t).await, "unproven");
    assert_eq!(output_state(&storage, coin).await.0, 0);
    assert_no_hold(&storage, &t).await;
}

/// The other way: no broadcaster ever took T (its post drew no accepting
/// word: `sending`, the request `unsent`), and it is absent everywhere.
/// Under `release` the host may abandon `built`: failed, its coin back.
/// Green at 0.7.2 too. T12 of the hold plan, the control of T11 (under
/// `hold` the same T is held).
#[tokio::test]
async fn the_daemon_abandons_a_transaction_no_broadcaster_took_under_release() {
    let t = "a3".repeat(32);
    let (storage, coin, _) = spent_coin_fixture(&t, "sending", "unsent").await;
    let report = absent_pass(&storage, CLEANUP_RELEASE).await;
    assert_eq!(report.abandoned, vec![t.clone()]);
    assert_eq!(tx_status(&storage, &t).await, "failed");
    assert_eq!(
        output_state(&storage, coin).await,
        (1, None),
        "the coin is back"
    );
}

// ---------------------------------------------------------------------------
// The served sweep (every 60 s in `serve`; the daemon's ticker)
// ---------------------------------------------------------------------------

/// RED at 0.7.2: Arcade accepted T, then pushed REJECTED. At the toolbox
/// 0.7.4 the push is a hint (no word written), but the memory row turns
/// `rejected`, and 0.7.2's sweep retired every unproven transaction with a
/// `rejected` row. The rule: a broadcaster took it; kept.
#[tokio::test]
async fn the_served_sweep_keeps_an_announced_transaction_a_broadcaster_refused_later() {
    let t = "b1".repeat(32);
    let (storage, coin, _) = spent_coin_fixture(&t, "unproven", "unmined").await;
    storage
        .record_broadcast_status(&t, PROVIDER_ARCADE_V2, BROADCAST_STATUS_ACCEPTED)
        .await
        .unwrap();
    storage
        .record_broadcast_status(&t, PROVIDER_ARCADE_V2, BROADCAST_STATUS_REJECTED)
        .await
        .unwrap();
    let services = MockWalletServices::new();
    let sweep = run_sweep(
        &storage,
        &services,
        true,
        (
            DEFAULT_ABSENCE_MINUTES,
            &crate::tracker_host::TickOptions::default(),
        ),
    )
    .await
    .unwrap();
    assert!(
        sweep
            .poison
            .iter()
            .all(|r| r.outcome != PoisonOutcome::Retired),
        "nothing retired"
    );
    assert_eq!(tx_status(&storage, &t).await, "unproven");
    assert_eq!(output_state(&storage, coin).await.0, 0);
}

// ---------------------------------------------------------------------------
// The by-hand pass (`reconcile-broadcasts`)
// ---------------------------------------------------------------------------

/// RED at 0.7.2: the broadcaster says SEEN_MULTIPLE_NODES for T, the chain
/// index 404s, T is past the absence threshold. 0.7.2 retired it as a
/// phantom. The rule: the broadcaster holding it is its acceptance; named
/// absent, kept.
#[tokio::test]
async fn the_by_hand_pass_keeps_a_transaction_the_broadcaster_holds_absent_past_the_threshold() {
    let t = "c1".repeat(32);
    let (storage, coin, _) = spent_coin_fixture(&t, "unproven", "unmined").await;
    let broadcaster = answering(
        StatusCode::OK,
        r#"{"txid":"x","txStatus":"SEEN_MULTIPLE_NODES"}"#,
    )
    .await;
    let chain = answering(
        StatusCode::NOT_FOUND,
        r#"{"error":"transaction not found"}"#,
    )
    .await;
    let verifier = BroadcastVerifier::explicit(true, &broadcaster, Some(&chain));
    let services = MockWalletServices::new();
    let opts = ReconcileOptions {
        execute: true,
        max_probes: 20,
        max_age_hours: None,
        absence_minutes: 30,
        max_locked_checks: 20,
        sse: None,
        refused_coins: RefusedPaymentCoins::Release,
        tick: crate::tracker_host::TickOptions::default(),
    };
    let report = run_pass(&storage, &services, &verifier, &opts)
        .await
        .unwrap();
    assert_eq!(report.absent.len(), 1, "named absent");
    assert!(report
        .retired
        .iter()
        .all(|r| r.outcome != PoisonOutcome::Retired));
    assert_eq!(tx_status(&storage, &t).await, "unproven");
    assert_eq!(output_state(&storage, coin).await.0, 0);
}

// ---------------------------------------------------------------------------
// The served follow-up after a broadcast
// ---------------------------------------------------------------------------

/// RED at 0.7.2: a broadcaster accepted T (`unmined`); the background probe
/// then found it neither at the broadcaster nor at the chain index, and
/// 0.7.2 retired it. The rule: kept.
#[tokio::test]
async fn the_served_follow_up_keeps_an_accepted_transaction_it_cannot_find() {
    let t = "d1".repeat(32);
    let (storage, coin, _) = spent_coin_fixture(&t, "unproven", "unmined").await;
    unanswered_post::follow_up(&storage, &t, &Default::default()).await;
    assert_eq!(tx_status(&storage, &t).await, "unproven");
    assert_eq!(output_state(&storage, coin).await.0, 0);
}

/// The other way: every broadcaster that received T refused it by a
/// definitive word, none took it, and the probe finds it nowhere: retired,
/// as at 0.7.2 (the cases beside it are `unanswered_post`'s).
#[tokio::test]
async fn the_served_follow_up_retires_a_transaction_no_broadcaster_took() {
    let t = "d2".repeat(32);
    let (storage, _, _) = spent_coin_fixture(&t, "sending", "unsent").await;
    unanswered_post::refused_by_all(&storage, &t).await;
    unanswered_post::follow_up(&storage, &t, &Default::default()).await;
    assert_eq!(tx_status(&storage, &t).await, "failed");
}

// ---------------------------------------------------------------------------
// The `/abortAction` door
// ---------------------------------------------------------------------------

/// RED at 0.7.2: the toolbox honours the abort of a broadcast transaction
/// whenever the wallet holds no chain evidence for it, so a transaction
/// Arcade accepted was failed and its coin released. The rule: the door
/// refuses it (409), nothing written.
#[tokio::test]
async fn the_abort_door_refuses_a_transaction_a_broadcaster_took() {
    let key = PrivateKey::random();
    let identity = key.public_key().to_hex();
    let tmp = tempfile::TempDir::new().unwrap();
    let db = tmp.path().join("abort.db");
    let storage = StorageSqlx::open(db.to_str().unwrap()).await.unwrap();
    storage.migrate("witness-073", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    let (user, _) = storage.find_or_insert_user(&identity).await.unwrap();
    let basket = storage
        .find_or_create_default_basket(user.user_id)
        .await
        .unwrap()
        .basket_id;
    let t = "e1".repeat(32);
    let g = insert_tx(&storage, user.user_id, &"11".repeat(32), "completed").await;
    let t_row = insert_tx(&storage, user.user_id, &t, "unproven").await;
    insert_req(&storage, &t, "unmined", "{}").await;
    storage
        .record_broadcast_status(&t, PROVIDER_ARCADE_V2, BROADCAST_STATUS_ACCEPTED)
        .await
        .unwrap();
    let coin = insert_output(
        &storage,
        user.user_id,
        basket,
        g,
        &"11".repeat(32),
        false,
        Some(t_row),
    )
    .await;
    let pool = storage.pool().clone();

    let services = bsv_wallet_toolbox::Services::with_options(
        bsv_wallet_toolbox::Chain::Main,
        bsv_wallet_toolbox::ServicesOptions::mainnet(),
    )
    .unwrap();
    let wallet = Wallet::new(Some(key), storage, services).await.unwrap();
    let app = crate::server::make_router(
        crate::server::make_wallet_state(wallet),
        crate::server::ServerConfig {
            auth_token: Some("witness-bearer".to_string()),
            ..crate::server::ServerConfig::admitting(["witness.local"]).expect("an originator")
        },
    );
    // The router in process: no listener, no HTTP client.
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/abortAction")
        .header("Authorization", "Bearer witness-bearer")
        .header("Origin", "http://witness.local")
        .header("Content-Type", "application/json")
        .body(axum::body::Body::from(
            serde_json::json!({ "reference": t }).to_string(),
        ))
        .unwrap();
    let resp = tower::ServiceExt::oneshot(app, request).await.unwrap();
    let status = resp.status().as_u16();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    assert_eq!(status, 409, "{body}");
    let (word,): (String,) = sqlx::query_as("SELECT status FROM transactions WHERE txid = ?")
        .bind(&t)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(word, "unproven");
    let (spendable,): (i64,) = sqlx::query_as("SELECT spendable FROM outputs WHERE output_id = ?")
        .bind(coin)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(spendable, 0, "the coin stays locked");
}

/// Status alone holds this abort at the toolbox, while the host's proof
/// guard does not read it. Since beta.4 the refusal is the typed record of
/// stored acceptance (bsv-rs #439, #342) keeping the reference's
/// `InvalidParameter`, its transaction and status named.
#[tokio::test]
async fn abort_unproven_without_a_proof_is_the_toolbox_accepting_word_refusal() {
    let key = PrivateKey::random();
    let identity = key.public_key().to_hex();
    let (storage, user, basket) = storage_for(&identity).await;
    let txid = "e2".repeat(32);
    let row = insert_tx(&storage, user, &txid, "unproven").await;
    let output = insert_output(&storage, user, basket, row, &txid, true, None).await;
    let before = output_state(&storage, output).await;
    let reference = format!("ref-{}", &txid[..8]);
    assert!(
        crate::retire_guard::abort_refused_for(storage.pool(), &reference)
            .await
            .unwrap()
            .is_none()
    );
    let auth = bsv_wallet_toolbox::AuthId {
        identity_key: identity,
        user_id: Some(user),
        is_active: Some(true),
    };
    let error = WalletStorageWriter::abort_action(
        &storage,
        &auth,
        bsv_sdk::wallet::AbortActionArgs { reference },
    )
    .await
    .unwrap_err();
    let classed = bsv_sdk::Error::from(error);
    match &classed {
        bsv_sdk::Error::AbortAccepted(record) => {
            assert_eq!(record.class, bsv_sdk::WalletRefusalClass::InvalidParameter);
            assert_eq!(record.status.as_deref(), Some("unproven"));
        }
        other => panic!("expected the typed abort record, got {other:?}"),
    }
    let response =
        axum::response::IntoResponse::into_response(crate::server::error::AppError::from(classed));
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(tx_status(&storage, &txid).await, "unproven");
    assert_eq!(output_state(&storage, output).await, before);
}

async fn serve_abort(
    wallet: &crate::server::handlers::WalletState,
    reference: &str,
) -> (StatusCode, serde_json::Value) {
    let app = crate::server::make_router(
        wallet.clone(),
        crate::server::ServerConfig::admitting(["witness.local"]).expect("an originator"),
    );
    let request = axum::http::Request::post("/abortAction")
        .header("Origin", "http://witness.local")
        .header("Content-Type", "application/json")
        .body(axum::body::Body::from(
            serde_json::json!({"reference": reference}).to_string(),
        ))
        .unwrap();
    let response = tower::ServiceExt::oneshot(app, request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn abort_wallet(
    storage: StorageSqlx,
    key: PrivateKey,
) -> crate::server::handlers::WalletState {
    let services = bsv_wallet_toolbox::Services::with_options(
        bsv_wallet_toolbox::Chain::Main,
        bsv_wallet_toolbox::ServicesOptions::mainnet(),
    )
    .unwrap();
    crate::server::make_wallet_state(Wallet::new(Some(key), storage, services).await.unwrap())
}

fn assert_toolbox_abort_refusal(body: &serde_json::Value) {
    assert_eq!(body["code"], "VALIDATION_ERROR");
    let message = body["message"].as_str().unwrap();
    eprintln!("toolbox abort refusal: {message}");
}

/// The toolbox owns this refusal's sentence (#290). Keep the class's
/// served status and code and the stored state; print the reference's wording.
#[tokio::test]
async fn abort_failed_template_twice_keeps_validation_without_acceptance_hint() {
    let key = PrivateKey::random();
    let (storage, user, basket) = storage_for(&key.public_key().to_hex()).await;
    let txid = "e3".repeat(32);
    let row = insert_tx(&storage, user, &txid, "unsigned").await;
    let output = insert_output(&storage, user, basket, row, &txid, true, None).await;
    let wallet = abort_wallet(storage, key).await;
    let reference = format!("ref-{}", &txid[..8]);
    assert_eq!(
        serve_abort(&wallet, &reference).await,
        (StatusCode::OK, serde_json::json!({"aborted": true}))
    );
    let before = output_state(wallet.storage(), output).await;
    let (status, body) = serve_abort(&wallet, &reference).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_toolbox_abort_refusal(&body);
    assert_eq!(tx_status(wallet.storage(), &txid).await, "failed");
    assert_eq!(output_state(wallet.storage(), output).await, before);
}

/// The toolbox owns this refusal's sentence (#290). Keep the class's
/// served status and code and the stored state; print the reference's wording.
#[tokio::test]
async fn abort_incoming_by_reference_and_txid_keeps_validation_without_acceptance_hint() {
    let key = PrivateKey::random();
    let (storage, user, basket) = storage_for(&key.public_key().to_hex()).await;
    let txid = "e4".repeat(32);
    let row = insert_tx(&storage, user, &txid, "unproven").await;
    sqlx::query("UPDATE transactions SET is_outgoing=0 WHERE transaction_id=?")
        .bind(row)
        .write_on(&storage)
        .await
        .unwrap();
    let output = insert_output(&storage, user, basket, row, &txid, true, None).await;
    let before = output_state(&storage, output).await;
    let wallet = abort_wallet(storage, key).await;
    for reference in [format!("ref-{}", &txid[..8]), txid.clone()] {
        let (status, body) = serve_abort(&wallet, &reference).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{reference}: {body}");
        assert_toolbox_abort_refusal(&body);
        assert_eq!(tx_status(wallet.storage(), &txid).await, "unproven");
        assert_eq!(output_state(wallet.storage(), output).await, before);
    }
}

/// The status guard's refusal is the typed record (#342): its class keeps
/// 400 `VALIDATION_ERROR`, and the recovery hint is selected on the record
/// and names what it knows, never read from the message.
#[tokio::test]
async fn abort_accepting_status_keeps_validation_with_the_records_hint() {
    let key = PrivateKey::random();
    let (storage, user, basket) = storage_for(&key.public_key().to_hex()).await;
    let txid = "e5".repeat(32);
    let row = insert_tx(&storage, user, &txid, "unproven").await;
    let output = insert_output(&storage, user, basket, row, &txid, true, None).await;
    let before = output_state(&storage, output).await;
    let wallet = abort_wallet(storage, key).await;
    let (status, body) = serve_abort(&wallet, &txid).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_toolbox_abort_refusal(&body);
    assert!(body["message"].as_str().unwrap().contains(&format!(
        "(hint: the wallet holds an accepting word for this transaction (transaction {txid}, \
         status 'unproven')"
    )));
    assert_eq!(tx_status(wallet.storage(), &txid).await, "unproven");
    assert_eq!(output_state(wallet.storage(), output).await, before);
}

async fn plant_agreement_word(storage: &StorageSqlx, txid: &str, word: &str) {
    if word.starts_with("history") {
        let history = match word {
            "history refused" => {
                serde_json::json!({"notes": [{"sendWithResults": [{"txid": txid, "status": "rejected"}]}]})
            }
            "history other txid" => {
                serde_json::json!({"notes": [{"sendWithResults": [{"txid": "ff".repeat(32), "status": "success"}]}]})
            }
            "history text" => {
                serde_json::json!({"notes": ["status success, accepted transaction"]})
            }
            "history unrelated field" => {
                serde_json::json!({"unrelated": {"txid": txid, "status": "accepted"}})
            }
            _ => {
                serde_json::json!({"notes": [{"sendWithResults": [{"txid": txid, "status": "success"}]}]})
            }
        };
        insert_req(storage, txid, "sending", &history.to_string()).await;
    } else if let Some(status) = word.strip_prefix("request ") {
        insert_req(storage, txid, status, "{}").await;
    } else if let Some(status) = word.strip_prefix("tracker ") {
        sqlx::query("CREATE TABLE IF NOT EXISTS tracker_states (txid TEXT PRIMARY KEY, word TEXT, hints TEXT DEFAULT '[]')")
            .write_on(storage)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tracker_states (txid,word) VALUES (?,?)")
            .bind(txid)
            .bind(status)
            .write_on(storage)
            .await
            .unwrap();
    } else if let Some(status) = word.strip_prefix("memory ") {
        storage
            .record_broadcast_status(txid, PROVIDER_ARCADE_V2, status)
            .await
            .unwrap();
    } else if word == "all refused" {
        insert_req(storage, txid, "unsent", "{}").await;
        for provider in [PROVIDER_ARCADE_V2, bsv_wallet_toolbox::PROVIDER_TAAL_ARC] {
            storage
                .record_broadcast_status(txid, provider, BROADCAST_STATUS_REJECTED)
                .await
                .unwrap();
        }
    }
}

/// #235: each reader is planted without another accepting word hiding it.
/// Fixture 124 is the named status-only divergence, not an agreement.
#[tokio::test]
async fn retire_guard_and_toolbox_agreement_matrix_names_fixture_124_divergence() {
    let mut disagreements = Vec::new();
    for (word, guard_refuses, toolbox_refuses) in [
        ("request unmined", true, true),
        ("request callback", true, true),
        ("request unconfirmed", true, true),
        ("request completed", true, true),
        ("request unfail", true, true),
        ("memory accepted", true, true),
        ("memory seen", true, true),
        ("memory mined", true, true),
        ("tracker announced", true, true),
        ("tracker seen", true, true),
        ("tracker mined", true, true),
        ("tracker stale", true, true),
        ("all refused", false, false),
        ("no record", false, false),
        ("fixture 124: unproven without proof", false, true),
        ("history", true, true),
        ("history refused", false, false),
        ("history other txid", false, false),
        ("history text", false, false),
        ("history unrelated field", false, false),
    ] {
        for abort in [false, true] {
            if assert_agreement_row(word, toolbox_refuses, abort).await != guard_refuses {
                disagreements.push(format!(
                    "{word}: abort={abort}, expected guard={guard_refuses}"
                ));
            }
        }
    }
    assert!(disagreements.is_empty(), "{}", disagreements.join("\n"));
}

async fn exercise_toolbox_word(
    storage: &StorageSqlx,
    user: i64,
    identity: &str,
    txid: &str,
    abort: bool,
) -> bsv_wallet_toolbox::Result<()> {
    if abort {
        WalletStorageWriter::abort_action(
            storage,
            &bsv_wallet_toolbox::AuthId::with_user_id(identity, user),
            bsv_sdk::wallet::AbortActionArgs {
                reference: txid.to_string(),
            },
        )
        .await
        .map(|r| {
            assert!(r.aborted);
        })
    } else {
        storage
            .retire_undeliverable_txid(&MockWalletServices::default(), txid, "unsent")
            .await
            .map(|_| ())
    }
}

async fn assert_agreement_row(word: &str, toolbox_refuses: bool, abort: bool) -> bool {
    let key = PrivateKey::random();
    let identity = key.public_key().to_hex();
    let (storage, user, basket) = storage_for(&identity).await;
    let txid = "e6".repeat(32);
    let status = if word.starts_with("fixture 124:") {
        "unproven"
    } else {
        "sending"
    };
    let row = insert_tx(&storage, user, &txid, status).await;
    let output = insert_output(&storage, user, basket, row, &txid, true, None).await;
    plant_agreement_word(&storage, &txid, word).await;
    let before = output_state(&storage, output).await;
    let retired = crate::retire_guard::broadcaster_took(storage.pool(), &txid)
        .await
        .unwrap();
    let aborted =
        crate::retire_guard::abort_refused_for(storage.pool(), &format!("ref-{}", &txid[..8]))
            .await
            .unwrap()
            .is_some();
    let result = exercise_toolbox_word(&storage, user, &identity, &txid, abort).await;
    assert_eq!(
        result.is_err(),
        toolbox_refuses,
        "{word}: abort={abort}: {result:?}"
    );
    if toolbox_refuses {
        let error = bsv_sdk::Error::from(result.unwrap_err());
        let expected = if abort && word.starts_with("fixture 124:") {
            bsv_sdk::WalletRefusalClass::InvalidParameter
        } else {
            bsv_sdk::WalletRefusalClass::InvalidOperation
        };
        // An abort refused on stored acceptance is the typed record since
        // beta.4 (#342), its class the guard's; a retirement keeps the class.
        let class = match &error {
            bsv_sdk::Error::AbortAccepted(record) if abort => Some(record.class),
            bsv_sdk::Error::WalletRefusal { class, .. } if !abort => Some(*class),
            _ => None,
        };
        assert_eq!(class, Some(expected), "{word}: {error}");
        assert_eq!(tx_status(&storage, &txid).await, status, "{word}");
        assert_eq!(output_state(&storage, output).await, before, "{word}");
    }
    eprintln!("agreement {word}: abort={abort}, guard={retired}, toolbox={toolbox_refuses}");
    assert_eq!(retired, aborted, "{word}: both CLI guards agree");
    retired
}

// ---------------------------------------------------------------------------
// The spend guard
// ---------------------------------------------------------------------------

const BRC29_PROTOCOL: &str = "3241645161d8";
const PREFIX: &str = "dGVzdC1wcmVmaXg=";
const SUFFIX: &str = "dGVzdC1zdWZmaXg=";

fn pay_args() -> CreateActionArgs {
    CreateActionArgs {
        description: "pay someone".to_string(),
        input_beef: None,
        inputs: None,
        outputs: Some(vec![CreateActionOutput {
            locking_script: hex::decode("76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac")
                .unwrap(),
            satoshis: 1_000,
            output_description: "payment".to_string(),
            basket: None,
            custom_instructions: None,
            tags: None,
        }]),
        lock_time: None,
        version: None,
        labels: None,
        options: Some(CreateActionOptions {
            sign_and_process: Some(true),
            accept_delayed_broadcast: Some(false),
            ..Default::default()
        }),
    }
}

/// Give synthetic funding a complete proof instead of relying on an
/// incomplete coinbase stub being accepted as ancestry.
async fn prove_funding(storage: &StorageSqlx, tx: &Transaction) {
    use crate::test_support::TestChainTracker;
    use bsv_sdk::transaction::MerklePath;
    let txid = tx.id();
    // Past mainnet Genesis (620,538): since bsv-rs 0.9.0-beta.4 (#452) a
    // spend height before it is not judged and the signer refuses.
    let height = 900_800;
    let mut tracker = TestChainTracker::new(height + 100);
    tracker.add_root(height, txid.clone());
    storage.set_chain_tracker(Arc::new(tracker)).await;
    let now = Utc::now();
    let mut write = storage.write_tx().await.unwrap();
    let proven: i64 = sqlx::query_scalar(
        "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, raw_tx, created_at, updated_at) \
         VALUES (?, ?, 0, ?, ?, ?, ?, ?, ?) RETURNING proven_tx_id",
    )
    .bind(&txid)
    .bind(height as i64)
    .bind("bb".repeat(32))
    .bind(&txid)
    .bind(MerklePath::from_coinbase_txid(txid.parse().unwrap(), height).to_binary().unwrap())
    .bind(tx.to_binary())
    .bind(now)
    .bind(now)
    .fetch_one(&mut *write)
    .await
    .unwrap();
    write.commit().await.unwrap();
    sqlx::query("UPDATE transactions SET proven_tx_id = ? WHERE txid = ?")
        .bind(proven)
        .bind(&txid)
        .write_on(storage)
        .await
        .unwrap();
}

/// The wallet's one coin: the change output of an internalized transaction
/// P whose immediate post the broadcaster refused, as the toolbox 0.7.4
/// leaves it (`internalizeAction` answered `accepted`; P `unproven`; its
/// request `unsent` with the `immediateBroadcastHint` on its history; the
/// output spendable). Returns (storage, root key, P's txid, the coin).
async fn refused_coin() -> (StorageSqlx, PrivateKey, String, i64) {
    let root = PrivateKey::random();
    let identity = root.public_key().to_hex();
    let (storage, user_id, basket) = storage_for(&identity).await;
    let sk = ProtoWallet::new(Some(root.clone()))
        .key_deriver()
        .derive_private_key(
            &Protocol::new(SecurityLevel::Counterparty, BRC29_PROTOCOL),
            &format!("{} {}", PREFIX, SUFFIX),
            &Counterparty::Self_,
        )
        .unwrap();
    let mut lock = vec![0x76, 0xa9, 0x14];
    lock.extend_from_slice(&hash160(&sk.public_key().to_compressed()));
    lock.extend([0x88, 0xac]);
    // G: a completed transaction of a stranger's, whose output P spends.
    let grand = Transaction::with_params(
        1,
        vec![TransactionInput {
            source_transaction: None,
            source_txid: Some("00".repeat(32).parse().unwrap()),
            source_output_index: 0xffff_ffff,
            unlocking_script: Some(UnlockingScript::from_hex("00").unwrap()),
            unlocking_script_template: None,
            sequence: 0xffff_ffff,
            ..Default::default()
        }],
        vec![TransactionOutput {
            satoshis: Some(100_500),
            locking_script: LockingScript::from_binary(
                &hex::decode("76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac").unwrap(),
            )
            .unwrap(),
            change: false,
        }],
        0,
    );
    let now = Utc::now();
    sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'completed', 'grand', 0, 0, 1, 0, 'a stranger''s', ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(grand.id())
    .bind(grand.to_binary())
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .unwrap();
    prove_funding(&storage, &grand).await;
    // P: the payment to us, spending G:0.
    let parent = Transaction::with_params(
        1,
        vec![TransactionInput {
            source_transaction: None,
            source_txid: Some(grand.id().parse().unwrap()),
            source_output_index: 0,
            unlocking_script: Some(UnlockingScript::from_hex("00").unwrap()),
            unlocking_script_template: None,
            sequence: 0xffff_ffff,
            ..Default::default()
        }],
        vec![TransactionOutput {
            satoshis: Some(100_000),
            locking_script: LockingScript::from_binary(&lock).unwrap(),
            change: false,
        }],
        0,
    );
    let p = parent.id();
    let p_row = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'unproven', 'internalized', 0, 100000, 1, 0, 'a payment', ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(&p)
    .bind(parent.to_binary())
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unsent', 1, ?, 0, '{}', ?, ?, ?)",
    )
    .bind(&p)
    .bind(
        serde_json::json!({"notes": [{
            "when": now.to_rfc3339(),
            "what": "immediateBroadcastHint",
            "outcome": "invalidTx",
            "attempts": 1,
            "words": ["ARC answered 465"],
            "nextReaskMinutes": 2
        }]})
        .to_string(),
    )
    .bind(parent.to_binary())
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .unwrap();
    let coin = sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, \
                              txid, type, spendable, change, derivation_prefix, derivation_suffix, \
                              provided_by, purpose, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, 100000, ?, ?, 'P2PKH', 1, 1, ?, ?, 'storage', 'change', 'a payment', ?, ?)",
    )
    .bind(user_id)
    .bind(p_row)
    .bind(basket)
    .bind(&lock)
    .bind(&p)
    .bind(PREFIX)
    .bind(SUFFIX)
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .unwrap()
    .last_insert_rowid();
    (storage, root, p, coin)
}

/// One broadcaster's 465 for a transaction (the toolbox's own witness's
/// shape, `tests/immediate_broadcast_hint_tests.rs` at 0.7.4).
fn refused_465() -> bsv_wallet_toolbox::PostBeefResult {
    bsv_wallet_toolbox::PostBeefResult {
        name: "arc".to_string(),
        status: "error".to_string(),
        txid_results: vec![bsv_wallet_toolbox::PostTxResultForTxid {
            txid: "ab".repeat(32),
            status: "465".to_string(),
            double_spend: false,
            orphan_mempool: false,
            competing_txs: None,
            data: Some("ARC answered 465".to_string()),
            service_error: false,
            holding: bsv_wallet_toolbox::services::Holding::DoesNotHold,
            block_hash: None,
            block_height: None,
            notes: vec![],
        }],
        error: None,
        notes: vec![],
    }
}

fn accepting() -> MockWalletServices {
    MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![
            bsv_wallet_toolbox::services::mock::success_post_beef_result("arc", &[]),
        ]))
        .build()
}

/// RED at 0.7.2: the coin of a transaction no broadcaster took and no status
/// source holds is selected, and the spend is posted behind it. The rule
/// (`Reask.spend`): it is not selected until a status source holds its
/// transaction; with no other coin the spend is refused for funds.
#[tokio::test]
async fn a_coin_whose_transaction_drew_an_immediate_refusal_is_not_selected() {
    let (storage, root, p, coin) = refused_coin().await;
    crate::spend_guard::run(&storage).await.unwrap();
    let wallet = Wallet::new(Some(root), storage, accepting()).await.unwrap();
    let outcome = wallet
        .create_action(pay_args(), Some("witness.local"))
        .await;
    assert!(
        outcome.is_err(),
        "the refused coin was selected: {:?}",
        outcome.map(|r| r.txid.map(|t| t.to_string()))
    );
    let error = outcome.unwrap_err();
    assert!(
        matches!(
            error,
            bsv_sdk::Error::WalletRefusal {
                class: bsv_sdk::WalletRefusalClass::InsufficientFunds,
                ..
            }
        ),
        "{error}"
    );
    let (spendable, spent_by): (i64, Option<i64>) =
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
            .bind(coin)
            .fetch_one(wallet.storage().pool())
            .await
            .unwrap();
    assert_eq!((spendable, spent_by), (0, None), "held, not spent");
    assert_eq!(
        tx_status(wallet.storage(), &p).await,
        "unproven",
        "no word written"
    );
}

/// The other way: a status source holds P (the toolbox's send-waiting pass
/// reads the status sources and promotes the request to `unmined`); the
/// guard releases the coin and the same spend selects it.
#[tokio::test]
async fn the_same_coin_is_selected_once_a_status_source_holds_its_transaction() {
    let (storage, root, p, coin) = refused_coin().await;
    crate::spend_guard::run(&storage).await.unwrap();
    assert_eq!(output_state(&storage, coin).await.0, 0, "held");

    let holding = Arc::new(
        MockWalletServices::builder()
            .post_beef_response(MockResponse::Success(vec![refused_465()]))
            .get_status_for_txids_response(MockResponse::Success(GetStatusForTxidsResult {
                name: "mock".to_string(),
                status: "success".to_string(),
                error: None,
                results: vec![TxStatusDetail {
                    txid: p.clone(),
                    status: "known".to_string(),
                    depth: None,
                    merkle_path: None,
                    block_height: None,
                    block_hash: None,
                }],
            }))
            .build(),
    );
    WalletStorageProvider::set_services(&storage, holding.clone());
    sqlx::query("UPDATE proven_tx_reqs SET updated_at = ? WHERE txid = ?")
        .bind(Utc::now() - chrono::Duration::days(1))
        .bind(&p)
        .write_on(&storage)
        .await
        .unwrap();
    bsv_wallet_toolbox::MonitorStorage::send_waiting_transactions(
        &storage,
        std::time::Duration::ZERO,
    )
    .await
    .unwrap();
    let req: String = sqlx::query_scalar("SELECT status FROM proven_tx_reqs WHERE txid = ?")
        .bind(&p)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(req, "unmined", "a status source holds it");

    crate::spend_guard::run(&storage).await.unwrap();
    let wallet = Wallet::new(Some(root), storage, accepting()).await.unwrap();
    let result = wallet
        .create_action(pay_args(), Some("witness.local"))
        .await
        .expect("the coin is selectable again");
    let spent_by: Option<i64> =
        sqlx::query_scalar("SELECT spent_by FROM outputs WHERE output_id = ?")
            .bind(coin)
            .fetch_one(wallet.storage().pool())
            .await
            .unwrap();
    assert!(
        spent_by.is_some(),
        "spent by {:?}",
        result.txid.map(|t| t.to_string())
    );
}

// ---------------------------------------------------------------------------
// The served doors' word for a refused immediate post
// ---------------------------------------------------------------------------

/// The wallet's one coin: the change output of a completed parent.
async fn funded() -> (StorageSqlx, PrivateKey, String) {
    let root = PrivateKey::random();
    let identity = root.public_key().to_hex();
    let (storage, user_id, basket) = storage_for(&identity).await;
    let sk = ProtoWallet::new(Some(root.clone()))
        .key_deriver()
        .derive_private_key(
            &Protocol::new(SecurityLevel::Counterparty, BRC29_PROTOCOL),
            &format!("{} {}", PREFIX, SUFFIX),
            &Counterparty::Self_,
        )
        .unwrap();
    let mut lock = vec![0x76, 0xa9, 0x14];
    lock.extend_from_slice(&hash160(&sk.public_key().to_compressed()));
    lock.extend([0x88, 0xac]);
    let parent = Transaction::with_params(
        1,
        vec![TransactionInput {
            source_transaction: None,
            source_txid: Some("00".repeat(32).parse().unwrap()),
            source_output_index: 0xffff_ffff,
            unlocking_script: Some(UnlockingScript::from_hex("00").unwrap()),
            unlocking_script_template: None,
            sequence: 0xffff_ffff,
            ..Default::default()
        }],
        vec![TransactionOutput {
            satoshis: Some(100_000),
            locking_script: LockingScript::from_binary(&lock).unwrap(),
            change: false,
        }],
        0,
    );
    let p = parent.id();
    let now = Utc::now();
    let p_row = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'completed', 'parent', 0, 100000, 1, 0, 'parent', ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(&p)
    .bind(parent.to_binary())
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .unwrap()
    .last_insert_rowid();
    prove_funding(&storage, &parent).await;
    sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, \
                              txid, type, spendable, change, derivation_prefix, derivation_suffix, \
                              provided_by, purpose, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, 100000, ?, ?, 'P2PKH', 1, 1, ?, ?, 'storage', 'change', 'funding', ?, ?)",
    )
    .bind(user_id)
    .bind(p_row)
    .bind(basket)
    .bind(&lock)
    .bind(&p)
    .bind(PREFIX)
    .bind(SUFFIX)
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .unwrap();
    (storage, root, p)
}

/// RED at 0.7.2 (the toolbox 0.7.3): a 465 on the immediate post failed the
/// transaction, released its inputs and returned "Transaction broadcast
/// failed", which the served door answered 502 `BROADCAST_REJECTED`, "the
/// tx is already failed and its inputs released". At the toolbox 0.7.4 the
/// post's refusal is a hint: the txid with `sending`, and the door's word
/// is `built` with the toolbox's hint, the inputs `locked`; nothing is
/// released.
#[tokio::test]
async fn a_refused_create_action_is_answered_with_the_word_built_and_its_hint() {
    let (storage, root, parent) = funded().await;
    let wallet = Wallet::new(
        Some(root),
        storage,
        MockWalletServices::builder()
            .post_beef_response(MockResponse::Success(vec![refused_465()]))
            .build(),
    )
    .await
    .unwrap();
    let result = wallet
        .create_action(pay_args(), Some("witness.local"))
        .await
        .expect("a broadcaster's refusal is not an error");
    let txid = result.txid.expect("the txid");
    assert!(crate::server::broadcast_follow_up::sending(
        result.send_with_results.as_deref(),
        &txid
    ));
    let word = crate::server::post_word::post_word(
        wallet.storage(),
        wallet.identity_key(),
        &txid.to_string(),
    )
    .await
    .expect("the door's word");
    assert_eq!(
        (word.word, word.request.as_str(), word.inputs),
        ("built", "unsent", "locked")
    );
    assert_eq!(word.hint.as_ref().unwrap()["outcome"], "invalidTx");
    let json = serde_json::to_value(&word).unwrap();
    assert_eq!(json["word"], "built");
    assert!(json["hint"]["nextReaskMinutes"].is_number());
    // Nothing released: the funding coin stays locked by the transaction.
    let (spendable, spent_by): (i64, Option<i64>) =
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE txid = ? AND vout = 0")
            .bind(&parent)
            .fetch_one(wallet.storage().pool())
            .await
            .unwrap();
    assert_eq!(spendable, 0);
    assert!(spent_by.is_some());
}

// ---------------------------------------------------------------------------
// A retire root on one broadcaster's refusal, and a fault counted as absence
// ---------------------------------------------------------------------------

/// T (`t_status`, its request `unsent`: no broadcaster's accepting word
/// anywhere) spends G's coin, and the broadcast memory holds one
/// broadcaster's `rejected` row for it. The status service does not know T
/// and the explorers list G's coin unspent (the toolbox's mock services).
async fn refused_once(t: &str, t_status: &str) -> (StorageSqlx, i64, i64) {
    let (storage, coin, t_row) = spent_coin_fixture(t, t_status, "unsent").await;
    storage
        .record_broadcast_status(t, PROVIDER_ARCADE_V2, BROADCAST_STATUS_REJECTED)
        .await
        .unwrap();
    (storage, coin, t_row)
}

/// T still holds its word `status` and G's coin stays locked by T.
async fn assert_kept(storage: &StorageSqlx, t: &str, status: &str, coin: i64, t_row: i64) {
    assert_eq!(tx_status(storage, t).await, status, "{status}: T's word");
    let state = output_state(storage, coin).await;
    assert_eq!(state, (0, Some(t_row)), "{status}: G's coin stays locked");
}

/// A retired T: `failed`, G's coin `coin_state`, and its raw bytes kept on
/// its transaction row and its request.
async fn assert_retired_with_its_bytes(storage: &StorageSqlx, t: &str, coin: (i64, i64)) {
    assert_eq!(tx_status(storage, t).await, "failed");
    assert_eq!(output_state(storage, coin.0).await.0, coin.1, "G's coin");
    for table in ["transactions", "proven_tx_reqs"] {
        let raw: Option<Vec<u8>> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT raw_tx FROM {table} WHERE txid = ?"
        )))
        .bind(t)
        .fetch_one(storage.pool())
        .await
        .unwrap();
        assert_eq!(raw, Some(vec![1, 0, 0, 0]), "{table}: the bytes kept");
    }
}

/// `reconcile-broadcasts --execute` over a broadcaster answering
/// `broadcaster` and a chain index answering `chain` (none configured when
/// `None`), with the toolbox's mock services.
async fn by_hand(
    storage: &StorageSqlx,
    coins: RefusedPaymentCoins,
    broadcaster: (StatusCode, &'static str),
    chain: Option<(StatusCode, &'static str)>,
) -> crate::broadcast_reconcile::ReconcileBroadcastsReport {
    let broadcaster = answering(broadcaster.0, broadcaster.1).await;
    let chain = match chain {
        Some((code, body)) => Some(answering(code, body).await),
        None => None,
    };
    let verifier = BroadcastVerifier::explicit(true, &broadcaster, chain.as_deref());
    let opts = ReconcileOptions {
        execute: true,
        ..ReconcileOptions::for_command(true, 20, 30, None, coins)
    };
    let report = run_pass(storage, &MockWalletServices::new(), &verifier, &opts)
        .await
        .unwrap();
    println!("{}", report.summary(true));
    report
}

/// The value before the hold: a refused payment is retired, its inputs
/// returned on their rules.
const RELEASE_COINS: RefusedPaymentCoins = RefusedPaymentCoins::Release;

/// `cleanup-abandoned` under the default, `hold`.
const HOLD: Holding = Holding::new(RefusedPaymentCoins::Hold, Road::CleanupAbandoned);

/// `cleanup-abandoned` under `release`, the value before the hold.
const CLEANUP_RELEASE: Holding = Holding::new(RefusedPaymentCoins::Release, Road::CleanupAbandoned);

/// The daemon's ticker under the default, `hold`.
const TICKER: Holding = Holding::new(RefusedPaymentCoins::Hold, Road::Daemon);

const REJECTED_WORD: (StatusCode, &str) = (StatusCode::OK, r#"{"txid":"x","txStatus":"REJECTED"}"#);
const NO_RECORD: (StatusCode, &str) = (
    StatusCode::NOT_FOUND,
    r#"{"error":"transaction not found"}"#,
);

/// The served sweep (`serve`'s pass and the daemon's ticker) with one
/// broadcaster's `rejected` memory row on T, `unproven` and `sending`. The
/// sweep reads no chain index, so it holds no absence: the row is a hint,
/// kept on record, and T is not a retire root. T keeps its word and G's coin
/// stays locked by T.
#[tokio::test]
async fn the_served_sweep_retires_nothing_on_one_broadcasters_rejected_row() {
    for (t, status) in [("f1".repeat(32), "unproven"), ("f2".repeat(32), "sending")] {
        let (storage, coin, t_row) = refused_once(&t, status).await;
        let sweep = run_sweep(
            &storage,
            &MockWalletServices::new(),
            true,
            (30, &crate::tracker_host::TickOptions::default()),
        )
        .await
        .unwrap();
        let retired = sweep
            .poison
            .iter()
            .filter(|r| r.outcome == PoisonOutcome::Retired);
        assert_eq!(retired.count(), 0, "{status}: retired");
        assert_kept(&storage, &t, status, coin, t_row).await;
        let row = storage.broadcast_status_of(&t, PROVIDER_ARCADE_V2).await;
        let kept = row.unwrap().map(|r| r.status);
        assert_eq!(
            kept.as_deref(),
            Some(BROADCAST_STATUS_REJECTED),
            "kept on record"
        );
    }
}

/// `reconcile-broadcasts --execute` with the same `rejected` row on T, and
/// a probe that finds no definitive absence: the broadcaster has no record
/// of T (a JSON 404) and the chain index could not look (a 503). T is not
/// retired and G's coin stays locked.
#[tokio::test]
async fn the_by_hand_pass_retires_nothing_on_one_broadcasters_rejected_row() {
    for (t, status) in [("f3".repeat(32), "unproven"), ("f4".repeat(32), "sending")] {
        let (storage, coin, t_row) = refused_once(&t, status).await;
        let busy = (StatusCode::SERVICE_UNAVAILABLE, r#"{"error":"busy"}"#);
        let report = by_hand(
            &storage,
            crate::config::DEFAULT_REFUSED_PAYMENT_COINS,
            NO_RECORD,
            Some(busy),
        )
        .await;
        assert_eq!(report.retired_txids(), Vec::<String>::new(), "{status}");
        assert_kept(&storage, &t, status, coin, t_row).await;
        assert_no_hold(&storage, &t).await;
    }
}

/// No hold on record for T: one provider's word, or a fault, opens none.
async fn assert_no_hold(storage: &StorageSqlx, t: &str) {
    assert!(
        !crate::refusal_hold::is_held(storage.pool(), t)
            .await
            .unwrap(),
        "no hold opened"
    );
    assert!(
        crate::refusal_hold::open_holds(storage.pool())
            .await
            .unwrap()
            .is_empty(),
        "no hold on record"
    );
}

/// The control: the same T, with the definitive absence present (the
/// broadcaster's own REJECTED and the chain index's clean 404). Under
/// `release` the by-hand pass retires T and G's coin comes back on the
/// explorers' word. The retired T keeps its raw bytes, on its transaction
/// row and its request. T10 of the hold plan, the control of T9 (under
/// `hold` the same T is held).
#[tokio::test]
async fn the_by_hand_pass_retires_on_the_definitive_absence_and_keeps_the_bytes_under_release() {
    for (t, status) in [("f5".repeat(32), "unproven"), ("f6".repeat(32), "sending")] {
        let (storage, coin, _) = refused_once(&t, status).await;
        let report = by_hand(&storage, RELEASE_COINS, REJECTED_WORD, Some(NO_RECORD)).await;
        assert_eq!(report.retired_txids(), vec![t.clone()], "{status}");
        assert_retired_with_its_bytes(&storage, &t, (coin, 1)).await;
    }
}

/// A STATUS DOCUMENT THAT NAMES ANOTHER TRANSACTION, OR NONE, ENDS NOTHING: the
/// broadcaster answers with a refusal that is not about T, and the chain index
/// with a clean 404. Under `release`, where the same document about T retires it,
/// the follow-up of its post, the pass and `cleanup-abandoned` each leave it.
#[tokio::test]
async fn a_refusal_of_another_transaction_retires_nothing_on_any_road() {
    let ours = "f7".repeat(32);
    for (body, own) in [
        (r#"{"txid":"0c0c","txStatus":"REJECTED"}"#, false),
        (r#"{"txStatus":"REJECTED"}"#, false),
        (REJECTED_WORD.1, true),
    ] {
        for road in ["follow-up", "pass", "cleanup"] {
            let (storage, coin, _) = refused_once(&ours, "sending").await;
            let broadcaster = answering(StatusCode::OK, body).await;
            let index = answering(NO_RECORD.0, NO_RECORD.1).await;
            let verifier = &BroadcastVerifier::explicit(true, &broadcaster, Some(&index));
            match road {
                "follow-up" => {
                    let report = verifier.verify_report(&ours).await;
                    let tick = crate::tracker_host::TickOptions {
                        refused_coins: RELEASE_COINS,
                        ..cleanup_beaten::tick()
                    };
                    let services = MockWalletServices::new();
                    crate::server::broadcast_follow_up::apply_presence_report(
                        &storage,
                        &services,
                        &tick,
                        &ours,
                        &[],
                        &report,
                    )
                    .await;
                }
                "pass" => {
                    let said = (StatusCode::OK, body);
                    by_hand(&storage, RELEASE_COINS, said, Some(NO_RECORD)).await;
                }
                _ => {
                    reconcile_with(
                        &storage,
                        Holding::new(RELEASE_COINS, Road::CleanupAbandoned),
                        0,
                        30,
                        true,
                        |txid: String| async move { verifier.verify_report(&txid).await },
                        |_source, _vout| async { InputSpend::Unspent },
                    )
                    .await
                    .unwrap();
                }
            }
            let status = tx_status(&storage, &ours).await;
            let expected = if own { "failed" } else { "sending" };
            assert_eq!(status, expected, "{road}: {body}");
            let on = output_state(&storage, coin).await.0;
            assert!(own || on == 0, "{road}: {body}: its coin is on offer");
            assert_no_hold(&storage, &ours).await;
        }
    }
}

/// The served control: under `release` the follow-up's definitive absence
/// on the same T retires it, whatever its post's answers were (here the
/// store records none). G's coin stays locked by T for the locked-input
/// re-check, and the retired T keeps its bytes. Under `hold` the same T is
/// held (`unanswered_post`).
#[tokio::test]
async fn the_served_follow_up_retires_on_the_definitive_absence_and_keeps_the_bytes_under_release()
{
    let t = "f7".repeat(32);
    let (storage, coin, _) = refused_once(&t, "sending").await;
    let release = crate::tracker_host::TickOptions {
        refused_coins: RELEASE_COINS,
        ..Default::default()
    };
    unanswered_post::follow_up(&storage, &t, &release).await;
    assert_retired_with_its_bytes(&storage, &t, (coin, 0)).await;
}

/// `reconcile-broadcasts --execute` on T (`sending`, no memory row) whose
/// broadcaster answers REJECTED while the chain index could not be read: a
/// 503, a 429, or no chain index configured. A fault is not an answer, so
/// no clean absence completes the refusal: T is not retired, G's coin stays
/// locked, and T is not named fatal.
#[tokio::test]
async fn the_by_hand_pass_counts_no_faulted_chain_index_toward_absence() {
    let could_not_look = r#"{"error":"could not look"}"#;
    for chain in [
        Some((StatusCode::SERVICE_UNAVAILABLE, could_not_look)),
        Some((StatusCode::TOO_MANY_REQUESTS, could_not_look)),
        None,
    ] {
        let t = "f8".repeat(32);
        let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
        let report = by_hand(
            &storage,
            crate::config::DEFAULT_REFUSED_PAYMENT_COINS,
            REJECTED_WORD,
            chain,
        )
        .await;
        assert_eq!(report.retired_txids(), Vec::<String>::new(), "{chain:?}");
        assert!(report.fatal.is_empty(), "{chain:?}: named fatal");
        assert_eq!(report.refusal_hints, vec![t.clone()], "{chain:?}: a hint");
        assert_kept(&storage, &t, "sending", coin, t_row).await;
    }
}

// ---------------------------------------------------------------------------
// The hold default at places 1 and 2 (T9 to T15 of the hold plan): a refused
// payment's inputs stay held until a proof or the operator's act ends the
// hold
// ---------------------------------------------------------------------------

/// The reason places 1 and 2 record for the definitive absence.
const ABSENT: &str = "refused by the broadcaster, absent from every chain index";

/// T keeps its word `status`, G's coin stays spent by T, and T's hold is open.
async fn assert_held(storage: &StorageSqlx, t: &str, status: &str, coin: i64, t_row: i64) {
    assert!(
        crate::refusal_hold::is_held(storage.pool(), t)
            .await
            .unwrap(),
        "{status}: T's hold is open"
    );
    assert_kept(storage, t, status, coin, t_row).await;
}

/// `ended_by` of T's hold row.
async fn ended_by(storage: &StorageSqlx, t: &str) -> Option<String> {
    sqlx::query_scalar("SELECT ended_by FROM refusal_holds WHERE txid = ?")
        .bind(t)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// T9: `reconcile-broadcasts --execute` under `hold` on the definitive
/// absence (the broadcaster's own REJECTED and the chain index's clean 404)
/// opens a hold and retires nothing: T keeps its word, G's coin stays spent
/// by T, and the report counts `refusal_held=1`.
#[tokio::test]
async fn the_by_hand_pass_holds_on_the_definitive_absence_under_hold() {
    for (t, status) in [("91".repeat(32), "unproven"), ("92".repeat(32), "sending")] {
        let (storage, coin, t_row) = refused_once(&t, status).await;
        let report = by_hand(
            &storage,
            RefusedPaymentCoins::Hold,
            REJECTED_WORD,
            Some(NO_RECORD),
        )
        .await;
        assert_eq!(report.retired_txids(), Vec::<String>::new(), "{status}");
        let line = report.summary(true);
        assert!(line.contains(" refusal_held=1"), "{status}: {line}");
        assert_held(&storage, &t, status, coin, t_row).await;
    }
}

/// T11: `cleanup-abandoned --execute` under `hold` on the definitive absence
/// opens a hold: T is not abandoned, keeps its word, and G's coin stays
/// spent by T.
#[tokio::test]
async fn cleanup_holds_on_the_definitive_absence_under_hold() {
    let t = "93".repeat(32);
    let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
    let report = absent_pass(&storage, HOLD).await;
    assert!(report.abandoned.is_empty(), "{:?}", report.abandoned);
    assert_eq!(report.failed, 0);
    assert_eq!(report.held, vec![t.clone()]);
    let lines = crate::commands::cleanup_abandoned::held_lines(&report);
    assert_eq!(
        lines[1],
        format!("    hold (absent everywhere, and no broadcaster ever took it): {t}")
    );
    assert_held(&storage, &t, "sending", coin, t_row).await;
}

/// T13: the ticker asks a held row's presence once: over two ticks the
/// presence probe runs on the tick that opens the hold and never again,
/// while each input is asked its spend on both ticks.
#[tokio::test]
async fn the_ticker_probes_a_held_row_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let t = "94".repeat(32);
    let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
    let (probes, inputs) = (AtomicUsize::new(0), AtomicUsize::new(0));
    for _ in 0..2 {
        reconcile_with(
            &storage,
            TICKER,
            0,
            30,
            true,
            |_txid| {
                probes.fetch_add(1, Ordering::SeqCst);
                async { absent_everywhere() }
            },
            |_src, _vout| {
                inputs.fetch_add(1, Ordering::SeqCst);
                async { InputSpend::Unspent }
            },
        )
        .await
        .unwrap();
    }
    assert_eq!(probes.load(Ordering::SeqCst), 1, "the presence probe");
    assert_eq!(inputs.load(Ordering::SeqCst), 2, "the input-spend question");
    assert_held(&storage, &t, "sending", coin, t_row).await;
}

/// T14 (change 1): T's hold is open, the setting is `release`, and the
/// definitive absence is read again: neither place 1 nor place 2 retires
/// it, each names it held, and G's coin stays spent by T.
#[tokio::test]
async fn an_open_hold_is_never_retired_under_release() {
    let t = "96".repeat(32);
    let (storage, coin, t_row) = refused_once(&t, "sending").await;
    let now = Utc::now().timestamp();
    let opened = crate::refusal_hold::open(&storage, &t, Road::Daemon, ABSENT, now).await;
    assert!(opened.unwrap().is_some());
    let report = by_hand(&storage, RELEASE_COINS, REJECTED_WORD, Some(NO_RECORD)).await;
    assert_eq!(report.retired_txids(), Vec::<String>::new());
    assert_eq!(report.held_open, vec![t.clone()], "place 1");
    let report = absent_pass(&storage, CLEANUP_RELEASE).await;
    assert!(report.dead_txids().is_empty(), "{:?}", report.dead_txids());
    assert_eq!(report.held_open, vec![t.clone()], "place 2");
    assert_held(&storage, &t, "sending", coin, t_row).await;
}

/// T's hold ended `proof` at `ended`, its payment still not `completed`.
async fn a_hold_ended_on_a_proof(storage: &StorageSqlx, t: &str, ended: i64) {
    let opened = crate::refusal_hold::open(storage, t, Road::Daemon, ABSENT, ended - 60).await;
    assert!(opened.unwrap().is_some());
    let by = crate::refusal_hold::EndedBy::Proof;
    assert!(crate::refusal_hold::end_hold(storage, t, by, ended)
        .await
        .unwrap());
}

/// Row (2): a hold that ended on a proof, when that proof no longer stands
/// (the payment not `completed`, the tracker's reading not offered), is
/// opened again on the definitive absence under `hold`, at place 1 and at
/// place 2: the same row, its end cleared, `refusal_held` carrying
/// `reopened = true` and the earlier end's hour; the payment is not retired.
#[tokio::test]
async fn a_hold_ended_on_a_proof_is_opened_again_when_its_payment_is_definitively_absent() {
    let ended = Utc::now().timestamp() - 600;
    for place in [1, 2] {
        let t = if place == 1 { "a5" } else { "a6" }.repeat(32);
        let (storage, coin, t_row) = refused_once(&t, "sending").await;
        a_hold_ended_on_a_proof(&storage, &t, ended).await;
        let (markers, _guard) = crate::test_support::Markers::capture();
        if place == 1 {
            let hold = RefusedPaymentCoins::Hold;
            let report = by_hand(&storage, hold, REJECTED_WORD, Some(NO_RECORD)).await;
            assert_eq!(report.retired_txids(), Vec::<String>::new(), "place 1");
            assert_eq!(report.refusal_held, vec![t.clone()], "place 1");
        } else {
            let report = absent_pass(&storage, HOLD).await;
            assert!(report.dead_txids().is_empty(), "{:?}", report.dead_txids());
            assert_eq!(report.held, vec![t.clone()], "place 2");
        }
        assert_held(&storage, &t, "sending", coin, t_row).await;
        assert_eq!(
            ended_by(&storage, &t).await,
            None,
            "place {place}: its end cleared"
        );
        let lines = markers.named("refusal_held");
        assert_eq!(lines.len(), 1, "place {place}: {lines:?}");
        let field = |name: &str| lines[0].fields.get(name).cloned();
        assert_eq!(field("reopened").as_deref(), Some("true"), "place {place}");
        assert_eq!(
            field("earlier_end"),
            Some(ended.to_string()),
            "place {place}"
        );
    }
}

/// Row (2)'s control: under `release` such a payment is retired as before,
/// at both places; and a row ended `operator` is never opened again.
#[tokio::test]
async fn a_hold_ended_on_a_proof_is_not_opened_again_under_release() {
    let ended = Utc::now().timestamp() - 600;
    let t = "a7".repeat(32);
    let (storage, coin, _) = refused_once(&t, "sending").await;
    a_hold_ended_on_a_proof(&storage, &t, ended).await;
    let report = by_hand(&storage, RELEASE_COINS, REJECTED_WORD, Some(NO_RECORD)).await;
    assert_eq!(
        report.retired_txids(),
        std::slice::from_ref(&t),
        "place 1: retired as before"
    );
    assert_retired_with_its_bytes(&storage, &t, (coin, 1)).await;
    let t = "a8".repeat(32);
    let (storage, _, _) = spent_coin_fixture(&t, "sending", "unsent").await;
    a_hold_ended_on_a_proof(&storage, &t, ended).await;
    let report = absent_pass(&storage, CLEANUP_RELEASE).await;
    assert_eq!(report.abandoned, vec![t.clone()], "place 2");
    let t = "a9".repeat(32);
    let (storage, _, _) = spent_coin_fixture(&t, "sending", "unsent").await;
    let opened = crate::refusal_hold::open(&storage, &t, Road::Daemon, ABSENT, ended - 60).await;
    assert!(opened.unwrap().is_some());
    let by = crate::refusal_hold::EndedBy::Operator;
    assert!(crate::refusal_hold::end_hold(&storage, &t, by, ended)
        .await
        .unwrap());
    let report = absent_pass(&storage, HOLD).await;
    assert!(
        report.held.is_empty(),
        "an operator's end is never opened again"
    );
    assert_eq!(ended_by(&storage, &t).await.as_deref(), Some("operator"));
}
