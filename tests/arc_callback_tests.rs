//! Integration tests for the daemon's `POST /arc-callback` webhook route
//! (ARC/Arcade proof delivery straight into wallet storage).
//!
//! All vectors are synthetic: random throwaway keys, coinbase-style BUMPs
//! validated against a TestChainTracker. No network, no funded wallets.

#[path = "../src/test_support/chain_tracker.rs"]
mod chain_tracker;
use bsv_wallet_toolbox::WriteOne;
use chain_tracker::TestChainTracker;

#[path = "../src/test_support/tx.rs"]
#[allow(dead_code)]
mod tx;

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::transaction::MerklePath;
use bsv_wallet_cli::arc_ingest::PROOF_NOT_ACCEPTED;
use bsv_wallet_cli::server::{self, ServerConfig};
use bsv_wallet_toolbox::{
    Chain, Services, ServicesOptions, StorageSqlx, Wallet, WalletStorageWriter,
};
use reqwest::Client;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tempfile::TempDir;

const CB_TOKEN: &str = "0123456789abcdef0123456789abcdef";
const WALLET_BEARER: &str = "wallet-bearer-secret";

/// Four bytes that are no transaction: the seed of a cell that stores no
/// proof, where the bytes are never read.
const PLACEHOLDER: &[u8] = &[1, 0, 0, 0];

/// A transaction built by hand, distinct by `tag`, and its txid: the bytes
/// a cell that stores a proof seeds under the txid they hash to.
fn built(tag: u8) -> (Vec<u8>, String) {
    let raw = tx::raw_tx(
        &[(&format!("{tag:02x}").repeat(32), 0)],
        &[(1_000, vec![0x51])],
    );
    let txid = tx::txid_of(&raw);
    (raw, txid)
}

/// Spin up a server with a callback token + wallet bearer auth configured.
/// Returns (base_url, client, sqlite pool for direct verification, tempdir).
async fn setup_with_callback(
    chain_tracker: Option<Arc<dyn bsv_sdk::transaction::ChainTracker>>,
    seed: Option<(&str, &[u8], &str, &str)>, // (txid, raw_tx, req_status, tx_status)
) -> (String, Client, sqlx::SqlitePool, TempDir) {
    let tmp = TempDir::new().expect("temp dir");
    let db_path = tmp.path().join("test.db");

    let storage = StorageSqlx::open(db_path.to_str().unwrap())
        .await
        .expect("open db");

    let key = PrivateKey::random();
    let identity_key = key.public_key().to_hex();
    storage
        .migrate("bsv-wallet-test", &identity_key)
        .await
        .expect("migrate db");
    storage.make_available().await.expect("make available");
    // The proof LAG gate is closed on a fresh database; these tests pin the
    // webhook and SSE ingest itself, so the gate is open here (the toolbox
    // pins the deferral).
    bsv_wallet_toolbox::MonitorStorage::set_max_acceptable_proof_height(&storage, u32::MAX)
        .await
        .expect("open the proof gate");

    if let Some(tracker) = chain_tracker {
        storage.set_chain_tracker(tracker).await;
    }

    // Keep a pool handle for post-request verification.
    let pool = storage.pool().clone();

    if let Some((txid, raw_tx, req_status, tx_status)) = seed {
        let (user, _) = storage
            .find_or_insert_user(&identity_key)
            .await
            .expect("user");
        let now = chrono::Utc::now();
        sqlx::query(
            r#"
            INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at)
            VALUES (?, ?, 0, '{}', 0, '{}', ?, ?, ?)
            "#,
        )
        .bind(txid)
        .bind(req_status)
        .bind(raw_tx)
        .bind(now)
        .bind(now)
        .write_on(&storage)
        .await
        .expect("seed req");
        sqlx::query(
            r#"
            INSERT INTO transactions (user_id, txid, status, reference, description, satoshis,
                                      version, lock_time, raw_tx, is_outgoing, created_at, updated_at)
            VALUES (?, ?, ?, 'ref-arc-cb', 'arc callback test', -500, 1, 0, ?, 1, ?, ?)
            "#,
        )
        .bind(user.user_id)
        .bind(txid)
        .bind(tx_status)
        .bind(raw_tx)
        .bind(now)
        .bind(now)
        .write_on(&storage)
        .await
        .expect("seed tx");
    }

    let services =
        Services::with_options(Chain::Main, ServicesOptions::mainnet()).expect("services");
    let wallet = Wallet::new(Some(key), storage, services)
        .await
        .expect("wallet");

    let state = server::make_wallet_state(wallet);
    let config = ServerConfig {
        auth_token: Some(WALLET_BEARER.to_string()),
        callback_token: Some(CB_TOKEN.to_string()),
        ..Default::default()
    };
    let app = server::make_router(state, config);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr: SocketAddr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });

    (format!("http://{}", addr), Client::new(), pool, tmp)
}

