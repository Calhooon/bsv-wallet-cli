//! The feed as the stack's keeper amended H5 after the pull landed (#618),
//! and the pull at use with the served pass off (K1). Every header service
//! here is the stub of `chain_feed_tests.rs` (`stub`: `GET /events` alone,
//! on 127.0.0.1 at a port the system picks, the address asserted to be
//! loopback, any other request a stray that fails the test; #637), and it
//! counts the requests it is asked (`reads`).

use bsv_wallet_toolbox::WriteOne;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;
use serde_json::{json, Value};

use super::pull_tests::{fork_at_900, pass_at, puller, tip_age};
use super::tests::{
    answer, clock, eh, fault_kind, mined_at_900, page_of, reads, reorg_of_a1, stub, word, Answer,
    Shared,
};
use super::*;
use crate::broadcast_reconcile::ServedPassReport;
use crate::spend_gate::{assess, Assessment, GateOptions, UserCoins};
use crate::test_support::Markers;
use crate::tracker_host::tests::{header, header_with_hash, opts, proven_coin, wallet_storage};
use crate::tracker_host::{deliver_chain_event, feed_cursor};

/// One daemon's feed against the stub: `T` mined at 900 (the tip 905, in
/// the ring), the pages scripted, a puller opened (no page read).
struct Run {
    storage: StorageSqlx,
    services: MockWalletServices,
    txid: String,
    base: String,
    shared: Shared,
    feed: FeedPuller,
}

async fn run(pages: Vec<Answer>) -> Run {
    let (storage, services, txid) = mined_at_900().await;
    let (base, shared) = stub(pages).await;
    let feed = puller(&base, &storage).await;
    Run {
        storage,
        services,
        txid,
        base,
        shared,
        feed,
    }
}

impl Run {
    async fn pass_at(&mut self, at: u64) -> ServedPassReport {
        pass_at(&self.storage, &self.services, &mut self.feed, at).await
    }

    async fn pass(&mut self) -> ServedPassReport {
        self.pass_at(clock().0).await
    }

    fn reads(&self) -> Vec<String> {
        reads(&self.shared)
    }

    fn state(&self) -> &str {
        &self.feed.status().state
    }

    async fn cursor(&self) -> u64 {
        feed_cursor(&self.storage).await.unwrap()
    }
}

/// A page of one `tipAge` row at cursor `n`.
fn tip_page(n: usize, has_more: bool) -> Answer {
    page_of(&[(n as u64, tip_age(n as u64))], has_more)
}

