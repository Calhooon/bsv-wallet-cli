//! A person's own change under `serve`: one coin received and mined, spent
//! plain, then its change spent plain, at this wallet's door (#746). Real
//! SQLite and the toolbox's mock services, wired as `serve` wires them; no
//! timer runs, each pass is called at the moment the test names.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::WalletInterface;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::{GetMerklePathResult, GetStatusForTxidsResult, TxStatusDetail};
use bsv_wallet_toolbox::{MonitorStorage, StorageSqlx, Wallet};

use super::received_rule::{no_word, paid_to_us, received_payment, TIP};
use super::{create_action, header, header_with_hash, pay, GateError};
use crate::broadcast_reconcile::run_served_pass;
use crate::served_tasks::ServedTasks;
use crate::test_support::TestChainTracker;
use crate::tracker_host::tests::{opts as tick_opts, path_of, FixedClock};

type Mocked = Wallet<StorageSqlx, MockWalletServices>;

/// Services on which `txid` is mined one under the tip.
fn one_mined(txid: &str) -> MockWalletServices {
    let services = MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![success_post_beef_result(
            "arc",
            &[],
        )]))
        .get_status_for_txids_response(MockResponse::Success(GetStatusForTxidsResult {
            heard: Vec::new(),
            name: "status".to_string(),
            status: "success".to_string(),
            error: None,
            results: vec![TxStatusDetail::new(txid, "mined", Some(2))],
        }))
        .get_merkle_path_response(MockResponse::Success(GetMerklePathResult {
            name: Some("arc".to_string()),
            merkle_path: Some(path_of(txid, TIP - 1)),
            header: Some(header(TIP - 1, txid, 0)),
            error: None,
            notes: vec![],
        }))
        .build();
    services.set_header_for_height(header(TIP - 1, txid, 0));
    services.set_tip_header(header_with_hash(TIP, &"0e".repeat(32), 0));
    services
}

/// A wallet under `serve`'s wiring that took in one payment of 9,000, which
/// a block one under the tip holds; the payment's txid.
async fn one_received_and_mined() -> (Mocked, String) {
    let root = PrivateKey::random();
    let (storage, _, _) =
        crate::test_support::coins::storage_for(&root.public_key().to_hex()).await;
    let tracker = std::sync::Arc::new(TestChainTracker::always_valid(TIP));
    storage.set_chain_tracker(tracker).await;
    let (beef, txid, sender) = received_payment(&root, 0xe0, 9_000);
    let services = one_mined(&txid);
    let wallet = Wallet::new(Some(root), storage, services).await.unwrap();
    wallet
        .internalize_action(paid_to_us(beef, sender), Some("gate.local"))
        .await
        .unwrap();
    (wallet, txid)
}

/// `serve`'s loop over the wallet, with no timer: its pass, then the wallet
/// library's tasks over a second set of services, as `serve` builds one.
struct Served {
    tasks: ServedTasks<MockWalletServices>,
    services: Arc<MockWalletServices>,
    began: Instant,
    _dir: tempfile::TempDir,
}

impl Served {
    fn over(wallet: &Mocked, txid: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("wallet.db");
        std::fs::write(&db, "").unwrap();
        let services = Arc::new(one_mined(txid));
        let storage = Arc::new(wallet.storage().clone());
        Self {
            tasks: ServedTasks::new(db.to_str().unwrap(), storage, services.clone()),
            services,
            began: Instant::now(),
            _dir: dir,
        }
    }

    /// The pass due `secs` after the loop began; the tracker's clock reads
    /// `clock` seconds on, so that its asks are due when the test needs them.
    async fn pass(&mut self, wallet: &Mocked, secs: u64, clock: u64) {
        self.long_pass(wallet, secs, secs, clock).await;
    }

    /// The same, each task of it ending `ended` seconds after the loop began.
    async fn long_pass(&mut self, wallet: &Mocked, secs: u64, ended: u64, clock: u64) {
        let now = chrono::Utc::now().timestamp().cast_unsigned();
        let (storage, services) = (wallet.storage(), wallet.services());
        let clock = FixedClock(now + clock);
        let opts = tick_opts();
        let report = run_served_pass(storage, services, &clock, &opts, None, None);
        let tip = report.await.unwrap().tracker.tip.expect("a tip");
        let [at, ended] = [secs, ended].map(|secs| self.began + Duration::from_secs(secs));
        self.tasks.run(Some((tip.0, &tip.1)), at, || ended).await;
    }

    /// The requests the tasks made of the header service, by the method.
    fn asked(&self, method: &str) -> usize {
        self.services.call_count(method)
    }
}

/// The library's proof gate, and its status of `txid`.
async fn held(wallet: &Mocked, txid: &str) -> (u32, String) {
    let gate = wallet.storage().max_acceptable_proof_height().await;
    let status = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(wallet.storage().pool())
        .await;
    (gate.unwrap(), status.unwrap())
}

