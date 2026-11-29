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
    coin(storage, source, vout, sats, Some(spender)).await;
}

/// A coin of `source` at `vout` in the default basket: spent by `spender`
/// (not spendable) when one is named, else spendable.
async fn coin(storage: &StorageSqlx, source: &str, vout: i64, sats: i64, spender: Option<&str>) {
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
         VALUES (?, ?, ?, ?, ?, X'76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac', ?, 'P2PKH', ?, 1, 'storage', 'change', 'c', ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(row_of(storage, source).await)
    .bind(basket)
    .bind(vout)
    .bind(sats)
    .bind(source)
    .bind(i64::from(spender.is_none()))
    .bind(match spender {
        Some(spender) => Some(row_of(storage, spender).await),
        None => None,
    })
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
/// stays open and logs `refusal_hold_breach` at error once over two passes
/// (once a hold a process); an upgrade row's `failed` is its own word, no
/// breach.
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
    assert_eq!(lines.len(), 1, "one line over two passes: {lines:?}");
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

/// The clock at [`NOW`].
fn at_now() -> crate::tracker_host::tests::FixedClock {
    crate::tracker_host::tests::FixedClock(u64::try_from(NOW).unwrap())
}

/// One pass under `serve` over a store holding one refused payment of
/// 1,500 sats (held) and a spendable coin of `spendable` sats in the
/// default basket, with the error lines it logged.
async fn a_pass_beside_a_hold(
    spendable: i64,
) -> (
    crate::broadcast_reconcile::ServedPassReport,
    Vec<crate::test_support::Marked>,
) {
    let (storage, _) = wallet_storage().await;
    let txid = payment(&storage, 0x91, "sending", "unsent", 1_500).await;
    held(&storage, &txid).await;
    coin(&storage, &fixture_txid(0x92), 0, spendable, None).await;
    let (markers, _guard) = Markers::capture();
    let report = served_pass(&storage, &silent(), &at_now()).await;
    (report, markers.named("refusal_holds_share"))
}

/// T17 (change 5): the open holds' sum at exactly a quarter of the default
/// basket (`B` = the basket's spendable sum plus the held sum) logs
/// `refusal_holds_share` at error once on the pass; one sat below the share,
/// no error line.
#[tokio::test]
async fn the_served_pass_logs_at_error_at_the_share() {
    let (_, lines) = a_pass_beside_a_hold(4_500).await;
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].level, Some(tracing::Level::ERROR));
    let field = |name: &str| lines[0].fields.get(name).cloned();
    assert_eq!(field("held_satoshis").as_deref(), Some("1500"));
    assert_eq!(field("basket_satoshis").as_deref(), Some("6000"));
    assert_eq!(field("open").as_deref(), Some("1"));
    let (_, lines) = a_pass_beside_a_hold(4_501).await;
    assert!(lines.is_empty(), "one sat below the share: {lines:?}");
}

/// T18: with no hold the served pass's line is the base's, byte for byte;
/// with an open hold it gains the holds' clause.
#[tokio::test]
async fn a_quiet_served_pass_line_is_unchanged() {
    let (storage, _) = wallet_storage().await;
    let report = served_pass(&storage, &silent(), &at_now()).await;
    assert_eq!(report.summary(), QUIET_LINE);
    let (report, _) = a_pass_beside_a_hold(100_000).await;
    let line = report.summary();
    assert!(
        line.ends_with("; refusal holds: 1 open (1500 sats), 0 opened, 0 ended"),
        "{line}"
    );
}

/// The quiet served pass's line as the base writes it.
const QUIET_LINE: &str = "served pass: 0 sse event(s); tracker tick: 0 tracked (0 new), 0 proven creator(s) adopted (0 mined, 0 proof failed), 0 hint(s), 0 announced again (0 still not final), 0 re-ask(s): 0 mined, 0 without a proof, 0 moved, 0 stale followed up (0 known, 0 announced, 0 refused (a hint), 0 the monitor's), 0 fault(s); 0 poison retirement(s), 0 kept (a broadcaster took it); locked inputs: 0 due, 0 restored, 0 spent, 0 unknown; spend guard: 0 held, 0 released";

/// A payment of ours, `sending` with its request `unsent`, that holds no
/// input of ours.
async fn bare_payment(storage: &StorageSqlx, seed: u8) -> String {
    let txid = fixture_txid(seed);
    insert_tx(storage, user_of(storage).await, &txid, "sending").await;
    set_req(storage, &txid, "unsent").await;
    txid
}