/// Pages 1 to `n`, each saying `hasMore`.
fn pages_with_more(n: usize) -> Vec<Answer> {
    (1..=n).map(|n| tip_page(n, true)).collect()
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

/// H5 AMENDED, the ring: the served pass keeps its ring of tips and
/// rereads its mined rows unless the feed is live at this pass. With the
/// feed stopped (a 404), and with it catching up across the page cap, the
/// pass reads its ring, finds the block at 905, its one tip, replaced and
/// looks down for a mined row it vouches for: the one at 900 was proven by the
/// opening pass, after the ring was read, so none says how far down the
/// replacement reaches (`moved_from` 0), its own header says that it stands,
/// and the pass stores the new tip in the ring; with the feed caught up (`following`) it reads no ring.
#[tokio::test]
async fn with_the_feed_stopped_or_behind_the_cap_the_pass_keeps_its_ring() {
    for case in ["stopped", "capped", "following"] {
        let pages = match case {
            "stopped" => vec![answer(404, "not found")],
            "capped" => pages_with_more(PAGE_CAP + 1),
            _ => vec![tip_page(1, false)],
        };
        let mut r = run(pages).await;
        let ring = stored_ring(&r.storage).await;
        assert_eq!(ring.len(), 1, "{case}: the opening pass stored 905");
        let new_tip = replace_905(&r.services);
        let report = r.pass().await;
        assert!(!r.reads().is_empty(), "{case}");
        if case == "following" {
            assert_eq!(r.state(), "following");
            assert_eq!(report.tracker.moved_from, None, "live: no ring is read");
            assert_eq!(stored_ring(&r.storage).await, ring, "live: not written");
        } else {
            assert_ne!(r.state(), "following", "{case}");
            assert_eq!(
                report.tracker.moved_from,
                Some(0),
                "{case}: the ring found 905 replaced, {}",
                report.summary()
            );
            assert_eq!(
                stored_ring(&r.storage).await.last(),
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
async fn a_408_fails_that_passs_pull_alone() {
    let mut r = run(vec![
        tip_page(5, false),
        answer(408, "request timeout"),
        tip_page(8, false),
    ])
    .await;
    r.pass().await;
    r.pass().await;
    let status = r.feed.status().clone();
    assert_eq!(status.state, "reconnecting");
    assert!(status.fault.is_none());
    assert!(status.last_error.as_deref().unwrap().contains("408"));
    r.pass().await;
    assert_eq!(r.reads(), ["0", "5", "5"]);
    assert_eq!(r.state(), "following");
    assert_eq!(r.feed.status().reconnects, 1);
    assert_eq!(r.cursor().await, 8);
}

/// A 429 with `Retry-After: <secs>`, without it, or a 403.
pub(super) fn paused_by(code: u16, retry_after: Option<&str>) -> Answer {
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
        let refused = || paused_by(code, retry_after);
        let mut r = run(vec![
            tip_page(5, false),
            refused(),
            refused(),
            tip_page(8, false),
        ])
        .await;
        let t0 = clock().0;
        r.pass_at(t0).await;
        r.pass_at(t0).await;
        assert_eq!(r.reads().len(), 2, "{case}");
        for started in [t0, t0 + wait] {
            let status = r.feed.status().clone();
            assert_eq!(status.state, "paused", "{case}");
            assert!(status.fault.is_none(), "{case}: a pause is no stop");
            assert_eq!(status.paused_until, Some(started + wait), "{case}");
            assert_eq!(read_status(&r.storage).await.unwrap().unwrap(), status);
            let said = status.last_error.unwrap_or_default();
            assert!(said.contains(&code.to_string()), "{case}: {said}");
            let before = r.reads().len();
            for at in (started + 60..started + wait).step_by(60) {
                r.pass_at(at).await;
            }
            r.pass_at(started + wait - 1).await;
            assert_eq!(r.reads().len(), before, "{case}: none inside the pause");
            r.pass_at(started + wait).await;
            assert_eq!(r.reads().len(), before + 1, "{case}: one after it");
        }
        assert_eq!(r.state(), "following", "{case}: a 200 ends the pause");
        assert_eq!(r.feed.status().paused_until, None, "{case}");
        assert_eq!(r.reads(), ["0", "5", "5", "5"], "{case}");
        assert_eq!(r.cursor().await, 8, "{case}");
    }
}

/// H5 AMENDED: every other 4xx stays a stop until a restart. A 404 is
/// asked again by no pass, an hour or a day later; a restart reads again.
#[tokio::test]
async fn a_404_stops_until_a_restart() {
    let mut r = run(vec![tip_page(5, false), answer(404, "not found")]).await;
    let t0 = clock().0;
    r.pass_at(t0).await;
    r.pass_at(t0).await;
    assert_eq!(r.state(), "stopped");
    for later in [60, 3600, 3601, 86_400] {
        r.pass_at(t0 + later).await;
    }
    assert_eq!(r.reads(), ["0", "5"], "no request after the stop");
    assert_eq!(fault_kind(r.feed.status()), "refused");
    r.feed = puller(&r.base, &r.storage).await;
    r.pass_at(t0 + 86_400).await;
    assert_eq!(r.reads(), ["0", "5", "5"], "the restart reads again");
}

/// (C1) A cursor delivered twice, through the pull and through
/// `deliver_chain_event`, in either order: the second delivery is a no-op
/// (the cursor, the rows and the counts as the earlier one left them).
#[tokio::test]
async fn a_cursor_delivered_twice_moves_nothing_the_second_time() {
    let mut r = run(vec![]).await;
    let txid = r.txid.clone();
    r.shared.lock().unwrap().pages.extend([
        page_of(&[(1, fork_at_900(&txid))], false),
        // Read from the stored cursor, 2, the service answers with the
        // cursor `deliver_chain_event` delivered below (the same `since`
        // can answer another page later).
        page_of(&[(2, fork_at_900(&txid))], false),
    ]);
    r.pass().await;
    let after_pull = word(&r.storage, &txid).await;
    assert_eq!(
        after_pull.2.as_deref(),
        Some("fork@900"),
        "the fork marked T"
    );
    assert_eq!(r.cursor().await, 1);

    // The pull's cursor again, through `deliver_chain_event`: a reorg
    // that would stale T, had it not been delivered already.
    let reorg = reorg_of_a1(&"a1".repeat(32), &txid);
    let event = |value: &Value| decode_envelope(&serde_json::to_vec(value).unwrap()).unwrap();
    let deliver = |cursor: u64, value: Value| {
        let (storage, services) = (&r.storage, &r.services);
        async move {
            deliver_chain_event(storage, services, &clock(), &opts(), cursor, event(&value))
                .await
                .unwrap()
        }
    };
    let again = deliver(1, reorg).await;
    assert!(again.moved.is_empty(), "nothing moved: {:?}", again.moved);
    assert_eq!(word(&r.storage, &txid).await, after_pull);
    assert_eq!(r.cursor().await, 1);

    // A new cursor through `deliver_chain_event` (a tip: it rechecks the
    // fork's mark against the headers and clears it), then the pull
    // serves that cursor again: it moves nothing and counts nothing.
    let tip = json!({
        "v": 1, "kind": "tip", "height": 906, "hash": "0c".repeat(32),
        "time": 1_700_000_000u32,
        "header": eh(906, &"0c".repeat(32), &"0a".repeat(32), &"0e".repeat(32)),
    });
    deliver(2, tip).await;
    let after_direct = word(&r.storage, &txid).await;
    assert_eq!(after_direct.2, None, "the tip cleared the fork's mark");
    let delivered = r.feed.status().delivered;
    r.pass().await;
    assert_eq!(r.reads(), ["0", "2"]);
    assert_eq!(
        word(&r.storage, &txid).await,
        after_direct,
        "the fork again: nothing"
    );
    assert_eq!(r.cursor().await, 2);
    assert_eq!(r.feed.status().delivered, delivered, "nothing counted");
}

/// (C3) A pull that stops at the page cap with more to read says so in
/// one line, naming the pages read and the cursor the next pass reads
/// from.
#[tokio::test]
async fn a_pull_stopped_at_the_cap_says_so_once() {
    let (markers, _guard) = Markers::capture();
    let mut r = run(pages_with_more(PAGE_CAP + 1)).await;
    r.pass().await;
    let lines = markers.named("chain_feed_more_to_read");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].fields["pages"], PAGE_CAP.to_string());
    assert_eq!(lines[0].fields["cursor"], PAGE_CAP.to_string());
    assert!(lines[0].fields["why"].contains("page cap"), "{lines:?}");
    assert_eq!(lines[0].level, Some(tracing::Level::INFO));
}

/// (C4) The warning while the header service is down, thinned: the
/// opening failure of a run warns, then one warning an hour while the run
/// lasts (24 a day, where a pass each minute warned 1,440), every other
/// failing pass at debug; the pull that reads again says once that the
/// feed is back, naming the passes that failed.
#[tokio::test]
async fn the_warning_while_the_header_service_is_down_is_one_an_hour() {
    let (markers, _guard) = Markers::capture();
    // 121 passes a minute apart, two hours and a pass: all fail.
    let mut pages: Vec<Answer> = (0..121).map(|_| answer(503, "down")).collect();
    pages.push(tip_page(5, false));
    let mut r = run(pages).await;
    let t0 = clock().0;
    for n in 0..=121 {
        r.pass_at(t0 + 60 * n).await;
    }
    assert_eq!(
        r.reads().len(),
        122,
        "the next pass is the retry, each pass"
    );
    let failed = markers.named("chain_feed_could_not_look");
    assert_eq!(failed.len(), 121);
    let level = |l| failed.iter().filter(|m| m.level == Some(l)).count();
    assert_eq!(level(tracing::Level::WARN), 3, "at 0, 3,600 and 7,200 s");
    assert_eq!(level(tracing::Level::DEBUG), 118);
    let back = markers.named("chain_feed_back");
    assert_eq!(back.len(), 1, "{back:?}");
    assert_eq!(back[0].fields["failed_passes"], "121");
    assert_eq!(r.state(), "following");
}

/// (C2) A served pass's whole pull is bound, not its pages alone: half the
/// pass's interval. At an interval of 2 s (a bound of 1 s), pages that
/// each take 300 ms are read while the bound lasts; the pull ends with
/// more to read and says so, and the next pass goes on from the stored
/// cursor.
#[tokio::test]
async fn a_whole_pull_is_bound_by_half_the_interval() {
    assert_eq!(pull_bound(60), Duration::from_secs(30));
    assert_eq!(pull_bound(1), Duration::from_secs(1));
    let (markers, _guard) = Markers::capture();
    let slow = |n| Answer {
        delay: Some(Duration::from_millis(300)),
        ..tip_page(n, true)
    };
    let mut r = run((1..=PAGE_CAP).map(slow).collect()).await;
    r.feed = puller(&r.base, &r.storage).await.with_interval(2);
    let started = Instant::now();
    let report = r.pass().await;
    let took = started.elapsed();
    let pulled = report.feed.unwrap();
    println!("the pull read {} page(s) in {took:?}", pulled.pages);
    assert!(took < Duration::from_millis(1_600), "{took:?}");
    assert!((2..PAGE_CAP).contains(&pulled.pages), "{pulled:?}");
    assert_eq!(r.state(), "replaying");
    let delivered = r.cursor().await;
    assert!(delivered >= 2, "{delivered}");
    let lines = markers.named("chain_feed_more_to_read");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].fields["why"].contains("time bound"), "{lines:?}");
    let before = r.reads().len();
    r.pass().await;
    assert_eq!(r.reads()[before], delivered.to_string());
}

