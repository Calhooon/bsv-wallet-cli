//! What one read of the spend gate costs with 0, 1 and 100 payments beaten by
//! a competitor short of the spend depth, on a store of 100,000 transactions:
//! the same count of statements, no service asked about a competitor, and its
//! time, printed. Real SQLite in a temporary file and the wallet library's
//! `MockWalletServices` alone: nothing reaches the network.
//!
//! A test binary of its own: SQLite's statements are logged on its worker
//! thread, so they are counted by the process's one subscriber.

use bsv_wallet_toolbox::WriteOne;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bsv_wallet_cli::spend_gate::{assess, GateOptions, UserCoins};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageWriter};
use tracing_subscriber::layer::{Context, SubscriberExt};

/// The transactions of the store beside the beaten payments.
const TRANSACTIONS: i64 = 100_000;

static STATEMENTS: AtomicUsize = AtomicUsize::new(0);

struct Count;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Count {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            STATEMENTS.fetch_add(1, Ordering::SeqCst);
        }
    }
}

async fn run(storage: &StorageSqlx, sql: &'static str, args: &[i64]) {
    let mut query = sqlx::query(sql);
    for arg in args {
        query = query.bind(arg);
    }
    query.write_on(storage).await.expect(sql);
}

/// A store of [`TRANSACTIONS`] completed payments, each with its request,
/// opened by this version; 50 coins of it unspent, none proven.
async fn store(path: &std::path::Path) -> (StorageSqlx, i64) {
    let storage = StorageSqlx::open(path.to_str().unwrap()).await.unwrap();
    let identity = "02".to_string() + &"ab".repeat(32);
    storage.migrate("gate-cost", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    let user = storage.find_or_insert_user(&identity).await.unwrap().0;
    let basket = storage.find_or_create_default_basket(user.user_id).await;
    let at = [user.user_id, basket.unwrap().basket_id];
    run(
        &storage,
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2) \
         INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, created_at, updated_at) \
         SELECT ?1, 'completed', 'r' || i, 1, 0, 1, 0, 'x', printf('%064x', i), CURRENT_TIMESTAMP, CURRENT_TIMESTAMP FROM n",
        &[at[0], TRANSACTIONS],
    )
    .await;
    run(
        &storage,
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         SELECT txid, 'completed', 1, '{}', 1, '{}', X'00', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP FROM transactions",
        &[],
    )
    .await;
    run(
        &storage,
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, derivation_prefix, derivation_suffix, output_description, created_at, updated_at) \
         SELECT ?1, transaction_id, ?2, 0, 1000, X'00', txid, 'P2PKH', transaction_id <= 50, 1, 'storage', 'change', 'dGVzdA==', 'Y29pbg==', 'c', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP FROM transactions",
        &at,
    )
    .await;
    bsv_wallet_cli::store::first_open(&storage).await.unwrap();
    (storage, user.user_id)
}

/// The payments `from` to `to` (counted from 1 past the first 50) of the
/// store beaten: each spends the coin 1,000 rows on, open again.
async fn beat(storage: &StorageSqlx, from: i64, to: i64) {
    for sql in [
        "UPDATE outputs SET spent_by = transaction_id - 1000 \
         WHERE transaction_id BETWEEN 1050 + ?1 AND 1050 + ?2",
        "UPDATE transactions SET status = 'failed' WHERE transaction_id BETWEEN 50 + ?1 AND 50 + ?2",
        "UPDATE proven_tx_reqs SET status = 'doubleSpend', \
           history = json_object('competitorsQueued', json_array(printf('%064x', proven_tx_req_id + 900000))) \
         WHERE proven_tx_req_id BETWEEN 50 + ?1 AND 50 + ?2",
    ] {
        run(storage, sql, &[from, to]).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_gate_read_costs_the_same_with_no_one_and_a_hundred_beaten_payments() {
    let subscriber = tracing_subscriber::registry().with(Count);
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (storage, user) = store(&dir.path().join("wallet.db")).await;
    let services = MockWalletServices::new();
    let read = || async {
        let coins = UserCoins::new(&storage, user);
        let seen = assess(coins, &services, &GateOptions::default(), None).await;
        seen.unwrap().held.len()
    };
    let mut costs = Vec::new();
    for (beaten, from) in [(0_i64, 0_i64), (1, 1), (100, 2)] {
        if beaten > 0 {
            beat(&storage, from, beaten).await;
        }
        let opening = Instant::now();
        read().await; // opens the holds of the newly beaten
        let opening = opening.elapsed();
        let holds = bsv_wallet_cli::refusal_hold::open_holds(storage.pool()).await;
        assert_eq!(holds.unwrap().len(), usize::try_from(beaten).unwrap());
        // The fewest of three reads: the worker logs a statement after it
        // answers it, and a pool may open a connection during one.
        let mut reads = Vec::new();
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            services.reset_history();
            STATEMENTS.store(0, Ordering::SeqCst);
            let started = Instant::now();
            read().await;
            let took = started.elapsed();
            tokio::time::sleep(Duration::from_millis(200)).await;
            reads.push((
                STATEMENTS.load(Ordering::SeqCst),
                services.total_calls(),
                took,
            ));
        }
        reads.sort();
        let (statements, calls, _) = reads[0];
        reads.sort_by_key(|(_, _, took)| *took);
        let kept = Instant::now();
        let now = 1_900_000_000;
        bsv_wallet_cli::store::refusal_hold::kept_now(&storage, now)
            .await
            .unwrap();
        println!(
            "beaten {beaten}: {statements} statements, {calls} service calls, median {:?} (the \
             holds' part {:?}); the read that opened the holds {opening:?}",
            reads[1].2,
            kept.elapsed()
        );
        costs.push((statements, calls));
    }
    assert!(costs[0].0 > 0, "the statements were counted");
    assert_eq!(costs[0], costs[1]);
    assert_eq!(costs[1], costs[2]);
}
