//! The pull (#618): the daemon reads the header service's feed by its page
//! endpoint, one page read before each served pass's tick, more only while
//! the page says `hasMore`, and none between passes. The header service here
//! is an in-process stub that serves `GET /events` and nothing else: any
//! other request (the held stream among them) is recorded as a stray and
//! fails the test. The stub binds 127.0.0.1 on a port the system picks, and
//! every test reads its requests back from the stub itself (#637).

use std::time::Duration;

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;
use serde_json::{json, Value};

use super::tests::{
    answer, clock, eh, fault_kind, mined_at_900, page_of, reads, stub, word, Answer,
};
use super::*;
use crate::broadcast_reconcile::{run_served_pass, ServedPassReport, DEFAULT_ABSENCE_MINUTES};
use crate::test_support::Markers;
use crate::tracker_host::tests::{header, header_with_hash, opts, FixedClock};
use crate::tracker_host::{deliver_chain_event, feed_cursor, TickOptions};

fn tip_age(seconds: u64) -> Value {
    json!({"v": 1, "kind": "tipAge", "seconds": seconds,
           "tip": eh(905, &"0a".repeat(32), &"09".repeat(32), &"0b".repeat(32))})
}

fn fork_at_900(txid: &str) -> Value {
    json!({
        "v": 1, "kind": "fork", "height": 900, "depth": 1,
        "competingTips": [
            eh(900, &"d1".repeat(32), &"d0".repeat(32), txid),
            eh(900, &"d2".repeat(32), &"d0".repeat(32), &"ee".repeat(32)),
        ],
    })
}

/// The pass's options as the daemon runs them: the feed pulled.
fn pulled() -> TickOptions {
    TickOptions {
        feed_held: true,
        ..opts()
    }
}

/// One served pass, as the daemon's loop runs it, with the puller.
async fn pass(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    feed: &mut FeedPuller,
) -> ServedPassReport {
    pass_at(storage, services, feed, clock().0).await
}

/// [`pass`], on a clock that reads `at`.
async fn pass_at(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    feed: &mut FeedPuller,
    at: u64,
) -> ServedPassReport {
    let report = run_served_pass(
        storage,
        services,
        &FixedClock(at),
        &pulled(),
        None,
        Some(feed),
        DEFAULT_ABSENCE_MINUTES,
    )
    .await
    .expect("the pass runs its tick whatever the feed answered");
    println!("{}", report.summary());
    let stored = read_status(storage).await.unwrap().unwrap();
    println!("feed status: {}", serde_json::to_string(&stored).unwrap());
    assert_eq!(&stored, feed.status(), "the status is stored as held");
    report
}

async fn puller(base: &str, storage: &StorageSqlx) -> FeedPuller {
    FeedPuller::open(base, storage, &clock(), true).await
}

/// THE DECIDING TEST of #618: N passes make exactly N page reads, more only
/// while a page says `hasMore`, and none between passes; nothing asks the
/// stream.
#[tokio::test]
async fn n_passes_make_n_page_reads_more_only_while_has_more_and_none_between() {
    let (storage, services, _) = mined_at_900().await;
    let (base, shared) = stub(vec![
        page_of(&[(1, tip_age(10)), (2, tip_age(20))], true),
        page_of(&[(3, tip_age(30))], false),
    ])
    .await;
    let mut feed = puller(&base, &storage).await;
    assert!(
        reads(&shared).is_empty(),
        "opening the puller reads nothing"
    );
    assert_eq!(feed.status().state, "replaying");

    pass(&storage, &services, &mut feed).await;
    assert_eq!(reads(&shared), ["0", "2"], "one read, one more for hasMore");
    assert_eq!(feed.status().state, "following");
    assert_eq!(feed.status().delivered, 3);
    assert_eq!(feed_cursor(&storage).await.unwrap(), 3);

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(reads(&shared).len(), 2, "no read between passes");

    pass(&storage, &services, &mut feed).await;
    pass(&storage, &services, &mut feed).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(reads(&shared), ["0", "2", "3", "3"]);
    assert_eq!(feed.status().reconnects, 0);
}

