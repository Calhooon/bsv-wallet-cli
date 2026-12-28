//! `cleanup-abandoned --execute` on a payment another transaction beat, and
//! the competitor's block replaced after it: the competitor is judged as every
//! beaten payment's is (`crate::competitor_depth`), its proof kept on the
//! payment's row, so the hold the command ended opens again.
//!
//! Real SQLite, real bytes and the toolbox's mock services; nothing reaches
//! the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;
use bsv_wallet_toolbox::WriteOne;

use super::cleanup_depth::{header, proof_of, BEATEN_AT};
use super::release_held::snapshot;
use crate::broadcast_reconcile::{retire_never_announced, run_sweep, Guarded, RetireAct};
use crate::broadcast_verify::{BroadcastVerification, PresenceReport};
use crate::commands::cleanup_abandoned::{reconcile_with, InputSpend, ReconcileReport};
use crate::config::RefusedPaymentCoins;
use crate::refusal_hold::{Holding, HoldingAt, Road};
use crate::spend_gate::{assess, GateOptions, UserCoins};
use crate::test_support::coins::{coin, mined_coin, storage_for_named};
use crate::test_support::holds::competitor_known;
use crate::test_support::posts::contends_on_record;
use crate::test_support::{p2pkh, raw_tx, txid_of};
use crate::tracker_host::TickOptions;

mod built_on;
mod every_road;
mod upgraded;

/// The blocks of the wallet's three coins.
const COINS_AT: [u32; 3] = [901, 902, 903];

/// A payment P over two coins of ours, a payment C built on P that spends a
/// third, and the transaction that takes P's first coin, or both.
pub(super) struct Beaten {
    pub(super) storage: StorageSqlx,
    user: i64,
    /// Our three coins: the one the competitor takes, P's other, C's.
    pub(super) coins: Vec<(String, i64)>,
    parent: String,
    child: String,
    competitor: String,
    competitor_raw: Vec<u8>,
}

/// `SPEND_DEPTH` 2.
pub(super) fn tick() -> TickOptions {
    TickOptions {
        spend_depth: 2,
        ..TickOptions::default()
    }
}

impl Beaten {
    /// P and C signed and taken by no broadcaster, the competitor known to
    /// nobody yet; `held`, P is held as refused.
    pub(super) async fn new(held: bool) -> Self {
        Self::over(held, 1).await
    }

    /// [`Self::new`], the competitor taking the first `taken` coins of P.
    async fn over(held: bool, taken: usize) -> Self {
        let identity = "02".to_string() + &"ab".repeat(32);
        Self::owned_by(&identity, held, taken).await
    }

    /// [`Self::over`], the store `identity`'s.
    async fn owned_by(identity: &str, held: bool, taken: usize) -> Self {
        let (storage, user, basket) = storage_for_named(identity, "cleanup-beaten").await;
        crate::store::first_open(&storage).await.unwrap();
        let mut coins = Vec::new();
        for (seed, height) in (0xa1..).zip(COINS_AT) {
            coins.push(mined_coin(&storage, (user, basket), seed, 5_000, height).await);
        }
        let spends = [(coins[0].0.as_str(), 0), (coins[1].0.as_str(), 0)];
        let parent_raw = raw_tx(&spends, &[(900, p2pkh([1; 20]))]);
        let parent = txid_of(&parent_raw);
        let child_raw = raw_tx(&[(&parent, 0), (&coins[2].0, 0)], &[(800, p2pkh([2; 20]))]);
        let competitor_raw = raw_tx(&spends[..taken], &[(700, p2pkh([3; 20]))]);
        let beaten = Self {
            user,
            parent,
            child: txid_of(&child_raw),
            competitor: txid_of(&competitor_raw),
            competitor_raw,
            coins: coins.clone(),
            storage,
        };
        let change = beaten
            .unsent(basket, &parent_raw, &[coins[0].1, coins[1].1])
            .await;
        beaten
            .unsent(basket, &child_raw, &[change, coins[2].1])
            .await;
        if held {
            crate::test_support::holds::hold_open(&beaten.storage, &beaten.parent).await;
        }
        beaten
    }

