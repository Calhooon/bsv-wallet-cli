//! What the payments of our own making in a beaten payment's family made
//! (#790), whoever made the beaten one: while the hold of road `beaten` is open
//! none of it is offered, whatever the payment's tracker row reads, so also
//! while the competitor is only named and the header service is out. What a
//! received payment made is never held by this. It ends with the hold. On a store in a file, by the real writers.

use std::sync::Arc;

use bsv_wallet_toolbox::services::mock::MockWalletServices;

use super::edges::{hold_of, set_words};
use super::two_writers::{proof_kept, tracked_live};
use super::unread::Left;
use super::{balance, empty_handed, release, Family, Shape, BEATEN_AT};
use crate::config::RefusedPaymentCoins;
use crate::refusal_hold::release::{Refusal, Verdict};
use crate::spend_gate::tests::{assess, opts, UserCoins};
use crate::spend_gate::{assess_named, refusal, GateError, HeldCoin};
use crate::store::refusal_hold::beaten::sums;
use crate::test_support::first_headers::FirstHeaders;
use crate::test_support::{p2pkh, raw_tx, txid_of};
use crate::tracker_host::tests::{header_with_hash, path_of, proof_answer};

/// What C's output 0, its change, is worth to the wallet.
const CHANGE: u64 = 900;

/// P live and its competitor named with the header service out: no proof is
/// kept, P's word is its hints', and the hold is open. And C's change.
async fn named_alone() -> (tempfile::TempDir, Arc<Family>, i64) {
    let (dir, family) = tracked_live().await;
    let change = family.change_of_the_child().await;
    let short = family.services(BEATEN_AT, false);
    family.offers_the_change(&short, change).await;
    family.name_with_no_header().await;
    (dir, family, change)
}

impl Family {
    /// The competitor named as the sweep names it, the header at its height
    /// not read; whatever that leaves of the hold.
    pub(super) async fn name_unread(&self) {
        self.hold_as_seen().await;
        let services = FirstHeaders::new(self.services(BEATEN_AT, false), BEATEN_AT, [None]);
        self.named_beaten(&services, &self.competitor).await;
    }

    /// [`Self::name_unread`]: no proof is kept and the hold is open.
    pub(super) async fn name_with_no_header(&self) {
        self.name_unread().await;
        assert!(!proof_kept(self).await);
        assert_eq!(self.left().await, Left::Open);
    }

    /// The gate offers the coin `change` and no other, and `balance` counts it.
    pub(super) async fn offers_the_change(&self, services: &MockWalletServices, change: i64) {
        assert_eq!(self.offered_at(services, 2).await, vec![change]);
        assert_eq!(balance(&self.storage).await, CHANGE);
        assert_eq!(sums(self.storage.pool()).await.unwrap().change, 0);
    }

    /// The coin `change` as the gate holds it back, with why.
    pub(super) async fn held(&self, services: &MockWalletServices, change: i64) -> HeldCoin {
        let coins = UserCoins::new(&self.storage, self.user);
        let read = assess(coins, services, &opts(2, true), None).await;
        let mut held = read.unwrap().held.into_iter();
        held.find(|coin| coin.output_id == change).unwrap()
    }

    /// P's own proof is found: nothing is offered until the close step ends the
    /// hold by it, and then `change` is.
    pub(super) async fn ended_by_our_proof(&self, change: i64) {
        let proven = self.our_proof();
        self.track(&proven, 60 * 24).await;
        assert_eq!(self.word().await, "mined");
        assert_eq!(self.offered_at(&proven, 2).await, Vec::<i64>::new());
        self.close_in(&proven, 60 * 24).await;
        self.hold_was_ended_by("proof").await;
        self.offers_the_change(&proven, change).await;
    }

    /// A close step finds the competitor at the depth and ends the hold; the
    /// services that said so.
    pub(super) async fn ended_by_the_competitor(&self) -> MockWalletServices {
        let deep = self.services(BEATEN_AT + 1, false);
        self.close_in(&deep, 11).await;
        self.hold_was_ended_by("competitor").await;
        deep
    }

