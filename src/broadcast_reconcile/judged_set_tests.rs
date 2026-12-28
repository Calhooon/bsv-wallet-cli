//! The real run follows a dry run the guard judged, or it does not happen: an
//! answer that changes between the two retires nothing nobody judged.

use super::tests::{insert_output, insert_tx, output_state, tx_status, wallet_storage};
use super::*;
use crate::retire_guard::AbortRefusal;
use crate::test_support::posts::{self, contends_on_record, Said};
use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::{GetStatusForTxidsResult, TxStatusDetail};
use bsv_wallet_toolbox::WriteOne;

const LONG_AGO: &str = "2020-01-01T00:00:00+00:00";

/// One answer of the status source: it holds `known`, and nothing else.
fn answers(known: Option<&str>) -> MockResponse<GetStatusForTxidsResult> {
    let held = known.map(|txid| TxStatusDetail {
        txid: txid.to_string(),
        status: "known".to_string(),
        depth: None,
        merkle_path: None,
        block_height: None,
        block_hash: None,
    });
    MockResponse::Success(GetStatusForTxidsResult {
        name: "MockProvider".to_string(),
        status: "success".to_string(),
        error: None,
        results: held.into_iter().collect(),
    })
}

/// A status source that gives `each` in turn, the last one ever after.
fn status_source(each: Vec<MockResponse<GetStatusForTxidsResult>>) -> MockWalletServices {
    MockWalletServices::builder()
        .get_status_for_txids_response(MockResponse::Sequence(each))
        .build()
}

async fn insert_req(storage: &StorageSqlx, txid: &str, status: &str, history: &str) {
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, \
           created_at, updated_at) VALUES (?, ?, 1, ?, 0, '{}', X'01000000', ?, ?)",
    )
    .bind(txid)
    .bind(status)
    .bind(history)
    .bind(LONG_AGO)
    .bind(LONG_AGO)
    .write_on(storage)
    .await
    .unwrap();
}

/// What this wallet knows of the member's posts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Word {
    Took,
    Contends,
    /// A post of it is in flight in this process.
    InFlight,
    /// Its bytes left, and no answer was reported.
    Unanswered,
    /// A broadcaster keeps it until a parent it misses comes.
    Orphaned,
    /// A broadcaster was silent, by an earlier version's note alone.
    NotedSilent,
    /// Its refusal hold is open.
    Held,
    /// Every broadcaster it was posted to refused it.
    Refused,
    /// It was never posted.
    NeverPosted,
}

/// A payment of which one of these is known may still be mined.
const MAY_BE_MINED: [Word; 6] = [
    Word::Took,
    Word::Contends,
    Word::InFlight,
    Word::Unanswered,
    Word::NotedSilent,
    Word::Held,
];

/// A failed payment, and the member `C` built on its change that also spends a
/// coin from outside: `(store, root, member, the outside coin)`.
async fn failed_with_a_member(word: Word) -> (StorageSqlx, String, String, i64) {
    root_with_a_member(("failed", "invalid"), word).await
}

/// The same with the root's own words, `(transaction, request)`.
async fn root_with_a_member(
    (root_tx, root_req): (&str, &str),
    word: Word,
) -> (StorageSqlx, String, String, i64) {
    let (storage, user, basket) = wallet_storage().await;
    let txid = crate::test_support::fixture_txid;
    let (root, member, outside) = (txid(0xa1), txid(0xa2), txid(0xa3));
    let status = match word {
        Word::Took => "unproven",
        _ => "sending",
    };
    let r = insert_tx(&storage, user, &root, root_tx, LONG_AGO).await;
    let c = insert_tx(&storage, user, &member, status, LONG_AGO).await;
    let g = insert_tx(&storage, user, &outside, "completed", LONG_AGO).await;
    insert_output(&storage, user, basket, r, &root, false, Some(c)).await;
    let coin = insert_output(&storage, user, basket, g, &outside, false, Some(c)).await;
    insert_req(&storage, &root, root_req, "{}").await;
    let request = match word {
        Word::Took => "unmined",
        _ => "unsent",
    };
    insert_req(&storage, &member, request, "{}").await;
    said(&storage, &member, word).await;
    (storage, root, member, coin)
}

