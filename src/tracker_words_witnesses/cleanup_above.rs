//! `cleanup-abandoned`'s own verdict on a payment with another built on it
//! (#746): absent and never taken itself, the older one went to a broadcaster
//! inside the bytes of the newer. It stands, its coin locked, for as long as
//! the newer may still be mined. The set's guard is asked only after that
//! verdict has written.

use super::*;
use crate::commands::cleanup_abandoned::ReconcileReport;
use crate::refusal_hold::EndedBy;
use crate::test_support::holds::hold_open;
use crate::test_support::posts::{answered_on_record, contends_on_record, unanswered_on_record};

const PARENT: &str = "b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1b1";
const CHILD: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";

/// What this wallet knows of the child's posts.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Word {
    Took,
    Contends,
    InFlight,
    Unanswered,
    Orphaned,
    Held,
    Refused,
    NeverPosted,
}

struct Set {
    storage: StorageSqlx,
    /// The parent's one input, when it has one.
    parents_coin: Option<i64>,
    childs_coin: i64,
}

impl Set {
    /// The parent, `sending` and never taken, with a coin from outside of its
    /// own when `coined`, and the child built on it, of which `word` is known.
    async fn new(word: Word, coined: bool) -> Self {
        let identity = "02".to_string() + &"ab".repeat(32);
        let (storage, user, basket) = storage_for(&identity).await;
        let source = "11".repeat(32);
        let made = insert_tx(&storage, user, &source, "completed").await;
        let parent = insert_tx(&storage, user, PARENT, "sending").await;
        insert_req(&storage, PARENT, "unsent", "{}").await;
        let (tx, req) = match word {
            Word::Took => ("unproven", "unmined"),
            _ => ("sending", "unsent"),
        };
        let child = insert_tx(&storage, user, CHILD, tx).await;
        insert_req(&storage, CHILD, req, "{}").await;
        let of = |row, txid, by| insert_output(&storage, user, basket, row, txid, false, by);
        of(parent, PARENT, Some(child)).await;
        let childs_coin = of(made, &source, Some(child)).await;
        let other = "12".repeat(32);
        let parents_coin = if coined {
            let made = insert_tx(&storage, user, &other, "completed").await;
            Some(of(made, &other, Some(parent)).await)
        } else {
            None
        };
        let arcade = "ArcadeV2";
        match word {
            Word::Took | Word::NeverPosted => {}
            Word::Contends => contends_on_record(&storage, CHILD, arcade).await,
            Word::InFlight => {
                let posted = [CHILD.to_string()];
                std::mem::forget(WalletStorageProvider::post_in_flight(&storage, &posted).await);
            }
            Word::Unanswered => unanswered_on_record(&storage, CHILD).await,
            Word::Orphaned => {
                answered_on_record(&storage, CHILD, arcade, "orphanMempool", false).await;
            }
            Word::Held => hold_open(&storage, CHILD).await,
            Word::Refused => answered_on_record(&storage, CHILD, arcade, "465", true).await,
        }
        Self {
            storage,
            parents_coin,
            childs_coin,
        }
    }

    async fn words(&self) -> (String, String) {
        let parent = tx_status(&self.storage, PARENT).await;
        (parent, tx_status(&self.storage, CHILD).await)
    }

    /// Whether `report`'s pass left the parent and its coin as they were.
    async fn parent_stands(&self, report: &ReconcileReport) -> bool {
        let locked = match self.parents_coin {
            Some(coin) => output_state(&self.storage, coin).await.0 == 0,
            None => true,
        };
        let ended = report.dead_txids().iter().any(|txid| txid == PARENT);
        self.words().await.0 == "sending" && locked && !ended
    }
}

