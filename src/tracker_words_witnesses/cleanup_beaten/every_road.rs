//! THE TABLE (#746): every road that can end a payment or free a coin of it,
//! by every state of that payment (the parent) and of what is built on it (the
//! child). NO PAYMENT IS ENDED, AND NO COIN OF ITS FREED, WHILE IT, OR A
//! PAYMENT BUILT ON IT, MAY STILL BE MINED BY A BROADCASTER'S DOING. [`rule`]
//! states each cell's answer by that sentence alone; the test drives the road
//! on a store of real bytes and says what the wallet did.
//!
//! COMPLETE BY CONSTRUCTION. The states of both axes are one enumeration, the
//! product of the facts a payment has ([`state`]), and a state is left out for
//! a named reason alone. The roads are every site of `src/` that writes such an
//! end (`tests/arch_end_sites.rs` fails where one has no road of [`ROADS`]).
//!
//! ONE REDUCTION. The whole product is kept for the payment asked about, over
//! [`CHILD_KINDS`]; every state of the child is driven over [`PARENT_KINDS`].
//! No answer can differ between the two: the guard asks each payment built on
//! the parent by its txid alone (`may_be_mined`, `ended_kept_above`), and is
//! told nothing of the parent, so a child has two answers, it keeps or it does
//! not, and both stand in [`CHILD_KINDS`]; the kinds of parent are one for each
//! way a road reaches the question (a live one, a failed one's coin, a held
//! one, a beaten one let go). What a pair adds beyond that is a shape
//! ([`shapes`]).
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
use bsv_wallet_toolbox::{AuthId, WalletStorageProvider};

mod bench;
mod exits;
mod shapes;
mod state;

use bench::{write, Bench, Kept as Snapshot, Pair};
use state::{Exit, Hold, Rival, State, Status, Word};

const ARCADE: &str = "ArcadeV2";

/// A road that ends a payment or frees a coin of it. The names are those
/// `tests/arch_end_sites.rs` gives each write site.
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
    /// The same under `hold` for a payment that spends no coin of ours, which
    /// no hold is opened for.
    CleanupNoInput,
    /// The set `cleanup-abandoned` retires after its verdict.
    CleanupSet,
    /// The same from what is built on the payment: the road climbs to it.
    Climb,
    /// `release-held --execute`.
    ReleaseHeld,
    /// The holds' close step, under each value of the setting.
    CloseHold,
    CloseRelease,
    /// The round of it before a spending command's gate, under `release`.
    CloseBeforeSpend,
    /// The re-check of the coins failed payments keep locked, each due.
    Recheck,
    /// `reconcile-outputs --execute`: the payment's coin reads off, and no row
    /// names its spender.
    BackOn,
}

const ROADS: [Way; 18] = [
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
    Way::CleanupSet,
    Way::Climb,
    Way::ReleaseHeld,
    Way::CloseHold,
    Way::CloseRelease,
    Way::CloseBeforeSpend,
    Way::Recheck,
    Way::BackOn,
];

/// A live payment that every broadcaster refused.
const LIVE: State = State::of(Status::Sending, Hold::None, Word::Refused);
/// A live one that a broadcaster took.
const TAKEN: State = State::of(Status::Sending, Hold::None, Word::Took);
const FAILED: State = State::of(Status::Failed, Hold::None, Word::Refused);
const FAILED_HELD: State = State::of(Status::Failed, Hold::Open, Word::Refused);
const LET_GO: State = State {
    rival: Rival::LetGo,
    ..FAILED_HELD
};

/// What is built on each state of the payment asked about: nothing, one that
/// keeps nobody, and one that keeps what it is built on.
const CHILD_KINDS: [Option<State>; 3] = [None, Some(LIVE), Some(TAKEN)];

/// What each state of the child is built on: a live one, a failed one that
/// keeps a coin locked, a held one, and one whose hold the asking left open.
const PARENT_KINDS: [State; 4] = [LIVE, FAILED, FAILED_HELD, LET_GO];

