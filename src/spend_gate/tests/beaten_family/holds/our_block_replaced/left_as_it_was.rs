//! The same turn for a payment beaten before this version first opened the
//! store (ruling G, #819). Its hold keeps the road it had (`daemon`,
//! `upgrade`) and the coins it lists and no others, and an ended one is opened
//! again as that same row: never on the road `beaten`, never with what was
//! built on the payment. That is kept from the gate by the lineage rule while
//! the payment's row reads `conflicted`. On a store in a file.

use std::sync::Arc;

use super::super::beaten_before::{held_before_with, replaced, stored_of};
use super::super::edges::{hold_of, set_words};
use super::super::two_writers::proof_kept;
use super::super::unread::Left;
use super::super::{clock, release_of, waits_until, write, Family, BEATEN_AT};
use super::{
    before_a_spend, find_it_replaced, ours_in, ours_out, proven_while, the_wait_is_over, By,
    Theirs, DAY, OURS_AT, TIP,
};
use crate::refusal_hold::release::{Refusal, Verdict};
use crate::refusal_hold::Road;
use crate::spend_gate::tests::opts;
use crate::test_support::first_headers::{During, FirstHeaders};
use bsv_wallet_toolbox::services::mock::MockWalletServices;

const ROADS: [Road; 2] = [Road::Daemon, Road::Upgrade];

/// A hold's row and the coins it lists, as stored.
type Stored = (String, Vec<String>);

/// A hold of `road` whose payment was beaten before the first open, and the
/// row it is. The wallet library calls the payment and the one built on it
/// live again, a broadcaster took ours, and a pass tracks it.
/// `and_child`, the payment built on it has a hold of its own.
async fn live_again(road: Road, and_child: bool) -> (tempfile::TempDir, Arc<Family>, Stored) {
    let (dir, family, _) = held_before_with(road, and_child).await;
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
        write(storage, spent, &[by, coin]).await;
    }
    let change = "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE txid = ?";
    write(storage, change, &[child]).await;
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

/// The hold is ended on `road`, `by` this, and still lists the coins it `was`
/// opened with alone.
async fn ended(family: &Family, (road, by): (Road, &str), was: &Stored, case: &str) {
    let end = (road.as_str().to_string(), Some(by.to_string()));
    let hold = hold_of(&family.storage, &family.parent).await;
    assert_eq!(hold, end, "{case}");
    let now = stored_of(family, &family.parent).await;
    assert_eq!(now.1, was.1, "{case}");
}

/// [`live_again`], then the competitor's proof kept, our payment proven and
/// the hold ended by our proof.
async fn ended_by_our_proof(
    road: Road,
    and_child: bool,
) -> (tempfile::TempDir, Arc<Family>, Stored) {
    let (dir, family, was) = live_again(road, and_child).await;
    proven_while(&family, OURS_AT, names_it(&family)).await;
    ended(&family, (road, "proof"), &was, "proven").await;
    (dir, family, was)
}

/// The hold is open as the row it `was`, column by column, and lists the coins
/// it did, field by field. The gate offers none of them, and not the change of
/// the payment built on ours, which no hold lists: the row's `conflicted` does.
async fn open_as_it(was: &Stored, family: &Family, services: &MockWalletServices, case: &str) {
    assert_eq!(stored_of(family, &family.parent).await, *was, "{case}");
    assert_eq!(was.1.len(), 2, "{case}");
    let family_coins = [&family.parent, &family.outside.0];
    let listed = |txid: &String| was.1.iter().any(|coin| coin.contains(txid));
    assert!(!family_coins.into_iter().any(listed), "{case}");
    let read = family.word_and_offered(services).await;
    assert_eq!(read, ("conflicted".into(), vec![]), "{case}");
}

/// [`ended_by_our_proof`], our block then replaced beside the kept proof: the
/// hold is open as it was, and waits.
async fn opened_again(road: Road, and_child: bool) -> (tempfile::TempDir, Arc<Family>, Stored) {
    let (dir, family, was) = ended_by_our_proof(road, and_child).await;
    let gone = ours_out(&family, Theirs::Stands);
    find_it_replaced(&family, &gone, By::Guard).await;
    open_as_it(&was, &family, &gone, "opened again").await;
    assert!(waits_until(&family).await.is_some());
    (dir, family, was)
}

