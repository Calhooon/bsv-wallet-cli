//! The pull (#618): the daemon reads the header service's feed by its page
//! endpoint, one page read before each served pass's tick, more only while
//! the page says `hasMore`, and none between passes. The header service here
//! is an in-process stub that serves `GET /events` and nothing else: any
//! other request (the held stream among them) is recorded as a stray and
//! fails the test. The stub binds 127.0.0.1 on a port the system picks, and
//! every test reads its requests back from the stub itself (#637).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;
use chrono::Utc;
use serde_json::{json, Value};

use super::*;
use crate::broadcast_reconcile::{run_served_pass, ServedPassReport, DEFAULT_ABSENCE_MINUTES};
use crate::tracker_host::tests::{header, opts, FixedClock};
use crate::tracker_host::{feed_cursor, stored_word, TickOptions};

/// One scripted answer: the status, the body, and a delay before it.
struct Answer {
    code: u16,
    body: String,
    delay: Option<Duration>,
}

/// What the stub serves, in order, and what it was asked.
#[derive(Default)]
struct Script {
    pages: VecDeque<Answer>,
    /// `since` of each `GET /events`.
    since: Vec<String>,
    /// Every request to a path the header service does not serve here.
    strays: Vec<String>,
}

type Shared = Arc<Mutex<Script>>;

async fn page(State(s): State<Shared>, Query(q): Query<HashMap<String, String>>) -> Response {
    let since = q.get("since").cloned().unwrap_or_default();
    let answer = {
        let mut s = s.lock().unwrap();
        s.since.push(since.clone());
        s.pages.pop_front()
    };
    let answer = answer.unwrap_or_else(|| Answer {
        code: 200,
        body: json!({"v": 1, "cursor": since, "events": [], "hasMore": false}).to_string(),
        delay: None,
    });
    if let Some(delay) = answer.delay {
        tokio::time::sleep(delay).await;
    }
    (
        StatusCode::from_u16(answer.code).unwrap(),
        [
            ("content-type", "application/json"),
            ("cache-control", "no-store"),
            ("x-chain-event-version", "2"),
        ],
        answer.body,
    )
        .into_response()
}

async fn stray(State(s): State<Shared>, uri: Uri) -> Response {
    s.lock().unwrap().strays.push(uri.to_string());
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "not a route of this stub",
    )
        .into_response()
}

/// The stub: `GET /events` alone. Its address is the one the listener was
/// given on loopback, so no request of these tests leaves the host.
async fn stub(pages: Vec<Answer>) -> (String, Shared) {
    let shared: Shared = Arc::new(Mutex::new(Script {
        pages: pages.into(),
        ..Script::default()
    }));
    let app = Router::new()
        .route("/events", get(page))
        .fallback(stray)
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    assert!(addr.ip().is_loopback(), "the stub is on loopback: {addr}");
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), shared)
}

fn reads(shared: &Shared) -> Vec<String> {
    let s = shared.lock().unwrap();
    assert!(
        s.strays.is_empty(),
        "a request off `GET /events`: {:?}",
        s.strays
    );
    s.since.clone()
}

/// A page whose items carry the given string cursors.
fn page_of(events: &[(&str, Value)], has_more: bool) -> Answer {
    let cursor = events
        .last()
        .map(|(c, _)| c.to_string())
        .unwrap_or_default();
    let events: Vec<Value> = events
        .iter()
        .map(|(c, e)| json!({"cursor": c, "event": e}))
        .collect();
    Answer {
        code: 200,
        body: json!({"v": 1, "cursor": cursor, "events": events, "hasMore": has_more}).to_string(),
        delay: None,
    }
}

fn answer(code: u16, body: &str) -> Answer {
    Answer {
        code,
        body: body.to_string(),
        delay: None,
    }
}

/// A public event header (all nine fields).
fn eh(height: u32, hash: &str, previous: &str, root: &str) -> Value {
    json!({
        "version": 536870912, "previousHash": previous, "merkleRoot": root,
        "time": 1_700_000_000u32, "bits": 545259519u32, "nonce": 0, "height": height,
        "hash": hash, "chainWork": format!("{}10", "00".repeat(31)),
    })
}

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

fn clock() -> FixedClock {
    FixedClock(Utc::now().timestamp() as u64)
}

/// The pass's options as the daemon runs them: the feed pulled.
fn pulled() -> TickOptions {
    TickOptions {
        feed_held: true,
        ..opts()
    }
}

/// A wallet whose one transaction `T` is `mined` at 900 (one tracker
/// pass), with the services that proved it.
async fn mined_at_900() -> (StorageSqlx, MockWalletServices, String) {
    let txid = "c4".repeat(32);
    let (storage, services, _) = crate::tracker_host::tests::mined_at_900(&txid).await;
    (storage, services, txid)
}

async fn word(storage: &StorageSqlx, txid: &str) -> (String, Option<u32>, Option<String>) {
    stored_word(storage, txid).await.unwrap().unwrap()
}

/// One served pass, as the daemon's loop runs it, with the puller.
async fn pass(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    feed: &mut FeedPuller,
) -> ServedPassReport {
    let report = run_served_pass(
        storage,
        services,
        &clock(),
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

fn fault_kind(status: &FeedStatus) -> &str {
    status.fault.as_ref().map(|f| f.kind.as_str()).unwrap_or("")
}

/// THE DECIDING TEST of #618: N passes make exactly N page reads, more only
/// while a page says `hasMore`, and none between passes; nothing asks the
/// stream.
#[tokio::test]
async fn n_passes_make_n_page_reads_more_only_while_has_more_and_none_between() {
    let (storage, services, _) = mined_at_900().await;
    let (base, shared) = stub(vec![
        page_of(&[("1", tip_age(10)), ("2", tip_age(20))], true),
        page_of(&[("3", tip_age(30))], false),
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
        .map(|n| page_of(&[(&n.to_string(), tip_age(n as u64))], true))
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
        .push_back(page_of(&[("1", reorg)], false));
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
            ("14368", tip_age(10)),
            ("14369", unreadable),
            ("14370", fork_at_900(&txid)),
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
        let (base, shared) = stub(vec![page_of(&[("5", tip_age(5))], false), refusal]).await;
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
                ..page_of(&[("9", tip_age(9))], false)
            }
        } else {
            answer(503, "busy")
        };
        let (base, shared) = stub(vec![
            page_of(&[("5", tip_age(5))], false),
            failing,
            page_of(&[("8", tip_age(8))], false),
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
        &[("3", tip_age(3)), ("7", tip_age(7)), ("40", tip_age(40))],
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