/// A pass reads at most the page cap; the next pass goes on from the
/// stored cursor.
#[tokio::test]
async fn a_pass_reads_at_most_the_page_cap() {
    let (storage, services, _) = mined_at_900().await;
    let pages: Vec<Answer> = (1..=PAGE_CAP + 2)
        .map(|n| page_of(&[(n as u64, tip_age(n as u64))], true))
        .collect();
    let (base, shared) = stub(pages).await;
    let mut feed = puller(&base, &storage).await;
    pass(&storage, &services, &mut feed).await;
    assert_eq!(reads(&shared).len(), PAGE_CAP);
    assert_eq!(feed.status().state, "replaying", "stopped at the cap");
    assert_eq!(feed_cursor(&storage).await.unwrap(), PAGE_CAP as u64);
    pass(&storage, &services, &mut feed).await;
    let since = reads(&shared);
    assert_eq!(since[PAGE_CAP], PAGE_CAP.to_string());
    // Two more pages say hasMore, then the stub's empty page ends it.
    assert_eq!(since.len(), PAGE_CAP + 3);
    assert_eq!(feed.status().state, "following");
}

/// A reorg's row the header service writes between two passes reaches the
/// tracker on the next pass, before that pass's tick: the word goes
/// `stale` and the same pass's tick asks for its proof.
#[tokio::test]
async fn a_reorg_served_between_two_passes_reaches_the_tracker_before_that_passs_tick() {
    let (storage, services, txid) = mined_at_900().await;
    let a1: String = sqlx::query_scalar("SELECT header_hash FROM tracker_states WHERE txid = ?")
        .bind(&txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let (base, shared) = stub(vec![]).await;
    let mut feed = puller(&base, &storage).await;
    pass(&storage, &services, &mut feed).await;
    assert_eq!(word(&storage, &txid).await.0, "mined");

    // Between the passes: the header service applies a reorg at 900.
    services.set_header_for_height(header(900, &"ee".repeat(32), 7));
    let reorg = json!({
        "v": 1, "kind": "reorg", "forkHeight": 900, "depth": 1,
        "deactivatedHeaders": [eh(900, &a1, &"b0".repeat(32), &txid)],
        "newTip": eh(901, &"b3".repeat(32), &"b2".repeat(32), &"ee".repeat(32)),
    });
    shared
        .lock()
        .unwrap()
        .pages
        .push_back(page_of(&[(1, reorg)], false));
    services.reset_history();

    let report = pass(&storage, &services, &mut feed).await;
    assert_eq!(reads(&shared), ["0", "0"]);
    // The pull delivered the reorg (`stale`, `reorg@900`) before the tick,
    // and the same pass's tick asked that re-ask's proof: the mock's path
    // at 900 no longer checks against the header now at 900, so the word
    // stays `stale` with the re-ask `proof_failed@900`. Had the tick run
    // before the delivery, it would have asked nothing (a `mined` word with
    // no re-ask) and the word would read `reorg@900`.
    assert_eq!(
        word(&storage, &txid).await,
        (
            "stale".to_string(),
            None,
            Some("proof_failed@900".to_string())
        )
    );
    assert_eq!(
        services.call_count("get_merkle_path"),
        1,
        "the same pass's tick asked the stale word's proof"
    );
    assert_eq!(report.tracker.asked, 1, "{}", report.summary());
    assert_eq!(report.feed.as_ref().map(|f| f.delivered), Some(1));
}

/// A delivered row the service could not read (`kind: unreadable`): the
/// rows before it on the page are delivered, the host stops at it with the
/// service's fault named, and nothing after it is delivered; later passes
/// make no request.
#[tokio::test]
async fn an_unreadable_item_delivers_the_rows_before_it_and_stops_at_it() {
    let (storage, services, txid) = mined_at_900().await;
    let unreadable = json!({"v": 1, "kind": "unreadable", "cursor": 14369,
                            "fault": "unknownShape: a row of no kind"});
    let (base, shared) = stub(vec![page_of(
        &[
            (14368, tip_age(10)),
            (14369, unreadable),
            (14370, fork_at_900(&txid)),
        ],
        false,
    )])
    .await;
    let mut feed = puller(&base, &storage).await;
    pass(&storage, &services, &mut feed).await;
    let status = feed.status().clone();
    let fault = status.fault.clone().unwrap();
    assert_eq!(fault.kind, "unreadable");
    assert_eq!(fault.cursor, "14368", "stopped at the stored cursor");
    assert_eq!(fault.event_cursor.as_deref(), Some("14369"));
    assert!(
        fault.detail.contains("unknownShape: a row of no kind"),
        "{}",
        fault.detail
    );
    assert_eq!(status.state, "stopped");
    assert_eq!(status.delivered, 1);
    assert_eq!(feed_cursor(&storage).await.unwrap(), 14368);
    assert_eq!(
        word(&storage, &txid).await.2,
        None,
        "the fork after it is not delivered"
    );

    pass(&storage, &services, &mut feed).await;
    pass(&storage, &services, &mut feed).await;
    assert_eq!(reads(&shared).len(), 1, "no request after the stop");
}

/// 410 (a cursor below the floor), 409 (a cursor ahead of the tail), 400,
/// another 4xx (a 429 among them) and a page the decoder refuses each stop
/// at the stored cursor with its own kind, read from the status and never
/// from the body's words; later passes make no request.
#[tokio::test]
async fn refusals_and_a_decode_fault_stop_at_the_stored_cursor_and_later_passes_ask_nothing() {
    let expired = json!({"v": 1, "error": "cursorExpired", "floor": "120",
                         "tip": {"height": 905, "hash": "0a".repeat(32)}})
    .to_string();
    // A 409's body that names another fault: the status decides.
    let ahead = json!({"code": "ERR_INTERNAL", "description": "cursorExpired: misleading",
                       "status": "error"})
    .to_string();
    let cases: Vec<(Answer, &str)> = vec![
        (answer(410, &expired), "cursorExpired"),
        (answer(409, &ahead), "cursorAhead"),
        (answer(400, "{\"error\":\"badCursor\"}"), "refused"),
        (answer(404, "not found"), "refused"),
        (answer(429, "slow down"), "refused"),
        (answer(200, "not a page"), "decode"),
        (
            answer(
                200,
                &json!({"v": 1, "cursor": "6", "events": [
                {"cursor": "six", "event": tip_age(1)}], "hasMore": false})
                .to_string(),
            ),
            "decode",
        ),
    ];
    for (refusal, kind) in cases {
        let (storage, services, _) = mined_at_900().await;
        let (base, shared) = stub(vec![page_of(&[(5, tip_age(5))], false), refusal]).await;
        let mut feed = puller(&base, &storage).await;
        pass(&storage, &services, &mut feed).await;
        assert_eq!(feed.status().state, "following", "{kind}");
        pass(&storage, &services, &mut feed).await;
        let status = feed.status().clone();
        assert_eq!(fault_kind(&status), kind);
        assert_eq!(status.state, "stopped", "{kind}");
        assert_eq!(status.fault.as_ref().unwrap().cursor, "5", "{kind}");
        assert_eq!(feed_cursor(&storage).await.unwrap(), 5, "{kind}");
        pass(&storage, &services, &mut feed).await;
        pass(&storage, &services, &mut feed).await;
        assert_eq!(
            reads(&shared),
            ["0", "5"],
            "{kind}: nothing asked after the stop"
        );
    }
}

/// A 503 or a timeout fails that pass's pull: could not look, never an
/// answer. The pass still runs its tick, the status says `reconnecting`
/// with the failure, and the next pass reads from the stored cursor.
#[tokio::test]
async fn a_timeout_or_a_503_fails_that_passs_pull_the_pass_ticks_and_the_next_reads_again() {
    for slow in [false, true] {
        let (storage, services, _) = mined_at_900().await;
        let failing = if slow {
            Answer {
                delay: Some(Duration::from_secs(3)),
                ..page_of(&[(9, tip_age(9))], false)
            }
        } else {
            answer(503, "busy")
        };
        let (base, shared) = stub(vec![
            page_of(&[(5, tip_age(5))], false),
            failing,
            page_of(&[(8, tip_age(8))], false),
        ])
        .await;
        let mut feed = puller(&base, &storage)
            .await
            .with_timeout(Duration::from_millis(300));
        pass(&storage, &services, &mut feed).await;
        services.reset_history();
        pass(&storage, &services, &mut feed).await;
        assert!(
            services.call_count("get_chain_tip_header") >= 1,
            "slow {slow}: the pass ran its tick"
        );
        let status = feed.status().clone();
        assert_eq!(status.state, "reconnecting", "slow {slow}");
        assert!(status.fault.is_none(), "slow {slow}");
        assert!(status.last_error.is_some(), "slow {slow}");
        assert_eq!(feed_cursor(&storage).await.unwrap(), 5, "slow {slow}");

        pass(&storage, &services, &mut feed).await;
        assert_eq!(reads(&shared), ["0", "5", "5"], "slow {slow}");
        let status = feed.status().clone();
        assert_eq!(status.state, "following", "slow {slow}");
        assert_eq!(status.reconnects, 1, "slow {slow}");
        assert_eq!(feed_cursor(&storage).await.unwrap(), 8, "slow {slow}");
    }
}

/// Cursors ascend and are not dense: a page of 3, 7 and 40 is delivered
/// whole and the next read is from 40. Nothing counts rows by the cursors.
#[tokio::test]
async fn a_page_of_cursors_that_are_not_dense_is_delivered_whole() {
    let (storage, services, _) = mined_at_900().await;
    let (base, shared) = stub(vec![page_of(
        &[(3, tip_age(3)), (7, tip_age(7)), (40, tip_age(40))],
        false,
    )])
    .await;
    let mut feed = puller(&base, &storage).await;
    pass(&storage, &services, &mut feed).await;
    assert_eq!(feed.status().delivered, 3);
    assert_eq!(feed.status().cursor, "40");
    assert_eq!(feed_cursor(&storage).await.unwrap(), 40);
    pass(&storage, &services, &mut feed).await;
    assert_eq!(reads(&shared), ["0", "40"]);
}

/// `serve` reads no feed: its loop is spawned with no puller, and a pass
/// with none asks the header service for no page.
#[tokio::test]
async fn under_serve_no_page_is_read() {
    let source = include_str!("broadcast_reconcile.rs");
    let from = source.find("pub fn spawn_serve_loop").unwrap();
    let body = &source[from..from + source[from..].find("\n}\n").unwrap()];
    assert!(
        body.contains("spawn_served_loop(wallet, config, sse, None, false)"),
        "serve's loop holds no puller: {body}"
    );
    let (storage, services, _) = mined_at_900().await;
    let (_base, shared) = stub(vec![]).await;
    for _ in 0..3 {
        run_served_pass(
            &storage,
            &services,
            &clock(),
            &opts(),
            None,
            None,
            DEFAULT_ABSENCE_MINUTES,
        )
        .await
        .unwrap();
    }
    assert!(reads(&shared).is_empty());
    assert_eq!(read_status(&storage).await.unwrap(), None);
}

/// With the served pass turned off (`BROADCAST_RECONCILE=0`) the daemon
/// reads no page, and the status says so in a word of its own.
#[tokio::test]
async fn with_the_pass_off_no_page_is_read_and_the_status_says_so() {
    let (storage, _, _) = mined_at_900().await;
    let (base, shared) = stub(vec![]).await;
    let feed = FeedPuller::open(&base, &storage, &clock(), false).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(reads(&shared).is_empty());
    let stored = read_status(&storage).await.unwrap().unwrap();
    assert_eq!(stored.state, "passOff");
    assert_eq!(&stored, feed.status());
}

/// The ring of tips the pass keeps in `tracker_meta` (key `tips`).
async fn stored_ring(storage: &StorageSqlx) -> Vec<(u32, String)> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = 'tips'")
            .fetch_optional(storage.pool())
            .await
            .unwrap();
    value.map_or_else(Vec::new, |v| serde_json::from_str(&v).unwrap())
}