/// Under `hold`, by `road` (the daemon's ticker).
const HOLDING: super::Holding =
    super::Holding::new(crate::config::RefusedPaymentCoins::Hold, Road::Daemon);

/// Row (1): a row another caller opened between a place's `is_held` read
/// and its own open is an open hold: the place's question answers held,
/// never a retire.
#[tokio::test]
async fn a_hold_another_caller_opened_after_the_read_is_held_and_never_retired() {
    let (storage, _) = wallet_storage().await;
    let txid = payment(&storage, 0xa1, "sending", "unsent", 2_000).await;
    assert!(
        !is_held(storage.pool(), &txid).await.unwrap(),
        "the place's read"
    );
    open(&storage, &txid, Road::CleanupAbandoned, REASON, NOW)
        .await
        .unwrap()
        .expect("another caller's open");
    let held = super::hold_on_absence(&storage, &txid, HOLDING, true, NOW + 1, None)
        .await
        .unwrap();
    assert_eq!(
        held,
        super::AtAbsence::Open,
        "an open row already there is held"
    );
    assert!(is_held(storage.pool(), &txid).await.unwrap());
}

/// Row (5): a dry run reads the inputs and writes nothing: a payment that
/// holds no input of ours is not listed as one that would be held (the
/// execute retires it); one that holds an input is.
#[tokio::test]
async fn the_dry_run_says_what_execute_would_do_and_writes_nothing() {
    let (storage, _) = wallet_storage().await;
    let bare = bare_payment(&storage, 0xa3).await;
    let holding = payment(&storage, 0xa4, "sending", "unsent", 700).await;
    let before = schema(&storage).await;
    let dry = |txid: String| {
        let storage = &storage;
        async move {
            super::hold_on_absence(storage, &txid, HOLDING, false, NOW, None)
                .await
                .unwrap()
        }
    };
    assert_eq!(
        dry(bare.clone()).await,
        super::AtAbsence::Retire,
        "no input of ours"
    );
    assert_eq!(
        dry(holding.clone()).await,
        super::AtAbsence::Held,
        "an input of ours"
    );
    assert_eq!(schema(&storage).await, before, "the dry run wrote nothing");
}

/// Row (7): a held payment retired as a member of a dead root. Its root of
/// ours died by a competitor's checked proof (`failed`, its request
/// `doubleSpend`), the chain followed up through a failed parent of ours:
/// the member's hold ends `competitor`, its end line names the root, and no
/// breach is logged. Beside T8, whose other road stays a breach.
#[tokio::test]
async fn a_held_member_of_a_root_a_competitors_proof_killed_ends_competitor() {
    let (storage, _) = wallet_storage().await;
    let user = user_of(&storage).await;
    let root = fixture_txid(0xb1);
    insert_tx(&storage, user, &root, "failed").await;
    set_req(&storage, &root, "doubleSpend").await;
    let middle = fixture_txid(0xb2);
    insert_tx(&storage, user, &middle, "failed").await;
    set_req(&storage, &middle, "invalid").await;
    locked_input(&storage, &root, 0, 3_000, &middle).await;
    let member = fixture_txid(0xb3);
    insert_tx(&storage, user, &member, "sending").await;
    set_req(&storage, &member, "unsent").await;
    locked_input(&storage, &middle, 0, 2_900, &member).await;
    held(&storage, &member).await;
    set_tx(&storage, &member, "failed").await;
    set_req(&storage, &member, "invalid").await;
    let (markers, _guard) = Markers::capture();
    let report = close_ended(&storage, &silent(), &opts(), NOW)
        .await
        .unwrap();
    assert_eq!(report.ended, [(member.clone(), EndedBy::Competitor)]);
    assert!(report.breaches.is_empty(), "{report:?}");
    assert!(markers.named("refusal_hold_breach").is_empty());
    let lines = markers.named("refusal_hold_ended");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        lines[0].fields.get("root").map(String::as_str),
        Some(root.as_str())
    );
    assert_eq!(
        ended(&storage, &member).await,
        (Some(NOW), Some("competitor".to_string()))
    );
}

