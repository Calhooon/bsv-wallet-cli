//! A hold a competitor's proof ended, and a close step that could not read
//! what it watches (#773). On a store in a file, opened as `serve` and
//! `daemon` open it. A refused payment built on the beaten one still has its
//! own hold, so the step's breach check judges the beaten one too, after the
//! watch: whatever the watch could not read, the ended hold is afterwards
//! open again or still watched, never neither.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices, WalletStorageWriter};

use super::{first_open, open_holds, storage_for, Family, Shape, BEATEN_AT};
use crate::spend_gate::tests::opts;
use crate::store::refusal_hold::beaten::watched;
use crate::test_support::first_headers::FirstHeaders;
use crate::tracker_host::tests::header_with_hash;

/// What an ended hold of the beaten payment is left as.
#[derive(Debug, PartialEq, Eq)]
enum Left {
    /// Open again: the coins it lists are kept.
    Open,
    /// Ended, its competitor's block looked at again at the next step.
    Watched,
    /// Ended, and looked at no more.
    Neither,
}

/// A family on a store in a file (kept by the directory), its payment beaten
/// and its hold ended by the competitor two blocks deep in a spending
/// command's round, which leaves the hold of its refused child open.
async fn ended_by_a_spend() -> (tempfile::TempDir, Family) {
    let identity = "02".to_string() + &"ab".repeat(32);
    let (dir, db) = crate::test_support::temp_db();
    {
        // `init`'s step: the schema, then the file closed.
        let made = StorageSqlx::open(&db).await.unwrap();
        made.migrate("close-order", &identity).await.unwrap();
    }
    let (storage, _monitor) = crate::store::open_shared(&db, &identity, Default::default())
        .await
        .unwrap();
    let (user, _) = storage.find_or_insert_user(&identity).await.unwrap();
    let basket = storage.find_or_create_default_basket(user.user_id).await;
    let at = (user.user_id, basket.unwrap().basket_id);
    let family = Family::beside(&storage, at, Shape::Ours, (0xa1, 0), BEATEN_AT).await;
    crate::test_support::holds::hold_open(&storage, &family.child).await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;

    let deep = family.services(BEATEN_AT + 1, false);
    crate::spend_gate::heal_before_spend(&storage, &deep, &opts(2, true).tick()).await;
    assert_eq!(family.left().await, Left::Watched);
    assert_eq!(open_holds(&storage).await, 1, "the child's own hold");
    assert_eq!(family.offered_at(&deep, 2).await, vec![family.other()]);
    (dir, family)
}

impl Family {
    /// The payment's input the competitor did not take: a coin its hold alone
    /// keeps.
    fn other(&self) -> i64 {
        self.ours.as_ref().unwrap().1
    }

    /// What the hold of the beaten payment is left as.
    async fn left(&self) -> Left {
        let pool = self.storage.pool();
        if crate::refusal_hold::is_held(pool, &self.parent)
            .await
            .unwrap()
        {
            Left::Open
        } else if watched(pool).await.unwrap().contains(&self.parent) {
            Left::Watched
        } else {
            Left::Neither
        }
    }

    /// The holds' close step, `minutes` from now.
    async fn close_with(&self, services: &dyn WalletServices, minutes: i64) {
        let now = chrono::Utc::now().timestamp() + minutes * 60;
        let tick = opts(2, true).tick();
        crate::refusal_hold::close_ended(&self.storage, services, &tick, now)
            .await
            .unwrap();
    }

    /// The hold is open and the gate, by whatever services it reads, offers
    /// nothing of the family; and so it stays while the competitor is in no block.
    async fn kept_while_the_competitor_is_out(&self, case: &str) {
        let stale = self.services(BEATEN_AT + 1, false);
        let after = (self.left().await, self.offered_at(&stale, 2).await);
        assert_eq!(after, (Left::Open, vec![]), "{case}");
        let gone = self.services_with(
            BEATEN_AT + 60,
            true,
            crate::tracker_host::tests::proof_answer(None),
        );
        for minutes in [1, 11, 40] {
            for services in [&stale, &gone] {
                let offered = self.offered_at(services, 2).await;
                assert_eq!(offered, Vec::<i64>::new(), "{case}, minute {minutes}");
            }
            self.close_with(&gone, minutes).await;
            assert_eq!(self.left().await, Left::Open, "{case}, minute {minutes}");
        }
    }

    /// [`Family::services`] whose first reads of the header at the
    /// competitor's height answer `first`: `None` nothing, a root its header.
    fn first_reading(&self, services: MockWalletServices, first: &[Option<&str>]) -> FirstHeaders {
        let first = first
            .iter()
            .map(|root| root.map(|root| header_with_hash(BEATEN_AT, root, 0)));
        FirstHeaders::new(services, BEATEN_AT, first.collect::<Vec<_>>())
    }
}

