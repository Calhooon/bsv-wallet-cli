//! Phase (c) of `reconcile-outputs` (#755): a coin turned off on a spend
//! that has left the chain is offered again, and only that coin.
//!
//! A real migrated store and the wallet library's mock services behind the
//! command's own probe (`probe_input_spend`), so each test reads the answer
//! the library's ladder gives (`is_utxo_with_spender`) as the command reads
//! it. `UnspentHint` is the ladder's word for two providers each answering
//! "unspent"; one clean "unspent" beside a provider that could not look is
//! its `Unknown` (the library's `the_utxo_verdict_is_the_rule_from_every_start`).
//! Nothing reaches the network.

use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::{BoundSpender, UtxoVerdict};
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};

use super::{back_on_lines, chain_check_lines, reconcile, OutputsReport};
use crate::commands::balance::BasketTally;
use crate::commands::cleanup_abandoned::InputSpend;
use crate::commands::cleanup_abandoned::{probe_input_spend, stored_locking_script};
use crate::store::back_on::{HELD, SPENT_HERE, WATCHED};
use crate::test_support::coins::{coin, storage_for};
use crate::tracker_host::TickOptions;
// A coin's `(spendable, spent_by)`, and a header at a height with a root.
use crate::tracker_words_witnesses::{header, output_state as flag};

type Answer = (UtxoVerdict, Option<BoundSpender>);

/// The frozen record's table, as the tracker host creates it.
const FROZEN_TABLE: &str = "CREATE TABLE frozen_outpoints (txid TEXT NOT NULL, \
     vout INTEGER NOT NULL, cursor INTEGER NOT NULL, frozen_at INTEGER NOT NULL, \
     PRIMARY KEY (txid, vout))";

/// The spend guard's table, as the guard creates it.
const GUARD_TABLE: &str = "CREATE TABLE spend_guard_holds (output_id INTEGER PRIMARY KEY, \
     txid TEXT NOT NULL, held_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)";

/// Two providers each answered "unspent".
const UNSPENT: Answer = (UtxoVerdict::UnspentHint, None);

/// A stranger's spend, its bytes naming the coin and its proof checked.
fn mined_spend() -> Answer {
    let txid = "98".repeat(32);
    let confirmed = true;
    (UtxoVerdict::Spent, Some(BoundSpender { txid, confirmed }))
}

/// One pass over `storage` with every probe answered `answer`: the report,
/// and how many times the chain was asked.
async fn pass(
    storage: &StorageSqlx,
    execute: bool,
    max: usize,
    answer: Answer,
) -> (OutputsReport, usize) {
    let services = MockWalletServices::builder()
        .is_utxo_with_spender_response(MockResponse::Success(answer))
        .build();
    let report = reconcile(storage, execute, max, |src, vout| {
        let services = &services;
        async move {
            let script = stored_locking_script(storage.pool(), &src, vout).await;
            probe_input_spend(services, &src, vout, script.as_deref()).await
        }
    })
    .await
    .unwrap();
    (report, services.call_count("is_utxo_with_spender"))
}

/// A store with one mined coin of 5,000 sats in the default basket, turned
/// off as phase (b) leaves it: (store, user, basket, the coin's row, txid).
async fn relinquished() -> (StorageSqlx, i64, i64, i64, String) {
    let (storage, user, basket) = storage_for(&"02".repeat(33)).await;
    let txid = "c1".repeat(32);
    let id = coin(&storage, (user, basket), &txid, false, Some(900), 5_000, 9).await;
    turn_off(&storage, id).await;
    (storage, user, basket, id, txid)
}

pub(super) async fn turn_off(storage: &StorageSqlx, id: i64) {
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = NULL WHERE output_id = ?")
        .bind(id)
        .write_on(storage)
        .await
        .unwrap();
}

/// A transaction of ours with `raw` for its bytes: its row.
async fn our_tx(storage: &StorageSqlx, user: i64, txid: &str, status: &str, raw: &[u8]) -> i64 {
    let row = crate::test_support::holds::refused_payment(storage, user, txid, &txid[..8]).await;
    sqlx::query("UPDATE transactions SET status = ?, raw_tx = ?, description = 'ours' WHERE transaction_id = ?")
        .bind(status)
        .bind(raw)
        .bind(row)
        .write_on(storage)
        .await
        .unwrap();
    row
}

