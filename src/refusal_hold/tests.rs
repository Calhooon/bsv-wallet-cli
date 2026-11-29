//! The hold record and its close step, T3 to T8 of the hold default's plan.
//! Every store is real SQLite; the services are the toolbox's
//! `MockWalletServices`, so nothing reaches the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageWriter};
use sqlx::{ConnectOptions, Connection};

use super::{close_ended, end, held_outpoints, is_held, open, open_holds, EndedBy, Road};
use crate::test_support::{fixture_txid, Markers};
use crate::tracker_host::tests::{header, insert_tx, mined_at_900, opts, wallet_storage};

const REASON: &str = "refused by the broadcaster, absent from every chain index";
const NOW: i64 = 1_800_000_000;

async fn user_of(storage: &StorageSqlx) -> i64 {
    sqlx::query_scalar("SELECT user_id FROM users LIMIT 1")
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

async fn row_of(storage: &StorageSqlx, txid: &str) -> i64 {
    sqlx::query_scalar("SELECT transaction_id FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// A coin of `source` (planted `completed` when the store holds no row for
/// it) at `vout`, locked by our payment `spender`: not spendable, spent by
/// it, as the library leaves a payment's inputs.
async fn locked_input(storage: &StorageSqlx, source: &str, vout: i64, sats: i64, spender: &str) {
    let user = user_of(storage).await;
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM transactions WHERE txid = ?")
        .bind(source)
        .fetch_optional(storage.pool())
        .await
        .unwrap();
    if found.is_none() {
        insert_tx(storage, user, source, "completed").await;
    }
    let basket = storage
        .find_or_create_default_basket(user)
        .await
        .unwrap()
        .basket_id;
    sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, output_description, spent_by, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, X'76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac', ?, 'P2PKH', 0, 1, 'storage', 'change', 'c', ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(row_of(storage, source).await)
    .bind(basket)
    .bind(vout)
    .bind(sats)
    .bind(source)
    .bind(row_of(storage, spender).await)
    .execute(storage.writer())
    .await
    .unwrap();
}

/// A payment of ours, `status`, with its proof request `req` and one locked
/// input of `sats`.
async fn payment(storage: &StorageSqlx, seed: u8, status: &str, req: &str, sats: i64) -> String {
    let txid = fixture_txid(seed);
    insert_tx(storage, user_of(storage).await, &txid, status).await;
    set_req(storage, &txid, req).await;
    locked_input(
        storage,
        &fixture_txid(seed.wrapping_add(100)),
        0,
        sats,
        &txid,
    )
    .await;
    txid
}

async fn set_req(storage: &StorageSqlx, txid: &str, status: &str) {
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, ?, 0, '{}', 0, '{}', X'00', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP) \
         ON CONFLICT (txid) DO UPDATE SET status = excluded.status",
    )
    .bind(txid)
    .bind(status)
    .execute(storage.writer())
    .await
    .unwrap();
}

/// Set the payment's transaction word to `word`.
async fn set_tx(storage: &StorageSqlx, txid: &str, word: &str) {
    let changed = sqlx::query("UPDATE transactions SET status = ? WHERE txid = ?")
        .bind(word)
        .bind(txid)
        .execute(storage.writer())
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 1, "{txid} has one transaction row");
}

