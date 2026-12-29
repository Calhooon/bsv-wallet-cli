//! A person's own change under `serve`: one coin received and mined, spent
//! plain, then its change spent plain, at this wallet's door (#746). Real
//! SQLite and the toolbox's mock services, wired as `serve` wires them; no
//! timer runs, each pass is called at the moment the test names.

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::WalletInterface;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::{GetStatusForTxidsResult, TxStatusDetail};
use bsv_wallet_toolbox::{MonitorStorage, StorageSqlx, Wallet};

use super::received_rule::{no_word, paid_to_us, received_payment, TIP};
use super::{create_action, header, header_with_hash, pay, GateError};
use crate::test_support::TestChainTracker;
use crate::tracker_host::tests::{opts as tick_opts, path_of, proof_answer, FixedClock};

type Mocked = Wallet<StorageSqlx, MockWalletServices>;

/// A wallet under `serve`'s wiring that took in one payment of 9,000, which
/// a block one under the tip holds; the payment's txid.
async fn one_received_and_mined() -> (Mocked, String) {
    let root = PrivateKey::random();
    let (storage, _, _) =
        crate::test_support::coins::storage_for(&root.public_key().to_hex()).await;
    let tracker = std::sync::Arc::new(TestChainTracker::always_valid(TIP));
    storage.set_chain_tracker(tracker).await;
    let (beef, txid, sender) = received_payment(&root, 0xe0, 9_000);
    let services = MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![success_post_beef_result(
            "arc",
            &[],
        )]))
        .get_status_for_txids_response(MockResponse::Success(GetStatusForTxidsResult {
            name: "status".to_string(),
            status: "success".to_string(),
            error: None,
            results: vec![TxStatusDetail::new(txid.clone(), "mined", Some(2))],
        }))
        .get_merkle_path_response(proof_answer(Some(path_of(&txid, TIP - 1))))
        .build();
    services.set_header_for_height(header(TIP - 1, &txid, 0));
    services.set_tip_header(header_with_hash(TIP, &"0e".repeat(32), 0));
    let wallet = Wallet::new(Some(root), storage, services).await.unwrap();
    wallet
        .internalize_action(paid_to_us(beef, sender), Some("gate.local"))
        .await
        .unwrap();
    (wallet, txid)
}

/// The served pass, `secs` after the wallet took the payment in.
async fn pass(wallet: &Mocked, secs: u64) {
    let now = chrono::Utc::now().timestamp().cast_unsigned();
    crate::broadcast_reconcile::run_served_pass(
        wallet.storage(),
        wallet.services(),
        &FixedClock(now + secs),
        &tick_opts(),
        None,
        None,
    )
    .await
    .unwrap();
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

/// The coin is spent plain once the tracker reads it mined, and its change is
/// spent plain from the pass that sees the same tip a second time.
#[tokio::test]
async fn under_serve_the_change_of_a_mined_received_coin_is_spent_plain() {
    let (wallet, _) = one_received_and_mined().await;
    for secs in [0, 601, 1_300] {
        pass(&wallet, secs).await;
    }
    plain(&wallet).await.expect("the received coin, plain");
    plain(&wallet).await.expect("its change, plain");
}
