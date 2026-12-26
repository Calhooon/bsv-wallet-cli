//! `gate_read` (#757): one `createAction`'s spend-gate read, by the size of
//! the wallet's past. The store is [`common::history`]'s: 1,000, 10,000 and
//! 100,000 transactions, one in a hundred a coin still unspent, three refused
//! payments' holds open. `need` is the door's first read (a payment of 10,000
//! sats: it stops once the coins offered cover it); `all` is its second, made
//! only when the first offer did not do.
//!
//! The header service is the wallet library's mock, in this process. The same
//! calls a read made of it are timed again alone, so that its share of the
//! read is known; a real one adds its own round trip for each of them.
//!
//! ```bash
//! cargo bench --locked --bench gate_read                  # the times
//! cargo bench --locked --bench gate_read -- statements    # each statement's own
//! ```
//!
//! Not one of `tools/bench-compare`'s: its numbers are read, not gated
//! (docs/BENCHES.md).

mod common;
#[path = "../tests/support/statements.rs"]
mod statements;

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bsv_wallet_cli::spend_gate::{assess, GateOptions};
use bsv_wallet_toolbox::WalletServices;
use common::history::{history_of, line, measuring, runs, sizes, History};
use common::runtime;
use statements::Ran;

/// A payment of 10,000 sats and the door's fee margin over it.
const NEED: u64 = 20_000;

/// Each statement of a read: how many times it ran and its time together.
static STATEMENTS: Mutex<BTreeMap<String, (usize, f64)>> = Mutex::new(BTreeMap::new());

fn keep(ran: &Ran) {
    let text = ran.text().split_whitespace().collect::<Vec<_>>().join(" ");
    let mut all = STATEMENTS.lock().unwrap();
    let entry = all.entry(text).or_default();
    *entry = (entry.0 + 1, entry.1 + ran.secs);
}

async fn read(store: &History, need: Option<u64>) -> Duration {
    let opts = GateOptions::default();
    let start = Instant::now();
    let seen = assess(store.coins(), &store.services, &opts, need).await;
    let took = start.elapsed();
    let seen = seen.unwrap();
    let held = seen.held.len();
    match need {
        Some(need) => assert!(seen.offered_satoshis() >= need),
        // Seven in ten coins are mined and two our own; one is received and
        // held for its proof.
        None => assert_eq!((seen.offered.len(), held), offered_and_held(store)),
    }
    took
}

fn offered_and_held(store: &History) -> (usize, usize) {
    let received = store.coins / 10;
    (store.coins - received, received)
}

/// The header service's calls of one read, made again and timed alone.
async fn headers_alone(store: &History, tips: usize, heights: usize) -> Duration {
    let start = Instant::now();
    for _ in 0..tips {
        store.services.get_chain_tip_header().await.unwrap();
    }
    for height in store.heights.iter().cycle().take(heights) {
        store.services.get_header_for_height(*height).await.unwrap();
    }
    start.elapsed()
}

async fn time(store: &History) {
    for (name, need) in [("need", Some(NEED)), ("all", None)] {
        for _ in 0..runs(5) {
            read(store, need).await;
        }
        store.services.reset_history();
        read(store, need).await;
        let tips = store.services.call_count("get_chain_tip_header");
        let heights = store.services.call_count("get_header_for_height");
        let (mut took, mut alone) = (Vec::new(), Vec::new());
        for _ in 0..runs(60) {
            store.services.reset_history();
            took.push(read(store, need).await);
            store.services.reset_history();
            alone.push(headers_alone(store, tips, heights).await);
        }
        let id = format!("gate_read/{name}/{}", store.transactions);
        line(&id, took);
        line(
            &format!("{id}, its header calls alone ({tips} tip, {heights} headers)"),
            alone,
        );
    }
}

/// Each statement of ten `need` reads, the slowest first.
async fn by_time(store: &History) {
    const READS: u32 = 10;
    read(store, Some(NEED)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    STATEMENTS.lock().unwrap().clear();
    for _ in 0..READS {
        read(store, Some(NEED)).await;
    }
    // SQLite's worker says a statement after it answers it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let all = std::mem::take(&mut *STATEMENTS.lock().unwrap());
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
    let count: usize = all.iter().map(|(_, (n, _))| n).sum();
    println!(
        "\nstore of {}: {} statements a read; ms a read, times run a read, the statement:",
        store.transactions,
        count / READS as usize
    );
    for (sql, (n, secs)) in all {
        let shown: String = sql.chars().take(230).collect();
        let ms = secs * 1e3 / f64::from(READS);
        println!("{ms:9.3} ms {:4} x  {shown}", n / READS as usize);
    }
}

fn main() {
    let rt = runtime();
    let by_statement = std::env::args().any(|a| a == "statements");
    if by_statement {
        statements::listen(keep);
    }
    for size in sizes() {
        let store = rt.block_on(history_of(*size, *size / 100, 0));
        if by_statement {
            rt.block_on(by_time(&store));
        } else {
            rt.block_on(time(&store));
        }
    }
    if !measuring() {
        println!("gate_read: each routine once, nothing measured");
    }
}