/// `(ended_at, ended_by)` of `txid`'s hold row.
async fn ended(storage: &StorageSqlx, txid: &str) -> (Option<i64>, Option<String>) {
    sqlx::query_as("SELECT ended_at, ended_by FROM refusal_holds WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// The store's schema: every object's type and name, sorted.
async fn schema(storage: &StorageSqlx) -> Vec<(String, String)> {
    sqlx::query_as("SELECT type, name FROM sqlite_master ORDER BY type, name")
        .fetch_all(storage.pool())
        .await
        .unwrap()
}

/// The payment's inputs as the store holds them: `(spendable, spent_by)`.
async fn inputs_of(storage: &StorageSqlx, txid: &str) -> Vec<(i64, Option<i64>)> {
    sqlx::query_as(
        "SELECT spendable, spent_by FROM outputs WHERE spent_by = \
         (SELECT transaction_id FROM transactions WHERE txid = ?)",
    )
    .bind(txid)
    .fetch_all(storage.pool())
    .await
    .unwrap()
}

/// A header service that answers nothing: a live hold's tracker read
/// faults, and ends nothing.
fn silent() -> MockWalletServices {
    MockWalletServices::builder().build()
}

async fn held(storage: &StorageSqlx, txid: &str) -> super::Opened {
    open(storage, txid, Road::CleanupAbandoned, REASON, NOW)
        .await
        .unwrap()
        .expect("a hold opened")
}

/// T3 (nit 2): the inputs are keyed by the holding txid, so an outpoint an
/// ended hold once listed is recorded again when a later payment holds it;
/// an open is idempotent.
#[tokio::test]
async fn a_later_hold_of_an_outpoint_an_ended_hold_listed_is_recorded() {
    let (storage, _) = wallet_storage().await;
    let first = payment(&storage, 0x31, "sending", "unsent", 4_000).await;
    let source = fixture_txid(0x31 + 100);
    let opened = held(&storage, &first).await;
    assert_eq!((opened.held_inputs, opened.held_satoshis), (1, 4_000));
    assert!(open(&storage, &first, Road::Daemon, REASON, NOW + 1)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        held_outpoints(storage.pool()).await.unwrap(),
        [(source.clone(), 0)]
    );
    assert!(end(&storage, &first, EndedBy::Operator, NOW + 2)
        .await
        .unwrap());
    assert!(held_outpoints(storage.pool()).await.unwrap().is_empty());

    let later = payment(&storage, 0x32, "sending", "unsent", 0).await;
    sqlx::query("UPDATE outputs SET spent_by = ? WHERE txid = ? AND vout = 0")
        .bind(row_of(&storage, &later).await)
        .bind(&source)
        .execute(storage.writer())
        .await
        .unwrap();
    let opened = held(&storage, &later).await;
    assert_eq!((opened.held_inputs, opened.held_satoshis), (2, 4_000));
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT txid, source_txid, vout FROM refusal_hold_inputs WHERE source_txid = ? ORDER BY txid",
    )
    .bind(&source)
    .fetch_all(storage.pool())
    .await
    .unwrap();
    let mut expected = vec![
        (first.clone(), source.clone(), 0),
        (later.clone(), source.clone(), 0),
    ];
    expected.sort();
    assert_eq!(
        rows, expected,
        "each hold lists the outpoint as its own row"
    );
    assert!(!is_held(storage.pool(), &first).await.unwrap());
    assert!(is_held(storage.pool(), &later).await.unwrap());
    assert!(held_outpoints(storage.pool())
        .await
        .unwrap()
        .contains(&(source, 0)));
}

/// T4 (nit 1): on a store without the record's tables every read answers
/// none, and neither the reads nor the close step create a table; with
/// another connection holding the write lock, the reads still answer.
#[tokio::test]
async fn the_hold_reads_create_no_schema_and_answer_none() {
    let (_dir, db) = crate::test_support::temp_db();
    let storage = StorageSqlx::open(&db).await.unwrap();
    storage
        .migrate("hold-reads", &("02".to_string() + &"ab".repeat(32)))
        .await
        .unwrap();
    storage.make_available().await.unwrap();
    storage
        .find_or_insert_user(&("02".to_string() + &"cd".repeat(32)))
        .await
        .unwrap();
    let txid = payment(&storage, 0x41, "sending", "unsent", 1_000).await;
    let before = schema(&storage).await;
    assert!(before.iter().all(|(_, n)| !n.starts_with("refusal_hold")));
    assert!(!is_held(storage.pool(), &txid).await.unwrap());
    assert!(held_outpoints(storage.pool()).await.unwrap().is_empty());
    assert!(open_holds(storage.pool()).await.unwrap().is_empty());
    let report = close_ended(&storage, &silent(), &opts(), NOW)
        .await
        .unwrap();
    assert_eq!(report, super::CloseReport::default());
    assert_eq!(schema(&storage).await, before, "the reads created nothing");

    held(&storage, &txid).await;
    let tables: Vec<_> = schema(&storage)
        .await
        .into_iter()
        .filter(|(_, n)| n.starts_with("refusal_hold"))
        .map(|(_, n)| n)
        .collect();
    assert_eq!(
        tables,
        ["refusal_hold_inputs", "refusal_hold_meta", "refusal_holds"],
        "an open, a writer, creates the three tables"
    );

    let mut holder = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&db)
        .connect()
        .await
        .unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut holder)
        .await
        .unwrap();
    crate::test_support::no_busy_wait(storage.pool()).await;
    assert!(is_held(storage.pool(), &txid).await.unwrap());
    assert_eq!(held_outpoints(storage.pool()).await.unwrap().len(), 1);
    assert_eq!(open_holds(storage.pool()).await.unwrap().len(), 1);
    sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
    holder.close().await.unwrap();
}

