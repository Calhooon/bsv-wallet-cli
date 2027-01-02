//! The operator's `release-held` (T29 to T35 of the hold plan): the dry run
//! and the five steps of `--execute`, every refusal's code and text, and
//! what it records. Real SQLite, the toolbox's `MockWalletServices`, and
//! local HTTP fixtures on `127.0.0.1:0` for the broadcaster and the chain
//! index ([`super::answering`]); nothing reaches the network.

use bsv_wallet_toolbox::WriteOne;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::StatusCode;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;

use super::{
    answering, ended_by, output_state, spent_coin_fixture, tx_status, ABSENT, NO_RECORD,
    REJECTED_WORD,
};
use crate::broadcast_verify::BroadcastVerifier;
use crate::commands::release_held::{answers, answers_each, print, Printer, Target};
use crate::refusal_hold::release::{
    Refusal, Releaser, Verdict, DRY_RUN_LINE, RELEASE_ASKING, RELEASE_FINAL, RELEASE_WARNING,
};
use crate::refusal_hold::{EndedBy, Road};
use crate::tracker_host::TickOptions;

pub(super) const NOW: i64 = 1_800_000_000;

/// A hold row (or an input row padded to its shape) as the snapshot reads it.
type HoldRow = (String, i64, String, String, i64, i64, i64, String);

/// T (`t_status`, its request `req_status`) spending G's coin, its one post
/// refused by every broadcaster, with its hold open by `road`: (storage, G's
/// coin, T's row).
pub(super) async fn held(
    t: &str,
    t_status: &str,
    req_status: &str,
    road: Road,
) -> (StorageSqlx, i64, i64) {
    let fixture = held_unposted(t, t_status, req_status, road).await;
    super::unanswered_post::refused_by_all(&fixture.0, t).await;
    fixture
}

/// [`held`] with no post on the request's history.
pub(super) async fn held_unposted(
    t: &str,
    t_status: &str,
    req_status: &str,
    road: Road,
) -> (StorageSqlx, i64, i64) {
    let (storage, coin, t_row) = spent_coin_fixture(t, t_status, req_status).await;
    let reason = if road == Road::Upgrade {
        crate::refusal_hold::UPGRADE_REASON
    } else {
        ABSENT
    };
    let opened = crate::refusal_hold::open(&storage, t, road, reason, NOW - 600).await;
    assert!(opened.unwrap().is_some(), "the hold opened");
    (storage, coin, t_row)
}

/// A verifier over a broadcaster answering `broadcaster` and a chain index
/// answering `chain`.
pub(super) async fn verifier(
    broadcaster: (StatusCode, &'static str),
    chain: (StatusCode, &'static str),
) -> BroadcastVerifier {
    let b = answering(broadcaster.0, broadcaster.1).await;
    let c = answering(chain.0, chain.1).await;
    BroadcastVerifier::explicit(true, &b, Some(&c))
}

/// `release-held` over `target` with `verifier`.
pub(super) async fn run(
    storage: &StorageSqlx,
    verifier: &BroadcastVerifier,
    target: &Target,
    execute: bool,
) -> Vec<crate::commands::release_held::Answer> {
    let (services, tick) = (MockWalletServices::new(), TickOptions::default());
    let releaser = releaser(storage, &services, verifier, &tick);
    answers(&releaser, target, execute, NOW).await.unwrap()
}

/// The releaser over the mock services, with `BROADCAST_ABSENCE_MINUTES` 30.
fn releaser<'a>(
    storage: &'a StorageSqlx,
    services: &'a MockWalletServices,
    verifier: &'a BroadcastVerifier,
    tick: &'a TickOptions,
) -> Releaser<'a> {
    Releaser {
        storage,
        services,
        verifier,
        tick,
        absence_minutes: 30,
    }
}

