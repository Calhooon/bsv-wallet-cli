//! What the spend gate offers of a received payment that no broadcaster took,
//! that was ended, and that a broadcaster then took (the crate's take door,
//! `Params::doors`, on in this test alone).
//!
//! The payment goes in by the wallet's one door ([`take_in`]); the wallet
//! library ends its hold by count and its send pass makes the last post.
//! Two things are fed by the test: the tracker's end, and the reopening of
//! the ended rows, because the library still refuses an ended payment
//! presented again
//! (`a_payment_presented_again_after_its_hold_ended_is_refused_today`).
//!
//! The storage posts through [`Remembering`] and asks it everything else, the
//! wallet and the gate ask the toolbox's mock: nothing reaches the network.

use bsv_wallet_toolbox::WriteOne;
use std::sync::Arc;
use std::time::Duration;

use bsv_sdk::primitives::PrivateKey;
use bsv_tracker::HostAction;
use bsv_wallet_toolbox::services::cadence::OfferPace;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::{GetStatusForTxidsResult, TxStatusDetail};
use bsv_wallet_toolbox::{MonitorStorage, StorageSqlx, Wallet, WalletStorageProvider};

use super::received_rule::{no_word, paid_to_us, received_payment, word, TIP};
use super::{assess, header_with_hash, GateOptions, UserCoins};
use crate::receive_door::{standing, take_in, Standing, TakenIn};
use crate::store::refusal_hold::basket_beside_holds;
use crate::test_support::posts::Said;
use crate::test_support::{Remembering, TestChainTracker};
use crate::tracker_host::take_door_tests::Live;

const SATS: u64 = 9_000;
const TOLD_WITHOUT_THE_WORD: &str =
    "depth 1: 0 blocks; received, no proof; offered under allowPending: received";

/// A broadcaster that takes `txid` or refuses it, over status sources that do
/// not know it.
fn broadcaster(txid: &str, takes: bool) -> Arc<Remembering> {
    let answer = if takes {
        success_post_beef_result("arc", &[txid])
    } else {
        crate::test_support::posts::result("arc", txid, Said::Refused)
    };
    let absent = GetStatusForTxidsResult {
        heard: Vec::new(),
        name: "mock".to_string(),
        status: "success".to_string(),
        error: None,
        results: vec![TxStatusDetail {
            txid: txid.to_string(),
            status: "unknown".to_string(),
            depth: None,
            block_hash: None,
            block_height: None,
            merkle_path: None,
        }],
    };
    let mock = MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![answer]))
        .get_status_for_txids_response(MockResponse::Success(absent))
        .build();
    Arc::new(Remembering::new(mock))
}

/// The library's send pass over a store whose requests are a day old.
async fn send_pass(storage: &StorageSqlx) {
    let aged = chrono::Utc::now() - chrono::Duration::days(1);
    sqlx::query("UPDATE proven_tx_reqs SET created_at = ?1, updated_at = ?1")
        .bind(aged)
        .write_on(storage)
        .await
        .unwrap();
    storage
        .send_waiting_transactions(Duration::ZERO)
        .await
        .unwrap();
}

/// The library's end of a received payment's hold: every offer was made and
/// nobody took it (a pace of no offers after the opening one).
async fn ended_by_count(storage: &StorageSqlx) {
    let no_more_offers = OfferPace {
        threshold: Duration::from_secs(1),
        cap: Duration::from_secs(1),
        received_offers: 0,
    };
    MonitorStorage::set_offer_pace(storage, no_more_offers).unwrap();
    send_pass(storage).await;
    send_pass(storage).await;
    MonitorStorage::set_offer_pace(storage, OfferPace::default()).unwrap();
}

/// The ended rows as they were while the payment was held, with its offers
/// counted from none: what the library will do for a new presentation.
async fn reopened(storage: &StorageSqlx, txid: &str) {
    for sql in [
        "UPDATE transactions SET status = 'sending' WHERE txid = ?",
        "UPDATE proven_tx_reqs SET status = 'unsent', history = '{}' WHERE txid = ?",
        "UPDATE outputs SET spendable = 1 WHERE txid = ?",
    ] {
        let written = sqlx::query(sql).bind(txid).write_on(storage).await;
        assert_eq!(written.unwrap().rows_affected(), 1, "{sql}");
    }
}