/// A clock the test moves.
#[derive(Clone)]
pub(super) struct Steps(pub(super) Arc<AtomicU64>);

impl Steps {
    pub(super) fn at(&self, t: u64) {
        self.0.store(t, Ordering::SeqCst);
    }
}

impl Clock for Steps {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// A wallet holding one 3,000-sat coin whose creator is `mined` at 900,
/// the tip, adopted by one served pass with no feed. The creator's txid is
/// that of the bytes both its rows store (an empty transaction's), so its
/// proof binds wherever the host reads the bytes behind a path.
pub(super) async fn coin_at_900() -> (StorageSqlx, i64, MockWalletServices, String) {
    let (storage, user) = wallet_storage().await;
    let raw = bsv_sdk::transaction::Transaction::new().to_binary();
    let txid = crate::test_support::txid_of(&raw);
    proven_coin(&storage, user, &txid, 900, 3_000).await;
    for table in ["transactions", "proven_txs"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET raw_tx = ? WHERE txid = ?"
        )))
        .bind(&raw)
        .bind(&txid)
        .write_on(&storage)
        .await
        .unwrap();
    }
    let services = MockWalletServices::builder().build();
    services.set_tip_header(header_with_hash(900, &"0a".repeat(32), 0));
    services.set_header_for_height(header(900, &txid, 0));
    let report = run_served_pass_once(&storage, &services).await;
    assert_eq!(
        word(&storage, &txid).await.0,
        "mined",
        "{}",
        report.summary()
    );
    (storage, user, services, txid)
}