/// Name the transaction `row` as the spender of the coin `id`.
async fn spent_by(storage: &StorageSqlx, id: i64, row: i64) {
    sqlx::query("UPDATE outputs SET spent_by = ? WHERE output_id = ?")
        .bind(row)
        .bind(id)
        .write_on(storage)
        .await
        .unwrap();
}

/// A pass whose every probe would answer "unspent", over a coin that must
/// stay off unasked, its spender `spender`: what the report names left off.
async fn stays_off(
    storage: &StorageSqlx,
    id: i64,
    spender: Option<i64>,
    name: &str,
) -> Vec<(String, String)> {
    let (report, asked) = pass(storage, true, 10, UNSPENT).await;
    assert_eq!(asked, 0, "{name}: the chain is not asked");
    assert_eq!(flag(storage, id).await, (0, spender), "{name}");
    assert!(report.turned_on.is_empty(), "{name}");
    report.left_off
}

/// The report's one coin left off, `txid`'s output 0, and why.
fn named(txid: &str, why: &str) -> Vec<(String, String)> {
    vec![(format!("{txid}.0"), why.to_string())]
}

pub(super) async fn run_sql(storage: &StorageSqlx, sql: &'static str) {
    sqlx::query(sql).write_on(storage).await.unwrap();
}

/// Every row of `outputs` and every table of the store, as text.
pub(super) async fn snapshot(storage: &StorageSqlx) -> (Vec<String>, Vec<String>) {
    let rows = sqlx::query_scalar(
        "SELECT output_id || ':' || spendable || ':' || COALESCE(spent_by, 'none') || ':' || \
         COALESCE(basket_id, 'none') || ':' || updated_at FROM outputs ORDER BY output_id",
    )
    .fetch_all(storage.pool())
    .await
    .unwrap();
    let tables = sqlx::query_scalar("SELECT name FROM sqlite_master ORDER BY name")
        .fetch_all(storage.pool())
        .await
        .unwrap();
    (rows, tables)
}

/// The issue's case, through the command's own two phases: a mined stranger
/// spends the coin and phase (b) turns it off at that block; the block is
/// replaced and two providers list the coin unspent, and the next pass
/// offers it again. The chain is asked once in that pass: phase (b) does
/// not ask again about a coin phase (c) just offered.
#[tokio::test]
async fn a_coin_comes_back_when_its_spenders_block_is_replaced() {
    let (storage, user, basket) = storage_for(&"02".repeat(33)).await;
    let id = coin(
        &storage,
        (user, basket),
        &"c1".repeat(32),
        false,
        Some(900),
        5_000,
        9,
    )
    .await;

    let (off, _) = pass(&storage, true, 10, mined_spend()).await;
    assert_eq!((off.relinquished_count, off.relinquished_sats), (1, 5_000));
    assert_eq!(
        flag(&storage, id).await,
        (0, None),
        "off at the spender's first block"
    );
    assert_eq!((off.balance_before, off.balance_after), (5_000, Some(0)));

    // The block is still there: the coin stays off, and the report says why.
    let (still, asked) = pass(&storage, true, 10, mined_spend()).await;
    assert_eq!(flag(&storage, id).await, (0, None));
    assert_eq!(asked, 1);
    let why = format!("spent by {} (mined)", "98".repeat(32));
    assert_eq!(still.left_off, named(&"c1".repeat(32), &why));

    let (back, asked) = pass(&storage, true, 10, UNSPENT).await;
    assert_eq!(flag(&storage, id).await, (1, None), "offered again");
    assert_eq!(asked, 1, "phase (b) does not ask about it a second time");
    assert_eq!((back.back_on_checked, back.chain_checked), (1, 0));
    let default = |rows, sats| {
        vec![BasketTally {
            basket: "default".into(),
            rows,
            sats,
        }]
    };
    assert_eq!(back.turned_on, default(1, 5_000));
    assert!(back.left_off.is_empty() && back.turned_off.is_empty());
    assert_eq!((back.balance_before, back.balance_after), (0, Some(5_000)));

    // And it is an ordinary spendable coin again: the next pass's phase (b)
    // asks about it, phase (c) has nothing.
    let (after, _) = pass(&storage, true, 10, UNSPENT).await;
    assert_eq!(
        (
            after.back_on_checked,
            after.chain_checked,
            after.unspent_count
        ),
        (0, 1, 1)
    );
}