/// `word` of `txid`, written on its rows.
async fn said(storage: &StorageSqlx, txid: &str, word: Word) {
    match word {
        Word::Took | Word::NeverPosted => {}
        Word::Contends => contends_on_record(storage, txid, "ArcadeV2").await,
        Word::InFlight => {
            use bsv_wallet_toolbox::WalletStorageProvider;
            let post = WalletStorageProvider::post_in_flight(storage, &[txid.to_string()]).await;
            std::mem::forget(post);
        }
        Word::Unanswered => posts::unanswered_on_record(storage, txid).await,
        Word::Orphaned => {
            posts::answered_on_record(storage, txid, "ArcadeV2", "orphanMempool", false).await;
        }
        Word::NotedSilent => {
            posts::posted(storage, txid, 1_600_000_000, &[("ArcadeV2", Said::Silent)]).await;
        }
        Word::Held => crate::test_support::holds::hold_open(storage, txid).await,
        Word::Refused => {
            posts::answered_on_record(storage, txid, "ArcadeV2", "465", true).await;
        }
    }
}

/// The status source holds the set's root at the first ask and no longer at
/// the second: the pass whose dry run said "alive" retires nothing, and the
/// next one asks the guard, which keeps the set.
async fn an_answer_that_changes_retires_nothing(word: Word) {
    let (storage, root, member, coin) = failed_with_a_member(word).await;
    let stands = tx_status(&storage, &member).await;
    let services = status_source(vec![answers(Some(&root)), answers(None)]);
    let sweep = |services| {
        let storage = &storage;
        async move {
            run_sweep(storage, services, true, (30, &TickOptions::default()))
                .await
                .unwrap()
        }
    };

    let first = sweep(&services).await;
    assert_eq!(tx_status(&storage, &member).await, stands, "{word:?}");
    assert_eq!(
        output_state(&storage, coin).await.0,
        0,
        "{word:?}: its coin"
    );
    let said: Vec<&PoisonOutcome> = first.poison.iter().map(|one| &one.outcome).collect();
    assert_eq!(said, [&PoisonOutcome::Alive], "{word:?}: the dry run's");
    assert!(first.kept_announced.is_empty(), "{word:?}: not judged yet");

    let next = sweep(&services).await;
    assert_eq!(next.kept_announced, [(root, member.clone())], "{word:?}");
    assert!(next.poison.is_empty(), "{word:?}");
    assert_eq!(tx_status(&storage, &member).await, stands, "{word:?}");
    assert_eq!(
        output_state(&storage, coin).await.0,
        0,
        "{word:?}: its coin"
    );
}

#[tokio::test]
async fn a_taken_member_stays_when_the_root_is_seen_and_then_is_not() {
    an_answer_that_changes_retires_nothing(Word::Took).await;
}

#[tokio::test]
async fn a_contended_member_stays_when_the_root_is_seen_and_then_is_not() {
    an_answer_that_changes_retires_nothing(Word::Contends).await;
}

