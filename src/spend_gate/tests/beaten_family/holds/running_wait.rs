//! The wait a replaced block starts on a beaten payment's hold (#799): ten
//! minutes in which the proof kept is not looked at, so that a header service
//! behind the others does not end the hold on the old block. A wait that is
//! running is not started again, by a chain event or by a pass, or its end
//! would never come; one that has passed, and that of a hold opened again,
//! is. Each read is of the stored verdict, on a store in a file.

use super::two_writers::proof_kept;
use super::{beaten, let_go, open_holds, waits_until, Family, Shape, BEATEN_AT};
use crate::store::refusal_hold::beaten::{open_again_on, Replaced};
use crate::test_support::first_headers::FirstHeaders;

/// The store is told at `now` that every block from the competitor's up was
/// replaced, as a chain event and a pass tell it; the payments whose hold that
/// opened again.
pub(super) async fn replaced_at(family: &Family, now: i64) -> Vec<String> {
    let mut tx = family.storage.write_tx().await.unwrap();
    let gone = Replaced::From(BEATEN_AT);
    let opened = open_again_on(&mut tx, &gone, now, now + 600).await;
    tx.commit().await.unwrap();
    opened.unwrap()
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

/// A wait that has passed is started again by the next replaced block, the
/// hold still open. And a hold a competitor ended is opened again with a wait
/// of its own, whatever time its verdict kept.
#[tokio::test]
async fn a_wait_that_has_passed_and_a_hold_opened_again_wait_anew() {
    let (family, t0) = opened_again().await;
    assert_eq!(replaced_at(&family, t0 + 600).await, Vec::<String>::new());
    assert_eq!(waits_until(&family).await, Some(t0 + 1200), "it had passed");

    // A header service still on the old block ends the hold once that wait is
    // over; the verdict is then given a time yet to come.
    family
        .close_in(&family.services(BEATEN_AT + 1, false), 21)
        .await;
    assert_eq!(open_holds(&family.storage).await, 0);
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
}