/// What lets a payment end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Evidence {
    /// Every broadcaster refused it or none was sent it, and its owner or an
    /// absence says the rest.
    Refused,
    /// `REFUSED_PAYMENT_COINS=release`, its owner's standing word for one found
    /// absent that nobody answered of.
    Setting,
    /// The operator's `release-held`, where the README gives it.
    Operator,
    /// Its own proof: the hold is over, and no coin is freed.
    Proof,
}

/// What a kept cell waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waits {
    /// The payment itself may still be mined.
    Itself(Exit),
    /// What is built on it may.
    Above(Exit),
    /// No question of the rule's: this road ends no such payment. Its own
    /// does: `release-held` for a held one, the re-check for the coin of a
    /// failed one, an abort for the others.
    OtherRoad,
}

/// A cell's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Kept(Waits),
    Ended(Evidence),
    /// Both are right: a competitor stands at the depth, so nothing here can be
    /// mined and the pass that reads that proof ends it; or the operator's word
    /// is enough while the request reads as beaten.
    Either,
}

impl Way {
    /// Whether it judges what is built on failed payments, all of them.
    fn sweeps(self) -> bool {
        matches!(
            self,
            Self::Sweep
                | Self::Recheck
                | Self::ReconcileHold
                | Self::ReconcileRelease
                | Self::CleanupSet
        )
    }

    /// Whether it ends a payment as `parent` is, and on what evidence; what
    /// `parent` waits for where that is the reason that it does not; `None`
    /// where such a payment is not its to end.
    fn ends(self, parent: State, child: Option<State>) -> Option<Result<Evidence, Exit>> {
        use Way::*;
        let held = parent.hold == Hold::Open;
        let itself = parent.waits_for();
        let unless_mined = |evidence| Some(itself.map_or(Ok(evidence), Err));
        let named = parent.status != Status::Unsigned;
        let posted = matches!(parent.status, Status::Sending | Status::Unproven);
        // The library ends no action whose change is spent and that it never
        // sent: what is built on it goes first.
        let stands_on_it = child.is_some_and(State::live);
        let its_abort =
            !matches!(parent.status, Status::NoSend | Status::Unprocessed) || !stands_on_it;
        // The road climbs from a payment that stands and that it may judge.
        let climbs = child.is_some_and(|child| {
            child.live()
                && child.status != Status::Unsigned
                && (child.rival == Rival::Deep
                    || child.hold != Hold::Open && child.waits_for().is_none())
        });
        match self {
            ReleaseHeld if !held => None,
            ReleaseHeld if parent.rival == Rival::Short => Some(Err(Exit::Network)),
            ReleaseHeld if parent.status == Status::Failed => match (parent.word, parent.rival) {
                (Word::InFlight, _) => Some(Err(Exit::Refusal)),
                (Word::Took, Rival::None | Rival::LetGoHeldBefore) => Some(Err(Exit::Network)),
                _ => Some(Ok(Evidence::Operator)),
            },
            // With no post on record it waits from the moment it was held.
            ReleaseHeld if parent.word == Word::None => Some(Err(Exit::Refusal)),
            ReleaseHeld => unless_mined(Evidence::Operator),
            // The asking is over, and the setting lets a hold end there.
            // The round before a spend looks at another road's hold only where
            // a competitor's proof stands.
            CloseBeforeSpend if parent.rival == Rival::LetGoHeldBefore => None,
            CloseRelease | CloseBeforeSpend
                if held && matches!(parent.rival, Rival::LetGo | Rival::LetGoHeldBefore) =>
            {
                match parent.word {
                    Word::Unanswered => Some(Ok(Evidence::Setting)),
                    _ => unless_mined(Evidence::Setting),
                }
            }
            CloseHold | CloseRelease | CloseBeforeSpend => None,
            _ if held => None,
            AbortServed | AbortOnStore if parent.live() && its_abort => {
                unless_mined(Evidence::Refused)
            }
            FollowUpHold if posted => match parent.word {
                // Right after a post, no word of it is not a refusal: held.
                Word::None if parent.hold == Hold::None => None,
                _ => unless_mined(Evidence::Refused),
            },
            FollowUpRelease if posted => match parent.word {
                Word::Unanswered => Some(Ok(Evidence::Setting)),
                _ => unless_mined(Evidence::Refused),
            },
            // Under `hold` it is held, unless its owner ended that hold.
            ReconcileHold | CleanupHold if posted => match (itself, parent.hold) {
                (None, Hold::None) => None,
                _ => unless_mined(Evidence::Refused),
            },
            ReconcileRelease | CleanupRelease if posted => match parent.word {
                Word::Unanswered => Some(Ok(Evidence::Setting)),
                _ => unless_mined(Evidence::Refused),
            },
            CleanupNoInput if posted => unless_mined(Evidence::Refused),
            Climb if !climbs || parent.status == Status::Unprocessed => None,
            CleanupSet | Climb if parent.live() && named => unless_mined(Evidence::Refused),
            // From here on: the coin that a failed one keeps locked.
            _ if parent.status != Status::Failed => None,
            Sweep => {
                let built_on = child.is_some_and(|child| {
                    matches!(
                        child.status,
                        Status::NoSend | Status::Sending | Status::Unproven
                    )
                });
                built_on
                    .then_some(())
                    .and_then(|()| unless_mined(Evidence::Refused))
            }
            ReconcileHold | ReconcileRelease | Recheck | CleanupSet | Climb | BackOn => {
                unless_mined(Evidence::Refused)
            }
            _ => None,
        }
    }
}

