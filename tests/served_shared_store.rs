//! A wallet added to a store this wallet is serving (#764). A store holds
//! one wallet, and this wallet has no door that adds a second; another
//! program writing to the same file can. The wallet library finds it at
//! its next write: that write is refused with nothing written, and the
//! library ends the store, so every read after it, by any handle, is the
//! refusal too.
//!
//! The served doors answer that refusal 409 `CONFLICT` in the library's
//! words wherever they meet it: from the library's own door (the first
//! `createAction`'s write, and a read such as `listOutputs` after it), and
//! from this wallet's own reads ahead of a door, which meet the raw error
//! of the ended store: the spend guard and the spend gate of a second
//! `createAction`, the gate's read of `signAction`'s `sendWith`, the abort
//! guard of `abortAction`, and the host read `GET /health`. Before, those
//! answered 500 `INTERNAL_ERROR` (or the abort's 400 `ERROR`).
//!
//! The store is a file in a temp dir, served in this process by the router
//! `serve` builds; the second wallet is a user and a transaction of its own,
//! written by SQL on a connection of its own. "Nothing written" is read off the file by a
//! third connection that cannot write: every row of every table, before the
//! calls and after. The wallet is paid 4,500 sats through its door first,
//! so the first `createAction` passes the gate and reaches the library's
//! write; and it has served one `createAction` already (refused for funds),
//! as a serving wallet has, so the tables this wallet makes when it first
//! needs them are there.
//!
//! A write of this wallet's own is refused the same way (#767): each goes
//! through the library's roads that read the one-wallet rule as the write
//! begins, none to the store's writer directly. The second test is the
//! wallet that has served no `createAction` yet: the first one after the
//! other program's write meets this wallet's own first write, the table the
//! spend guard makes at first need. It is refused 409 and the table is not
//! made, where before it landed (an empty `spend_guard_holds`). Random
//! throwaway keys, a mock broadcaster, the process's network sealed:
//! nothing is sent.

#[path = "../src/test_support/chain_tracker.rs"]
mod chain_tracker;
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
use support::*;

use std::path::Path;
use std::sync::Arc;

use axum::http::StatusCode;
use bsv_wallet_toolbox::StorageSqlx;
use serde_json::{json, Value};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection, Row, SqliteConnection};

/// Every row of every table of the file at `db`, as SQLite quotes it, read
/// on a connection that cannot write.
async fn every_row(db: &Path) -> String {
    let mut conn: SqliteConnection = SqliteConnectOptions::new()
        .filename(db)
        .read_only(true)
        .connect()
        .await
        .expect("open to read");
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
         ORDER BY name",
    )
    .fetch_all(&mut conn)
    .await
    .expect("the tables");
    let mut all = String::new();
    for table in tables {
        let columns: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT name FROM pragma_table_info('{table}') ORDER BY cid"
        )))
        .fetch_all(&mut conn)
        .await
        .expect("the columns");
        let quoted: Vec<String> = columns.iter().map(|c| format!("quote(\"{c}\")")).collect();
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM \"{table}\" ORDER BY 1",
            quoted.join(" || ',' || ")
        )))
        .fetch_all(&mut conn)
        .await
        .expect("the rows");
        all.push_str(&format!("-- {table}: {} row(s)\n", rows.len()));
        for row in rows {
            all.push_str(&row.get::<String, _>(0));
            all.push('\n');
        }
    }
    conn.close().await.expect("close");
    all
}

/// Another program adds a wallet to the file at `db`: a user and what makes
/// it a wallet, a transaction of its own, on a connection of its own.
async fn another_program_adds_a_wallet(db: &Path) {
    let mut conn = SqliteConnectOptions::new()
        .filename(db)
        .connect()
        .await
        .expect("open");
    let added = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO users (identity_key, active_storage) VALUES ('02{}', '')",
        "5e".repeat(32)
    )))
    .execute(&mut conn)
    .await
    .expect("the second wallet");
    assert_eq!(added.rows_affected(), 1);
    let held = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, \
         description) VALUES (?, 'completed', 'held-5e', 0, 1, 'a payment of its own')",
    )
    .bind(added.last_insert_rowid())
    .execute(&mut conn)
    .await
    .expect("its transaction");
    assert_eq!(held.rows_affected(), 1);
    conn.close().await.expect("close");
}

/// `createAction`: 1,000 sats to another key, signed and not sent, out of
/// the received payment.
fn create() -> Value {
    json!({
        "description": "an action on a shared store",
        "outputs": [{
            "lockingScript": hex::encode(other_lock()),
            "satoshis": 1000,
            "outputDescription": "a payment",
        }],
        "options": { "noSend": true },
        "allowPending": "received",
    })
}

