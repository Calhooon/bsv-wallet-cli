//! A refused payment C built on a payment P of ours, with a hold of its own
//! that lists a coin X of ours from outside P's family (#818). The competitor
//! that beat P ends C's hold with P's at the depth; its block replaced, C can
//! be mined again, so every hold it ended is open again, whatever road P's own
//! is on and whoever ended that. C's row keeps no competitor: what C spends
//! says which one ended its hold. On a store in a file.

use bsv_wallet_toolbox::services::mock::MockWalletServices;

use super::beaten_before::{held_before_with, replaced, stored_of, watched_coin, By};
use super::edges::{hold_of, set_words};
use super::our_block_replaced::the_wait_is_over;
use super::running_wait::replaced_at;
use super::two_writers::proof_kept;
use super::unread::file_family;
use super::{empty_handed, first_open, release_of, waits_until, Family, Shape, BEATEN_AT};
use crate::config::RefusedPaymentCoins;
use crate::refusal_hold::release::{Refusal, Verdict};
use crate::refusal_hold::Road;
use crate::test_support::coins::mined_coin;
use crate::test_support::{p2pkh, raw_tx, txid_of};

/// What P's own hold is when the competitor ends C's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parent {
    /// P was beaten before the first open, its hold on the road it had.
    Before(Road),
    /// The same, and P had no hold at all.
    Bare,
    /// The same as [`Self::Before`], and the operator released the hold with
    /// an earlier version.
    Released,
    /// P was beaten after the first open: its hold lists its whole family.
    Beaten,
}

const PARENTS: [Parent; 5] = [
    Parent::Before(Road::Daemon),
    Parent::Before(Road::Upgrade),
    Parent::Bare,
    Parent::Released,
    Parent::Beaten,
];

/// The road of C's hold and what ended it.
async fn childs(family: &Family) -> (String, Option<String>) {
    hold_of(&family.storage, &family.child).await
}

/// C's hold ended on the road it was opened by.
fn ended_by(by: &str) -> (String, Option<String>) {
    ("daemon".to_string(), Some(by.to_string()))
}

/// A served pass at each of `minutes`, over `services`.
async fn passes(family: &Family, services: &MockWalletServices, minutes: [i64; 2]) {
    for at in minutes {
        family.pass(services, 2, at).await;
    }
}

/// P held as `parent`, C's hold open beside it, and its row as stored.
async fn held(parent: Parent) -> (tempfile::TempDir, Family, (String, Vec<String>)) {
    let (dir, family) = match parent {
        Parent::Before(road) => {
            let (dir, family, _) = held_before_with(road, true).await;
            (dir, family)
        }
        Parent::Released => {
            let (dir, family, _) = held_before_with(Road::Daemon, true).await;
            // No proof of the competitor is found when the operator asks.
            family.forget_the_proof().await;
            let nothing = empty_handed(&family, BEATEN_AT + 60);
            let now = chrono::Utc::now().timestamp();
            // Refused while C is held; an earlier version did not ask, and left
            // the hold of P ended under C's.
            let said = release_of(&family, &family.parent, &nothing, now).await;
            let above = Refusal::MayBeMinedAbove(family.child.clone());
            assert!(
                matches!(&said, Verdict::Refused(why) if *why == above),
                "{said:?}"
            );
            let release = crate::store::refusal_hold::end_by_operator;
            let ended = release(&family.storage, &family.parent, now, true).await;
            assert!(ended.unwrap());
            the_wait_is_over(&family).await;
            (dir, family)
        }
        Parent::Bare => {
            let (dir, family) = file_family().await;
            let none = "DELETE FROM refusal_hold_meta";
            super::write(&family.storage, none, &[]).await;
            family.beaten_with_its_child_held().await;
            first_open(&family.storage).await;
            (dir, family)
        }
        Parent::Beaten => {
            let (dir, family) = file_family().await;
            family.beaten_with_its_child_held().await;
            (dir, family)
        }
    };
    assert_eq!(childs(&family).await, ("daemon".to_string(), None));
    let was = stored_of(&family, &family.child).await;
    (dir, family, was)
}