/// "Not spent" is a negative: one provider's clean "unspent" beside one that
/// could not look is the ladder's `Unknown`, and the coin stays off, named.
/// So does an unspent answer for a coin whose script the store does not
/// hold (the probe's `Unknown`: asked for no output of ours).
#[tokio::test]
async fn one_clean_answer_and_a_fault_leave_the_coin_off() {
    let (storage, _, _, id, txid) = relinquished().await;
    let (report, asked) = pass(&storage, true, 10, (UtxoVerdict::Unknown, None)).await;
    assert_eq!(asked, 1);
    assert_eq!(flag(&storage, id).await, (0, None));
    assert!(report.turned_on.is_empty());
    let why = "the chain did not say: two providers' clean answers are needed";
    assert_eq!(
        report.left_off,
        vec![(format!("{txid}.0"), why.to_string())]
    );
    assert_eq!(report.balance_after, Some(0));

    run_sql(&storage, "UPDATE outputs SET locking_script = NULL").await;
    run_sql(&storage, "UPDATE transactions SET raw_tx = NULL").await;
    let (report, asked) = pass(&storage, true, 10, UNSPENT).await;
    assert_eq!(asked, 1);
    assert_eq!(
        flag(&storage, id).await,
        (0, None),
        "no stored script: never on a hint"
    );
    assert_eq!(report.left_off.len(), 1);
}

/// A provider's "spent" leaves it off, whatever names the spender: a mined
/// spender, one not mined, and two providers' "not unspent" with none bound.
#[tokio::test]
async fn a_providers_spent_leaves_the_coin_off() {
    let (storage, _, _, id, txid) = relinquished().await;
    let spender = "98".repeat(32);
    let unmined = BoundSpender {
        txid: spender.clone(),
        confirmed: false,
    };
    let cases = [
        (mined_spend(), format!("spent by {spender} (mined)")),
        (
            (UtxoVerdict::SpentHint, Some(unmined)),
            format!("spent by {spender} (not mined)"),
        ),
        (
            (UtxoVerdict::SpentHint, None),
            "the chain did not say: two providers' clean answers are needed".to_string(),
        ),
        (
            (UtxoVerdict::Spent, None),
            "the chain did not say: two providers' clean answers are needed".to_string(),
        ),
    ];
    for (answer, why) in cases {
        let (report, asked) = pass(&storage, true, 10, answer).await;
        assert_eq!(asked, 1, "{why}");
        assert_eq!(flag(&storage, id).await, (0, None), "{why}");
        assert_eq!(report.left_off, vec![(format!("{txid}.0"), why)]);
        assert!(report.turned_on.is_empty());
    }
}

