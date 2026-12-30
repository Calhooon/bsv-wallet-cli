//! THE RUN of a refused plain spend beside a received coin that waits (#746,
//! the wallet library's 1102): what the served door tells a person of the coin
//! under `held`, beside what the library's own read says of it. Every payment
//! came in through the wallet's own receive door; real SQLite and the
//! toolbox's mock services, so nothing reaches the network.

use bsv_sdk::transaction::{MerklePath, Transaction};
use bsv_wallet_toolbox::storage::{ReceivedPayment, ReceivedWait};
use bsv_wallet_toolbox::{AuthId, MonitorStorage, WalletStorageReader, WriteOne};

use super::library_received::{received, Heard, Mocked};
use super::received_rule::{pay_signed, spender_of, TIP};
use super::{create_action, opts, served_gate_error, take_at, ReceivedTake};
use crate::test_support::{p2pkh, raw_tx, txid_of, TestChainTracker};

/// The received payment a plain spend is refused beside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    /// (a) At the default, a node holds it and its parent had no proof.
    OverUnproven,
    /// (b) At `nodeCounted`, on a node's word.
    NodeCounted,
    /// (c) At `checkedProof`, the same.
    CheckedProof,
    /// (d) No broadcaster took it.
    Nobody,
    /// (d) A broadcaster has its bytes and no node answered.
    Broadcaster,
    /// (e) The checked proof of another transaction on its payer's coin is in
    /// the store.
    Beaten,
}

/// A wallet whose one coin is the payment of `case`, 9,000; its txid.
async fn beside(case: Case) -> (Mocked, String) {
    let heard = match case {
        Case::Nobody => Heard::Nobody,
        Case::Broadcaster => Heard::Broadcaster,
        _ => Heard::Node,
    };
    let (wallet, txid) = received(heard).await;
    match case {
        Case::OverUnproven => {
            let over = "UPDATE action_records SET over_unproven = 1 WHERE txid = ?";
            let over = sqlx::query(over).bind(&txid).write_on(wallet.storage());
            assert_eq!(over.await.unwrap().rows_affected(), 1);
        }
        Case::NodeCounted => take_at(wallet.storage(), ReceivedTake::NodeCounted).await,
        Case::CheckedProof => take_at(wallet.storage(), ReceivedTake::CheckedProof).await,
        Case::Beaten => beat(&wallet, &txid).await,
        Case::Nobody | Case::Broadcaster => {}
    }
    (wallet, txid)
}

/// Another transaction that spends the coin `txid`'s payer spent is known to
/// the store and its proof is checked there, one block short of the depth at
/// which the library ends the payment.
async fn beat(wallet: &Mocked, txid: &str) {
    let storage = wallet.storage();
    let paid: Vec<u8> = sqlx::query_scalar("SELECT raw_tx FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let paid = Transaction::from_binary(&paid).unwrap();
    let coin = &paid.inputs()[0];
    let source = coin.get_source_txid().unwrap().to_string();
    let raw = raw_tx(
        &[(&source, coin.source_output_index)],
        &[(500, p2pkh([3; 20]))],
    );
    let rival = txid_of(&raw);
    for sql in [
        "INSERT INTO transactions (user_id, txid, raw_tx, status, reference, description, \
         is_outgoing) SELECT user_id, ?, ?, 'unproven', 'rival', 'a rival', 1 FROM users",
        "INSERT INTO proven_tx_reqs (txid, raw_tx, status, history, notify) \
         VALUES (?, ?, 'unmined', '{}', '{}')",
    ] {
        let known = sqlx::query(sql).bind(&rival).bind(&raw);
        known.write_on(storage).await.unwrap();
    }
    storage.index_inputs_again().await.unwrap();
    let mut headers = TestChainTracker::new(TIP);
    headers.add_root(TIP - 1, rival.clone());
    storage
        .set_chain_tracker(std::sync::Arc::new(headers))
        .await;
    storage
        .set_max_acceptable_proof_height(TIP - 2)
        .await
        .unwrap();
    let path = MerklePath::from_coinbase_txid(rival.parse().unwrap(), TIP - 1);
    let (path, block) = (path.to_binary().unwrap(), "bb".repeat(32));
    let heard = storage.ingest_merkle_proof(&rival, &path, TIP - 1, &block, Some(&rival));
    heard.await.unwrap();
}

/// What the library's own read says of the wallet's one received payment.
async fn library(wallet: &Mocked) -> ReceivedPayment {
    let user = wallet.storage().find_user(wallet.identity_key()).await;
    let user = user.unwrap().unwrap().user_id;
    let auth = AuthId::with_user_id(wallet.identity_key(), user);
    let mut payments = wallet.storage().received_payments(&auth).await.unwrap();
    assert_eq!(payments.len(), 1, "{payments:?}");
    payments.remove(0)
}

/// A plain spend the wallet cannot pay, as the route answers it.
async fn refused(wallet: &Mocked) -> serde_json::Value {
    let made = create_action(
        wallet,
        pay_signed(1_000, None),
        "gate.local",
        &opts(1, true),
    )
    .await;
    let (status, body) = served_gate_error(made.unwrap_err()).await;
    assert_eq!((status, &body["code"]), (402, &"INSUFFICIENT_FUNDS".into()));
    body
}

const PROOF: &str = "depth 1: 0 blocks; received, no proof; offered under allowPending: received";

/// The library's read of each case, `(plain, named)`, and the `(word, reason)`
/// the door's `held` gives the coin; `None`: it is not listed.
type Row = (
    Case,
    (Option<ReceivedWait>, Option<ReceivedWait>),
    Option<(&'static str, &'static str)>,
);

const RUN: [Row; 6] = [
    (
        Case::OverUnproven,
        (Some(ReceivedWait::OverUnproven), None),
        Some(("seen", PROOF)),
    ),
    (
        Case::NodeCounted,
        (Some(ReceivedWait::Setting), None),
        Some(("seen", PROOF)),
    ),
    (
        Case::CheckedProof,
        (Some(ReceivedWait::Setting), None),
        Some(("seen", PROOF)),
    ),
    (
        Case::Nobody,
        (Some(ReceivedWait::NoNode), Some(ReceivedWait::NoNode)),
        None,
    ),
    (
        Case::Broadcaster,
        (Some(ReceivedWait::NoNode), Some(ReceivedWait::NoNode)),
        None,
    ),
    (
        Case::Beaten,
        (Some(ReceivedWait::Beaten), Some(ReceivedWait::Beaten)),
        None,
    ),
];

/// THE RUN: a plain spend short of funds beside each payment.
#[tokio::test]
async fn a_refused_plain_spend_says_of_a_received_coin_that_waits() {
    for (case, waits, listed) in RUN {
        let (wallet, txid) = beside(case).await;
        let read = library(&wallet).await;
        let (plain, named) = (read.standing.plain, read.standing.named);
        assert_eq!((plain.waits, named.waits), waits, "{case:?}");

        let body = refused(&wallet).await;
        println!("{case:?}: {}", body["message"]);
        let held = listed.map(|(word, reason)| {
            serde_json::json!({"outpoint": format!("{txid}.0"), "satoshis": 9_000,
                "word": word, "origin": "received", "ageMinutes": 0, "reason": reason})
        });
        let held: Vec<_> = held.into_iter().collect();
        assert_eq!(body["held"], serde_json::json!(held), "{case:?}");
        assert_eq!(spender_of(&wallet, &txid).await, None);
    }
}