async fn req_status(pool: &sqlx::SqlitePool, txid: &str) -> String {
    let (s,): (String,) = sqlx::query_as("SELECT status FROM proven_tx_reqs WHERE txid = ?")
        .bind(txid)
        .fetch_one(pool)
        .await
        .expect("req status");
    s
}

async fn tx_status(pool: &sqlx::SqlitePool, txid: &str) -> String {
    let (s,): (String,) = sqlx::query_as("SELECT status FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(pool)
        .await
        .expect("tx status");
    s
}

#[tokio::test]
async fn rejects_missing_and_wrong_token() {
    let (base, client, _pool, _tmp) = setup_with_callback(None, None).await;
    let payload = json!({"txid": "aa".repeat(32), "txStatus": "SEEN_ON_NETWORK"});

    // No token at all → 401.
    let resp = client
        .post(format!("{base}/arc-callback"))
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    // Wrong bearer → 401.
    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", "Bearer wrong-token")
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    // The WALLET bearer must NOT open the callback route.
    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {WALLET_BEARER}"))
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);
}

#[tokio::test]
async fn exempt_from_wallet_bearer_and_accepts_both_token_headers() {
    let txid = "e".repeat(64);
    let (base, client, pool, _tmp) =
        setup_with_callback(None, Some((&txid, PLACEHOLDER, "sending", "sending"))).await;

    // Authorization: Bearer <callback-token> (ARC webhook convention), and
    // NO wallet bearer — proves the route is exempt from wallet auth.
    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({"txid": txid, "txStatus": "SEEN_ON_NETWORK"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], true);

    // Spendability transition applied.
    assert_eq!(req_status(&pool, &txid).await, "unmined");
    assert_eq!(tx_status(&pool, &txid).await, "unproven");

    // X-CallbackToken header also accepted (status now already unmined —
    // idempotent StatusIgnored, still 200).
    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("X-CallbackToken", CB_TOKEN)
        .json(&json!({"txid": txid, "txStatus": "SEEN_ON_NETWORK"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
}

/// A pushed DOUBLE_SPEND_ATTEMPTED is a broadcaster's word, so a hint
/// (bsv-stack-lean #66, the toolbox from 0.7.4): the route answers 200, the
/// word goes on the request's history, and the transaction keeps its word.
/// Only a competitor's proof checked against our headers writes
/// `doubleSpend`. Until the toolbox 0.7.3 this push wrote req `doubleSpend`
/// and tx `failed`.
#[tokio::test]
async fn a_pushed_double_spend_word_is_a_hint_that_writes_no_word() {
    let txid = "d".repeat(64);
    let (base, client, pool, _tmp) =
        setup_with_callback(None, Some((&txid, PLACEHOLDER, "unmined", "unproven"))).await;

    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({"txid": txid, "txStatus": "DOUBLE_SPEND_ATTEMPTED"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    assert_eq!(req_status(&pool, &txid).await, "unmined");
    assert_eq!(tx_status(&pool, &txid).await, "unproven");
    let (history,): (String,) = sqlx::query_as("SELECT history FROM proven_tx_reqs WHERE txid = ?")
        .bind(&txid)
        .fetch_one(&pool)
        .await
        .expect("req history");
    assert!(
        history.contains("broadcasterRefusalHint"),
        "the word is on the request's history: {history}"
    );
}

/// A refusal and a double spend pushed after a take (#746): the door answers
/// that nothing changed, the payment stays taken, and the broadcast memory
/// keeps each word under its own name, and the take beside it.
#[tokio::test]
async fn a_word_pushed_after_a_take_ends_nothing_and_keeps_its_own_name() {
    for (word, remembered) in [
        ("REJECTED", "rejected"),
        ("DOUBLE_SPEND_ATTEMPTED", "doubleSpend"),
    ] {
        let txid = "c".repeat(64);
        let (base, client, pool, _tmp) =
            setup_with_callback(None, Some((&txid, PLACEHOLDER, "unsent", "sending"))).await;
        for status in ["SEEN_ON_NETWORK", word] {
            let door = client
                .post(format!("{base}/arc-callback"))
                .header("Authorization", format!("Bearer {CB_TOKEN}"))
                .json(&json!({"txid": txid, "txStatus": status}));
            let answer = door.send().await.unwrap();
            assert_eq!(answer.status(), 200);
            let body: Value = answer.json().await.unwrap();
            let memory: Vec<(String, String)> = sqlx::query_as(
                "SELECT provider, status FROM broadcast_seen WHERE txid = ? ORDER BY provider",
            )
            .bind(&txid)
            .fetch_all(&pool)
            .await
            .unwrap();
            let (tx, req) = (
                tx_status(&pool, &txid).await,
                req_status(&pool, &txid).await,
            );
            println!("CALLBACK {status}: {body}; payment {tx}, request {req}; memory {memory:?}");
            assert_eq!((tx.as_str(), req.as_str()), ("unproven", "unmined"));
            let row = |by: &str, word: &str| (by.to_string(), word.to_string());
            let want = match status == word {
                true => vec![row("ArcadeV2", remembered), row("kept:ArcadeV2", "seen")],
                false => vec![row("ArcadeV2", "seen")],
            };
            assert_eq!(memory, want);
        }
    }
}

/// A one-transaction block's path for `txid` at `height` (its root is the
/// txid) and its bytes in hex, as the webhook carries them.
fn coinbase_bump(txid: &str, height: u32) -> (MerklePath, String) {
    let bump = MerklePath::from_coinbase_txid(txid.parse().unwrap(), height);
    let hex = hex::encode(bump.to_binary().expect("a one-leaf path writes"));
    (bump, hex)
}

#[tokio::test]
async fn mined_webhook_with_merkle_path_ingests_proof() {
    let (raw, txid) = built(0xa1);
    let height = 850_000u32;

    // Synthetic BUMP that validates: coinbase-style single-tx block, so the
    // computed root equals the txid; TestChainTracker knows that root.
    let (bump, bump_hex) = coinbase_bump(&txid, height);
    let root = bump.compute_root(Some(txid.parse().unwrap())).unwrap();
    let mut tracker = TestChainTracker::new(height + 1);
    tracker.add_root(height, root.to_string());

    let (base, client, pool, _tmp) = setup_with_callback(
        Some(Arc::new(tracker)),
        Some((&txid, &raw, "unmined", "unproven")),
    )
    .await;

    // Arcade MINED webhook payload: blockHash, blockHeight, merklePath.
    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({
            "txid": txid,
            "txStatus": "MINED",
            "blockHeight": height,
            "blockHash": "b".repeat(64),
            "merklePath": bump_hex,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["action"], "ProofIngested");

    // Proof stored, records completed.
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM proven_txs WHERE txid = ?")
        .bind(&txid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(req_status(&pool, &txid).await, "completed");
    assert_eq!(tx_status(&pool, &txid).await, "completed");
}

#[tokio::test]
async fn mined_webhook_with_bad_proof_is_rejected_not_stored() {
    let txid = "c".repeat(64);
    let height = 850_000u32;

    // Tracker knows a DIFFERENT root — proof must be rejected.
    let (_, bump_hex) = coinbase_bump(&txid, height);
    let mut tracker = TestChainTracker::new(height + 1);
    tracker.add_root(height, "ff".repeat(32));

    let (base, client, pool, _tmp) = setup_with_callback(
        Some(Arc::new(tracker)),
        Some((&txid, PLACEHOLDER, "unmined", "unproven")),
    )
    .await;

    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({
            "txid": txid,
            "txStatus": "MINED",
            "blockHeight": height,
            "blockHash": "b".repeat(64),
            "merklePath": bump_hex,
        }))
        .send()
        .await
        .unwrap();
    // Request is well-formed and authenticated → 200, but the proof is
    // rejected and NOT stored.
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["action"]
        .as_str()
        .unwrap_or_default()
        .starts_with("ProofRejected"));

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM proven_txs WHERE txid = ?")
        .bind(&txid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "invalid proof must never be stored");
    assert_eq!(req_status(&pool, &txid).await, "unmined");
}

/// P0-1b (bsv-stack-lean #35): a wallet with no chain tracker
/// (`CHAINTRACKS_URL=off`) cannot check a proof's root, so the proof is
/// refused and not stored. The BUMP's root is in no header the wallet has;
/// before the toolbox's fix it was stored and the tx completed. Since P0-2c
/// the body goes whole to the toolbox's `apply_event`, which reports only
/// that the path was not stored; its warn log names the outcome.
#[tokio::test]
async fn mined_webhook_without_a_chain_tracker_is_refused_and_not_stored() {
    let txid = "d".repeat(64);
    let height = 850_000u32;
    let (_, bump_hex) = coinbase_bump(&txid, height);

    let (base, client, pool, _tmp) =
        setup_with_callback(None, Some((&txid, PLACEHOLDER, "unmined", "unproven"))).await;

    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({
            "txid": txid,
            "txStatus": "MINED",
            "blockHeight": height,
            "blockHash": "f".repeat(64),
            "merklePath": bump_hex,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    let action = body["action"].as_str().unwrap_or_default();
    assert_eq!(
        action,
        format!("ProofRejected({PROOF_NOT_ACCEPTED:?})"),
        "the refusal is answered, not swallowed"
    );

    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM proven_txs WHERE txid = ?")
        .bind(&txid)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "an unchecked proof is never stored");
    assert_eq!(req_status(&pool, &txid).await, "unmined");
    assert_eq!(tx_status(&pool, &txid).await, "unproven");
}

/// The relay poller's door (`ingest_arc_payload` called directly, no HTTP):
/// the same refusal, as the action it logs.
#[tokio::test]
async fn relay_ingest_without_a_chain_tracker_returns_the_refusal() {
    use bsv_wallet_cli::arc_ingest::{ingest_arc_payload, IngestAction};

    let tmp = TempDir::new().expect("temp dir");
    let storage = StorageSqlx::open(tmp.path().join("relay.db").to_str().unwrap())
        .await
        .expect("open db");
    let identity_key = PrivateKey::random().public_key().to_hex();
    storage
        .migrate("bsv-wallet-test", &identity_key)
        .await
        .expect("migrate");
    storage.make_available().await.expect("available");
    bsv_wallet_toolbox::MonitorStorage::set_max_acceptable_proof_height(&storage, u32::MAX)
        .await
        .expect("open the proof gate");
    let pool = storage.pool().clone();
    let txid = "e".repeat(64);
    let now = chrono::Utc::now();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unmined', 0, '{}', 0, '{}', X'01000000', ?, ?)",
    )
    .bind(&txid)
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .expect("seed req");

    let (_, bump_hex) = coinbase_bump(&txid, 850_000);
    let action = ingest_arc_payload(
        &storage,
        &json!({
            "txid": txid,
            "txStatus": "MINED",
            "blockHeight": 850_000,
            "blockHash": "f".repeat(64),
            "merklePath": bump_hex,
        }),
    )
    .await
    .expect("a well-formed payload is not an error");
    match action {
        IngestAction::ProofRejected(reason) => assert_eq!(reason, PROOF_NOT_ACCEPTED),
        other => panic!("expected the refusal, got {other:?}"),
    }
    assert_eq!(req_status(&pool, &txid).await, "unmined");
}

#[tokio::test]
async fn malformed_payload_is_bad_request() {
    let (base, client, _pool, _tmp) = setup_with_callback(None, None).await;

    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({"txStatus": "MINED"})) // no txid
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);

    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({"txid": "not-a-txid", "txStatus": "MINED"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
}

#[tokio::test]
async fn callback_disabled_without_token_config() {
    // No callback_token in config → route answers 404.
    let tmp = TempDir::new().expect("temp dir");
    let db_path = tmp.path().join("test.db");
    let storage = StorageSqlx::open(db_path.to_str().unwrap())
        .await
        .expect("open db");
    let key = PrivateKey::random();
    let identity_key = key.public_key().to_hex();
    storage
        .migrate("bsv-wallet-test", &identity_key)
        .await
        .expect("migrate db");
    storage.make_available().await.expect("make available");
    // The proof LAG gate is closed on a fresh database; these tests pin the
    // webhook and SSE ingest itself, so the gate is open here (the toolbox
    // pins the deferral).
    bsv_wallet_toolbox::MonitorStorage::set_max_acceptable_proof_height(&storage, u32::MAX)
        .await
        .expect("open the proof gate");
    let services =
        Services::with_options(Chain::Main, ServicesOptions::mainnet()).expect("services");
    let wallet = Wallet::new(Some(key), storage, services)
        .await
        .expect("wallet");
    let state = server::make_wallet_state(wallet);
    let app = server::make_router(state, ServerConfig::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr: SocketAddr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });

    let client = Client::new();
    let resp = client
        .post(format!("http://{addr}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({"txid": "aa".repeat(32), "txStatus": "MINED"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
}

// =============================================================================
// arcade v0.10.1 production-fixture tests (#259/#260 consumption campaign)
//
// Captured live 2026-07-22 from arcade-v2-us-1 (v0.10.1-alpha.1):
// `GET /tx/{txid}` for the campaign probe tx after block 959,011 mined it.
// The block merkle root is cross-checked against WhatsOnChain's block header —
// so these tests exercise the exact bytes production arcade pushes on MINED
// SSE frames and webhook callbacks, not synthetic vectors.
// =============================================================================

const PROBE_TXID: &str = "104be47e38ae90d7d3ca7804823bd07170cb964bfdc38306df47456ef8939d01";
const PROBE_HEIGHT: u32 = 959_011;
const PROBE_BLOCK_HASH: &str = "00000000000000001044d72145b6986a5778d33094841b986907c8b453546643";
/// Block 959,011's merkle root per WhatsOnChain (independent of arcade).
const PROBE_BLOCK_MERKLE_ROOT: &str =
    "7ec0ebe06c8f4956369ea5e7fc6ee66e642fcce38866a0b85bfd1c41dbbfb131";
/// The BRC-74 BUMP exactly as served/pushed by arcade v0.10.1.
const PROBE_MERKLE_PATH_HEX: &str = "fe23a20e000b023d02019d93f86e4547df0683c3fd4b96cb7071d03b820478cad3d790ae387ee44b103c009bb4bf617a1afdb045f7e1381120856c24e16114c2133d9b37f03ac76528ba86011f006a509c76fc529037078b683b1c19683dd1af8c00d286b8442f8441ea457c0576010e001c73319bf6272d1fe9a4fa62afc8ee112cd14a812956fe0d50bcdaecfee0888301060074df620703883f9f3ba538abbc05a8de30750cdaf6f802bc5cb011a8cb25ccee01020074f9ea21e36f08ef06ffe2b36492bec3f652a4dc1ebaa0b357d954bb1ef8c92401000016ccdba8d1e69a1dfe9d38dd34b13cec2bdc01c472caa476156203a4001d41200101007fba9bf8a9aec9aee46b7871672086a4c0a50b13b518281c553e113e1de505300101009806315c33bb607b5cf2684f872a491cd4cb78a211daf3259c4ed31a7999955101010024a960be0c782aec7773308785c18d09eeeaf291e97cf4d4d3354eb71d0ac47d0101003d7127e87becd268466fd08900113e0430d8fa97e290615f1d0635389e4632650101004c3f71da7a45399a39e2fc0f37d36ace62e5c612ad64c75197ff5ce31de38e97";

/// The probe transaction's bytes, read once from a public explorer and held
/// here by their hash alone ([`production_fixture_bytes_hash_to_the_probe_txid`]).
const PROBE_RAW_TX_HEX: &str = "0100000001aa41420960dc86eae919bd6fb4fd144cd0208b2fe5d1408823f10a9b5b6cbabe010000006a4730440220397914df484d68b49f360cc6efa23183089292a618ac0abfd5df11cadf4ab8ab0220032b46eb5cfec829a06ff1ee691ae65e0ed9b0b515f9422d1def2ef1a7edb42c412102fa61b522d2ef76c5dccba27715dbf4acd00db88c08269c665b61e590e880d6e8feffffff02f4010000000000001976a9149c9cc7aafab3a5a31b6bb7c617ee4f866132963a88ac9c160000000000001976a9149ed9b922e8bac98b3036ac58d0821dd5a49aad5888ac00000000";

/// [`PROBE_RAW_TX_HEX`] as bytes.
fn probe_raw_tx() -> Vec<u8> {
    hex::decode(PROBE_RAW_TX_HEX).expect("fixture hex")
}

/// The probe's bytes are the probe transaction's: they hash to its txid.
#[test]
fn production_fixture_bytes_hash_to_the_probe_txid() {
    assert_eq!(tx::txid_of(&probe_raw_tx()), PROBE_TXID);
}

/// The production BUMP must compute to the block's TRUE merkle root for the
/// probe txid — proving parser + root computation against real chain data.
#[test]
fn production_fixture_bump_computes_true_block_root() {
    let bytes = hex::decode(PROBE_MERKLE_PATH_HEX).expect("fixture hex");
    let bump = MerklePath::from_binary(&bytes).expect("BUMP parse");
    let root = bump
        .compute_root(Some(PROBE_TXID.parse().unwrap()))
        .expect("root");
    assert_eq!(root, PROBE_BLOCK_MERKLE_ROOT, "must match WoC block header");
}

/// Webhook lane with the REAL enriched payload: ingested, records completed.
#[tokio::test]
async fn production_fixture_webhook_ingests_proof() {
    let mut tracker = TestChainTracker::new(PROBE_HEIGHT + 1);
    tracker.add_root(PROBE_HEIGHT, PROBE_BLOCK_MERKLE_ROOT.to_string());

    let (base, client, pool, _tmp) = setup_with_callback(
        Some(Arc::new(tracker)),
        Some((PROBE_TXID, &probe_raw_tx(), "unmined", "unproven")),
    )
    .await;

    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({
            "txid": PROBE_TXID,
            "txStatus": "MINED",
            "blockHeight": PROBE_HEIGHT,
            "blockHash": PROBE_BLOCK_HASH,
            "merklePath": PROBE_MERKLE_PATH_HEX,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["action"], "ProofIngested");
    assert_eq!(req_status(&pool, PROBE_TXID).await, "completed");
    assert_eq!(tx_status(&pool, PROBE_TXID).await, "completed");
}

/// A single flipped byte in the REAL path must be rejected by the SPV gate
/// and never stored — push is a hint, not truth.
#[tokio::test]
async fn production_fixture_tampered_path_rejected() {
    let mut tampered = PROBE_MERKLE_PATH_HEX.to_string();
    // Flip a nibble deep in the path (past the varint header).
    let mid = tampered.len() / 2;
    let orig = tampered.as_bytes()[mid] as char;
    let flipped = if orig == '0' { '1' } else { '0' };
    tampered.replace_range(mid..mid + 1, &flipped.to_string());

    let mut tracker = TestChainTracker::new(PROBE_HEIGHT + 1);
    tracker.add_root(PROBE_HEIGHT, PROBE_BLOCK_MERKLE_ROOT.to_string());

    let (base, client, pool, _tmp) = setup_with_callback(
        Some(Arc::new(tracker)),
        Some((PROBE_TXID, PLACEHOLDER, "unmined", "unproven")),
    )
    .await;

    let resp = client
        .post(format!("{base}/arc-callback"))
        .header("Authorization", format!("Bearer {CB_TOKEN}"))
        .json(&json!({
            "txid": PROBE_TXID,
            "txStatus": "MINED",
            "blockHeight": PROBE_HEIGHT,
            "blockHash": PROBE_BLOCK_HASH,
            "merklePath": tampered,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert!(body["action"]
        .as_str()
        .unwrap_or_default()
        .starts_with("ProofRejected"));
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM proven_txs WHERE txid = ?")
        .bind(PROBE_TXID)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "tampered proof must never be stored");
    assert_eq!(req_status(&pool, PROBE_TXID).await, "unmined");
}

/// THE NEW LANE (#259): an enriched MINED SSE frame latches the verified
/// proof inline — no webhook, no fetch-through-services. The fetch trigger
/// must stay UNSET (proving the fallback was not needed), records complete,
/// and the stored proof is the production BUMP.
#[tokio::test]
async fn sse_inline_proof_latches_without_webhook_or_fetch() {
    use bsv_wallet_toolbox::monitor::ArcadeEventsTask;
    use bsv_wallet_toolbox::services::providers::arcade::ArcadeStatusEvent;
    use std::sync::atomic::{AtomicBool, Ordering};

    // Direct storage harness (no HTTP server — this is the SSE task's path).
    let tmp = TempDir::new().expect("temp dir");
    let storage = StorageSqlx::open(tmp.path().join("sse.db").to_str().unwrap())
        .await
        .expect("open db");
    let key = PrivateKey::random();
    let identity_key = key.public_key().to_hex();
    storage
        .migrate("bsv-wallet-test", &identity_key)
        .await
        .expect("migrate");
    storage.make_available().await.expect("available");
    // The proof LAG gate is closed on a fresh database; these tests pin the
    // webhook and SSE ingest itself, so the gate is open here (the toolbox
    // pins the deferral).
    bsv_wallet_toolbox::MonitorStorage::set_max_acceptable_proof_height(&storage, u32::MAX)
        .await
        .expect("open the proof gate");
    let mut tracker = TestChainTracker::new(PROBE_HEIGHT + 1);
    tracker.add_root(PROBE_HEIGHT, PROBE_BLOCK_MERKLE_ROOT.to_string());
    storage.set_chain_tracker(Arc::new(tracker)).await;
    let pool = storage.pool().clone();
    let (user, _) = storage
        .find_or_insert_user(&identity_key)
        .await
        .expect("user");
    let now = chrono::Utc::now();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unmined', 0, '{}', 0, '{}', ?, ?, ?)",
    )
    .bind(PROBE_TXID)
    .bind(probe_raw_tx())
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .expect("seed req");
    sqlx::query(
        "INSERT INTO transactions (user_id, txid, status, reference, description, satoshis, \
         version, lock_time, raw_tx, is_outgoing, created_at, updated_at) \
         VALUES (?, ?, 'unproven', 'ref-sse', 'sse inline test', -500, 1, 0, ?, 1, ?, ?)",
    )
    .bind(user.user_id)
    .bind(PROBE_TXID)
    .bind(probe_raw_tx())
    .bind(now)
    .bind(now)
    .write_on(&storage)
    .await
    .expect("seed tx");

    // The enriched frame exactly as arcade v0.10.1 pushes it.
    let ev = ArcadeStatusEvent {
        txid: PROBE_TXID.to_string(),
        tx_status: "MINED".to_string(),
        timestamp: Some("2026-07-22T19:06:51.907Z".to_string()),
        block_hash: Some(PROBE_BLOCK_HASH.to_string()),
        block_height: Some(PROBE_HEIGHT),
        merkle_path: Some(PROBE_MERKLE_PATH_HEX.to_string()),
        event_id: None,
        competing_txs: None,
        extra_info: None,
        status_code: None,
    };
    let trigger = AtomicBool::new(false);
    let updated = ArcadeEventsTask::<StorageSqlx>::apply_event(&storage, &ev, &trigger)
        .await
        .expect("apply_event");

    assert!(updated, "inline ingest must report an update");
    assert!(
        !trigger.load(Ordering::SeqCst),
        "fetch fallback must NOT fire when the inline proof latches"
    );
    let (count, stored_path): (i64, Vec<u8>) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(MAX(merkle_path), X'') FROM proven_txs WHERE txid = ?",
    )
    .bind(PROBE_TXID)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        hex::encode(stored_path),
        PROBE_MERKLE_PATH_HEX,
        "stored proof must be the production BUMP byte-for-byte"
    );
    assert_eq!(req_status(&pool, PROBE_TXID).await, "completed");
    assert_eq!(tx_status(&pool, PROBE_TXID).await, "completed");

    // And the legacy-frame fallback still works: a status-only MINED event
    // for an unknown txid sets the fetch trigger (pre-v0.10.1 behavior).
    let legacy = ArcadeStatusEvent {
        txid: "e".repeat(64),
        tx_status: "MINED".to_string(),
        timestamp: None,
        block_hash: None,
        block_height: None,
        merkle_path: None,
        event_id: None,
        competing_txs: None,
        extra_info: None,
        status_code: None,
    };
    let trigger2 = AtomicBool::new(false);
    ArcadeEventsTask::<StorageSqlx>::apply_event(&storage, &legacy, &trigger2)
        .await
        .expect("legacy apply");
    assert!(
        trigger2.load(Ordering::SeqCst),
        "legacy MINED frame must fall back to the fetch trigger"
    );
}