/// The header service replaces the block at 905 (the tip the ring holds)
/// and moves its tip to 906; nothing on the feed says so.
fn replace_905(services: &MockWalletServices) -> String {
    let tip = header_with_hash(906, &"0c".repeat(32), 0);
    services.set_header_for_height(header_with_hash(905, &"0d".repeat(32), 0));
    services.set_tip_header(tip.clone());
    tip.hash
}

/// H5 AMENDED, the ring (#618): the served pass keeps its ring of tips and
/// rereads its mined rows unless the feed is live at this pass. With the
/// feed stopped (a 404), and with it catching up across the page cap, the
/// pass reads its ring, finds the block at 905 replaced and rereads the
/// mined rows from there (`moved_from`), and stores the new tip in the
/// ring; with the feed caught up (`following`) it reads no ring.
#[tokio::test]
#[ignore = "red at the base: a puller held means feed_held, so a stopped or capped feed keeps no ring"]
async fn with_the_feed_stopped_or_behind_the_cap_the_pass_keeps_its_ring() {
    for case in ["stopped", "capped", "following"] {
        let (storage, services, _) = mined_at_900().await;
        let ring = stored_ring(&storage).await;
        assert_eq!(
            ring.len(),
            1,
            "{case}: mined_at_900's pass stored the tip at 905"
        );
        let pages = match case {
            "stopped" => vec![answer(404, "not found")],
            "capped" => (1..=PAGE_CAP + 1)
                .map(|n| page_of(&[(n as u64, tip_age(n as u64))], true))
                .collect(),
            _ => vec![page_of(&[(1, tip_age(1))], false)],
        };
        let (base, shared) = stub(pages).await;
        let mut feed = puller(&base, &storage).await;
        let new_tip = replace_905(&services);
        let report = pass(&storage, &services, &mut feed).await;
        assert!(!reads(&shared).is_empty(), "{case}");
        if case == "following" {
            assert_eq!(feed.status().state, "following");
            assert_eq!(report.tracker.moved_from, None, "live: no ring is read");
            assert_eq!(
                stored_ring(&storage).await,
                ring,
                "live: the ring is not written"
            );
        } else {
            assert_ne!(feed.status().state, "following", "{case}");
            assert_eq!(
                report.tracker.moved_from,
                Some(905),
                "{case}: the ring found 905 replaced, {}",
                report.summary()
            );
            assert_eq!(
                stored_ring(&storage).await.last(),
                Some(&(906, new_tip.clone())),
                "{case}: the ring holds the new tip"
            );
        }
    }
}