/// The write by which the row leaves `mined` opens the hold again as it was,
/// whoever finds our block replaced and whatever ended the hold. The line it
/// logs names the road the hold is on.
#[tokio::test]
async fn an_ended_hold_of_a_payment_beaten_before_the_first_open_is_opened_again_as_it_was() {
    for road in ROADS {
        for (by, ends) in [
            (By::Event, &["proof"][..]),
            (By::Pass, &["proof"]),
            (By::Guard, &["proof", "competitor", "operator"]),
        ] {
            for &end in ends {
                let case = format!("{road:?}, {by:?}, {end}");
                let (_dir, family, was) = ended_by_our_proof(road, false).await;
                let change = family.change_of_the_child().await;
                let mined = family.word_and_offered(&ours_in(&family, TIP, 0)).await;
                assert_eq!(mined, ("mined".into(), vec![change]), "{case}");
                let sql = "UPDATE refusal_holds SET ended_by = ?1 WHERE txid = ?2";
                write(&family.storage, sql, &[end, &family.parent]).await;

                let (markers, _guard) = crate::test_support::Markers::capture();
                let gone = ours_out(&family, Theirs::Stands);
                find_it_replaced(&family, &gone, by).await;
                open_as_it(&was, &family, &gone, &case).await;
                assert!(proof_kept(&family).await, "{case}");
                let lines = markers.named("refusal_held");
                assert_eq!(lines.len(), 1, "{case}");
                for field in ["road", "was_road"] {
                    assert_eq!(lines[0].fields[field], road.as_str(), "{case}");
                }
                assert_eq!(lines[0].fields["was_ended_by"], end, "{case}");
            }
        }
    }
}

/// What the lineage rule does not keep: where the payment built on ours is
/// `failed` and a road opened the coin of ours it spent, that coin is offered,
/// as beside an open hold of this kind (ruling G). The hold's own coins are
/// not, whatever their columns read.
#[tokio::test]
async fn the_coin_a_failed_child_spent_is_left_as_the_ruling_leaves_it() {
    for road in ROADS {
        let (_dir, family, was) = opened_again(road, false).await;
        set_words(&family, &family.child, "failed", "invalid").await;
        family.open_the_columns().await;
        let gone = ours_out(&family, Theirs::Stands);
        let read = family.word_and_offered(&gone).await;
        assert_eq!(read, ("conflicted".into(), vec![family.outside.1]));
        assert_eq!(stored_of(&family, &family.parent).await, was, "{road:?}");
    }
}

/// The competitor's proof is the first the row keeps, and is kept after our
/// own ended the hold: that write opens it as it was too.
#[tokio::test]
async fn a_first_proof_kept_after_our_own_ended_the_hold_opens_it_as_it_was() {
    for road in ROADS {
        let (_dir, family, was) = live_again(road, false).await;
        family.forget_the_proof().await;
        let (other, row) = (family.clone(), was.clone());
        let proves_it = async move {
            let proven = ours_in(&other, OURS_AT, 0);
            other.track(&proven, DAY).await;
            set_words(&other, &other.parent, "completed", "completed").await;
            other.close_in(&proven, DAY).await;
            ended(&other, (road, "proof"), &row, "meanwhile").await;
            assert!(!proof_kept(&other).await);
        };
        let behind = family.services(BEATEN_AT, false);
        let services = FirstHeaders::meanwhile(behind, During::Path, proves_it);
        family.named_beaten(&services, &family.competitor).await;
        assert!(services.other_ran());
        assert!(proof_kept(&family).await, "{road:?}");
        let behind = family.services(BEATEN_AT, false);
        open_as_it(&was, &family, &behind, &format!("{road:?}")).await;
    }
}

/// The competitor at the depth ends it, by a served pass's close step or by
/// the round before a spend, once the wait is over and not before. That block
/// replaced afterwards opens it again as it was: it is watched like any other.
#[tokio::test]
async fn the_competitor_at_the_depth_ends_it_and_its_block_replaced_opens_it_again() {
    for road in ROADS {
        for by_a_spend in [true, false] {
            let case = format!("{road:?}, by a spend {by_a_spend}");
            let (_dir, family, was) = opened_again(road, false).await;
            let short = family.services(BEATEN_AT, false);
            let deep = ours_out(&family, Theirs::Stands);
            let look = async |services: &MockWalletServices| {
                if by_a_spend {
                    before_a_spend(&family, services).await;
                } else {
                    family.close_in(services, DAY + 2).await;
                }
            };
            look(&deep).await;
            open_as_it(&was, &family, &deep, &format!("{case}, it waits")).await;
            the_wait_is_over(&family).await;
            look(&short).await;
            open_as_it(&was, &family, &short, &format!("{case}, short")).await;
            look(&deep).await;
            ended(&family, (road, "competitor"), &was, &case).await;
            assert_eq!(family.left().await, Left::Watched, "{case}");

            look(&replaced(&family, true)).await;
            open_as_it(&was, &family, &deep, &format!("{case}, replaced")).await;
        }
    }
}