    /// One payment of ours, `sending`, its request `unsent`, spending the
    /// outputs `spends`: the id of its own output.
    async fn unsent(&self, basket: i64, raw: &[u8], spends: &[i64]) -> i64 {
        let (storage, txid) = (&self.storage, txid_of(raw));
        let output = coin(storage, (self.user, basket), &txid, true, None, 900, 90).await;
        super::insert_req(storage, &txid, "unsent", "{}").await;
        for sql in [
            "UPDATE transactions SET raw_tx = ?1, status = 'sending' WHERE txid = ?2",
            "UPDATE proven_tx_reqs SET raw_tx = ?1 WHERE txid = ?2",
        ] {
            let write = sqlx::query(sql).bind(raw).bind(&txid);
            write.write_on(storage).await.unwrap();
        }
        for id in spends {
            sqlx::query(
                "UPDATE outputs SET spendable = 0, spent_by = \
                 (SELECT transaction_id FROM transactions WHERE txid = ?) WHERE output_id = ?",
            )
            .bind(&txid)
            .bind(id)
            .write_on(storage)
            .await
            .unwrap();
        }
        output
    }

    /// The chain with its tip at `tip` and the competitor in block 950, or,
    /// `replaced`, another block at that height and above; and the
    /// competitor's bytes and proof.
    pub(super) fn services(&self, tip: u32, replaced: bool) -> MockWalletServices {
        let path = proof_of(&self.competitor);
        let services = competitor_known(&self.competitor, &self.competitor_raw, path);
        for ((txid, _), height) in self.coins.iter().zip(COINS_AT) {
            services.set_header_for_height(header(height, txid));
        }
        let root = |height: u32| match (height, replaced) {
            (BEATEN_AT, false) => self.competitor.clone(),
            (BEATEN_AT.., true) => "0d".repeat(32),
            _ => "0c".repeat(32),
        };
        for height in BEATEN_AT - 1..=tip {
            services.set_header_for_height(header(height, &root(height)));
        }
        services.set_tip_header(header(tip, &root(tip)));
        services
    }

    /// The command's pass at `SPEND_DEPTH` 2: a chain index names the
    /// competitor as the mined spender of P's first coin and lists every
    /// other one unspent.
    pub(super) async fn cleanup(
        &self,
        services: &MockWalletServices,
        execute: bool,
    ) -> ReconcileReport {
        let holding = Holding::new(RefusedPaymentCoins::Hold, Road::CleanupAbandoned);
        let tick = tick();
        reconcile_with(
            &self.storage,
            HoldingAt(holding, Some((services, &tick))),
            0,
            30,
            execute,
            |_txid| async {
                PresenceReport::from_verification(BroadcastVerification::Inconclusive)
            },
            |source, _vout| {
                let answer = if source == self.coins[0].0 {
                    InputSpend::SpentBy {
                        txid: self.competitor.clone(),
                        confirmed: true,
                    }
                } else {
                    InputSpend::Unspent
                };
                async move { answer }
            },
        )
        .await
        .unwrap()
    }

    /// `(road, how it ended)` of P's hold.
    pub(super) async fn hold(&self) -> Option<(String, Option<String>)> {
        sqlx::query_as("SELECT road, ended_by FROM refusal_holds WHERE txid = ?")
            .bind(&self.parent)
            .fetch_optional(self.storage.pool())
            .await
            .unwrap()
    }

    /// The output ids the gate offers.
    async fn offered(&self, services: &MockWalletServices) -> Vec<i64> {
        let gate = GateOptions {
            spend_depth: 2,
            ..GateOptions::default()
        };
        let coins = UserCoins::new(&self.storage, self.user);
        let read = assess(coins, services, &gate, None).await.unwrap();
        let mut ids: Vec<i64> = read.offered.iter().map(|(id, _)| *id).collect();
        ids.sort_unstable();
        ids
    }
}

pub(super) fn beaten_hold(ended_by: Option<&str>) -> (String, Option<String>) {
    ("beaten".to_string(), ended_by.map(str::to_string))
}