/// `release-held --execute <t>`'s verdict over the definitive absence.
pub(super) async fn release(storage: &StorageSqlx, t: &str) -> Verdict {
    let (services, tick) = (MockWalletServices::new(), TickOptions::default());
    let v = verifier(REJECTED_WORD, NO_RECORD).await;
    let r = releaser(storage, &services, &v, &tick)
        .release(t, NOW)
        .await;
    r.unwrap()
}

/// `release-held --execute <t>` released its 5,000 sats: the hold ended
/// `operator`, T `failed`.
async fn assert_released(storage: &StorageSqlx, t: &str) {
    let verdict = release(storage, t).await;
    assert!(
        matches!(verdict, Verdict::Released(ref h) if h.held_satoshis == 5000),
        "{verdict:?}"
    );
    assert_eq!(ended_by(storage, t).await.as_deref(), Some("operator"));
    assert_eq!(tx_status(storage, t).await, "failed");
}

/// The store as a refusal must leave it: the hold rows, every output's
/// columns, every transaction's and request's words and history; with
/// `tables`, the store's tables too (the dry run creates none; an execute's
/// close step may create the tracker's own, which hold no coin).
pub(super) async fn snapshot(storage: &StorageSqlx, tables: bool) -> String {
    let mut out = String::new();
    for sql in [
        "SELECT txid, opened_at, road, reason, held_inputs, held_satoshis, \
         COALESCE(ended_at, -1), COALESCE(ended_by, '') FROM refusal_holds ORDER BY txid",
        "SELECT txid || ':' || source_txid || ':' || vout, satoshis, '', '', 0, 0, 0, '' \
         FROM refusal_hold_inputs ORDER BY 1",
    ] {
        let rows: Vec<HoldRow> = sqlx::query_as(sql).fetch_all(storage.pool()).await.unwrap();
        writeln!(out, "{rows:?}").unwrap();
    }
    let outputs: Vec<(i64, i64, Option<i64>)> =
        sqlx::query_as("SELECT output_id, spendable, spent_by FROM outputs ORDER BY output_id")
            .fetch_all(storage.pool())
            .await
            .unwrap();
    let txs: Vec<(String, String)> =
        sqlx::query_as("SELECT txid, status FROM transactions ORDER BY txid")
            .fetch_all(storage.pool())
            .await
            .unwrap();
    let reqs: Vec<(String, String, String)> =
        sqlx::query_as("SELECT txid, status, history FROM proven_tx_reqs ORDER BY txid")
            .fetch_all(storage.pool())
            .await
            .unwrap();
    write!(out, "{outputs:?}\n{txs:?}\n{reqs:?}").unwrap();
    if tables {
        let names: Vec<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .fetch_all(storage.pool())
                .await
                .unwrap();
        write!(out, "\n{names:?}").unwrap();
    }
    out
}

/// T29: the dry run prints the hold and the sentence, ends with the dry
/// run's line, and writes nothing (nor creates a table).
#[tokio::test]
async fn release_held_dry_run_writes_nothing_and_prints_the_sentence() {
    let t = "c1".repeat(32);
    let (storage, coin, t_row) = held(&t, "sending", "unsent", Road::ReconcileBroadcasts).await;
    let before = snapshot(&storage, true).await;
    let v = verifier(REJECTED_WORD, NO_RECORD).await;
    let got = run(&storage, &v, &Target::One(t.clone()), false).await;
    assert_eq!(got.len(), 1);
    assert!(!got[0].refused);
    assert!(got[0].text.contains(&t), "{}", got[0].text);
    assert!(
        got[0].text.contains("(road reconcile-broadcasts)"),
        "{}",
        got[0].text
    );
    assert!(
        got[0].text.contains("5000 sats in 1 input(s)"),
        "{}",
        got[0].text
    );
    let close = format!("{RELEASE_WARNING}\n{RELEASE_ASKING}\n{RELEASE_FINAL}");
    assert!(got[0].text.ends_with(&close), "{}", got[0].text);
    assert_eq!(
        RELEASE_ASKING,
        "After a release the wallet goes on asking for this payment's proof only while \
         `bsv-wallet daemon` runs; under `serve` nothing asks."
    );
    assert_eq!(got[0].json["asking"], RELEASE_ASKING);
    assert_eq!(
        RELEASE_FINAL,
        "A release cannot be undone: the payment is failed by it, and its one way back is \
         its own proof."
    );
    assert_eq!(
        RELEASE_WARNING,
        "Anyone who holds this payment's bytes can still post it. If it is mined after these \
         coins are spent again, the later spend fails. Release only a payment you know was \
         never handed over, or one its recipient has given up."
    );
    assert_eq!(
        DRY_RUN_LINE,
        "dry run: nothing written; add --execute to release"
    );
    assert!(print(&got, false, false).is_ok());
    assert_eq!(
        snapshot(&storage, true).await,
        before,
        "the dry run wrote nothing"
    );
    assert_eq!(output_state(&storage, coin).await, (0, Some(t_row)));
}

