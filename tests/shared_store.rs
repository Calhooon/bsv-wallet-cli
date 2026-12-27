//! A store holds one wallet. The wallet library refuses a store that holds
//! several (`Error::SharedStore`) before it writes anything, and this
//! wallet says so in plain words at every door that opens a store: what was
//! found, that this version will not open it, and what to do
//! (`src/store/shared.rs`). The binary is run as a user runs it, on a
//! throwaway wallet made by `init` in a temp dir, with `CHAINTRACKS_URL=off`
//! and the served loop off: every command here is refused at the open of
//! its file, before any service is built, so nothing reaches the network.
//! The second user is written to the file by SQL, as a version that shared
//! stores left it; this wallet has no door that makes one.
//!
//! "Nothing is written" is read off the file: its bytes, and those of the
//! journal beside it, before the command and after ([`Kept`]).

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[path = "support/cli.rs"]
mod cli;
use cli::{init, wallet};

/// Runs `sql` on the wallet file and answers its count of users.
fn on_the_file(dir: &TempDir, sql: Option<&str>) -> i64 {
    let db = dir.path().join("wallet.db");
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(async {
            let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&db);
            let pool = sqlx::SqlitePool::connect_with(options).await.expect("open");
            if let Some(sql) = sql {
                sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
                    .execute(&pool)
                    .await
                    .expect("write");
            }
            let users = sqlx::query_scalar("SELECT COUNT(*) FROM users")
                .fetch_one(&pool)
                .await
                .expect("count");
            pool.close().await;
            users
        })
}

/// The row that makes the user of `byte` a wallet: one transaction.
fn a_transaction_of(byte: &str) -> String {
    format!(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, \
         description) SELECT user_id, 'completed', 'held-{byte}', 0, 1, 'a payment of its own' \
         FROM users WHERE identity_key = '02{}'",
        byte.repeat(32)
    )
}

/// A wallet folder made by `init` whose file then holds one user for each
/// of `bytes`, written by SQL: the identity `02` and the byte thirty-two
/// times, with a transaction of its own, which is what makes it a wallet.
fn a_store_of(bytes: &[&str]) -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    init(&dir);
    for (held, byte) in bytes.iter().enumerate() {
        let user = format!(
            "INSERT INTO users (identity_key, active_storage) VALUES ('02{}', '')",
            byte.repeat(32)
        );
        assert_eq!(on_the_file(&dir, Some(&user)), held as i64 + 1);
        on_the_file(&dir, Some(&a_transaction_of(byte)));
    }
    dir
}

/// How long a refused command may take to exit. One that started a task
/// before it refused (a monitor, a server) never does.
const BOUND: Duration = Duration::from_secs(60);

/// Runs `cmd`, which must exit non-zero within [`BOUND`], and answers what
/// it said. A command still running at the bound is ended and fails the
/// test: a task was left running.
fn refused(cmd: &mut Command) -> String {
    let said = tempfile::NamedTempFile::new().expect("a file for stderr");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(said.reopen().expect("stderr"))
        .spawn()
        .expect("run");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break Some(status);
        }
        if started.elapsed() > BOUND {
            child.kill().expect("end it");
            child.wait().expect("ended");
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let said = std::fs::read_to_string(said.path()).expect("stderr");
    let status = status.unwrap_or_else(|| panic!("{cmd:?} was still running at the bound: {said}"));
    assert!(!status.success(), "{cmd:?} must fail: {said}");
    said
}

/// The commands that open a store under a root key: `serve`, `daemon`, a
/// tenant of `serve-fleet` (with and without `--daemon`), a context
/// (`balance`, `actions`) and the file alone (`tick`).
const OPENERS: [&[&str]; 7] = [
    &["serve"],
    &["daemon"],
    &["serve-fleet", "--wallet", ".:3999"],
    &["serve-fleet", "--daemon", "--wallet", ".:3999"],
    &["balance"],
    &["actions"],
    &["tick"],
];

/// `command` on the wallet of `dir`, refused: what it said.
fn refused_at(dir: &TempDir, command: &[&str]) -> String {
    refused(
        wallet(dir)
            .args(["--db", "wallet.db", "--port", "3999"])
            .args(command),
    )
}

/// What a wallet folder holds, byte for byte: the store's file, the journal
/// beside it (absent and empty are one: a reader makes an empty one), the
/// settings row and `.env`.
#[derive(PartialEq)]
struct Kept {
    store: Vec<u8>,
    journal: Vec<u8>,
    settings: String,
    env: Option<Vec<u8>>,
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sum = |bytes: &[u8]| {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut hasher);
            format!("{} bytes, {:016x}", bytes.len(), hasher.finish())
        };
        f.debug_struct("Kept")
            .field("store", &sum(&self.store))
            .field("journal", &sum(&self.journal))
            .field("settings", &self.settings)
            .field("env", &self.env.as_deref().map(sum))
            .finish()
    }
}

