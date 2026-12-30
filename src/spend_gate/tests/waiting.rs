//! THE RUN of a refused plain spend beside a received coin that waits (#746,
//! the wallet library's 1102): what the served door tells a person of the coin
//! under `held`, beside what the library's own read says of it. Every payment
//! came in through the wallet's own receive door; real SQLite and the
//! toolbox's mock services, so nothing reaches the network.

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::transaction::{MerklePath, Transaction};
use bsv_wallet_toolbox::storage::{ReceivedPayment, ReceivedWait};
use bsv_wallet_toolbox::{AuthId, MonitorStorage, WalletStorageReader, WriteOne};

use super::super::waiting::reads;
use super::library_received::{received, Heard, Mocked};
use super::received_rule::{pay_signed, spender_of, wallet_with_received, TIP};
use super::{
    assess, create_action, opts, served_gate_error, take_at, AllowPending, ReceivedTake, UserCoins,
};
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

/// A spend under `word` the wallet cannot pay, as the route answers it.
async fn refused(wallet: &Mocked, word: AllowPending) -> serde_json::Value {
    let gate = opts(1, true).with_allow_pending(word);
    let made = create_action(wallet, pay_signed(1_000, None), "gate.local", &gate).await;
    let (status, body) = served_gate_error(made.unwrap_err()).await;
    assert_eq!((status, &body["code"]), (402, &"INSUFFICIENT_FUNDS".into()));
    body
}

const UNPROVEN: &str = "it arrived over a transaction with no proof, so it waits for its own \
                        proof; offered under allowPending: received";
pub(super) const SETTING: &str =
    "this wallet is set to spend a payment once its proof is checked; \
                       offered under allowPending: received";
const NO_NODE: &str = "no node is known to hold it";
const BEATEN: &str = "the proof of another transaction that spends the same coin has beaten it";

/// The library's read of each case, `(plain, named)`, and the `(word, reason)`
/// the door's `held` gives the coin, listed once.
type Row = (
    Case,
    (Option<ReceivedWait>, Option<ReceivedWait>),
    (&'static str, &'static str),
);

const RUN: [Row; 6] = [
    (
        Case::OverUnproven,
        (Some(ReceivedWait::OverUnproven), None),
        ("seen", UNPROVEN),
    ),
    (
        Case::NodeCounted,
        (Some(ReceivedWait::Setting), None),
        ("seen", SETTING),
    ),
    (
        Case::CheckedProof,
        (Some(ReceivedWait::Setting), None),
        ("seen", SETTING),
    ),
    (
        Case::Nobody,
        (Some(ReceivedWait::NoNode), Some(ReceivedWait::NoNode)),
        ("sending", NO_NODE),
    ),
    (
        Case::Broadcaster,
        (Some(ReceivedWait::NoNode), Some(ReceivedWait::NoNode)),
        ("sending", NO_NODE),
    ),
    (
        Case::Beaten,
        (Some(ReceivedWait::Beaten), Some(ReceivedWait::Beaten)),
        ("sending", BEATEN),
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

        let body = refused(&wallet, AllowPending::Off).await;
        println!("{case:?}: {}", body["message"]);
        let (word, reason) = listed;
        let coin = serde_json::json!({"outpoint": format!("{txid}.0"), "satoshis": 9_000,
            "word": word, "origin": "received", "ageMinutes": 0, "reason": reason});
        assert_eq!(body["held"], serde_json::json!([coin]), "{case:?}");
        let line = format!("{word}, received, 0 min old: {reason}");
        assert!(body["message"].as_str().unwrap().ends_with(&line));
        assert_eq!(reads::taken(), 1, "one refusal, one read");
        assert_eq!(spender_of(&wallet, &txid).await, None);
    }
}