/// One served pass with no feed.
async fn run_served_pass_once(
    storage: &StorageSqlx,
    services: &MockWalletServices,
) -> ServedPassReport {
    crate::broadcast_reconcile::run_served_pass(
        storage,
        services,
        &clock(),
        &opts(),
        None,
        None,
        crate::broadcast_reconcile::DEFAULT_ABSENCE_MINUTES,
    )
    .await
    .unwrap()
}

/// The served pass off (`BROADCAST_RECONCILE=0`): a wallet holding the
/// coin at 900, the stub serving `page` (made from the coin's txid), and the
/// feed pulled at use on a clock the test moves, at the pass's `interval`,
/// under `deadline`.
pub(super) struct AtUse {
    pub(super) storage: StorageSqlx,
    pub(super) user: i64,
    pub(super) services: Arc<MockWalletServices>,
    pub(super) txid: String,
    pub(super) shared: Shared,
    pub(super) steps: Steps,
    pub(super) feed: Arc<FeedAtUse>,
}

pub(super) async fn at_use(
    page: impl FnOnce(&str) -> Answer,
    deadline: Duration,
    interval: u64,
) -> AtUse {
    let (storage, user, services, txid) = coin_at_900().await;
    let services = Arc::new(services);
    let (base, shared) = stub(vec![page(&txid)]).await;
    let steps = Steps(Arc::new(AtomicU64::new(clock().0)));
    let puller = FeedPuller::open(&base, &storage, &steps, false)
        .await
        .with_interval(interval);
    assert_eq!(puller.status().state, "passOff");
    assert_eq!(puller.status().pace, "use");
    let feed = at_use_beside(puller, (&storage, &services), &steps).with_deadline(deadline);
    let feed = Arc::new(feed);
    AtUse {
        storage,
        user,
        services,
        txid,
        shared,
        steps,
        feed,
    }
}

