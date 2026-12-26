//! What a spending command's own round of the holds' close step costs a wallet
//! that has no hold a competitor's kept proof decides (#803): with no hold
//! open the statements it always ran, and with refused payments held two reads
//! more, for one of them and for a hundred. No service is asked anything.
//! Real SQLite in a temporary file and the wallet library's
//! `MockWalletServices` alone: nothing reaches the network.
//!
//! A test binary of its own: SQLite's statements are logged on its worker
//! thread, so they are counted by the process's one subscriber.

#[path = "support/statements.rs"]
mod statements;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bsv_wallet_cli::refusal_hold::{beaten::close_before_spend, open, open_holds, Road};
use bsv_wallet_cli::tracker_host::{feed_cursor, TickOptions};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageWriter, WriteOne};

static STATEMENTS: AtomicUsize = AtomicUsize::new(0);

/// The statements of the round with no hold open, counted before it looked at
/// a hold of any road but `beaten`.
const NO_HOLD: usize = 9;

/// Payments `from` to `to`, each refused, spending a coin of ours, and held.
async fn hold(storage: &StorageSqlx, user: i64, from: i64, to: i64) {
    for n in from..=to {
        for (txid, word) in [(n + 1_000, "completed"), (n, "sending")] {
            sqlx::query(
                "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, created_at, updated_at) \
                 VALUES (?1, ?2, 'r' || ?3, 1, 0, 1, 0, 'x', printf('%064x', ?3), CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            )
            .bind(user)
            .bind(word)
            .bind(txid)
            .write_on(storage)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO outputs (user_id, transaction_id, vout, satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, output_description, spent_by, created_at, updated_at) \
             SELECT ?1, c.transaction_id, 0, 1000, X'00', c.txid, 'P2PKH', 0, 1, 'storage', 'change', 'c', p.transaction_id, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP \
             FROM transactions c, transactions p WHERE c.txid = printf('%064x', ?2 + 1000) AND p.txid = printf('%064x', ?2)",
        )
        .bind(user)
        .bind(n)
        .write_on(storage)
        .await
        .unwrap();
        let opened = open(storage, &format!("{n:064x}"), Road::Daemon, "refused", 1).await;
        assert!(opened.unwrap().is_some(), "payment {n} is held");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_round_before_a_spend_costs_no_more_with_no_hold_and_two_reads_with_refused_ones() {
    // A connection the pool opens during a round sets itself up by pragmas.
    statements::listen(|ran| {
        if !ran.text().starts_with("PRAGMA") {
            STATEMENTS.fetch_add(1, Ordering::SeqCst);
        }
    });
    let (dir, identity) = (
        tempfile::tempdir().unwrap(),
        format!("02{}", "ab".repeat(32)),
    );
    let db = dir.path().join("wallet.db").display().to_string();
    let storage = StorageSqlx::open(&db).await.unwrap();
    storage.migrate("round-cost", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    bsv_wallet_cli::store::first_open(&storage).await.unwrap();
    let (user, _) = storage.find_or_insert_user(&identity).await.unwrap();
    // The tracker's tables, as any earlier pass or guard leaves them.
    feed_cursor(&storage).await.unwrap();

    let services = MockWalletServices::new();
    let mut costs = Vec::new();
    for (held, from) in [(0, 1), (1, 1), (100, 2)] {
        hold(&storage, user.user_id, from, held).await;
        assert_eq!(
            open_holds(storage.pool()).await.unwrap().len(),
            usize::try_from(held).unwrap()
        );
        // The fewest of three rounds: the worker logs a statement after it
        // answers it, so a late one may be counted in the next.
        let mut rounds = Vec::new();
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            STATEMENTS.store(0, Ordering::SeqCst);
            close_before_spend(&storage, &services, &TickOptions::default()).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            rounds.push(STATEMENTS.load(Ordering::SeqCst));
        }
        let fewest = rounds.into_iter().min().unwrap();
        println!("{held} refused payments held: {fewest} statements");
        costs.push(fewest);
    }
    assert_eq!(services.total_calls(), 0, "no service is asked");
    assert_eq!(costs, [NO_HOLD, NO_HOLD + 2, NO_HOLD + 2]);
}
