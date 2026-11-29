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
#[ignore = "red at the base: any answer at a pause's end ends it, and both tenants ask at once"]
async fn at_a_pauses_end_a_503_or_a_408_keeps_one_request_an_interval_until_a_200() {
    for at_use in [false, true] {
        for code in [503, 408] {
            let case = format!("at use {at_use}, {code} at the end");
            let refused = || paused_by(429, Some("120"));
            let (shared, _pauses, steps, [mut a, mut b]) = fleet_paused(at_use, &refused).await;
            let until = steps.now() + 120;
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
#[ignore = "red at the base: a 404 at a pause's end ends the pause, and the other tenant asks at once"]
async fn a_404_at_a_pauses_end_stops_that_tenant_alone_and_the_other_asks_an_interval_later() {
    let refused = || paused_by(429, Some("120"));
    let (shared, pauses, steps, [mut a, mut b]) = fleet_paused(false, &refused).await;
    let until = steps.now() + 120;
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

    let key = bsv_sdk::primitives::PrivateKey::from_hex(&"07".repeat(32)).unwrap();
    let services = crate::test_support::mock_services(base);
    let wallet = bsv_wallet_toolbox::Wallet::new(Some(key), tenant.storage.clone(), services)
        .await
        .unwrap();
    let config = crate::server::ServerConfig {
        feed: ServedFeed {
            at_use: None,
            pauses: Some(pauses.clone()),
        },
        ..crate::server::ServerConfig::admitting(["host-route.test"]).expect("an originator")
    };
    let app = crate::server::make_router(crate::server::make_wallet_state(wallet), config);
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
#[ignore = "red at the base: an idle tenant's stored paused row is served with its past pausedUntil"]
async fn a_stored_paused_row_is_served_as_its_earlier_state_once_the_pause_is_over() {
    let refused = || paused_by(429, Some("120"));
    let (shared, pauses, steps, [a, mut b]) = fleet_paused(false, &refused).await;
    let base = read_status(&a.storage).await.unwrap().unwrap().source;
    let until = steps.now() + 120;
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
#[ignore = "red at the base: a pause's end logs no line"]
async fn a_pauses_end_is_said_once_with_its_service_and_how_long_it_stood() {
    let (markers, _guard) = Markers::capture();
    let refused = || paused_by(429, Some("120"));
    let (shared, _pauses, steps, [mut a, mut b]) = fleet_paused(false, &refused).await;
    let base = read_status(&a.storage).await.unwrap().unwrap().source;
    let until = steps.now() + 120;
    push(&shared, slow(page_of(&[], false)));
    both(&mut a, &mut b, until, &steps).await;
    a.pull(until + 60, &steps).await;

    assert_eq!(markers.named("chain_feed_paused").len(), 1, "its start");
    let ended = markers.named("chain_feed_pause_ended");
    assert_eq!(ended.len(), 1, "its end, once");
    assert_eq!(ended[0].level, Some(tracing::Level::INFO));
    assert_eq!(ended[0].fields["source"], base);
    assert_eq!(ended[0].fields["stood_secs"], "120");
}