/// The one value `sql` answers, read on a connection that cannot write.
fn read_one<T>(dir: &TempDir, sql: &'static str) -> T
where
    T: for<'r> sqlx::Decode<'r, sqlx::Sqlite> + sqlx::Type<sqlx::Sqlite> + Send + Unpin,
{
    let db = dir.path().join("wallet.db");
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(async {
            use sqlx::{ConnectOptions, Connection};
            let mut conn = sqlx::sqlite::SqliteConnectOptions::new()
                .filename(db)
                .read_only(true)
                .connect()
                .await
                .expect("open");
            let read = sqlx::query_scalar(sql)
                .fetch_one(&mut conn)
                .await
                .expect("the read");
            conn.close().await.expect("close");
            read
        })
}

/// The folder as it stands. The settings row is read on a connection that
/// cannot write.
fn kept(dir: &TempDir) -> Kept {
    let at = |name: &str| dir.path().join(name);
    let settings = read_one(
        dir,
        "SELECT storage_identity_key || '|' || storage_name || '|' || chain || '|' \
         || CAST(updated_at AS TEXT) FROM settings",
    );
    Kept {
        store: std::fs::read(at("wallet.db")).expect("the store"),
        journal: std::fs::read(at("wallet.db-wal")).unwrap_or_default(),
        settings,
        env: std::fs::read(at(".env")).ok(),
    }
}

/// `serve`, `daemon`, a tenant of `serve-fleet` (with and without
/// `--daemon`) and the commands that open a store by each of the other
/// roads (a context: `balance`, `actions`; the file alone: `tick`, `ui`,
/// `repair-chain`; `init` on a wallet's folder stops before its file, on
/// the `.env` it would overwrite): on a store of two wallets each exits non-zero with the plain
/// words, serves nothing, and leaves the file's users as they were.
#[test]
fn a_store_of_two_wallets_is_not_opened_and_the_person_is_told_what_to_do() {
    // `init` makes the file and no user: the two are the sharing version's.
    let dir = a_store_of(&["5e", "6f"]);
    let before = kept(&dir);

    for command in OPENERS.into_iter().chain(KEYLESS) {
        let said = refused_at(&dir, command);
        for words in [
            "holds more than one wallet",
            "this version opens only a database that holds one",
            "nothing in it was changed",
            "Keep running the version that made it until each of its wallets has a database of its own",
            // The library's own refusal, as the cause.
            "Shared store: ",
            // How many, by the library's count: this wallet makes none.
            "; 2 of its 2 users hold a wallet)",
        ] {
            assert!(said.contains(words), "{command:?}: {words:?} in: {said}");
        }
        assert!(!said.contains("listening on"), "{command:?}: {said}");
        assert_eq!(kept(&dir), before, "{command:?}: nothing in it was changed");
    }
    assert_eq!(on_the_file(&dir, None), 2, "the file's users as they were");
}

/// A user that holds nothing is no wallet. An older version wrote such a row
/// at one read under another key, and before the wallet library counted what
/// a user holds, a file with one was not opened. Now it is: beside the row a
/// store nobody holds yet serves the key that asks, and one the key's own
/// wallet holds stays that wallet's, whatever the order of the rows. The
/// empty row stays, and its key is refused once somebody holds the store.
#[test]
fn a_user_that_holds_nothing_is_no_wallet_and_the_store_opens() {
    let dir = TempDir::new().expect("temp dir");
    init(&dir);
    // The first row of the table is the other key's, and it holds nothing.
    let empty = format!(
        "INSERT INTO users (identity_key, active_storage) VALUES ('02{}', '')",
        "5e".repeat(32)
    );
    on_the_file(&dir, Some(&empty));
    let balance = || {
        let out = wallet(&dir)
            .args(["--db", "wallet.db", "--json", "balance"])
            .output()
            .expect("run balance");
        let said = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(out.status.success(), "the store opens: {said}");
    };
    balance();
    assert_eq!(on_the_file(&dir, None), 2, "each key its row");

    // The key's own wallet comes to hold something: the store is its own.
    on_the_file(
        &dir,
        Some(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, \
             description) SELECT user_id, 'completed', 'held-own', 0, 1, 'a payment of its own' \
             FROM users WHERE identity_key NOT LIKE '025e5e%'",
        ),
    );
    balance();
    assert_eq!(on_the_file(&dir, None), 2, "the empty row stays");

    let other = bsv_sdk::primitives::PrivateKey::random();
    let out = wallet(&dir)
        .env("ROOT_KEY", other.to_hex())
        .args(["--db", "wallet.db", "balance"])
        .output()
        .expect("run balance");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "another key is refused: {said}");
    for words in ANOTHER {
        assert!(said.contains(words), "{words:?} in: {said}");
    }
}

