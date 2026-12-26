//! A payment beaten before this version first opened the store, its hold left
//! on the road it had (`daemon`, `upgrade`; ruling G), and then called live by
//! the wallet library while its row keeps the competitor's proof (#794). The
//! store is only ever served: no monitor, the served pass's close step alone.
//! Whatever the library says, that proof decides first, and neither the road
//! nor the coins the hold lists change. On a store in a file.

use super::edges::{hold_of, set_words};
use super::our_block_replaced::{before_a_spend, listed, the_wait_is_over};
use super::two_writers::proof_kept;
use super::unread::file_family;
use super::{first_open, let_go, release_of, the_block_is_replaced, waits_until};
use super::{Family, Shape, BEATEN_AT};
use crate::refusal_hold::release::{Refusal, Verdict};
use crate::refusal_hold::Road;
use bsv_wallet_toolbox::services::mock::{MockErrorKind, MockResponse, MockWalletServices};

/// What the wallet library may say of the payment once it no longer reads
/// `failed` and `doubleSpend`: its transaction's word and its request's.
const NO_LONGER_BEATEN: [(&str, &str); 3] = [
    ("unproven", "unmined"),
    ("sending", "sending"),
    ("failed", "invalid"),
];

/// A hold of `road` whose payment was beaten before the first open, and the
/// coins it lists. Nothing has looked at the store since.
async fn held_before(road: Road) -> (tempfile::TempDir, Family, Vec<(String, i64)>) {
    held_before_with(road, false).await
}

/// [`held_before`]; `and_child`, the payment built on it was refused before
/// that and has a hold of its own (`daemon`).
pub(super) async fn held_before_with(
    road: Road,
    and_child: bool,
) -> (tempfile::TempDir, Family, Vec<(String, i64)>) {
    let (dir, family) = file_family().await;
    let (storage, payment) = (&family.storage, &family.parent);
    // What the first open of a store of an older version finds.
    for sql in ["DELETE FROM refusal_hold_meta", "DELETE FROM refusal_holds"] {
        super::write(storage, sql, &[]).await;
    }
    let (reason, at) = (road.reason(), chrono::Utc::now().timestamp());
    let held = crate::refusal_hold::open(storage, payment, road, reason, at);
    held.await.unwrap().expect("its two coins held");
    if and_child {
        crate::test_support::holds::hold_open(storage, &family.child).await;
    }
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    first_open(storage).await;
    let coins = listed(&family).await;
    assert_eq!(coins.len(), 2);
    (dir, family, coins)
}

/// [`held_before`], the competitor's proof kept short of the depth by one
/// served pass, and the library's words for the payment then `words`.
async fn called_since(
    road: Road,
    (word, request): (&str, &str),
) -> (tempfile::TempDir, Family, Vec<(String, i64)>) {
    let (dir, family, coins) = held_before(road).await;
    let payment = &family.parent;
    family.pass(&family.services(BEATEN_AT, false), 2, 0).await;
    assert!(proof_kept(&family).await);
    set_words(&family, payment, word, request).await;
    unmoved(&family, road, &coins, "as it was").await;
    (dir, family, coins)
}

/// The hold is open on `road`, and lists `coins` alone.
async fn unmoved(family: &Family, road: Road, coins: &[(String, i64)], case: &str) {
    let open = (road.as_str().to_string(), None);
    let hold = hold_of(&family.storage, &family.parent).await;
    assert_eq!(hold, open, "{case}");
    assert_eq!(listed(family).await, coins, "{case}");
}

/// Every road and every word of the library, named.
fn cases() -> impl Iterator<Item = (Road, (&'static str, &'static str), String)> {
    [Road::Daemon, Road::Upgrade].into_iter().flat_map(|road| {
        NO_LONGER_BEATEN.map(|words| (road, words, format!("{}, {words:?}", road.as_str())))
    })
}

/// The services with the competitor's block replaced, its proof asked for
/// answered by `answer`.
pub(super) fn replaced(family: &Family, answered: bool) -> MockWalletServices {
    let answer = if answered {
        crate::tracker_host::tests::proof_answer(None)
    } else {
        MockResponse::Error(MockErrorKind::ServiceError, "down".to_string())
    };
    family.services_with(BEATEN_AT + 60, true, answer)
}

