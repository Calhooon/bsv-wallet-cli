//! The hold of road `beaten` ([`crate::refusal_hold`], its judge
//! [`crate::competitor_depth`]): whatever a coin's `spendable` column reads,
//! nothing a beaten payment's family spent is offered or counted until the
//! competitor is `SPEND_DEPTH` deep; and a payment beaten before this version
//! first opened the store is left as it is.

use bsv_wallet_toolbox::services::mock::{MockErrorKind, MockResponse, MockWalletServices};
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{MonitorStorage, StorageSqlx, WalletServices, WalletStorageProvider};

use super::{write, Family, Shape, BEATEN_AT};
use crate::spend_gate::tests::{assess, opts, UserCoins};
use crate::test_support::coins::storage_for;
use crate::tracker_host::tests::FixedClock;

mod beaten_before;
mod built_on;
mod edges;
mod kinds;
mod no_coin;
mod our_block_replaced;
mod produced;
mod running_wait;
mod second_name;
mod two_writers;
mod unread;

/// What every store's first open under this version writes.
async fn first_open(storage: &StorageSqlx) {
    crate::store::first_open(storage).await.unwrap();
}

/// The clock of a pass, `minutes` from now.
fn clock(minutes: i64) -> FixedClock {
    let at = chrono::Utc::now().timestamp() + minutes * 60;
    FixedClock(u64::try_from(at).unwrap())
}

impl Family {
    /// Both coins that must come back at the depth set spendable, no spender:
    /// what any road, the library's own among them, may leave.
    async fn open_the_columns(&self) {
        for (_, id) in self.coins_owed() {
            sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
                .bind(id)
                .write_on(&self.storage)
                .await
                .unwrap();
        }
    }

    /// The store a library older than the pinned one leaves: the competitor's
    /// name on the request, its proof thrown away.
    async fn forget_the_proof(&self) {
        write(
            &self.storage,
            "DELETE FROM proven_txs WHERE txid = ?",
            &[&self.competitor],
        )
        .await;
    }

    /// One served pass at `depth`, `minutes` from now, then the close step a
    /// person's `tracker-tick` runs: the pass itself ends no hold on a
    /// competitor (`refusal_hold::tests::timed`).
    async fn pass(&self, services: &dyn WalletServices, depth: u32, minutes: i64) {
        self.pass_on(services, depth, &clock(minutes), None).await;
    }

    /// [`Self::pass`] on `clock`, the page of `feed` pulled first when there
    /// is one: the order of a served pass, pull, tick, close step.
    async fn pass_on(
        &self,
        services: &dyn WalletServices,
        depth: u32,
        clock: &FixedClock,
        feed: Option<&mut crate::chain_feed::FeedPuller>,
    ) {
        let tick = opts(depth, true).tick();
        self.pass_with(services, &tick, clock, feed).await;
    }

    /// [`Self::pass_on`] under the options `tick`.
    async fn pass_with(
        &self,
        services: &dyn WalletServices,
        tick: &crate::tracker_host::TickOptions,
        clock: &FixedClock,
        feed: Option<&mut crate::chain_feed::FeedPuller>,
    ) {
        self.timed_with(services, tick, clock, feed).await;
        let now = i64::try_from(clock.0).unwrap();
        crate::refusal_hold::close_ended(&self.storage, services, tick, now)
            .await
            .unwrap();
    }

    /// The served pass alone, as its timer runs it, no person's step after.
    async fn timed_with(
        &self,
        services: &dyn WalletServices,
        tick: &crate::tracker_host::TickOptions,
        clock: &FixedClock,
        feed: Option<&mut crate::chain_feed::FeedPuller>,
    ) {
        let pass = crate::broadcast_reconcile::run_served_pass;
        let ran = pass(&self.storage, services, clock, tick, None, feed).await;
        ran.unwrap();
    }

    /// The output ids the gate offers at `depth`.
    async fn offered_at(&self, services: &MockWalletServices, depth: u32) -> Vec<i64> {
        let coins = UserCoins::new(&self.storage, self.user);
        let read = assess(coins, services, &opts(depth, true), None).await;
        let mut ids: Vec<i64> = read.unwrap().offered.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids
    }