/// [`held`], and then the competitor at the depth: no hold is open, X is
/// offered, and nothing that would turn X on passes the watch.
async fn let_go_with(parent: Parent) -> (tempfile::TempDir, Family, (String, Vec<String>)) {
    let (dir, family, was) = Box::pin(held(parent)).await;
    let deep = family.services(BEATEN_AT + 1, false);
    passes(&family, &deep, [0, 1]).await;
    offered_again(&family, parent).await;
    assert!(watched_coin(&family, &family.outside.0).await, "{parent:?}");
    (dir, family, was)
}

/// No hold is open, C's ended by the competitor, and the gate offers X.
async fn offered_again(family: &Family, parent: Parent) {
    assert_eq!(super::open_holds(&family.storage).await, 0, "{parent:?}");
    assert_eq!(childs(family).await, ended_by("competitor"), "{parent:?}");
    let deep = family.services(BEATEN_AT + 1, false);
    assert_eq!(family.offered_at(&deep, 2).await, family.owed());
}

/// C's hold is the row it `was` before its end and the gate does not offer X.
async fn held_as_it(was: &(String, Vec<String>), family: &Family, case: &str) {
    assert_eq!(stored_of(family, &family.child).await, *was, "{case}");
    let deep = family.services(BEATEN_AT + 1, false);
    let offered = family.offered_at(&deep, 2).await;
    assert!(!offered.contains(&family.outside.1), "{case}: {offered:?}");
}

/// The block replaced opens C's hold again as it was, found by the feed, by a
/// pass or by the round before a spend; P's own is open too, unless there was
/// none or the operator released it. A header service still on the old block
/// ends neither in the wait; after it, the competitor at the depth ends both.
#[tokio::test]
async fn a_replaced_block_opens_the_childs_hold_again_as_it_was() {
    for parent in PARENTS {
        for by in [By::Event, By::Pass, By::Spend] {
            let case = format!("{parent:?}, {by:?}");
            let (_dir, family, was) = Box::pin(let_go_with(parent)).await;
            let ended = hold_of(&family.storage, &family.parent).await;
            let (markers, _guard) = crate::test_support::Markers::capture();
            by.finds(&family, &replaced(&family, true)).await;
            held_as_it(&was, &family, &case).await;

            let own = !matches!(parent, Parent::Bare | Parent::Released);
            let now = hold_of(&family.storage, &family.parent).await;
            let expected = if own { None } else { ended.1.clone() };
            assert_eq!(now, (ended.0, expected), "{case}");
            let lines = markers.named("refusal_held");
            assert_eq!(lines.len(), 1 + usize::from(own), "{case}");

            assert!(waits_until(&family).await.is_some(), "{case}");
            let deep = family.services(BEATEN_AT + 1, false);
            passes(&family, &deep, [2, 3]).await;
            held_as_it(&was, &family, &case).await;

            the_wait_is_over(&family).await;
            passes(&family, &deep, [4, 5]).await;
            offered_again(&family, parent).await;
        }
    }
}

/// The block replaced and the proof let go, and then P is proven after all: C
/// is no longer built on a beaten payment and is judged on its own. Its hold
/// stays, and ends by its own proof.
#[tokio::test]
async fn once_the_parent_is_proven_the_childs_hold_waits_for_its_own_end() {
    for parent in PARENTS {
        let case = format!("{parent:?}");
        let (_dir, family, was) = Box::pin(let_go_with(parent)).await;
        let gone = replaced(&family, true);
        passes(&family, &gone, [2, 13]).await;
        assert!(!proof_kept(&family).await, "{case}");
        held_as_it(&was, &family, &case).await;

        set_words(&family, &family.parent, "completed", "completed").await;
        passes(&family, &gone, [40, 41]).await;
        held_as_it(&was, &family, &case).await;
        let (_, own) = hold_of(&family.storage, &family.parent).await;
        assert!(own.is_some(), "{case}: P's own hold is ended");

        set_words(&family, &family.child, "completed", "completed").await;
        family.pass(&gone, 2, 42).await;
        assert_eq!(childs(&family).await, ended_by("proof"), "{case}");
    }
}