/// T30: `--execute` on a fresh definitive absence retires T as `release`
/// would have, its coin back; the hold ends `operator` with the history
/// note and the warn line; a second run is refused `no_hold`.
#[tokio::test]
async fn release_held_execute_releases_on_a_fresh_definitive_absence() {
    let t = "c2".repeat(32);
    let (storage, coin, _) = held(&t, "sending", "unsent", Road::ReconcileBroadcasts).await;
    let (markers, _guard) = crate::test_support::Markers::capture();
    assert_released(&storage, &t).await;
    assert_eq!(output_state(&storage, coin).await.0, 1, "G's coin is back");
    let history = history_of(&storage, &t).await;
    assert!(history.contains(r#""what":"operatorRelease""#), "{history}");
    let ended = markers.named("refusal_hold_ended");
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(
        ended[0].fields.get("ended_by").map(String::as_str),
        Some("operator")
    );
    assert_eq!(ended[0].level, Some(tracing::Level::WARN));
    let again = release(&storage, &t).await;
    assert_eq!(again, Verdict::Refused(Refusal::NoHold));
    assert_eq!(
        Refusal::NoHold.message(&t),
        format!(
            "release-held refused: {t} has no open hold (bsv-wallet actions --held lists them)"
        )
    );
}

/// T31: a sighting now (the chain index answers 200) is refused `seen`; a
/// chain index that cannot look (429) beside the broadcaster's negative is
/// refused `not_absent`. Each leaves the store as it was.
#[tokio::test]
async fn release_held_execute_is_refused_on_a_fresh_sighting() {
    const SEEN: (StatusCode, &str) = (StatusCode::OK, r#"{"txid":"x","blockheight":0}"#);
    const BUSY: (StatusCode, &str) = (StatusCode::TOO_MANY_REQUESTS, "{}");
    for (chain, code, start) in [
        (SEEN, "seen", "is known now ("),
        (
            BUSY,
            "not_absent",
            "is not absent everywhere at this moment (",
        ),
    ] {
        let t = "c3".repeat(32);
        let (storage, _, _) = held(&t, "sending", "unsent", Road::ReconcileBroadcasts).await;
        let before = snapshot(&storage, false).await;
        let v = verifier(REJECTED_WORD, chain).await;
        let got = run(&storage, &v, &Target::One(t.clone()), true).await;
        assert!(got[0].refused, "{code}: {}", got[0].text);
        assert_eq!(got[0].json["refused"], code, "{}", got[0].json);
        let prefix = format!("release-held refused: {t} {start}");
        assert!(got[0].text.starts_with(&prefix), "{code}: {}", got[0].text);
        assert_eq!(
            snapshot(&storage, false).await,
            before,
            "{code}: nothing written"
        );
        assert!(print(&got, true, false).is_err(), "{code}: exits non-zero");
    }
}

/// A payment already `failed` is released on this wallet's own verifier alone
/// (its retire, which asks the library's sources, was already made), so there
/// too a chain index that does not answer is "could not look", never
/// "absent": refused `not_absent`, everything as it was, by either road.
#[tokio::test]
async fn a_failed_payment_is_not_released_while_the_chain_index_does_not_answer() {
    let t = "c8".repeat(32);
    let closed = "http://127.0.0.1:9";
    let mut silent = vec![BroadcastVerifier::explicit(
        true,
        &answering(REJECTED_WORD.0, REJECTED_WORD.1).await,
        Some(closed),
    )];
    for status in [
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::SERVICE_UNAVAILABLE,
        StatusCode::INTERNAL_SERVER_ERROR,
    ] {
        silent.push(verifier(REJECTED_WORD, (status, "{}")).await);
    }
    for road in [Road::Upgrade, Road::ReconcileBroadcasts] {
        let (storage, coin, _) = held(&t, "failed", "invalid", road).await;
        let (coin_before, before) = (
            output_state(&storage, coin).await,
            snapshot(&storage, false).await,
        );
        for v in &silent {
            let got = run(&storage, v, &Target::One(t.clone()), true).await;
            assert_eq!(got[0].json["refused"], "not_absent", "{}", got[0].json);
            assert_eq!(snapshot(&storage, false).await, before, "nothing written");
            assert_eq!(output_state(&storage, coin).await, coin_before);
        }
        // Every index answering its clean 404, the same payment is released.
        assert!(matches!(release(&storage, &t).await, Verdict::Released(_)));
    }
}

/// A local port counting the connections made to it (any ask of the
/// broadcaster or a chain index is one); each is closed at once.
async fn counting() -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let (listener, base) = listen().await;
    let counted = Arc::clone(&hits);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            drop(socket);
        }
    });
    (base, hits)
}

