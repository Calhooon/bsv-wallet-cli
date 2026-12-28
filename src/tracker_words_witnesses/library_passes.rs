//! The wallet library's own passes, run by this wallet's two calls that start
//! them ([`crate::commands::tick::run`], [`crate::commands::daemon_tenant::start`]): a payment that
//! was handed over and that nobody has answered for stands after them. What the
//! library's passes end by their own rules is not this wallet's call (the reason
//! that rule A12 gives for the two places, `tests/arch_end_sites.rs`).

use std::sync::Arc;

use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageWriter, WriteOne};

use crate::config::{Config, Flags};
use crate::test_support::{fixture_raw, fixture_txid, seal_network, temp_db};

/// A closed loopback port.
const CLOSED: &str = "http://127.0.0.1:9";

const ROOT: &str = "5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e5e";

/// The configuration of a wallet at `db`, every service a closed loopback port.
fn configured(db: &str) -> Arc<Config> {
    seal_network();
    let flags = Flags {
        db: db.to_string(),
        ..Flags::default()
    };
    let vars = [
        ("ROOT_KEY", ROOT),
        ("CHAINTRACKS_URL", CLOSED),
        ("ARC_URL", CLOSED),
        ("WOC_BASE", CLOSED),
        ("BITAILS_BASE", CLOSED),
        ("BANANABLOCKS_BASE", ""),
        ("ARC_GORILLAPOOL_URL", ""),
    ]
    .map(|(k, v)| (k.to_string(), v.to_string()));
    Arc::new(Config::from_vars(&flags, vars).expect("the configuration reads"))
}

/// A store at `db` with one payment, handed over and unanswered.
async fn with_a_payment_out(db: &str, config: &Config) -> String {
    let root = PrivateKey::from_hex(ROOT).unwrap();
    let storage = StorageSqlx::open_with_options(db, config.wallet.storage_options())
        .await
        .unwrap();
    storage
        .migrate("bsv-wallet-cli", &root.public_key().to_hex())
        .await
        .unwrap();
    storage.make_available().await.unwrap();
    storage
        .find_or_insert_user(&root.public_key().to_hex())
        .await
        .unwrap();
    let txid = fixture_txid(0x5e);
    for sql in [
        "INSERT INTO transactions (user_id, txid, status, reference, description, satoshis, \
           version, lock_time, raw_tx, is_outgoing, created_at, updated_at) \
         VALUES ((SELECT user_id FROM users LIMIT 1), ?1, 'unproven', 'out', 'handed over', \
           -500, 1, 0, ?2, 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, \
           created_at, updated_at) \
         VALUES (?1, 'unmined', 0, '{}', 0, '{}', ?2, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    ] {
        sqlx::query(sql)
            .bind(&txid)
            .bind(fixture_raw(&txid))
            .write_on(&storage)
            .await
            .unwrap();
    }
    txid
}

/// The payment's word and its request's.
async fn words(db: &str, config: &Config, txid: &str) -> (String, String) {
    let storage = StorageSqlx::open_with_options(db, config.wallet.storage_options())
        .await
        .unwrap();
    sqlx::query_as(
        "SELECT t.status, r.status FROM transactions t JOIN proven_tx_reqs r ON r.txid = t.txid \
         WHERE t.txid = ?",
    )
    .bind(txid)
    .fetch_one(storage.pool())
    .await
    .unwrap()
}

fn stands() -> (String, String) {
    ("unproven".to_string(), "unmined".to_string())
}

#[tokio::test]
async fn tick_runs_the_librarys_passes_and_a_payment_out_stands() {
    let (_dir, db) = temp_db();
    let config = configured(&db);
    let txid = with_a_payment_out(&db, &config).await;

    crate::commands::tick::run(&config, false).await.unwrap();

    assert_eq!(words(&db, &config, &txid).await, stands());
}

#[tokio::test]
async fn a_tenant_starts_the_librarys_passes_and_a_payment_out_stands() {
    let (_dir, db) = temp_db();
    let config = configured(&db);
    let txid = with_a_payment_out(&db, &config).await;
    let pauses = Arc::new(crate::chain_feed::FeedPauses::default());

    let tenant = crate::commands::daemon_tenant::start(
        &db,
        ROOT,
        config.chain(),
        0,
        (&config, &pauses, false),
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(tenant.monitor.is_running());
    tenant.monitor.stop().await.unwrap();
    tenant.server.abort();

    assert_eq!(words(&db, &config, &txid).await, stands());
}