    /// The services with the competitor one block short of the depth of 2,
    /// where nothing of the family is offered.
    async fn held_short(&self) -> MockWalletServices {
        let short = self.services(BEATEN_AT, false);
        assert_eq!(self.offered_at(&short, 2).await, Vec::<i64>::new());
        short
    }

    /// The ids of [`Family::coins_owed`], in order.
    fn owed(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self.coins_owed().iter().map(|(_, id)| *id).collect();
        ids.sort_unstable();
        ids
    }
}

/// How many holds are open.
async fn open_holds(storage: &StorageSqlx) -> usize {
    crate::refusal_hold::open_holds(storage.pool())
        .await
        .unwrap()
        .len()
}

/// The mock with no proof and no bytes of anything, its headers `family`'s.
fn empty_handed(family: &Family, tip: u32) -> MockWalletServices {
    family.services_with(tip, false, crate::tracker_host::tests::proof_answer(None))
}

/// A family live on a store no writer of this version has opened yet.
async fn unopened() -> Family {
    let identity = "02".to_string() + &"ab".repeat(32);
    let (storage, user, basket) = storage_for(&identity).await;
    Family::beside(&storage, (user, basket), Shape::Ours, (0xa1, 0), BEATEN_AT).await
}

/// A store of an older library, opened by this version after the library
/// ended its payment: the competitor's name on the request, its proof thrown
/// away, both coins open. And the user and basket.
async fn beaten_before() -> (Family, (i64, i64)) {
    let identity = "02".to_string() + &"ab".repeat(32);
    let (storage, user, basket) = storage_for(&identity).await;
    let at = (user, basket);
    let old = Family::beside(&storage, at, Shape::Ours, (0xa1, 0), BEATEN_AT).await;
    old.beaten_by_the_library().await;
    old.forget_the_proof().await;
    old.open_the_columns().await;
    first_open(&storage).await;
    (old, at)
}

/// Ruling G. A store of an older library: P's request names its competitor,
/// whose proof was thrown away, and both coins are open. Whether that
/// competitor is deep or is never found, what was offered at the first read
/// is offered after ten passes, and no hold is ever opened. On the same store
/// a payment beaten after the first open is held until the depth.
#[tokio::test]
async fn a_payment_beaten_before_the_first_open_is_left_as_it_is() {
    for depth in [1, 6] {
        for found in [true, false] {
            let (old, _) = beaten_before().await;
            let services = if found {
                old.services(BEATEN_AT + 60, false)
            } else {
                empty_handed(&old, BEATEN_AT + 60)
            };
            let case = format!("depth {depth}, competitor found {found}");
            assert_eq!(old.offered_at(&services, depth).await, old.owed(), "{case}");
            for pass in 0..10 {
                old.pass(&services, depth, pass * 700).await;
            }
            assert_eq!(old.offered_at(&services, depth).await, old.owed(), "{case}");
            assert_eq!(open_holds(&old.storage).await, 0, "{case}");
        }
    }
}

/// The other half of ruling G: beaten after the first open, held until the
/// competitor is at the depth, beside an old payment nothing is held of.
#[tokio::test]
async fn a_payment_beaten_after_the_first_open_is_held_until_the_depth() {
    for depth in [1, 2, 6] {
        let (old, at) = beaten_before().await;
        let storage = old.storage.clone();
        let new = Family::beside(&storage, at, Shape::Ours, (0x51, 10), BEATEN_AT + 1).await;
        new.beaten_by_the_library().await;
        new.open_the_columns().await;
        let services = |tip: u32| {
            let services = new.services(tip, false);
            for (txid, height) in &old.coins {
                services.set_header_for_height(super::header(*height, txid, 0));
            }
            services
        };
        let short = services(BEATEN_AT + depth - 1);
        for pass in 0..3 {
            assert_eq!(new.offered_at(&short, depth).await, old.owed());
            new.pass(&short, depth, pass).await;
        }
        assert_eq!(open_holds(&storage).await, 1);
        let deep = services(BEATEN_AT + depth);
        new.pass(&deep, depth, 5).await;
        let mut all = [old.owed(), new.owed()].concat();
        all.sort_unstable();
        assert_eq!(new.offered_at(&deep, depth).await, all, "depth {depth}");
        assert_eq!(open_holds(&storage).await, 0);
    }
}

