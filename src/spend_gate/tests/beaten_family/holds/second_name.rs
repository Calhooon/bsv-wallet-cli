//! A second competitor named for a payment another transaction beat (#785):
//! the payment is live, its hold open, and a live payment built on it has
//! unspent change, which no hold lists and the lineage rule keeps by the
//! beaten payment's word alone. A header or a tip that could not be read says
//! nothing of the proof kept, so the word is `conflicted` beside it. On a store
//! in a file.

use super::two_writers::{finds_it_beaten, proof_kept, tracked_live};
use super::unread::Left;
use super::{Family, BEATEN_AT};
use crate::store::refusal_hold::beaten::{open_again_on, Replaced};
use crate::test_support::first_headers::FirstHeaders;
use crate::test_support::{p2pkh, raw_tx, txid_of};
use crate::tracker_host::tests::{header_with_hash, path_of, proof_answer};
use bsv_wallet_toolbox::services::mock::MockWalletServices;

/// Another transaction that spends the payment's first coin, and its bytes.
fn second_of(family: &Family) -> (String, Vec<u8>) {
    let raw = raw_tx(&[(&family.coins[0].0, 0)], &[(600, p2pkh([4; 20]))]);
    (txid_of(&raw), raw)
}

/// What the row of the payment keeps: its word, and the competitor whose
/// proof is there.
async fn row_of(family: &Family) -> (String, Option<String>) {
    let kept = crate::tracker_host::beaten::read(&family.storage, &family.parent).await;
    let proof = kept.unwrap().proof.map(|proof| proof.txid);
    (family.word().await, proof)
}

/// The proof of the first competitor kept, a second one is named, and the
/// header at the proof's height is not read in that call or is read as it
/// stood: the word stays `conflicted`, the first proof stays, and nothing of
/// the family is offered, then and after the next close step.
#[tokio::test]
async fn a_second_name_leaves_the_word_of_the_proof_kept_whether_its_header_is_read_or_not() {
    for first in [vec![None], vec![]] {
        let case = format!("header unread {}", !first.is_empty());
        let (_dir, family) = tracked_live().await;
        finds_it_beaten(&family).await;
        let services = FirstHeaders::new(family.services(BEATEN_AT, false), BEATEN_AT, first);
        family.named_beaten(&services, &second_of(&family).0).await;
        assert!(services.all_read());
        stays_beaten(&family, &case).await;
    }
}

/// What a header service that answers the header at the proof's height says of
/// the tip.
#[derive(Debug, Clone, Copy)]
enum Tip {
    /// No answer.
    Unread,
    /// A block below the proof's.
    Below,
}

impl Tip {
    /// The competitor's block and its proof answered, and this of the tip.
    fn services(self, family: &Family) -> MockWalletServices {
        let services = family.services(BEATEN_AT, false);
        match self {
            Self::Unread => services.set_tip_unavailable(),
            Self::Below => {
                let below = header_with_hash(BEATEN_AT - 1, &"0c".repeat(32), 0);
                services.set_tip_header(below);
            }
        }
        services
    }
}

/// The first competitor's proof is on the row, the word is `conflicted`, the
/// hold is open and nothing of the family is offered, now and after the next
/// close step.
async fn stays_beaten(family: &Family, case: &str) {
    let short = family.services(BEATEN_AT, false);
    let beaten = ("conflicted".to_string(), Some(family.competitor.clone()));
    for minutes in [0, 11] {
        let after = (row_of(family).await, family.offered_at(&short, 2).await);
        assert_eq!(after, (beaten.clone(), vec![]), "{case}, {minutes}");
        assert_eq!(family.left().await, Left::Open, "{case}, {minutes}");
        family.close_in(&short, minutes).await;
    }
}

/// A second competitor is named beside the proof kept, the header at its
/// height read and the tip as `tip`.
async fn a_second_name_with(tip: Tip) {
    let (_dir, family) = tracked_live().await;
    finds_it_beaten(&family).await;
    let services = tip.services(&family);
    family.named_beaten(&services, &second_of(&family).0).await;
    stays_beaten(&family, &format!("the tip {tip:?}")).await;
}

/// The header at the proof's height is read and the tip is not: the crate's
/// check needs both, so the proof was not looked at and the word stays.
#[tokio::test]
async fn a_second_name_leaves_the_word_of_the_proof_kept_with_the_tip_unread() {
    a_second_name_with(Tip::Unread).await;
}