/// The words of a root key that is not the store's.
const ANOTHER: [&str; 5] = [
    "holds another wallet than the one the root key given for it names",
    "nothing was written",
    "ROOT_KEY",
    "--db",
    // The library's own refusal, as the cause.
    "Shared store: ",
];

/// A store an earlier version made, holding one user, another wallet's:
/// the marker of this version's first open is taken off the file, and so
/// is an index the library's make-available restores
/// (`idx_transactions_updated_at`). A command that made the store
/// available, or wrote the marker, before it judged the key shows in the
/// file's bytes.
fn another_wallets_older_store() -> TempDir {
    let dir = a_store_of(&["5e"]);
    on_the_file(&dir, Some("DELETE FROM refusal_hold_meta"));
    on_the_file(&dir, Some("DROP INDEX idx_transactions_updated_at"));
    dir
}

/// The index make-available restores is on the file (1) or not (0).
fn restored_index(dir: &TempDir) -> i64 {
    read_one(
        dir,
        "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_transactions_updated_at'",
    )
}

/// The commands that open a wallet's context, beside [`OPENERS`]'s: each
/// with the arguments that reach its open and no further.
const CONTEXTS: [&[&str]; 19] = [
    &["tracker-tick"],
    &["reconcile-broadcasts", "--execute"],
    &["cleanup-abandoned", "--execute"],
    &["send", "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2", "1000"],
    &["split"],
    &["drain", "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2"],
    &[
        "gift-send",
        "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2",
        "1000",
        "--unlock",
        "word",
    ],
    &["gift-claim", TXID],
    &["fund", "00"],
    &["receive", TXID],
    &["sync"],
    &["abort-action", TXID],
    &["release-held", "--all"],
    &["release-held", "--all", "--execute"],
    &["reconcile-outputs", "--execute"],
    &["reproof", "--all", "--execute"],
    &["compact"],
    &["export-beefs", "--to", "beefs-out"],
    &["outputs"],
];

/// A transaction id no store holds.
const TXID: &str = "00000000000000000000000000000000000000000000000000000000000000aa";

/// The two commands that need no root key and build no wallet. Under a
/// configured key (the folder's `.env`) they judge it as the others do.
const KEYLESS: [&[&str]; 3] = [
    &["ui"],
    &["repair-chain"],
    &["repair-chain", "--execute", "--unchecked"],
];

/// A root key that is not the store's (the store holds one user, another
/// wallet's): before, the store took the second identity in; now every
/// command that names a root key is refused before it writes anything or
/// starts anything. `daemon` and a tenant of `serve-fleet --daemon` opened
/// the store, ran the holds' upgrade pass and started the monitor before
/// the wallet was built and refused; `tick` builds no wallet and ran its
/// pass on the other wallet's store; `ui` and `repair-chain` read no key
/// and were never refused: both made the store available, `repair-chain
/// --execute` then wrote its chain word and `ui` an origin's grant. Each
/// exits non-zero within the bound (no task left running), says which two
/// settings to check, and leaves the file, its journal, its settings row
/// and `.env` byte for byte as they were. The store is one make-available
/// would change ([`another_wallets_older_store`]): the one read taken out
/// of any of these roads shows here as changed bytes.
#[test]
fn another_root_key_on_a_store_is_refused_with_nothing_written_or_started() {
    let dir = another_wallets_older_store();
    let before = kept(&dir);

    for command in OPENERS.into_iter().chain(CONTEXTS).chain(KEYLESS) {
        let said = refused_at(&dir, command);
        for words in ANOTHER {
            assert!(said.contains(words), "{command:?}: {words:?} in: {said}");
        }
        for started in ["listening on", "Monitor started", "Inspector"] {
            assert!(!said.contains(started), "{command:?}: {said}");
        }
        assert_eq!(kept(&dir), before, "{command:?}: nothing was written");
    }
    assert_eq!(on_the_file(&dir, None), 1, "no second user");
    assert_eq!(restored_index(&dir), 0, "never made available");
}

/// With no root key configured, `ui` and `repair-chain` are as they were:
/// neither asks whose wallet the store holds, and `repair-chain` reads the
/// other wallet's store and reports on it.
#[test]
fn without_a_root_key_repair_chain_reads_the_store_as_before() {
    let dir = another_wallets_older_store();
    std::fs::remove_file(dir.path().join(".env")).expect("take .env away");
    let out = wallet(&dir)
        .args(["--db", "wallet.db", "repair-chain"])
        .output()
        .expect("run repair-chain");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!said.contains("holds another wallet"), "{said}");
    assert_eq!(restored_index(&dir), 1, "made available, as before");
}