/// Short of the depth the hold stays open as it was, a row written by the pass
/// and by the keeping of a new block's hash among it; at the depth the
/// competitor ends it.
#[tokio::test]
async fn a_kept_proof_ends_the_hold_of_another_road_at_the_depth_alone() {
    for (road, words, case) in cases() {
        let (_dir, family, coins) = called_since(road, words).await;
        let short = family.services(BEATEN_AT, false);
        // The same root under another hash: the look writes the row.
        let same_root = crate::tracker_host::tests::header_with_hash;
        short.set_header_for_height(same_root(BEATEN_AT, &family.competitor, 9));
        for minutes in 1..4 {
            family.pass(&short, 2, minutes).await;
            unmoved(&family, road, &coins, &case).await;
            assert_eq!(family.word().await, "conflicted", "{case}");
        }
        let deep = family.services(BEATEN_AT + 1, false);
        family.pass(&deep, 2, 5).await;
        let ended = (road.as_str().to_string(), Some("competitor".to_string()));
        let hold = hold_of(&family.storage, &family.parent).await;
        assert_eq!(hold, ended, "{case}");
        assert_eq!(listed(&family).await, coins, "{case}");
    }
}

/// The competitor's block replaced: one pass lets its proof go and the word
/// with it. The hold stays open on its road, and once the library calls the
/// payment proven it ends by that; where the library says so already, in the
/// pass that lets the proof go.
#[tokio::test]
async fn a_replaced_proof_is_let_go_and_the_road_judges_in_that_step() {
    let proven = ("completed", "completed");
    let ends = |road: Road| (road.as_str().to_string(), Some("proof".to_string()));
    for (road, words, case) in cases() {
        let (_dir, family, coins) = called_since(road, words).await;
        family.pass(&replaced(&family, true), 2, 1).await;
        assert!(!proof_kept(&family).await, "{case}");
        assert_ne!(family.word().await, "conflicted", "{case}");
        unmoved(&family, road, &coins, &case).await;

        set_words(&family, &family.parent, proven.0, proven.1).await;
        family.pass(&replaced(&family, true), 2, 2).await;
        let hold = hold_of(&family.storage, &family.parent).await;
        assert_eq!(hold, ends(road), "{case}");
    }
    for road in [Road::Daemon, Road::Upgrade] {
        let (_dir, family, coins) = called_since(road, proven).await;
        family.pass(&family.services(BEATEN_AT, false), 2, 1).await;
        unmoved(&family, road, &coins, "proven, the other short").await;
        family.pass(&replaced(&family, true), 2, 2).await;
        assert!(!proof_kept(&family).await);
        let hold = hold_of(&family.storage, &family.parent).await;
        assert_eq!(hold, ends(road));
    }
}

/// Which coins of the store read spendable, and by whom each is spent.
async fn columns(family: &Family) -> Vec<(i64, i64, Option<i64>)> {
    sqlx::query_as("SELECT output_id, spendable, spent_by FROM outputs ORDER BY output_id")
        .fetch_all(family.storage.pool())
        .await
        .unwrap()
}

/// `release-held --execute`, `minutes` from now.
async fn released(family: &Family, services: &MockWalletServices, minutes: i64) -> Verdict {
    let now = chrono::Utc::now().timestamp() + minutes * 60;
    release_of(family, &family.parent, services, now).await
}

/// `release-held --execute` on each of those holds: refused `below_depth`
/// while the proof is short of the depth and `not_answered` while the ask made
/// once it was let go had no answer, the hold and every coin as they were. An
/// ask answered with none, it judges by the road's own rules as before.
#[tokio::test]
async fn release_held_does_not_pass_a_kept_proof_on_another_road() {
    for (road, words, case) in cases() {
        let (_dir, family, coins) = called_since(road, words).await;
        let before = columns(&family).await;
        let short = family.services(BEATEN_AT, false);
        let faulty = replaced(&family, false);
        let below = Refusal::BelowDepth(family.parent.clone());
        for (services, minutes, refusal) in [(&short, 1, below), (&faulty, 2, Refusal::NotAsked)] {
            let said = released(&family, services, minutes).await;
            assert_eq!(said, Verdict::Refused(refusal), "{case}");
            unmoved(&family, road, &coins, &case).await;
            assert_eq!(columns(&family).await, before, "{case}");
        }
        assert!(!proof_kept(&family).await, "{case}");

        let said = released(&family, &replaced(&family, true), 20).await;
        // The verifier's port has no listener, so the absence is not told; a
        // post in flight is refused before it is asked for.
        match (words.1, &said) {
            ("sending", Verdict::Refused(Refusal::Sending))
            | ("unmined", Verdict::Refused(Refusal::Taken(_)))
            | ("invalid", Verdict::Refused(Refusal::NotAbsent(_))) => {}
            _ => panic!("{case}: {said:?}"),
        }
    }
}

