//! The world the witnesses run in: a wallet on real SQLite with a phantom
//! spend of a mined coin, the mock status sources, and the marker capture.

use bsv_wallet_toolbox::WriteOne;
use std::sync::Arc;

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::script::{templates::P2PKH, LockingScript, UnlockingScript};
use bsv_sdk::transaction::{
    MerklePath, MerklePathLeaf, Transaction, TransactionInput, TransactionOutput,
};
use bsv_sdk::wallet::{
    Counterparty, CreateActionArgs, CreateActionOptions, CreateActionOutput, KeyDeriver, Protocol,
    SecurityLevel, WalletInterface,
};
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::{
    BroadcastStatus, GetStatusForTxidsResult, StorageSqlx, TxStatusDetail, Wallet,
    WalletStorageWriter,
};
use chrono::Utc;

pub(crate) struct Fixture {
    pub(crate) wallet: Wallet<StorageSqlx, MockWalletServices>,
    pub(crate) phantom: String,
    pub(crate) coin: i64,
    pub(crate) phantom_row: i64,
    pub(crate) change: i64,
}

pub(crate) fn status_source(
    txid: &str,
    status: &str,
    broadcaster: BroadcastStatus,
) -> MockWalletServices {
    status_answer(
        GetStatusForTxidsResult {
            heard: Vec::new(),
            name: "mock".into(),
            status: "success".into(),
            error: None,
            results: vec![TxStatusDetail {
                txid: txid.into(),
                status: status.into(),
                ..Default::default()
            }],
        },
        broadcaster,
    )
}

/// The status sources answering `result` for the phantom, Arcade's own
/// word `broadcaster`.
pub(crate) fn status_answer(
    result: GetStatusForTxidsResult,
    broadcaster: BroadcastStatus,
) -> MockWalletServices {
    MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![success_post_beef_result(
            "mock",
            &[],
        )]))
        .get_status_for_txids_response(MockResponse::Success(result))
        .broadcaster_statuses(vec![("mock".into(), broadcaster)])
        .build()
}