type Gated = Wallet<StorageSqlx, MockWalletServices>;

/// What the gate says of the wallet's one coin: the sats of each offered
/// coin, and what a caller is told of each other, held or left to the
/// library.
async fn gate(wallet: &Gated, opts: &GateOptions) -> (Vec<u64>, Vec<String>) {
    let coins = UserCoins::from_wallet(wallet).await.unwrap();
    let read = assess(coins, wallet.services(), opts, None).await.unwrap();
    assert!(read.unread.is_empty(), "{read:?}");
    (
        read.offered.iter().map(|(_, sats)| *sats).collect(),
        read.held
            .into_iter()
            .chain(read.unproven)
            .map(|h| h.reason)
            .collect(),
    )
}

/// The coin is offered by no rule and is in no sum.
async fn nothing_is_offered(wallet: &Gated, step: &str) {
    let none = (Vec::new(), Vec::new());
    assert_eq!(gate(wallet, &no_word()).await, none, "{step}");
    assert_eq!(gate(wallet, &word()).await, none, "{step}, under the word");
    let sum = basket_beside_holds(wallet.storage().pool()).await.unwrap();
    assert_eq!(sum, 0, "{step}");
}

#[tokio::test]
async fn an_ended_payment_a_broadcaster_then_takes_is_offered_as_a_received_coin() {
    let root = PrivateKey::random();
    let (storage, _, _) =
        crate::test_support::coins::storage_for(&root.public_key().to_hex()).await;
    storage
        .set_chain_tracker(Arc::new(TestChainTracker::always_valid(TIP)))
        .await;
    let headers = MockWalletServices::builder().build();
    headers.set_tip_header(header_with_hash(TIP, &"0e".repeat(32), 0));
    let wallet = Wallet::new(Some(root.clone()), storage, headers)
        .await
        .unwrap();
    let storage = wallet.storage();
    let (beef, txid, sender) = received_payment(&root, 0xe8, SATS);
    let present = || {
        let args = paid_to_us(beef.clone(), sender.clone());
        async { take_in(&wallet, storage, args, "gate.local").await.unwrap() }
    };

    // No broadcaster takes it: held.
    let refusing = broadcaster(&txid, false);
    WalletStorageProvider::set_services(storage, refusing.clone());
    assert!(matches!(present().await, TakenIn::Held(_)));
    assert_eq!(refusing.call_count("post_beef"), 1);
    let mut live = Live::load(storage, &txid, true).await;
    assert_eq!(live.word(storage).await, "built");
    nothing_is_offered(&wallet, "held").await;

    // Its hold ends.
    ended_by_count(storage).await;
    let stands = standing(storage, &txid).await.unwrap();
    assert_eq!(stands, Some(Standing::Ended));
    live.end(storage, HostAction::EndHold).await;
    assert_eq!(live.word(storage).await, "abandoned");
    nothing_is_offered(&wallet, "ended").await;

    // The same payment again. Until a broadcaster takes it, it is ended to
    // the tracker and offered by nobody.
    reopened(storage, &txid).await;
    assert!(matches!(present().await, TakenIn::Held(_)));
    assert!(!live.hear(storage, None).await, "no take yet");
    assert_eq!(live.word(storage).await, "abandoned");
    nothing_is_offered(&wallet, "presented again").await;

    // The broadcaster takes it.
    let taking = broadcaster(&txid, true);
    WalletStorageProvider::set_services(storage, taking.clone());
    send_pass(storage).await;
    assert_eq!(taking.call_count("post_beef"), 1);
    assert!(live.hear(storage, None).await, "the take");
    assert_eq!(live.word(storage).await, "seen");
    assert!(live.state.retaken());
    let held = vec![TOLD_WITHOUT_THE_WORD.to_string()];
    assert_eq!(gate(&wallet, &no_word()).await, (Vec::new(), held));
    assert_eq!(gate(&wallet, &word()).await, (vec![SATS], Vec::new()));
    let sum = basket_beside_holds(storage.pool()).await.unwrap();
    assert_eq!(sum, SATS, "in the sum once");
}