/// The competitor took an input that is not ours, and then its block was
/// replaced: our other input and the child's coin stay withheld.
#[tokio::test]
async fn a_strangers_input_taken_withholds_the_family_when_the_block_is_replaced() {
    let family = Family::of(Shape::Foreign).await;
    first_open(&family.storage).await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    family.held_short().await;
    let demoted = family.storage.demote_stale_proof(&family.competitor).await;
    assert!(demoted.unwrap());
    let replaced = family.services(BEATEN_AT + 60, true);
    assert_eq!(family.offered_at(&replaced, 2).await, Vec::<i64>::new());
    family.pass(&replaced, 2, 1).await;
    assert_eq!(family.offered_at(&replaced, 2).await, Vec::<i64>::new());
}

/// The default basket's sum as `balance` counts it.
async fn balance(storage: &StorageSqlx) -> u64 {
    crate::store::refusal_hold::basket_beside_holds(storage.pool())
        .await
        .unwrap()
}

/// Every road that may set a coin of the family spendable while the
/// competitor is one block short: whatever the column reads after it, the gate
/// offers nothing and the balance does not move.
#[tokio::test]
async fn no_road_moves_the_offer_or_the_balance_before_the_depth() {
    for road in ["review", "unfail", "sweep", "follow-up", "columns"] {
        for shape in [Shape::Ours, Shape::Foreign, Shape::Received] {
            let family = Family::of(shape).await;
            let storage = &family.storage;
            first_open(storage).await;
            family.beaten_by_the_library().await;
            let short = family.services(BEATEN_AT, false);
            family.pass(&short, 2, 0).await;
            let before = balance(storage).await;
            write(
                storage,
                "UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 minute')",
                &[],
            )
            .await;
            storage.set_services(std::sync::Arc::new(family.services(BEATEN_AT, false)));
            match road {
                "review" => drop(storage.review_status().await.unwrap()),
                "unfail" => storage.un_fail().await.unwrap(),
                "sweep" => family.sweep(&short).await,
                "follow-up" => {
                    for txid in [&family.parent, &family.child] {
                        let _ = crate::server::broadcast_follow_up::retire_rejected_broadcast(
                            storage, &short, txid,
                        )
                        .await;
                    }
                }
                _ => family.open_the_columns().await,
            }
            let case = format!("{road}, {shape:?}");
            assert_eq!(balance(storage).await, before, "{case}: the balance moved");
            assert_eq!(
                family.offered_at(&short, 2).await,
                Vec::<i64>::new(),
                "{case}"
            );
        }
    }
}

/// A family of `shape` the wallet library ended, its coins' columns open.
async fn beaten(shape: Shape) -> Family {
    let family = Family::of(shape).await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    family
}

/// A family of `shape` whose hold ended with the competitor two blocks deep,
/// its coins offered again; the services that said so.
async fn let_go(shape: Shape) -> (Family, MockWalletServices) {
    let family = beaten(shape).await;
    let deep = family.services(BEATEN_AT + 1, false);
    family.pass(&deep, 2, 0).await;
    assert_eq!(
        family.offered_at(&deep, 2).await,
        family.owed(),
        "{shape:?}"
    );
    assert_eq!(open_holds(&family.storage).await, 0);
    (family, deep)
}

/// When the stored verdict of the payment says it is looked at next: none
/// with no wait. The verdict keeps it as a number.
async fn waits_until(family: &Family) -> Option<i64> {
    let sql = "SELECT verdict ->> '$.nextAt', json_type(verdict, '$.nextAt') \
               FROM tracker_states WHERE txid = ?";
    let query = sqlx::query_as(sql).bind(&family.parent);
    let (at, kind): (Option<i64>, Option<String>) =
        query.fetch_one(family.storage.pool()).await.unwrap();
    assert_eq!(kind.is_some_and(|kind| kind == "integer"), at.is_some());
    at
}

/// The feed's event that the competitor's block was replaced, as its page
/// carries it.
fn block_replaced(family: &Family) -> serde_json::Value {
    use crate::tracker_host::tests::event_header;
    let old = event_header(BEATEN_AT, &"aa".repeat(32), &family.competitor);
    let new = event_header(BEATEN_AT, &"bb".repeat(32), &"0d".repeat(32));
    serde_json::json!({
        "v": 1, "kind": "reorg", "forkHeight": BEATEN_AT, "depth": 1,
        "deactivatedHeaders": [old], "newTip": new,
    })
}

