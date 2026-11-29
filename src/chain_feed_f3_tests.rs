//! The two rulings of the stack's keeper after #618's lane F2 (#710): the
//! pause after a 429 or a 403 is the process's, and the deadline of the
//! pull at use bounds the act's wait and never the work. Every header
//! service here is the stub of `chain_feed_tests.rs` (`stub`: `GET /events`
//! alone, on 127.0.0.1 at a port the system picks, the address asserted to
//! be loopback, any other request a stray that fails the test; #637), and
//! every other service the toolbox's `MockWalletServices`.

use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;

use super::h5_tests::{at_use, AtUse, Steps};
use super::pull_tests::{fork_at_900, pass_at, tip_age};
use super::tests::{clock, mined_at_900, page_of, reads, stub, word, Answer, Shared};
use super::*;
use crate::tracker_host::feed_cursor;
use crate::tracker_host::tests::opts;

/// The wall clock's margin over a deadline, for a loaded runner.
const MARGIN: Duration = Duration::from_millis(700);

/// The fork at the coin's height, its page answered after `ms`.
fn slow_fork(txid: &str, ms: u64) -> Answer {
    Answer {
        delay: Some(Duration::from_millis(ms)),
        ..page_of(&[(1, fork_at_900(txid))], false)
    }
}

/// (B1) A page slower than the act's deadline: the act answers inside its
/// deadline with the held state's answer (the coin offered), the pull it
/// began goes on outside it and lands (the cursor moved, the fork
/// delivered), and the next act judges on it (the coin held).
#[tokio::test]
#[ignore = "red at the base: the pull at use is cut at the act's deadline and rolled back, so its cursor never moves"]
async fn a_pull_slower_than_the_acts_deadline_lands_for_the_next_act() {
    let deadline = Duration::from_millis(300);
    let u = at_use(|t| slow_fork(t, 1_500), deadline, 60).await;
    let (answered, took) = u.timed_act().await;
    assert!(took < deadline + MARGIN, "{took:?}");
    assert_eq!(
        answered.offered_satoshis(),
        3_000,
        "the held state's answer"
    );

    // The status once no pull is in flight: the pull's own end.
    let status = u.feed.status().await;
    assert_eq!(status.state, "following", "{status:?}");
    assert_eq!(read_status(&u.storage).await.unwrap().unwrap(), status);
    assert_landed(&u).await;

    let next = u.act().await;
    assert_eq!(
        next.offered_satoshis(),
        0,
        "the fork it delivered holds the coin"
    );
    assert_eq!(next.held.len(), 1);
    assert_eq!(u.reads(), ["0"], "one request");
}

/// The fork at cursor 1 delivered: the cursor moved and the word marked.
async fn assert_landed(u: &AtUse) {
    assert_eq!(
        feed_cursor(&u.storage).await.unwrap(),
        1,
        "the cursor moved"
    );
    assert_eq!(
        word(&u.storage, &u.txid).await.2.as_deref(),
        Some("fork@900")
    );
}

/// (B2) An act that finds a pull in flight from an earlier act does not
/// wait on it, and makes no request: one request at the stub for both.
#[tokio::test]
#[ignore = "red at the base: no pull outlives its act, so the later act, due, asks again"]
async fn an_act_that_finds_a_pull_in_flight_does_not_wait_on_it() {
    let deadline = Duration::from_millis(1_200);
    let u = at_use(|t| slow_fork(t, 2_500), deadline, 60).await;
    u.act().await;

    // A pass's interval later, the pull begun above still in flight.
    u.steps.at(u.steps.now() + 60);
    let (answered, took) = u.timed_act().await;
    assert!(took < deadline / 2, "it did not wait: {took:?}");
    assert_eq!(answered.offered_satoshis(), 3_000);

    u.feed.status().await;
    assert_eq!(u.reads(), ["0"], "one request for both acts");
    assert_landed(&u).await;
}

