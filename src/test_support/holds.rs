//! Plantings for the tests of the hold record's doors: a refused payment of
//! ours and its open hold, and another connection's write lock. Real SQLite;
//! nothing reaches the network.

use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::{GetRawTxResult, GetStatusForTxidsResult, TxStatusDetail};
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{GetMerklePathResult, StorageSqlx};

/// Our refused payment `txid` under `reference`: `sending`, its request
/// `unsent` with one attempt (no broadcaster's accepting word), as the
/// library leaves a post that drew none. Its transaction row.
pub(crate) async fn refused_payment(
    storage: &StorageSqlx,
    user: i64,
    txid: &str,
    reference: &str,
) -> i64 {
    let row = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'sending', ?, 1, 0, 1, 0, 'refused', ?, X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(reference)
    .bind(txid)
    .write_on(storage)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unsent', 1, '{}', 0, '{}', X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(txid)
    .write_on(storage)
    .await
    .unwrap();
    row
}

/// Open the hold of `txid` now, by the daemon's road on the definitive
/// absence; a panic when nothing was opened.
pub(crate) async fn hold_open(storage: &StorageSqlx, txid: &str) {
    let now = chrono::Utc::now().timestamp();
    let road = crate::refusal_hold::Road::Daemon;
    let reason = crate::refusal_hold::ABSENCE_REASON;
    let opened = crate::refusal_hold::open(storage, txid, road, reason, now).await;
    assert!(opened.unwrap().is_some(), "the hold of {txid} opened");
}

/// A broadcaster's take of `txid` lands, heard as the wallet library hears one:
/// a status source answers that it knows the payment, unmined.
pub(crate) async fn take_lands(storage: &StorageSqlx, txid: &str) {
    let known = GetStatusForTxidsResult {
        heard: Vec::new(),
        name: "mock".to_string(),
        status: "success".to_string(),
        error: None,
        results: vec![TxStatusDetail {
            txid: txid.to_string(),
            status: "known".to_string(),
            depth: Some(0),
            block_hash: None,
            block_height: None,
            merkle_path: None,
        }],
    };
    let services = MockWalletServices::builder()
        .get_status_for_txids_response(MockResponse::Success(known))
        .build();
    assert!(storage.raise_if_held(&services, txid).await.unwrap());
}

/// Another connection holding the write lock of the file `db` (`BEGIN
/// IMMEDIATE`), and `storage`'s reader set to answer busy at once.
pub(crate) async fn write_locked(db: &str, storage: &StorageSqlx) -> sqlx::SqliteConnection {
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(db);
    let holder = super::busy_holder(&options, "BEGIN IMMEDIATE").await;
    super::no_busy_wait(storage.pool()).await;
    holder
}

/// `payment` beaten: its transaction `failed`, its request `doubleSpend`,
/// its bytes spending `inputs`, and on record the competitor that spends the
/// first of them, proven alone in a block at `height` (whose header must
/// carry its txid as the root). The competitor's txid.
pub(crate) async fn beaten(
    storage: &StorageSqlx,
    payment: &str,
    inputs: &[(&str, u32)],
    height: u32,
) -> String {
    let out = |sats| vec![(sats, super::p2pkh([0x7c; 20]))];
    let theirs = super::raw_tx(&inputs[..1], &out(700));
    let competitor = super::txid_of(&theirs);
    let path =
        bsv_sdk::transaction::MerklePath::from_coinbase_txid(competitor.parse().unwrap(), height);
    sqlx::query(
        "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, raw_tx, created_at, updated_at) \
         VALUES (?1, ?2, 0, ?3, ?1, ?4, ?5, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(&competitor)
    .bind(i64::from(height))
    .bind("bb".repeat(32))
    .bind(path.to_binary().unwrap())
    .bind(&theirs)
    .write_on(storage)
    .await
    .unwrap();
    let history = serde_json::json!({ "competitorsQueued": [competitor] }).to_string();
    let written = sqlx::query(
        "UPDATE proven_tx_reqs SET status = 'doubleSpend', history = ?, raw_tx = ? WHERE txid = ?",
    )
    .bind(history)
    .bind(super::raw_tx(inputs, &out(900)))
    .bind(payment)
    .write_on(storage)
    .await
    .unwrap();
    assert_eq!(written.rows_affected(), 1, "{payment} has a request");
    sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
        .bind(payment)
        .write_on(storage)
        .await
        .unwrap();
    competitor
}

/// The mock's services that list every coin unspent and answer an ask for a
/// competitor: its bytes `raw`, and `path` for its proof.
pub(crate) fn competitor_known(
    txid: &str,
    raw: &[u8],
    path: MockResponse<GetMerklePathResult>,
) -> MockWalletServices {
    MockWalletServices::builder()
        .is_utxo_response(MockResponse::Success(true))
        .get_raw_tx_response(MockResponse::Success(GetRawTxResult {
            name: "mock".to_string(),
            txid: txid.to_string(),
            raw_tx: Some(raw.to_vec()),
            error: None,
            could_not_look: false,
        }))
        .get_merkle_path_response(path)
        .build()
}

/// What a person's `reconcile-broadcasts --execute` does after its probes:
/// the failed roots retired, every locked input that is due re-checked.
pub(crate) async fn reconcile_by_hand(
    storage: &StorageSqlx,
    services: &dyn bsv_wallet_toolbox::WalletServices,
) -> crate::broadcast_reconcile::ReconcileBroadcastsReport {
    let verifier =
        crate::broadcast_verify::BroadcastVerifier::explicit(false, "http://127.0.0.1:9", None);
    let coins = crate::config::RefusedPaymentCoins::Release;
    let opts = crate::broadcast_reconcile::ReconcileOptions::for_command(true, 0, 30, None, coins);
    crate::broadcast_reconcile::run_pass(storage, services, &verifier, &opts)
        .await
        .unwrap()
}

/// One pass of the served loop's timer now: no SSE, no feed.
pub(crate) async fn timed_pass(
    storage: &StorageSqlx,
    services: &dyn bsv_wallet_toolbox::WalletServices,
) -> crate::broadcast_reconcile::ServedPassReport {
    let (clock, tick) = (
        crate::tracker_host::SystemClock,
        crate::tracker_host::TickOptions::default(),
    );
    crate::broadcast_reconcile::run_served_pass(storage, services, &clock, &tick, None, None)
        .await
        .unwrap()
}