pub(crate) async fn fixture() -> Fixture {
    let root = PrivateKey::random();
    let identity = root.public_key().to_hex();
    let storage = crate::file_store::file_store().await;
    storage.migrate("respend-witness", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    let (user, _) = storage.find_or_insert_user(&identity).await.unwrap();
    let basket = storage
        .find_or_create_default_basket(user.user_id)
        .await
        .unwrap()
        .basket_id;
    let prefix = "dGVzdC1wcmVmaXg=";
    let suffix = "dGVzdC1zdWZmaXg=";
    let key = KeyDeriver::new(Some(root.clone()))
        .derive_private_key(
            &Protocol::new(SecurityLevel::Counterparty, "3241645161d8"),
            &format!("{prefix} {suffix}"),
            &Counterparty::Self_,
        )
        .unwrap();
    let lock = P2PKH::lock_from_address(&key.public_key().to_address()).unwrap();
    let funding = Transaction::with_params(
        1,
        vec![TransactionInput {
            source_transaction: None,
            source_txid: Some("00".repeat(32).parse().unwrap()),
            source_output_index: u32::MAX,
            unlocking_script: Some(UnlockingScript::from_hex("00").unwrap()),
            unlocking_script_template: None,
            sequence: u32::MAX,
            ..Default::default()
        }],
        vec![TransactionOutput {
            satoshis: Some(100_000),
            locking_script: lock.clone(),
            change: false,
        }],
        0,
    );
    let now = Utc::now();
    // The coin, its transaction and its proof: one write of the store.
    let mut write = storage.write_tx().await.unwrap();
    let funding_row: i64 = sqlx::query_scalar(
        "INSERT INTO transactions (user_id,status,reference,is_outgoing,satoshis,version,lock_time,description,txid,raw_tx,created_at,updated_at) VALUES (?,'completed','funding',0,100000,1,0,'fixture',?,?,?,?) RETURNING transaction_id")
        .bind(user.user_id).bind(funding.id()).bind(funding.to_binary()).bind(now).bind(now).fetch_one(&mut *write).await.unwrap();
    let coin: i64 = sqlx::query_scalar(
        "INSERT INTO outputs (user_id,transaction_id,basket_id,vout,satoshis,locking_script,txid,type,spendable,change,derivation_prefix,derivation_suffix,provided_by,purpose,output_description,created_at,updated_at) VALUES (?,?,?,0,100000,?,?,'P2PKH',1,1,?,?,'storage','change','fixture',?,?) RETURNING output_id")
        .bind(user.user_id).bind(funding_row).bind(basket).bind(lock.to_binary()).bind(funding.id()).bind(prefix).bind(suffix).bind(now).bind(now).fetch_one(&mut *write).await.unwrap();
    let funding_proof = MerklePath {
        block_height: 870_800,
        path: vec![vec![MerklePathLeaf::new_txid(
            0,
            funding.id().parse().unwrap(),
        )]],
    }
    .to_binary()
    .unwrap();
    let proven_id: i64 = sqlx::query_scalar("INSERT INTO proven_txs (txid,height,idx,block_hash,merkle_root,merkle_path,raw_tx,created_at,updated_at) VALUES (?,870800,0,?,?,?,?,?,?) RETURNING proven_tx_id")
        .bind(funding.id()).bind("bb".repeat(32)).bind(funding.id()).bind(funding_proof).bind(funding.to_binary()).bind(now).bind(now).fetch_one(&mut *write).await.unwrap();
    write.commit().await.unwrap();
    sqlx::query("UPDATE transactions SET proven_tx_id=? WHERE transaction_id=?")
        .bind(proven_id)
        .bind(funding_row)
        .write_on(&storage)
        .await
        .unwrap();
    let services = status_source("", "unknown", BroadcastStatus::Unknown);
    let wallet = Wallet::new(Some(root), storage, services).await.unwrap();
    let result = wallet
        .create_action(
            CreateActionArgs {
                description: "accepted phantom never mined by mock chain".into(),
                input_beef: None,
                inputs: None,
                outputs: Some(vec![CreateActionOutput {
                    locking_script: LockingScript::from_hex("51").unwrap().to_binary(),
                    satoshis: 1000,
                    output_description: "payment".into(),
                    basket: None,
                    custom_instructions: None,
                    tags: None,
                }]),
                lock_time: None,
                version: None,
                labels: None,
                options: Some(CreateActionOptions {
                    accept_delayed_broadcast: Some(false),
                    ..Default::default()
                }),
            },
            Some("bsv-wallet-cli"),
        )
        .await
        .unwrap();
    let phantom = result.txid.unwrap().to_string();
    let phantom_row = sqlx::query_scalar("SELECT transaction_id FROM transactions WHERE txid=?")
        .bind(&phantom)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap();
    let change = sqlx::query_scalar(
        "SELECT output_id FROM outputs WHERE transaction_id=? AND change=1 LIMIT 1",
    )
    .bind(phantom_row)
    .fetch_one(wallet.storage().pool())
    .await
    .unwrap();
    Fixture {
        wallet,
        phantom,
        coin,
        phantom_row,
        change,
    }
}

pub(crate) async fn words(f: &Fixture) -> (String, String) {
    sqlx::query_as("SELECT t.status,r.status FROM transactions t JOIN proven_tx_reqs r ON r.txid=t.txid WHERE t.txid=?")
        .bind(&f.phantom).fetch_one(f.wallet.storage().pool()).await.unwrap()
}
pub(crate) async fn coin_state(f: &Fixture, coin: i64) -> (bool, Option<i64>) {
    sqlx::query_as("SELECT spendable,spent_by FROM outputs WHERE output_id=?")
        .bind(coin)
        .fetch_one(f.wallet.storage().pool())
        .await
        .unwrap()
}
pub(crate) fn proof(txid: &str) -> Vec<u8> {
    MerklePath {
        block_height: 870_900,
        path: vec![vec![MerklePathLeaf::new_txid(0, txid.parse().unwrap())]],
    }
    .to_binary()
    .unwrap()
}

/// Every marked line: (marker, txid).
pub(crate) type MarkedLines = Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;

/// The marker of every line logged while the guard lives on this thread.
/// The binary's always-interested global goes in first, as
/// `test_support`'s capture does (#568), so a capture-less sibling never
/// caches a callsite as never.
pub(crate) fn capture_markers() -> (MarkedLines, tracing::subscriber::DefaultGuard) {
    use tracing_subscriber::layer::SubscriberExt;
    struct Capture(MarkedLines);
    #[derive(Default)]
    struct Line(String, Option<String>);
    impl tracing::field::Visit for Line {
        fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
            self.record_debug(field, &value);
        }
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            let value = format!("{value:?}").trim_matches('"').to_string();
            match field.name() {
                "marker" => self.0 = value,
                "txid" => self.1 = Some(value),
                _ => {}
            }
        }
    }
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Capture {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let mut line = Line::default();
            event.record(&mut line);
            if !line.0.is_empty() {
                self.0.lock().unwrap().push((line.0, line.1));
            }
        }
    }
    crate::always_interested::init();
    let lines = Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(Capture(lines.clone()));
    (lines, tracing::subscriber::set_default(subscriber))
}

