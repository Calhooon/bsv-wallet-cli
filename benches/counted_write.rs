//! `counted_write` (#757): what one write of this wallet's costs, and the
//! writes of one tracker pass over 100 open payments, by the size of the
//! wallet's past ([`common::history`]). The store is a file in write-ahead-log
//! mode, `synchronous = NORMAL`, as a wallet is served.
//!
//! Every write goes through the wallet library's `write_tx`, one statement
//! through its `write_on`: the transaction begun, the store's wallets counted,
//! the statement, the commit. `raw` is that statement as SQLite alone commits
//! it, on a connection of the bench's own with the store's settings: the floor
//! under any road.
//!
//! ```bash
//! cargo bench --locked --bench counted_write
//! ```

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a bench fails as a test does"
)]

mod common;
#[path = "../tests/support/statements.rs"]
mod statements;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bsv_wallet_cli::tracker_host::{tick, TickOptions};
use bsv_wallet_toolbox::WriteOne;
use chrono::Utc;
use common::history::{history_of, line, runs, sizes, History, Still, HOLDS};
use common::runtime;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, SqliteConnection};
use statements::Ran;

/// Writes of each kind.
const WRITES: usize = 10_000;

/// The open payments of the tracker's store, the refused ones among them.
const OPEN: usize = 100;

/// The writes of one pass over them: each payment's row, the adoption of new
/// ones and the ring of tips. [`count_a_pass`] counts them.
const PASS_WRITES: usize = OPEN + 2;

/// One of this wallet's own single-statement writes, as the tracker writes
/// its ring of tips.
const STATEMENT: &str = "INSERT INTO tracker_meta (key, value) VALUES ('bench', ?) \
     ON CONFLICT(key) DO UPDATE SET value = excluded.value";

/// The statements that write, counted once the timings are taken.
static WROTE: AtomicUsize = AtomicUsize::new(0);

fn count(ran: &Ran) {
    let word = ran.text().split_whitespace().next().unwrap_or_default();
    let writes = ["INSERT", "UPDATE", "DELETE"].contains(&word);
    WROTE.fetch_add(usize::from(writes), Ordering::SeqCst);
}

fn value(i: usize) -> String {
    format!("[[{i},\"{}\"]]", "ab".repeat(32))
}

/// The statement by the road this wallet's writes take.
async fn by_the_road(store: &History, i: usize) {
    sqlx::query(STATEMENT)
        .bind(value(i))
        .write_on(&store.storage)
        .await
        .unwrap();
}

/// A connection of the bench's own with the settings the store is opened
/// with.
async fn alone(store: &History) -> SqliteConnection {
    SqliteConnectOptions::new()
        .filename(&store.path)
        .pragma("foreign_keys", "ON")
        .pragma("journal_mode", "WAL")
        .pragma("synchronous", "NORMAL")
        .connect()
        .await
        .unwrap()
}

async fn one_write(store: &History) {
    let id = |what: &str| format!("counted_write/{what}/{}", store.transactions);
    let n = runs(WRITES);
    for i in 0..runs(500) {
        by_the_road(store, i).await;
    }
    let mut took = Vec::with_capacity(n);
    for i in 0..n {
        let start = Instant::now();
        by_the_road(store, i).await;
        took.push(start.elapsed());
    }
    line(&id("one"), took);

    // Where it goes: the same write in its three parts.
    let mut parts: [Vec<Duration>; 3] = Default::default();
    for i in 0..n {
        let start = Instant::now();
        let mut tx = store.storage.write_tx().await.unwrap();
        let begun = Instant::now();
        let query = sqlx::query(STATEMENT).bind(value(i));
        query.execute(&mut *tx).await.unwrap();
        let ran = Instant::now();
        tx.commit().await.unwrap();
        let took = [begun - start, ran - begun, ran.elapsed()];
        for (part, d) in parts.iter_mut().zip(took) {
            part.push(d);
        }
    }
    for (name, part) in ["begin and count", "statement", "commit"].iter().zip(parts) {
        line(&id(&format!("one, its {name}")), part);
    }

    let mut conn = alone(store).await;
    let mut took = Vec::with_capacity(n);
    for i in 0..n {
        let query = sqlx::query(STATEMENT).bind(value(i));
        let start = Instant::now();
        query.execute(&mut conn).await.unwrap();
        took.push(start.elapsed());
    }
    line(&id("raw"), took);
}

/// One pass of the tracker over [`OPEN`] open payments: nothing is due, so it
/// asks nothing but the tip and writes each payment's row and its own.
async fn pass(store: &History, now: u64) -> Duration {
    let opts = TickOptions::default();
    let start = Instant::now();
    let report = tick(&store.storage, &store.services, &Still(now), &opts).await;
    let took = start.elapsed();
    let report = report.unwrap();
    assert_eq!(report.tracked, OPEN);
    took
}

async fn passes(store: &History) {
    let id = format!("tracker_pass/{OPEN}/{}", store.transactions);
    let now = u64::try_from(Utc::now().timestamp()).unwrap();
    for _ in 0..runs(5) {
        pass(store, now).await;
    }
    let mut took = Vec::new();
    for _ in 0..runs(60) {
        took.push(pass(store, now).await);
    }
    line(&id, took);

    // Its writes alone: as many of a write of its own shape, each open
    // payment's row written again, and their time together.
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT txid, hints, chain, updated_at FROM tracker_states WHERE word <> 'mined'",
    )
    .fetch_all(store.storage.pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), OPEN);
    let mut took = Vec::new();
    for _ in 0..runs(60) {
        let start = Instant::now();
        for (txid, hints, chain, at) in rows.iter().cycle().take(PASS_WRITES) {
            row_again(store, (txid, hints, chain, *at)).await;
        }
        took.push(start.elapsed());
    }
    line(&format!("{id}, its {PASS_WRITES} writes alone"), took);
}

/// The statements that write in one pass are [`PASS_WRITES`]. Heard last: a
/// listener's own time would be in every timing after it.
async fn count_a_pass(store: &History) {
    let now = u64::try_from(Utc::now().timestamp()).unwrap();
    pass(store, now).await;
    statements::listen(count);
    pass(store, now).await;
    // SQLite's worker says a statement after it answers it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(WROTE.load(Ordering::SeqCst), PASS_WRITES);
}

/// A payment's row written as the pass writes it, unchanged.
async fn row_again(store: &History, (txid, hints, chain, at): (&str, &str, &str, i64)) {
    sqlx::query(
        "INSERT INTO tracker_states (txid, hints, chain, updated_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT(txid) DO UPDATE SET hints = excluded.hints, chain = excluded.chain, \
           bump = bump, word = word, height = height, header_hash = header_hash, \
           reask = reask, asks = asks, next_ask_at = next_ask_at, \
           updated_at = excluded.updated_at",
    )
    .bind(txid)
    .bind(hints)
    .bind(chain)
    .bind(at)
    .write_on(&store.storage)
    .await
    .unwrap();
}

fn main() {
    let rt = runtime();
    for size in sizes() {
        let store = rt.block_on(history_of(*size, *size / 100, 0));
        rt.block_on(one_write(&store));
        let store = rt.block_on(history_of(*size, 0, OPEN - HOLDS));
        rt.block_on(passes(&store));
    }
    let store = rt.block_on(history_of(sizes()[0], 0, OPEN - HOLDS));
    rt.block_on(count_a_pass(&store));
}