/// H5 AMENDED: a 408 is a timeout, the 5xx road: that pass's pull fails
/// (`reconnecting`), never a stop, and the next pass reads again from the
/// stored cursor.
#[tokio::test]
#[ignore = "red at the base: a 408 is a 4xx and stops the feed as `refused`"]
async fn a_408_fails_that_passs_pull_alone() {
    let (storage, services, _) = mined_at_900().await;
    let (base, shared) = stub(vec![
        page_of(&[(5, tip_age(5))], false),
        answer(408, "request timeout"),
        page_of(&[(8, tip_age(8))], false),
    ])
    .await;
    let mut feed = puller(&base, &storage).await;
    pass(&storage, &services, &mut feed).await;
    pass(&storage, &services, &mut feed).await;
    let status = feed.status().clone();
    assert_eq!(status.state, "reconnecting");
    assert!(status.fault.is_none());
    assert!(status.last_error.as_deref().unwrap().contains("408"));
    pass(&storage, &services, &mut feed).await;
    assert_eq!(reads(&shared), ["0", "5", "5"]);
    assert_eq!(feed.status().state, "following");
    assert_eq!(feed.status().reconnects, 1);
    assert_eq!(feed_cursor(&storage).await.unwrap(), 8);
}

/// A 429 with `Retry-After: <secs>`, without it, or a 403.
fn paused_by(code: u16, retry_after: Option<&str>) -> Answer {
    Answer {
        headers: retry_after
            .map(|secs| vec![("retry-after", secs.to_string())])
            .unwrap_or_default(),
        ..answer(code, "not now")
    }
}