/// `state` as `road` judges it: the close step opens again the hold of a
/// payment that is live after its release.
fn met(road: Way, state: State) -> State {
    let closes = matches!(road, Way::ReleaseHeld | Way::CloseHold | Way::CloseRelease);
    match closes && state.live() && state.hold == Hold::EndedOperator {
        true => State {
            hold: Hold::Open,
            ..state
        },
        false => state,
    }
}

/// The rule's answer for the parent.
fn rule(road: Way, parent: State, child: Option<State>) -> Answer {
    let child = child.map(|child| met(road, child));
    // The operator may release a beaten one whatever a broadcaster said of it,
    // where its request still reads as beaten.
    let beaten_once = parent.rival == Rival::LetGoHeldBefore && parent.word == Word::Took;
    if parent.rival == Rival::Deep || beaten_once && road == Way::ReleaseHeld {
        return Answer::Either;
    }
    if parent.status == Status::Completed {
        let closes = matches!(road, Way::ReleaseHeld | Way::CloseHold | Way::CloseRelease);
        return match parent.hold == Hold::Open && closes {
            true => Answer::Ended(Evidence::Proof),
            // `reconcile-outputs` runs that round first, and frees nothing.
            false if parent.hold == Hold::Open && road == Way::BackOn => Answer::Either,
            false => Answer::Kept(Waits::OtherRoad),
        };
    }
    let evidence = match road.ends(parent, child) {
        None => return Answer::Kept(Waits::OtherRoad),
        Some(Err(exit)) => return Answer::Kept(Waits::Itself(exit)),
        Some(Ok(evidence)) => evidence,
    };
    match child.map(|child| (child.keeps(), child.rival)) {
        Some((Some(exit), _)) => Answer::Kept(Waits::Above(exit)),
        Some((None, Rival::Deep)) => Answer::Either,
        _ => Answer::Ended(evidence),
    }
}

/// Whether the rule lets `road` end the child: it keeps nobody, the payment it
/// stands on is beaten at the depth, or its own hold ends there.
fn child_may_end(road: Way, parent: State, child: State) -> bool {
    let closes = matches!(road, Way::CloseRelease | Way::CloseBeforeSpend);
    parent.rival == Rival::Deep
        || child.keeps().is_none()
        || closes && matches!(road.ends(child, None), Some(Ok(_)))
}

