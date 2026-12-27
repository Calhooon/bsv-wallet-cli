//! What is built on a payment beaten at the depth goes with it, whatever its
//! own word (contended, taken, or none) and wherever the beaten payment stands
//! in the set (#746).

use super::*;

/// A broadcaster took `txid`: its request and its row as the library leaves
/// them after the post.
async fn taken(storage: &StorageSqlx, txid: &str) {
    for sql in [
        "UPDATE proven_tx_reqs SET status = 'unmined' WHERE txid = ?",
        "UPDATE transactions SET status = 'unproven' WHERE txid = ?",
    ] {
        sqlx::query(sql).bind(txid).write_on(storage).await.unwrap();
    }
    let took = crate::retire_guard::broadcaster_took(storage.pool(), txid);
    assert!(took.await.unwrap());
}

/// The coins kept locked are due to be checked again, and are.
async fn checked_again(b: &Beaten, services: &MockWalletServices) {
    sqlx::query("UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 hour')")
        .write_on(&b.storage)
        .await
        .unwrap();
    run_sweep(&b.storage, services, true, (30, &tick()))
        .await
        .unwrap();
}

/// What the store keeps of the competitor on `payment`'s row.
async fn competitor_kept(b: &Beaten, payment: &str) -> Option<String> {
    sqlx::query_scalar("SELECT verdict ->> '$.proof.txid' FROM tracker_states WHERE txid = ?")
        .bind(payment)
        .fetch_one(b.storage.pool())
        .await
        .unwrap()
}

/// The child of a payment beaten at the depth, `held` or not, taken by a
/// broadcaster: it can never be mined, so it goes, and the coin it spent from
/// outside is offered again. The competitor keeps the coin it took.
#[tokio::test]
async fn a_taken_child_goes_with_a_payment_its_competitor_ended_at_the_depth() {
    for held in [false, true] {
        let b = Beaten::new(true).await;
        if held {
            crate::test_support::holds::hold_open(&b.storage, &b.child).await;
        }
        taken(&b.storage, &b.child).await;
        let deep = b.services(BEATEN_AT + 1, false);
        let report = b.cleanup(&deep, true).await;
        assert_eq!(report.conflicted, std::slice::from_ref(&b.parent));

        let sweep = run_sweep(&b.storage, &deep, true, (30, &tick()))
            .await
            .unwrap();
        assert_eq!(sweep.kept_announced, [], "held {held}");
        assert_eq!(
            super::super::tx_status(&b.storage, &b.child).await,
            "failed"
        );
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::close_ended(&b.storage, &deep, &tick(), now)
            .await
            .unwrap();
        checked_again(&b, &deep).await;
        let free = [b.coins[1].1, b.coins[2].1];
        assert_eq!(b.offered(&deep).await, free, "held {held}");
        let lost = super::super::output_state(&b.storage, b.coins[0].1).await;
        assert_eq!(lost, (0, None), "the coin the competitor took");
        let kept = competitor_kept(&b, &b.parent).await;
        assert_eq!(kept.as_deref(), Some(b.competitor.as_str()));
    }
}

/// The competitor's block replaced after the taken child went: the family is
/// held again, so neither the payment's coins nor the child's are offered.
#[tokio::test]
async fn a_taken_child_that_went_is_held_again_when_the_block_is_replaced() {
    for held in [false, true] {
        let b = Beaten::new(held).await;
        taken(&b.storage, &b.child).await;
        let deep = b.services(BEATEN_AT + 1, false);
        b.cleanup(&deep, true).await;
        run_sweep(&b.storage, &deep, true, (30, &tick()))
            .await
            .unwrap();
        checked_again(&b, &deep).await;
        assert_eq!(b.offered(&deep).await, [b.coins[1].1, b.coins[2].1]);

        let replaced = b.services(BEATEN_AT + 60, true);
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::close_ended(&b.storage, &replaced, &tick(), now)
            .await
            .unwrap();
        assert_eq!(b.hold().await, Some(beaten_hold(None)), "held {held}");
        assert_eq!(b.offered(&replaced).await, Vec::<i64>::new(), "held {held}");
    }
}

/// A child no competitor's proof at the depth stands under is kept when a
/// broadcaster took it: the proof one block short, or its block replaced.
#[tokio::test]
async fn a_taken_child_keeps_a_payment_no_competitor_ended_at_the_depth() {
    for (road, tip, replaced) in [
        ("one block short", BEATEN_AT, false),
        ("replaced", BEATEN_AT + 60, true),
    ] {
        let b = Beaten::new(false).await;
        b.cleanup(&b.services(BEATEN_AT, false), true).await;
        fail(&b.storage, &b.parent).await;
        taken(&b.storage, &b.child).await;
        let services = b.services(tip, replaced);
        let sweep = run_sweep(&b.storage, &services, true, (30, &tick()))
            .await
            .unwrap();
        let kept = [(b.parent.clone(), b.child.clone())];
        assert_eq!(sweep.kept_announced, kept, "{road}");
        let word = super::super::tx_status(&b.storage, &b.child).await;
        assert_eq!(word, "unproven", "{road}");
    }
}