/// H5 AMENDED, the pause, counted at the stub: a 429 that carries
/// `Retry-After` waits what the server said, never under one pass's
/// interval (60 s) and never over an hour; a 429 without it, or a 403,
/// waits an hour. No request inside the pause (a pass each minute through
/// it), exactly one after it; the same answer starts the same pause again,
/// and a 200 ends it.
#[tokio::test]
#[ignore = "red at the base: a 429 or a 403 stops the feed until a restart"]
async fn a_429_or_a_403_waits_its_pause_then_asks_once() {
    let cases: [(u16, Option<&str>, u64); 5] = [
        (429, Some("120"), 120),
        (429, Some("10"), 60),
        (429, Some("7200"), 3600),
        (429, None, 3600),
        (403, None, 3600),
    ];
    for (code, retry_after, wait) in cases {
        let case = format!("{code} Retry-After {retry_after:?}");
        let (storage, services, _) = mined_at_900().await;
        let (base, shared) = stub(vec![
            page_of(&[(5, tip_age(5))], false),
            paused_by(code, retry_after),
            paused_by(code, retry_after),
            page_of(&[(8, tip_age(8))], false),
        ])
        .await;
        let t0 = clock().0;
        let mut feed = puller(&base, &storage).await;
        pass_at(&storage, &services, &mut feed, t0).await;
        pass_at(&storage, &services, &mut feed, t0).await;
        assert_eq!(reads(&shared).len(), 2, "{case}");
        for started in [t0, t0 + wait] {
            let status = feed.status().clone();
            assert_eq!(status.state, "paused", "{case}");
            assert!(status.fault.is_none(), "{case}: a pause is no stop");
            assert!(status
                .last_error
                .as_deref()
                .unwrap()
                .contains(&code.to_string()));
            let before = reads(&shared).len();
            let mut at = started + 60;
            while at < started + wait {
                pass_at(&storage, &services, &mut feed, at).await;
                at += 60;
            }
            pass_at(&storage, &services, &mut feed, started + wait - 1).await;
            assert_eq!(
                reads(&shared).len(),
                before,
                "{case}: no request inside the pause"
            );
            pass_at(&storage, &services, &mut feed, started + wait).await;
            assert_eq!(
                reads(&shared).len(),
                before + 1,
                "{case}: one request after it"
            );
        }
        assert_eq!(
            feed.status().state,
            "following",
            "{case}: a 200 ends the pause"
        );
        assert_eq!(reads(&shared), ["0", "5", "5", "5"], "{case}");
        assert_eq!(feed_cursor(&storage).await.unwrap(), 8, "{case}");
    }
}

