//! What one spend of many received coins costs at the served door (#746): a
//! wallet paid N times, each payment taken in by its own `POST
//! /internalizeAction` with its own bundle, held by a node and in no block;
//! then one `POST /createAction` under `allowPending: "received"` whose
//! amount needs all N, or under a word that names each of them. Its wall time
//! is printed beside the count of its inputs and the length and sha256 of its
//! bundle, which are the same from one run to the next: every key is fixed, and the amount leaves no change,
//! whose keys would be random. The inputs are asserted, the time is not.
//!
//! Nothing leaves the process: the broadcaster is a mock, the network is
//! sealed, and the action is signed and not sent.
//!
//! No required check runs it (`.config/nextest.toml` leaves this binary out).
//! It is run by hand, as a person's build:
//!
//! ```bash
//! cargo test --release --locked --test many_received_coins -- --ignored --nocapture
//! ```

#[path = "../src/test_support/chain_tracker.rs"]
mod chain_tracker;
#[path = "../src/test_support/no_tracker.rs"]
#[allow(dead_code)]
#[macro_use]
mod no_tracker;
#[path = "../src/test_support/seal.rs"]
#[allow(dead_code)]
mod seal;
#[path = "support/served_internalize.rs"]
#[allow(dead_code)]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use bsv_sdk::primitives::{sha256, PrivateKey};
use bsv_sdk::script::LockingScript;
use bsv_sdk::transaction::{Beef, MerklePath, Transaction, TransactionOutput};
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::storage::fees::{calculate_transaction_size, fee_for_size};
use serde_json::json;
use support::*;

/// What each payment pays the wallet.
const COIN: u64 = 4_000;
/// The runs of each N, each on a wallet of its own; the middle one is said.
const RUNS: usize = 3;

/// The private key whose number is `n`.
fn key(n: usize) -> PrivateKey {
    PrivateKey::from_hex(&format!("{n:064x}")).unwrap()
}

/// One payment to the wallet, spending a parent of its own that a block of
/// its own proves.
struct Payment {
    bundle: Vec<u8>,
    sender: String,
    txid: String,
    height: u32,
    parent: String,
}

/// The payment `n`, counted from 1, to the wallet of `root`.
fn payment(root: &PrivateKey, n: usize) -> Payment {
    let sender = key(1_000 + n).public_key();
    let pays = |satoshis, script: &[u8]| TransactionOutput {
        satoshis: Some(satoshis),
        locking_script: LockingScript::from_binary(script).unwrap(),
        change: false,
    };
    // A script that `00`, the unlocking script of `input`, spends.
    let anyone = hex::decode(format!("14{}757551", "00".repeat(20))).unwrap();
    let mut parent = Transaction::new();
    parent.inputs_mut().push(input(&format!("{n:064x}"), 0));
    parent.outputs_mut().push(pays(COIN + 1_000, &anyone));
    let lock = p2pkh(&derived(root, &sender, PREFIX, SUFFIX));
    let mut child = Transaction::new();
    child.inputs_mut().push(input(&parent.id(), 0));
    child.outputs_mut().push(pays(COIN, &lock));

    let height = PARENT_HEIGHT + u32::try_from(n).unwrap();
    let (parent_id, txid) = (parent.id(), child.id());
    let mut beef = Beef::new();
    let path = MerklePath::from_coinbase_txid(parent_id.parse().unwrap(), height);
    let path = beef.merge_bump(path);
    beef.merge_raw_tx(parent.to_binary(), Some(path)).unwrap();
    beef.merge_raw_tx(child.to_binary(), None).unwrap();
    Payment {
        bundle: beef.to_binary_atomic(txid.parse().unwrap()).unwrap(),
        sender: sender.to_hex(),
        txid,
        height,
        parent: parent_id,
    }
}

/// A fresh wallet paid `n` times, then the one spend of all it holds, under a
/// word that names each coin or under the whole word: the time of that call,
/// and its bundle.
async fn spend_of(n: usize, named: bool) -> (Duration, Vec<u8>) {
    let root = key(1);
    let payments: Vec<Payment> = (1..=n).map(|i| payment(&root, i)).collect();
    let roots: Vec<_> = payments
        .iter()
        .map(|p| (p.height, p.parent.as_str()))
        .collect();
    let taken = payments
        .iter()
        .map(|p| vec![success_post_beef_result("arc", &[&p.txid])]);
    let node = MockWalletServices::builder()
        .post_beef_response(MockResponse::Sequence(
            taken.map(MockResponse::Success).collect(),
        ))
        .build();
    let (wallet, app) = served_rooted(&root, Some(&roots), Arc::new(node)).await;
    for paid in &payments {
        let output = payment_of(0, PREFIX, SUFFIX, &paid.sender);
        let (status, body) = internalize(&app, &paid.bundle, vec![output]).await;
        assert_eq!((status, &body["accepted"]), (StatusCode::OK, &json!(true)));
        let (_, stands) = get_from(&app, &format!("/tx/{}", paid.txid)).await;
        assert_eq!(stands["word"], "seen", "a node holds it: {stands}");
    }
    let held = COIN * u64::try_from(n).unwrap();
    assert_eq!(balance(&wallet).await, held);

    let fee = fee_for_size(calculate_transaction_size(&vec![107; n], &[25]));
    let coins: Vec<_> = payments.iter().map(|p| format!("{}:0", p.txid)).collect();
    let word = if named {
        json!({ "received": coins })
    } else {
        json!("received")
    };
    let body = json!({
        "description": "a spend of every coin",
        "outputs": [{
            "lockingScript": hex::encode(other_lock()),
            "satoshis": held - fee,
            "outputDescription": "a payment",
        }],
        "options": { "noSend": true },
        "allowPending": word,
    });
    let began = Instant::now();
    let (status, answer) = post_to(&app, "/createAction", body).await;
    let took = began.elapsed();
    assert_eq!(status, StatusCode::OK, "{answer}");
    let bundle = serde_json::from_value(answer["tx"].clone()).unwrap();
    (took, bundle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measure, run by hand: its command is at the head of the file"]
async fn a_spend_of_many_received_coins() {
    measured(&[50, 250, 500], false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measure, run by hand: its command is at the head of the file"]
async fn a_spend_under_a_word_that_names_each_coin() {
    measured(&[1, 10, 50], true).await;
}

/// The spend of each of `counts` coins, [`RUNS`] times, said.
async fn measured(counts: &[usize], named: bool) {
    seal::seal_network();
    for &n in counts {
        let mut runs = Vec::new();
        for _ in 0..RUNS {
            runs.push(spend_of(n, named).await);
        }
        runs.sort();
        let (took, bundle) = &runs[RUNS / 2];
        let signed = Transaction::from_atomic_beef(bundle).unwrap();
        assert_eq!(signed.inputs().len(), n, "every coin is spent");
        assert_eq!(signed.outputs().len(), 1, "no change");
        for (_, other) in &runs {
            assert!(other == bundle, "the same bundle at each run");
        }
        println!(
            "{n} coins: {took:.2?} (of {:.2?} to {:.2?}), {} inputs, a bundle of {} bytes, sha256 {}",
            runs[0].0,
            runs[RUNS - 1].0,
            signed.inputs().len(),
            bundle.len(),
            hex::encode(sha256(bundle)),
        );
    }
}
