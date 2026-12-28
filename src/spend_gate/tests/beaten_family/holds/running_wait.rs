//! The wait a replaced block starts on a beaten payment's hold (#799): ten
//! minutes in which the proof kept is not looked at, so that a header service
//! behind the others does not end the hold on the old block. Between any two
//! waits there is a look. A replaced block starts a wait on an open hold only
//! where none is stored: one that is running keeps its end, and one that has
//! passed is the judge's to end, whose look at the proof clears it. So a walk
//! that stays stopped, or events without end, put the look off by one wait at
//! most. A hold opened again waits anew. Each read is of the stored verdict,
//! on a store in a file.

use super::our_block_replaced::the_wait_is_over;
use super::two_writers::proof_kept;
use super::{beaten, block_replaced, empty_handed, let_go, open_holds, waits_until};
use super::{Family, Shape, BEATEN_AT};
use crate::chain_feed::tests::{page_of, stub};
use crate::chain_feed::FeedPuller;
use crate::store::refusal_hold::beaten::{open_again_on, Replaced};
use crate::test_support::first_headers::{asked_at, FirstHeaders};
use crate::tracker_host::tests::{header_with_hash, FixedClock};

/// The store is told at `now` that every block from the competitor's up was
/// replaced, as a chain event and a pass tell it; the payments whose hold that
/// opened again.
pub(super) async fn replaced_at(family: &Family, now: i64) -> Vec<String> {
    let mut tx = family.storage.write_tx().await.unwrap();
    let gone = Replaced::From(BEATEN_AT);
    let opened = open_again_on(&mut tx, &gone, now, now + 600).await;
    tx.commit().await.unwrap();
    let opened = opened.unwrap().into_iter();
    opened.map(|held| held.payment).collect()
}

/// A family whose hold a competitor ended and a replaced block opened again
/// at the time answered: it waits ten minutes from then.
async fn opened_again() -> (Family, i64) {
    let (family, _) = let_go(Shape::Ours).await;
    let t0 = chrono::Utc::now().timestamp();
    let opened = replaced_at(&family, t0).await;
    assert_eq!(opened, std::slice::from_ref(&family.parent));
    assert_eq!(waits_until(&family).await, Some(t0 + 600));
    (family, t0)
}

/// The hold is open and waits ten minutes. A hundred times more, a minute
/// apart, each between two close steps, the store is told of a replaced block:
/// the wait ends when it did, and the close step that comes at its end looks at
/// the proof, whose block is gone, and lets it go.
#[tokio::test]
async fn a_hundred_replaced_blocks_in_a_wait_leave_its_end_and_the_proof_is_looked_at_then() {
    let (family, t0) = opened_again().await;
    let replaced = family.services(BEATEN_AT + 60, true);
    for minute in 1..=100 {
        let told = replaced_at(&family, t0 + minute * 60 - 30).await;
        assert_eq!(told, Vec::<String>::new(), "minute {minute}: it was open");
        if minute <= 10 {
            let wait = waits_until(&family).await;
            assert_eq!(wait, Some(t0 + 600), "minute {minute}");
        }
        family.close_in(&replaced, minute).await;
        assert_eq!(proof_kept(&family).await, minute < 10, "minute {minute}");
        assert_eq!(open_holds(&family.storage).await, 1, "minute {minute}");
    }
}