/// T32: a request that reads `sending` (a post in flight) is refused
/// `sending` before any network ask; nothing written.
#[tokio::test]
async fn release_held_execute_is_refused_while_the_request_reads_sending() {
    let t = "c4".repeat(32);
    let (storage, _, _) = held(&t, "sending", "sending", Road::ReconcileBroadcasts).await;
    let got = refused_unasked(&storage, &t, "sending").await;
    assert_eq!(
        got[0].text,
        format!(
            "release-held refused: {t}'s request reads sending: a post of it is in flight. \
             Its hold stays; run release-held again after the post's word"
        )
    );
}

/// T33: a proof present at the command's moment (the store's `completed`)
/// closes the hold `proof` and frees nothing: G's coin stays spent by T.
/// (The tracker's checked `mined` word ends a hold by the same close step,
/// pinned by the record's own T6.)
#[tokio::test]
async fn release_held_execute_closes_on_a_proof_and_frees_nothing() {
    let t = "c5".repeat(32);
    let (storage, coin, t_row) = held(&t, "sending", "unsent", Road::ReconcileBroadcasts).await;
    sqlx::query("UPDATE transactions SET status = 'completed' WHERE txid = ?")
        .bind(&t)
        .write_on(&storage)
        .await
        .unwrap();
    assert_eq!(release(&storage, &t).await, Verdict::Closed(EndedBy::Proof));
    assert_eq!(ended_by(&storage, &t).await.as_deref(), Some("proof"));
    assert_eq!(output_state(&storage, coin).await, (0, Some(t_row)));
}

/// T34: an upgrade row (already `failed`, its request `invalid`) is closed
/// `operator` on the fresh definitive absence; the locked-input re-check
/// then returns its coin on its rule.
#[tokio::test]
async fn release_held_execute_on_an_upgrade_row_closes_it() {
    let t = "c6".repeat(32);
    let (storage, coin, _) = held(&t, "failed", "invalid", Road::Upgrade).await;
    assert_released(&storage, &t).await;
    storage
        .recheck_locked_inputs(&MockWalletServices::new(), 20, true)
        .await
        .unwrap();
    assert_eq!(
        output_state(&storage, coin).await.0,
        1,
        "the re-check returned G's coin"
    );
}