/// (B3) A pull at use that outlives the whole pull's bound (half the
/// pass's interval: 1 s at an interval of 2 s) is cut there: its delivery,
/// waiting on the store's writer, is rolled back with its cursor, and the
/// pull writes its own status when it ends. The act that began it waited
/// its deadline alone and wrote nothing after it. The next due pull reads
/// the rolled-back row again from the stored cursor and delivers it.
#[tokio::test]
#[ignore = "red at the base: the pull at use is cut at the act's deadline, not the whole pull's bound, and the act writes the status after it"]
async fn a_pull_at_use_past_the_whole_pulls_bound_is_cut_and_read_again() {
    let deadline = Duration::from_millis(300);
    let u = at_use(|t| slow_fork(t, 0), deadline, 2).await;

    // The store's one writer held past the bound, then let go.
    let held = crate::store::writer(&u.storage).await.unwrap();
    let release = async {
        tokio::time::sleep(Duration::from_millis(1_600)).await;
        drop(held);
    };
    let pull = async {
        let started = Instant::now();
        u.feed.pull_if_due(&u.storage, &u.services, &opts()).await;
        started.elapsed()
    };
    let (took, ()) = tokio::join!(pull, release);
    println!("the act's wait took {took:?}");
    assert!(took < deadline + MARGIN, "{took:?}");

    let said = u.could_not_look().await;
    assert!(said.contains("bound"), "{said}");

    u.steps.at(u.steps.now() + 2);
    u.feed.pull_if_due(&u.storage, &u.services, &opts()).await;
    u.feed.status().await;
    assert_eq!(u.reads(), ["0", "0"], "read again from the stored cursor");
    assert_landed(&u).await;
}

/// How a tenant pulls: by its served pass, or at use with the pass off.
enum Pull {
    Pass(FeedPuller),
    Use(FeedAtUse),
}

/// One tenant of a `serve-fleet --daemon` process: its own wallet and its
/// own cursor, a puller of its own, the process's pauses.
struct Tenant {
    storage: StorageSqlx,
    services: MockWalletServices,
    pull: Pull,
}

impl Tenant {
    async fn new(base: &str, pauses: &Arc<FeedPauses>, at_use: bool, steps: &Steps) -> Self {
        let (storage, services, _) = mined_at_900().await;
        let puller = FeedPuller::open(base, &storage, steps, !at_use)
            .await
            .with_interval(60)
            .with_pauses(pauses.clone());
        let pull = if at_use {
            Pull::Use(FeedAtUse::with_clock(puller, steps.clone()))
        } else {
            Pull::Pass(puller)
        };
        Self {
            storage,
            services,
            pull,
        }
    }

    /// The tenant's due pull at `at`: its pass, or an act's pull at use
    /// (and its end awaited).
    async fn pull(&mut self, at: u64, steps: &Steps) {
        steps.at(at);
        match &mut self.pull {
            Pull::Pass(feed) => {
                pass_at(&self.storage, &self.services, feed, at).await;
            }
            Pull::Use(feed) => {
                feed.pull_if_due(&self.storage, &self.services, &opts())
                    .await;
                feed.status().await;
            }
        }
    }

    /// Its status as `GET /chain-feed` serves it.
    async fn served(&self, pauses: &FeedPauses) -> FeedStatus {
        pauses
            .served(read_status(&self.storage).await.unwrap())
            .unwrap()
    }
}

/// Two tenants against one header service, `A` at cursor 5 and `B` at 7;
/// then `A` meets `refused` at `t0 + 60`.
async fn fleet_paused(
    at_use: bool,
    refused: &dyn Fn() -> Answer,
) -> (Shared, Arc<FeedPauses>, Steps, [Tenant; 2]) {
    let tip = |n: u64| page_of(&[(n, tip_age(n))], false);
    let (base, shared) = stub(vec![tip(5), tip(7), refused()]).await;
    let pauses = Arc::new(FeedPauses::default());
    let steps = Steps(Arc::new(AtomicU64::new(clock().0)));
    let t0 = steps.now();
    let mut a = Tenant::new(&base, &pauses, at_use, &steps).await;
    let mut b = Tenant::new(&base, &pauses, at_use, &steps).await;
    a.pull(t0, &steps).await;
    b.pull(t0, &steps).await;
    a.pull(t0 + 60, &steps).await;
    assert_eq!(reads(&shared), ["0", "0", "5"]);
    (shared, pauses, steps, [a, b])
}