/// Each record that keeps a coin off on purpose: with it on record the chain
/// is not asked, the coin stays off and the report names the record; with
/// the record gone the same pass offers the coin again.
#[tokio::test]
async fn a_coin_a_record_keeps_off_is_never_asked_about_or_turned_on() {
    type Plant = (
        &'static str,
        &'static [&'static str],
        &'static str,
        &'static str,
    );
    let plants: [Plant; 6] = [
        (
            "the spend guard holds it: no status source holds its transaction yet",
            &[GUARD_TABLE, "INSERT INTO spend_guard_holds (output_id, txid) SELECT output_id, txid FROM outputs"],
            "DELETE FROM spend_guard_holds",
            "the spend guard's hold",
        ),
        (
            "the wallet library's own re-check of locked inputs has it",
            &["INSERT INTO locked_input_checks (output_id, last_verdict) SELECT output_id, 'spent-proven' FROM outputs"],
            "DELETE FROM locked_input_checks",
            "the locked-input re-check",
        ),
        (
            "frozen: never offered",
            &[FROZEN_TABLE, "INSERT INTO frozen_outpoints SELECT txid, vout, 7, 7 FROM outputs"],
            "DELETE FROM frozen_outpoints",
            "the frozen record",
        ),
        (
            "the wallet library's mark holds it out of offer",
            &["INSERT INTO output_marks (output_id, held, kind, state) SELECT output_id, 1, 'word', 'waits' FROM outputs"],
            "UPDATE output_marks SET held = 0",
            "the library's mark",
        ),
        (
            "the wallet library's unfail task withholds it and has still to answer for it",
            &["INSERT INTO monitor_events (event, details, created_at, updated_at) \
               SELECT 'outputWithheld', 'outputId=' || output_id || ' ' || txid || '.' || vout, \
               CURRENT_TIMESTAMP, CURRENT_TIMESTAMP FROM outputs"],
            "DELETE FROM monitor_events",
            "the unfail task's withheld note",
        ),
        (
            "a transaction of ours that has not failed is named as its spender",
            &[
                "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, created_at, updated_at) \
                 SELECT user_id, 'unprocessed', 'named', 1, 0, 1, 0, 'named', \
                 'd4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP FROM users",
                "INSERT INTO tx_inputs (source_txid, source_vout, txid) SELECT txid, vout, \
                 'd4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4' FROM outputs",
            ],
            "UPDATE transactions SET status = 'failed' WHERE reference = 'named'",
            "a named spender of ours",
        ),
    ];
    for (sentence, plant, lift, name) in plants {
        let (storage, _, _, id, txid) = relinquished().await;
        for sql in plant {
            run_sql(&storage, sql).await;
        }
        assert_eq!(
            stays_off(&storage, id, None, name).await,
            named(&txid, sentence),
            "{name}"
        );

        run_sql(&storage, lift).await;
        let (report, _) = pass(&storage, true, 10, UNSPENT).await;
        assert_eq!(
            flag(&storage, id).await,
            (1, None),
            "{name} gone: offered again"
        );
        assert_eq!(report.turned_on.len(), 1, "{name}");
    }
}

/// A refused payment of ours that spent the coin `id`, its hold opened, and
/// then a step that cleared the spender and left the coin off: the record
/// alone holds it. The payment.
async fn held_by_a_refused_payment(storage: &StorageSqlx, user: i64, id: i64) -> String {
    let payment = "e5".repeat(32);
    let row = crate::test_support::holds::refused_payment(storage, user, &payment, "held").await;
    spent_by(storage, id, row).await;
    crate::test_support::holds::hold_open(storage, &payment).await;
    turn_off(storage, id).await;
    payment
}

/// A transaction of ours, `nosend`, whose bytes spend output 0 of `txid`.
async fn prepared_spend_of(storage: &StorageSqlx, user: i64, txid: &str) {
    let out = vec![(900, crate::test_support::p2pkh([0x7c; 20]))];
    let raw = crate::test_support::raw_tx(&[(txid, 0)], &out);
    let spender = crate::test_support::txid_of(&raw);
    our_tx(storage, user, &spender, "nosend", &raw).await;
}

/// A coin an open hold of a refused payment lists is kept, whatever its
/// columns read: not asked about, not turned on, named. The hold ended, the
/// same pass offers it again.
#[tokio::test]
async fn a_coin_under_an_open_refusal_hold_is_never_turned_on() {
    let (storage, user, _, id, txid) = relinquished().await;
    let payment = held_by_a_refused_payment(&storage, user, id).await;

    assert_eq!(
        stays_off(&storage, id, None, "held").await,
        named(&txid, HELD)
    );

    // As a release leaves it: retired, then its hold ended.
    for sql in [
        "UPDATE transactions SET status = 'failed' WHERE reference = 'held'",
        "UPDATE proven_tx_reqs SET status = 'invalid' WHERE status = 'unsent'",
    ] {
        run_sql(&storage, sql).await;
    }
    let now = chrono::Utc::now().timestamp();
    let ended = crate::store::refusal_hold::end(&storage, &payment, "operator", now).await;
    assert!(ended.unwrap());
    pass(&storage, true, 10, UNSPENT).await;
    assert_eq!(
        flag(&storage, id).await,
        (1, None),
        "the hold ended: offered again"
    );
}