    /// P retired with no proof of its competitor found, and the hold ended by
    /// the operator; the services asked. Where a broadcaster took what is built
    /// on P the release is refused now, and the row is as an earlier version,
    /// which did not ask, left it.
    pub(super) async fn ended_by_the_operator(&self) -> MockWalletServices {
        set_words(self, &self.parent, "failed", "invalid").await;
        let gone = empty_handed(self, BEATEN_AT + 60);
        let now = chrono::Utc::now().timestamp() + 700;
        let verdict = release(self, &gone, now).await;
        if matches!(&verdict, Verdict::Refused(Refusal::Taken(why)) if why.contains(&self.child)) {
            let release = crate::store::refusal_hold::end_by_operator;
            let ended = release(&self.storage, &self.parent, now, true).await;
            assert!(ended.unwrap());
        } else {
            assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
        }
        self.hold_was_ended_by("operator").await;
        gone
    }

    /// P's hold is on road `beaten` still, and `by` ended it.
    pub(super) async fn hold_was_ended_by(&self, by: &str) {
        let (road, end) = hold_of(&self.storage, &self.parent).await;
        assert_eq!((road.as_str(), end.as_deref()), ("beaten", Some(by)));
    }

    /// Twenty close steps under `coins`, each past the last one's pause, in
    /// which every ask for the competitor is answered with no proof: the
    /// asking is over at the sixteenth.
    pub(super) async fn asked_in_vain(&self, coins: RefusedPaymentCoins) {
        // One a broadcaster took may still be mined: no setting ends its hold.
        let took = crate::retire_guard::broadcaster_took(self.storage.pool(), &self.parent);
        let kept = took.await.unwrap() || coins == RefusedPaymentCoins::Hold;
        let nothing = empty_handed(self, BEATEN_AT + 60);
        let tick = crate::tracker_host::TickOptions {
            refused_coins: coins,
            ..opts(2, true).tick()
        };
        // Past the ten minutes an ask no header answered waits.
        let mut now = chrono::Utc::now().timestamp() + 700;
        for ask in 1..=20 {
            let close = crate::refusal_hold::close_ended(&self.storage, &nothing, &tick, now);
            close.await.unwrap();
            let open = ask < 16 || kept;
            assert_eq!(
                self.left().await == Left::Open,
                open,
                "{coins:?}, ask {ask}"
            );
            now += 600 * 65;
        }
    }

    /// P's own proof, its block above the competitor's replaced one.
    pub(super) fn our_proof(&self) -> MockWalletServices {
        let at = BEATEN_AT + 1;
        let own = proof_answer(Some(path_of(&self.parent, at)));
        let services = self.services_with(BEATEN_AT + 3, true, own);
        services.set_header_for_height(header_with_hash(at, &self.parent, 0));
        services
    }
}

/// The change is held for a reason of its own that names both payments, at the
/// allocation's door and at the named one, and `balance` and the sums say so.
#[tokio::test]
async fn the_change_built_on_a_named_payment_is_held_and_every_sum_says_so() {
    let (_dir, family, change) = named_alone().await;
    assert_eq!(family.word().await, "announced", "the hints' word");
    let short = family.services(BEATEN_AT, false);
    assert_eq!(family.offered_at(&short, 2).await, Vec::<i64>::new());
    let coin = family.held(&short, change).await;
    let opening = format!(
        "held: produced by {} while payment {}, which it is or is built on, is held",
        family.child, family.parent
    );
    assert_eq!(coin.word, "held");
    assert!(coin.reason.starts_with(&opening), "{}", coin.reason);

    let coins = UserCoins::new(&family.storage, family.user);
    let named = [(family.child.clone(), 0).into()];
    let named = assess_named(coins, &short, &opts(2, true), &named, &[], false).await;
    let named: Result<Vec<HeldCoin>, GateError> = named;
    assert_eq!(named.unwrap()[0].reason, coin.reason);

    let sums = sums(family.storage.pool()).await.unwrap();
    assert_eq!((sums.beaten, sums.change), ((1, 13_000), CHANGE));
    assert_eq!(balance(&family.storage).await, 0);
    let read = assess(coins, &short, &opts(2, true), None).await.unwrap();
    let short_of = bsv_sdk::Error::WalletError("short".into());
    let said = refusal(coins, &read, &short_of, 500).await.to_string();
    let clause = "; 13000 sats are held by 1 payment(s) refused or beaten, 1 of them beaten";
    let of_change = "; 900 sats of change made by the beaten or by what is built on them are not \
                     offered unless the beaten payment is proven)";
    assert!(said.contains(clause) && said.contains(of_change), "{said}");
    assert!(said.contains(&coin.reason), "{said}");
}