/// The refusal as every door answers it: 409 `CONFLICT`, the library's
/// words about this store.
fn assert_shared(door: &str, (status, body): &(StatusCode, Value)) {
    assert_eq!(*status, StatusCode::CONFLICT, "{door}: {body}");
    assert_eq!(body["code"], "CONFLICT", "{door}: {body}");
    let message = body["message"].as_str().expect("a message");
    for words in [
        "Shared store: \"served-internalize-door\" (",
        "holds another wallet, and a store holds one",
    ] {
        assert!(message.contains(words), "{door}: {words:?} in: {message}");
    }
}

/// The table the spend guard makes when it first needs it, as
/// [`every_row`] heads a table.
const GUARDS_TABLE: &str = "-- spend_guard_holds: ";

/// A wallet served on the file `wallet.db` of `dir`, paid 4,500 sats through
/// its door, its store whole and one wallet's (a read answers): the router
/// and the payment.
async fn a_served_wallet(dir: &tempfile::TempDir) -> (axum::Router, Paid) {
    seal::seal_network();
    let db = dir.path().join("wallet.db");
    let paid = Paid::new();
    let storage = StorageSqlx::open(db.to_str().expect("a path"))
        .await
        .expect("the file");
    let roots = [(PARENT_HEIGHT, paid.parent.as_str())];
    let storage = rooted(storage, &paid.root, Some(&roots)).await;
    let (wallet, app) = served_on(&paid.root, storage, Arc::new(accepting())).await;
    admitted(&app, &paid.tx, paid.payment()).await;
    assert_eq!(balance(&wallet).await, 4_500);
    let (status, body) = post_to(&app, "/listOutputs", json!({ "basket": "default" })).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (app, paid)
}

#[tokio::test]
async fn a_wallet_added_from_outside_is_409_at_every_door_and_nothing_is_written() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("wallet.db");
    let (app, paid) = a_served_wallet(&dir).await;
    let list = json!({ "basket": "default" });

    // One `createAction` served before, refused for funds at the gate: the
    // spend guard has made its table.
    let mut over = create();
    over["outputs"][0]["satoshis"] = json!(1_000_000);
    let (status, body) = post_to(&app, "/createAction", over).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");

    another_program_adds_a_wallet(&db).await;
    let before = every_row(&db).await;
    assert!(before.contains(GUARDS_TABLE), "the guard's table is there");

    // The library's write finds the second wallet, writes nothing and ends
    // the store.
    assert_shared(
        "createAction, at the library's write",
        &post_to(&app, "/createAction", create()).await,
    );
    // From here every read of this wallet's own, ahead of a door, meets the
    // ended store's raw error.
    assert_shared(
        "createAction, at the spend guard",
        &post_to(&app, "/createAction", create()).await,
    );
    assert_shared(
        "signAction, at the spend gate's read of sendWith",
        &post_to(
            &app,
            "/signAction",
            json!({
                "reference": "bm8gc3VjaCBhY3Rpb24=",
                "spends": {},
                "options": { "sendWith": [paid.txid] },
            }),
        )
        .await,
    );
    assert_shared(
        "abortAction, at the abort guard",
        &post_to(
            &app,
            "/abortAction",
            json!({ "reference": "bm8gc3VjaCBhY3Rpb24=" }),
        )
        .await,
    );
    assert_shared("listOutputs", &post_to(&app, "/listOutputs", list).await);
    assert_shared("GET /health", &get_from(&app, "/health").await);

    assert_eq!(every_row(&db).await, before, "nothing was written");
}

/// No write of this wallet's own lands after the other program's (#767).
/// The wallet has served no `createAction`, so its spend guard's table is
/// not made yet; the first `createAction` after the second wallet stands
/// would make it, and that write is this wallet's own, ahead of the
/// library's door. It is refused as the library's own write is, the table
/// is not made, and the doors after it answer the same.
#[tokio::test]
async fn a_wallet_added_from_outside_ends_this_wallets_own_writes_too() {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = dir.path().join("wallet.db");
    let (app, _) = a_served_wallet(&dir).await;

    another_program_adds_a_wallet(&db).await;
    let before = every_row(&db).await;
    assert!(
        !before.contains(GUARDS_TABLE),
        "no table of the guard's yet"
    );

    assert_shared(
        "createAction, at the spend guard's own first write",
        &post_to(&app, "/createAction", create()).await,
    );
    let after = every_row(&db).await;
    assert!(!after.contains(GUARDS_TABLE), "the guard's table was made");
    assert_eq!(after, before, "nothing was written");

    assert_shared(
        "createAction, again",
        &post_to(&app, "/createAction", create()).await,
    );
    let list = json!({ "basket": "default" });
    assert_shared("listOutputs", &post_to(&app, "/listOutputs", list).await);
    assert_shared("GET /health", &get_from(&app, "/health").await);
    assert_eq!(every_row(&db).await, before, "nothing was written");
}