/// A coin a transaction of ours spends is never a candidate: one its row
/// names as spender, in any status; and one whose bytes spend it while its
/// row's link is missing, in a status phase (a) does not read (`nosend`).
#[tokio::test]
async fn a_coin_a_transaction_of_ours_spends_is_never_turned_on() {
    for status in [
        "unsigned",
        "nosend",
        "sending",
        "unproven",
        "completed",
        "failed",
    ] {
        let (storage, user, _, id, _) = relinquished().await;
        let spender = our_tx(&storage, user, &"e6".repeat(32), status, &[1, 0, 0, 0]).await;
        spent_by(&storage, id, spender).await;
        assert!(
            stays_off(&storage, id, Some(spender), status)
                .await
                .is_empty(),
            "{status}"
        );
    }

    let (storage, user, _, id, txid) = relinquished().await;
    prepared_spend_of(&storage, user, &txid).await;
    assert_eq!(
        stays_off(&storage, id, None, "bytes").await,
        named(&txid, SPENT_HERE)
    );

    // The same bytes on a failed row claim nothing.
    run_sql(
        &storage,
        "UPDATE transactions SET status = 'failed' WHERE description = 'ours'",
    )
    .await;
    pass(&storage, true, 10, UNSPENT).await;
    assert_eq!(flag(&storage, id).await, (1, None));
}

/// A coin of a transaction that is not `completed` or `unproven`, and an
/// output with no basket (one the wallet let go with `relinquishOutput`, or
/// one it made for somebody else), are never candidates: not asked about,
/// not turned on.
#[tokio::test]
async fn a_coin_of_a_transaction_that_does_not_stand_or_an_output_without_a_basket_is_never_turned_on(
) {
    let never = [
        "UPDATE transactions SET status = 'failed'",
        "UPDATE transactions SET status = 'nosend'",
        "UPDATE transactions SET status = 'sending'",
        "UPDATE transactions SET status = 'unsigned'",
        "UPDATE transactions SET status = 'unprocessed'",
        "UPDATE outputs SET basket_id = NULL",
    ];
    for write in never {
        let (storage, _, _, id, _) = relinquished().await;
        run_sql(&storage, write).await;
        assert!(
            stays_off(&storage, id, None, write).await.is_empty(),
            "{write}"
        );
    }
}

/// One executing pass whose probe answers "unspent" once `write` has run:
/// what another writer does while the chain is asked. The coin `id` must be
/// off after it, nothing turned on, and the report names `txid`'s output
/// left off with `why`.
async fn left_to_the_writer<W, WF>(storage: &StorageSqlx, id: i64, txid: &str, why: &str, write: W)
where
    W: Fn() -> WF,
    WF: std::future::Future<Output = ()>,
{
    let report = reconcile(storage, true, 10, |_src, _vout| {
        let written = write();
        async move {
            written.await;
            InputSpend::Unspent
        }
    })
    .await
    .unwrap();
    assert_eq!(report.back_on_checked, 1, "{why}: the chain was asked");
    assert_eq!(flag(storage, id).await.0, 0, "{why}");
    assert_eq!(report.left_off, named(txid, why));
    assert!(report.turned_on.is_empty(), "{why}");
}

/// The write reads the store again inside its transaction: a hold a writer
/// records while the chain is asked keeps the coin, and a coin a writer took
/// meanwhile is left to it.
#[tokio::test]
async fn a_coin_held_or_taken_while_the_chain_is_asked_is_left_as_the_writer_has_it() {
    let meanwhile = [
        (
            "INSERT INTO spend_guard_holds (output_id, txid) SELECT output_id, txid FROM outputs",
            "the spend guard holds it: no status source holds its transaction yet",
            false,
        ),
        (
            "UPDATE outputs SET spent_by = (SELECT transaction_id FROM transactions LIMIT 1)",
            "another writer moved it while the chain was asked",
            true,
        ),
    ];
    for (write, why, spent) in meanwhile {
        let (storage, _, _, id, txid) = relinquished().await;
        run_sql(&storage, GUARD_TABLE).await;
        left_to_the_writer(&storage, id, &txid, why, || run_sql(&storage, write)).await;
        assert_eq!(flag(&storage, id).await.1.is_some(), spent, "{why}");
    }
}

