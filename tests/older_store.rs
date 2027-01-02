//! THE FIRST OPENING OF A WALLET THE RELEASED LINE WROTE (#746, the wallet
//! library's #938), as its person meets it: the binary, served and at the
//! command line, on the file.
//!
//! The store is `older_store/ended_parent_proven.sql`, the library's own
//! fixture at `c227a704` (`tests/fixtures/data/older_version/`), byte for byte:
//! the `.dump` of a store the published `bsv-wallet-toolbox-rs` 0.13.10, the
//! one 0.18.12 to 0.18.17 of this wallet are built on, wrote alone. It received FUND
//! (20,000), paid 1,000 at once (P) and 1,100 at once from P's change (C),
//! heard both were seen, received G (4,000, proven), and was told P is
//! rejected, which there ends P alone. So P reads `failed`, C stands on P's
//! change with 17,831 of change of its own, and G is a good coin. Nothing in it
//! is edited but where a scene says so.
//!
//! Nothing leaves the machine: the headers and the broadcaster are this
//! test's, every other host is a closed port, and the served loop is off, so
//! what is found written was written by the opening.

#[path = "../src/test_support/always_interested.rs"]
#[allow(dead_code)]
mod always_interested;
#[path = "wire_harness/arc_stub.rs"]
mod arc_stub;
#[path = "support/cli.rs"]
#[allow(dead_code)]
mod cli;
#[path = "older_store/first_spend.rs"]
mod first_spend;
#[path = "../src/test_support/seal.rs"]
#[allow(dead_code)]
mod seal;
#[path = "older_store/shared_coin.rs"]
mod shared_coin;
mod wire_support;

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arc_stub::{arc_stub, ArcPosts};
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_cli::store;
use bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions;
use serde_json::{json, Value};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection, SqliteConnection};
use tempfile::TempDir;

const LEFT_BY_0_13_10: &str = include_str!("older_store/ended_parent_proven.sql");
/// The store's root key, the library's fixture's.
const ROOT: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const FUND: &str = "535e0bfe0c34619955af14881d5e6f27414be3808cfb4c2fa1084df56f1446c6";
const C: &str = "04824b875b929bc681c640a6a772c20383e6d787d65c1df614831e724c9bbdaa";
const G: &str = "819c103752c8de1e5f4a3b197e471a324b50788bb5d428717552c6e885b07c54";
/// The two records owed: C's hold of each of P's two coins of change.
const OWED: [&str; 2] = [
    r#"{"outputId":3,"transactionId":3}"#,
    r#"{"outputId":4,"transactionId":3}"#,
];
/// The library's two warnings.
const NOT_WRITTEN: &str = "ended_parent_records_not_written";
const LEFT_UNREAD: &str = "ended_parent_left_unread";
/// P and C once more, as the payments 12 and 13, C's status damaged.
const A_DAMAGED_PAIR: &str = "\
    CREATE TEMP TABLE pair AS SELECT * FROM transactions WHERE transaction_id IN (2, 3); \
    UPDATE pair SET transaction_id = transaction_id + 10, reference = reference || 'again', \
      txid = CASE transaction_id WHEN 2 THEN printf('%064d', 12) ELSE printf('%064d', 13) END, \
      status = CASE transaction_id WHEN 2 THEN status ELSE X'01' END, raw_tx = NULL; \
    INSERT INTO transactions SELECT * FROM pair; \
    INSERT INTO proven_tx_reqs (txid, status, raw_tx) \
      VALUES (printf('%064d', 12), 'invalid', X''); \
    CREATE TEMP TABLE coin AS SELECT * FROM outputs WHERE output_id = 3; \
    UPDATE coin SET output_id = 13, transaction_id = 12, txid = printf('%064d', 12), \
      spent_by = 13; \
    INSERT INTO outputs SELECT * FROM coin;";
/// More than an opening takes beside a writer, and less than the five seconds
/// a call waits for one.
const AT_ONCE: Duration = Duration::from_secs(3);

/// The old wallet in a folder of its own, its header service and broadcaster.
struct Old {
    dir: TempDir,
    headers: String,
    arc: String,
    posts: ArcPosts,
}

