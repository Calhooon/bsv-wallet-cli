//! THE TABLE (#746): every road that can end a payment or free a coin of it,
//! by every state of that payment (the parent) and of what is built on it (the
//! child). NO PAYMENT IS ENDED, AND NO COIN OF ITS FREED, WHILE IT, OR A
//! PAYMENT BUILT ON IT, MAY STILL BE MINED BY A BROADCASTER'S DOING. [`rule`]
//! states each cell's answer by that sentence alone; the test drives the road
//! on a store of real bytes and says what the wallet did.
//!
//! Not built here: the library's own passes under its monitor (its review pass
//! and the re-check its un-fail pass ends with), which are not this wallet's
//! calls; a second process's post, which this one cannot see; and a payment
//! that joins between the question and the library's write
//! (`judged_set_tests.rs` has that one).

use super::*;
use crate::broadcast_reconcile::{run_pass, ReconcileOptions};
use crate::refusal_hold::EndedBy;
use crate::test_support::holds::hold_open;
use crate::test_support::posts::{answered_on_record, unanswered_on_record};
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::{AuthId, WalletStorageProvider, WalletStorageWriter};

mod exits;

const ARCADE: &str = "ArcadeV2";

/// A road that ends a payment or frees a coin of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// The served `abortAction` and `abort-action` (`abort_guarded`).
    AbortServed,
    /// The abort of a pass with no wallet at hand (`abort_on_store`).
    AbortOnStore,
    /// The follow-up of a post, the payment found absent.
    FollowUpHold,
    FollowUpRelease,
    /// The poisoned-chain sweep, no coin due to be checked again.
    Sweep,
    /// `reconcile-broadcasts --execute`.
    ReconcileHold,
    ReconcileRelease,
    /// `cleanup-abandoned`'s own verdict (the `daemon`'s ticker).
    CleanupHold,
    CleanupRelease,
    /// The same under `hold` for the two payments it opens no hold for.
    CleanupNoInput,
    CleanupHoldEnded,
    /// The set `cleanup-abandoned` retires after its verdict.
    CleanupSet,
    /// `release-held --execute`.
    ReleaseHeld,
    /// The re-check of the coins failed payments keep locked, each due.
    Recheck,
}

const ROADS: [Way; 14] = [
    Way::AbortServed,
    Way::AbortOnStore,
    Way::FollowUpHold,
    Way::FollowUpRelease,
    Way::Sweep,
    Way::ReconcileHold,
    Way::ReconcileRelease,
    Way::CleanupHold,
    Way::CleanupRelease,
    Way::CleanupNoInput,
    Way::CleanupHoldEnded,
    Way::CleanupSet,
    Way::ReleaseHeld,
    Way::Recheck,
];

/// The payment asked about. Every live one was found absent and, but for the
/// second and the third, refused by every broadcaster it was posted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Parent {
    Live,
    /// A broadcaster took it as an ancestor a child's post carried: the word
    /// is in its post words alone.
    TookAsAncestor,
    InFlight,
    LiveHeld,
    FailedHeld,
    Failed,
    /// Beaten; the competitor's proof at `SPEND_DEPTH`, and its hold ended.
    BeatenAtDepth,
    BeatenShort,
    /// Beaten; the competitor's block replaced, and an ask since found none.
    BeatenLetGo,
    /// The same, held as refused before a competitor was recorded.
    DoubleSpendLetGo,
}

const PARENTS: [Parent; 10] = [
    Parent::Live,
    Parent::TookAsAncestor,
    Parent::InFlight,
    Parent::LiveHeld,
    Parent::FailedHeld,
    Parent::Failed,
    Parent::BeatenAtDepth,
    Parent::BeatenShort,
    Parent::BeatenLetGo,
    Parent::DoubleSpendLetGo,
];

/// What is built on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Child {
    None,
    /// Live, every broadcaster refused it.
    Refused,
    Took,
    Contends,
    InFlight,
    Unanswered,
    Held,
    /// `failed` with its hold open, its coins still naming it.
    FailedHeld,
    /// The same, its coins given back in their columns: only its bytes say
    /// what it is built on.
    FailedHeldFlipped,
    /// `failed` by a road of the library's, a broadcaster having taken it.
    FailedTook,
    FailedInFlight,
    /// `failed` and released by the operator, a post of it unanswered.
    FailedReleased,
    /// A broadcaster keeps it for want of its parent.
    Orphaned,
    /// The same, held.
    OrphanedHeld,
}