/// A wait that has passed and was not looked at yet is not started again by
/// the next replaced block: the judge is next. Its look, of a header service
/// still on the old block one block deep, keeps the proof and the hold and
/// clears the wait, and only then does a replaced block start another. The
/// look that ends the hold at the depth clears that one. And a hold a
/// competitor ended is opened again with a wait of its own, whatever time its
/// verdict kept.
#[tokio::test]
async fn a_wait_that_has_passed_is_the_judges_to_clear_and_a_hold_opened_again_waits_anew() {
    let (family, t0) = opened_again().await;
    assert_eq!(replaced_at(&family, t0 + 600).await, Vec::<String>::new());
    assert_eq!(waits_until(&family).await, Some(t0 + 600), "it stays");

    let behind = family.services(BEATEN_AT, false);
    family.close_in(&behind, 11).await;
    assert_eq!(asked_at(&behind, BEATEN_AT), 1, "the judge looked");
    assert_eq!(waits_until(&family).await, None, "and cleared the wait");
    assert!(proof_kept(&family).await);
    assert_eq!(open_holds(&family.storage).await, 1);
    assert_eq!(replaced_at(&family, t0 + 720).await, Vec::<String>::new());
    assert_eq!(
        waits_until(&family).await,
        Some(t0 + 1320),
        "none was stored"
    );

    family
        .close_in(&family.services(BEATEN_AT + 1, false), 23)
        .await;
    assert_eq!(open_holds(&family.storage).await, 0);
    assert_eq!(waits_until(&family).await, None, "the look that ended it");
    let sql = "UPDATE tracker_states SET verdict = json_set(verdict, '$.nextAt', ?) WHERE txid = ?";
    let later = sqlx::query(sql).bind(t0 + 9000).bind(&family.parent);
    bsv_wallet_toolbox::WriteOne::write_on(later, &family.storage)
        .await
        .unwrap();
    let opened = replaced_at(&family, t0 + 1500).await;
    assert_eq!(opened, std::slice::from_ref(&family.parent));
    assert_eq!(waits_until(&family).await, Some(t0 + 2100), "opened again");
}

/// The pass itself: the ring of tips holds the block under the competitor's,
/// whose header is not answered, so the walk stops there and every pass finds
/// the competitor's block replaced again. The first opens the hold and starts
/// the wait; those after it, a minute apart, leave the wait as it is.
#[tokio::test]
async fn a_pass_whose_walk_stops_leaves_a_running_wait() {
    let family = beaten(Shape::Ours).await;
    for tip in [BEATEN_AT - 1, BEATEN_AT, BEATEN_AT + 1] {
        family.pass(&family.services(tip, false), 2, 0).await;
    }
    assert_eq!(open_holds(&family.storage).await, 0);
    let unread = std::iter::repeat_n(None, 10_000);
    let replaced = family.services(BEATEN_AT + 60, true);
    let stalled = FirstHeaders::new(replaced, BEATEN_AT - 1, unread);
    family.pass(&stalled, 2, 1).await;
    assert_eq!(open_holds(&family.storage).await, 1);
    let wait = waits_until(&family).await;
    assert!(wait.is_some(), "the pass started a wait");
    for minute in 2..=10 {
        family.pass(&stalled, 2, minute).await;
        assert_eq!(waits_until(&family).await, wait, "minute {minute}");
        assert!(proof_kept(&family).await, "minute {minute}");
    }
    // The pass that finds the wait ended does not start another ahead of its
    // own close step: the proof, whose block is gone, is looked at and let go.
    family.pass(&stalled, 2, 11).await;
    assert!(!proof_kept(&family).await, "looked at when the wait ended");
    assert_eq!(open_holds(&family.storage).await, 1);
}

/// A family whose payment is beaten, its hold open and the competitor's proof
/// kept one block deep, after a pass at each of two tips: no wait is stored.
async fn held_one_deep() -> Family {
    let family = beaten(Shape::Ours).await;
    for tip in [BEATEN_AT - 1, BEATEN_AT] {
        family.pass(&family.services(tip, false), 2, 0).await;
    }
    assert_eq!(open_holds(&family.storage).await, 1);
    assert!(proof_kept(&family).await);
    assert_eq!(waits_until(&family).await, None);
    family
}

/// An hour of served passes a minute apart, each made by `pass` at its clock
/// and answering how many times the header at the competitor's height was
/// asked for so far: the judge's look at the kept proof is the one ask for it.
/// A pass that looks leaves no wait stored, the others one; the proof and the
/// hold are kept throughout. Answers the minutes of the looks.
async fn looks_in_an_hour<F: AsyncFnMut(FixedClock) -> usize>(
    family: &Family,
    mut pass: F,
) -> Vec<u64> {
    let t0 = chrono::Utc::now().timestamp().cast_unsigned();
    let (mut looks, mut asked) = (Vec::new(), 0);
    for minute in 1..=60 {
        let now = pass(FixedClock(t0 + minute * 60)).await;
        let looked = now > asked;
        if looked {
            looks.push(minute);
        }
        assert_eq!(now - asked, usize::from(looked), "minute {minute}");
        asked = now;
        let waits = waits_until(family).await.is_some();
        assert_eq!(waits, !looked, "minute {minute}");
        assert!(proof_kept(family).await, "minute {minute}");
        assert_eq!(open_holds(&family.storage).await, 1, "minute {minute}");
    }
    looks
}

