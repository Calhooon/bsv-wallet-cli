//! The rows lane F3 left (#710, lane F4): the pause ends at a 200 alone; a
//! stored `paused` is never served after its pause is over; the line a
//! pause's end logs. Every header service here is the stub of
//! `chain_feed_tests.rs` (`stub`: `GET /events` alone, on 127.0.0.1 at a
//! port the system picks, the address asserted to be loopback, any other
//! request a stray that fails the test; #637); every other service of a
//! puller is the toolbox's `MockWalletServices`, and the wallet behind a
//! tenant's router is built on `test_support::mock_services`, which points
//! every service at the stub and seals the process's network
//! (`test_support::seal_network`: every non-loopback request to a closed
//! local port).

use std::sync::Arc;
use std::time::Duration;

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use serde_json::Value;

use super::f3_tests::{fleet_paused, Tenant};
use super::h5_tests::{paused_by, Steps};
use super::tests::{answer, page_of, reads, Answer, Shared};
use super::*;
use crate::test_support::Markers;

/// The answer at a pause's end, slow enough that the other tenant's due
/// pull meets it in flight.
fn slow(answer: Answer) -> Answer {
    Answer {
        delay: Some(Duration::from_millis(300)),
        ..answer
    }
}

fn push(shared: &Shared, answer: Answer) {
    shared.lock().unwrap().pages.push_back(answer);
}

/// Two tenants, `A` at cursor 5 and `B` at 7, and `A` met a 429 with
/// `Retry-After: 120`: the stub, the process's pauses, the clock, the two,
/// the header service's base and the pause's end.
struct Paused {
    shared: Shared,
    pauses: Arc<FeedPauses>,
    steps: Steps,
    fleet: [Tenant; 2],
    base: String,
    until: u64,
}

async fn paused(at_use: bool) -> Paused {
    let refused = || paused_by(429, Some("120"));
    let (shared, pauses, steps, fleet) = fleet_paused(at_use, &refused).await;
    let base = read_status(&fleet[0].storage)
        .await
        .unwrap()
        .unwrap()
        .source;
    let until = steps.now() + 120;
    Paused {
        shared,
        pauses,
        steps,
        fleet,
        base,
        until,
    }
}

/// Both tenants' due pulls at `at`, run at once.
async fn both(a: &mut Tenant, b: &mut Tenant, at: u64, steps: &Steps) {
    tokio::join!(a.pull(at, steps), b.pull(at, steps));
}

/// (2) THE PAUSE ENDS AT A 200 (H5 AMENDED; the captain's row (2) after
/// lane F3). Two tenants, a 429 with `Retry-After: 120` met by `A`, and at
/// the pause's end a 503, or a 408: the process stays at ONE request an
/// interval. Inside the next interval ZERO further requests from either
/// tenant; one pass's interval later ONE, made by whichever is due; it is
/// answered 200 and the pause is over: both go on from their own cursors.
/// Through the served pass and pulled at use.
#[tokio::test]
async fn at_a_pauses_end_a_503_or_a_408_keeps_one_request_an_interval_until_a_200() {
    for at_use in [false, true] {
        for code in [503, 408] {
            let case = format!("at use {at_use}, {code} at the end");
            let Paused {
                shared,
                steps,
                fleet: [mut a, mut b],
                until,
                ..
            } = paused(at_use).await;
            push(&shared, slow(answer(code, "not yet")));
            push(&shared, slow(page_of(&[], false)));

            both(&mut a, &mut b, until, &steps).await;
            assert_eq!(reads(&shared).len(), 4, "{case}: one request at its end");
            for at in [until, until + 1, until + 30, until + 59] {
                both(&mut a, &mut b, at, &steps).await;
            }
            assert_eq!(
                reads(&shared).len(),
                4,
                "{case}: none inside the next interval"
            );

            both(&mut a, &mut b, until + 60, &steps).await;
            let asked = reads(&shared);
            assert_eq!(asked.len(), 5, "{case}: one an interval later: {asked:?}");
            assert!(["5", "7"].contains(&asked[4].as_str()), "{case}: {asked:?}");

            a.pull(until + 120, &steps).await;
            b.pull(until + 120, &steps).await;
            assert_eq!(
                reads(&shared)[5..],
                ["5", "7"],
                "{case}: a 200 ended it; each its own cursor"
            );
        }
    }
}