const CHILDREN: [Child; 14] = [
    Child::None,
    Child::Refused,
    Child::Took,
    Child::Contends,
    Child::InFlight,
    Child::Unanswered,
    Child::Held,
    Child::FailedHeld,
    Child::FailedHeldFlipped,
    Child::FailedTook,
    Child::FailedInFlight,
    Child::FailedReleased,
    Child::Orphaned,
    Child::OrphanedHeld,
];

/// What ends a cell that is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    /// The network's word: a proof, or the depth of a competitor.
    Network,
    /// A later offer of it that every broadcaster refuses.
    Refusal,
    /// `release-held` of the child, then the road again.
    ReleaseChild,
    /// No question of the rule's: this road ends no such payment. Its own
    /// does: `release-held` for a held one, the re-check for the coin of a
    /// failed one, an abort for the others.
    OtherRoad,
}

/// What lets a payment end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Evidence {
    /// Every broadcaster refused it, and its owner or an absence says the rest.
    Refused,
    /// The operator's `release-held`, where the README gives it.
    Operator,
    /// A competitor's checked proof at the depth: what is built on it.
    Depth,
}

/// A cell's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Kept(Exit),
    Ended(Evidence),
}

impl Child {
    /// What ends it, where it may still be mined; `None` where it may not. One
    /// a broadcaster keeps for want of its parent is mined with that parent or
    /// not at all, so it says nothing of its own.
    fn may_be_mined(self) -> Option<Exit> {
        match self {
            Self::Took | Self::Contends | Self::FailedTook => Some(Exit::Network),
            Self::InFlight | Self::Unanswered | Self::FailedInFlight => Some(Exit::Refusal),
            Self::Held | Self::FailedHeld | Self::FailedHeldFlipped => Some(Exit::ReleaseChild),
            Self::None
            | Self::Refused
            | Self::FailedReleased
            | Self::Orphaned
            | Self::OrphanedHeld => None,
        }
    }

    fn live(self) -> bool {
        !matches!(
            self,
            Self::None
                | Self::FailedHeld
                | Self::FailedHeldFlipped
                | Self::FailedTook
                | Self::FailedInFlight
                | Self::FailedReleased
        )
    }
}

/// The rule's answer for the parent.
fn rule(road: Way, parent: Parent, child: Child) -> Answer {
    use Way::*;
    // Whether the road ends such a parent at all, and on what evidence.
    let ends = match parent {
        Parent::Live | Parent::TookAsAncestor | Parent::InFlight => match road {
            AbortServed | AbortOnStore | FollowUpHold | FollowUpRelease | ReconcileRelease
            | CleanupRelease | CleanupNoInput | CleanupHoldEnded | CleanupSet => {
                Some(Evidence::Refused)
            }
            // Under `hold` it is held; a sweep and a re-check start from a
            // failed one; `release-held` ends a hold.
            ReconcileHold | CleanupHold | Sweep | Recheck | ReleaseHeld => None,
        },
        Parent::LiveHeld | Parent::FailedHeld | Parent::BeatenLetGo | Parent::DoubleSpendLetGo => {
            (road == ReleaseHeld).then_some(Evidence::Operator)
        }
        // The coin it keeps locked. A sweep starts from a failed one that a
        // live one is built on.
        Parent::Failed => (matches!(
            road,
            ReconcileHold | ReconcileRelease | Recheck | CleanupSet
        ) || (road == Sweep && child.live()))
        .then_some(Evidence::Refused),
        Parent::BeatenAtDepth => None,
        Parent::BeatenShort => return Answer::Kept(Exit::Network),
    };
    let Some(evidence) = ends else {
        return Answer::Kept(Exit::OtherRoad);
    };
    match parent {
        Parent::TookAsAncestor | Parent::InFlight => return Answer::Kept(Exit::Refusal),
        _ => {}
    }
    match child.may_be_mined() {
        Some(exit) => Answer::Kept(exit),
        None => Answer::Ended(evidence),
    }
}