/// `serve-fleet` judges every tenant's key before it writes to any
/// tenant's store or starts anything on it. Two tenants, the first's key
/// its store's and the second's not: before, the first tenant's store got
/// this version's marker and the holds' upgrade pass, and under `--daemon`
/// its monitor was started, before the second was refused and the process
/// exited. Now both stores are byte for byte as they were, with and
/// without `--daemon`, and nothing is started.
#[test]
fn a_fleet_judges_every_tenants_key_before_it_writes_to_any_tenants_store() {
    // The first tenant: its own key's store (no wallet in it yet), as an
    // earlier version left it. The second: another wallet's.
    let first = a_store_of(&[]);
    on_the_file(&first, Some("DELETE FROM refusal_hold_meta"));
    on_the_file(&first, Some("DROP INDEX idx_transactions_updated_at"));
    let second = another_wallets_older_store();
    let before = (kept(&first), kept(&second));

    let seat = |dir: &TempDir, port: u16| format!("{}:{port}", dir.path().display());
    for daemon in [false, true] {
        let mut cmd = wallet(&first);
        cmd.args(["--db", "wallet.db", "serve-fleet"]);
        if daemon {
            cmd.arg("--daemon");
        }
        cmd.args(["--wallet", &seat(&first, 3997)]);
        cmd.args(["--wallet", &seat(&second, 3998)]);
        let said = refused(&mut cmd);
        for words in ANOTHER {
            assert!(
                said.contains(words),
                "daemon {daemon}: {words:?} in: {said}"
            );
        }
        assert_eq!(
            (kept(&first), kept(&second)),
            before,
            "daemon {daemon}: neither tenant's store was written"
        );
        for started in ["listening on", "Monitor started", "→ port"] {
            assert!(!said.contains(started), "daemon {daemon}: {said}");
        }
    }
    assert_eq!(restored_index(&first), 0, "the first tenant never opened");
}

/// A tenant whose file is not there yet. The judging pass opened it, and
/// the open made an empty file there before a later tenant was refused.
/// Now a file that is absent is not opened by the pass: after the refusal
/// the first tenant's folder holds no store, and the second's is byte for
/// byte as it was.
#[test]
fn a_fleet_makes_no_file_for_a_tenant_that_has_none_before_every_tenant_is_judged() {
    let first = a_store_of(&[]);
    for name in ["wallet.db", "wallet.db-wal", "wallet.db-shm"] {
        let _ = std::fs::remove_file(first.path().join(name));
    }
    let second = another_wallets_older_store();
    let before = kept(&second);

    let seat = |dir: &TempDir, port: u16| format!("{}:{port}", dir.path().display());
    let mut cmd = wallet(&first);
    cmd.args(["--db", "wallet.db", "serve-fleet"]);
    cmd.args(["--wallet", &seat(&first, 3997)]);
    cmd.args(["--wallet", &seat(&second, 3998)]);
    let said = refused(&mut cmd);
    for words in ANOTHER {
        assert!(said.contains(words), "{words:?} in: {said}");
    }
    assert!(
        !first.path().join("wallet.db").exists(),
        "no file was made for the tenant that had none: {said}"
    );
    assert!(
        kept(&second) == before,
        "the refused tenant's store was not written: {said}"
    );
}

/// `init` on a store that holds another key's wallet. `init` adds no user,
/// so the library's refusal of a second one was never met: it rewrote the
/// store's `storage_identity_key`, overwrote `.env` under `--force` (or
/// wrote one where there was none) and printed "Wallet initialized!", and
/// every later command refused the key it had just written. Now it is
/// refused before anything is written, with a new key and with one given:
/// the file, its settings row and `.env` are byte for byte as they were,
/// and no `.env` is made where there was none.
#[test]
fn init_on_a_store_of_another_keys_wallet_is_refused_and_writes_nothing() {
    let dir = a_store_of(&["5e"]);
    let given = "11".repeat(32);
    for with_env in [true, false] {
        if !with_env {
            std::fs::remove_file(dir.path().join(".env")).expect("take .env away");
        }
        let before = kept(&dir);
        assert_eq!(before.env.is_some(), with_env);
        for key in [None, Some(given.as_str())] {
            let mut cmd = wallet(&dir);
            cmd.args(["--db", "wallet.db", "init", "--force"]);
            if let Some(key) = key {
                cmd.args(["--key", key]);
            }
            let out = cmd.output().expect("run init");
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            assert!(!out.status.success(), "init must fail: {said}");
            for words in ANOTHER {
                assert!(said.contains(words), "{words:?} in: {said}");
            }
            let printed = String::from_utf8_lossy(&out.stdout);
            assert!(!printed.contains("Wallet initialized"), "{printed}");
            assert_eq!(kept(&dir), before, ".env {with_env}, key {key:?}");
        }
    }
    assert_eq!(on_the_file(&dir, None), 1, "no second user");
}