/// T5: the store's `completed` ends the hold `proof`; the inputs stay spent
/// by the payment.
#[tokio::test]
async fn a_hold_ends_on_the_stores_completed_word() {
    let (storage, _) = wallet_storage().await;
    let txid = payment(&storage, 0x51, "sending", "unsent", 2_500).await;
    held(&storage, &txid).await;
    let report = close_ended(&storage, &silent(), &opts(), NOW)
        .await
        .unwrap();
    assert!(report.ended.is_empty(), "no proof yet: {report:?}");
    assert_eq!((report.open, report.open_satoshis), (1, 2_500));

    set_tx(&storage, &txid, "completed").await;
    set_req(&storage, &txid, "completed").await;
    let (markers, _guard) = Markers::capture();
    let report = close_ended(&storage, &silent(), &opts(), NOW + 60)
        .await
        .unwrap();
    assert_eq!(report.ended, [(txid.clone(), EndedBy::Proof)]);
    assert_eq!(report.open, 0);
    assert_eq!(
        ended(&storage, &txid).await,
        (Some(NOW + 60), Some("proof".to_string()))
    );
    assert!(!is_held(storage.pool(), &txid).await.unwrap());
    let row = row_of(&storage, &txid).await;
    assert_eq!(inputs_of(&storage, &txid).await, [(0, Some(row))]);
    let lines = markers.named("refusal_hold_ended");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].level, Some(tracing::Level::WARN));
    assert_eq!(
        lines[0].fields.get("ended_by").map(String::as_str),
        Some("proof")
    );
}

/// One pass of the served loop as `serve` runs it: no SSE, no feed.
async fn served_pass(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    clock: &crate::tracker_host::tests::FixedClock,
) -> crate::broadcast_reconcile::ServedPassReport {
    crate::broadcast_reconcile::run_served_pass(
        storage,
        services,
        clock,
        &opts(),
        None,
        None,
        crate::broadcast_reconcile::DEFAULT_ABSENCE_MINUTES,
    )
    .await
    .unwrap()
}