/// [`held_before`] on a store no pass and no `tick` ever looked at: the
/// competitor's proof is kept by the judge a sweep asks, short of the depth,
/// and the library's words for the payment are `words`.
async fn never_served(
    road: Road,
    words: (&str, &str),
) -> (tempfile::TempDir, Family, Vec<(String, i64)>) {
    let held = held_before(road).await;
    let (_, family, coins) = &held;
    let (short, by) = (family.services(BEATEN_AT, false), &family.competitor);
    family.named_beaten(&short, by).await;
    set_words(family, &family.parent, words.0, words.1).await;
    assert!(proof_kept(family).await);
    unmoved(family, road, coins, "never served").await;
    held
}

/// [`cases`], and the words the library left.
fn cases_and_beaten() -> impl Iterator<Item = (Road, (&'static str, &'static str), String)> {
    let left = ("failed", "doubleSpend");
    let beaten = [Road::Daemon, Road::Upgrade].map(|road| (road, left, format!("{road:?}, left")));
    cases().chain(beaten)
}

/// The hold is ended on `road` `by` this, and lists `coins` alone.
async fn ended(family: &Family, (road, by): (Road, &str), coins: &[(String, i64)], case: &str) {
    let (on, end) = hold_of(&family.storage, &family.parent).await;
    let read = (on.as_str(), end.as_deref(), listed(family).await);
    assert_eq!(read, (road.as_str(), Some(by), coins.to_vec()), "{case}");
}

/// The round a spending command runs is all that ever looks: short of the
/// depth the hold stays as it was, and at the depth that round ends it by the
/// competitor (#803).
#[tokio::test]
async fn a_spending_command_ends_a_hold_of_another_road_at_the_depth() {
    for (road, words, case) in cases_and_beaten() {
        let (_dir, family, coins) = never_served(road, words).await;
        before_a_spend(&family, &family.services(BEATEN_AT, false)).await;
        unmoved(&family, road, &coins, &case).await;
        before_a_spend(&family, &family.services(BEATEN_AT + 1, false)).await;
        ended(&family, (road, "competitor"), &coins, &case).await;
    }
}

/// The same store, and the competitor's block is gone: that round lets the
/// proof go, and the hold stays open on its road; where the library says the
/// payment is proven, the round ends it by that.
#[tokio::test]
async fn a_spending_command_lets_a_replaced_proof_go_on_another_road() {
    for (road, words, case) in cases_and_beaten() {
        let (_dir, family, coins) = never_served(road, words).await;
        let gone = replaced(&family, true);
        before_a_spend(&family, &gone).await;
        unmoved(&family, road, &coins, &case).await;
        assert!(!proof_kept(&family).await, "{case}");
    }
    for road in [Road::Daemon, Road::Upgrade] {
        let (_dir, family, coins) = never_served(road, ("completed", "completed")).await;
        before_a_spend(&family, &replaced(&family, true)).await;
        ended(&family, (road, "proof"), &coins, "proven").await;
    }
}

/// Every column of the payment's hold, and every coin it lists, as stored.
async fn stored(family: &Family) -> (String, Vec<String>) {
    stored_of(family, &family.parent).await
}

/// [`stored`], of the hold of `payment`.
pub(super) async fn stored_of(family: &Family, payment: &str) -> (String, Vec<String>) {
    let pool = family.storage.pool();
    let row = "SELECT json_array(txid, opened_at, road, reason, held_inputs, held_satoshis, \
               ended_at, ended_by) FROM refusal_holds WHERE txid = ?";
    let coins = "SELECT json_array(source_txid, vout, satoshis) FROM refusal_hold_inputs \
                 WHERE txid = ? ORDER BY 1";
    let row = sqlx::query_scalar(row).bind(payment).fetch_one(pool);
    let coins = sqlx::query_scalar(coins).bind(payment).fetch_all(pool);
    (row.await.unwrap(), coins.await.unwrap())
}