/// Row (3), T17's addition: while the held sum stays past the share, the
/// error line is logged when it crosses and then once an hour: two passes
/// inside the hour log one line, a pass an hour on logs a second, and the
/// pass that finds the sum back under the share logs one line at info.
#[tokio::test]
async fn the_share_line_is_logged_once_an_hour_while_the_sum_stays_past_it() {
    let (storage, _) = wallet_storage().await;
    let txid = payment(&storage, 0xb5, "sending", "unsent", 1_500).await;
    held(&storage, &txid).await;
    coin(&storage, &fixture_txid(0xb6), 0, 4_500, None).await;
    let (markers, _guard) = Markers::capture();
    let clock = |at: i64| crate::tracker_host::tests::FixedClock(u64::try_from(at).unwrap());
    for at in [NOW, NOW + 60] {
        served_pass(&storage, &silent(), &clock(at)).await;
    }
    assert_eq!(
        markers.named("refusal_holds_share").len(),
        1,
        "inside the hour"
    );
    served_pass(&storage, &silent(), &clock(NOW + 3_600)).await;
    assert_eq!(markers.named("refusal_holds_share").len(), 2, "an hour on");
    coin(&storage, &fixture_txid(0xb7), 0, 100_000, None).await;
    served_pass(&storage, &silent(), &clock(NOW + 3_660)).await;
    assert_eq!(markers.named("refusal_holds_share").len(), 2);
    let under = markers.named("refusal_holds_under_share");
    assert_eq!(under.len(), 1, "{under:?}");
    assert_eq!(under[0].level, Some(tracing::Level::INFO));
}

/// Row (6): the clause's "opened" counts from the record: a hold another
/// process stamped before the previous close step and wrote after it (the
/// ticker stamps its pass's start) is counted on the next pass, once.
#[tokio::test]
async fn the_clause_counts_a_hold_stamped_before_the_previous_pass() {
    let (storage, _) = wallet_storage().await;
    let earlier = close_ended(&storage, &silent(), &opts(), NOW)
        .await
        .unwrap();
    let seen: std::collections::HashSet<String> = earlier.read_open.iter().cloned().collect();
    let txid = payment(&storage, 0xb9, "sending", "unsent", 900).await;
    open(&storage, &txid, Road::Daemon, REASON, NOW - 100)
        .await
        .unwrap()
        .expect("opened, stamped before the previous step");
    let second = close_ended(&storage, &silent(), &opts(), NOW + 60)
        .await
        .unwrap();
    assert_eq!(second.opened_since(&seen), 1);
    assert_eq!(
        second.clause(second.opened_since(&seen)),
        "; refusal holds: 1 open (900 sats), 1 opened, 0 ended"
    );
    let seen: std::collections::HashSet<String> = second.read_open.iter().cloned().collect();
    let third = close_ended(&storage, &silent(), &opts(), NOW + 120)
        .await
        .unwrap();
    assert_eq!(third.opened_since(&seen), 0, "counted once");
}

/// A payment retired before the hold setting: `failed`, its request
/// `invalid` carrying the library's refusal note when `hinted`, one input
/// of `sats` spent by it and not spendable.
async fn retired(storage: &StorageSqlx, seed: u8, sats: i64, hinted: bool) -> String {
    let txid = payment(storage, seed, "failed", "invalid", sats).await;
    let history = if hinted {
        r#"{"notes":[{"what":"sendWaitingHint","attempts":1}]}"#
    } else {
        "{}"
    };
    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
        .bind(history)
        .bind(&txid)
        .execute(storage.writer())
        .await
        .unwrap();
    txid
}

/// The upgrade pass under `hold` at [`NOW`].
async fn upgrade(storage: &StorageSqlx, at: i64) -> Option<super::UpgradeReport> {
    super::upgrade_pass(storage, crate::config::RefusedPaymentCoins::Hold, at)
        .await
        .unwrap()
}

/// The upgrade pass's marker, as the record holds it.
async fn marker(storage: &StorageSqlx) -> bool {
    crate::store::refusal_hold::upgrade_marked(storage.pool())
        .await
        .unwrap()
}

/// T19: the upgrade pass holds a row retired before the hold setting whose
/// input waits for the re-check: road `upgrade`, section 8's label, the
/// marker written; a second start holds nothing more.
#[tokio::test]
async fn the_upgrade_pass_holds_a_retired_row_awaiting_the_recheck() {
    let (storage, _) = wallet_storage().await;
    let txid = retired(&storage, 0xc1, 1_800, true).await;
    let report = upgrade(&storage, NOW).await.expect("the pass ran");
    assert_eq!(report.held, std::slice::from_ref(&txid));
    let holds = open_holds(storage.pool()).await.unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].road, "upgrade");
    assert_eq!(holds[0].reason, super::UPGRADE_REASON);
    assert_eq!((holds[0].held_inputs, holds[0].held_satoshis), (1, 1_800));
    assert!(marker(&storage).await);
    let later = retired(&storage, 0xc2, 900, true).await;
    assert!(upgrade(&storage, NOW + 60).await.is_none(), "once a store");
    assert!(!is_held(storage.pool(), &later).await.unwrap());
}