impl Old {
    async fn left() -> Self {
        Self::left_beside(None).await
    }

    /// [`Self::left`], its header service with one block more.
    async fn left_beside(block: Option<(u32, String)>) -> Self {
        seal::seal_network();
        let roots = [(700_101, FUND.to_string()), (700_201, G.to_string())];
        let roots: HashMap<_, _> = roots.into_iter().chain(block).collect();
        let posts = ArcPosts::default();
        let old = Self {
            dir: TempDir::new().unwrap(),
            headers: wire_support::header_stub(false, roots, FUND).await,
            arc: arc_stub(posts.clone()).await,
            posts,
        };
        // The mode 0.13.10 keeps its file in: a dump does not carry it.
        old.sql("PRAGMA journal_mode = WAL").await;
        old.sql(LEFT_BY_0_13_10).await;
        old
    }

    fn file(&self) -> String {
        self.dir.path().join("wallet.db").display().to_string()
    }

    /// A connection of another program's to the file.
    async fn raw(&self) -> SqliteConnection {
        SqliteConnectOptions::new()
            .filename(self.file())
            .create_if_missing(true)
            .foreign_keys(false)
            .connect()
            .await
            .unwrap()
    }

    async fn sql(&self, statements: &'static str) {
        let mut raw = self.raw().await;
        sqlx::raw_sql(statements).execute(&mut raw).await.unwrap();
        raw.close().await.unwrap();
    }

    /// The records of what stands on an ended payment.
    async fn records(&self) -> Vec<String> {
        let mut raw = self.raw().await;
        sqlx::query_scalar(
            "SELECT details FROM monitor_events WHERE event = 'inputHeldByAnother' \
             ORDER BY details",
        )
        .fetch_all(&mut raw)
        .await
        .unwrap()
    }

    /// Every row of every table, by its table.
    async fn rows(&self) -> BTreeMap<String, Vec<String>> {
        let mut raw = self.raw().await;
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&mut raw)
        .await
        .unwrap();
        let mut rows = BTreeMap::new();
        for table in tables {
            let columns: Vec<String> =
                sqlx::query_scalar("SELECT 'quote(' || name || ')' FROM pragma_table_info(?)")
                    .bind(&table)
                    .fetch_all(&mut raw)
                    .await
                    .unwrap();
            let read = format!("SELECT {} FROM {table} ORDER BY 1", columns.join("||'|'||"));
            let read = sqlx::query_scalar(sqlx::AssertSqlSafe(read)).fetch_all(&mut raw);
            rows.insert(table, read.await.unwrap());
        }
        rows
    }

    /// The transactions the last payment made here takes its coins from.
    async fn paid_from(&self) -> Vec<String> {
        let mut raw = self.raw().await;
        sqlx::query_scalar(
            "SELECT txid FROM outputs WHERE spent_by = \
             (SELECT MAX(transaction_id) FROM transactions) ORDER BY txid",
        )
        .fetch_all(&mut raw)
        .await
        .unwrap()
    }

    /// `bsv-wallet` on the file, reaching this test's two services alone.
    fn command(&self, args: &[&str]) -> Command {
        let mut run = cli::wallet(&self.dir);
        for proxy in ["HTTPS_PROXY", "HTTP_PROXY", "ALL_PROXY"] {
            run.env(proxy, seal::CLOSED);
        }
        run.env("NO_PROXY", "127.0.0.1")
            .env("ROOT_KEY", ROOT)
            .env("CHAINTRACKS_URL", &self.headers)
            .env("ARC_URL", &self.arc)
            .env("ARCADE", "0")
            .env("ALLOWED_ORIGINS", "listed.example")
            .env("BSV_WALLET_SKIP_BROADCAST_VERIFY", "1")
            .args(["--db", "wallet.db"])
            .args(args);
        run
    }

    /// One command to its end: whether it succeeded, how long it took, and
    /// all it printed.
    fn run(&self, args: &[&str]) -> (bool, Duration, String) {
        let began = Instant::now();
        let out = self.command(args).output().unwrap();
        let said = [out.stdout, out.stderr].concat();
        let said = String::from_utf8(said).unwrap();
        (out.status.success(), began.elapsed(), said)
    }

    /// `serve` on the file, once it answers.
    async fn serve(&self) -> Served {
        let served = self.start();
        served.answers().await;
        served
    }

    /// `serve` on the file, just started.
    fn start(&self) -> Served {
        // Free once it is read: the listener goes with the statement.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .unwrap()
            .port();
        let mut child = self
            .command(&["--port", &port.to_string(), "serve"])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let log = Arc::new(Mutex::new(String::new()));
        let lines = log.clone();
        std::thread::spawn(move || {
            for line in stderr.lines().map_while(Result::ok) {
                let mut log = lines.lock().unwrap();
                log.push_str(&line);
                log.push('\n');
            }
        });
        Served {
            port,
            log,
            _child: cli::Running(child),
        }
    }
}