/// `P`, made at `parent_made`, with two payments built on it: `C`, the origin,
/// which nobody took, and `S`, which a broadcaster took. All stand.
async fn parent_with_two(parent_made: &str) -> (StorageSqlx, [String; 3]) {
    let (storage, user, basket) = wallet_storage().await;
    let txid = crate::test_support::fixture_txid;
    let [parent, origin, taken] = [txid(0xb1), txid(0xb2), txid(0xb3)];
    let p = insert_tx(&storage, user, &parent, "sending", parent_made).await;
    let c = insert_tx(&storage, user, &origin, "sending", LONG_AGO).await;
    let s = insert_tx(&storage, user, &taken, "unproven", LONG_AGO).await;
    insert_output(&storage, user, basket, p, &parent, false, Some(c)).await;
    sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, \
           locking_script, txid, type, spendable, change, spent_by, provided_by, purpose, \
           output_description, created_at, updated_at) \
         SELECT user_id, transaction_id, basket_id, 1, satoshis, locking_script, txid, type, \
           spendable, change, ?, provided_by, purpose, output_description, created_at, \
           updated_at FROM outputs WHERE transaction_id = ?",
    )
    .bind(s)
    .bind(p)
    .write_on(&storage)
    .await
    .unwrap();
    insert_req(&storage, &taken, "unmined", "{}").await;
    (storage, [parent, origin, taken])
}

async fn retired_from(storage: &StorageSqlx, services: &MockWalletServices, origin: &str) {
    let act = RetireAct {
        execute: true,
        absence_minutes: 30,
        tick: &TickOptions::default(),
    };
    retire_never_announced(storage, services, origin, &act)
        .await
        .unwrap();
}

/// The dry run stops below a parent the status source holds, and judges the
/// origin alone; the parent is not found a moment later. The real run retires
/// what was judged and climbs no further.
#[tokio::test]
async fn the_real_run_climbs_no_higher_than_the_set_that_was_judged() {
    let (storage, [parent, origin, taken]) = parent_with_two(LONG_AGO).await;
    let services = status_source(vec![answers(Some(&parent)), answers(None)]);
    retired_from(&storage, &services, &origin).await;
    assert_eq!(tx_status(&storage, &origin).await, "failed", "judged");
    assert_eq!(tx_status(&storage, &parent).await, "sending", "not judged");
    assert_eq!(tx_status(&storage, &taken).await, "unproven", "taken");
}

/// The same by the clock: the parent turns the absence minutes between the two
/// runs (each climb waits 350 ms before it asks). On a machine too slow for the
/// dry run to begin before the turn, the guard keeps the set: the parent and
/// the taken payment stand either way.
#[tokio::test]
async fn the_minute_that_turns_between_the_two_runs_retires_nothing_more() {
    let (storage, [parent, origin, taken]) = parent_with_two(LONG_AGO).await;
    let made = Utc::now() - chrono::Duration::minutes(30) + chrono::Duration::milliseconds(300);
    sqlx::query("UPDATE transactions SET created_at = ? WHERE txid = ?")
        .bind(made.to_rfc3339())
        .bind(&parent)
        .write_on(&storage)
        .await
        .unwrap();
    retired_from(&storage, &status_source(vec![answers(None)]), &origin).await;
    assert_eq!(tx_status(&storage, &parent).await, "sending", "not judged");
    assert_eq!(tx_status(&storage, &taken).await, "unproven", "taken");
}

/// `(transaction, request, its history)` of `txid`.
async fn words(storage: &StorageSqlx, txid: &str) -> (String, String, String) {
    sqlx::query_as(
        "SELECT t.status, r.status, r.history FROM transactions t \
         JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = ?",
    )
    .bind(txid)
    .fetch_one(storage.pool())
    .await
    .unwrap()
}

/// A root the status source holds is written as the wallet library's own real
/// run writes it, whatever its words were: its proof is asked for from then on.
#[tokio::test]
async fn a_root_that_is_seen_is_raised_as_the_librarys_real_run_raises_it() {
    let root = crate::test_support::fixture_txid(0xc1);
    let history = r#"{"notes":[],"offers":{"a":1},"reasks":{"reasks":2},"lastTake":{"b":1}}"#;
    for tx in ["sending", "unproven", "failed", "nosend"] {
        for req in [
            "unsent",
            "sending",
            "unknown",
            "callback",
            "unconfirmed",
            "invalid",
            "unmined",
            "doubleSpend",
            "nosend",
        ] {
            let mut wrote = Vec::new();
            for library in [true, false] {
                let (storage, user, _) = wallet_storage().await;
                insert_tx(&storage, user, &root, tx, LONG_AGO).await;
                insert_req(&storage, &root, req, history).await;
                let services = status_source(vec![answers(Some(&root))]);
                if library {
                    storage
                        .retire_poisoned_chain_from(&services, &root, "invalid", true, 30)
                        .await
                        .unwrap();
                } else {
                    retired_from(&storage, &services, &root).await;
                }
                wrote.push(words(&storage, &root).await);
            }
            assert_eq!(wrote[0], wrote[1], "{tx} / {req}");
        }
    }
}