/// One block short of the depth the payment stands, held as beaten; at the
/// depth it is ended, the coin the competitor took given up and the other one
/// restored. A dry run says the same as the run and moves nothing.
#[tokio::test]
async fn cleanup_ends_a_beaten_payment_only_at_the_depth() {
    for held in [true, false] {
        let b = Beaten::new(held).await;
        let parent = std::slice::from_ref(&b.parent);
        let (short, deep) = (
            b.services(BEATEN_AT, false),
            b.services(BEATEN_AT + 1, false),
        );
        let before = b.hold().await;

        assert_eq!(b.cleanup(&deep, false).await.conflicted, parent);
        assert_eq!(b.hold().await, before, "a dry run writes nothing");
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tracker_states")
            .fetch_one(b.storage.pool())
            .await
            .unwrap();
        assert_eq!(rows, 0, "a dry run writes nothing");

        for execute in [false, true] {
            let report = b.cleanup(&short, execute).await;
            assert!(report.conflicted.is_empty(), "held {held}");
            let named = if held {
                report.held_open
            } else {
                report.conflict_below_depth
            };
            assert_eq!(named, parent, "held {held}");
            assert_eq!(super::tx_status(&b.storage, &b.parent).await, "sending");
        }
        assert_eq!(b.hold().await, Some(beaten_hold(None)));

        let report = b.cleanup(&deep, true).await;
        assert_eq!(report.conflicted, parent, "held {held}");
        assert_eq!(super::tx_status(&b.storage, &b.parent).await, "failed");
        let (taken, other) = (b.coins[0].1, b.coins[1].1);
        assert_eq!(super::output_state(&b.storage, taken).await, (0, None));
        assert_eq!(super::output_state(&b.storage, other).await, (1, None));
        assert_eq!(b.hold().await, Some(beaten_hold(Some("competitor"))));
    }
}

/// The competitor takes both of P's coins, and the chain index still lists
/// one of them unspent: its kept proof is believed, so neither is restored.
#[tokio::test]
async fn a_coin_the_competitor_takes_is_given_up_though_an_index_calls_it_unspent() {
    for held in [true, false] {
        let b = Beaten::over(held, 2).await;
        let deep = b.services(BEATEN_AT + 1, false);
        let dry = b.cleanup(&deep, false).await;
        assert!(dry.turned_on.is_empty(), "held {held}");

        let report = b.cleanup(&deep, true).await;
        assert_eq!(report.conflicted, std::slice::from_ref(&b.parent));
        assert_eq!((report.restored_count, report.relinquished_count), (0, 2));
        for (_, coin) in &b.coins[..2] {
            assert_eq!(super::output_state(&b.storage, *coin).await, (0, None));
        }
        assert_eq!(b.offered(&deep).await, Vec::<i64>::new());
    }
}

/// The command ended the payment at the depth, `held` as refused before it or
/// never held, and retired what is built on it: both coins owed are offered.
/// Then the competitor's block is replaced: at the next close step the hold is
/// open again, and neither the payment's coin nor the retired child's is
/// offered or counted.
async fn a_replaced_block_holds_again(held: bool) {
    let b = Beaten::new(held).await;
    let deep = b.services(BEATEN_AT + 1, false);
    let report = b.cleanup(&deep, true).await;
    assert_eq!(report.conflicted, std::slice::from_ref(&b.parent));
    let act = RetireAct {
        execute: true,
        absence_minutes: 30,
        tick: &tick(),
    };
    let ran = retire_never_announced(&b.storage, &deep, &b.parent, &act).await;
    assert!(matches!(ran.unwrap(), Guarded::Ran(_)));
    assert_eq!(super::tx_status(&b.storage, &b.child).await, "failed");
    run_sweep(&b.storage, &deep, true, (30, &tick()))
        .await
        .unwrap();
    assert_eq!(b.offered(&deep).await, [b.coins[1].1, b.coins[2].1]);

    let replaced = b.services(BEATEN_AT + 60, true);
    let now = chrono::Utc::now().timestamp();
    crate::refusal_hold::close_ended(&b.storage, &replaced, &tick(), now)
        .await
        .unwrap();
    assert_eq!(b.hold().await, Some(beaten_hold(None)));
    assert_eq!(b.offered(&replaced).await, Vec::<i64>::new());
    let counted = crate::store::refusal_hold::basket_beside_holds(b.storage.pool()).await;
    assert_eq!(counted.unwrap(), 0);
}