/// H5 AMENDED: every other 4xx stays a stop until a restart. A 404 is
/// asked again by no pass, an hour or a day later.
#[tokio::test]
async fn a_404_stops_until_a_restart() {
    let (storage, services, _) = mined_at_900().await;
    let (base, shared) = stub(vec![
        page_of(&[(5, tip_age(5))], false),
        answer(404, "not found"),
    ])
    .await;
    let t0 = clock().0;
    let mut feed = puller(&base, &storage).await;
    pass_at(&storage, &services, &mut feed, t0).await;
    pass_at(&storage, &services, &mut feed, t0).await;
    assert_eq!(feed.status().state, "stopped");
    for later in [60, 3600, 3601, 86_400] {
        pass_at(&storage, &services, &mut feed, t0 + later).await;
    }
    assert_eq!(reads(&shared), ["0", "5"], "no request after the stop");
    assert_eq!(fault_kind(feed.status()), "refused");
    // A restart (a fresh puller) reads again from the stored cursor.
    let mut restarted = puller(&base, &storage).await;
    pass_at(&storage, &services, &mut restarted, t0 + 86_400).await;
    assert_eq!(reads(&shared), ["0", "5", "5"]);
}

/// (C1) A cursor delivered twice, through the pull and through
/// `deliver_chain_event`, in either order: the second delivery is a no-op
/// (the cursor, the rows and the frozen record as the first left them).
#[tokio::test]
async fn a_cursor_delivered_twice_moves_nothing_the_second_time() {
    let (storage, services, txid) = mined_at_900().await;
    let (base, shared) = stub(vec![
        page_of(&[(1, fork_at_900(&txid))], false),
        // Read from the stored cursor, 2, the service answers with the
        // cursor `deliver_chain_event` delivered below (the same `since`
        // can answer another page later).
        page_of(&[(2, fork_at_900(&txid))], false),
    ])
    .await;
    let mut feed = puller(&base, &storage).await;
    pass(&storage, &services, &mut feed).await;
    let after_pull = word(&storage, &txid).await;
    assert_eq!(
        after_pull.2.as_deref(),
        Some("fork@900"),
        "the fork marked T"
    );
    assert_eq!(feed_cursor(&storage).await.unwrap(), 1);

    // The pull's cursor again, through `deliver_chain_event`: a reorg
    // that would stale T, had it not been delivered already.
    let reorg = json!({
        "v": 1, "kind": "reorg", "forkHeight": 900, "depth": 1,
        "deactivatedHeaders": [eh(900, &"a1".repeat(32), &"b0".repeat(32), &txid)],
        "newTip": eh(901, &"b3".repeat(32), &"b2".repeat(32), &"ee".repeat(32)),
    });
    let event = |value: &Value| decode_envelope(&serde_json::to_vec(value).unwrap()).unwrap();
    let again = deliver_chain_event(&storage, &services, &clock(), &opts(), 1, event(&reorg))
        .await
        .unwrap();
    assert!(again.moved.is_empty(), "nothing moved: {:?}", again.moved);
    assert_eq!(word(&storage, &txid).await, after_pull);
    assert_eq!(feed_cursor(&storage).await.unwrap(), 1);

    // A new cursor through `deliver_chain_event`, then the pull serves it
    // again: the pull's delivery moves nothing and counts nothing.
    // A tip rechecks the fork's mark against the headers and clears it.
    let tip = json!({
        "v": 1, "kind": "tip", "height": 906, "hash": "0c".repeat(32),
        "time": 1_700_000_000u32,
        "header": eh(906, &"0c".repeat(32), &"0a".repeat(32), &"0e".repeat(32)),
    });
    deliver_chain_event(&storage, &services, &clock(), &opts(), 2, event(&tip))
        .await
        .unwrap();
    let after_direct = word(&storage, &txid).await;
    assert_eq!(after_direct.2, None, "the tip cleared the fork's mark");
    let delivered = feed.status().delivered;
    pass(&storage, &services, &mut feed).await;
    assert_eq!(reads(&shared), ["0", "2"]);
    assert_eq!(
        word(&storage, &txid).await,
        after_direct,
        "the fork again moved nothing"
    );
    assert_eq!(feed_cursor(&storage).await.unwrap(), 2);
    assert_eq!(feed.status().delivered, delivered, "nothing counted");
}