/// A payment of ours over the coin at `coin`'s output 0, recorded beaten as
/// the wallet library records it: its request `doubleSpend` with the
/// competitor queued, and no hold row written. The competitor, proven in the
/// block at 950.
async fn beaten_over(storage: &StorageSqlx, user: i64, coin: &str) -> String {
    let payment = "e7".repeat(32);
    crate::test_support::holds::refused_payment(storage, user, &payment, "beaten").await;
    crate::test_support::holds::beaten(storage, &payment, &[(coin, 0)], 950).await
}

/// The holds' close step, as a served pass runs it, on a chain whose block
/// at 950 carries `root` under `over` more blocks.
async fn close_step(storage: &StorageSqlx, root: &str, over: u32) {
    let services = MockWalletServices::builder().build();
    services.set_header_for_height(header(950, root));
    services.set_tip_header(header(950 + over, &"0c".repeat(32)));
    let now = chrono::Utc::now().timestamp();
    crate::refusal_hold::close_ended(storage, &services, &TickOptions::default(), now)
        .await
        .unwrap();
}

/// The payment over `coin`'s output 0 found beaten, and a close step with
/// its competitor one block under the tip: the hold is opened and ended on
/// that proof, and the competitor's block is watched. The competitor.
async fn ended_and_watched(storage: &StorageSqlx, user: i64, coin: &str) -> String {
    crate::store::first_open(storage).await.unwrap();
    let competitor = beaten_over(storage, user, coin).await;
    close_step(storage, &competitor, 1).await;
    assert_eq!(
        open_holds(storage).await,
        0,
        "ended on the competitor's proof"
    );
    competitor
}

/// How many holds are open.
async fn open_holds(storage: &StorageSqlx) -> usize {
    let open = crate::refusal_hold::open_holds(storage.pool()).await;
    open.unwrap().len()
}

/// A payment found beaten before the pass, whose hold no writer has opened
/// yet, keeps the coins it lists: a dry run reads the hold that is due, asks
/// nothing and opens nothing; the executing pass opens it first.
#[tokio::test]
async fn a_coin_of_a_beaten_payment_whose_hold_is_due_is_never_asked_about() {
    let (storage, user, _, id, txid) = relinquished().await;
    crate::store::first_open(&storage).await.unwrap();
    beaten_over(&storage, user, &txid).await;

    let (dry, asked) = pass(&storage, false, 10, UNSPENT).await;
    assert_eq!(asked, 0, "a dry run reads the hold that is due");
    assert_eq!(dry.left_off, named(&txid, HELD));
    assert!(dry.turned_on.is_empty());
    assert_eq!(open_holds(&storage).await, 0, "a dry run opens nothing");

    assert_eq!(
        stays_off(&storage, id, None, "due").await,
        named(&txid, HELD)
    );
    assert_eq!(open_holds(&storage).await, 1, "the pass opened the hold");
}

/// The same payment recorded beaten while the chain is asked: the write
/// reads the holds that are due inside its transaction and leaves the coin.
#[tokio::test]
async fn a_coin_of_a_payment_found_beaten_while_the_chain_is_asked_stays_off() {
    let (storage, user, _, id, txid) = relinquished().await;
    crate::store::first_open(&storage).await.unwrap();
    left_to_the_writer(&storage, id, &txid, HELD, || async {
        beaten_over(&storage, user, &txid).await;
    })
    .await;
    assert_eq!(open_holds(&storage).await, 0, "no writer has opened it yet");
}

/// A served pass finds the payment beaten and its competitor at the depth
/// while the chain is asked: the hold is opened and ended within the probe,
/// so no open hold and no hold that is due lists the coin at the write. The
/// write reads the ended holds whose block is still watched inside its
/// transaction and leaves the coin.
#[tokio::test]
async fn a_coin_a_hold_ended_while_the_chain_is_asked_lists_stays_off_under_the_watch() {
    let (storage, user, _, id, txid) = relinquished().await;
    left_to_the_writer(&storage, id, &txid, WATCHED, || async {
        ended_and_watched(&storage, user, &txid).await;
    })
    .await;
}