#[tokio::test]
async fn cleanup_ends_no_parent_of_one_that_may_still_be_mined() {
    let mut ended = Vec::new();
    for word in [
        Word::Took,
        Word::Contends,
        Word::InFlight,
        Word::Unanswered,
        Word::Held,
    ] {
        let set = Set::new(word, true).await;
        let report = absent_pass(&set.storage, CLEANUP_RELEASE).await;
        if !set.parent_stands(&report).await {
            ended.push(word);
        }
    }
    assert_eq!(ended, [], "the parent ended, or its coin freed");
}

/// One nobody may hold keeps no parent: both go in one pass, as before. Where
/// nobody ever answers of the newer, it goes on its own absence and the parent
/// at the next pass.
#[tokio::test]
async fn cleanup_ends_a_parent_once_nothing_above_it_may_be_mined() {
    for (word, passes) in [
        (Word::Refused, 1),
        (Word::NeverPosted, 1),
        (Word::Unanswered, 2),
    ] {
        let set = Set::new(word, true).await;
        for _ in 0..passes {
            assert_eq!(set.words().await.0, "sending", "{word:?}");
            absent_pass(&set.storage, CLEANUP_RELEASE).await;
        }
        let failed = || "failed".to_string();
        assert_eq!(set.words().await, (failed(), failed()), "{word:?}");
        for coin in [set.parents_coin.unwrap(), set.childs_coin] {
            assert_eq!(output_state(&set.storage, coin).await.0, 1, "{word:?}");
        }
    }
}

/// The parent is judged first, and then the network is asked of the child: a
/// take of either written in that moment is seen right before the write.
#[tokio::test]
async fn cleanup_asks_again_right_before_it_writes() {
    for taken in [PARENT, CHILD] {
        let set = Set::new(Word::Refused, true).await;
        let storage = &set.storage;
        let report = reconcile_with(
            storage,
            CLEANUP_RELEASE,
            0,
            30,
            true,
            |txid: String| async move {
                if txid == PARENT {
                    return absent_everywhere();
                }
                answered_on_record(storage, taken, "ArcadeV2", "success", false).await;
                PresenceReport::from_verification(BroadcastVerification::Inconclusive)
            },
            |_src, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert!(set.parent_stands(&report).await, "{taken}");
    }
}

/// One a broadcaster keeps for want of that very parent keeps no parent. It goes
/// with the sweep that follows (`cleanup_beaten/every_road.rs`).
#[tokio::test]
async fn cleanup_ends_the_parent_an_orphan_waits_for() {
    let set = Set::new(Word::Orphaned, true).await;
    absent_pass(&set.storage, CLEANUP_RELEASE).await;
    assert_eq!(set.words().await.0, "failed");
    let coin = set.parents_coin.unwrap();
    assert_eq!(output_state(&set.storage, coin).await.0, 1);
}

/// Under `hold`, the default, the parent is held and nothing is freed.
#[tokio::test]
async fn cleanup_under_hold_holds_the_parent_of_a_taken_one() {
    let set = Set::new(Word::Took, true).await;
    let report = absent_pass(&set.storage, HOLD).await;
    assert_eq!(report.held, [PARENT]);
    assert!(set.parent_stands(&report).await);
}

/// The two parents `hold` opens no hold for, one with no input of ours and one
/// whose hold the operator ended, stand as under `release`.
#[tokio::test]
async fn cleanup_under_hold_ends_no_parent_it_opens_no_hold_for() {
    let mut ended = Vec::new();
    let set = Set::new(Word::Took, false).await;
    let report = absent_pass(&set.storage, HOLD).await;
    if !set.parent_stands(&report).await {
        ended.push("no input of ours");
    }
    let set = Set::new(Word::Took, true).await;
    hold_open(&set.storage, PARENT).await;
    let now = Utc::now().timestamp();
    let end = crate::refusal_hold::end_hold(&set.storage, PARENT, EndedBy::Operator, now).await;
    assert!(end.unwrap());
    let report = absent_pass(&set.storage, HOLD).await;
    if !set.parent_stands(&report).await {
        ended.push("its hold ended");
    }
    assert!(ended.is_empty(), "the parent ended: {ended:?}");
}