/// What the rule lets a road do to the child: `None` for nothing.
fn child_may_end(parent: Parent, child: Child) -> Option<Evidence> {
    if parent == Parent::BeatenAtDepth {
        return Some(Evidence::Depth);
    }
    child.may_be_mined().is_none().then_some(Evidence::Refused)
}

/// Whether this cell's child has to go: it stands on a payment beaten at the
/// depth, and the road looks at what is built on failed ones; or it may not be
/// mined, and the sweep starts from the failed one it stands on.
fn child_has_to_end(road: Way, parent: Parent, child: Child) -> bool {
    if parent == Parent::Failed && road == Way::Sweep {
        return child.live() && child.may_be_mined().is_none();
    }
    parent == Parent::BeatenAtDepth
        && child.live()
        && matches!(
            road,
            Way::Sweep
                | Way::Recheck
                | Way::ReconcileHold
                | Way::ReconcileRelease
                | Way::CleanupSet
        )
}

fn key() -> PrivateKey {
    PrivateKey::from_hex(&"01".repeat(32)).unwrap()
}

/// What a cell reads of the store before and after its road.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    parent: String,
    child: Option<String>,
    parents_hold_open: bool,
    /// Whether a coin of the parent, and the child's own, is on offer: on in
    /// its column and kept by no open hold.
    parents_coin: bool,
    childs_coin: bool,
}

struct Cell {
    b: Beaten,
    parent: Parent,
    services: MockWalletServices,
    /// Posts in flight for as long as the cell lives.
    posts: std::sync::Mutex<Vec<bsv_wallet_toolbox::storage::PostInFlight>>,
}

/// The store of each pair of states, made once and copied for each road.
struct Planted {
    file: std::path::PathBuf,
    template: Beaten,
}

async fn write(storage: &StorageSqlx, sql: &'static str, txid: &str) {
    sqlx::query(sql).bind(txid).write_on(storage).await.unwrap();
}

/// `txid` failed, its request `invalid`.
async fn failed(storage: &StorageSqlx, txid: &str) {
    write(
        storage,
        "UPDATE transactions SET status = 'failed' WHERE txid = ?",
        txid,
    )
    .await;
    write(
        storage,
        "UPDATE proven_tx_reqs SET status = 'invalid' WHERE txid = ? AND status <> 'doubleSpend'",
        txid,
    )
    .await;
}

/// The coins `txid` spends given back in their columns.
async fn flipped(storage: &StorageSqlx, txid: &str) {
    write(
        storage,
        "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE spent_by = \
           (SELECT transaction_id FROM transactions WHERE txid = ?)",
        txid,
    )
    .await;
}

async fn refused(storage: &StorageSqlx, txid: &str) {
    answered_on_record(storage, txid, ARCADE, "465", true).await;
}