/// The hold ends by the payment's own proof: the change is offered again, and
/// not a step before the hold ends.
#[tokio::test]
async fn the_change_is_offered_again_once_the_payment_is_proven() {
    let (_dir, family, change) = named_alone().await;
    family.ended_by_our_proof(change).await;
}

/// The hold ends by the competitor at the depth: the family is dead and its
/// change with it, while the store still reads it live.
#[tokio::test]
async fn the_change_is_gone_once_the_competitor_is_at_the_depth() {
    let (_dir, family, change) = named_alone().await;
    let deep = family.ended_by_the_competitor().await;
    let coin = family.held(&deep, change).await;
    let dead = format!("dead lineage: ancestor {} conflicted", family.parent);
    assert_eq!(coin.reason, dead);
}

/// The operator releases the hold of a payment retired with no proof of its
/// competitor found: the change goes with the payment, `failed` now.
#[tokio::test]
async fn the_change_is_gone_once_the_operator_released_the_hold() {
    let (_dir, family, change) = named_alone().await;
    let gone = family.ended_by_the_operator().await;
    let coin = family.held(&gone, change).await;
    let dead = format!("dead lineage: ancestor {} failed", family.parent);
    assert_eq!(coin.reason, dead);
}

/// The hold ended with the competitor at the depth and its block is replaced
/// after that: the hold is open again and the change held by it again, still
/// once the proof is let go and P's word is its hints'.
#[tokio::test]
async fn the_change_is_held_again_once_the_competitors_block_is_replaced() {
    let (_dir, family, change) = named_alone().await;
    family.ended_by_the_competitor().await;

    let replaced = family.services(BEATEN_AT + 60, true);
    for (minutes, word) in [(12, "conflicted"), (23, "announced")] {
        family.close_in(&replaced, minutes).await;
        assert_eq!(family.word().await, word);
        assert_eq!(family.left().await, Left::Open, "{word}");
        let coin = family.held(&replaced, change).await;
        let by = format!("held: produced by {} while", family.child);
        assert!(coin.reason.starts_with(&by), "{word}: {}", coin.reason);
        assert_eq!(sums(family.storage.pool()).await.unwrap().change, CHANGE);
    }
    assert!(!proof_kept(&family).await);
}

/// Sixteen asks for the competitor found no proof of it: the change stays held
/// under either value while a broadcaster's take of the payment stands, for the
/// payment may still be mined.
#[tokio::test]
async fn the_change_of_a_taken_payment_stays_held_once_the_asking_is_over() {
    for coins in [RefusedPaymentCoins::Hold, RefusedPaymentCoins::Release] {
        let (_dir, family, change) = named_alone().await;
        family.asked_in_vain(coins).await;
        assert_eq!(family.left().await, Left::Open, "{coins:?}");
        let short = family.services(BEATEN_AT, false);
        let offered = family.offered_at(&short, 2).await;
        assert!(!offered.contains(&change), "{coins:?}");
        let counted = sums(family.storage.pool()).await.unwrap().change;
        assert_eq!(counted, CHANGE);
    }
}

