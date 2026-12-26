//! A beaten payment of ours that spends the caller's coins alone (#790): its
//! hold lists no coin of this wallet, and what it made is its unspent change,
//! which the open hold keeps. The gate and every sum read the same holds. On a
//! store in a file, by the real writers.

use super::edges::hold_of;
use super::two_writers::proof_kept;
use super::unread::{file_family_of, Left};
use super::{balance, empty_handed, release, Family, Shape, BEATEN_AT};
use crate::config::RefusedPaymentCoins;
use crate::refusal_hold::release::Verdict;
use crate::store::refusal_hold::beaten::sums;
use crate::store::refusal_hold::beside::listed_holds;

/// What the payment's change is worth to the wallet.
const CHANGE: u64 = 900;

/// The payment alone, nothing built on it, live and tracked: its store, and
/// its change, offered.
async fn alone() -> (tempfile::TempDir, Family, i64) {
    let (dir, family) = file_family_of(Shape::Outside).await;
    let change = family.without_the_child().await;
    family.taken_and_tracked().await;
    let short = family.services(BEATEN_AT, false);
    assert_eq!(family.offered_at(&short, 2).await, vec![change], "before");
    assert_eq!(balance(&family.storage).await, CHANGE);
    (dir, family, change)
}

impl Family {
    /// The store as it was before the child was built: the payment's change
    /// is unspent, its output id the answer.
    async fn without_the_child(&self) -> i64 {
        let child = "(SELECT transaction_id FROM transactions WHERE txid = ?)";
        for sql in [
            "DELETE FROM proven_tx_reqs WHERE txid = ?".to_string(),
            format!("DELETE FROM outputs WHERE transaction_id = {child}"),
            format!("UPDATE outputs SET spent_by = NULL WHERE spent_by = {child}"),
            "DELETE FROM transactions WHERE txid = ?".to_string(),
        ] {
            super::write(&self.storage, String::leak(sql), &[&self.child]).await;
        }
        let back = "UPDATE outputs SET spendable = 1 WHERE txid = ?";
        super::write(&self.storage, back, &[&self.parent]).await;
        sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ?")
            .bind(&self.parent)
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
    }

    /// The hold is open and lists no coin; the gate offers nothing, and the
    /// sums `balance --json` and `GET /health` print say the same: nothing to
    /// spend, no coin held, the change named apart.
    async fn change_held(&self, case: &str) {
        assert_eq!(self.left().await, Left::Open, "{case}");
        let short = self.services(BEATEN_AT, false);
        assert_eq!(
            self.offered_at(&short, 2).await,
            Vec::<i64>::new(),
            "{case}"
        );
        let sums = sums(self.storage.pool()).await.unwrap();
        assert_eq!((sums.beaten, sums.change), ((1, 0), CHANGE), "{case}");
        assert_eq!(balance(&self.storage).await, 0, "{case}");
    }
}

/// The competitor's proof is kept while the payment is not `mined`, so its hold
/// is open; its block is then replaced and the proof let go, nothing answering
/// for another, and the word is the hints' again. The hold stays open, and the
/// gate holds the change as every sum does.
#[tokio::test]
async fn the_gate_and_the_balance_agree_on_a_hold_that_lists_no_coin() {
    let (_dir, family, _) = alone().await;
    let short = family.services(BEATEN_AT, false);
    family.named_beaten(&short, &family.competitor).await;
    assert!(proof_kept(&family).await);
    assert_eq!(family.word().await, "conflicted");
    family.change_held("the proof kept").await;

    let replaced = family.services(BEATEN_AT + 60, true);
    family.close_in(&replaced, 1).await;
    assert!(!proof_kept(&family).await, "the proof was let go");
    assert_eq!(family.word().await, "announced", "the hints' word");
    let hold = hold_of(&family.storage, &family.parent).await;
    assert_eq!(hold, ("beaten".to_string(), None));
    family.change_held("the proof let go").await;
}

/// [`alone`], its competitor named with the header service out: no proof is
/// kept, and the hold the sweep opens stays open for the change.
async fn named() -> (tempfile::TempDir, Family, i64) {
    let (dir, family, change) = alone().await;
    family.name_with_no_header().await;
    assert_eq!(family.word().await, "announced", "the hints' word");
    family.change_held("named").await;
    (dir, family, change)
}

/// A hold that lists no coin is not written ended while the payment's change
/// is unspent, and what a person reads of it is true: one hold, of no coin and
/// no satoshis, never past the share.
#[tokio::test]
async fn a_hold_that_lists_no_coin_stays_open_for_the_change() {
    let (_dir, family, _) = named().await;
    let listed = listed_holds(family.storage.pool(), 1).await.unwrap();
    let read = (listed.len(), listed[0].held_inputs, listed[0].held_satoshis);
    assert_eq!(read, (1, 0, 0));
    let at_start = crate::refusal_hold::log_open_at_start(&family.storage).await;
    assert_eq!(at_start, Some((1, 0)));
    assert!(!crate::refusal_hold::past_share(0, 0));
    family.close_in(&empty_handed(&family, BEATEN_AT), 11).await;
    family.change_held("after a close step").await;
}