/// (2) A tenant's own stop is that tenant's alone. At the pause's end `A`
/// asks and is answered 404: `A` stops until a restart, and the pause is
/// neither ended for `B` nor copied to it: `B` makes the next single
/// request one pass's interval later, and goes on.
#[tokio::test]
async fn a_404_at_a_pauses_end_stops_that_tenant_alone_and_the_other_asks_an_interval_later() {
    let Paused {
        shared,
        pauses,
        steps,
        fleet: [mut a, mut b],
        until,
        ..
    } = paused(false).await;
    push(&shared, answer(404, "not found"));
    push(&shared, page_of(&[], false));
    push(&shared, page_of(&[], false));

    a.pull(until, &steps).await;
    assert_eq!(reads(&shared).len(), 4, "A's one request at the end");
    assert_eq!(a.served(&pauses).await.state, "stopped");
    for at in [until, until + 1, until + 59] {
        b.pull(at, &steps).await;
    }
    assert_eq!(reads(&shared).len(), 4, "B: none inside the next interval");

    b.pull(until + 60, &steps).await;
    assert_eq!(
        reads(&shared)[4..],
        ["7"],
        "B's one request, its own cursor"
    );
    assert_eq!(b.served(&pauses).await.state, "following");
    for at in [until + 60, until + 120, until + 3_600] {
        a.pull(at, &steps).await;
    }
    b.pull(until + 120, &steps).await;
    assert_eq!(
        reads(&shared)[4..],
        ["7", "7"],
        "A asks nothing after its stop"
    );
    assert_eq!(a.served(&pauses).await.state, "stopped", "A's stop kept");
}

/// `GET /chain-feed` through a tenant's router (its own wallet, the
/// process's pauses), as a caller reads it.
async fn chain_feed_through_router(tenant: &Tenant, pauses: &Arc<FeedPauses>, base: &str) -> Value {
    use tower::ServiceExt;

    let app = router(&tenant.storage, base, None, pauses).await;
    let request = axum::http::Request::get("/chain-feed")
        .header("Origin", "http://host-route.test")
        .body(axum::body::Body::empty())
        .unwrap();
    let (status, _, body) =
        crate::test_support::response_answer(app.oneshot(request).await.unwrap()).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    body["status"].clone()
}

/// (3) and (5): A STORED `paused` IS NEVER SERVED AFTER ITS PAUSE IS OVER,
/// read through each tenant's router. `A` met a 429 (its stored row says
/// `paused`); while the pause stands both tenants' `GET /chain-feed` say
/// `paused` with the one `pausedUntil`, in the future. `B` ends it with a
/// 200 while `A` is idle: `A`'s read says the state it held before the
/// pause (`following`, stored beside the pause) and no `pausedUntil`.
#[tokio::test]
async fn a_stored_paused_row_is_served_as_its_earlier_state_once_the_pause_is_over() {
    let Paused {
        shared,
        pauses,
        steps,
        fleet: [a, mut b],
        base,
        until,
    } = paused(false).await;
    assert_eq!(
        read_status(&a.storage).await.unwrap().unwrap().state,
        "paused",
        "A's own row"
    );
    for t in [&a, &b] {
        let served = chain_feed_through_router(t, &pauses, &base).await;
        assert_eq!(served["state"], "paused", "{served}");
        assert_eq!(served["pausedUntil"], until, "{served}");
        assert!(
            until > crate::tracker_host::SystemClock.now(),
            "in the future"
        );
    }

    push(&shared, page_of(&[], false));
    b.pull(until, &steps).await;
    assert_eq!(reads(&shared)[3..], ["7"], "B's 200");
    let served = chain_feed_through_router(&a, &pauses, &base).await;
    assert_eq!(served["state"], "following", "A's earlier state: {served}");
    assert_eq!(served["pausedUntil"], Value::Null, "{served}");
    assert_eq!(
        read_status(&a.storage).await.unwrap().unwrap().state,
        "paused",
        "A's row is A's own pull's to rewrite"
    );
    let served = chain_feed_through_router(&b, &pauses, &base).await;
    assert_eq!(served["state"], "following", "{served}");
}

