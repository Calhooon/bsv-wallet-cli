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

use std::process::Command;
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

/// A wallet folder made by `init` whose file then holds one user for each
/// of `bytes`, written by SQL: the identity `02` and the byte thirty-two
/// times.
fn a_store_of(bytes: &[&str]) -> TempDir {
    let dir = TempDir::new().expect("temp dir");
    init(&dir);
    for (held, byte) in bytes.iter().enumerate() {
        let user = format!(
            "INSERT INTO users (identity_key, active_storage) VALUES ('02{}', '')",
            byte.repeat(32)
        );
        assert_eq!(on_the_file(&dir, Some(&user)), held as i64 + 1);
    }
    dir
}

/// Runs `cmd`, which must exit non-zero, and answers what it said.
fn refused(cmd: &mut Command) -> String {
    let out = cmd.output().expect("run");
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{cmd:?} must fail: {said}");
    said
}

/// `serve`, `daemon`, a tenant of `serve-fleet` (with and without
/// `--daemon`) and the commands that open a store by each of the other
/// roads (a context: `balance`, `actions`; the file alone: `tick`, `ui`,
/// `repair-chain`; `init` on a wallet's folder stops before its file, on
/// the `.env` it would overwrite): on a store of two users each exits non-zero with the plain
/// words, serves nothing, and leaves the file's users as they were.
#[test]
fn a_store_of_two_users_is_not_opened_and_the_person_is_told_what_to_do() {
    // `init` makes the file and no user: the two are the sharing version's.
    let dir = a_store_of(&["5e", "6f"]);

    for command in [
        vec!["serve"],
        vec!["daemon"],
        vec!["serve-fleet", "--wallet", ".:3999"],
        vec!["serve-fleet", "--daemon", "--wallet", ".:3999"],
        vec!["balance"],
        vec!["actions"],
        vec!["tick"],
        vec!["ui"],
        vec!["repair-chain"],
    ] {
        let said = refused(
            wallet(&dir)
                .args(["--db", "wallet.db", "--port", "3999"])
                .args(&command),
        );
        for words in [
            "holds more than one wallet",
            "this version opens only a database that holds one",
            "nothing in it was changed",
            "Keep running the version that made it until each of its wallets has a database of its own",
            // The library's own refusal, as the cause.
            "Shared store: ",
        ] {
            assert!(said.contains(words), "{command:?}: {words:?} in: {said}");
        }
        assert!(!said.contains("listening on"), "{command:?}: {said}");
    }
    assert_eq!(on_the_file(&dir, None), 2, "the file's users as they were");
}

/// A root key that is not the store's (the store holds one user, another
/// wallet's): before, the store took the second identity in; now the wallet
/// is not built, the person reads which two settings to check, and the
/// store still holds its one user.
#[test]
fn another_root_key_on_a_store_is_refused_and_adds_no_user() {
    let dir = a_store_of(&["5e"]);
    let said = refused(wallet(&dir).args(["--db", "wallet.db", "balance"]));
    for words in [
        "holds another wallet than the one the root key given for it names",
        "nothing was written",
        "ROOT_KEY",
        "--db",
        "Shared store: ",
    ] {
        assert!(said.contains(words), "{words:?} in: {said}");
    }
    assert_eq!(on_the_file(&dir, None), 1, "no second user");
}