/// [`block_replaced`], delivered over `services`, `minutes` from now.
async fn the_block_is_replaced(family: &Family, services: &MockWalletServices, minutes: i64) {
    let envelope = block_replaced(family);
    let event = bsv_tracker::decode_envelope(&serde_json::to_vec(&envelope).unwrap()).unwrap();
    let (storage, tick) = (&family.storage, opts(2, true).tick());
    let at = clock(minutes);
    crate::tracker_host::deliver_chain_event(storage, services, &at, &tick, 7, event)
        .await
        .unwrap();
}

/// The pass finds the competitor's block replaced and opens the hold it ended;
/// the feed's event for the same block arrives a minute after it. The hold was
/// opened once and is as the pass left it, the payment keeps its word, and the
/// wait the pass started ends when it did: the event does not start it again.
#[tokio::test]
async fn an_event_after_the_pass_opened_the_hold_leaves_it_as_it_is() {
    for shape in [Shape::Ours, Shape::Foreign, Shape::Received] {
        let (family, _) = let_go(shape).await;
        let replaced = family.services(BEATEN_AT + 60, true);
        let (markers, _guard) = crate::test_support::Markers::capture();
        family.pass(&replaced, 2, 1).await;
        let read = || async {
            let holds: Vec<String> = sqlx::query_scalar(
                "SELECT json_array(txid, road, reason, held_inputs, opened_at, ended_at, ended_by) \
                 FROM refusal_holds ORDER BY txid",
            )
            .fetch_all(family.storage.pool())
            .await
            .unwrap();
            (holds, family.word().await, waits_until(&family).await)
        };
        let was = read().await;
        assert!(was.2.is_some(), "{shape:?}: the pass started a wait");
        assert_eq!(open_holds(&family.storage).await, 1, "{shape:?}");
        the_block_is_replaced(&family, &replaced, 2).await;
        assert_eq!(read().await, was, "{shape:?}");
        assert_eq!(markers.named("refusal_held").len(), 1, "{shape:?}");
    }
}

/// The competitor's block is replaced after the hold ended: by the header
/// service's feed, and by the ring of tips a wallet with no feed keeps, the
/// same hold opens again, and a header service still on the old block does not
/// end it.
#[tokio::test]
async fn a_replaced_block_opens_the_hold_again_by_the_feed_and_by_the_ring() {
    for feed in [true, false] {
        for shape in [Shape::Ours, Shape::Foreign, Shape::Received] {
            let (family, deep) = let_go(shape).await;
            let replaced = family.services(BEATEN_AT + 60, true);
            if feed {
                the_block_is_replaced(&family, &replaced, 1).await;
            } else {
                family.pass(&replaced, 2, 1).await;
            }
            let case = format!("feed {feed}, {shape:?}");
            assert_eq!(open_holds(&family.storage).await, 1, "{case}");
            assert_eq!(
                family.offered_at(&deep, 2).await,
                Vec::<i64>::new(),
                "{case}"
            );
            // A header service that has not seen the change says it is deep.
            crate::refusal_hold::close_ended(
                &family.storage,
                &deep,
                &opts(2, true).tick(),
                chrono::Utc::now().timestamp() + 120,
            )
            .await
            .unwrap();
            assert_eq!(
                open_holds(&family.storage).await,
                1,
                "{case}: the old block"
            );
        }
    }
}

/// Ruling A. The competitor is asked for sixteen times and never found: under
/// `hold` the asking stops, one line at warn says so, and the hold stays open;
/// under `release` it ends there, and not one ask sooner.
#[tokio::test]
async fn a_competitor_never_found_ends_the_hold_under_release_alone() {
    use crate::config::RefusedPaymentCoins;
    for refused_coins in [RefusedPaymentCoins::Hold, RefusedPaymentCoins::Release] {
        let family = Family::of(Shape::Ours).await;
        family.beaten_by_the_library().await;
        family.forget_the_proof().await;
        family.open_the_columns().await;
        let services = empty_handed(&family, BEATEN_AT + 60);
        let tick = crate::tracker_host::TickOptions {
            refused_coins,
            ..opts(2, true).tick()
        };
        let (markers, _guard) = crate::test_support::Markers::capture();
        let mut now = chrono::Utc::now().timestamp();
        for ask in 1..=20 {
            let close = crate::refusal_hold::close_ended(&family.storage, &services, &tick, now);
            close.await.unwrap();
            let asked = services.call_count("get_merkle_path");
            assert_eq!(asked, ask.min(16), "{refused_coins:?}");
            let open = ask < 16 || refused_coins == RefusedPaymentCoins::Hold;
            assert_eq!(
                open_holds(&family.storage).await,
                usize::from(open),
                "ask {ask}"
            );
            let offered = if open { vec![] } else { family.owed() };
            assert_eq!(family.offered_at(&services, 2).await, offered, "ask {ask}");
            now += 600 * 65;
        }
        assert_eq!(markers.named("beaten_competitor_never_found").len(), 1);
    }
}