/// T35: `--all` judges each hold on its own: the releasable one is
/// released, the refused one listed with its code and left as it was, and
/// the command exits non-zero.
#[tokio::test]
async fn release_held_all_releases_each_and_lists_the_refused() {
    let (storage, a, b, _, _) = two_holds("c7", "c8", "sending").await;
    let got = all_released_then(&storage, &a).await;
    assert_eq!(got[1].json["refused"], "sending");
    assert_open(&storage, &b).await;
    assert!(print(&got, true, true).is_err());
}

/// R1: `--all` runs the close step once, before the holds: a later hold
/// whose own proof that step ended answers `closed` (nothing freed), never
/// `no_hold`, and the command exits 0 when nothing was refused.
#[tokio::test]
async fn release_held_all_answers_closed_for_a_hold_its_close_step_ended() {
    let (storage, a, b, b_coin, b_row) = two_holds("d1", "d2", "unsent").await;
    sqlx::query("UPDATE transactions SET status = 'completed' WHERE txid = ?")
        .bind(&b)
        .write_on(&storage)
        .await
        .unwrap();
    let got = all_released_then(&storage, &a).await;
    assert_eq!(got[1].json["closed"], "proof", "{}", got[1].json);
    assert!(!got[1].refused, "{}", got[1].text);
    assert_eq!(ended_by(&storage, &b).await.as_deref(), Some("proof"));
    assert_eq!(output_state(&storage, b_coin).await, (0, Some(b_row)));
    assert!(print(&got, true, false).is_ok(), "nothing refused: exit 0");
}