/// (4) A pause's end is said once, at info, by the pull whose 200 ended it,
/// with the header service and how long the pause stood; its start was
/// said once, by the pull that met it.
#[tokio::test]
async fn a_pauses_end_is_said_once_with_its_service_and_how_long_it_stood() {
    let (markers, _guard) = Markers::capture();
    let Paused {
        shared,
        steps,
        fleet: [mut a, mut b],
        base,
        until,
        ..
    } = paused(false).await;
    push(&shared, slow(page_of(&[], false)));
    both(&mut a, &mut b, until, &steps).await;
    a.pull(until + 60, &steps).await;

    assert_eq!(markers.named("chain_feed_paused").len(), 1, "its start");
    let ended = markers.named("chain_feed_pause_ended");
    assert_eq!(ended.len(), 1, "its end, once");
    assert_eq!(ended[0].level, Some(tracing::Level::INFO));
    assert_eq!(ended[0].fields["source"], base);
    assert_eq!(ended[0].fields["stood_secs"], "120");
    // Under `daemon` (each puller here opened alone) no line names a
    // tenant: its lines are the base's.
    assert!(markers
        .all()
        .iter()
        .all(|m| !m.fields.contains_key("tenant")));
}

/// The wall clock's margin over a deadline, for a loaded runner.
const MARGIN: Duration = Duration::from_millis(700);

/// The act's deadline in the tests of the worker's task.
const DEADLINE: Duration = Duration::from_millis(300);

/// One tenant with the served pass off, as `daemon_tenant` composes it: a
/// wallet holding the coin at 900, the stub serving a fork at its height
/// after `delay_ms`, the feed pulled at use under the process's `pauses`
/// with `panics` deliveries hooked to panic, and its router (the wallet on
/// `mock_services`, the pull at use and the pauses in its configuration).
async fn tenant(
    pauses: &Arc<FeedPauses>,
    panics: usize,
    delay_ms: u64,
) -> (super::h5_tests::AtUse, AtUseWorker, axum::Router) {
    use std::sync::atomic::{AtomicU64, Ordering};

    let (storage, user, services, txid) = super::h5_tests::coin_at_900().await;
    let services = Arc::new(services);
    let fork = Answer {
        delay: Some(Duration::from_millis(delay_ms)),
        ..page_of(&[(1, super::pull_tests::fork_at_900(&txid))], false)
    };
    let (base, shared) = super::tests::stub(vec![fork]).await;
    let steps = Steps(Arc::new(AtomicU64::new(super::tests::clock().0)));
    let puller = FeedPuller::open(&base, &storage, &steps, false)
        .await
        .with_interval(60)
        .with_pauses(pauses.clone());
    puller.panic_deliveries.store(panics, Ordering::SeqCst);
    let (feed, worker) = super::h5_tests::at_use_parts(puller, (&storage, &services), &steps);
    let feed = Arc::new(feed.with_deadline(DEADLINE));
    let app = router(&storage, &base, Some(feed.clone()), pauses).await;
    let u = super::h5_tests::AtUse {
        storage,
        user,
        services,
        txid,
        shared,
        steps,
        feed,
    };
    (u, worker, app)
}

/// A tenant's router over `storage`, its wallet's services on the stub at
/// `base` and the network sealed.
async fn router(
    storage: &bsv_wallet_toolbox::StorageSqlx,
    base: &str,
    at_use: Option<Arc<FeedAtUse>>,
    pauses: &Arc<FeedPauses>,
) -> axum::Router {
    let key = bsv_sdk::primitives::PrivateKey::from_hex(&"07".repeat(32)).unwrap();
    let services = crate::test_support::mock_services(base);
    let wallet = bsv_wallet_toolbox::Wallet::new(Some(key), storage.clone(), services)
        .await
        .unwrap();
    let config = crate::server::ServerConfig {
        feed: ServedFeed {
            at_use,
            pauses: Some(pauses.clone()),
        },
        ..crate::server::ServerConfig::admitting(["host-route.test"]).expect("an originator")
    };
    crate::server::make_router(crate::server::make_wallet_state(wallet), config)
}