/// The competitor's block is replaced too: one look lets its proof go. Where
/// the wallet library still says our payment is completed, the hold ends by
/// that in the same step; where it does not, the hold stays open as it was
/// until our payment is proven again.
#[tokio::test]
async fn the_competitors_proof_let_go_leaves_it_to_our_own() {
    for road in ROADS {
        for library in ["completed", "unproven"] {
            let case = format!("{road:?}, {library}");
            let (_dir, family, was) = opened_again(road, false).await;
            let request = if library == "completed" {
                library
            } else {
                "unmined"
            };
            set_words(&family, &family.parent, library, request).await;
            the_wait_is_over(&family).await;
            before_a_spend(&family, &replaced(&family, true)).await;
            assert!(!proof_kept(&family).await, "{case}");
            if library == "unproven" {
                assert_eq!(stored_of(&family, &family.parent).await, was, "{case}");
                let back = ours_in(&family, TIP, 5);
                family.track(&back, 2 * DAY).await;
                family.close_in(&back, 2 * DAY).await;
            }
            ended(&family, (road, "proof"), &was, &case).await;
        }
    }
}

/// Our block is back while the competitor's proof is kept: the row reads
/// `mined` and the hold ends by our proof, with no look at the other.
#[tokio::test]
async fn our_payment_proven_again_ends_it() {
    for road in ROADS {
        let (_dir, family, was) = opened_again(road, false).await;
        let (back, at) = (ours_in(&family, TIP, 0), clock(2 * DAY));
        let (storage, tick) = (&family.storage, opts(2, true).tick());
        let guard = crate::tracker_host::spend_guard(storage, &back, &at, &tick, &family.parent);
        guard.await.unwrap().unwrap();
        assert_eq!(family.word().await, "mined", "{road:?}");
        assert!(proof_kept(&family).await, "{road:?}");
        family.close_in(&back, 2 * DAY).await;
        ended(&family, (road, "proof"), &was, "proven again").await;
    }
}

/// `release-held --execute`: refused `below_depth` while the proof is kept
/// short of the depth, in the wait and after it; the operator's to do once the
/// payment is recorded beaten and an ask for the competitor found nothing.
#[tokio::test]
async fn release_held_ends_it_only_when_no_proof_stands() {
    for road in ROADS {
        let (_dir, family, was) = opened_again(road, false).await;
        let short = family.services(BEATEN_AT, false);
        let now = chrono::Utc::now().timestamp();
        let below = Verdict::Refused(Refusal::BelowDepth(family.parent.clone()));
        for wait in [true, false] {
            if !wait {
                the_wait_is_over(&family).await;
            }
            let said = release_of(&family, &family.parent, &short, now).await;
            assert_eq!(said, below, "{road:?}, in the wait {wait}");
            open_as_it(&was, &family, &short, &format!("{road:?}")).await;
        }
        set_words(&family, &family.parent, "failed", "doubleSpend").await;
        family.forget_the_proof().await;
        let nothing = replaced(&family, true);
        let said = release_of(&family, &family.parent, &nothing, now).await;
        assert!(matches!(said, Verdict::Released(_)), "{road:?}: {said:?}");
        ended(&family, (road, "operator"), &was, "released").await;
    }
}

/// The payment built on ours was refused and has a hold of its own (#818).
/// Both then fail under the competitor: at the depth it ends the two, and its
/// block replaced opens the two again, each as it was.
#[tokio::test]
async fn the_hold_of_a_payment_built_on_it_ends_and_opens_with_it() {
    for road in ROADS {
        let (_dir, family, was) = opened_again(road, true).await;
        let childs = stored_of(&family, &family.child).await;
        set_words(&family, &family.parent, "failed", "doubleSpend").await;
        set_words(&family, &family.child, "failed", "invalid").await;
        the_wait_is_over(&family).await;
        for minutes in [2, 3] {
            let deep = ours_out(&family, Theirs::Stands);
            family.close_in(&deep, DAY + minutes).await;
        }
        ended(&family, (road, "competitor"), &was, "at the depth").await;
        let by = hold_of(&family.storage, &family.child).await.1;
        assert_eq!(by.as_deref(), Some("competitor"), "{road:?}");

        family.close_in(&replaced(&family, true), DAY + 4).await;
        for (payment, row) in [(&family.parent, &was), (&family.child, &childs)] {
            assert_eq!(stored_of(&family, payment).await, *row, "{road:?}");
        }
    }
}
