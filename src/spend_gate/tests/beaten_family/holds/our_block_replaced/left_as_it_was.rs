//! The same turn for a payment beaten before this version first opened the
//! store (ruling G, #819). Its hold keeps the road it had (`daemon`,
//! `upgrade`) and the coins it lists and no others, and an ended one is opened
//! again as that same row: never on the road `beaten`, never with what was
//! built on the payment. That is kept from the gate by the lineage rule while
//! the payment's row reads `conflicted`. On a store in a file.

use std::sync::Arc;

use super::super::beaten_before::{held_before_with, stored_of};
use super::super::edges::{hold_of, set_words};
use super::super::two_writers::proof_kept;
use super::super::{Family, BEATEN_AT};
use super::{find_it_replaced, ours_out, proven_while, By, Theirs, OURS_AT};
use crate::refusal_hold::Road;

const ROADS: [Road; 2] = [Road::Daemon, Road::Upgrade];

/// A hold's row and the coins it lists, as stored.
type Stored = (String, Vec<String>);

/// A hold of `road` whose payment was beaten before the first open, and the
/// row it is. The wallet library calls the payment and the one built on it
/// live again, a broadcaster took ours, and a pass tracks it.
async fn live_again(road: Road) -> (tempfile::TempDir, Arc<Family>, Stored) {
    let (dir, family, _) = held_before_with(road, false).await;
    let (storage, parent, child) = (&family.storage, &family.parent, &family.child);
    for txid in [parent, child] {
        set_words(&family, txid, "unproven", "unmined").await;
    }
    let spent = "UPDATE outputs SET spendable = 0, spent_by = \
                 (SELECT transaction_id FROM transactions WHERE txid = ?1) WHERE txid = ?2";
    for (by, coin) in [
        (parent, &family.coins[0].0),
        (parent, &family.coins[1].0),
        (child, parent),
        (child, &family.outside.0),
    ] {
        super::super::write(storage, spent, &[by, coin]).await;
    }
    let change = "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE txid = ?";
    super::super::write(storage, change, &[child]).await;
    let accepted = bsv_wallet_toolbox::BROADCAST_STATUS_ACCEPTED;
    let took = storage.record_broadcast_status(parent, "arcade", accepted);
    took.await.unwrap();
    family.track(&family.services(BEATEN_AT, false), 0).await;
    let was = stored_of(&family, parent).await;
    (dir, Arc::new(family), was)
}

/// A chain index names the competitor, whose proof is kept short of the depth.
fn names_it(family: &Arc<Family>) -> impl std::future::Future<Output = ()> + Send {
    let family = family.clone();
    async move {
        let short = family.services(BEATEN_AT, false);
        family.named_beaten(&short, &family.competitor).await;
    }
}

/// [`live_again`], then the competitor's proof kept, our payment proven and
/// the hold ended by our proof.
async fn ended_by_our_proof(road: Road) -> (tempfile::TempDir, Arc<Family>, Stored) {
    let (dir, family, was) = live_again(road).await;
    proven_while(&family, OURS_AT, names_it(&family)).await;
    let ended = (road.as_str().to_string(), Some("proof".to_string()));
    assert_eq!(hold_of(&family.storage, &family.parent).await, ended);
    (dir, family, was)
}

/// Our block replaced beside the kept proof opens the ended hold on the road
/// `beaten`, the family's coins listed with its own: what #819 is about.
#[tokio::test]
async fn an_ended_hold_of_a_payment_beaten_before_the_first_open_is_opened_on_the_road_beaten() {
    for road in ROADS {
        let (_dir, family, was) = ended_by_our_proof(road).await;
        let gone = ours_out(&family, Theirs::Stands);
        find_it_replaced(&family, &gone, By::Event).await;
        assert!(proof_kept(&family).await);
        let open = ("beaten".to_string(), None);
        assert_eq!(hold_of(&family.storage, &family.parent).await, open);
        let now = stored_of(&family, &family.parent).await;
        assert_eq!((was.1.len(), now.1.len()), (2, 4), "{road:?}: {now:?}");
    }
}