/// The order of #773: in one step the watch cannot read the header, and the
/// breach check then reads the competitor's block as replaced.
#[tokio::test]
async fn a_header_unread_by_the_watch_and_a_replaced_block_in_one_step_open_the_hold() {
    let (_dir, family) = ended_by_a_spend().await;
    let services = family.first_reading(family.services(BEATEN_AT + 60, true), &[None]);
    family.close_with(&services, 0).await;
    assert!(services.all_read());
    family
        .kept_while_the_competitor_is_out("header unread")
        .await;
}

/// The same with no answer for the tip through the whole step, the header at
/// the height read as another block's: by the close step, and by the served
/// pass around it.
#[tokio::test]
async fn a_tip_unread_and_a_replaced_block_in_one_step_open_the_hold() {
    for served in [false, true] {
        let (_dir, family) = ended_by_a_spend().await;
        let services = family.services(BEATEN_AT + 60, true);
        services.set_tip_unavailable();
        if served {
            family.pass(&services, 2, 0).await;
        } else {
            family.close_with(&services, 0).await;
        }
        let case = format!("tip unread, served pass {served}");
        family.kept_while_the_competitor_is_out(&case).await;
    }
}

/// The block is replaced between the watch, which read it standing, and the
/// breach check of the same step.
#[tokio::test]
async fn a_block_replaced_between_the_watch_and_the_breach_check_opens_the_hold() {
    let (_dir, family) = ended_by_a_spend().await;
    let standing = Some(family.competitor.as_str());
    let services = family.first_reading(family.services(BEATEN_AT + 60, true), &[standing]);
    family.close_with(&services, 0).await;
    assert!(services.all_read());
    family
        .kept_while_the_competitor_is_out("replaced mid-step")
        .await;
}

/// The header unread and the block not replaced: nothing is concluded. The
/// hold stays ended and watched, and a block replaced later opens it.
#[tokio::test]
async fn a_header_unread_and_a_standing_block_leave_the_hold_watched() {
    let (_dir, family) = ended_by_a_spend().await;
    let services = family.first_reading(family.services(BEATEN_AT + 1, false), &[None]);
    family.close_with(&services, 0).await;
    assert!(services.all_read());
    assert_eq!(family.left().await, Left::Watched);
    assert_eq!(open_holds(&family.storage).await, 0, "the child's ended");
    let deep = family.services(BEATEN_AT + 1, false);
    assert_eq!(family.offered_at(&deep, 2).await, family.owed());

    let replaced = family.services(BEATEN_AT + 60, true);
    family.close_with(&replaced, 1).await;
    family
        .kept_while_the_competitor_is_out("replaced later")
        .await;
}

/// The block replaced and the header read: the watch opens the hold.
#[tokio::test]
async fn a_replaced_block_the_watch_reads_opens_the_hold() {
    let (_dir, family) = ended_by_a_spend().await;
    let replaced = family.services(BEATEN_AT + 60, true);
    family.close_with(&replaced, 0).await;
    family.kept_while_the_competitor_is_out("header read").await;
}

/// Nothing of the header read in one step, by the watch or the breach check,
/// and the block replaced in the next: watched after the first, open after
/// the second.
#[tokio::test]
async fn a_header_unread_in_one_step_and_a_block_replaced_in_the_next_open_the_hold() {
    let (_dir, family) = ended_by_a_spend().await;
    let unread = family.first_reading(family.services(BEATEN_AT + 1, false), &[None, None]);
    family.close_with(&unread, 0).await;
    assert!(unread.all_read());
    assert_eq!(family.left().await, Left::Watched);
    assert_eq!(open_holds(&family.storage).await, 1, "the child's stands");

    family
        .pass(&family.services(BEATEN_AT + 60, true), 2, 1)
        .await;
    family.kept_while_the_competitor_is_out("next step").await;
}

/// A payment beaten before this version first opened the store is left as it
/// is: a refused child's hold has the judge read its competitor's block as
/// replaced, and that opens no hold of a payment that never had one.
#[tokio::test]
async fn a_replaced_block_opens_no_hold_of_a_payment_beaten_before_the_first_open() {
    let identity = "02".to_string() + &"ab".repeat(32);
    let (storage, user, basket) = storage_for(&identity).await;
    let family = Family::beside(&storage, (user, basket), Shape::Ours, (0xa1, 0), BEATEN_AT).await;
    crate::test_support::holds::hold_open(&storage, &family.child).await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    first_open(&storage).await;
    let short = family.services(BEATEN_AT, false);
    family.close_with(&short, 0).await;
    let kept = crate::tracker_host::beaten::read(&storage, &family.parent).await;
    assert!(kept.unwrap().proof.is_some(), "the judge kept the proof");

    let replaced = family.services(BEATEN_AT + 60, true);
    family.close_with(&replaced, 1).await;
    assert_eq!(family.left().await, Left::Neither, "no hold of it is made");
    assert_eq!(open_holds(&storage).await, 1, "the child's own hold");
    assert_eq!(family.offered_at(&replaced, 2).await, vec![family.other()]);
}