/// T6 (change 3): under `serve`, no monitor: the tracker's word `mined(900)`
/// with a path our header at 900 carries ends the hold `proof` on the
/// served loop's pass, the transaction still `unproven`; a path our header
/// does not carry ends nothing.
#[tokio::test]
async fn a_held_payment_mined_under_serve_ends_its_hold() {
    let carried = fixture_txid(0x61);
    let (storage, services, clock) = mined_at_900(&carried).await;
    set_tx(&storage, &carried, "sending").await;
    set_req(&storage, &carried, "unsent").await;
    locked_input(&storage, &fixture_txid(0x62), 0, 3_000, &carried).await;
    held(&storage, &carried).await;
    let report = served_pass(&storage, &services, &clock).await;
    println!("{}", report.summary());
    assert_eq!(report.holds.ended, [(carried.clone(), EndedBy::Proof)]);
    assert_eq!(ended(&storage, &carried).await.1.as_deref(), Some("proof"));
    let status: String = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(&carried)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_ne!(
        status, "completed",
        "the tracker's word ended it, not the store's"
    );
    assert!(!report.is_quiet(), "an ended hold is news");

    let other = fixture_txid(0x63);
    let (storage, services, clock) = mined_at_900(&other).await;
    set_tx(&storage, &other, "sending").await;
    locked_input(&storage, &fixture_txid(0x64), 0, 3_000, &other).await;
    held(&storage, &other).await;
    services.set_header_for_height(header(900, &fixture_txid(0x65), 0));
    let report = served_pass(&storage, &services, &clock).await;
    assert!(report.holds.ended.is_empty(), "{:?}", report.holds);
    assert_eq!(report.holds.open, 1);
    assert!(is_held(storage.pool(), &other).await.unwrap());
}

/// T7: the transaction `failed` with its request `doubleSpend` (the
/// competitor door's word) ends the hold `competitor`.
#[tokio::test]
async fn a_hold_ends_on_a_competitors_checked_proof() {
    let (storage, _) = wallet_storage().await;
    let txid = payment(&storage, 0x71, "sending", "unsent", 1_500).await;
    held(&storage, &txid).await;
    set_tx(&storage, &txid, "failed").await;
    set_req(&storage, &txid, "doubleSpend").await;
    let report = close_ended(&storage, &silent(), &opts(), NOW)
        .await
        .unwrap();
    assert_eq!(report.ended, [(txid.clone(), EndedBy::Competitor)]);
    assert!(report.breaches.is_empty());
    assert_eq!(
        ended(&storage, &txid).await,
        (Some(NOW), Some("competitor".to_string()))
    );
}

/// T8: a held payment `failed` by another road (its request `invalid`)
/// stays open and logs `refusal_hold_breach` at error, each pass; an
/// upgrade row's `failed` is its own word, no breach.
#[tokio::test]
async fn a_held_payment_failed_by_another_road_stays_open_and_logs_the_breach() {
    let (storage, _) = wallet_storage().await;
    let txid = payment(&storage, 0x81, "sending", "unsent", 1_200).await;
    held(&storage, &txid).await;
    set_tx(&storage, &txid, "failed").await;
    set_req(&storage, &txid, "invalid").await;
    let upgraded = payment(&storage, 0x82, "failed", "invalid", 800).await;
    open(&storage, &upgraded, Road::Upgrade, "an upgrade row", NOW)
        .await
        .unwrap()
        .unwrap();
    let (markers, _guard) = Markers::capture();
    for pass in 0..2 {
        let report = close_ended(&storage, &silent(), &opts(), NOW + pass)
            .await
            .unwrap();
        assert!(report.ended.is_empty(), "{report:?}");
        assert_eq!(report.breaches, [txid.as_str()]);
        assert_eq!((report.open, report.open_satoshis), (2, 2_000));
    }
    assert_eq!(ended(&storage, &txid).await, (None, None));
    assert!(is_held(storage.pool(), &upgraded).await.unwrap());
    let lines = markers.named("refusal_hold_breach");
    assert_eq!(lines.len(), 2, "one line each pass: {lines:?}");
    assert_eq!(lines[0].level, Some(tracing::Level::ERROR));
    assert_eq!(lines[0].txid.as_deref(), Some(txid.as_str()));
    assert_eq!(
        lines[0].fields.get("tx_status").map(String::as_str),
        Some("failed")
    );
    assert_eq!(
        lines[0].fields.get("req_status").map(String::as_str),
        Some("invalid")
    );
}