/// The operator released C's hold: a replaced block does not open it. Only C
/// alive again does, by the close step's own rule for a released hold.
#[tokio::test]
async fn a_childs_hold_the_operator_released_is_not_opened_by_a_replaced_block() {
    let (_dir, family, _) = Box::pin(held(Parent::Before(Road::Daemon))).await;
    let now = chrono::Utc::now().timestamp();
    let release = crate::store::refusal_hold::end_by_operator;
    let released = release(&family.storage, &family.child, now, true).await;
    assert!(released.unwrap());
    passes(&family, &family.services(BEATEN_AT + 1, false), [0, 1]).await;
    let gone = replaced(&family, true);
    passes(&family, &gone, [2, 3]).await;
    let open = ("daemon".to_string(), None);
    assert_eq!(hold_of(&family.storage, &family.parent).await, open);
    assert_eq!(childs(&family).await, ended_by("operator"));

    set_words(&family, &family.child, "sending", "sending").await;
    family.pass(&gone, 2, 4).await;
    assert_eq!(childs(&family).await, open);
}

/// A hold found ended beside a wait already stored ended by another
/// competitor, so the same replaced block, told again, does not open it again:
/// no two of them open and end one hold in turn. The write that lets the proof
/// go opens it whatever the wait, and so does a block replaced after a look.
#[tokio::test]
async fn a_replaced_block_told_again_opens_a_childs_hold_once() {
    let (_dir, family, was) = Box::pin(let_go_with(Parent::Released)).await;
    let t0 = chrono::Utc::now().timestamp();
    let child = std::slice::from_ref(&family.child);
    assert_eq!(replaced_at(&family, t0).await, child);
    let end_it = || async {
        let end = crate::store::refusal_hold::end_hold;
        let ended = end(&family.storage, &family.child, "competitor", t0).await;
        assert!(ended.unwrap());
    };
    end_it().await;
    for minute in 1..=20 {
        let told = replaced_at(&family, t0 + minute * 60).await;
        assert_eq!(told, Vec::<String>::new(), "minute {minute}");
        By::Spend.finds(&family, &replaced(&family, true)).await;
        assert_eq!(childs(&family).await, ended_by("competitor"));
    }
    the_wait_is_over(&family).await;
    assert_eq!(replaced_at(&family, t0 + 1_300).await, child);
    held_as_it(&was, &family, "after a look").await;

    end_it().await;
    let kept = crate::tracker_host::beaten::read(&family.storage, &family.parent).await;
    let kept = kept.unwrap();
    let mut gone = kept.clone();
    gone.proof = None;
    let services = replaced(&family, true);
    let mut headers = crate::tracker_host::HeaderSnapshot::take(&services, []).await;
    let (tick, at) = (crate::spend_gate::tests::opts(2, true).tick(), 1);
    let rows = (&kept, &gone);
    let keep = crate::tracker_host::beaten::keep(
        &family.storage,
        &services,
        &mut headers,
        &tick,
        &family.parent,
        rows,
        at,
    );
    assert!(keep.await.unwrap());
    held_as_it(&was, &family, "let go").await;
}

/// D, a refused payment of ours with a coin of its own, built on two beaten
/// payments: it spends an output of each one's child.
struct BuiltOnTwo {
    _dir: tempfile::TempDir,
    parents: [Family; 2],
    built: String,
    /// D's own coin.
    coin: (String, i64),
}