/// The tenant's server task as the fleet starts it: its router served on
/// loopback beside the task of its pulls at use (`serve_beside`). Its URL,
/// its port and the task.
async fn serve(
    app: axum::Router,
    worker: AtUseWorker,
) -> (String, u16, tokio::task::JoinHandle<std::io::Result<()>>) {
    let loopback = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
    let listener = tokio::net::TcpListener::bind(loopback).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let port = addr.port();
    let serve = async move { axum::serve(listener, app).await };
    let task = tokio::spawn(serve_beside(serve, Some(worker), port));
    (format!("http://{addr}"), port, task)
}

/// `GET /chain-feed` from the tenant's server, as a caller asks it.
async fn get_chain_feed(url: &str) -> Value {
    // The tenant's own server on loopback (`serve`), never an explorer.
    let route = format!("{url}/chain-feed");
    let answer = reqwest::Client::new()
        .get(route)
        .header("Origin", "http://host-route.test")
        .send()
        .await
        .expect("the tenant's server answers");
    assert_eq!(answer.status(), 200);
    answer.json::<Value>().await.unwrap()["status"].clone()
}

/// The fork pulled at use landed: the cursor moved, the word marked, and
/// the act held the coin.
async fn assert_lands(u: &super::h5_tests::AtUse) {
    let answered = u.act().await;
    assert_eq!(answered.offered_satoshis(), 0, "the fork holds the coin");
    assert_eq!(u.feed.status().await.state, "following");
    assert_eq!(
        crate::tracker_host::feed_cursor(&u.storage).await.unwrap(),
        1
    );
    assert_eq!(
        super::tests::word(&u.storage, &u.txid).await.2.as_deref(),
        Some("fork@900")
    );
}

/// (1) THE WORKER IS ITS OWN TASK. A pull at use whose delivery panics (the
/// test's hook, compiled into tests alone) while the tenant's server
/// answers a request during it and after it: the panic ends that pull
/// alone, logged at error once with the tenant named; the status says the
/// pull could not look and nothing is left in flight; the server's task
/// goes on; the next due act begins a new pull and it lands.
#[tokio::test]
async fn a_pull_whose_delivery_panics_ends_alone_and_the_tenants_server_answers_during_and_after() {
    let (markers, _guard) = Markers::capture();
    let pauses = Arc::default();
    let (u, worker, app) = tenant(&pauses, 1, 800).await;
    let (url, port, server) = serve(app, worker).await;

    let (answered, took) = u.timed_act().await;
    assert!(took < DEADLINE + MARGIN, "{took:?}");
    assert_eq!(
        answered.offered_satoshis(),
        3_000,
        "the held state's answer"
    );
    let during = get_chain_feed(&url).await;
    assert_eq!(during["state"], "passOff", "during the pull: {during}");

    let said = u.could_not_look().await;
    assert!(said.contains("panicked"), "{said}");
    let after = get_chain_feed(&url).await;
    assert_eq!(after["state"], "reconnecting", "after it: {after}");
    assert!(!server.is_finished(), "the tenant's server goes on");
    let panicked = markers.named("chain_feed_pull_panicked");
    assert_eq!(panicked.len(), 1, "logged once");
    assert_eq!(panicked[0].level, Some(tracing::Level::ERROR));
    assert_eq!(panicked[0].fields["tenant"], port.to_string());

    // The next due act: a pass's interval later, the same row again.
    push(
        &u.shared,
        page_of(&[(1, super::pull_tests::fork_at_900(&u.txid))], false),
    );
    u.steps.at(u.steps.now() + 60);
    assert_lands(&u).await;
    assert_eq!(u.reads(), ["0", "0"], "a new pull, from the stored cursor");
    assert!(!server.is_finished());
    server.abort();
}