/// `txid` failed by a road that is no competitor's proof.
async fn fail(storage: &StorageSqlx, txid: &str) {
    sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
}

/// What a broadcaster says of a payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    /// Nothing on record.
    Nothing,
    Contends,
    Took,
}

impl Word {
    async fn of(self, storage: &StorageSqlx, txid: &str) {
        match self {
            Self::Nothing => {}
            Self::Contends => contends_on_record(storage, txid, "ArcadeV2").await,
            Self::Took => taken(storage, txid).await,
        }
    }
}

/// [`Beaten`] with a payment R above P and a sibling S of P: R is failed and
/// was beaten by nobody; P spends R's first output and the coin the competitor
/// takes; the child M spends P's change and a coin from outside; S spends R's
/// second output and a coin from outside.
struct Above {
    b: Beaten,
    root: String,
    sibling: String,
    /// The coin S spends from outside.
    siblings_coin: (String, i64),
}

impl Above {
    async fn new() -> Self {
        let identity = "02".to_string() + &"ab".repeat(32);
        let (storage, user, basket) = storage_for_named(&identity, "beaten-above").await;
        crate::store::first_open(&storage).await.unwrap();
        let mut coins = Vec::new();
        for (seed, height) in (0xa1..).zip([901, 902, 903, 904]) {
            coins.push(mined_coin(&storage, (user, basket), seed, 5_000, height).await);
        }
        let siblings_coin = coins.pop().unwrap();
        let two = [(900, p2pkh([4; 20])), (900, p2pkh([5; 20]))];
        let root_raw = raw_tx(&[(&coins[1].0, 0)], &two);
        let root = txid_of(&root_raw);
        let taken_coin = (coins[0].0.as_str(), 0);
        let parent_raw = raw_tx(&[(&root, 0), taken_coin], &[(900, p2pkh([1; 20]))]);
        let parent = txid_of(&parent_raw);
        let child_raw = raw_tx(&[(&parent, 0), (&coins[2].0, 0)], &[(800, p2pkh([2; 20]))]);
        let spends = [(root.as_str(), 1), (siblings_coin.0.as_str(), 0)];
        let sibling_raw = raw_tx(&spends, &[(800, p2pkh([6; 20]))]);
        let competitor_raw = raw_tx(&[taken_coin], &[(700, p2pkh([3; 20]))]);
        let b = Beaten {
            user,
            parent,
            child: txid_of(&child_raw),
            competitor: txid_of(&competitor_raw),
            competitor_raw,
            coins: coins.clone(),
            storage,
        };
        let first = b.unsent(basket, &root_raw, &[coins[1].1]).await;
        let second = second_output(&b.storage, first).await;
        let change = b.unsent(basket, &parent_raw, &[first, coins[0].1]).await;
        b.unsent(basket, &child_raw, &[change, coins[2].1]).await;
        b.unsent(basket, &sibling_raw, &[second, siblings_coin.1])
            .await;
        fail(&b.storage, &root).await;
        Self {
            b,
            root,
            sibling: txid_of(&sibling_raw),
            siblings_coin,
        }
    }

    fn services(&self, tip: u32) -> MockWalletServices {
        let services = self.b.services(tip, false);
        services.set_header_for_height(header(904, &self.siblings_coin.0));
        services
    }

    /// P ended by the command at the depth, then the words of M and S.
    async fn ended(&self, child: Word, sibling: Word) -> MockWalletServices {
        let deep = self.services(BEATEN_AT + 1);
        let holding = Holding::new(RefusedPaymentCoins::Hold, Road::CleanupAbandoned);
        let tick = tick();
        let report = reconcile_with(
            &self.b.storage,
            HoldingAt(holding, Some((&deep, &tick))),
            0,
            30,
            true,
            |_txid| async {
                PresenceReport::from_verification(BroadcastVerification::Inconclusive)
            },
            // The index has never seen R, so it says nothing of its outputs.
            |source, _vout| {
                let answer = if source == self.b.coins[0].0 {
                    InputSpend::SpentBy {
                        txid: self.b.competitor.clone(),
                        confirmed: true,
                    }
                } else if source == self.root {
                    InputSpend::Unknown
                } else {
                    InputSpend::Unspent
                };
                async move { answer }
            },
        )
        .await
        .unwrap();
        assert_eq!(report.conflicted, std::slice::from_ref(&self.b.parent));
        child.of(&self.b.storage, &self.b.child).await;
        sibling.of(&self.b.storage, &self.sibling).await;
        deep
    }

    async fn word(&self, txid: &str) -> String {
        super::super::tx_status(&self.b.storage, txid).await
    }
}

