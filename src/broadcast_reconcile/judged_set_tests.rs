//! The real run follows a dry run the guard judged, or it does not happen: an
//! answer that changes between the two retires nothing nobody judged.

use super::tests::{insert_output, insert_tx, output_state, tx_status, wallet_storage};
use super::*;
use crate::test_support::posts::contends_on_record;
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

/// What a broadcaster says of the member.
#[derive(Debug, Clone, Copy)]
enum Word {
    Took,
    Contends,
}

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
        Word::Contends => "sending",
    };
    let r = insert_tx(&storage, user, &root, root_tx, LONG_AGO).await;
    let c = insert_tx(&storage, user, &member, status, LONG_AGO).await;
    let g = insert_tx(&storage, user, &outside, "completed", LONG_AGO).await;
    insert_output(&storage, user, basket, r, &root, false, Some(c)).await;
    let coin = insert_output(&storage, user, basket, g, &outside, false, Some(c)).await;
    insert_req(&storage, &root, root_req, "{}").await;
    match word {
        Word::Took => insert_req(&storage, &member, "unmined", "{}").await,
        Word::Contends => {
            insert_req(&storage, &member, "unsent", "{}").await;
            contends_on_record(&storage, &member, "ArcadeV2").await;
        }
    }
    (storage, root, member, coin)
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
#[derive(Debug, Clone, Copy)]
enum Road {
    FollowUp,
    Abort,
}

/// A payment nobody took, found absent after its post or given up by its user,
/// with a payment built on it that a broadcaster took or contends: neither is
/// ended, and no coin moves.
#[tokio::test]
async fn a_payment_with_a_kept_one_built_on_it_is_ended_by_no_road() {
    use crate::broadcast_verify::{BroadcastVerification, PresenceReport};
    for road in [Road::FollowUp, Road::Abort] {
        for word in [Word::Took, Word::Contends] {
            let (storage, root, member, coin) =
                root_with_a_member(("sending", "unsent"), word).await;
            let stands = tx_status(&storage, &member).await;
            match road {
                Road::FollowUp => {
                    let opts = TickOptions {
                        refused_coins: crate::config::RefusedPaymentCoins::Release,
                        ..TickOptions::default()
                    };
                    let absent = PresenceReport::from_verification(BroadcastVerification::Rejected);
                    crate::server::broadcast_follow_up::apply_presence_report(
                        &storage,
                        &status_source(vec![answers(None)]),
                        &opts,
                        &root,
                        &[],
                        &absent,
                    )
                    .await;
                }
                Road::Abort => {
                    let owner = crate::store::owner_of(storage.pool(), &root).await.unwrap();
                    let (identity, user) = owner.unwrap();
                    let auth = bsv_wallet_toolbox::AuthId::with_user_id(identity, user);
                    let done =
                        crate::retire_guard::abort_on_store(&storage, &auth, root.clone()).await;
                    let refused = crate::retire_guard::AbortRefusal::KeptAbove(member.clone());
                    assert_eq!(done.unwrap(), Err(refused), "{word:?}");
                }
            }
            let case = format!("{road:?}, {word:?}");
            assert_eq!(tx_status(&storage, &member).await, stands, "{case}");
            assert_eq!(tx_status(&storage, &root).await, "sending", "{case}");
            assert_eq!(output_state(&storage, coin).await.0, 0, "{case}");
        }
    }
}

/// Why this wallet writes a seen root's words itself ([`raise_seen_root`]): no
/// other pass does within a tick. Beside a status source that holds the root,
/// the tracker's pass and another dry run leave its words as they are, and
/// they are all that runs under `serve`; the library's monitor, which `daemon`
/// runs too, looks at a failed payment again an hour after its last write.
#[tokio::test]
async fn no_other_pass_raises_a_seen_root_within_a_tick() {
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