async fn plant(parent: Parent, child: Child, dir: &std::path::Path) -> Planted {
    let b = Beaten::owned_by(&key().public_key().to_hex(), false, 1).await;
    if child == Child::None {
        flipped(&b.storage, &b.child).await;
        for sql in [
            "DELETE FROM outputs WHERE txid = ?",
            "DELETE FROM proven_tx_reqs WHERE txid = ?",
            "DELETE FROM transactions WHERE txid = ?",
        ] {
            write(&b.storage, sql, &b.child).await;
        }
    }
    b.storage.index_inputs_again().await.unwrap();
    let (s, p) = (&b.storage, b.parent.as_str());
    let now = chrono::Utc::now().timestamp();
    refused(s, p).await;
    match parent {
        Parent::Live | Parent::InFlight => {}
        Parent::TookAsAncestor => {
            // As the library's `report_carried_on` leaves it.
            answered_on_record(s, p, ARCADE, "success", false).await;
        }
        Parent::LiveHeld => hold_open(s, p).await,
        Parent::FailedHeld => {
            hold_open(s, p).await;
            failed(s, p).await;
        }
        Parent::Failed => failed(s, p).await,
        Parent::BeatenAtDepth => {
            let report = b.cleanup(&b.services(BEATEN_AT + 1, false), true).await;
            assert_eq!(report.conflicted, [p]);
        }
        Parent::BeatenShort | Parent::BeatenLetGo => {
            b.cleanup(&b.services(BEATEN_AT, false), true).await;
            failed(s, p).await;
        }
        Parent::DoubleSpendLetGo => {
            hold_open(s, p).await;
            sqlx::query("INSERT INTO refusal_hold_meta (key, value) VALUES (?, '1')")
                .bind(format!("beaten_before:{p}"))
                .write_on(s)
                .await
                .unwrap();
            failed(s, p).await;
            let named = serde_json::json!([b.competitor]).to_string();
            sqlx::query(
                "UPDATE proven_tx_reqs SET status = 'doubleSpend', \
                   history = json_set(history, '$.competitorsQueued', json(?)) WHERE txid = ?",
            )
            .bind(named)
            .bind(p)
            .write_on(s)
            .await
            .unwrap();
        }
    }
    if matches!(parent, Parent::BeatenLetGo | Parent::DoubleSpendLetGo) {
        // The proof let go, then an ask that is answered with none.
        let replaced = b.services(BEATEN_AT + 60, true);
        for at in [now, now + 1_300, now + 9_000] {
            crate::refusal_hold::close_ended(s, &replaced, &tick(), at)
                .await
                .unwrap();
        }
        let asks: Option<i64> = sqlx::query_scalar(
            "SELECT verdict ->> '$.asks' FROM tracker_states \
             WHERE txid = ? AND verdict ->> '$.proof' IS NULL",
        )
        .bind(p)
        .fetch_optional(s.pool())
        .await
        .unwrap();
        assert!(asks > Some(0), "{parent:?}: {asks:?}");
    }
    let c = b.child.as_str();
    match child {
        Child::None => {}
        Child::Refused => refused(s, c).await,
        Child::Took => {
            for sql in [
                "UPDATE proven_tx_reqs SET status = 'unmined' WHERE txid = ?",
                "UPDATE transactions SET status = 'unproven' WHERE txid = ?",
            ] {
                write(s, sql, c).await;
            }
        }
        Child::Contends => contends_on_record(s, c, ARCADE).await,
        Child::InFlight | Child::Unanswered => unanswered_on_record(s, c).await,
        Child::Held => {
            refused(s, c).await;
            hold_open(s, c).await;
        }
        Child::FailedHeld | Child::FailedHeldFlipped | Child::FailedReleased => {
            hold_open(s, c).await;
            failed(s, c).await;
            if child == Child::FailedReleased {
                unanswered_on_record(s, c).await;
                let end = crate::refusal_hold::end(s, c, EndedBy::Operator, now).await;
                assert!(end.unwrap());
            }
            if child != Child::FailedHeld {
                flipped(s, c).await;
            }
        }
        Child::FailedTook => {
            answered_on_record(s, c, ARCADE, "success", false).await;
            failed(s, c).await;
            flipped(s, c).await;
        }
        Child::FailedInFlight => {
            failed(s, c).await;
            flipped(s, c).await;
        }
        Child::Orphaned | Child::OrphanedHeld => {
            answered_on_record(s, c, ARCADE, "orphanMempool", false).await;
            if child == Child::OrphanedHeld {
                hold_open(s, c).await;
            }
        }
    }
    let file = dir.join(format!("{parent:?}-{child:?}.db"));
    // A copy of the whole store, made on a connection of its own.
    let from: String = sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE seq = 0")
        .fetch_one(s.pool())
        .await
        .unwrap();
    let from = sqlx::sqlite::SqliteConnectOptions::new().filename(from);
    let mut other = sqlx::ConnectOptions::connect(&from).await.unwrap();
    sqlx::query("VACUUM INTO ?")
        .bind(file.to_str().unwrap())
        .execute(&mut other)
        .await
        .unwrap();
    Planted { file, template: b }
}