/// (1) Under `serve-fleet`, a fleet of two tenants: `A`'s pull at use
/// panics, and `B`'s server and feed go on (its act's pull lands), as does
/// `A`'s server; neither tenant's server task ends, so the fleet's join
/// (`serve_fleet::join_daemons`, which ends the fleet when one ends) sees
/// nothing.
#[tokio::test]
async fn in_a_fleet_one_tenants_panicking_pull_ends_no_other_tenant() {
    let pauses = Arc::default();
    let (a, a_worker, a_app) = tenant(&pauses, 1, 0).await;
    let (b, b_worker, b_app) = tenant(&pauses, 0, 0).await;
    let (a_url, _, a_server) = serve(a_app, a_worker).await;
    let (b_url, _, b_server) = serve(b_app, b_worker).await;

    a.act().await;
    assert!(a.could_not_look().await.contains("panicked"));
    assert_lands(&b).await;
    assert_eq!(get_chain_feed(&b_url).await["state"], "following");
    assert_eq!(get_chain_feed(&a_url).await["state"], "reconnecting");
    assert!(!a_server.is_finished() && !b_server.is_finished());

    push(
        &a.shared,
        page_of(&[(1, super::pull_tests::fork_at_900(&a.txid))], false),
    );
    a.steps.at(a.steps.now() + 60);
    assert_lands(&a).await;
    a_server.abort();
    b_server.abort();
}

/// (1) The task ends when its tenant's server ends: `serve_beside` ends
/// the worker's task (aborted) and joins it before it returns, a pull in
/// flight with it (its page still unanswered, its cursor unstored), so no
/// task is left running at shutdown.
#[tokio::test]
async fn the_workers_task_ends_and_is_joined_when_its_tenants_server_ends() {
    let pauses = Arc::default();
    let (u, worker, _app) = tenant(&pauses, 0, 5_000).await;
    let (shut, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve_beside(
        async move { stopped.await.ok() },
        Some(worker),
        3370,
    ));
    u.act().await;
    assert_eq!(u.reads(), ["0"], "a pull in flight");
    assert!(!u.feed.worker_ended());

    let started = std::time::Instant::now();
    shut.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), server)
        .await
        .expect("the server's task ends at once, its pull ended with it")
        .unwrap();
    println!("ended in {:?}", started.elapsed());
    assert!(u.feed.worker_ended(), "the worker's task has ended");
    assert_eq!(
        crate::tracker_host::feed_cursor(&u.storage).await.unwrap(),
        0
    );
    assert!(u
        .feed
        .pull_if_due(&crate::tracker_host::tests::opts())
        .await
        .is_none());
}

/// (3) A row stored before `beforePause` existed still reads, every field
/// with its meaning; served with no pause standing, its `paused` is
/// `reconnecting` (the next pull reads again) with no `pausedUntil`. And a
/// pause whose end has passed, its one request not yet made, is never
/// served as `paused` with that past `pausedUntil`: the row says its
/// earlier state; one second before its end it is `paused`.
#[tokio::test]
async fn an_older_paused_row_still_reads_and_a_past_paused_until_is_never_served() {
    let older = serde_json::json!({
        "source": "http://127.0.0.1:9", "state": "paused", "cursor": "5",
        "delivered": 1, "reconnects": 0, "fault": null,
        "lastError": "HTTP 429: not now", "updatedAt": 1, "pace": "pass",
        "pausedUntil": 61,
    });
    let row: FeedStatus = serde_json::from_value(older.clone()).unwrap();
    assert_eq!(row.before_pause, None);
    assert_eq!(
        serde_json::to_value(&row).unwrap(),
        older,
        "it writes back the same"
    );
    let served_row = served(Some(row), None, 62).unwrap();
    assert_eq!(
        (&*served_row.state, served_row.paused_until),
        ("reconnecting", None)
    );

    let Paused {
        pauses,
        fleet: [a, _b],
        until,
        ..
    } = paused(false).await;
    let stored = read_status(&a.storage).await.unwrap();
    assert_eq!(
        stored.as_ref().unwrap().before_pause.as_deref(),
        Some("following")
    );
    let at = |now| served(stored.clone(), Some(&pauses), now).unwrap();
    assert_eq!(
        (&*at(until - 1).state, at(until - 1).paused_until),
        ("paused", Some(until))
    );
    assert_eq!(
        (&*at(until).state, at(until).paused_until),
        ("following", None)
    );
    let wire = serde_json::to_value(at(until)).unwrap();
    assert!(wire.get("beforePause").is_none(), "never served: {wire}");
}