/// `release-held --execute` on `family`'s payment at `now`.
async fn release(
    family: &Family,
    services: &MockWalletServices,
    now: i64,
) -> crate::refusal_hold::release::Verdict {
    release_of(family, &family.parent, services, now).await
}

/// `release-held --execute` on `payment` of `family`'s store. The verifier's
/// loopback port has no listener: an ask of it would refuse `not_absent`.
async fn release_of(
    family: &Family,
    payment: &str,
    services: &MockWalletServices,
    now: i64,
) -> crate::refusal_hold::release::Verdict {
    let nowhere = "http://127.0.0.1:1";
    let verifier =
        crate::broadcast_verify::BroadcastVerifier::explicit(true, nowhere, Some(nowhere));
    let tick = opts(2, true).tick();
    let releaser = crate::refusal_hold::release::Releaser {
        storage: &family.storage,
        services,
        verifier: &verifier,
        tick: &tick,
        absence_minutes: 30,
    };
    releaser.release(payment, now).await.unwrap()
}

/// Ruling B. `release-held` of a beaten payment: refused `below_depth` while
/// the competitor's proof stands short of the depth, `not_answered` while no
/// ask for one was answered, and the operator's to do once an ask found none;
/// it then stays released.
#[tokio::test]
async fn release_held_frees_a_beaten_payment_only_when_no_proof_stands() {
    use crate::refusal_hold::release::{Refusal, Verdict};
    let refused = |verdict: Verdict| match verdict {
        Verdict::Refused(refusal) => refusal,
        other => panic!("{other:?}"),
    };
    let family = beaten(Shape::Ours).await;
    let short = family.held_short().await;
    let now = chrono::Utc::now().timestamp();
    let said = refused(release(&family, &short, now).await);
    assert_eq!(said, Refusal::BelowDepth(family.parent.clone()));
    assert_eq!(said.code(), "below_depth");

    // Its block is replaced, and nothing has the competitor any more.
    let demoted = family.storage.demote_stale_proof(&family.competitor).await;
    assert!(demoted.unwrap());
    let faulty = family.services_with(
        BEATEN_AT + 60,
        true,
        MockResponse::Error(MockErrorKind::ServiceError, "down".to_string()),
    );
    let said = refused(release(&family, &faulty, now + 60).await);
    assert_eq!((said.code(), &said), ("not_answered", &Refusal::NotAsked));
    assert_eq!(family.offered_at(&faulty, 2).await, Vec::<i64>::new());

    let gone = family.services_with(
        BEATEN_AT + 60,
        true,
        crate::tracker_host::tests::proof_answer(None),
    );
    let verdict = release(&family, &gone, now + 700).await;
    assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
    for minutes in [15, 700] {
        assert_eq!(family.offered_at(&gone, 2).await, family.owed());
        family.pass(&gone, 2, minutes).await;
    }
    assert_eq!(open_holds(&family.storage).await, 0);
}

/// Ruling C. A spending command with no daemon looks once at the beaten
/// payments' holds before its gate reads: at the depth their coins are
/// offered; short of it, or when nothing answers, the holds stand.
#[tokio::test]
async fn a_spending_command_looks_once_at_the_beaten_holds_before_its_gate() {
    let family = beaten(Shape::Ours).await;
    let tick = opts(2, true).tick();
    let short = family.services(BEATEN_AT, false);
    let silent = family.services(BEATEN_AT + 1, false);
    silent.set_tip_unavailable();
    for services in [&short, &silent] {
        crate::spend_gate::heal_before_spend(&family.storage, services, &tick).await;
        assert_eq!(open_holds(&family.storage).await, 1);
        assert_eq!(family.offered_at(&short, 2).await, Vec::<i64>::new());
    }
    let deep = family.services(BEATEN_AT + 1, false);
    crate::spend_gate::heal_before_spend(&family.storage, &deep, &tick).await;
    assert_eq!(family.offered_at(&deep, 2).await, family.owed());
}