/// T20 (change 6): three rows: one below a failed parent of ours (skipped),
/// one with no refusal note (skipped), one with two inputs of which the
/// re-check found one spent for good (left out of the sums).
#[tokio::test]
async fn the_upgrade_pass_skips_descendants_unhinted_rows_and_spent_inputs() {
    let (storage, _) = wallet_storage().await;
    let user = user_of(&storage).await;
    let parent = fixture_txid(0xd0);
    insert_tx(&storage, user, &parent, "failed").await;
    let below = fixture_txid(0xd1);
    insert_tx(&storage, user, &below, "failed").await;
    set_req(&storage, &below, "invalid").await;
    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
        .bind(r#"{"notes":[{"what":"immediateBroadcastHint"}]}"#)
        .bind(&below)
        .execute(storage.writer())
        .await
        .unwrap();
    locked_input(&storage, &parent, 0, 500, &below).await;
    let unhinted = retired(&storage, 0xd2, 600, false).await;
    let two = retired(&storage, 0xd3, 700, true).await;
    let spent_source = fixture_txid(0xd4);
    locked_input(&storage, &spent_source, 0, 4_000, &two).await;
    let spent: i64 = sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ?")
        .bind(&spent_source)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO locked_input_checks (output_id, attempts, last_verdict) VALUES (?, 1, 'spent-proven')")
        .bind(spent)
        .execute(storage.writer())
        .await
        .unwrap();
    let report = upgrade(&storage, NOW).await.expect("the pass ran");
    assert_eq!(report.below_a_failed_parent, [below]);
    assert_eq!(report.no_refusal_hint, [unhinted]);
    assert_eq!(report.held, std::slice::from_ref(&two));
    let holds = open_holds(storage.pool()).await.unwrap();
    assert_eq!((holds[0].held_inputs, holds[0].held_satoshis), (1, 700));
    let listed = held_outpoints(storage.pool()).await.unwrap();
    assert!(!listed.contains(&(spent_source, 0)), "{listed:?}");
}

/// T21: under `release` the upgrade pass does not run: nothing read into
/// the record, no marker, no table; a later start under `hold` runs it.
#[tokio::test]
async fn the_upgrade_pass_does_not_run_under_release() {
    let (storage, _) = wallet_storage().await;
    let txid = retired(&storage, 0xe1, 1_100, true).await;
    let before = schema(&storage).await;
    let release = crate::config::RefusedPaymentCoins::Release;
    assert!(super::upgrade_pass(&storage, release, NOW)
        .await
        .unwrap()
        .is_none());
    assert_eq!(schema(&storage).await, before, "no table, no marker");
    let report = upgrade(&storage, NOW + 60).await.expect("ran under hold");
    assert_eq!(report.held, [txid]);
    assert!(marker(&storage).await);
}

/// R13 (T33's other half): `release-held --execute` over a hold whose proof
/// is the tracker's checked `mined` word (our header at 900 carries the
/// stored path's root) closes it `proof` and frees nothing: its input stays
/// spent by the payment, and neither the broadcaster nor a chain index is
/// asked (the verifier's port is never reached).
#[tokio::test]
async fn release_held_closes_on_the_trackers_mined_word_and_frees_nothing() {
    let carried = fixture_txid(0x71);
    let (storage, services, _clock) = mined_at_900(&carried).await;
    set_tx(&storage, &carried, "sending").await;
    set_req(&storage, &carried, "unsent").await;
    locked_input(&storage, &fixture_txid(0x72), 0, 3_000, &carried).await;
    held(&storage, &carried).await;
    let row = row_of(&storage, &carried).await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let verifier = crate::broadcast_verify::BroadcastVerifier::explicit(true, &base, Some(&base));
    let tick = opts();
    let releaser = super::release::Releaser {
        storage: &storage,
        services: &services,
        verifier: &verifier,
        tick: &tick,
        absence_minutes: 30,
    };
    let verdict = releaser.release(&carried, NOW).await.unwrap();
    assert_eq!(verdict, super::release::Verdict::Closed(EndedBy::Proof));
    assert_eq!(ended(&storage, &carried).await.1.as_deref(), Some("proof"));
    assert_eq!(inputs_of(&storage, &carried).await, [(0, Some(row))]);
    let status: String = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(&carried)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(status, "sending", "nothing retired");
}

/// R9: a dry run over a payment whose hold ended on a proof creates no
/// table: `sqlite_master` reads the same before and after.
#[tokio::test]
async fn a_dry_run_over_a_hold_ended_on_a_proof_creates_no_table() {
    let (storage, _) = wallet_storage().await;
    let txid = payment(&storage, 0x73, "sending", "unsent", 2_500).await;
    held(&storage, &txid).await;
    assert!(end(&storage, &txid, EndedBy::Proof, NOW).await.unwrap());
    let before = schema(&storage).await;
    let services = silent();
    let tick = opts();
    let holding = super::Holding::new(
        crate::config::RefusedPaymentCoins::Hold,
        Road::ReconcileBroadcasts,
    );
    let proof: super::ProofReading<'_> = Some((&services, &tick));
    let at = super::hold_on_absence(&storage, &txid, holding, false, NOW + 60, proof)
        .await
        .unwrap();
    assert_eq!(
        at,
        super::AtAbsence::Held,
        "the dry run says what execute would do"
    );
    assert_eq!(
        schema(&storage).await,
        before,
        "the dry run created no table"
    );
}

/// R11: the dry runs' preview of the upgrade pass, on a store it has not
/// run on, lists the rows it would hold and their sum, and writes nothing:
/// no hold, no marker, no table. The pass then holds the same rows.
#[tokio::test]
async fn the_upgrade_preview_lists_what_the_pass_would_hold_and_writes_nothing() {
    let (storage, _) = wallet_storage().await;
    let a = retired(&storage, 0xc5, 1_800, true).await;
    let b = retired(&storage, 0xc6, 700, true).await;
    let unhinted = retired(&storage, 0xc7, 400, false).await;
    let before = schema(&storage).await;
    let hold = crate::config::RefusedPaymentCoins::Hold;
    let preview = super::upgrade_preview(&storage, hold)
        .await
        .unwrap()
        .expect("two rows to hold");
    let mut listed: Vec<&str> = preview.would_hold.iter().map(|(t, _)| t.as_str()).collect();
    listed.sort_unstable();
    let mut want = [a.as_str(), b.as_str()];
    want.sort_unstable();
    assert_eq!(listed, want);
    assert_eq!(preview.satoshis(), 2_500);
    assert_eq!(preview.skipped.no_refusal_hint, [unhinted]);
    assert_eq!(preview.json()["satoshis"], 2_500);
    assert!(
        preview.lines()[0].contains("would hold 2 payment(s)"),
        "{:?}",
        preview.lines()
    );
    assert_eq!(
        schema(&storage).await,
        before,
        "the preview created no table"
    );
    assert!(!marker(&storage).await, "the preview wrote no marker");
    assert!(open_holds(storage.pool()).await.unwrap().is_empty());
    let release = crate::config::RefusedPaymentCoins::Release;
    assert!(super::upgrade_preview(&storage, release)
        .await
        .unwrap()
        .is_none());
    let report = upgrade(&storage, NOW).await.expect("the pass ran");
    let mut held = report.held.clone();
    held.sort_unstable();
    assert_eq!(held, want);
    assert!(
        super::upgrade_preview(&storage, hold)
            .await
            .unwrap()
            .is_none(),
        "once marked, the preview lists nothing"
    );
}

/// R12: the walk's root must be a transaction of ours. A held payment whose
/// listed input came from a received transaction that reads `failed` with
/// its request `doubleSpend` is not ended `competitor` by that row: the
/// payment `failed` by another road stays a breach, its hold open.
#[tokio::test]
#[ignore = "planted red: at the base the walk ends the hold on a received transaction's words"]
async fn a_held_payment_below_a_received_root_is_a_breach_not_a_competitor() {
    let (storage, _) = wallet_storage().await;
    let user = user_of(&storage).await;
    let received = fixture_txid(0xb5);
    insert_tx(&storage, user, &received, "failed").await;
    set_req(&storage, &received, "doubleSpend").await;
    sqlx::query("UPDATE transactions SET is_outgoing = 0 WHERE txid = ?")
        .bind(&received)
        .execute(storage.writer())
        .await
        .unwrap();
    let member = fixture_txid(0xb6);
    insert_tx(&storage, user, &member, "sending").await;
    set_req(&storage, &member, "unsent").await;
    locked_input(&storage, &received, 0, 2_900, &member).await;
    held(&storage, &member).await;
    set_tx(&storage, &member, "failed").await;
    set_req(&storage, &member, "invalid").await;
    let report = close_ended(&storage, &silent(), &opts(), NOW)
        .await
        .unwrap();
    assert!(report.ended.is_empty(), "{report:?}");
    assert_eq!(report.breaches, [member.clone()]);
    assert!(is_held(storage.pool(), &member).await.unwrap());
}