/// (A1 to A5) THE PAUSE IS THE PROCESS'S (the stack's keeper's ruling
/// (ii), #710). Two tenants, a 429 with `Retry-After: 120` or a 403 (an
/// hour) met by `A`, both through their served pass and both pulled at use:
/// inside the pause neither tenant makes a request, and both serve
/// `paused` with the one `pausedUntil`; at its end the two tenants' due
/// pulls, run at once, make ONE request between them. Answered 200, the
/// pause is over for both and each tenant's next pull names its own cursor;
/// answered with the same refusal, the pause stands again for both.
#[tokio::test]
async fn a_pause_one_tenant_meets_holds_every_tenant_and_one_request_ends_it() {
    let refusals: [(u16, Option<&str>, u64); 2] = [(429, Some("120"), 120), (403, None, 3600)];
    for at_use in [false, true] {
        for (code, retry_after, wait) in refusals {
            for again in [false, true] {
                let case = format!("at use {at_use}, {code}, again {again}");
                let refused = || super::h5_tests::paused_by(code, retry_after);
                let (shared, pauses, steps, [mut a, mut b]) = fleet_paused(at_use, &refused).await;
                let until = steps.now() + wait;
                // The one request's answer, slow enough that the other
                // tenant's due pull meets it in flight.
                let end = if again {
                    refused()
                } else {
                    page_of(&[], false)
                };
                shared.lock().unwrap().pages.push_back(Answer {
                    delay: Some(Duration::from_millis(300)),
                    ..end
                });
                for at in (steps.now()..until).step_by(60).chain([until - 1]) {
                    a.pull(at, &steps).await;
                    b.pull(at, &steps).await;
                }
                assert_eq!(reads(&shared).len(), 3, "{case}: none inside the pause");
                for t in [&a, &b] {
                    let served = t.served(&pauses).await;
                    assert_eq!(served.state, "paused", "{case}");
                    assert_eq!(served.paused_until, Some(until), "{case}");
                }
                tokio::join!(a.pull(until, &steps), b.pull(until, &steps));
                let asked = reads(&shared);
                assert_eq!(asked.len(), 4, "{case}: one request at its end");
                assert!(["5", "7"].contains(&asked[3].as_str()), "{case}: {asked:?}");
                let next = until + 60;
                a.pull(next, &steps).await;
                b.pull(next, &steps).await;
                let asked = reads(&shared);
                if again {
                    assert_eq!(asked.len(), 4, "{case}: the pause again, for both");
                    for t in [&a, &b] {
                        let served = t.served(&pauses).await;
                        assert_eq!(served.paused_until, Some(until + wait), "{case}");
                    }
                } else {
                    assert_eq!(asked[4..], ["5", "7"], "{case}: each its own cursor");
                    for t in [&a, &b] {
                        assert_eq!(t.served(&pauses).await.state, "following", "{case}");
                    }
                }
            }
        }
    }
}

/// The pause is keyed by the header service: a tenant of the same process
/// on another service is not held by it.
#[tokio::test]
async fn two_header_services_are_two_pauses() {
    let refused = || super::h5_tests::paused_by(429, None);
    let (shared, pauses, steps, _fleet) = fleet_paused(false, &refused).await;
    let (other, other_shared) = stub(vec![]).await;
    let mut c = Tenant::new(&other, &pauses, false, &steps).await;
    c.pull(steps.now() + 60, &steps).await;
    assert_eq!(reads(&other_shared), ["0"], "the other service is asked");
    assert_eq!(reads(&shared).len(), 3);
    assert_eq!(c.served(&pauses).await.state, "following");
}