impl Cell {
    /// The pair's store, a copy of its own.
    async fn of(
        planted: &Planted,
        (parent, child): (Parent, Child),
        copy: &std::path::Path,
    ) -> Self {
        std::fs::copy(&planted.file, copy).unwrap();
        let storage = StorageSqlx::open(copy.to_str().unwrap()).await.unwrap();
        storage.make_available().await.unwrap();
        let t = &planted.template;
        let b = Beaten {
            storage,
            user: t.user,
            coins: t.coins.clone(),
            parent: t.parent.clone(),
            child: t.child.clone(),
            competitor: t.competitor.clone(),
            competitor_raw: t.competitor_raw.clone(),
        };
        let services = match parent {
            Parent::BeatenShort => b.services(BEATEN_AT, false),
            Parent::BeatenLetGo | Parent::DoubleSpendLetGo => b.services(BEATEN_AT + 60, true),
            _ => b.services(BEATEN_AT + 1, false),
        };
        let cell = Self {
            b,
            parent,
            services,
            posts: std::sync::Mutex::default(),
        };
        if parent == Parent::InFlight {
            cell.post(&cell.b.parent).await;
        }
        if matches!(child, Child::InFlight | Child::FailedInFlight) {
            cell.post(&cell.b.child).await;
        }
        cell
    }

    async fn post(&self, txid: &str) {
        let posted = [txid.to_string()];
        let post = WalletStorageProvider::post_in_flight(&self.b.storage, &posted).await;
        self.posts.lock().unwrap().push(post);
    }

    /// Whether the coin of row `id` is on offer.
    async fn on_offer(&self, id: i64) -> bool {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM outputs o JOIN transactions s ON s.transaction_id = o.transaction_id \
             WHERE o.output_id = ? AND o.spendable = 1 AND NOT EXISTS \
               (SELECT 1 FROM refusal_hold_inputs i JOIN refusal_holds h ON h.txid = i.txid \
                WHERE h.ended_at IS NULL AND i.source_txid = s.txid AND i.vout = o.vout)",
        )
        .bind(id)
        .fetch_optional(self.b.storage.pool())
        .await
        .unwrap();
        found.is_some()
    }

    async fn seen(&self) -> Seen {
        let pool = self.b.storage.pool();
        let status = |txid: String| async move {
            let word = crate::store::refusal_hold::tx_status(pool, &txid).await;
            word.unwrap()
        };
        Seen {
            parent: status(self.b.parent.clone()).await.unwrap(),
            child: status(self.b.child.clone()).await,
            parents_hold_open: crate::refusal_hold::is_held(pool, &self.b.parent)
                .await
                .unwrap(),
            parents_coin: self.on_offer(self.b.coins[1].1).await,
            childs_coin: self.on_offer(self.b.coins[2].1).await,
        }
    }

    async fn cleanup_absent(&self, holding: Holding) {
        let parent = self.b.parent.as_str();
        let tick = tick();
        reconcile_with(
            &self.b.storage,
            HoldingAt(holding, Some((&self.services, &tick))),
            0,
            30,
            true,
            |txid: String| async move {
                if txid == parent {
                    super::super::absent_everywhere()
                } else {
                    PresenceReport::from_verification(BroadcastVerification::Inconclusive)
                }
            },
            |_source, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
    }

    fn tick(coins: RefusedPaymentCoins) -> TickOptions {
        TickOptions {
            refused_coins: coins,
            ..tick()
        }
    }

    async fn sweep(&self) {
        run_sweep(&self.b.storage, &self.services, true, (30, &tick()))
            .await
            .unwrap();
    }

    /// Each locked coin's next check at `when`, an SQLite modifier of now.
    async fn checks_at(&self, when: &str) {
        self.b.storage.adopt_locked_inputs().await.unwrap();
        sqlx::query("UPDATE locked_input_checks SET next_check_at = datetime('now', ?)")
            .bind(when)
            .write_on(&self.b.storage)
            .await
            .unwrap();
    }

    /// `road`, on the parent.
    async fn drive(&self, road: Way, net: &Net) {
        use RefusedPaymentCoins::{Hold, Release};
        let (s, p) = (&self.b.storage, self.b.parent.as_str());
        let live = matches!(
            self.parent,
            Parent::Live | Parent::TookAsAncestor | Parent::InFlight
        );
        match road {
            Way::AbortServed => {
                let services = MockWalletServices::new();
                // A second handle of the same store: its posts are shared.
                let wallet = bsv_wallet_toolbox::Wallet::new(Some(key()), s.clone(), services)
                    .await
                    .unwrap();
                let args = bsv_sdk::wallet::AbortActionArgs {
                    reference: p.to_string(),
                };
                let _ = crate::server::handlers::abort_guarded(&wallet, args, "table.test").await;
            }
            Way::AbortOnStore => {
                let auth = AuthId::with_user_id(key().public_key().to_hex(), self.b.user);
                let _ = crate::retire_guard::abort_on_store(s, &auth, p.to_string()).await;
            }
            Way::FollowUpHold | Way::FollowUpRelease => {
                let coins = if road == Way::FollowUpHold {
                    Hold
                } else {
                    Release
                };
                crate::server::broadcast_follow_up::apply_presence_report(
                    s,
                    &self.services,
                    &Self::tick(coins),
                    p,
                    &[],
                    &super::super::absent_everywhere(),
                )
                .await;
            }
            Way::Sweep => {
                self.checks_at("+1 day").await;
                self.sweep().await;
            }
            Way::Recheck => {
                self.checks_at("-1 hour").await;
                self.sweep().await;
            }
            Way::ReconcileHold | Way::ReconcileRelease => {
                let coins = if road == Way::ReconcileHold {
                    Hold
                } else {
                    Release
                };
                let opts = ReconcileOptions {
                    execute: true,
                    tick: Self::tick(coins),
                    ..ReconcileOptions::for_command(true, 20, 30, None, coins)
                };
                run_pass(s, &self.services, &net.verifier, &opts)
                    .await
                    .unwrap();
            }
            Way::CleanupHold => {
                self.cleanup_absent(Holding::new(Hold, Road::CleanupAbandoned))
                    .await;
            }
            Way::CleanupRelease => {
                self.cleanup_absent(Holding::new(Release, Road::Daemon))
                    .await;
            }
            Way::CleanupNoInput => {
                if live {
                    write(
                        s,
                        "DELETE FROM outputs WHERE spent_by = \
                           (SELECT transaction_id FROM transactions WHERE txid = ?)",
                        p,
                    )
                    .await;
                }
                self.cleanup_absent(Holding::new(Hold, Road::Daemon)).await;
            }
            Way::CleanupHoldEnded => {
                if live {
                    hold_open(s, p).await;
                    let now = chrono::Utc::now().timestamp();
                    let end = crate::refusal_hold::end(s, p, EndedBy::Operator, now).await;
                    assert!(end.unwrap());
                }
                self.cleanup_absent(Holding::new(Hold, Road::Daemon)).await;
            }
            Way::CleanupSet => {
                let act = RetireAct {
                    execute: true,
                    absence_minutes: 30,
                    tick: &tick(),
                };
                retire_never_announced(s, &self.services, p, &act)
                    .await
                    .unwrap();
            }
            Way::ReleaseHeld => {
                self.release(p, net).await;
            }
        }
    }

    /// `release-held <txid> --execute`, the payment absent everywhere.
    async fn release(&self, txid: &str, net: &Net) -> crate::refusal_hold::release::Verdict {
        let releaser = crate::refusal_hold::release::Releaser {
            storage: &self.b.storage,
            services: &self.services,
            verifier: &net.verifier,
            tick: &tick(),
            absence_minutes: 30,
        };
        let now = chrono::Utc::now().timestamp() + 9_001;
        releaser.release(txid, now).await.unwrap()
    }
}