/// A payment built on a member between the two runs is retired with the set:
/// the log names it, and only it. The library's own reports of each moment.
#[tokio::test]
async fn a_payment_that_joined_after_the_judgment_is_named_in_the_log() {
    let (storage, user, basket) = wallet_storage().await;
    let txid = crate::test_support::fixture_txid;
    let [root, member, joined] = [txid(0xd1), txid(0xd2), txid(0xd3)];
    let r = insert_tx(&storage, user, &root, "failed", LONG_AGO).await;
    let m = insert_tx(&storage, user, &member, "sending", LONG_AGO).await;
    insert_output(&storage, user, basket, r, &root, false, Some(m)).await;
    let services = status_source(vec![answers(None)]);
    let run = |execute| storage.retire_poisoned_chain(&services, &root, "invalid", execute);
    let dry = run(false).await.unwrap();
    let j = insert_tx(&storage, user, &joined, "sending", LONG_AGO).await;
    insert_output(&storage, user, basket, m, &member, false, Some(j)).await;

    let (markers, _guard) = crate::test_support::Markers::capture();
    let would = run(false).await.unwrap();
    log_unjudged(&dry, &would);
    assert!(markers.named("retired_without_judgment").is_empty());
    let ran = run(true).await.unwrap();
    assert_eq!(tx_status(&storage, &joined).await, "failed");
    log_unjudged(&dry, &ran);
    log_unjudged(&would, &ran);
    let lines = markers.named("retired_without_judgment");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(format!("{lines:?}").contains(&joined), "{lines:?}");
}

/// The roads that end one payment and, with it, what is built on it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Road {
    FollowUp,
    Abort,
    /// The set that `reconcile-broadcasts`, `cleanup-abandoned` and
    /// `release-held` judge.
    Set,
    /// The served pass's, from a root that is failed already.
    Sweep,
}

const ROADS: [Road; 4] = [Road::FollowUp, Road::Abort, Road::Set, Road::Sweep];

/// `road` taken from the root of a set whose member `word` is said of. The
/// store, the root, the member, the coin of the member's from outside, and
/// what the abort answered.
async fn taken_from_the_root(
    road: Road,
    word: Word,
) -> (
    (StorageSqlx, String, String, i64),
    std::result::Result<(), crate::retire_guard::AbortRefusal>,
) {
    use crate::broadcast_verify::{BroadcastVerification, PresenceReport};
    let words = match road {
        Road::Sweep => ("failed", "invalid"),
        _ => ("sending", "unsent"),
    };
    let set = root_with_a_member(words, word).await;
    let (storage, root) = (&set.0, &set.1);
    let services = status_source(vec![answers(None)]);
    let opts = TickOptions {
        refused_coins: crate::config::RefusedPaymentCoins::Release,
        ..TickOptions::default()
    };
    let mut answered = Ok(());
    match road {
        Road::FollowUp => {
            let absent = PresenceReport::from_verification(BroadcastVerification::Rejected);
            crate::server::broadcast_follow_up::apply_presence_report(
                storage,
                &services,
                &opts,
                root,
                &[],
                &absent,
            )
            .await;
        }
        Road::Abort => {
            let owner = crate::store::owner_of(storage.pool(), root).await.unwrap();
            let (identity, user) = owner.unwrap();
            let auth = bsv_wallet_toolbox::AuthId::with_user_id(identity, user);
            let done =
                crate::retire_guard::door::abort_on_store(storage, &auth, root.clone()).await;
            answered = done.unwrap();
        }
        Road::Set => retired_from(storage, &services, root).await,
        Road::Sweep => {
            run_sweep(storage, &services, true, (30, &opts))
                .await
                .unwrap();
        }
    }
    (set, answered)
}