/// `puller` pulled at use, its worker run in a task of its own, as
/// `serve_beside` runs it beside the tenant's server.
pub(super) fn at_use_beside(
    puller: FeedPuller,
    handles: (&StorageSqlx, &Arc<MockWalletServices>),
    steps: &Steps,
) -> FeedAtUse {
    let (feed, worker) = at_use_parts(puller, handles, steps);
    tokio::spawn(worker.run(0));
    feed
}

/// `puller` pulled at use on `steps`: the acts' handle and its worker.
pub(super) fn at_use_parts(
    puller: FeedPuller,
    (storage, services): (&StorageSqlx, &Arc<MockWalletServices>),
    steps: &Steps,
) -> (FeedAtUse, AtUseWorker) {
    let handles = (storage.clone(), services.clone() as Arc<_>);
    FeedAtUse::new(puller, handles, steps.clone())
}

impl AtUse {
    /// One act with the feed pulled at use.
    pub(super) async fn act(&self) -> Assessment {
        act(&self.storage, self.user, &self.services, Some(&self.feed)).await
    }

    /// The same, timed on the wall clock.
    pub(super) async fn timed_act(&self) -> (Assessment, Duration) {
        let started = Instant::now();
        let answered = self.act().await;
        let took = started.elapsed();
        println!("the act took {took:?}");
        (answered, took)
    }

    /// The page reads at the stub.
    pub(super) fn reads(&self) -> Vec<String> {
        reads(&self.shared)
    }

    /// Once no pull is in flight, the pull could not look: the status
    /// stored as held, the cursor unmoved, the fork not delivered. Its
    /// failure, as the status says it.
    pub(super) async fn could_not_look(&self) -> String {
        let status = self.feed.status().await;
        assert_eq!(status.state, "reconnecting", "{status:?}");
        assert_eq!(read_status(&self.storage).await.unwrap().unwrap(), status);
        assert_eq!(feed_cursor(&self.storage).await.unwrap(), 0, "rolled back");
        assert_eq!(
            word(&self.storage, &self.txid).await.2,
            None,
            "not delivered"
        );
        status.last_error.expect("the failure is said")
    }
}

/// One act of the host: the spend gate's read of its coins, with the feed
/// pulled at use or without one.
pub(super) async fn act(
    storage: &StorageSqlx,
    user: i64,
    services: &MockWalletServices,
    feed: Option<&Arc<FeedAtUse>>,
) -> Assessment {
    let gate = GateOptions {
        feed_at_use: feed.cloned(),
        ..GateOptions::default()
    };
    assess(UserCoins::new(storage, user), services, &gate, None)
        .await
        .unwrap()
}