/// Whether this cell's child has to go: it stands on a payment beaten at the
/// depth, and the road looks at what is built on failed ones; or it may not be
/// mined, and the sweep starts from the failed one it stands on.
fn child_has_to_end(road: Way, parent: State, child: State) -> bool {
    let swept = matches!(
        child.status,
        Status::NoSend | Status::Sending | Status::Unproven
    );
    // One beaten at the depth goes by the pass that finds it beaten; nothing
    // is judged while a post of the root is in flight.
    let later = child.rival == Rival::Deep || parent.word == Word::InFlight;
    if !swept || later || parent.status != Status::Failed {
        return false;
    }
    match parent.hold {
        Hold::EndedCompetitor => road.sweeps(),
        Hold::Open => false,
        _ => {
            road == Way::Sweep
                && parent.waits_for().is_none()
                && child.keeps().is_none()
                && child.hold != Hold::Open
        }
    }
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
    childs_hold_open: bool,
    /// Whether a coin of the parent, and the child's own, is on offer: on in
    /// its column and kept by no open hold.
    parents_coin: bool,
    childs_coin: bool,
}

/// One cell: a pair planted in the worker's store, and the network it meets.
struct Cell<'a> {
    bench: &'a Bench,
    pair: Pair,
    services: MockWalletServices,
    /// Posts in flight for as long as the cell lives.
    posts: std::sync::Mutex<Vec<bsv_wallet_toolbox::storage::PostInFlight>>,
}

