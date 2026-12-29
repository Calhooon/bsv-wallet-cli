//! `RECEIVED_TAKE` over two processes on one store (#746): the store keeps
//! the value, so a command started with none leaves it as it is, and a
//! payment held by it stays held.
//!
//! The first is a served wallet, its options the ones the setting gives it,
//! paid by a transaction a node holds and no block does. The second is the
//! binary as a person runs it on that file from a shell with no setting:
//! `balance`, then a plain `send`. Nothing leaves the machine: the served
//! wallet posts to a mock, and the binary has no header service and every
//! proxy at a closed port.

#[path = "../src/test_support/chain_tracker.rs"]
mod chain_tracker;
#[path = "support/cli.rs"]
#[allow(dead_code)]
mod cli;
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

use bsv_wallet_cli::config::Config;
use bsv_wallet_cli::server::{self, ServerConfig};
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::{
    Chain, ReceivedTake, Services, ServicesOptions, StorageSqlx, Wallet, WalletStorageProvider,
};
use serde_json::json;
use support::{other_lock, Paid, WalletState};
use tempfile::TempDir;

/// Where any request the binary makes goes: a closed local port.
const CLOSED: &str = "http://127.0.0.1:9";

/// The wallet of `paid` served over `dir`'s store with `RECEIVED_TAKE` set to
/// `setting`, a node holding whatever it posts.
async fn served_at(dir: &TempDir, paid: &Paid, setting: &str) -> (WalletState, axum::Router) {
    let file = dir.path().join("wallet.db");
    let store = StorageSqlx::open(file.to_str().unwrap()).await.unwrap();
    let roots = [(support::PARENT_HEIGHT, paid.parent.as_str())];
    let store = support::rooted(store, &paid.root, Some(&roots)).await;
    let config = Config::from_pairs(&[("RECEIVED_TAKE", setting)]).unwrap();
    let services = Services::with_options(Chain::Main, ServicesOptions::mainnet()).unwrap();
    let options = config.wallet.options();
    let wallet = Wallet::with_options(Some(paid.root.clone()), store, services, options)
        .await
        .unwrap();
    let taken = success_post_beef_result("arc", &[&paid.txid]);
    let node = MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![taken]))
        .build();
    let wallet = server::make_wallet_state(wallet);
    wallet.storage().set_services(Arc::new(node));
    let admitting = ServerConfig::admitting(["test.local"]).unwrap();
    (wallet.clone(), server::make_router(wallet, admitting))
}

/// `bsv-wallet` on `dir`'s store as a shell with no `RECEIVED_TAKE` runs it:
/// whether it succeeded, and all it printed.
fn no_setting(dir: &TempDir, paid: &Paid, args: &[&str]) -> (bool, String) {
    let mut run = cli::wallet(dir);
    for name in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY", "ARC_URL"] {
        run.env(name, CLOSED);
    }
    let out = run
        .env("NO_PROXY", "")
        .env("ROOT_KEY", paid.root.to_hex())
        .env_remove("RECEIVED_TAKE")
        .args(["--db", "wallet.db"])
        .args(args)
        .output()
        .unwrap();
    let said = [out.stdout, out.stderr].concat();
    (out.status.success(), String::from_utf8(said).unwrap())
}

/// What the store keeps, the payment's row, and the coin's holder.
async fn kept(wallet: &WalletState, paid: &Paid) -> (ReceivedTake, String, Option<i64>) {
    let row = sqlx::query_as(
        "SELECT t.status, o.spent_by FROM transactions t \
         JOIN outputs o ON o.transaction_id = t.transaction_id WHERE t.txid = ?",
    );
    let (status, holder) = row
        .bind(&paid.txid)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap();
    let value = wallet.storage().received_take().await.unwrap();
    (value, status, holder)
}

/// The status of a plain served spend of 1,000 satoshis, signed and not sent.
async fn plain_spend(app: &axum::Router) -> (u16, serde_json::Value) {
    let output = json!({
        "lockingScript": hex::encode(other_lock()),
        "satoshis": 1_000,
        "outputDescription": "a payment",
    });
    let body = json!({
        "description": "a plain payment",
        "outputs": [output],
        "options": { "noSend": true },
    });
    let (status, body) = support::post_to(app, "/createAction", body).await;
    (status.as_u16(), body)
}

/// A payment held under `setting` is held after another process, given no
/// setting, has read the balance and tried to spend.
async fn a_command_with_no_setting_loosens_nothing(
    setting: &str,
    value: ReceivedTake,
    status: &str,
) {
    seal::seal_network();
    let dir = TempDir::new().unwrap();
    let paid = Paid::new();
    let (wallet, app) = served_at(&dir, &paid, setting).await;
    support::internalize(&app, &paid.tx, paid.payment()).await;
    let held = (value, status.to_string(), None);
    assert_eq!(kept(&wallet, &paid).await, held, "as it was taken in");

    let (read, said) = no_setting(&dir, &paid, &["balance"]);
    assert!(read, "{said}");
    let after = kept(&wallet, &paid).await;
    assert_eq!(after, held, "after `balance` with no setting");
    let to = paid.sender.to_address();
    let (sent, said) = no_setting(&dir, &paid, &["send", &to, "1000"]);
    assert!(!sent && said.contains("nsufficient funds"), "{said}");
    let after = kept(&wallet, &paid).await;
    assert_eq!(after, held, "after a plain `send` with no setting");

    let (_, said) = no_setting(&dir, &paid, &["config"]);
    let row = said
        .lines()
        .find(|l| l.starts_with("RECEIVED_TAKE "))
        .unwrap();
    let ends = format!("default  the store keeps {setting}");
    assert!(
        row.contains(" not set here ") && row.ends_with(&ends),
        "{row}"
    );

    let (code, body) = plain_spend(&app).await;
    assert_eq!((code, &body["code"]), (402, &json!("INSUFFICIENT_FUNDS")));
    assert_eq!(kept(&wallet, &paid).await, held, "the coin is not taken");
}

#[tokio::test]
async fn a_store_at_checked_proof_stays_there() {
    let value = ReceivedTake::CheckedProof;
    a_command_with_no_setting_loosens_nothing("checkedProof", value, "sending").await;
}

#[tokio::test]
async fn a_store_at_node_counted_stays_there() {
    let value = ReceivedTake::NodeCounted;
    a_command_with_no_setting_loosens_nothing("nodeCounted", value, "unproven").await;
}