/// How long the ended hold keeps the coin: while its competitor's block is
/// one of the last twelve (the watch's length) the coin is not asked about,
/// whatever the providers would say; once a close step finds that block
/// standing under twelve more, the watch has ended, the coin is a candidate
/// as any other, and two providers' clean answers offer it again.
#[tokio::test]
async fn a_coin_a_watched_hold_lists_comes_back_once_the_watch_has_ended() {
    let (storage, user, _, id, txid) = relinquished().await;
    let competitor = ended_and_watched(&storage, user, &txid).await;
    close_step(&storage, &competitor, 11).await;
    assert_eq!(
        stays_off(&storage, id, None, "watched").await,
        named(&txid, WATCHED)
    );

    close_step(&storage, &competitor, 12).await;
    let (report, asked) = pass(&storage, true, 10, UNSPENT).await;
    assert_eq!(asked, 1, "the watch has ended: a candidate as before");
    assert_eq!(flag(&storage, id).await, (1, None), "offered again");
    assert_eq!(report.turned_on.len(), 1);
    assert!(report.left_off.is_empty(), "{:?}", report.left_off);
}

/// A refused payment's hold opened over the coin while the chain is asked,
/// the coin's row left off with no spender: the record alone keeps it.
#[tokio::test]
async fn a_coin_a_refusal_hold_takes_while_the_chain_is_asked_stays_off() {
    let (storage, user, _, id, txid) = relinquished().await;
    left_to_the_writer(&storage, id, &txid, HELD, || async {
        held_by_a_refused_payment(&storage, user, id).await;
    })
    .await;
}

/// A prepared (`nosend`) transaction taken in while the chain is asked,
/// whose bytes spend the coin: the wallet library marks no row that reads
/// off, so the write's own read of the stored bytes is what keeps it.
#[tokio::test]
async fn a_coin_a_prepared_transaction_spends_while_the_chain_is_asked_stays_off() {
    let (storage, user, _, id, txid) = relinquished().await;
    left_to_the_writer(&storage, id, &txid, SPENT_HERE, || {
        prepared_spend_of(&storage, user, &txid)
    })
    .await;
    assert_eq!(flag(&storage, id).await, (0, None));
}

/// Without `--execute` the pass reports what it would do and writes nothing:
/// no row of `outputs` changes, no table is created, the balance is read
/// once.
#[tokio::test]
async fn without_execute_nothing_is_written() {
    let (storage, _, _, id, _) = relinquished().await;
    let before = snapshot(&storage).await;
    let (dry, asked) = pass(&storage, false, 10, UNSPENT).await;
    assert_eq!(asked, 1, "the chain is asked either way");
    assert_eq!(snapshot(&storage).await, before, "nothing written");
    assert_eq!(flag(&storage, id).await, (0, None));
    assert!(!dry.applied);
    assert_eq!(
        dry.turned_on,
        vec![BasketTally {
            basket: "default".into(),
            rows: 1,
            sats: 5_000
        }]
    );
    assert_eq!((dry.balance_before, dry.balance_after), (0, None));
    let lines = back_on_lines(&dry, false);
    assert_eq!(
        lines[3..],
        [
            "  unspent by two providers' clean answers — would offer again: 1 (5000 sats)",
            "  a dry run runs no round of the holds' close step (it writes nothing): a run \
             with --execute first brings the holds up to date, and may keep off a coin named here",
            "  left off: 0",
        ]
    );
}