/// The served wallet, a process of its own, ended with the guard.
struct Served {
    port: u16,
    log: Arc<Mutex<String>>,
    _child: cli::Running,
}

impl Served {
    /// Waits until it takes a connection.
    async fn answers(&self) {
        let address = ("127.0.0.1", self.port);
        let taken = || async { tokio::net::TcpStream::connect(address).await.is_ok() };
        self.wait_for(taken).await;
    }

    /// Waits until its log holds `marker`.
    async fn says(&self, marker: &str) {
        self.wait_for(|| async { self.said(marker) > 0 }).await;
    }

    async fn wait_for<F: std::future::Future<Output = bool>>(&self, met: impl Fn() -> F) {
        let began = Instant::now();
        while !met().await {
            let log = self.log.lock().unwrap().clone();
            assert!(began.elapsed() < Duration::from_secs(20), "{log}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn post(&self, route: &str, body: Value) -> (u16, Value) {
        let asked = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{}{route}", self.port))
            .header("Origin", "http://listed.example")
            .json(&body);
        let answer = asked.send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    }

    /// A plain payment of `satoshis`, posted at once.
    async fn pay(&self, satoshis: u64) -> (u16, Value) {
        let body = json!({
            "description": "a plain payment",
            "outputs": [{
                "lockingScript": format!("76a914{}88ac", "5e".repeat(20)),
                "satoshis": satoshis,
                "outputDescription": "a payment",
            }],
            "options": { "acceptDelayedBroadcast": false },
        });
        self.post("/createAction", body).await
    }

    /// What `listOutputs` lists of the default basket: each outpoint and its
    /// satoshis, in order.
    async fn listed(&self) -> Vec<(String, u64)> {
        let (status, body) = self
            .post("/listOutputs", json!({ "basket": "default", "limit": 100 }))
            .await;
        assert_eq!(status, 200, "{body}");
        let outputs = body["outputs"].as_array().unwrap();
        assert_eq!(body["totalOutputs"], outputs.len(), "{body}");
        let mut listed: Vec<_> = outputs
            .iter()
            .map(|o| {
                let outpoint = o["outpoint"].as_str().unwrap().to_string();
                (outpoint, o["satoshis"].as_u64().unwrap())
            })
            .collect();
        listed.sort();
        listed
    }

    fn said(&self, marker: &str) -> usize {
        let log = self.log.lock().unwrap();
        log.lines().filter(|line| line.contains(marker)).count()
    }
}

/// C's two coins of change beside it, as an opening with no record leaves them.
fn with_the_change_of_c() -> Vec<(String, u64)> {
    let of_c = |vout, satoshis| (format!("{C}.{vout}"), satoshis);
    [vec![of_c(1, 7_831), of_c(2, 10_000)], the_good_coin()].concat()
}

/// The good coin alone, as `listOutputs` lists it.
fn the_good_coin() -> Vec<(String, u64)> {
    vec![(format!("{G}.0"), 4_000)]
}

/// (a) ONE PROCESS. `serve` opens the old store: the records are there before
/// a call, the change of C is not offered, and the first plain payment is
/// posted from the good coin. A second opening writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_opening_withholds_and_the_first_payment_takes_the_good_coin() {
    let old = Old::left().await;
    let served = old.serve().await;
    assert_eq!(old.records().await, OWED);
    assert_eq!(served.listed().await, the_good_coin());
    drop(served);

    let before = old.rows().await;
    let served = old.serve().await;
    let after = old.rows().await;
    assert_eq!(after, before, "the second opening writes nothing");
    assert_eq!(served.said("ended_parent"), 0);

    // More than the good coin holds is refused, though C's change covers it.
    let (status, body) = served.pay(5_000).await;
    assert_eq!((status, &body["code"]), (402, &json!("INSUFFICIENT_FUNDS")));
    let (status, body) = served.pay(1_000).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(old.paid_from().await, [G]);
    assert_eq!(old.posts.lock().unwrap().len(), 1, "posted once");
}

/// (b) TWO PROCESSES. A served wallet of this line, its store as an opening
/// that wrote no records left it, has a write in flight; a second process
/// serves the same file. It opens at once, with no record and one warning, and
/// counts and lists the change of C. A payment asked of it once the write has
/// ended takes the good coin: the spend gate offers no change of C's either
/// way, and that payment writes the records (`older_store/first_spend.rs`). The
/// next opening has nothing left to write.
///
/// `serve` writes for itself as it starts, so it waits for the write to end;
/// `balance` writes nothing and is through while it is still in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn beside_a_write_in_flight_it_opens_at_once_and_the_next_opening_records() {
    let old = Old::left().await;
    let identity = PrivateKey::from_hex(ROOT).unwrap().public_key().to_hex();
    let options = StorageSqlxOptions::default();
    let opened = store::open_shared(&old.file(), &identity, options).await;
    let (first, _) = opened.unwrap();
    old.sql("DELETE FROM monitor_events WHERE event = 'inputHeldByAnother'")
        .await;
    let write = first.write_tx().await.unwrap();