/// (C3) A pull that stops at the page cap with more to read says so in
/// one log line, naming the pages read and the cursor the next pass reads
/// from.
#[tokio::test]
#[ignore = "red at the base: a pull that reaches the cap logs nothing"]
async fn a_pull_stopped_at_the_cap_says_so_once() {
    let (markers, _guard) = Markers::capture();
    let (storage, services, _) = mined_at_900().await;
    let pages: Vec<Answer> = (1..=PAGE_CAP + 1)
        .map(|n| page_of(&[(n as u64, tip_age(n as u64))], true))
        .collect();
    let (base, _) = stub(pages).await;
    let mut feed = puller(&base, &storage).await;
    pass(&storage, &services, &mut feed).await;
    let lines = markers.named("chain_feed_more_to_read");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].fields["pages"], PAGE_CAP.to_string());
    assert_eq!(lines[0].fields["cursor"], PAGE_CAP.to_string());
    assert_eq!(lines[0].level, Some(tracing::Level::INFO));
}

/// (C4) The warning while the header service is down, thinned: the
/// opening failure of a run warns, then one warning an hour while the run
/// lasts (24 a day where a pass each minute warned 1,440), every other
/// failing pass at debug; the pull that reads again says once that the
/// feed is back, naming the passes that failed.
#[tokio::test]
#[ignore = "red at the base: every failing pass warns, with no marker"]
async fn the_warning_while_the_header_service_is_down_is_one_an_hour() {
    let (markers, _guard) = Markers::capture();
    let (storage, services, _) = mined_at_900().await;
    // 121 passes a minute apart, two hours and a pass: all fail.
    let mut pages: Vec<Answer> = (0..121).map(|_| answer(503, "down")).collect();
    pages.push(page_of(&[(5, tip_age(5))], false));
    let (base, shared) = stub(pages).await;
    let t0 = clock().0;
    let mut feed = puller(&base, &storage).await;
    for n in 0..=121 {
        pass_at(&storage, &services, &mut feed, t0 + 60 * n).await;
    }
    assert_eq!(
        reads(&shared).len(),
        122,
        "the next pass is the retry, each pass"
    );
    let failed = markers.named("chain_feed_could_not_look");
    assert_eq!(failed.len(), 121);
    let warned: Vec<_> = failed
        .iter()
        .filter(|m| m.level == Some(tracing::Level::WARN))
        .collect();
    assert_eq!(warned.len(), 3, "at 0, 3,600 and 7,200 seconds");
    assert!(failed
        .iter()
        .all(|m| matches!(m.level, Some(tracing::Level::WARN | tracing::Level::DEBUG))));
    let back = markers.named("chain_feed_back");
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0].fields["failed_passes"], "121");
    assert_eq!(feed.status().state, "following");
}