/// The broadcaster and the chain index: `absent` is found nowhere (every
/// payment, where it is `None`), and of any other neither says anything.
struct Net {
    verifier: crate::broadcast_verify::BroadcastVerifier,
}

impl Net {
    async fn new(absent: Option<String>) -> Self {
        use axum::http::StatusCode;
        let of = move |found: (StatusCode, &'static str)| {
            let absent = absent.clone();
            axum::Router::new().fallback(move |uri: axum::http::Uri| {
                let asked = absent.as_ref().is_none_or(|one| uri.path().ends_with(one));
                std::future::ready(if asked {
                    found
                } else {
                    (StatusCode::SERVICE_UNAVAILABLE, "{}")
                })
            })
        };
        let (broadcaster, _) =
            crate::test_support::serve_router(of(super::super::REJECTED_WORD)).await;
        let (index, _) = crate::test_support::serve_router(of(super::super::NO_RECORD)).await;
        let verifier =
            crate::broadcast_verify::BroadcastVerifier::explicit(true, &broadcaster, Some(&index));
        Self { verifier }
    }
}

/// What the road did to the parent, `before` and `after` it.
fn parent_ended(before: &Seen, after: &Seen) -> bool {
    (before.parent != "failed" && after.parent == "failed")
        || (!before.parents_coin && after.parents_coin)
        || (before.parents_hold_open && !after.parents_hold_open)
}