/// #568 in this binary: a capture-less thread reaches a fresh callsite
/// first, while this thread's capture is alive, and the capture still sees
/// its own line there. Red without the global `capture_markers` installs
/// when the capture is the only live dispatcher (run alone).
#[test]
fn a_capture_less_sibling_first_at_a_callsite_leaves_the_capture_its_line() {
    fn log_once() {
        tracing::info!(marker = "respend_callsite_568", "the fresh callsite");
    }
    let (lines, _guard) = capture_markers();
    std::thread::spawn(log_once).join().unwrap();
    log_once();
    let lines = lines.lock().unwrap();
    let named = lines
        .iter()
        .filter(|(marker, _)| marker == "respend_callsite_568")
        .count();
    assert_eq!(named, 1, "{lines:?}");
}

/// The services that answer the replacement's bytes and its proof.
pub(crate) fn proof_services(
    replacement: &str,
    raw: Vec<u8>,
) -> std::sync::Arc<MockWalletServices> {
    std::sync::Arc::new(
        MockWalletServices::builder()
            .get_raw_tx_response(MockResponse::Success(bsv_wallet_toolbox::GetRawTxResult {
                name: "mock".into(),
                txid: replacement.to_string(),
                raw_tx: Some(raw),
                error: None,
                could_not_look: false,
            }))
            .get_merkle_path_response(MockResponse::Success(
                bsv_wallet_toolbox::GetMerklePathResult {
                    name: Some("mock".into()),
                    merkle_path: Some(hex::encode(proof(replacement))),
                    header: None,
                    error: None,
                    notes: vec![],
                },
            ))
            .is_utxo_response(MockResponse::Success(true))
            .build(),
    )
}

/// A replacement as an older version left it.
pub(crate) struct Replacement {
    pub(crate) txid: String,
    pub(crate) row: i64,
    pub(crate) raw: Vec<u8>,
}

/// Signed, its row and link written, stopped before its hand-over: no
/// proof request.
pub(crate) const UNSENT: &str = "unsigned";
/// Handed over and posted: its proof request made.
pub(crate) const POSTED: &str = "sending";