    let (read, took, said) = old.run(&["balance"]);
    println!("(b) balance beside the write: {took:?}: {said}");
    assert!(read && took < AT_ONCE, "{took:?}: {said}");
    assert!(said.contains(NOT_WRITTEN), "{said}");
    assert!(said.starts_with("21831 satoshis"), "{said}");
    let second = old.start();
    second.says(NOT_WRITTEN).await;
    write.rollback().await.unwrap();
    second.answers().await;
    assert_eq!(second.said(NOT_WRITTEN), 1);
    assert_eq!(second.listed().await, with_the_change_of_c());
    assert!(old.records().await.is_empty());

    let (status, body) = second.pay(5_000).await;
    assert_eq!((status, &body["code"]), (402, &json!("INSUFFICIENT_FUNDS")));
    let (status, body) = second.pay(1_000).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(old.paid_from().await, [G]);
    assert_eq!(old.records().await, OWED);
    drop(second);

    let next = old.serve().await;
    assert_eq!(old.records().await, OWED);
    assert_eq!(next.said(NOT_WRITTEN), 0);
    // The change of the payment just made, and none of C's.
    let listed = next.listed().await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert!(!listed[0].0.starts_with(C), "{listed:?}");
}

/// (c) A ROW THAT DOES NOT READ. Beside the pair there is a second one, a copy
/// of its rows under names of its own, whose standing payment's status is
/// bytes. The store opens, the second ended payment is named in one warning,
/// and the first pair's records are written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pair_that_does_not_read_is_named_and_the_other_is_recorded() {
    let old = Old::left().await;
    old.sql(A_DAMAGED_PAIR).await;
    let served = old.serve().await;
    assert_eq!(served.said(LEFT_UNREAD), 1);
    assert_eq!(served.said("the ended payment 12 is left"), 1);
    assert_eq!(served.said("the ended payment 2 is left"), 0);
    assert_eq!(old.records().await, OWED);
    let (status, body) = served.pay(1_000).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(old.paid_from().await, [G]);
}

/// The same at the command line: `balance` is the first opening, and `send`
/// pays from the good coin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_is_an_opening_too() {
    let old = Old::left().await;
    let (read, _, said) = old.run(&["balance"]);
    assert!(read && said.starts_with("4000 satoshis"), "{said}");
    assert_eq!(old.records().await, OWED);
    let to = "1BitcoinEaterAddressDontSendf59kuE";
    let (sent, _, said) = old.run(&["send", to, "1000"]);
    assert!(sent, "{said}");
    assert_eq!(old.paid_from().await, [G]);
}