/// A payment nobody took, ended by any road, with a payment built on it that
/// may still be mined by a broadcaster's doing: neither is ended, and no coin
/// moves.
#[tokio::test]
async fn a_payment_with_a_kept_one_built_on_it_is_ended_by_no_road() {
    let mut ended = Vec::new();
    for road in ROADS {
        for word in MAY_BE_MINED {
            let ((storage, root, member, coin), answered) = taken_from_the_root(road, word).await;
            let stands = match word {
                Word::Took => "unproven",
                _ => "sending",
            };
            let roots = match road {
                Road::Sweep => "failed",
                _ => "sending",
            };
            let refused = match (&answered, road) {
                (Err(AbortRefusal::KeptAbove(kept, why)), Road::Abort) => {
                    *kept == member && (*why == MayBeMined::Held) == (word == Word::Held)
                }
                (answered, _) => road != Road::Abort && answered.is_ok(),
            };
            let kept = tx_status(&storage, &member).await == stands
                && tx_status(&storage, &root).await == roots
                && output_state(&storage, coin).await.0 == 0
                && refused;
            if !kept {
                ended.push((road, word));
            }
        }
    }
    assert_eq!(ended, [], "ended, or a coin freed");
}

/// One that nobody may hold goes with the payment it is built on, as before,
/// and so does one kept for want of that very payment.
#[tokio::test]
async fn a_payment_with_one_nobody_may_hold_built_on_it_is_ended_by_every_road() {
    for road in ROADS {
        for word in [Word::Refused, Word::NeverPosted, Word::Orphaned] {
            let ((storage, root, member, _), answered) = taken_from_the_root(road, word).await;
            let case = format!("{road:?}, {word:?}");
            assert_eq!(answered, Ok(()), "{case}");
            assert_eq!(tx_status(&storage, &member).await, "failed", "{case}");
            assert_eq!(tx_status(&storage, &root).await, "failed", "{case}");
        }
    }
}

/// How such a set ends where nobody ever answers: under `release` each
/// payment is judged on its own absence, so the newest goes first, alone,
/// though the parent it is built on may be held by a broadcaster too, and the
/// parent at the next pass.
#[tokio::test]
async fn a_set_nobody_answered_about_is_ended_the_newest_first() {
    let (storage, root, member, _) =
        root_with_a_member(("sending", "unsent"), Word::Unanswered).await;
    said(&storage, &root, Word::Unanswered).await;
    let paths: Vec<(String, String)> = [&root, &member]
        .iter()
        .flat_map(|t| [format!("/tx/{t}"), format!("/v1/tx/{t}")])
        .map(|p| {
            let rejected = r#"{"txid":"x","txStatus":"REJECTED"}"#;
            let body = crate::test_support::named(rejected, &p);
            (p, body)
        })
        .collect();
    let routes: Vec<(&str, u16, &str)> = paths.iter().map(|(p, b)| (&p[..], 200, &b[..])).collect();
    let broadcaster = crate::test_support::Fixture::start(&routes, 404).await;
    let index = crate::test_support::Fixture::start(&[], 404).await;
    let verifier = BroadcastVerifier::explicit(true, &broadcaster.base, Some(&index.base));
    let release = RefusedPaymentCoins::Release;
    let opts = ReconcileOptions::for_command(true, 20, 30, None, release);
    let mut words = Vec::new();
    for _ in 0..2 {
        let services = status_source(vec![answers(None)]);
        run_pass(&storage, &services, &verifier, &opts)
            .await
            .unwrap();
        words.push((
            tx_status(&storage, &root).await,
            tx_status(&storage, &member).await,
        ));
    }
    let word = |root: &str, member: &str| (root.to_string(), member.to_string());
    assert_eq!(words, [word("sending", "failed"), word("failed", "failed")]);
}