/// The same with a tip below the proof's height.
#[tokio::test]
async fn a_second_name_leaves_the_word_of_the_proof_kept_with_the_tip_below_it() {
    a_second_name_with(Tip::Below).await;
}

/// The first proof is found while the tip is not read, or is below it: our
/// header carries its root, so it is kept, and `conflicted` with it.
#[tokio::test]
async fn a_first_proof_found_with_the_tip_unread_is_kept_with_its_word() {
    for tip in [Tip::Unread, Tip::Below] {
        let (_dir, family) = tracked_live().await;
        family.hold_as_seen().await;
        let services = tip.services(&family);
        family.named_beaten(&services, &family.competitor).await;
        stays_beaten(&family, &format!("the tip {tip:?}")).await;
    }
}

/// The header is read and carries the second competitor: the first one's
/// proof is let go, the second's is judged and kept, and the word is
/// `conflicted` by that one.
#[tokio::test]
async fn a_second_name_whose_block_replaced_the_first_is_judged_by_its_own_proof() {
    let (_dir, family) = tracked_live().await;
    finds_it_beaten(&family).await;
    let (second, raw) = second_of(&family);
    let path = proof_answer(Some(path_of(&second, BEATEN_AT)));
    let services = crate::test_support::holds::competitor_known(&second, &raw, path);
    let block = header_with_hash(BEATEN_AT, &second, 0);
    services.set_header_for_height(block.clone());
    services.set_tip_header(block);
    family.named_beaten(&services, &second).await;

    let short = family.services(BEATEN_AT, false);
    let after = (row_of(&family).await, family.offered_at(&short, 2).await);
    assert_eq!(after, (("conflicted".into(), Some(second)), vec![]));
    assert_eq!(family.left().await, Left::Open);
}

/// A reorganisation is told of: the proof stays and is looked at again after a
/// wait. A second competitor is named in that wait, the header read as another
/// block's and the tip above it: the proof is still kept, so the word is still
/// `conflicted`. The chain then returns to the first block, short of the depth,
/// and nothing of the family is offered. Only the look that finds the block
/// gone after the wait lets the proof go, and moves the word with it.
#[tokio::test]
async fn a_second_name_in_the_wait_after_a_replaced_block_leaves_the_word_of_the_proof_kept() {
    let (_dir, family) = tracked_live().await;
    finds_it_beaten(&family).await;
    let now = chrono::Utc::now().timestamp();
    let mut tx = family.storage.write_tx().await.unwrap();
    let gone = Replaced::From(BEATEN_AT);
    let opened = open_again_on(&mut tx, &gone, now, now + 600).await;
    assert_eq!(opened.unwrap(), Vec::<String>::new(), "it was open");
    tx.commit().await.unwrap();

    let replaced = family.services(BEATEN_AT + 60, true);
    family.named_beaten(&replaced, &second_of(&family).0).await;
    stays_beaten(&family, "in the wait").await;

    family.close_in(&replaced, 12).await;
    assert_eq!(row_of(&family).await, ("announced".into(), None));
    assert_eq!(family.left().await, Left::Open);
}

/// No proof kept yet and the header not read: there is no proof for a word to
/// stand on, so the word is its hints'. The hold is open and keeps every coin
/// it lists; the change built on the payment, which it does not list, is
/// offered until a proof checks, and no more once one does.
#[tokio::test]
async fn a_name_with_no_proof_kept_and_no_header_read_leaves_the_hints_word() {
    let (_dir, family) = tracked_live().await;
    family.hold_as_seen().await;
    let short = family.services(BEATEN_AT, false);
    let change = family.change_of_the_child().await;
    for name in [family.competitor.clone(), second_of(&family).0] {
        let services = FirstHeaders::new(family.services(BEATEN_AT, false), BEATEN_AT, [None]);
        family.named_beaten(&services, &name).await;
        assert!(services.all_read());
        assert!(!proof_kept(&family).await);
        let after = (family.word().await, family.offered_at(&short, 2).await);
        assert_eq!(after, ("announced".into(), vec![change]));
        assert_eq!(family.left().await, Left::Open);
    }
    family.close_in(&short, 11).await;
    let after = (family.word().await, family.offered_at(&short, 2).await);
    assert_eq!(after, ("conflicted".into(), vec![]));
}