/// Under the caller's word: a coin no word can reach is listed with the
/// library's sentence; one the word reaches is spent, and nothing is read for a
/// listing. A plain spend that is covered reads nothing either.
#[tokio::test]
async fn under_the_word_only_what_no_word_reaches_is_listed() {
    for (case, (_, named), _) in RUN {
        let (wallet, txid) = beside(case).await;
        if let Some(wait) = named {
            let body = refused(&wallet, AllowPending::Received).await;
            assert_eq!(body["held"].as_array().unwrap().len(), 1, "{case:?}");
            assert_eq!(body["held"][0]["reason"], wait.said(), "{case:?}");
            assert_eq!(reads::taken(), 1);
        } else {
            let gate = opts(1, true).with_allow_received(true);
            let args = pay_signed(1_000, None);
            let made = create_action(&wallet, args, "gate.local", &gate).await;
            made.expect("the word reaches it");
            assert!(spender_of(&wallet, &txid).await.is_some(), "{case:?}");
            assert_eq!(reads::taken(), 0, "a success reads no listing");
        }
    }
    let (wallet, _) = received(Heard::Node).await;
    let args = pay_signed(1_000, None);
    let made = create_action(&wallet, args, "gate.local", &opts(1, true)).await;
    made.expect("the default spends it");
    assert_eq!(reads::taken(), 0, "a success reads no listing");
}

/// Under a word that names other coins: a coin the word would reach keeps the
/// scope's reason, and one no word reaches is told the library's.
#[tokio::test]
async fn beyond_a_scoped_word_the_reason_is_the_scopes_only_where_the_word_would_reach() {
    let amounts = [500, 9_000];
    let (wallet, txids) = wallet_with_received(&PrivateKey::random(), &amounts).await;
    let word = AllowPending::ReceivedOnly(vec![(txids[0].clone(), 0)]);
    let outside = format!("{}.0", txids[1]);
    let scoped = "depth 1: 0 blocks; received, no proof; not named under allowPending: received";
    let body = refused(&wallet, word.clone()).await;
    assert_eq!(body["held"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["held"][0]["outpoint"], outside);
    assert_eq!(body["held"][0]["reason"], scoped);

    let unheard = sqlx::query("DELETE FROM broadcast_seen WHERE txid = ?").bind(&txids[1]);
    unheard.write_on(wallet.storage()).await.unwrap();
    let body = refused(&wallet, word).await;
    assert_eq!(body["held"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["held"][0]["reason"], NO_NODE);
}

/// A coin a record of this wallet holds keeps that word, listed once.
#[tokio::test]
async fn a_frozen_coin_that_waits_is_listed_once_as_frozen() {
    let (wallet, txid) = beside(Case::NodeCounted).await;
    super::freeze(wallet.storage(), &txid, 7).await;
    let body = refused(&wallet, AllowPending::Off).await;
    assert_eq!(body["held"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["held"][0]["reason"], super::FROZEN);
}

/// The read fails: the 402 stands as the gate's own reads give it.
#[tokio::test]
async fn a_failed_read_leaves_the_refusal_as_it_was() {
    let (wallet, txid) = beside(Case::NodeCounted).await;
    let user = wallet.storage().find_user(wallet.identity_key()).await;
    let coins = UserCoins::new(wallet.storage(), user.unwrap().unwrap().user_id);
    let assessment = assess(coins, wallet.services(), &opts(1, true), None).await;
    let short = bsv_sdk::Error::WalletRefusal {
        class: bsv_sdk::WalletRefusalClass::InsufficientFunds,
        message: "Insufficient funds: need 1005, have 0".to_string(),
    };
    // Another identity's number is refused by the library's read alone.
    let whose = (coins, "02nobody");
    let gate = opts(1, true);
    let err = super::super::refusal(whose, &gate, &assessment.unwrap(), &short, 1_000).await;
    let (status, body) = served_gate_error(err).await;
    assert_eq!((status, &body["code"]), (402, &"INSUFFICIENT_FUNDS".into()));
    assert_eq!(body["held"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["held"][0]["outpoint"], format!("{txid}.0"));
    let reason = body["held"][0]["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("depth 1: 0 blocks; received"),
        "{reason}"
    );
}