impl BuiltOnTwo {
    /// Both parents beaten and D's hold open. Another payment stands between
    /// D and the child of the parent `farther`, which is one step farther up.
    async fn held(farther: Option<usize>) -> Self {
        let (dir, one) = file_family().await;
        let storage = one.storage.clone();
        let basket: i64 = sqlx::query_scalar("SELECT basket_id FROM outputs WHERE output_id = ?")
            .bind(one.outside.1)
            .fetch_one(storage.pool())
            .await
            .unwrap();
        let at = (one.user, basket);
        let two = Family::beside(&storage, at, Shape::Ours, (0x51, 10), BEATEN_AT + 1).await;
        let payment = super::super::payment;
        let (mut sources, mut spends, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        for (n, family) in [&one, &two].into_iter().enumerate() {
            let change = "SELECT output_id FROM outputs WHERE txid = ?";
            let change = sqlx::query_scalar(change).bind(&family.child);
            let mut source = family.child.clone();
            let mut spent: i64 = change.fetch_one(storage.pool()).await.unwrap();
            if farther == Some(n) {
                let raw = raw_tx(&[(&source, 0)], &[(750, p2pkh([5; 20]))]);
                spent = payment(&storage, at, &raw, true, &[spent]).await;
                source = txid_of(&raw);
                failed.push(source.clone());
            }
            sources.push(source);
            spends.push(spent);
        }
        let coin = mined_coin(&storage, at, 0x61, 8_000, 904).await;
        spends.push(coin.1);
        let inputs = [(&*sources[0], 0), (&*sources[1], 0), (&*coin.0, 0)];
        let raw = raw_tx(&inputs, &[(700, p2pkh([4; 20]))]);
        payment(&storage, at, &raw, true, &spends).await;
        let built = txid_of(&raw);
        crate::test_support::holds::hold_open(&storage, &built).await;
        one.beaten_by_the_library().await;
        two.beaten_by_the_library().await;
        failed.push(built.clone());
        for txid in &failed {
            set_words(&one, txid, "failed", "invalid").await;
        }
        let open = "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE txid = ?";
        super::write(&storage, open, &[&coin.0]).await;
        Self {
            _dir: dir,
            parents: [one, two],
            built,
            coin,
        }
    }

    /// Both competitors at the depth, or the block of the parent `replaced`'s
    /// gone and its transaction found nowhere.
    fn services(&self, replaced: Option<usize>) -> MockWalletServices {
        let n = replaced.unwrap_or(1);
        let services = self.parents[n].services(BEATEN_AT + 5, replaced.is_some());
        let other = &self.parents[1 - n];
        for (txid, height) in &other.coins {
            services.set_header_for_height(super::super::header(*height, txid, 0));
        }
        services.set_header_for_height(super::super::header(904, &self.coin.0, 0));
        let theirs = super::super::header_with_hash(other.beaten_at, &other.competitor, 0);
        services.set_header_for_height(theirs);
        services
    }

    /// The parent whose competitor is looked at first: the nearer, or the
    /// first by txid.
    fn first(&self, farther: Option<usize>) -> &str {
        let [one, two] = [0, 1].map(|n| self.parents[n].parent.as_str());
        match farther {
            Some(0) => two,
            Some(_) => one,
            None => one.min(two),
        }
    }

    /// The proof of the competitor of `parent` was never found: asked for as
    /// often as it is, and none on record.
    async fn never_found(&self, parent: &Family) {
        parent.forget_the_proof().await;
        let sql = "UPDATE tracker_states SET verdict = \
                   json_set(verdict, '$.proof', json('null'), '$.asks', 16) WHERE txid = ?";
        super::write(&parent.storage, sql, &[&parent.parent]).await;
    }
}

/// Both competitors at the depth: the hold of D is ended by the nearer, or by
/// the first by txid. Then the block of the parent `replaced` is, and its
/// competitor never found again, while the other parent's proof stands, or
/// under `release` was never found. The words D's hold comes to rest with, and
/// whether its coin is offered.
async fn comes_to_rest(
    (farther, replaced): (Option<usize>, usize),
    refused_coins: RefusedPaymentCoins,
    released: bool,
) -> ((String, Option<String>), bool) {
    let two = BuiltOnTwo::held(farther).await;
    let gone = &two.parents[replaced];
    let storage = &gone.storage;
    if released {
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::beaten::open(storage, now)
            .await
            .unwrap();
        let release = crate::store::refusal_hold::end_by_operator;
        assert!(release(storage, &gone.parent, now, true).await.unwrap());
    }
    let (markers, _guard) = crate::test_support::Markers::capture();
    passes(gone, &two.services(None), [0, 1]).await;
    assert_eq!(hold_of(storage, &two.built).await, ended_by("competitor"));
    let ends = markers.named("refusal_hold_ended");
    let by = ends.iter().find(|line| line.fields["txid"] == two.built);
    assert_eq!(by.unwrap().fields["root"], two.first(farther));
    if refused_coins == RefusedPaymentCoins::Release {
        two.never_found(&two.parents[1 - replaced]).await;
    }

    let services = two.services(Some(replaced));
    let tick = crate::tracker_host::TickOptions {
        refused_coins,
        ..crate::spend_gate::tests::opts(2, true).tick()
    };
    for minute in 2..40 {
        let at = super::clock(minute);
        gone.pass_with(&services, &tick, &at, None).await;
    }
    let opened = markers.named("refusal_held");
    let times = opened
        .iter()
        .filter(|line| line.fields["txid"] == two.built);
    let times = times.count();
    assert!((1..=2).contains(&times), "opened again {times} times");
    let offered = gone.offered_at(&services, 2).await;
    let rests = hold_of(storage, &two.built).await;
    (rests, offered.contains(&two.coin.1))
}

/// D is built on two beaten payments, and the block of one's competitor is
/// replaced for good. The other still says that D cannot be mined: D's hold
/// comes to rest ended (by the setting, where no proof of that one was found),
/// whichever parent is replaced, whichever is nearer, and
/// whether the replaced one's own hold is open again or the operator released
/// it. D's coin is then offered, unless that open hold lists it too: it keeps
/// every coin spent by what is built on its payment.
#[tokio::test]
async fn a_hold_under_two_beaten_payments_comes_to_rest() {
    use RefusedPaymentCoins::{Hold, Release};
    let mut wrong = Vec::new();
    for farther in [None, Some(0), Some(1)] {
        for replaced in [0, 1] {
            for (coins, released) in [(Hold, false), (Hold, true), (Release, false)] {
                let rests = Box::pin(comes_to_rest((farther, replaced), coins, released)).await;
                // Of the other's competitor no proof was found: the setting's end.
                let by = match coins {
                    Hold => "competitor",
                    Release => "operator",
                };
                if rests != (ended_by(by), released) {
                    wrong.push(format!(
                        "farther {farther:?}, replaced {replaced}, {coins:?}, \
                         released {released}: {rests:?}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} of 18: {wrong:#?}", wrong.len());
}

/// C has a competitor of its own, its proof kept on C's row and its block not
/// the one replaced: that one ended C's hold, and P's opens it not.
#[tokio::test]
async fn a_childs_hold_its_own_competitor_ended_is_left_to_that_one() {
    let (_dir, family, _) = Box::pin(let_go_with(Parent::Before(Road::Daemon))).await;
    super::write(
        &family.storage,
        "INSERT INTO tracker_states (txid, word, verdict) \
         SELECT ?1, 'conflicted', json_set(verdict, '$.proof.height', 900) \
         FROM tracker_states WHERE txid = ?2 \
         ON CONFLICT(txid) DO UPDATE SET word = excluded.word, verdict = excluded.verdict",
        &[&family.child, &family.parent],
    )
    .await;
    let now = chrono::Utc::now().timestamp();
    let told = replaced_at(&family, now).await;
    assert_eq!(told, std::slice::from_ref(&family.parent));
    assert_eq!(childs(&family).await, ended_by("competitor"));
}