#[tokio::test]
async fn a_held_payment_cleanup_ended_is_held_again_when_the_block_is_replaced() {
    Box::pin(a_replaced_block_holds_again(true)).await;
}

#[tokio::test]
async fn a_payment_never_held_that_cleanup_ended_is_held_when_the_block_is_replaced() {
    Box::pin(a_replaced_block_holds_again(false)).await;
}

/// The payment is ended by its competitor's checked proof at the depth: what
/// is built on it can never be mined, so the child goes with it though a
/// broadcaster contends it. The coin it spent beside the payment's change is
/// offered again, and its own hold, where one is open, ends.
#[tokio::test]
async fn a_contended_child_goes_with_a_payment_its_competitor_ended_at_the_depth() {
    for child_held in [false, true] {
        let b = Beaten::new(true).await;
        if child_held {
            crate::test_support::holds::hold_open(&b.storage, &b.child).await;
        }
        contends_on_record(&b.storage, &b.child, "ArcadeV2").await;
        let deep = b.services(BEATEN_AT + 1, false);
        let report = b.cleanup(&deep, true).await;
        assert_eq!(report.conflicted, std::slice::from_ref(&b.parent));

        let sweep = run_sweep(&b.storage, &deep, true, (30, &tick()))
            .await
            .unwrap();
        assert_eq!(sweep.kept_announced, [], "held {child_held}");
        assert_eq!(super::tx_status(&b.storage, &b.child).await, "failed");
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::close_ended(&b.storage, &deep, &tick(), now)
            .await
            .unwrap();
        // The coin a hold kept is checked again once its time has come.
        sqlx::query("UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 hour')")
            .write_on(&b.storage)
            .await
            .unwrap();
        run_sweep(&b.storage, &deep, true, (30, &tick()))
            .await
            .unwrap();
        let free = [b.coins[1].1, b.coins[2].1];
        assert_eq!(b.offered(&deep).await, free, "held {child_held}");
    }
}

/// The guard of a set: a payment that ended any other way than by its
/// competitor's checked proof at the depth (refused, its competitor one block
/// short, or that block replaced since) may still be mined, and so may the
/// child a broadcaster contends. Nothing is written, and the child is named.
#[tokio::test]
async fn a_contended_child_keeps_a_payment_no_competitor_ended_at_the_depth() {
    for (road, proof_kept, tip, replaced) in [
        ("refused", false, BEATEN_AT + 1, false),
        ("one block short", true, BEATEN_AT, false),
        ("replaced", true, BEATEN_AT + 60, true),
    ] {
        let b = Beaten::new(false).await;
        if proof_kept {
            let short = b.services(BEATEN_AT, false);
            b.cleanup(&short, true).await;
        }
        sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
            .bind(&b.parent)
            .write_on(&b.storage)
            .await
            .unwrap();
        contends_on_record(&b.storage, &b.child, "ArcadeV2").await;
        let services = b.services(tip, replaced);
        let before = snapshot(&b.storage, false).await;
        for execute in [false, true] {
            let act = RetireAct {
                execute,
                absence_minutes: 30,
                tick: &tick(),
            };
            let guarded = retire_never_announced(&b.storage, &services, &b.parent, &act).await;
            let Guarded::Kept { members, taken, .. } = guarded.unwrap() else {
                panic!("{road}: the guard let the set go");
            };
            assert_eq!(taken, b.child, "{road}");
            assert!(members.contains(&b.parent), "{road}");
        }
        assert_eq!(snapshot(&b.storage, false).await, before, "{road}");
        let sweep = run_sweep(&b.storage, &services, true, (30, &tick()))
            .await
            .unwrap();
        let kept = [(b.parent.clone(), b.child.clone())];
        assert_eq!(sweep.kept_announced, kept, "{road}");
        assert_eq!(super::tx_status(&b.storage, &b.child).await, "sending");
        let (taken, _) = super::output_state(&b.storage, b.coins[2].1).await;
        assert_eq!(taken, 0, "{road}: the child's coin");
    }
}
