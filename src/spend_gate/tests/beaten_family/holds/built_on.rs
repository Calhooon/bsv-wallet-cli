//! A refused payment C built on a payment P of ours, with a hold of its own
//! and a coin X of ours from outside P's family (#818). The competitor that
//! beat P ends C's hold too; its block replaced, C can be mined again.

use super::beaten_before::{held_before_with, replaced, By};
use super::edges::hold_of;
use super::BEATEN_AT;
use crate::refusal_hold::Road;

/// What stands today, to be turned round: P beaten before the first open, both holds ended at the
/// depth, the block replaced.
#[tokio::test]
async fn a_replaced_block_leaves_the_childs_hold_ended_and_x_is_offered() {
    for road in [Road::Daemon, Road::Upgrade] {
        for by in [By::Event, By::Pass, By::Spend] {
            let (_dir, family, _) = held_before_with(road, true).await;
            let deep = family.services(BEATEN_AT + 1, false);
            family.pass(&deep, 2, 0).await;
            family.pass(&deep, 2, 1).await;
            let ended = Some("competitor".to_string());
            assert_eq!(hold_of(&family.storage, &family.parent).await.1, ended);
            assert_eq!(hold_of(&family.storage, &family.child).await.1, ended);
            assert_eq!(family.offered_at(&deep, 2).await, family.owed());
            by.finds(&family, &replaced(&family, true)).await;
            assert_eq!(hold_of(&family.storage, &family.parent).await.1, None);
            assert_eq!(hold_of(&family.storage, &family.child).await.1, ended);
            assert_eq!(family.offered_at(&deep, 2).await, [family.outside.1]);
        }
    }
}
