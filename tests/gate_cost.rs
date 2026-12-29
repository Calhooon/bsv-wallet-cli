//! What one read of the spend gate costs with 0, 1 and 100 payments beaten by
//! a competitor short of the spend depth, on a store of 100,000 transactions:
//! the same count of statements but one more while any is held, no service asked about a competitor, and its
//! time, printed. Then the plan of each statement that read ran (#757): one
//! pass over the outputs and no other walk of what the wallet ever did.
//! Real SQLite in a temporary file and the wallet library's
//! `MockWalletServices` alone: nothing reaches the network.
//!
//! A test binary of its own: SQLite's statements are logged on its worker
//! thread, so they are counted by the process's one subscriber.

#[path = "support/statements.rs"]
mod statements;

use bsv_wallet_toolbox::WriteOne;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Instant;

use bsv_wallet_cli::spend_gate::{assess, assess_named, GateOptions, UserCoins};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageWriter};
use statements::Ran;

/// The transactions of the store beside the beaten payments.
const TRANSACTIONS: i64 = 100_000;

/// The text of each statement counted, in the order they were heard.
static RAN: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn count(ran: &Ran) {
    RAN.lock().unwrap().push(ran.text().to_string());
}

/// The statements heard since the last call.
fn heard() -> Vec<String> {
    std::mem::take(&mut *RAN.lock().unwrap())
}

/// Every reader the pool may have, held at once and let go. The pool is full
/// from the first call on, so no later statement finds it opening a connection
/// and counts that one's two set-up pragmas (#858). And a connection comes
/// back only when its worker has answered a ping, after it said its last
/// statement: every read before this call is heard once it returns.
async fn every_reader(storage: &StorageSqlx) {
    let pool = storage.pool();
    let most = pool.options().get_max_connections();
    let mut held = Vec::new();
    for _ in 0..most {
        held.push(pool.acquire().await.unwrap());
    }
    assert_eq!(pool.size(), most, "the pool is full");
}

/// The statements of `ran` beyond those of `than`, each as often as it ran more.
fn beyond(ran: &[String], than: &[String]) -> Vec<String> {
    let mut left = ran.to_vec();
    for text in than {
        if let Some(at) = left.iter().position(|t| t == text) {
            left.remove(at);
        }
    }
    left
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

/// The steps of `texts`' plans that walk a table, or every transaction of a
/// status: (the step, the statement it is of).
async fn walks(storage: &StorageSqlx, texts: BTreeSet<String>) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for text in texts.into_iter().filter(|t| !t.starts_with("PRAGMA")) {
        let explain = format!("EXPLAIN QUERY PLAN {text}");
        let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(explain))
            .fetch_all(storage.pool())
            .await
            .expect(&text);
        for (_, _, _, step) in plan {
            if step.starts_with("SCAN ") || step.contains("idx_transactions_status") {
                found.push((step, text.clone()));
            }
        }
    }
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_gate_read_costs_the_same_with_no_one_and_a_hundred_beaten_payments() {
    statements::listen(count);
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
        // The fewest of three reads: the writer, or a reader only now opened,
        // may say its last statement from before them during the first.
        let mut reads = Vec::new();
        for _ in 0..3 {
            every_reader(&storage).await;
            services.reset_history();
            heard();
            let started = Instant::now();
            read().await;
            let took = started.elapsed();
            every_reader(&storage).await;
            reads.push((heard(), services.total_calls(), took));
        }
        reads.sort_by_key(|(ran, calls, _)| (ran.len(), *calls));
        let (ran, calls, _) = reads[0].clone();
        reads.sort_by_key(|(_, _, took)| *took);
        let kept = Instant::now();
        let now = 1_900_000_000;
        bsv_wallet_cli::store::refusal_hold::kept_now(&storage, now)
            .await
            .unwrap();
        println!(
            "beaten {beaten}: {} statements, {calls} service calls, median {:?} (the \
             holds' part {:?}); the read that opened the holds {opening:?}",
            ran.len(),
            reads[1].2,
            kept.elapsed()
        );
        costs.push((ran, calls));
    }
    let [none, one, hundred] = &costs[..] else {
        unreachable!("three costs")
    };
    assert!(!none.0.is_empty(), "the statements were counted");
    // What the families of the open holds made is one read more (#790), for
    // one payment and for a hundred; with no hold open it does not run.
    for (what, less, more, by) in [("one held", none, one, 1), ("100 held", one, hundred, 0)] {
        assert_eq!(
            (more.0.len(), more.1),
            (less.0.len() + by, less.1),
            "{what}: only with it {:#?}; only without it {:#?}",
            beyond(&more.0, &less.0),
            beyond(&less.0, &more.0)
        );
    }

    // What grows with the wallet's past is walked once, the outputs, for the
    // coins nothing spends; every transaction is found by an index, a named
    // coin's too.
    every_reader(&storage).await;
    heard();
    read().await;
    let named = [(format!("{:064x}", 7), 0).into()];
    let (coins, opts) = (UserCoins::new(&storage, user), GateOptions::default());
    let held = assess_named(coins, &services, &opts, &named, false).await;
    assert!(held.is_ok(), "a coin of this wallet: {held:?}");
    every_reader(&storage).await;
    let texts: BTreeSet<String> = heard().into_iter().collect();
    assert!(texts.len() > 8, "the statements were kept: {texts:#?}");
    let walks = walks(&storage, texts).await;
    let of = |table: &str| {
        let steps = walks.iter().filter(|(step, _)| {
            let mut words = step.split_whitespace();
            words.next() == Some("SCAN") && words.next() == Some(table)
        });
        steps.count()
    };
    for table in ["t", "s", "p", "r", "transactions", "outputs", "proven_txs"] {
        assert_eq!(of(table), 0, "{table} is walked: {walks:#?}");
    }
    assert_eq!(of("o"), 1, "the coins' own read, once: {walks:#?}");
    let by_status = walks.iter().filter(|(step, _)| step.contains("(status=?)"));
    let by_status: Vec<_> = by_status.collect();
    assert_eq!(by_status.len(), 1, "the failed alone: {by_status:#?}");
    assert!(by_status[0].1.contains("t.status = 'failed'"));
}