/// R6: a crash between the retire and the hold's end leaves the payment
/// `failed` (its request `invalid`) with its hold open; a second run ends
/// the hold `operator` with a note that the retire was already made, and
/// retires nothing again.
#[tokio::test]
async fn release_held_ends_a_hold_whose_retire_was_already_made() {
    let t = "d3".repeat(32);
    let (storage, _, _) = held(&t, "sending", "unsent", Road::ReconcileBroadcasts).await;
    for sql in [
        "UPDATE transactions SET status = 'failed' WHERE txid = ?",
        "UPDATE proven_tx_reqs SET status = 'invalid' WHERE txid = ?",
    ] {
        sqlx::query(sql).bind(&t).write_on(&storage).await.unwrap();
    }
    let verdict = release(&storage, &t).await;
    assert!(
        matches!(verdict, Verdict::Released(ref h) if h.held_satoshis == 5000),
        "{verdict:?}"
    );
    assert_eq!(ended_by(&storage, &t).await.as_deref(), Some("operator"));
    let history = history_of(&storage, &t).await;
    assert!(history.contains(r#""what":"operatorRelease""#), "{history}");
    assert!(history.contains(r#""retireAlreadyMade":true"#), "{history}");
}

/// A broadcaster answering REJECTED that turns `t`'s request `sending` as
/// it answers: a post the daemon starts after the command's `sending` read.
async fn rejecting_while_a_post_starts(storage: &StorageSqlx, t: &str) -> String {
    let writer = storage.clone();
    let t = t.to_string();
    let handler = move || {
        let (writer, t) = (writer.clone(), t.clone());
        async move {
            sqlx::query("UPDATE proven_tx_reqs SET status = 'sending' WHERE txid = ?")
                .bind(&t)
                .write_on(&writer)
                .await
                .map_err(|e| eprintln!("the fixture's write: {e}"))
                .ok();
            let mut resp = axum::response::Response::new(axum::body::Body::from(REJECTED_WORD.1));
            resp.headers_mut().insert(
                reqwest::header::CONTENT_TYPE.as_str(),
                "application/json".parse().unwrap(),
            );
            resp
        }
    };
    let app = axum::Router::new()
        .route("/tx/{txid}", axum::routing::get(handler.clone()))
        .route("/v1/tx/{txid}", axum::routing::get(handler));
    let (listener, base) = listen().await;
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    base
}

/// R15: a request that turns `sending` after the command's `sending` read
/// (here, while the broadcaster answers step 4) is refused `sending` at the
/// retire: the payment stays `sending`, its coin spent by it, its hold open.
#[tokio::test]
async fn release_held_refuses_a_request_that_turned_sending_before_the_retire() {
    let t = "d4".repeat(32);
    let storage = refused_while_a_post_starts(&t, "sending").await;
    assert_eq!(tx_status(&storage, &t).await, "sending");
}

/// T (`t_status`, its request `unsent`, its hold open) released while a
/// post starts as the broadcaster answers step 4: refused `sending`, the
/// coin still spent by T, the hold open and the request at the post's word
/// `sending`. Answers the store.
async fn refused_while_a_post_starts(t: &str, t_status: &str) -> StorageSqlx {
    let (storage, coin, t_row) = held(t, t_status, "unsent", Road::ReconcileBroadcasts).await;
    let b = rejecting_while_a_post_starts(&storage, t).await;
    let c = answering(NO_RECORD.0, NO_RECORD.1).await;
    let got = run(
        &storage,
        &BroadcastVerifier::explicit(true, &b, Some(&c)),
        &Target::One(t.to_string()),
        true,
    )
    .await;
    assert_eq!(got[0].json["refused"], "sending", "{}", got[0].text);
    assert_eq!(output_state(&storage, coin).await, (0, Some(t_row)));
    assert_eq!(ended_by(&storage, t).await, None, "the hold stays open");
    assert_eq!(
        req_status(&storage, t).await,
        "sending",
        "the post's word stands"
    );
    storage
}

/// The request word of `t`.
async fn req_status(storage: &StorageSqlx, t: &str) -> String {
    sqlx::query_scalar("SELECT status FROM proven_tx_reqs WHERE txid = ?")
        .bind(t)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// A payment already `failed` whose request still reads a live word no
/// broadcaster's take stands behind (`unsent`, `nosend`; an `unmined`
/// request is refused `taken` before the claim): the release claims the
/// request as the retire's path does, so the payment reads `failed` and
/// `invalid` afterwards, and the next close step leaves its hold ended (it
/// is not opened again).
#[tokio::test]
async fn release_held_claims_the_live_request_of_a_payment_already_failed() {
    for (seed, live) in [("da", "unsent"), ("dc", "nosend")] {
        let t = seed.repeat(32);
        let (storage, _, _) = held(&t, "failed", live, Road::ReconcileBroadcasts).await;
        assert_released(&storage, &t).await;
        assert_eq!(req_status(&storage, &t).await, "invalid", "{live}");
        let services = MockWalletServices::new();
        let at = NOW + 60;
        let report =
            crate::refusal_hold::close_ended(&storage, &services, &TickOptions::default(), at)
                .await
                .unwrap();
        assert_eq!(report.open, 0, "{live}: {report:?}");
        assert_eq!(
            ended_by(&storage, &t).await.as_deref(),
            Some("operator"),
            "{live}: not opened again"
        );
    }
}

/// A payment already `failed` whose request turns `sending` after the
/// command's `sending` read (while the broadcaster answers step 4) is
/// refused `sending` at the claim: the request keeps the post's word, the
/// coin stays spent by it, its hold stays open.
#[tokio::test]
async fn release_held_refuses_sending_for_a_failed_payment_whose_post_started() {
    let t = "dd".repeat(32);
    let storage = refused_while_a_post_starts(&t, "failed").await;
    assert_eq!(tx_status(&storage, &t).await, "failed");
}

/// R2: each answer is printed as it is made: a fault on the later hold of
/// `--all` leaves the earlier hold's `released:` line written, and the
/// command fails.
#[tokio::test]
async fn release_held_all_prints_each_answer_before_a_later_fault() {
    let (storage, a, b, _, _) = two_holds("d5", "d6", "unsent").await;
    // The later hold's request history is not text: the guard's read of it
    // fails, a fault on that hold alone.
    sqlx::query("UPDATE proven_tx_reqs SET history = x'ff' WHERE txid = ?")
        .bind(&b)
        .write_on(&storage)
        .await
        .unwrap();
    let v = verifier(REJECTED_WORD, NO_RECORD).await;
    let (services, tick) = (MockWalletServices::new(), TickOptions::default());
    let releaser = releaser(&storage, &services, &v, &tick);
    let mut printer = Printer::new(Vec::new(), true, false);
    let outcome = answers_each(&releaser, &Target::All, true, NOW, &mut |x| {
        printer.answer(&x);
    })
    .await;
    assert!(outcome.is_err(), "the later hold faults");
    let text = String::from_utf8(printer.into_inner()).unwrap();
    assert_eq!(text, format!("released: {a} (5000 sats in 1 input(s))\n"));
    assert_open(&storage, &b).await;
    let mut printer = Printer::new(Vec::new(), true, true);
    printer.answer(&crate::commands::release_held::refused(
        &b,
        &Refusal::NoHold,
    ));
    assert!(printer.finish(Err(anyhow::anyhow!("a fault"))).is_err());
}

/// A second held payment of `t`'s wallet, `"<seed>"` repeated, its
/// request `req`, spending a coin of its own, held by the daemon's road:
/// (its txid, the coin, its transaction row).
async fn second_hold(storage: &StorageSqlx, t: &str, seed: &str, req: &str) -> (String, i64, i64) {
    let user: i64 = sqlx::query_scalar("SELECT user_id FROM transactions WHERE txid = ?")
        .bind(t)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let b = seed.repeat(32);
    let b_row = super::insert_tx(storage, user, &b, "sending").await;
    super::insert_req(storage, &b, req, "{}").await;
    super::unanswered_post::refused_by_all(storage, &b).await;
    let source = format!("{seed}{seed}").replace(|c: char| c.is_ascii_digit(), "e");
    let g = super::insert_tx(storage, user, &source.repeat(16), "completed").await;
    let basket: i64 = sqlx::query_scalar("SELECT basket_id FROM output_baskets LIMIT 1")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let coin = super::insert_output(
        storage,
        user,
        basket,
        g,
        &source.repeat(16),
        false,
        Some(b_row),
    )
    .await;
    crate::refusal_hold::open(storage, &b, Road::Daemon, ABSENT, NOW - 300)
        .await
        .unwrap()
        .unwrap();
    (b, coin, b_row)
}

/// `--all --execute` over two holds whose earlier one, `a`, is released.
async fn all_released_then(
    storage: &StorageSqlx,
    a: &str,
) -> Vec<crate::commands::release_held::Answer> {
    let v = verifier(REJECTED_WORD, NO_RECORD).await;
    let got = run(storage, &v, &Target::All, true).await;
    assert_eq!(got.len(), 2);
    assert_eq!(
        got[0].text,
        format!("released: {a} (5000 sats in 1 input(s))")
    );
    assert_eq!(ended_by(storage, a).await.as_deref(), Some("operator"));
    got
}

/// `t`'s hold is still open.
async fn assert_open(storage: &StorageSqlx, t: &str) {
    assert_eq!(ended_by(storage, t).await, None, "{t}'s hold stays open");
}

/// The history of `t`'s request.
async fn history_of(storage: &StorageSqlx, t: &str) -> String {
    sqlx::query_scalar("SELECT history FROM proven_tx_reqs WHERE txid = ?")
        .bind(t)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// A listener on a free local port, and its base URL.
async fn listen() -> (tokio::net::TcpListener, String) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    (listener, base)
}

/// `--execute <t>` refused `code` before any network ask (a verifier whose
/// every ask is counted), the store as it was: the answers.
async fn refused_unasked(
    storage: &StorageSqlx,
    t: &str,
    code: &str,
) -> Vec<crate::commands::release_held::Answer> {
    let before = snapshot(storage, false).await;
    let (base, hits) = counting().await;
    let v = BroadcastVerifier::explicit(true, &base, Some(&base));
    let got = run(storage, &v, &Target::One(t.to_string()), true).await;
    assert_eq!(got[0].json["refused"], code, "{}", got[0].text);
    assert_eq!(hits.load(Ordering::SeqCst), 0, "no network ask");
    assert_eq!(snapshot(storage, false).await, before, "nothing written");
    got
}

/// Two holds: `a` (`"<a>"` repeated, the shared fixture's T) and the later
/// [`second_hold`] `b` with its request `b_req`: (storage, a, b, b's coin,
/// b's row).
async fn two_holds(a: &str, b: &str, b_req: &str) -> (StorageSqlx, String, String, i64, i64) {
    let a = a.repeat(32);
    let (storage, _, _) = held(&a, "sending", "unsent", Road::ReconcileBroadcasts).await;
    let (b, coin, row) = second_hold(&storage, &a, b, b_req).await;
    (storage, a, b, coin, row)
}

/// R14 (and R5): a held payment a broadcaster took since it was held (an
/// accepting row in the broadcast memory) is refused `taken`, naming the
/// memory's provider; the hold and every coin as they were, and nothing is
/// asked of the network. The test fails when step 3 is removed.
#[tokio::test]
async fn release_held_execute_is_refused_when_a_broadcaster_took_it() {
    let t = "d7".repeat(32);
    let (storage, coin, t_row) = held(&t, "sending", "unsent", Road::ReconcileBroadcasts).await;
    storage
        .record_broadcast_status(&t, "arc", "accepted")
        .await
        .unwrap();
    let got = refused_unasked(&storage, &t, "taken").await;
    assert_eq!(
        got[0].text,
        format!(
            "release-held refused: a broadcaster took {t} since it was held (the broadcast \
             memory's row: arc answered accepted). Its hold stays until its proof or a \
             competitor's checked proof"
        )
    );
    assert_eq!(output_state(&storage, coin).await, (0, Some(t_row)));
    assert!(print(&got, true, false).is_err(), "exits non-zero");
    // The same service refuses it after: its take still holds, by its name.
    let told = storage.record_broadcast_status(&t, "arc", "rejected").await;
    told.unwrap();
    let again = refused_unasked(&storage, &t, "taken").await;
    assert_eq!(again[0].text, got[0].text);
}

/// The dry run of a refused payment's hold whose payment's row keeps the proof
/// of a transaction that beat it, or has no answer yet to the ask for one, says
/// so in the beaten payment's words, whatever the road; with neither it reads
/// as before (#794).
#[tokio::test]
async fn the_dry_run_says_that_another_transaction_beat_a_refused_payment() {
    use crate::refusal_hold::release::BEATEN_WARNING;
    let t = "7e".repeat(32);
    let (storage, ..) = held(&t, "sending", "unsent", Road::Daemon).await;
    // Makes the tracker's tables.
    let (services, tick) = (MockWalletServices::new(), TickOptions::default());
    crate::tracker_host::read_creators(&storage, &services, &tick, &[(t.clone(), None)])
        .await
        .unwrap();
    let verifier = verifier(REJECTED_WORD, NO_RECORD).await;
    for (verdict, beaten) in [
        (r#"{"kind":"beaten","proof":{"txid":"aa"},"asks":0}"#, true),
        (
            r#"{"kind":"beaten","proof":null,"asks":0,"nextAt":9}"#,
            true,
        ),
        (
            r#"{"kind":"beaten","proof":null,"asks":1,"nextAt":9}"#,
            false,
        ),
    ] {
        sqlx::query(
            "INSERT INTO tracker_states (txid, word, verdict) VALUES (?1, 'conflicted', ?2) \
             ON CONFLICT(txid) DO UPDATE SET verdict = ?2",
        )
        .bind(&t)
        .bind(verdict)
        .write_on(&storage)
        .await
        .unwrap();
        let said = run(&storage, &verifier, &Target::One(t.clone()), false).await;
        assert_eq!(said[0].text.contains(BEATEN_WARNING), beaten, "{verdict}");
        let field = said[0].json.get("beatenWarning").is_some();
        assert_eq!(field, beaten, "{verdict}");
    }
}