/// Why this wallet writes a seen root's words itself ([`raise_seen_root`]).
/// Beside a status source that holds the root, these passes leave its words as
/// they are, each run here once: the tracker's tick and another dry run of the
/// retire, for either root; and, for a failed one, three of the library's
/// monitor's: `synchronize_transaction_statuses`, `review_status` and
/// `un_fail` (which looks at a failed payment again an hour after its last
/// write). Not run here, and so not shown: the monitor's other tasks, its send
/// loop among them, and all of it for a root that is not failed.
#[tokio::test]
async fn the_tick_a_dry_run_and_three_monitor_passes_raise_no_seen_root() {
    use bsv_wallet_toolbox::{MonitorStorage, WalletStorageProvider};
    let root = crate::test_support::fixture_txid(0xc2);
    for (tx, req, raised) in [
        ("failed", "invalid", ("failed", "unmined")),
        ("sending", "unsent", ("unproven", "unmined")),
    ] {
        let (storage, user, _) = wallet_storage().await;
        let now = Utc::now();
        insert_tx(&storage, user, &root, tx, &now.to_rfc3339()).await;
        insert_req(&storage, &root, req, "{}").await;
        sqlx::query("UPDATE proven_tx_reqs SET updated_at = ? WHERE txid = ?")
            .bind(now)
            .bind(&root)
            .write_on(&storage)
            .await
            .unwrap();
        let services = std::sync::Arc::new(status_source(vec![answers(Some(&root))]));
        let opts = TickOptions::default();
        crate::tracker_host::tick(&storage, services.as_ref(), &SystemClock, &opts)
            .await
            .unwrap();
        storage
            .retire_poisoned_chain_from(services.as_ref(), &root, "invalid", false, 30)
            .await
            .unwrap();
        if tx == "failed" {
            storage.set_services(services.clone());
            MonitorStorage::synchronize_transaction_statuses(&storage)
                .await
                .unwrap();
            MonitorStorage::review_status(&storage).await.unwrap();
            MonitorStorage::un_fail(&storage).await.unwrap();
        }
        let (now_tx, now_req, _) = words(&storage, &root).await;
        assert_eq!((now_tx.as_str(), now_req.as_str()), (tx, req), "no other");
        retired_from(&storage, &services, &root).await;
        let (now_tx, now_req, _) = words(&storage, &root).await;
        assert_eq!((now_tx.as_str(), now_req.as_str()), raised, "this one");
    }
}

/// Every word the request of each payment is given from now on, in order.
async fn watch_requests(storage: &StorageSqlx) {
    for sql in [
        "CREATE TABLE said (n INTEGER PRIMARY KEY, txid TEXT, word TEXT)",
        "CREATE TRIGGER watched AFTER UPDATE OF status ON proven_tx_reqs \
         BEGIN INSERT INTO said (txid, word) VALUES (NEW.txid, NEW.status); END",
    ] {
        sqlx::query(sql).write_on(storage).await.unwrap();
    }
}

