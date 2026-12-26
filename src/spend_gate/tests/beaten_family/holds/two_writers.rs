//! Two writers at one beaten payment's row and hold (#773): the daemon's
//! ticker, a spending command's round, the close step and the tracker's pass
//! are tasks of their own. Whatever one of them writes between another's read
//! and its write, the hold is afterwards open, or ended with the proof that
//! ended it still on the row and watched; never neither. Each order is made by
//! what the first writer asks of its services ([`FirstHeaders::meanwhile`]), on a store in a
//! file.

use std::sync::Arc;

use super::unread::{file_family, Left};
use super::{clock, empty_handed, open_holds, Family, BEATEN_AT};
use crate::spend_gate::tests::opts;
use crate::test_support::first_headers::{During, FirstHeaders};

/// A family whose payment is beaten and its hold open, its coins' columns
/// open, after one close step with the tip at `tip`.
async fn held_at(tip: u32) -> (tempfile::TempDir, Arc<Family>) {
    let (dir, family) = file_family().await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    family.close_in(&family.services(tip, false), 0).await;
    assert_eq!(family.left().await, Left::Open);
    (dir, Arc::new(family))
}

/// The close step, `minutes` from now, of a header service that has not seen
/// the change: the competitor two blocks deep.
fn ends_it(family: &Arc<Family>, minutes: i64) -> impl std::future::Future<Output = ()> + Send {
    let family = family.clone();
    async move {
        let deep = family.services(BEATEN_AT + 1, false);
        family.close_in(&deep, minutes).await;
        assert_eq!(family.left().await, Left::Watched, "the other ended it");
    }
}

/// The competitor's proof is on the row of the beaten payment.
async fn proof_kept(family: &Family) -> bool {
    let row = crate::tracker_host::beaten::read(&family.storage, &family.parent).await;
    row.unwrap().proof.is_some()
}

/// One step reads the block as replaced and finds the hold still open; before
/// it lets the proof go, another ends the hold on that proof. The write that
/// drops the proof opens the hold.
#[tokio::test]
async fn a_hold_ended_between_the_reopen_check_and_the_drop_is_opened_by_the_drop() {
    let (_dir, family) = held_at(BEATEN_AT).await;
    assert!(proof_kept(&family).await);
    let replaced = family.services(BEATEN_AT + 60, true);
    let services = FirstHeaders::meanwhile(replaced, During::Path, ends_it(&family, 1));
    family.close_in(&services, 1).await;
    assert!(services.other_ran());
    assert!(!proof_kept(&family).await, "the proof was let go");
    family.kept_while_the_competitor_is_out("ended").await;
}

/// One step judges the competitor deep enough; before it ends the hold,
/// another reads the block as replaced and lets the proof go. Nothing is
/// ended.
#[tokio::test]
async fn a_proof_dropped_between_the_judgment_and_the_end_ends_nothing() {
    let (_dir, family) = held_at(BEATEN_AT).await;
    // The ring of tips holds the block below, whose header the step reads
    // after it has judged and before it ends the hold.
    family
        .pass(&family.services(BEATEN_AT - 1, false), 2, 1)
        .await;
    assert!(proof_kept(&family).await);
    let other = family.clone();
    let drops_it = async move {
        let replaced = other.services(BEATEN_AT + 60, true);
        other.close_in(&replaced, 2).await;
        assert!(!proof_kept(&other).await, "the other let the proof go");
    };
    let deep = family.services(BEATEN_AT + 1, false);
    let services = FirstHeaders::meanwhile(deep, During::Header(BEATEN_AT - 1), drops_it);
    family.close_in(&services, 2).await;
    assert!(services.other_ran());
    family.kept_while_the_competitor_is_out("dropped").await;
}

/// One step finds no proof on the row and asks for one in vain; meanwhile
/// another finds it, keeps it and ends the hold on it. The first step's
/// "nothing found" does not write over it.
#[tokio::test]
async fn a_proof_kept_while_another_asked_in_vain_stays() {
    let (_dir, family) = file_family().await;
    family.beaten_by_the_library().await;
    family.forget_the_proof().await;
    family.open_the_columns().await;
    let family = Arc::new(family);
    let nothing = empty_handed(&family, BEATEN_AT + 1);
    let services = FirstHeaders::meanwhile(nothing, During::Path, ends_it(&family, 0));
    family.close_in(&services, 0).await;
    assert!(services.other_ran());
    watched_and_opened_when_replaced(&family).await;
}

/// The tracker's pass loads the payment's row, asks for its proof, and writes
/// the row back; meanwhile another keeps the competitor's proof on that row
/// and ends the hold on it. The pass's write leaves that proof.
#[tokio::test]
async fn a_proof_kept_while_the_trackers_pass_holds_the_row_stays() {
    let (_dir, family) = file_family().await;
    let short = family.services(BEATEN_AT, false);
    // The payment is tracked from a pass that saw it live.
    family.track(&short, 0).await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    let family = Arc::new(family);
    let deep = family.services(BEATEN_AT + 1, false);
    let services = FirstHeaders::meanwhile(deep, During::Path, ends_it(&family, 0));
    family.track(&services, 60 * 24).await;
    assert!(services.other_ran());
    watched_and_opened_when_replaced(&family).await;
}

/// The hold ended with its proof on the row and watched, so the coins are
/// offered; and a block replaced later opens it.
async fn watched_and_opened_when_replaced(family: &Family) {
    assert_eq!(family.left().await, Left::Watched);
    assert!(proof_kept(family).await);
    assert_eq!(open_holds(&family.storage).await, 0);
    family.offered_until_replaced().await;
}

impl Family {
    /// The tracker's pass alone, `minutes` from now.
    async fn track(&self, services: &dyn bsv_wallet_toolbox::WalletServices, minutes: i64) {
        let tick = opts(2, true).tick();
        crate::tracker_host::tick(&self.storage, services, &clock(minutes), &tick)
            .await
            .unwrap();
    }
}