/// The walk stays stopped for an hour: the tip is another block at the
/// competitor's height that carries it all the same, and the header under it
/// is not answered, so every pass finds that block replaced again. The first
/// starts the wait; the pass at its end looks at the proof and the next starts
/// another: five looks in the hour, eleven minutes apart.
#[tokio::test]
async fn a_walk_stopped_for_an_hour_puts_no_look_off_by_more_than_one_wait() {
    let family = held_one_deep().await;
    let services = family.services(BEATEN_AT, false);
    let other = header_with_hash(BEATEN_AT, &family.competitor, 1);
    services.set_header_for_height(other.clone());
    services.set_tip_header(other);
    let unread = std::iter::repeat_n(None, 10_000);
    let stalled = FirstHeaders::new(services, BEATEN_AT - 1, unread);
    let pass = async |clock| {
        let tick = crate::spend_gate::tests::opts(2, true).tick();
        family.timed_with(&stalled, &tick, &clock, None).await;
        stalled.asked_at(BEATEN_AT)
    };
    let looks = looks_in_an_hour(&family, pass).await;
    assert_eq!(looks, [11, 22, 33, 44, 55]);
}

/// The feed's page tells every pass for an hour that the competitor's block
/// was replaced, and the header service has not seen it: the same five looks,
/// each of a pass whose pull came before its close step.
#[tokio::test]
async fn an_event_at_every_pass_for_an_hour_puts_no_look_off_by_more_than_one_wait() {
    let family = held_one_deep().await;
    let event = block_replaced(&family);
    let pages = (1..=60).map(|cursor| page_of(&[(cursor, event.clone())], false));
    let (base, _stub) = stub(pages.collect()).await;
    let mut feed = FeedPuller::open(&base, &family.storage, &FixedClock(0), true).await;
    let behind = family.services(BEATEN_AT, false);
    let pass = async |clock| {
        let tick = crate::spend_gate::tests::opts(2, true).tick();
        let feed = Some(&mut feed);
        family.timed_with(&behind, &tick, &clock, feed).await;
        asked_at(&behind, BEATEN_AT)
    };
    let looks = looks_in_an_hour(&family, pass).await;
    assert_eq!(looks, [11, 22, 33, 44, 55]);
    let cursor = crate::tracker_host::feed_cursor(&family.storage).await;
    assert_eq!(cursor.unwrap(), 60, "every event was delivered");
}

/// A hold whose row keeps no proof is none of a replaced block's: no wait is
/// started on it. With none stored the judge asks for the competitor at once,
/// and the wait it then stores is its own, as before.
#[tokio::test]
async fn a_hold_with_no_proof_kept_and_no_wait_is_as_before() {
    let family = beaten(Shape::Ours).await;
    family.forget_the_proof().await;
    let nothing = empty_handed(&family, BEATEN_AT + 60);
    family.close_in(&nothing, 0).await;
    assert_eq!(open_holds(&family.storage).await, 1);
    the_wait_is_over(&family).await;
    let now = chrono::Utc::now().timestamp();
    assert_eq!(replaced_at(&family, now).await, Vec::<String>::new());
    assert_eq!(waits_until(&family).await, None, "no proof, no wait");
    family.close_in(&nothing, 1).await;
    assert_eq!(nothing.call_count("get_merkle_path"), 2, "asked at once");
    assert!(waits_until(&family).await.is_some(), "the judge's own");
    assert!(!proof_kept(&family).await);
    assert_eq!(open_holds(&family.storage).await, 1);
}