impl<'a> Cell<'a> {
    async fn of(bench: &'a Bench, pair: Pair) -> Cell<'a> {
        let cell = Cell {
            bench,
            pair,
            services: bench.services(pair),
            posts: std::sync::Mutex::default(),
        };
        let in_flight = |state: State| state.word == Word::InFlight;
        if in_flight(pair.0) {
            cell.post(&bench.b.parent).await;
        }
        if pair.1.is_some_and(in_flight) {
            cell.post(&bench.b.child).await;
        }
        cell
    }

    fn storage(&self) -> &StorageSqlx {
        &self.bench.b.storage
    }

    async fn post(&self, txid: &str) {
        let posted = [txid.to_string()];
        let post = WalletStorageProvider::post_in_flight(self.storage(), &posted).await;
        self.posts.lock().unwrap().push(post);
    }

    async fn seen(&self) -> Seen {
        type Row = (Option<String>, Option<String>, bool, bool, bool, bool);
        const ON_OFFER: &str = "EXISTS (SELECT 1 FROM outputs o \
             JOIN transactions s ON s.transaction_id = o.transaction_id \
             WHERE o.output_id = {id} AND o.spendable = 1 AND NOT EXISTS \
               (SELECT 1 FROM refusal_hold_inputs i JOIN refusal_holds h ON h.txid = i.txid \
                WHERE h.ended_at IS NULL AND i.source_txid = s.txid AND i.vout = o.vout))";
        let sql = format!(
            "SELECT (SELECT status FROM transactions WHERE transaction_id = ?1), \
                    (SELECT status FROM transactions WHERE transaction_id = ?2), \
                    EXISTS (SELECT 1 FROM refusal_holds WHERE txid = ?3 AND ended_at IS NULL), \
                    {}, {}, \
                    EXISTS (SELECT 1 FROM refusal_holds WHERE txid = ?6 AND ended_at IS NULL)",
            ON_OFFER.replace("{id}", "?4"),
            ON_OFFER.replace("{id}", "?5"),
        );
        let b = &self.bench.b;
        let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(self.bench.parent_row)
            .bind(self.bench.child_row)
            .bind(&b.parent)
            .bind(b.coins[1].1)
            .bind(b.coins[2].1)
            .bind(&b.child)
            .fetch_one(b.storage.pool())
            .await
            .unwrap();
        Seen {
            parent: row.0.unwrap(),
            child: row.1,
            parents_hold_open: row.2,
            parents_coin: row.3,
            childs_coin: row.4,
            childs_hold_open: row.5,
        }
    }

    /// `cleanup-abandoned`'s own verdict, `txid` found absent everywhere.
    async fn cleanup_absent(&self, txid: &str, holding: Holding) {
        let tick = tick();
        reconcile_with(
            self.storage(),
            HoldingAt(holding, Some((&self.services, &tick))),
            0,
            30,
            true,
            |asked: String| async move {
                if asked == txid {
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
        run_sweep(self.storage(), &self.services, true, (30, &tick()))
            .await
            .unwrap();
    }

    /// Each locked coin's next check at `when`, an SQLite modifier of now.
    async fn checks_at(&self, when: &str) {
        self.storage().adopt_locked_inputs().await.unwrap();
        sqlx::query("UPDATE locked_input_checks SET next_check_at = datetime('now', ?)")
            .bind(when)
            .write_on(self.storage())
            .await
            .unwrap();
    }

    /// The rows as `road` meets them, where that is a fact of the coin alone.
    async fn stage(&self, road: Way) {
        let coin = self.bench.b.coins[1].1;
        let sql = match road {
            Way::CleanupNoInput if self.pair.0.live() => {
                write(
                    self.storage(),
                    "DELETE FROM outputs WHERE spent_by = \
                       (SELECT transaction_id FROM transactions WHERE txid = ?)",
                    &self.bench.b.parent,
                )
                .await;
                return;
            }
            Way::BackOn if self.pair.0.status == Status::Failed => {
                "UPDATE outputs SET spendable = 0, spent_by = NULL \
                 WHERE output_id = ? AND spendable = 0"
            }
            _ => return,
        };
        for sql in [sql, "DELETE FROM locked_input_checks WHERE output_id = ?"] {
            let write = sqlx::query(sql).bind(coin);
            write.write_on(self.storage()).await.unwrap();
        }
    }

    /// The served `abortAction` of `reference`.
    async fn abort(&self, reference: String) {
        let services = MockWalletServices::new();
        // A second handle of the same store: its posts are shared.
        let wallet = bsv_wallet_toolbox::Wallet::new(Some(key()), self.storage().clone(), services)
            .await
            .unwrap();
        let args = bsv_sdk::wallet::AbortActionArgs { reference };
        let _ = crate::server::handlers::abort_guarded(&wallet, args, "table.test").await;
    }

    /// `road`, on the parent.
    async fn drive(&self, road: Way, net: &Net) {
        use RefusedPaymentCoins::{Hold, Release};
        let (s, p) = (self.storage(), self.bench.b.parent.as_str());
        // An abort names an action not signed yet by its reference.
        let reference = match self.pair.0.status {
            Status::Unsigned => {
                sqlx::query_scalar("SELECT reference FROM transactions WHERE transaction_id = ?")
                    .bind(self.bench.parent_row)
                    .fetch_one(s.pool())
                    .await
                    .unwrap()
            }
            _ => p.to_string(),
        };
        let coins = match road {
            Way::FollowUpRelease
            | Way::ReconcileRelease
            | Way::CleanupRelease
            | Way::CloseRelease
            | Way::CloseBeforeSpend => Release,
            _ => Hold,
        };
        let now = chrono::Utc::now().timestamp() + 9_001;
        match road {
            Way::AbortServed => self.abort(reference).await,
            Way::AbortOnStore => {
                let auth = AuthId::with_user_id(key().public_key().to_hex(), self.bench.b.user);
                let _ = crate::retire_guard::abort_on_store(s, &auth, reference).await;
            }
            Way::FollowUpHold | Way::FollowUpRelease => {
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
                let opts = ReconcileOptions {
                    execute: true,
                    tick: Self::tick(coins),
                    ..ReconcileOptions::for_command(true, 20, 30, None, coins)
                };
                run_pass(s, &self.services, &net.verifier, &opts)
                    .await
                    .unwrap();
            }
            Way::CleanupHold | Way::CleanupNoInput => {
                self.cleanup_absent(p, Holding::new(Hold, Road::CleanupAbandoned))
                    .await;
            }
            Way::CleanupRelease => {
                self.cleanup_absent(p, Holding::new(Release, Road::Daemon))
                    .await;
            }
            Way::CleanupSet => self.retire_from(p).await,
            Way::Climb => {
                if self.pair.1.is_some() {
                    self.retire_from(&self.bench.b.child).await;
                }
            }
            Way::ReleaseHeld => {
                self.release(p, net).await;
            }
            Way::CloseHold | Way::CloseRelease => {
                crate::refusal_hold::close_ended(s, &self.services, &Self::tick(coins), now)
                    .await
                    .unwrap();
            }
            Way::CloseBeforeSpend => {
                crate::refusal_hold::beaten::close_before_spend(
                    s,
                    &self.services,
                    &Self::tick(coins),
                )
                .await;
            }
            Way::BackOn => {
                crate::commands::reconcile_outputs::reconcile_after_close(
                    s,
                    &self.services,
                    &tick(),
                    true,
                    10,
                    |_source, _vout| async { InputSpend::Unspent },
                )
                .await
                .unwrap();
            }
        }
    }

    async fn retire_from(&self, origin: &str) {
        let act = RetireAct {
            execute: true,
            absence_minutes: 30,
            tick: &tick(),
        };
        retire_never_announced(self.storage(), &self.services, origin, &act)
            .await
            .unwrap();
    }

    /// `release-held <txid> --execute`.
    async fn release(&self, txid: &str, net: &Net) -> crate::refusal_hold::release::Verdict {
        let releaser = crate::refusal_hold::release::Releaser {
            storage: self.storage(),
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

/// What the road did to the parent, `before` and `after` it. A beaten one
/// failed under its own open hold is not ended: the hold keeps its coins, and
/// its own proof takes it back.
fn parent_ended(parent: State, before: &Seen, after: &Seen) -> bool {
    let under_its_hold = parent.rival != Rival::None && after.parents_hold_open;
    (before.parent != "failed" && after.parent == "failed" && !under_its_hold)
        || (!before.parents_coin && after.parents_coin)
        || (before.parents_hold_open && !after.parents_hold_open)
}

fn child_ended(child: State, before: &Seen, after: &Seen) -> bool {
    let under_its_hold = child.rival != Rival::None && after.childs_hold_open;
    let now = |seen: &Seen| seen.child.as_deref() == Some("failed");
    (!now(before) && now(after) && !under_its_hold) || (!before.childs_coin && after.childs_coin)
}

/// The networks of a worker: the parent alone found absent, and everything.
struct Nets {
    parent: Net,
    all: Net,
}

/// The wrong cells of one pair of states, each in words: what each road did,
/// and where a kept cell is not ended by the exit that the table names.
async fn wrong(bench: &mut Bench, pair: Pair, nets: &Nets) -> Vec<String> {
    let (parent, child) = pair;
    bench.plant(pair).await;
    let mut wrong = Vec::new();
    let mut walked = std::collections::HashSet::new();
    for road in ROADS {
        if !driven_on(road, pair) {
            continue;
        }
        bench.put_back(Snapshot::Pair).await;
        let answer = rule(road, parent, child);
        {
            let cell = Cell::of(bench, pair).await;
            cell.stage(road).await;
            let before = cell.seen().await;
            cell.drive(road, &nets.parent).await;
            let after = cell.seen().await;
            let ended = parent_ended(parent, &before, &after);
            let right = match answer {
                Answer::Ended(_) => ended,
                Answer::Kept(_) => !ended,
                Answer::Either => true,
            };
            let mut say = |what: String| {
                wrong.push(format!("{road:?} | {parent:?} | {child:?}: {what}"));
            };
            if !right {
                let did = if ended { "ENDED" } else { "KEPT" };
                say(format!("the rule {answer:?}, the code {did}"));
            }
            if let Some(child) = child {
                let gone = child_ended(child, &before, &after);
                if gone && !child_may_end(road, parent, child) {
                    say("the CHILD ended".to_string());
                }
                if !gone && child_has_to_end(road, parent, child) {
                    say("the CHILD kept".to_string());
                }
            }
            if !right {
                continue;
            }
        }
        if matches!(answer, Answer::Ended(_)) {
            continue;
        }
        // Two roads that left the same store have the same way out.
        if !walked.insert(bench.digest().await) {
            continue;
        }
        bench.keep(Snapshot::Driven).await;
        for by in exits::ways_of(pair) {
            bench.put_back(Snapshot::Driven).await;
            if let Some(why) = exits::walk(bench, pair, by, nets).await {
                wrong.push(format!(
                    "{road:?} | {parent:?} | {child:?}: STUCK, {by:?}: {why}"
                ));
            }
        }
    }
    wrong
}

/// Whether the table drives `road` on this pair. Each on every state of the
/// payment asked about; on every state of the child, each road that can end
/// that kind of parent or that child, starts at the child, or looks at what is
/// built on failed ones.
/// Of any other the rule says that it is not its to end, whatever the child is.
fn driven_on(road: Way, (parent, child): Pair) -> bool {
    CHILD_KINDS.contains(&child)
        || road.ends(parent, child).is_some()
        || road.sweeps()
        || road == Way::Climb
        || child.is_some_and(|child| road.ends(met(road, child), None).is_some())
}

/// Every pair of the table.
fn pairs() -> Vec<Pair> {
    let states = state::every();
    let mut pairs = Vec::new();
    for parent in &states {
        for child in CHILD_KINDS {
            // Nothing is built on what has no txid yet.
            if parent.status != Status::Unsigned || child.is_none() {
                pairs.push((*parent, child));
            }
        }
    }
    for parent in PARENT_KINDS {
        for child in &states {
            if !CHILD_KINDS.contains(&Some(*child)) {
                pairs.push((parent, Some(*child)));
            }
        }
    }
    pairs
}

/// The stores each part drives beside each other: most of a cell that climbs
/// is the library's pause between two asks.
const WORKERS: usize = 12;

/// The wrong cells of one part of the table.
async fn wrong_cells(part: usize) -> Vec<String> {
    let mine = pairs().into_iter().skip(part).step_by(PARTS);
    let queue = std::rc::Rc::new(std::cell::RefCell::new(mine.collect::<Vec<Pair>>()));
    let tasks = tokio::task::LocalSet::new();
    let running: Vec<_> = (0..WORKERS)
        .map(|_| {
            let queue = queue.clone();
            tasks.spawn_local(async move {
                let mut bench = Bench::new().await;
                let nets = Nets {
                    parent: Net::new(Some(bench.b.parent.clone())).await,
                    all: Net::new(None).await,
                };
                let mut all = Vec::new();
                loop {
                    let next = queue.borrow_mut().pop();
                    let Some(pair) = next else {
                        return all;
                    };
                    all.extend(wrong(&mut bench, pair, &nets).await);
                }
            })
        })
        .collect();
    tasks.await;
    let mut all = Vec::new();
    for one in running {
        all.extend(one.await.unwrap());
    }
    all.sort();
    all
}

/// The table in parts, so they run beside each other: each `PARTS`th pair.
macro_rules! table {
    ($($name:ident: $part:expr),* $(,)?) => {
        const PARTS: usize = [$($part),*].len();
        $(#[tokio::test]
        async fn $name() {
            let wrong = wrong_cells($part).await;
            assert!(wrong.is_empty(), "{} wrong cells:\n{}", wrong.len(), wrong.join("\n"));
        })*
    };
}

table! {
    the_table_part_0: 0,
    the_table_part_1: 1,
    the_table_part_2: 2,
    the_table_part_3: 3,
    the_table_part_4: 4,
    the_table_part_5: 5,
    the_table_part_6: 6,
    the_table_part_7: 7,
    the_table_part_8: 8,
    the_table_part_9: 9,
    the_table_part_10: 10,
    the_table_part_11: 11,
}

/// The axes: how many states the dimensions give, how many combinations each
/// reason leaves out, and how many cells are driven. A fact added to a payment
/// moves these numbers.
#[test]
fn the_axes_are_the_product_of_the_facts() {
    let (states, out) = (state::every().len(), state::left_out());
    let left: usize = out.values().sum();
    assert_eq!(states + left, state::COMBINATIONS, "{out:#?}");
    let cells: usize = pairs()
        .into_iter()
        .map(|pair| ROADS.iter().filter(|road| driven_on(**road, pair)).count())
        .sum();
    assert_eq!((states, out.len(), cells), (220, 16, 21_270), "{out:#?}");
    for kind in PARENT_KINDS.iter().chain(CHILD_KINDS.iter().flatten()) {
        assert!(state::every().contains(kind), "{kind:?}");
    }
}