/// Our own proof ends it, and the change is offered again.
#[tokio::test]
async fn our_proof_ends_a_hold_that_lists_no_coin() {
    let (_dir, family, change) = named().await;
    let proven = family.our_proof();
    family.track(&proven, 60 * 24).await;
    family.close_in(&proven, 60 * 24).await;
    family.hold_was_ended_by("proof").await;
    assert_eq!(family.offered_at(&proven, 2).await, vec![change]);
    assert_eq!(balance(&family.storage).await, CHANGE);
}

/// The competitor at the depth ends it, and the change is gone with the
/// payment; its block replaced after that, the hold opens again, and holds the
/// change when the proof is let go and the payment's word is its hints' again.
#[tokio::test]
async fn the_competitor_ends_a_hold_that_lists_no_coin_until_its_block_is_replaced() {
    let (_dir, family, change) = named().await;
    let deep = family.services(BEATEN_AT + 1, false);
    family.close_in(&deep, 11).await;
    family.hold_was_ended_by("competitor").await;
    assert_eq!(family.left().await, Left::Watched);
    let held = family.held(&deep).await;
    let coin = held.iter().find(|c| c.output_id == change).unwrap();
    assert_eq!(coin.reason, "conflicted: never offered");

    let replaced = family.services(BEATEN_AT + 60, true);
    family.close_in(&replaced, 12).await;
    family.change_held("the block replaced").await;
    family.close_in(&replaced, 23).await;
    assert!(!proof_kept(&family).await);
    assert_eq!(family.word().await, "announced");
    family.change_held("the proof let go").await;
}

/// Sixteen asks with no proof: under `hold` the hold stays, under `release` it
/// ends and the change is offered again.
#[tokio::test]
async fn sixteen_asks_in_vain_end_a_hold_that_lists_no_coin_under_release_alone() {
    for coins in [RefusedPaymentCoins::Hold, RefusedPaymentCoins::Release] {
        let (_dir, family, change) = named().await;
        family.asked_in_vain(coins).await;
        if coins == RefusedPaymentCoins::Hold {
            family.change_held("asked in vain").await;
        } else {
            let short = family.services(BEATEN_AT, false);
            assert_eq!(family.offered_at(&short, 2).await, vec![change]);
            assert_eq!(balance(&family.storage).await, CHANGE);
        }
    }
}

/// The operator releases it once no proof of the competitor stands, on a
/// payment the library ended: the change went with the payment.
#[tokio::test]
async fn the_operator_releases_a_hold_that_lists_no_coin() {
    let (_dir, family, _) = named().await;
    super::edges::set_words(&family, &family.parent, "failed", "invalid").await;
    let gone = empty_handed(&family, BEATEN_AT + 60);
    let now = chrono::Utc::now().timestamp() + 700;
    let verdict = release(&family, &gone, now).await;
    assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
    family.hold_was_ended_by("operator").await;
    assert_eq!(family.offered_at(&gone, 2).await, Vec::<i64>::new());
}

/// The wallet library's own word that such a payment was beaten: a reader
/// lists its hold before any writer has opened it, the next writer opens the
/// same one, and it ends with the competitor at the depth.
#[tokio::test]
async fn the_librarys_word_opens_a_hold_that_lists_no_coin_as_a_reader_says() {
    let (_dir, family, _) = alone().await;
    family.beaten_by_the_library().await;
    let read = || async {
        let listed = listed_holds(family.storage.pool(), 1).await.unwrap();
        let listed: Vec<_> = listed
            .into_iter()
            .map(|h| (h.txid, h.held_inputs))
            .collect();
        (listed, sums(family.storage.pool()).await.unwrap())
    };
    let before = read().await;
    assert_eq!(before.0, vec![(family.parent.clone(), 0)]);
    assert_eq!((before.1.beaten, before.1.change), ((1, 0), 0), "failed");
    assert_eq!(family.left().await, Left::Neither, "no writer yet");

    family.close_in(&family.services(BEATEN_AT, false), 0).await;
    assert_eq!(family.left().await, Left::Open);
    assert_eq!(read().await, before);
    family
        .close_in(&family.services(BEATEN_AT + 1, false), 1)
        .await;
    family.hold_was_ended_by("competitor").await;
}

/// Where nothing the family made is this wallet's to spend, an outsider's
/// output alone, the hold is written ended as before, and nothing asks for the
/// competitor.
#[tokio::test]
async fn a_hold_with_nothing_to_keep_is_written_ended() {
    let (_dir, family, _) = alone().await;
    let theirs = "UPDATE outputs SET basket_id = NULL, change = 0 WHERE txid = ?";
    super::write(&family.storage, theirs, &[&family.parent]).await;
    family.hold_as_seen().await;
    family.hold_was_ended_by("competitor").await;
    assert_eq!(family.left().await, Left::Neither);
}