/// The lines of a test, captured as markers and written at info and above
/// as the daemon's format writes them (no time, no target, no colour) to
/// the file returned.
fn formatted() -> (
    Markers,
    tempfile::NamedTempFile,
    tracing::subscriber::DefaultGuard,
) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::Layer as _;

    crate::test_support::init();
    let markers = Markers::default();
    let lines = tempfile::NamedTempFile::new().unwrap();
    let format = tracing_subscriber::fmt::layer()
        .with_writer(std::sync::Mutex::new(lines.reopen().unwrap()))
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .with_filter(tracing_subscriber::filter::LevelFilter::INFO);
    let subscriber = tracing_subscriber::registry()
        .with(markers.clone())
        .with(format);
    let guard = tracing::subscriber::set_default(subscriber);
    (markers, lines, guard)
}

/// Three tenants of one process at `base`, ports 3370 to 3372, each opened
/// for its port and pulled by its served pass, on a clock at `t0`.
async fn fleet_of_three(
    base: &str,
    t0: u64,
) -> Vec<(
    bsv_wallet_toolbox::StorageSqlx,
    MockWalletServices,
    FeedPuller,
)> {
    let pauses = Arc::new(FeedPauses::default());
    let mut fleet = Vec::new();
    for port in [3370, 3371, 3372] {
        let (storage, services, _) = super::tests::mined_at_900().await;
        let steps = Steps(Arc::new(std::sync::atomic::AtomicU64::new(t0)));
        let puller = FeedPuller::open_for(Some(port), base, &storage, &steps, true)
            .await
            .with_interval(60)
            .with_pauses(pauses.clone());
        fleet.push((storage, services, puller));
    }
    fleet
}

/// (4) THE LOGS OF A FLEET. Three tenants of one `serve-fleet --daemon`
/// process, each opened for its port (`FeedPuller::open_for`), against one
/// header service, through their served passes: `A` (3370) meets a 429
/// with `Retry-After: 120`, and at its end `C` (3372) asks and is answered
/// 200. The lines an operator sees at info and above, as the daemon's
/// format writes them (printed: the pull request carries them verbatim):
/// the pause said once at its start, by `A`, and once at its end, by `C`,
/// with the service and how long it stood; every feed line names its
/// tenant.
#[tokio::test]
async fn a_fleet_of_three_says_one_pause_at_its_start_and_its_end_each_line_naming_its_tenant() {
    let (markers, lines, _guard) = formatted();
    let (base, shared) = super::tests::stub(vec![paused_by(429, Some("120"))]).await;
    let t0 = super::tests::clock().0;
    let mut fleet = fleet_of_three(&base, t0).await;
    for at in [t0, t0 + 60, t0 + 119] {
        for (storage, services, puller) in &mut fleet {
            super::pull_tests::pass_at(storage, services, puller, at).await;
        }
    }
    assert_eq!(
        reads(&shared),
        ["0"],
        "one request, A's; none inside the pause"
    );
    let (storage, services, puller) = &mut fleet[2];
    super::pull_tests::pass_at(storage, services, puller, t0 + 120).await;
    assert_eq!(reads(&shared), ["0", "0"], "C's one request at its end");

    let said = std::fs::read_to_string(lines.path()).unwrap();
    let feed: Vec<&str> = said.lines().filter(|l| l.contains("chain feed")).collect();
    println!("{}", feed.join("\n"));
    let named = |marker| markers.named(marker);
    let started = named("chain_feed_paused");
    assert_eq!(started.len(), 1, "its start, once");
    assert_eq!(started[0].fields["tenant"], "3370");
    let ended = named("chain_feed_pause_ended");
    assert_eq!(ended.len(), 1, "its end, once");
    assert_eq!(ended[0].fields["tenant"], "3372");
    assert_eq!(ended[0].fields["stood_secs"], "120");
    assert_eq!(feed.len(), 2, "two lines at info and above: {feed:?}");
    assert!(
        feed[0].starts_with(" WARN") && feed[0].contains("tenant=3370"),
        "{}",
        feed[0]
    );
    assert!(
        feed[1].starts_with(" INFO") && feed[1].contains("tenant=3372"),
        "{}",
        feed[1]
    );
    let marked = markers.all();
    let lines_of_the_feed = marked.iter().filter(|m| m.marker.starts_with("chain_feed"));
    for m in lines_of_the_feed {
        assert!(m.fields.contains_key("tenant"), "{m:?}");
    }
}