/// A root that failed before keeps what its request says of who has it, in the one
/// write that ends it: a process that stops at any moment leaves the word there.
#[tokio::test]
async fn a_failed_roots_word_is_never_away_from_its_request() {
    for (word, after) in [
        ("doubleSpend", "doubleSpend"),
        ("unsent", "invalid"),
        ("invalid", "invalid"),
    ] {
        let (storage, root, member, _) =
            root_with_a_member(("failed", word), Word::NeverPosted).await;
        watch_requests(&storage).await;
        let services = status_source(vec![answers(None)]);
        let dry = storage.retire_poisoned_chain(&services, &root, "invalid", false);
        let ran = retire_judged(&storage, &services, dry.await.unwrap(), None);
        assert!(ran.await.unwrap().unwrap().executed);
        let said: Vec<String> =
            sqlx::query_scalar("SELECT word FROM said WHERE txid = ? ORDER BY n")
                .bind(&root)
                .fetch_all(storage.pool())
                .await
                .unwrap();
        assert_eq!(said, [after], "{word}");
        assert_eq!(words(&storage, &root).await.1, after, "{word}");
        let gone = ("failed".to_string(), "invalid".to_string());
        let (tx, request, _) = words(&storage, &member).await;
        assert_eq!((tx, request), gone, "{word}");
    }
}

/// THE RETIRE STOPPED HALF WAY. The library ends a set in a write a payment, the
/// root first: a process that stops between two of them leaves the root ended and
/// what is built on it standing. The next pass finishes a member that nobody has,
/// and keeps one that a broadcaster has by then, its coins with it.
#[tokio::test]
async fn a_retire_that_stopped_half_way_is_finished_and_ends_no_member_taken_since() {
    for since in [
        Word::NeverPosted,
        Word::Took,
        Word::Contends,
        Word::Unanswered,
    ] {
        let (storage, root, member, coin) =
            root_with_a_member(("sending", "unsent"), Word::NeverPosted).await;
        // What the root itself spends, from outside the set.
        let (user, basket, r): (i64, i64, i64) = sqlx::query_as(
            "SELECT user_id, basket_id, transaction_id FROM outputs WHERE txid = ? LIMIT 1",
        )
        .bind(&root)
        .fetch_one(storage.pool())
        .await
        .unwrap();
        let first = crate::test_support::fixture_txid(0xa4);
        let f = insert_tx(&storage, user, &first, "completed", LONG_AGO).await;
        let roots_coin = insert_output(&storage, user, basket, f, &first, false, Some(r)).await;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "CREATE TRIGGER stopped BEFORE UPDATE OF status ON transactions \
             WHEN NEW.txid = '{member}' AND NEW.status = 'failed' \
             BEGIN SELECT RAISE(ABORT, 'the process stopped here'); END"
        )))
        .write_on(&storage)
        .await
        .unwrap();
        let services = status_source(vec![answers(None)]);
        let dry = storage.retire_poisoned_chain(&services, &root, "invalid", false);
        let stopped = retire_judged(&storage, &services, dry.await.unwrap(), None).await;
        assert!(stopped.is_err(), "{since:?}");
        assert_eq!(tx_status(&storage, &root).await, "failed", "{since:?}");
        assert_eq!(tx_status(&storage, &member).await, "sending", "{since:?}");

        sqlx::query("DROP TRIGGER stopped")
            .write_on(&storage)
            .await
            .unwrap();
        if since == Word::Took {
            sqlx::query("UPDATE proven_tx_reqs SET status = 'unmined' WHERE txid = ?")
                .bind(&member)
                .write_on(&storage)
                .await
                .unwrap();
        }
        said(&storage, &member, since).await;
        let before = output_state(&storage, roots_coin).await;
        run_sweep(&storage, &services, true, (30, &TickOptions::default()))
            .await
            .unwrap();
        let kept = since != Word::NeverPosted;
        let word = tx_status(&storage, &member).await;
        assert_eq!(word, if kept { "sending" } else { "failed" }, "{since:?}");
        if kept {
            assert_eq!(
                output_state(&storage, coin).await.0,
                0,
                "{since:?}: its coin"
            );
        }
        // Its own coin came back in the write that ended it, when nobody had either:
        // the library posts nothing that is built on a failed payment
        // (`failed_ancestor_not_posted`), so this wallet hands neither over since.
        assert_eq!(before.0, 1, "{since:?}: the root's coin");
        assert_eq!(
            output_state(&storage, roots_coin).await,
            before,
            "{since:?}"
        );
    }
}