/// Whether the hold is watched and lists the coin at `txid`.0: what keeps the
/// coin off for a write that would offer it.
pub(super) async fn watched_coin(family: &Family, txid: &str) -> bool {
    let conn = &mut *family.storage.pool().acquire().await.unwrap();
    let kept = crate::store::refusal_hold::beaten::watched_lists(conn, txid, 0);
    kept.await.unwrap()
}

/// Who finds the competitor's block replaced.
#[derive(Debug, Clone, Copy)]
pub(super) enum By {
    /// The header service's feed.
    Event,
    /// A served pass.
    Pass,
    /// The round before a spend.
    Spend,
}

impl By {
    /// Find it, over `services`.
    pub(super) async fn finds(self, family: &Family, services: &MockWalletServices) {
        match self {
            Self::Event => the_block_is_replaced(family, services, 1).await,
            Self::Pass => family.pass(services, 2, 1).await,
            Self::Spend => before_a_spend(family, services).await,
        }
    }
}

/// A hold of another road a competitor ended at the depth is watched like one
/// of the road `beaten`, and that competitor's block replaced opens it again
/// (#803): the row it was before the end, column by column, and the coins it
/// listed, none of the family's later ones among them. It then waits, and is
/// judged: by the competitor back at the depth, or by our payment's own proof
/// once the other's is let go.
#[tokio::test]
async fn a_replaced_block_opens_a_hold_of_another_road_again_as_it_was() {
    let words = ("failed", "doubleSpend");
    for road in [Road::Daemon, Road::Upgrade] {
        for by in [By::Event, By::Pass, By::Spend] {
            let case = format!("{road:?}, {by:?}");
            let (_dir, family, coins) = never_served(road, words).await;
            let was = stored(&family).await;
            let deep = family.services(BEATEN_AT + 1, false);
            before_a_spend(&family, &deep).await;
            ended(&family, (road, "competitor"), &coins, &case).await;
            assert!(watched_coin(&family, &coins[0].0).await, "{case}");
            assert!(!watched_coin(&family, &family.outside.0).await, "{case}");

            let (markers, _guard) = crate::test_support::Markers::capture();
            by.finds(&family, &replaced(&family, true)).await;
            assert_eq!(stored(&family).await, was, "{case}");
            assert!(coins.iter().all(|(txid, _)| *txid != family.outside.0));
            assert_eq!(family.offered_at(&deep, 2).await, [family.outside.1]);
            let lines = markers.named("refusal_held");
            assert_eq!(lines.len(), 1, "{case}");
            assert_eq!(lines[0].fields["road"], road.as_str(), "{case}");

            // It waits: a header service still on the old block ends nothing.
            assert!(waits_until(&family).await.is_some(), "{case}");
            before_a_spend(&family, &deep).await;
            assert_eq!(stored(&family).await, was, "{case}");
            let below = Verdict::Refused(Refusal::BelowDepth(family.parent.clone()));
            assert_eq!(released(&family, &deep, 2).await, below, "{case}");

            the_wait_is_over(&family).await;
            if matches!(by, By::Pass) {
                set_words(&family, &family.parent, "completed", "completed").await;
                before_a_spend(&family, &replaced(&family, true)).await;
                ended(&family, (road, "proof"), &coins, &case).await;
            } else {
                before_a_spend(&family, &deep).await;
                ended(&family, (road, "competitor"), &coins, &case).await;
            }
        }
    }
}

/// The road `beaten` is opened again as before: its family's coins are listed
/// afresh, one the ended hold did not list among them.
#[tokio::test]
async fn a_replaced_block_opens_a_hold_of_the_road_beaten_with_its_family_listed_afresh() {
    for by in [By::Event, By::Pass, By::Spend] {
        let (family, _) = let_go(Shape::Ours).await;
        let all = listed(&family).await;
        let outside = &family.outside.0;
        assert!(all.iter().any(|(txid, _)| txid == outside));
        let forget = "DELETE FROM refusal_hold_inputs WHERE source_txid = ?";
        super::write(&family.storage, forget, &[outside]).await;
        by.finds(&family, &replaced(&family, true)).await;
        let open = ("beaten".to_string(), None);
        assert_eq!(hold_of(&family.storage, &family.parent).await, open);
        assert_eq!(listed(&family).await, all, "{by:?}");
    }
}