impl Family {
    /// A payment received that is built on C, and its coin.
    async fn received_on_the_child(&self, change: i64) -> (String, i64) {
        let raw = raw_tx(&[(&self.child, 1)], &[(500, p2pkh([6; 20]))]);
        let basket = "SELECT basket_id FROM outputs WHERE output_id = ?";
        let basket = sqlx::query_scalar(basket).bind(change);
        let basket = basket.fetch_one(self.storage.pool()).await.unwrap();
        let at = (self.user, basket);
        let coin = super::super::payment(&self.storage, at, &raw, false, &[]).await;
        let built = txid_of(&raw);
        let spends = "INSERT INTO tx_inputs (source_txid, source_vout, txid) VALUES (?, 1, ?)";
        super::write(&self.storage, spends, &[&self.child, &built]).await;
        (built, coin)
    }

    /// What the gate offers under the caller's word for received coins.
    async fn offered_with_received(&self) -> Vec<i64> {
        let short = self.services(BEATEN_AT, false);
        let coins = UserCoins::new(&self.storage, self.user);
        let gate = opts(2, true).with_allow_received(true);
        let read = assess(coins, &short, &gate, None).await.unwrap();
        let mut offered: Vec<i64> = read.offered.iter().map(|(id, _)| *id).collect();
        offered.sort_unstable();
        offered
    }
}

/// A payment received that is built on C is in the family and its coin is
/// offered all the same, under the caller's word for a received coin; made by
/// this wallet, the same payment's coin is held.
#[tokio::test]
async fn a_received_payment_built_on_the_family_is_offered() {
    let (_dir, family, change) = named_alone().await;
    let (built, coin) = family.received_on_the_child(change).await;
    assert_eq!(family.offered_with_received().await, vec![coin]);
    assert_eq!(balance(&family.storage).await, CHANGE, "its own 900");
    let ours = "UPDATE transactions SET is_outgoing = 1 WHERE txid = ?";
    super::write(&family.storage, ours, &[&built]).await;
    let offered = family.offered_with_received().await;
    assert_eq!(offered, Vec::<i64>::new(), "it is in the family");
}

/// The hold of a received payment that is live, opened here by the hold's own
/// writer. The roads that open one are the wallet library's word that the
/// payment was beaten (`doubleSpend`), which fails the payment in the same
/// write, and that payment proven after all and its block replaced in turn.
/// Whoever made the payment named beaten, the change of ours built on it may
/// never confirm and is held; the coin of a received payment in the family is
/// offered as before.
#[tokio::test]
async fn the_change_built_on_a_received_payment_named_beaten_is_held() {
    let family = Family::of(Shape::Received).await;
    let change = family.change_of_the_child().await;
    let (_, coin) = family.received_on_the_child(change).await;
    let before = family.offered_with_received().await;
    assert_eq!(before, vec![change, coin]);

    family.name_with_no_header().await;
    let hold = hold_of(&family.storage, &family.parent).await;
    assert_eq!(hold, ("beaten".to_string(), None));
    assert_eq!(family.offered_with_received().await, vec![coin]);
    let sums = sums(family.storage.pool()).await.unwrap();
    assert_eq!(sums.change, CHANGE);
    assert_eq!(balance(&family.storage).await, CHANGE, "the received coin");
}

/// A payment held on another road holds nothing that was built on it.
#[tokio::test]
async fn a_hold_of_another_road_holds_no_change() {
    let family = Family::of(Shape::Ours).await;
    let change = family.change_of_the_child().await;
    crate::test_support::holds::hold_open(&family.storage, &family.parent).await;
    let hold = hold_of(&family.storage, &family.parent).await;
    assert_eq!(hold, ("daemon".to_string(), None));
    let short = family.services(BEATEN_AT, false);
    assert_eq!(family.offered_at(&short, 2).await, vec![change]);
    assert_eq!(sums(family.storage.pool()).await.unwrap().change, 0);
}
