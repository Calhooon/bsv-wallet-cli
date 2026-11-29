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

use super::h5_tests::{act, coin_at_900, pulled_at_use, Steps};
use super::pull_tests::fork_at_900;
use super::tests::{clock, page_of, reads, stub, word, Answer};
use super::*;
use crate::tracker_host::feed_cursor;
use crate::tracker_host::tests::opts;

/// The wall clock's margin over a deadline, for a loaded runner.
const MARGIN: Duration = Duration::from_millis(700);

/// The fork at the coin's height, its page answered after `delay`.
fn slow_fork(txid: &str, delay: Duration) -> Answer {
    Answer {
        delay: Some(delay),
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
    let (storage, user, services, txid) = coin_at_900().await;
    let (base, shared) = stub(vec![slow_fork(&txid, Duration::from_millis(1_500))]).await;
    let steps = Steps(Arc::new(AtomicU64::new(clock().0)));
    let deadline = Duration::from_millis(300);
    let feed = pulled_at_use(&base, &storage, &steps, deadline).await;

    let started = Instant::now();
    let answered = act(&storage, user, &services, Some(&feed)).await;
    let took = started.elapsed();
    println!("the act took {took:?} under a {deadline:?} deadline");
    assert!(took < deadline + MARGIN, "{took:?}");
    assert_eq!(
        answered.offered_satoshis(),
        3_000,
        "the held state's answer"
    );

    // The status once no pull is in flight: the pull's own end.
    let status = feed.status().await;
    assert_eq!(status.state, "following", "{status:?}");
    assert_eq!(read_status(&storage).await.unwrap().unwrap(), status);
    assert_eq!(feed_cursor(&storage).await.unwrap(), 1, "the cursor moved");
    assert_eq!(word(&storage, &txid).await.2.as_deref(), Some("fork@900"));

    let next = act(&storage, user, &services, Some(&feed)).await;
    assert_eq!(
        next.offered_satoshis(),
        0,
        "the fork it delivered holds the coin"
    );
    assert_eq!(next.held.len(), 1);
    assert_eq!(reads(&shared), ["0"], "one request");
}

/// (B2) An act that finds a pull in flight from an earlier act does not
/// wait on it, and makes no request: one request at the stub for both.
#[tokio::test]
#[ignore = "red at the base: no pull outlives its act, so the later act, due, asks again"]
async fn an_act_that_finds_a_pull_in_flight_does_not_wait_on_it() {
    let (storage, user, services, txid) = coin_at_900().await;
    let (base, shared) = stub(vec![slow_fork(&txid, Duration::from_millis(2_500))]).await;
    let steps = Steps(Arc::new(AtomicU64::new(clock().0)));
    let deadline = Duration::from_millis(1_200);
    let feed = pulled_at_use(&base, &storage, &steps, deadline).await;
    act(&storage, user, &services, Some(&feed)).await;

    // A pass's interval later, the pull begun above still in flight.
    steps.at(steps.now() + 60);
    let started = Instant::now();
    let answered = act(&storage, user, &services, Some(&feed)).await;
    let took = started.elapsed();
    println!("the later act took {took:?}");
    assert!(took < deadline / 2, "it did not wait: {took:?}");
    assert_eq!(answered.offered_satoshis(), 3_000);

    feed.status().await;
    assert_eq!(reads(&shared), ["0"], "one request for both acts");
    assert_eq!(
        feed_cursor(&storage).await.unwrap(),
        1,
        "the earlier pull landed"
    );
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
    let (storage, _user, services, txid) = coin_at_900().await;
    let (base, shared) = stub(vec![page_of(&[(1, fork_at_900(&txid))], false)]).await;
    let steps = Steps(Arc::new(AtomicU64::new(clock().0)));
    let deadline = Duration::from_millis(300);
    let puller = FeedPuller::open(&base, &storage, &steps, false)
        .await
        .with_interval(2);
    let feed = FeedAtUse::with_clock(puller, steps.clone()).with_deadline(deadline);

    // The store's one writer held past the bound, then let go.
    let held = crate::store::writer(&storage).await.unwrap();
    let release = async {
        tokio::time::sleep(Duration::from_millis(1_600)).await;
        drop(held);
    };
    let act = async {
        let started = Instant::now();
        feed.pull_if_due(&storage, &services, &opts()).await;
        started.elapsed()
    };
    let (took, ()) = tokio::join!(act, release);
    println!("the act's wait took {took:?}");
    assert!(took < deadline + MARGIN, "{took:?}");

    let status = feed.status().await;
    assert_eq!(status.state, "reconnecting", "{status:?}");
    let said = status.last_error.clone().unwrap_or_default();
    assert!(said.contains("bound"), "{said}");
    assert_eq!(read_status(&storage).await.unwrap().unwrap(), status);
    assert_eq!(feed_cursor(&storage).await.unwrap(), 0, "rolled back");
    assert_eq!(word(&storage, &txid).await.2, None);

    steps.at(steps.now() + 2);
    feed.pull_if_due(&storage, &services, &opts()).await;
    feed.status().await;
    assert_eq!(
        reads(&shared),
        ["0", "0"],
        "read again from the stored cursor"
    );
    assert_eq!(feed_cursor(&storage).await.unwrap(), 1);
    assert_eq!(word(&storage, &txid).await.2.as_deref(), Some("fork@900"));
}
