//! Two writers at one beaten payment's row and hold (#773): the daemon's
//! ticker, a spending command's round, the close step and the tracker's pass
//! are tasks of their own. Whatever one of them writes between another's read
//! and its write, the hold is afterwards open, or ended with the proof that
//! ended it still on the row and watched; never neither. Each order is made by
//! what the first writer asks of its services ([`FirstHeaders::meanwhile`]), on a store in a
//! file.

use std::sync::Arc;

use super::edges::hold_of;
use super::unread::{file_family, Left};
use super::{clock, empty_handed, open_holds, Family, BEATEN_AT};
use crate::spend_gate::tests::opts;
use crate::test_support::first_headers::{During, FirstHeaders};
use crate::tracker_host::tests::header_with_hash;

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
pub(super) async fn proof_kept(family: &Family) -> bool {
    let row = crate::tracker_host::beaten::read(&family.storage, &family.parent).await;
    row.unwrap().proof.is_some()
}

/// One step reads the block as replaced and finds the hold still open; before
/// it lets the proof go, another ends the hold on that proof. The write that
/// drops the proof opens the hold, and moves the word with it.
#[tokio::test]
async fn a_hold_ended_between_the_reopen_check_and_the_drop_is_opened_by_the_drop() {
    let (_dir, family) = held_at(BEATEN_AT).await;
    assert!(proof_kept(&family).await);
    assert_eq!(family.word().await, "conflicted");
    let replaced = family.services(BEATEN_AT + 60, true);
    let services = FirstHeaders::meanwhile(replaced, During::Path, ends_it(&family, 1));
    family.close_in(&services, 1).await;
    assert!(services.other_ran());
    assert!(!proof_kept(&family).await, "the proof was let go");
    assert_eq!(family.word().await, "built", "its hints' word");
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

/// The tracker's pass loads the row of a payment that is live and asks for its
/// proof; meanwhile a sweep finds the payment beaten short of the depth, holds
/// it and writes `conflicted` with the competitor's proof. The pass's write
/// leaves that word, so the lineage rule keeps the unspent change of a live
/// payment built on it, which no hold lists: under the served pass, and with
/// it off, where nothing writes the word again.
#[tokio::test]
async fn the_word_a_live_payment_was_beaten_with_stays_and_keeps_the_change_built_on_it() {
    for served in [true, false] {
        let (_dir, family) = tracked_live().await;
        let short = family.services(BEATEN_AT, false);
        let change = family.change_of_the_child().await;
        assert_eq!(family.offered_at(&short, 2).await, vec![change]);

        let services = FirstHeaders::meanwhile(
            family.services(BEATEN_AT, false),
            During::Path,
            finds_it_beaten(&family),
        );
        if served {
            family.pass(&services, 2, 60 * 24).await;
        } else {
            family.track(&services, 60 * 24).await;
            family.close_in(&short, 60 * 24).await;
        }
        assert!(services.other_ran(), "served {served}");
        let after = family.word_and_offered(&short).await;
        assert_eq!(after, ("conflicted".into(), vec![]), "served {served}");
        assert_eq!(family.left().await, Left::Open, "served {served}");
        assert!(proof_kept(&family).await, "served {served}");
    }
}

/// The same window, and what the pass brings is the payment's own proof: the
/// competitor's block was replaced by one that holds the payment. `mined` is
/// written over `conflicted`, and the hold ends by the proof.
#[tokio::test]
async fn a_payment_proven_after_all_in_that_window_reads_mined_and_its_hold_ends_by_proof() {
    let (_dir, family) = tracked_live().await;
    let at = BEATEN_AT + 1;
    let own = crate::tracker_host::tests::path_of(&family.parent, at);
    let own = crate::tracker_host::tests::proof_answer(Some(own));
    let proven = family.services_with(BEATEN_AT + 3, true, own);
    proven.set_header_for_height(header_with_hash(at, &family.parent, 0));
    let services = FirstHeaders::meanwhile(proven, During::Path, finds_it_beaten(&family));
    family.track(&services, 60 * 24).await;
    assert!(services.other_ran());
    assert_eq!(family.word().await, "mined");
    assert_eq!(family.left().await, Left::Open, "the pass ends no hold");

    family.close_in(&services, 60 * 24).await;
    assert_eq!(family.word().await, "mined");
    let hold = hold_of(&family.storage, &family.parent).await;
    assert_eq!(hold, ("beaten".into(), Some("proof".into())));
}

/// A family live, its payment taken by a broadcaster and tracked from a pass
/// that saw it so: its age asks for its proof.
pub(super) async fn tracked_live() -> (tempfile::TempDir, Arc<Family>) {
    use bsv_wallet_toolbox::BROADCAST_STATUS_ACCEPTED;
    let (dir, family) = file_family().await;
    let took =
        family
            .storage
            .record_broadcast_status(&family.parent, "arcade", BROADCAST_STATUS_ACCEPTED);
    took.await.unwrap();
    let short = family.services(BEATEN_AT, false);
    family.track(&short, 0).await;
    assert_eq!(family.word().await, "announced");
    (dir, Arc::new(family))
}

/// What the sweep does on finding the live payment beaten one block short of
/// the depth (`cleanup_abandoned::judge_the_beaten`).
pub(super) fn finds_it_beaten(
    family: &Arc<Family>,
) -> impl std::future::Future<Output = ()> + Send {
    let named = names_it(family);
    let family = family.clone();
    async move {
        family.hold_as_seen().await;
        named.await;
        assert_eq!(family.word().await, "conflicted", "the other wrote it");
        assert_eq!(family.left().await, Left::Open);
    }
}

/// A chain index names the competitor, whose proof is kept short of the depth.
pub(super) fn names_it(
    family: &Arc<Family>,
) -> impl std::future::Future<Output = ()> + Send + use<> {
    let family = family.clone();
    async move {
        let short = family.services(BEATEN_AT, false);
        family.named_beaten(&short, &family.competitor).await;
    }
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
    /// The hold the sweep opens on the live payment when a chain index names a
    /// mined spend of its first coin.
    pub(super) async fn hold_as_seen(&self) {
        let now = chrono::Utc::now().timestamp();
        let coins = [(self.coins[0].0.clone(), 0)];
        crate::store::refusal_hold::beaten::open_seen(&self.storage, &self.parent, &coins, now)
            .await
            .unwrap();
    }

    /// The sweep's judge told that `competitor` spends the payment's first
    /// coin, and then asked: short of the depth.
    pub(super) async fn named_beaten(
        &self,
        services: &dyn bsv_wallet_toolbox::WalletServices,
        competitor: &str,
    ) {
        let tick = opts(2, true).tick();
        let at = u64::try_from(chrono::Utc::now().timestamp()).unwrap();
        let judge = crate::competitor_depth::Judge::begin(&self.storage, services, &tick, at);
        let mut judge = judge.await.unwrap();
        let named = [competitor.to_string()];
        let coins = [(self.coins[0].0.clone(), 0)];
        judge.name(&self.parent, (&named, &coins)).await.unwrap();
        assert_eq!(judge.takes_at_depth(&self.parent).await, None, "short");
    }

    /// The stored word of the payment.
    pub(super) async fn word(&self) -> String {
        let word = crate::tracker_host::stored_word(&self.storage, &self.parent).await;
        word.unwrap().unwrap().0
    }

    /// The stored word of the payment, and what the gate offers of the family
    /// at depth 2 over `services`.
    pub(super) async fn word_and_offered(
        &self,
        services: &bsv_wallet_toolbox::services::mock::MockWalletServices,
    ) -> (String, Vec<i64>) {
        (self.word().await, self.offered_at(services, 2).await)
    }

    /// The unspent change of the payment built on it, an output no hold lists.
    pub(super) async fn change_of_the_child(&self) -> i64 {
        sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ? AND spendable = 1")
            .bind(&self.child)
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
    }

    /// The tracker's pass alone, `minutes` from now.
    pub(super) async fn track(
        &self,
        services: &dyn bsv_wallet_toolbox::WalletServices,
        minutes: i64,
    ) {
        let tick = opts(2, true).tick();
        crate::tracker_host::tick(&self.storage, services, &clock(minutes), &tick)
            .await
            .unwrap();
    }
}