/// The row of the output 1 beside the output 0 `first`.
async fn second_output(storage: &StorageSqlx, first: i64) -> i64 {
    sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, \
           txid, type, spendable, change, provided_by, purpose, derivation_prefix, \
           derivation_suffix, output_description, created_at, updated_at) \
         SELECT user_id, transaction_id, basket_id, 1, satoshis, locking_script, txid, type, \
           spendable, change, provided_by, purpose, derivation_prefix, 'c2Vjb25k', \
           output_description, created_at, updated_at \
         FROM outputs WHERE output_id = ?",
    )
    .bind(first)
    .write_on(storage)
    .await
    .unwrap()
    .last_insert_rowid()
}

/// The payment beaten at the depth stands below an older failed one that is
/// not: what is built on the beaten one goes, whatever its own word, and its
/// outside coin comes back. The sibling, built on the older one alone, is
/// judged as before: kept while a broadcaster contends or took it, and gone
/// with the older one where none did.
#[tokio::test]
async fn what_is_built_on_a_beaten_payment_goes_from_under_an_older_failed_one() {
    for child in [Word::Contends, Word::Took, Word::Nothing] {
        for sibling in [Word::Contends, Word::Took, Word::Nothing] {
            let case = format!("child {child:?}, sibling {sibling:?}");
            let set = Above::new().await;
            let deep = set.ended(child, sibling).await;
            let stands = set.word(&set.sibling).await;

            let sweep = run_sweep(&set.b.storage, &deep, true, (30, &tick()))
                .await
                .unwrap();
            assert_eq!(set.word(&set.b.child).await, "failed", "{case}");
            // M's coin, and R's own once nothing on it may still be mined.
            let mut free = vec![set.b.coins[2].1];
            if sibling == Word::Nothing {
                assert_eq!(set.word(&set.sibling).await, "failed", "{case}");
                assert_eq!(sweep.kept_announced, [], "{case}");
                free.insert(0, set.b.coins[1].1);
                free.push(set.siblings_coin.1);
            } else {
                assert_eq!(set.word(&set.sibling).await, stands, "{case}");
                let kept = [(set.root.clone(), set.sibling.clone())];
                assert_eq!(sweep.kept_announced, kept, "{case}");
                let held = super::super::output_state(&set.b.storage, set.siblings_coin.1).await;
                assert_eq!(held.0, 0, "{case}: the sibling's coin");
            }
            checked_again(&set.b, &deep).await;
            assert_eq!(set.b.offered(&deep).await, free, "{case}");

            // The competitor's block replaced: what M spent is held again.
            let replaced = set.b.services(BEATEN_AT + 60, true);
            replaced.set_header_for_height(header(904, &set.siblings_coin.0));
            let now = chrono::Utc::now().timestamp();
            crate::refusal_hold::close_ended(&set.b.storage, &replaced, &tick(), now)
                .await
                .unwrap();
            let offered = set.b.offered(&replaced).await;
            assert!(!offered.contains(&set.b.coins[2].1), "{case}: {offered:?}");
        }
    }
}

/// A dry run names what would go and writes nothing; asked from the child
/// itself, or from the payment above it, the answer is the same.
#[tokio::test]
async fn a_dry_run_names_what_would_go_and_writes_nothing() {
    let set = Above::new().await;
    let deep = set.ended(Word::Contends, Word::Contends).await;
    let before = snapshot(&set.b.storage, false).await;
    let act = RetireAct {
        execute: false,
        absence_minutes: 30,
        tick: &tick(),
    };
    let guarded = retire_never_announced(&set.b.storage, &deep, &set.root, &act).await;
    let Guarded::Parted { ended, rest } = guarded.unwrap() else {
        panic!("the set is not parted");
    };
    let named: Vec<&str> = ended.iter().map(|one| one.root.as_str()).collect();
    assert_eq!(named, [set.b.parent.as_str()]);
    assert_eq!(
        ended[0].retirable_txids(),
        std::slice::from_ref(&set.b.child)
    );
    let Guarded::Kept { members, taken, .. } = *rest else {
        panic!("the sibling is not kept");
    };
    assert_eq!(taken, set.sibling);
    assert!(!members.contains(&set.b.child));
    assert_eq!(snapshot(&set.b.storage, false).await, before);
}

/// The older failed payment has a mined child, so its own retire is refused:
/// what is built on the beaten one goes all the same.
#[tokio::test]
async fn what_is_built_on_a_beaten_payment_goes_though_the_older_one_is_not_retired() {
    let set = Above::new().await;
    let deep = set.ended(Word::Took, Word::Nothing).await;
    sqlx::query("UPDATE transactions SET status = 'completed' WHERE txid = ?")
        .bind(&set.sibling)
        .write_on(&set.b.storage)
        .await
        .unwrap();
    run_sweep(&set.b.storage, &deep, true, (30, &tick()))
        .await
        .unwrap();
    assert_eq!(set.word(&set.b.child).await, "failed");
    assert_eq!(set.word(&set.sibling).await, "completed");
}