/// A payment of 1,000 with no word of the caller and nothing named, which the
/// network takes: only then is its change anything but in flight.
async fn plain(wallet: &Mocked) -> Result<(), GateError> {
    let made = create_action(wallet, pay(1_000), "gate.local", &no_word()).await?;
    let txid = made.txid.expect("signed").to_string();
    let taken = wallet.storage().mark_transaction_seen_on_network(&txid);
    assert!(taken.await.unwrap(), "the network has it");
    Ok(())
}

/// At the default the coin is spent plain on a node's word, and its change at
/// once: no pass has run, no block is read, and the library's gate is closed.
#[tokio::test]
async fn under_serve_a_received_coin_and_its_change_are_spent_at_once() {
    let (wallet, txid) = one_received_and_mined().await;
    plain(&wallet).await.expect("the received coin, plain");
    assert_eq!(held(&wallet, &txid).await, (0, "unproven".to_string()));
    plain(&wallet).await.expect("its change, plain");
}

/// At `nodeCounted` the coin is refused while the library's gate is closed,
/// though the tracker reads it mined, however many passes run inside the
/// minute. From the pass that sees the tip a second time it is spent plain,
/// and its change at once.
#[tokio::test]
async fn under_serve_the_change_of_a_mined_received_coin_is_spent_plain() {
    let (wallet, txid) = one_received_and_mined().await;
    super::take_at(wallet.storage(), super::ReceivedTake::NodeCounted).await;
    let mut served = Served::over(&wallet, &txid);
    for (secs, clock) in [(0, 0), (5, 601), (10, 1_300)] {
        served.pass(&wallet, secs, clock).await;
    }
    for secs in [15, 55, 59] {
        served.pass(&wallet, secs, 1_300).await;
        let Err(GateError::Refused(refused)) = plain(&wallet).await else {
            panic!("{secs} s: not refused");
        };
        assert_eq!(refused.code(), "INSUFFICIENT_FUNDS");
        assert_eq!(held(&wallet, &txid).await, (0, "unproven".to_string()));
    }
    served.pass(&wallet, 60, 1_300).await;
    assert_eq!(held(&wallet, &txid).await, (TIP, "completed".to_string()));
    plain(&wallet).await.expect("the received coin, plain");
    plain(&wallet).await.expect("its change, plain");
}

/// What the tasks ask of the header service beside the pass: never the tip;
/// nothing while it stands; one header when it moves; at a review one header
/// for each height a stored proof of the last twelve stands at.
#[tokio::test]
async fn what_the_tasks_ask_of_the_header_service() {
    let (wallet, txid) = one_received_and_mined().await;
    let mut served = Served::over(&wallet, &txid);
    for secs in [0, 60, 120, 180] {
        served.pass(&wallet, secs, 0).await;
    }
    assert_eq!(held(&wallet, &txid).await, (TIP, "completed".to_string()));
    assert_eq!(served.asked("get_header_for_height"), 0, "the tip stood");

    // The next block, on the same chain.
    let old = header_with_hash(TIP, &"0e".repeat(32), 0);
    served.services.set_header_for_height(old);
    let next = header_with_hash(TIP + 1, &"0f".repeat(32), 0);
    wallet.services().set_tip_header(next);
    served.pass(&wallet, 240, 0).await;
    assert_eq!(served.asked("get_header_for_height"), 1, "the tip moved");

    served.pass(&wallet, 599, 0).await;
    assert_eq!(served.asked("get_header_for_height"), 1);
    served.pass(&wallet, 600, 0).await;
    assert_eq!(served.asked("get_header_for_height"), 2, "the review");
    assert_eq!(served.asked("get_chain_tip_header"), 0, "never a second");
    assert_eq!(served.asked("post_beef"), 0);
}

/// A review's pace runs from the end of the last too: one that ran long is not
/// made again ten minutes after it began.
#[tokio::test]
async fn a_review_waits_its_pace_from_the_end_of_the_last() {
    let (wallet, txid) = one_received_and_mined().await;
    let mut served = Served::over(&wallet, &txid);
    for secs in [0, 60] {
        served.pass(&wallet, secs, 0).await;
    }
    let reviews = |served: &Served| served.asked("get_header_for_height");
    assert_eq!(reviews(&served), 0, "no proof was stored at the first");
    served.long_pass(&wallet, 600, 900, 0).await;
    assert_eq!(reviews(&served), 1);
    for secs in [1_200, 1_499] {
        served.pass(&wallet, secs, 0).await;
        assert_eq!(reviews(&served), 1, "{secs} s");
    }
    served.pass(&wallet, 1_500, 0).await;
    assert_eq!(reviews(&served), 2);
}