/// THE DECIDING TEST of the pull at use (the stack's keeper's K1): with
/// the served pass off, N acts inside one interval make ONE page read; the
/// row it reads reaches the gate's answer in the same act (a fork at the
/// coin's height holds it); an idle hour makes NONE (no timer runs); the
/// next act after the interval reads one more.
#[tokio::test]
async fn with_the_pass_off_the_feed_is_pulled_at_use_once_an_interval_and_never_idle() {
    let fork = |txid: &str| page_of(&[(1, fork_at_900(txid))], false);
    let u = at_use(fork, AT_USE_DEADLINE, 60).await;
    let t0 = u.steps.now();
    assert!(u.reads().is_empty(), "opening reads no page");

    let opening = u.act().await;
    assert_eq!(u.reads(), ["0"], "the act read one page");
    assert_eq!(
        opening.offered_satoshis(),
        0,
        "the fork it read holds the coin"
    );
    assert_eq!(opening.held.len(), 1);
    assert_eq!(
        word(&u.storage, &u.txid).await.2.as_deref(),
        Some("fork@900")
    );
    let status = u.feed.status().await;
    assert_eq!((&*status.state, &*status.pace), ("following", "use"));
    assert_eq!(read_status(&u.storage).await.unwrap().unwrap(), status);

    for at in [t0, t0 + 1, t0 + 30, t0 + 59] {
        u.steps.at(at);
        u.act().await;
    }
    assert_eq!(u.reads().len(), 1, "five acts in one interval: one read");

    // An idle hour: no act, no read.
    u.steps.at(t0 + 3_600);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(u.reads().len(), 1, "an idle hour reads nothing");

    u.act().await;
    u.act().await;
    assert_eq!(u.reads(), ["0", "1"], "the next act after it: one more");
}

/// A feed that times out delays no answer beyond the deadline, and the
/// answer is the one the held state gives (the gate with no feed). The act
/// writes nothing after its deadline: the stored status is still
/// `passOff`. The pull goes on outside the act and, cut at the whole
/// pull's bound (1 s at an interval of 2 s), says it could not look; the
/// next act inside the interval asks nothing. (Re-pinned for #710: the
/// status is the pull's own end, never the act's, and the interval is short
/// so the bound cuts the hung page.)
#[tokio::test]
async fn a_feed_that_times_out_delays_no_answer_beyond_the_deadline() {
    let hung = |txid: &str| Answer {
        delay: Some(Duration::from_secs(5)),
        ..page_of(&[(1, fork_at_900(txid))], false)
    };
    let deadline = Duration::from_millis(300);
    let u = at_use(hung, deadline, 2).await;
    let held = act(&u.storage, u.user, &u.services, None).await;

    let (answered, took) = u.timed_act().await;
    assert!(took < deadline + Duration::from_millis(700), "{took:?}");
    assert_eq!(u.reads().len(), 1);
    assert_eq!(answered.offered_satoshis(), held.offered_satoshis());
    assert_eq!(
        answered.offered_satoshis(),
        3_000,
        "the held state offers it"
    );
    let stored = read_status(&u.storage).await.unwrap().unwrap();
    assert_eq!(stored.state, "passOff", "the act wrote nothing");
    u.could_not_look().await;

    u.act().await;
    assert_eq!(u.reads().len(), 1, "inside the interval: no read");
}

/// With the pass on nothing of the pull at use runs: the daemon hands the
/// puller to the served pass and none to the gate; `serve` and every
/// command build their gate with none.
#[test]
fn with_the_pass_on_the_gate_holds_no_feed() {
    let source = include_str!("commands/daemon_tenant.rs");
    assert!(source.contains("(Some(puller), None)"), "the pass's puller");
    let config = crate::config::Config::default();
    assert!(GateOptions::from_config(&config).feed_at_use.is_none());
    assert!(GateOptions::default().feed_at_use.is_none());
}