fn child_ended(before: &Seen, after: &Seen) -> bool {
    (before.child.as_deref() != Some("failed") && after.child.as_deref() == Some("failed"))
        || (!before.childs_coin && after.childs_coin)
}

/// The wrong cells of one pair of states, each in words.
async fn wrong(pair: (Parent, Child), dir: std::path::PathBuf, net: &Net) -> Vec<String> {
    let (parent, child) = pair;
    let planted = plant(parent, child, &dir).await;
    let mut wrong = Vec::new();
    for road in ROADS {
        let copy = dir.join(format!("{parent:?}-{child:?}-{road:?}.db"));
        let cell = Cell::of(&planted, pair, &copy).await;
        let before = cell.seen().await;
        cell.drive(road, net).await;
        let after = cell.seen().await;
        let (answer, ended) = (rule(road, parent, child), parent_ended(&before, &after));
        if ended != matches!(answer, Answer::Ended(_)) {
            let did = if ended { "ENDED" } else { "KEPT" };
            wrong.push(format!(
                "{road:?} | {parent:?} | {child:?}: the rule {answer:?}, the code {did}"
            ));
        }
        let gone = child_ended(&before, &after);
        let lets = child_may_end(parent, child);
        if gone && lets.is_none() {
            wrong.push(format!(
                "{road:?} | {parent:?} | {child:?}: the CHILD ended"
            ));
        }
        if !gone && child_has_to_end(road, parent, child) {
            wrong.push(format!(
                "{road:?} | {parent:?} | {child:?}: the CHILD kept, the rule {lets:?}"
            ));
        }
        drop(cell);
        let _ = std::fs::remove_file(&copy);
    }
    wrong
}

/// `work` on each state of the child beside the others, and all they say.
async fn each_child<F>(work: impl Fn(Child, std::path::PathBuf) -> F) -> Vec<String>
where
    F: std::future::Future<Output = Vec<String>> + 'static,
{
    let dir = tempfile::tempdir().unwrap();
    let tasks = tokio::task::LocalSet::new();
    let running = CHILDREN.map(|child| tasks.spawn_local(work(child, dir.path().to_path_buf())));
    tasks.await;
    let mut all = Vec::new();
    for one in running {
        all.extend(one.await.unwrap());
    }
    all
}

/// The wrong cells of `parent`'s part of the table.
async fn wrong_cells(parent: Parent) -> Vec<String> {
    let asked = Beaten::owned_by(&key().public_key().to_hex(), false, 1).await;
    let net = std::rc::Rc::new(Net::new(Some(asked.parent)).await);
    each_child(|child, dir| {
        let net = net.clone();
        async move { wrong((parent, child), dir, &net).await }
    })
    .await
}

/// One test for each state of the payment asked about, so they run beside
/// each other.
macro_rules! table {
    ($($name:ident: $parent:ident),* $(,)?) => {
        const TESTED: &[Parent] = &[$(Parent::$parent),*];
        $(#[tokio::test]
        async fn $name() {
            let wrong = wrong_cells(Parent::$parent).await;
            assert!(wrong.is_empty(), "{} wrong cells:\n{}", wrong.len(), wrong.join("\n"));
        })*
    };
}

table! {
    every_road_on_a_live_payment: Live,
    every_road_on_one_taken_as_an_ancestor: TookAsAncestor,
    every_road_on_one_whose_post_is_in_flight: InFlight,
    every_road_on_a_held_payment: LiveHeld,
    every_road_on_a_failed_held_payment: FailedHeld,
    every_road_on_a_failed_payment: Failed,
    every_road_on_one_beaten_at_the_depth: BeatenAtDepth,
    every_road_on_one_beaten_short_of_the_depth: BeatenShort,
    every_road_on_one_whose_competitor_was_let_go: BeatenLetGo,
    every_road_on_a_refused_one_whose_competitor_was_let_go: DoubleSpendLetGo,
}

#[test]
fn every_state_of_the_payment_has_its_test() {
    assert_eq!(TESTED, PARENTS);
    assert_eq!(ROADS.len() * PARENTS.len() * CHILDREN.len(), 1_960);
}