/// The report's numbers: the rows turned on per basket, the balance before
/// and after (the default basket's rows alone), and the bound, which is each
/// phase's own: phase (c) asks about that many coins, the most recently
/// changed first and then by row from its place, and phase (b) about that many spendable ones, the coins
/// phase (c) just offered not among them.
#[tokio::test]
async fn the_report_measures_what_came_back_and_bounds_each_phase_by_itself() {
    let (storage, user, basket) = storage_for(&"02".repeat(33)).await;
    let protocol = sqlx::query(
        "INSERT INTO output_baskets (user_id, name, number_of_desired_utxos, minimum_desired_utxo_value, is_deleted, created_at, updated_at) \
         VALUES (?, 'protocol', 1, 1, 0, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .write_on(&storage)
    .await
    .unwrap()
    .last_insert_rowid();
    let mut off = Vec::new();
    for (seed, in_basket, sats, age) in [
        ("a1", protocol, 700, 3),
        ("a2", basket, 1_000, 2),
        ("a3", basket, 40, 1),
    ] {
        let at = (user, in_basket);
        let id = coin(&storage, at, &seed.repeat(32), false, Some(900), sats, 9).await;
        sqlx::query(
            "UPDATE outputs SET spendable = 0, updated_at = datetime('now', ?) WHERE output_id = ?",
        )
        .bind(format!("-{age} minutes"))
        .bind(id)
        .write_on(&storage)
        .await
        .unwrap();
        off.push(id);
    }
    let mut on = Vec::new();
    for (seed, sats) in [("a4", 9_000), ("a5", 200), ("a6", 100)] {
        let at = (user, basket);
        on.push(coin(&storage, at, &seed.repeat(32), false, Some(900), sats, 9).await);
    }

    // A bound of 2: phase (c) asks about the newest, then the first by row,
    // and leaves one; phase (b) still asks about two spendable coins and leaves one.
    let (report, asked) = pass(&storage, true, 2, UNSPENT).await;
    assert_eq!(asked, 4);
    assert_eq!((report.back_on_checked, report.more_off), (2, 1));
    assert_eq!((report.chain_checked, report.more_to_check), (2, 1));
    assert_eq!(report.unspent_count, 2);
    assert_eq!(
        flag(&storage, off[1]).await.0,
        0,
        "neither the newest nor the first by row: left unasked"
    );
    assert_eq!(
        (
            flag(&storage, off[0]).await.0,
            flag(&storage, off[2]).await.0
        ),
        (1, 1)
    );
    for id in on {
        assert_eq!(flag(&storage, id).await.0, 1);
    }
    assert_eq!(
        report.turned_on,
        vec![
            BasketTally {
                basket: "default".into(),
                rows: 1,
                sats: 40
            },
            BasketTally {
                basket: "protocol".into(),
                rows: 1,
                sats: 700
            },
        ]
    );
    assert_eq!(
        (report.balance_before, report.balance_after),
        (9_300, Some(9_340))
    );
    assert_eq!(
        back_on_lines(&report, true),
        vec![
            "Phase (c) back on: 2 output(s) that read off with no spender probed (1 more not asked about: \
             --max-chain-checks bounds each phase by itself; run again with --execute to go on)"
                .to_string(),
            "  changed in the last day, taken first: 1".to_string(),
            "  by output row: 1 to 1; 1 left before it starts again from the first; \
             the next pass goes on after 1"
                .to_string(),
            "  unspent by two providers' clean answers — offered again: 2 (740 sats)".to_string(),
            "  left off: 0".to_string(),
        ]
    );
    assert_eq!(
        chain_check_lines(&report, true),
        [
            "Phase (b) chain check: 2 spendable output(s) probed (1 more not asked about: \
             --max-chain-checks bounds each phase by itself; run again with --execute to go on)",
            "  by output row: 4 to 5; 1 left before it starts again from the first; \
             the next pass goes on after 5"
        ]
    );
    assert_eq!(
        crate::commands::balance::tally_lines("Turned on", &report.turned_on),
        vec![
            "Turned on: 1 rows, 40 sats in default".to_string(),
            "Turned on: 1 rows, 700 sats in protocol".to_string()
        ]
    );

    let (next, _) = pass(&storage, true, 2, UNSPENT).await;
    assert_eq!((next.back_on_checked, next.more_off), (1, 0));
    assert_eq!(flag(&storage, off[1]).await.0, 1);
    assert_eq!(
        (next.balance_before, next.balance_after),
        (9_340, Some(10_340))
    );
}