/// Ruling D. The sums keep the two kinds apart and count a coin that two
/// holds list once, as beaten; `satoshis` leaves both out.
#[tokio::test]
async fn the_sums_count_a_coin_two_holds_list_once() {
    let family = Family::of(Shape::Ours).await;
    let before = balance(&family.storage).await;
    // C is refused and held for its own reason, and then P is beaten.
    crate::test_support::holds::hold_open(&family.storage, &family.child).await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    family.held_short().await;
    let sums = crate::store::refusal_hold::beaten::sums(family.storage.pool()).await;
    let sums = sums.unwrap();
    // 6,000 beside the coin the competitor took, and C's outside 7,000.
    assert_eq!(sums.beaten, (1, 13_000), "{sums:?}");
    assert_eq!(sums.refused.0, 1, "{sums:?}");
    assert_eq!(sums.all().1, sums.beaten.1 + sums.refused.1);
    assert!(
        sums.refused.1 <= 900,
        "only P's change is C's alone: {sums:?}"
    );
    assert!(balance(&family.storage).await <= before);
}

/// The served follow-up on a payment that was beaten: the library keeps the
/// word `doubleSpend` (#944), and when the follow-up is the first to act after
/// it the family is held all the same.
#[tokio::test]
async fn the_follow_up_does_not_hide_a_beaten_family() {
    let family = Family::of(Shape::Ours).await;
    family.beaten_by_the_library().await;
    let short = family.services(BEATEN_AT, false);
    let _ = crate::server::broadcast_follow_up::retire_rejected_broadcast(
        &family.storage,
        &short,
        &family.parent,
    )
    .await;
    let words = family.words(&family.parent).await;
    assert_eq!(words, ("failed".into(), "doubleSpend".into()), "kept");
    family.open_the_columns().await;
    assert_eq!(family.offered_at(&short, 2).await, Vec::<i64>::new());
    let deep = family.services(BEATEN_AT + 1, false);
    family.pass(&deep, 2, 1).await;
    assert_eq!(family.offered_at(&deep, 2).await, family.owed());
}

/// The competitor's block is replaced, and the pass that finds it is stopped by
/// a fault above it, while it proves another payment in the block of the new
/// chain between: the next pass opens the hold again all the same (#799).
#[tokio::test]
async fn a_payment_proven_over_the_replaced_block_does_not_keep_the_hold_ended() {
    use crate::test_support::fixture_named;
    use crate::test_support::slow_headers::SlowHeaders;
    use crate::tracker_host::tests::{header_with_hash, proven_coin};
    let (family, _) = let_go(Shape::Ours).await;
    let (between, above) = (fixture_named("between"), fixture_named("above"));
    let none = "DELETE FROM tracker_meta WHERE key = 'tips'";
    super::write(&family.storage, none, &[]).await;
    family
        .track(&family.services(BEATEN_AT - 1, false), 1)
        .await;
    proven_coin(&family.storage, family.user, &above, BEATEN_AT + 2, 700).await;
    let old = family.services(BEATEN_AT + 3, false);
    old.set_header_for_height(header_with_hash(BEATEN_AT + 2, &above, 0));
    for _ in 0..2 {
        family.track(&old, 1).await;
    }
    let ring = crate::tracker_host::ring_heights(&family.storage).await;
    assert_eq!(ring, [BEATEN_AT - 1, BEATEN_AT + 3]);

    let new = || {
        let services = family.services(BEATEN_AT + 4, true);
        services.set_header_for_height(header_with_hash(BEATEN_AT + 1, &between, 1));
        services
    };
    proven_coin(&family.storage, family.user, &between, BEATEN_AT + 1, 700).await;
    let stopped = SlowHeaders::silent_at(new(), &[BEATEN_AT + 2]);
    family.track(&stopped, 2).await;
    assert_eq!(open_holds(&family.storage).await, 0, "not looked at yet");
    family.track(&new(), 3).await;
    assert_eq!(open_holds(&family.storage).await, 1);
}