/// Plant a replacement of `f`'s payment as 0.19.0-beta.10's `respend` wrote
/// it, in `status` ([`UNSENT`] or [`POSTED`]): the spend of the payment's
/// exact inputs back to one change output, its row, its output and its link,
/// and its txid queued as a competitor on the payment's request. Its script
/// is a stub: nothing here executes it.
pub(crate) async fn plant_replacement(f: &Fixture, status: &str) -> Replacement {
    let s = f.wallet.storage();
    let paid: Vec<u8> =
        sqlx::query_scalar("SELECT raw_tx FROM transactions WHERE transaction_id=?")
            .bind(f.phantom_row)
            .fetch_one(s.pool())
            .await
            .unwrap();
    let mut tx = Transaction::new();
    for input in Transaction::from_binary(&paid).unwrap().inputs() {
        let source = input.get_source_txid().unwrap();
        let mut input = TransactionInput::new(source, input.source_output_index);
        input.unlocking_script = Some(UnlockingScript::from_hex("00").unwrap());
        tx.inputs_mut().push(input);
    }
    tx.outputs_mut().push(TransactionOutput {
        satoshis: Some(99_900),
        locking_script: LockingScript::from_hex("51").unwrap(),
        change: false,
    });
    let (txid, raw, now) = (tx.id(), tx.to_binary(), Utc::now());
    let mut write = s.write_tx().await.unwrap();
    let row: i64 = sqlx::query_scalar("INSERT INTO transactions (user_id,status,reference,is_outgoing,satoshis,version,lock_time,description,input_beef,txid,raw_tx,created_at,updated_at) SELECT user_id,?,?,1,-100,1,0,'Deliberate replacement spend',input_beef,?,?,?,? FROM transactions WHERE transaction_id=? RETURNING transaction_id")
        .bind(status).bind(format!("respend-{txid}")).bind(&txid).bind(&raw).bind(now).bind(now).bind(f.phantom_row).fetch_one(&mut *write).await.unwrap();
    write.commit().await.unwrap();
    sqlx::query("INSERT INTO outputs (user_id,transaction_id,basket_id,vout,satoshis,locking_script,txid,type,spendable,change,provided_by,purpose,output_description,created_at,updated_at) SELECT user_id,?,basket_id,0,99900,x'51',?,'P2PKH',0,1,'storage','change','Replacement change',?,? FROM outputs WHERE output_id=?")
        .bind(row).bind(&txid).bind(now).bind(now).bind(f.coin).write_on(s).await.unwrap();
    if status == POSTED {
        sqlx::query("INSERT INTO proven_tx_reqs (txid,status,attempts,history,notify,raw_tx,created_at,updated_at) VALUES (?,'sending',0,'{}','{}',?,?,?)")
            .bind(&txid).bind(&raw).bind(now).bind(now).write_on(s).await.unwrap();
    }
    for sql in [
        "CREATE TABLE respend_links (phantom_id INTEGER PRIMARY KEY REFERENCES transactions(transaction_id), replacement_id INTEGER NOT NULL UNIQUE REFERENCES transactions(transaction_id), settled INTEGER NOT NULL DEFAULT 0, kind TEXT NOT NULL DEFAULT 'cancel', word_at TEXT, said_at INTEGER)",
        "INSERT INTO respend_links (phantom_id,replacement_id,word_at,said_at) VALUES (?,?,'announced',1764000000)",
    ] {
        let query = sqlx::query(sql);
        let query = if sql.starts_with("INSERT") {
            query.bind(f.phantom_row).bind(row)
        } else {
            query
        };
        query.write_on(s).await.unwrap();
    }
    let queued = sqlx::query("UPDATE proven_tx_reqs SET history=json_set(history,'$.competitorsQueued',json_array(?)) WHERE txid=?")
        .bind(&txid).bind(&f.phantom).write_on(s).await.unwrap();
    assert_eq!(queued.rows_affected(), 1);
    Replacement { txid, row, raw }
}

/// Our headers: the block at 870,900 whose root is `root`.
pub(crate) fn headers_with(root: &str) -> std::sync::Arc<crate::chain_tracker::TestChainTracker> {
    let mut tracker = crate::chain_tracker::TestChainTracker::new(871_000);
    tracker.add_root(870_900, root.to_string());
    std::sync::Arc::new(tracker)
}
