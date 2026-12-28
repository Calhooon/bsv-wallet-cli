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
//! THE PAIRS. Every state of the payment asked about is driven under each of
//! [`CHILD_KINDS`], one for each arm of the guard that a child's answer comes
//! from; every state of the child over each of [`PARENT_KINDS`], one for each
//! way a road reaches the question. A failed payment keeps its own coin locked, as
//! every road leaves it; and one on a failed payment is driven a second time over
//! one that gave its coins back ([`wrong_over_one_given_back`]). What more than two payments add is a shape
//! ([`shapes`]).
//!
//! THE WHOLE TABLE IS LONG: two hours of four threads. The check of its own
//! (`rule-table` in `.github/workflows/ci.yml`) drives EVERY state five times:
//! alone; built on a failed payment and on a live one that keep it from nothing, so
//! that none is seen only under a payment that hides it; and with a failed payment
//! and a live one built on it that may still be mined ([`BUILT_ON_EVERY`]). It
//! drives each kind over each kind too ([`NAMED`], [`NAMED_BEFORE`]). The whole of it runs before a
//! change of `retire_guard.rs`, of a hold or of a road lands, and on a release's
//! commit:
//!
//! ```bash
//! EVERY_ROAD=0/1 cargo nextest run --bin bsv-wallet the_table_part
//! ```
//!
//! (`EVERY_ROAD=0/3`, `1/3` and `2/3` are its thirds; `EVERY_ROAD_ONLY=Hint` beside it
//! drives the pairs of them that name that fact, or one of several with a comma
//! between, and alone those of the check.)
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
use state::{Exit, Hold, Place, Rival, State, Status, Word};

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

const SHORT: State = State {
    rival: Rival::Short,
    ..FAILED_HELD
};
const DEEP: State = State {
    rival: Rival::Deep,
    ..State::of(Status::Failed, Hold::EndedCompetitor, Word::Refused)
};
const LIVE_HELD: State = State::of(Status::Sending, Hold::Open, Word::Refused);

/// What is built on each state of the payment asked about: nothing, and one of
/// each kind that a road or the guard tells from another.
const CHILD_KINDS: [Option<State>; 14] = [
    None,
    Some(LIVE),
    Some(TAKEN),
    Some(State::of(Status::Sending, Hold::None, Word::Contends)),
    Some(State::of(Status::Sending, Hold::None, Word::InFlight)),
    Some(State::of(Status::Sending, Hold::None, Word::Unanswered)),
    Some(State::of(Status::Sending, Hold::None, Word::Orphan)),
    Some(LIVE_HELD),
    Some(State::of(Status::Failed, Hold::None, Word::Took)),
    Some(State::of(Status::Failed, Hold::None, Word::Contends)),
    Some(State::of(Status::Failed, Hold::None, Word::Unanswered)),
    Some(FAILED_HELD),
    Some(SHORT),
    Some(State {
        place: Place::Request,
        ..State::of(Status::Completed, Hold::None, Word::Took)
    }),
];

/// What each state of the child is built on: one for each way a road reaches the
/// question. A live one, refused and held; a failed one that keeps a coin locked,
/// and held; one beaten at the depth, short of it, and with the asking over; and
/// one never handed over by itself.
const PARENT_KINDS: [State; 8] = [
    LIVE,
    LIVE_HELD,
    FAILED,
    FAILED_HELD,
    DEEP,
    SHORT,
    LET_GO,
    State::of(Status::NoSend, Hold::None, Word::None),
];

/// The kinds of parent that every kind of child is driven over whatever is
/// drawn, beside [`PARENT_KINDS`]: one that a broadcaster keeps by each word.
const NAMED: [State; 6] = [
    TAKEN,
    State::of(Status::Sending, Hold::None, Word::Orphan),
    State::of(Status::Sending, Hold::None, Word::Unanswered),
    State::of(Status::Sending, Hold::None, Word::Contends),
    State::of(Status::Failed, Hold::None, Word::Took),
    State::of(Status::Failed, Hold::None, Word::Unanswered),
];

/// What the check builds on EVERY state of a payment: a failed one that a
/// broadcaster may still have, and a live one that a broadcaster took.
const BUILT_ON_EVERY: [State; 2] = [
    State::of(Status::Failed, Hold::None, Word::Unanswered),
    TAKEN,
];

/// A payment beaten under an earlier version, whose competitor nobody has looked
/// for and which a broadcaster took: no `release-held` of it ends it, so the road
/// that it keeps from an end has to hold it. The check builds it on each of
/// [`PARENT_KINDS`], a held one among them.
const NAMED_BEFORE: State = State {
    rival: Rival::Named,
    ..State::of(Status::Failed, Hold::EndedUnproven, Word::Took)
};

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
        let by_its_word = State {
            rival: Rival::None,
            ..parent
        }
        .waits_for();
        let unless_mined = |evidence| Some(itself.map_or(Ok(evidence), Err));
        let named = parent.status != Status::Unsigned;
        let posted = matches!(parent.status, Status::Sending | Status::Unproven);
        // The library ends no action whose change is spent and that it never
        // sent: what is built on it goes first.
        let stands_on_it = child.is_some_and(State::live);
        let its_abort = !parent.unsent() || !stands_on_it;
        // The road climbs from a payment that stands and that it may judge.
        let climbs = child.is_some_and(|child| {
            child.live()
                && child.status != Status::Unsigned
                && (child.dead() || child.hold != Hold::Open && child.waits_for().is_none())
        });
        match self {
            ReleaseHeld if !held => None,
            ReleaseHeld if parent.rival == Rival::Short => Some(Err(Exit::Network)),
            ReleaseHeld if parent.taken_over_its_name() => Some(Err(Exit::Network)),
            ReleaseHeld if parent.status == Status::Failed => match (parent.word, parent.rival) {
                (Word::InFlight, _) => Some(Err(Exit::Refusal)),
                (Word::Took, Rival::None) => Some(Err(Exit::Network)),
                _ => Some(Ok(Evidence::Operator)),
            },
            // With no post on record it waits from the moment it was held.
            ReleaseHeld if parent.word == Word::None => Some(Err(Exit::Refusal)),
            // Asked for once, a competitor is waited for no more.
            ReleaseHeld => Some(by_its_word.map_or(Ok(Evidence::Operator), Err)),
            // The asking is over, and the setting lets a hold end there.
            // The round before a spend looks at another road's hold only where
            // a competitor's proof stands.
            CloseBeforeSpend if parent.rival == Rival::LetGoHeldBefore => None,
            // Its request alone said that this one was beaten.
            CloseRelease
                if (parent.rival, parent.place) == (Rival::LetGoHeldBefore, Place::Purged) =>
            {
                None
            }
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
            // The library aborts none that its own row says was accepted.
            AbortServed | AbortOnStore if parent.status == Status::Unproven => None,
            AbortServed | AbortOnStore if parent.live() && its_abort => {
                unless_mined(Evidence::Refused)
            }
            // One the library's own row says was accepted is no follow-up's.
            FollowUpHold | FollowUpRelease if parent.status != Status::Sending => None,
            FollowUpHold if posted => match parent.word {
                // Right after a post, no word of it is not a refusal: held, and held
                // again where the proof that ended its hold is gone.
                Word::None
                    if matches!(parent.hold, Hold::None | Hold::Retired | Hold::EndedProof) =>
                {
                    None
                }
                _ => unless_mined(Evidence::Refused),
            },
            FollowUpRelease if posted => match parent.word {
                Word::Unanswered => Some(Ok(Evidence::Setting)),
                _ => unless_mined(Evidence::Refused),
            },
            // Under `hold` it is held, unless its owner ended that hold.
            ReconcileHold | CleanupHold if posted => match (itself, parent.hold) {
                // A hold that a proof ended is opened again where that is gone.
                (None, Hold::None | Hold::Retired | Hold::EndedProof) => None,
                _ => unless_mined(Evidence::Refused),
            },
            ReconcileRelease | CleanupRelease if posted => match parent.word {
                Word::Unanswered => Some(Ok(Evidence::Setting)),
                _ => unless_mined(Evidence::Refused),
            },
            CleanupNoInput if posted => unless_mined(Evidence::Refused),
            // The library's climb passes no payment of these words.
            Climb if matches!(parent.status, Status::Unprocessed | Status::NonFinal) => None,
            Climb if !climbs => None,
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
/// payment that is live, or was taken, after its release, and a pass under `release` marks what
/// that setting ended before.
fn met(road: Way, state: State) -> State {
    let closes = matches!(road, Way::ReleaseHeld | Way::CloseHold | Way::CloseRelease);
    // A take that its request does not say opens none: it is kept as any other
    // failed payment that a broadcaster took.
    let on_the_request = state.taken_since() && !state.place.since_the_release();
    let since = state.live() && state.hold == Hold::EndedOperator || on_the_request;
    match closes && since {
        true => State {
            hold: Hold::Open,
            ..state
        },
        false => marked(road, state),
    }
}

/// `state` once a pass under `release` has marked what that setting ended before.
fn marked(road: Way, state: State) -> State {
    // Under `release` one that failed with notes alone was ended by the setting.
    let release = matches!(
        road,
        Way::FollowUpRelease | Way::ReconcileRelease | Way::CleanupRelease | Way::CloseRelease
    );
    let by_notes = state.status == Status::Failed
        && matches!(state.place, Place::Notes | Place::Hint)
        && state.word == Word::Unanswered;
    // Not one that was held once, or beaten: another road's.
    match release && by_notes && state.hold == Hold::None && state.rival == Rival::None {
        true => State {
            hold: Hold::Retired,
            ..state
        },
        false => state,
    }
}

/// `child` once `road` has looked at the coin that it keeps locked itself. As the
/// payment that keeps that coin a failed one is kept by an orphan's word too, and the
/// re-check of locked coins holds it; where its request names a competitor, that hold
/// says that it may be beaten, which keeps what it is built on until its own end.
fn held_for_its_own_coin(road: Way, child: State) -> State {
    let checks = matches!(
        road,
        Way::Recheck | Way::ReconcileHold | Way::ReconcileRelease
    );
    let named = (child.status, child.hold, child.rival)
        == (Status::Failed, Hold::EndedProof, Rival::LetGoHeldBefore);
    match checks && named && child.word == Word::Orphan {
        true => State {
            hold: Hold::Open,
            ..child
        },
        false => child,
    }
}

/// The rule's answer for the parent.
fn rule(road: Way, parent: State, child: Option<State>) -> Answer {
    // A live payment is judged and ended before the pass gets to locked coins.
    let locked = parent.status == Status::Failed;
    let child = child.map(|child| match (met(road, child), locked) {
        (child, true) => held_for_its_own_coin(road, child),
        (child, false) => child,
    });
    // `release-held` opens the hold that is due first, asks for the competitor,
    // and may end that hold where none is found.
    let opens = parent.rival == Rival::Named
        && !matches!(parent.hold, Hold::Open | Hold::EndedUnproven)
        && road == Way::ReleaseHeld;
    // It looks first, too, at an open hold whose competitor's block is replaced.
    let looks =
        parent.rival == Rival::Replaced && parent.hold == Hold::Open && road == Way::ReleaseHeld;
    if parent.dead() || opens || looks {
        return Answer::Either;
    }
    if parent.status == Status::Completed {
        let closes = matches!(road, Way::ReleaseHeld | Way::CloseHold | Way::CloseRelease);
        // Its row keeps a competitor's proof: which one stands is asked first.
        if closes && parent.rival == Rival::Replaced {
            return Answer::Either;
        }
        let open = parent.hold == Hold::Open && parent.rival != Rival::Short;
        return match open && closes {
            true => Answer::Ended(Evidence::Proof),
            // `reconcile-outputs` runs that round first, and frees nothing.
            // So does the round before a spend, of one held as beaten.
            false
                if parent.hold == Hold::Open
                    && (road == Way::BackOn
                        || road == Way::CloseBeforeSpend && parent.rival != Rival::None) =>
            {
                Answer::Either
            }
            false => Answer::Kept(Waits::OtherRoad),
        };
    }
    let evidence = match road.ends(marked(road, parent), child) {
        None => return Answer::Kept(Waits::OtherRoad),
        Some(Err(exit)) => return Answer::Kept(Waits::Itself(exit)),
        Some(Ok(evidence)) => evidence,
    };
    match child.map(|child| (child.keeps(), child.dead())) {
        Some((Some(exit), _)) => Answer::Kept(Waits::Above(exit)),
        Some((None, true)) => Answer::Either,
        _ => Answer::Ended(evidence),
    }
}

/// Whether the rule lets `road` end the child: it keeps nobody, the payment it
/// stands on is beaten at the depth, or its own hold ends there.
fn child_may_end(road: Way, parent: State, child: State) -> bool {
    let child = marked(road, child);
    let closes = matches!(road, Way::CloseRelease | Way::CloseBeforeSpend);
    // Its hold ends under the competitor that was not found again.
    let under = closes
        && matches!(parent.rival, Rival::LetGo | Rival::LetGoHeldBefore)
        && child.hold == Hold::Open
        && matches!(child.word, Word::None | Word::Refused | Word::Unanswered);
    under
        || parent.dead()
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
    let later = child.dead() || parent.rival == Rival::Replaced || parent.word == Word::InFlight;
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
    /// The word of the parent's request, and whether a mark on it says that a
    /// road judged the payment.
    request: Option<String>,
    judged: bool,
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
        type Row = (
            Option<String>,
            Option<String>,
            bool,
            bool,
            bool,
            bool,
            Option<String>,
            bool,
        );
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
                    EXISTS (SELECT 1 FROM refusal_holds WHERE txid = ?6 AND ended_at IS NULL), \
                    (SELECT status FROM proven_tx_reqs WHERE txid = ?3), \
                    EXISTS (SELECT 1 FROM proven_tx_reqs WHERE txid = ?3 \
                      AND COALESCE(history ->> '$.posts.retired', history ->> '$.retired'))",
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
            request: row.6,
            judged: row.7,
        }
    }

    /// The coins on offer that a payment which may still be mined spends, in words.
    async fn wrongly_on_offer(&self) -> Vec<String> {
        wrongly_on_offer(self.storage()).await
    }

    /// What the store knows of who has the payment, and what is built on it.
    async fn known(&self) -> [Known; 2] {
        let b = &self.bench.b;
        [
            Known::of(&b.storage, &b.parent).await,
            Known::of(&b.storage, &b.child).await,
        ]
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
        match road {
            Way::CleanupNoInput if self.pair.0.live() => {
                write(
                    self.storage(),
                    "DELETE FROM outputs WHERE spent_by = \
                       (SELECT transaction_id FROM transactions WHERE txid = ?)",
                    &self.bench.b.parent,
                )
                .await;
            }
            Way::BackOn if self.pair.0.status == Status::Failed => {
                self.nobodys(self.bench.b.coins[1].1).await;
            }
            _ => {}
        }
    }

    /// The locked `coin` reads off, and no row names its spender.
    async fn nobodys(&self, coin: i64) {
        for sql in [
            "UPDATE outputs SET spendable = 0, spent_by = NULL \
             WHERE output_id = ? AND spendable = 0",
            "DELETE FROM locked_input_checks WHERE output_id = ?",
        ] {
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

    /// `road`, on the parent, and THE FACT OF THE STORE after it.
    async fn drive(&self, road: Way, net: &Net) {
        self.go(road, net).await;
        let wrong = self.wrongly_on_offer().await;
        assert!(wrong.is_empty(), "{road:?} | {:?}: {wrong:?}", self.pair);
    }

    /// `road`, on the parent.
    async fn go(&self, road: Way, net: &Net) {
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
                let _ = crate::retire_guard::door::abort_on_store(s, &auth, reference).await;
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
                let (code, body) = match asked {
                    true => found,
                    false => (StatusCode::SERVICE_UNAVAILABLE, "{}"),
                };
                std::future::ready((code, crate::test_support::named(body, uri.path())))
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

/// What the store knows of who has a payment: that a broadcaster took it, that one
/// keeps it beside another that spends the same coin, that one may still hold it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Known {
    taken: bool,
    contended: bool,
    may_be_held: bool,
}

impl Known {
    async fn of(storage: &StorageSqlx, txid: &str) -> Self {
        use crate::refusal_hold::release::{kept_on_record, may_hold_now, Why};
        let kept = kept_on_record(storage, txid).await.unwrap();
        // As the guard asks it: of one that was posted.
        let history = crate::store::history_of(storage.pool(), txid).await;
        let noted = history.unwrap().is_some_and(|history| {
            !crate::server::post_word::answers::posts(&history, txid).is_empty()
        });
        let record = crate::retire_guard::post_record(storage, txid).await;
        let posted = noted || record.unwrap().is_some_and(|one| one.written_as_leaving);
        let holding = match posted {
            true => may_hold_now(storage, txid, None).await.unwrap(),
            false => Vec::new(),
        };
        Self {
            taken: crate::retire_guard::broadcaster_took(storage.pool(), txid)
                .await
                .unwrap(),
            contended: kept == Some(Why::Contending),
            may_be_held: !holding.is_empty(),
        }
    }

    /// What `self` knew and `after` does not, in words, where nothing `decided` who
    /// has the payment. A take is a take whatever decides it since: it is forgotten
    /// by no road.
    fn lost(self, after: Self, decided: bool) -> Vec<&'static str> {
        let lost = [
            (self.taken && !after.taken, "TAKE"),
            (self.contended && !after.contended && !decided, "CONTENTION"),
            (
                self.may_be_held && !after.may_be_held && !decided,
                "SILENCE",
            ),
        ];
        lost.into_iter()
            .filter_map(|(lost, word)| lost.then_some(word))
            .collect()
    }
}

/// THE FEW THAT MAY DECIDE who has a payment in `state`, which is or is built on
/// `parent`: a competitor's checked proof at the depth, of it or of what it is built
/// on. (Its own checked proof is a take. A broadcaster's refusal is a later word of
/// the network's, and no road's. The operator's release and the setting's leave the
/// record as it is and say beside it that it was judged.)
fn decided(state: State, parent: State) -> bool {
    state.dead() || parent.dead()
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

/// The coins of `storage` on offer that a payment which may still be mined spends:
/// none, after any road.
async fn wrongly_on_offer(storage: &StorageSqlx) -> Vec<String> {
    let found = crate::retire_guard::door::on_offer::wrongly(storage).await;
    let say = |(one, _): (crate::store::beside_failed::Shared, _)| {
        format!(
            "ON OFFER {}.{}, which {} spends",
            one.source_txid, one.vout, one.failed
        )
    };
    found.unwrap().into_iter().map(say).collect()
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
            let knew = cell.known().await;
            cell.go(road, &nets.parent).await;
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
            // What a road does not end, it does not judge either: the mark of a
            // judged end, and a request that says a broadcaster or a competitor
            // has the payment, stand as they were.
            if matches!(answer, Answer::Kept(_)) {
                let by_the_setting = marked(road, parent) != parent;
                if after.judged && !before.judged && !by_the_setting {
                    say("MARKED judged".to_string());
                }
                let word = before.request.as_deref();
                // A hold of the road `beaten` says the second all the same.
                let kept_by = parent.rival != Rival::LetGoHeldBefore
                    && (after.parents_hold_open || !parent.unopened());
                let says = word == Some("unmined") || word == Some("doubleSpend") && !kept_by;
                if says && after.request.as_deref() == Some("invalid") {
                    say(format!("its request's {word:?} OVERWRITTEN"));
                }
            }
            // WHO HAS A PAYMENT IS NOT FORGOTTEN by a road, whatever it did.
            let knows = cell.known().await;
            for (whose, at, over) in [
                ("payment", 0, decided(parent, parent)),
                (
                    "CHILD",
                    1,
                    child.is_some_and(|child| decided(child, parent)),
                ),
            ] {
                for word in knew[at].lost(knows[at], over) {
                    say(format!("the {whose}'s {word} LOST"));
                }
            }
            // THE FACT OF THE STORE, whatever the cell's own answer is.
            for coin in cell.wrongly_on_offer().await {
                say(coin);
            }
            if let Some(child) = child {
                let gone = child_ended(child, &before, &after);
                if gone && !child_may_end(road, parent, child) {
                    say("the CHILD ended".to_string());
                }
                let stands = after.child.as_deref() != Some("failed");
                if stands && child_has_to_end(road, parent, child) {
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
            if let Some(why) = Box::pin(exits::walk(bench, pair, by, nets)).await {
                wrong.push(format!(
                    "{road:?} | {parent:?} | {child:?}: STUCK, {by:?}: {why}"
                ));
            }
            for coin in wrongly_on_offer(&bench.b.storage).await {
                wrong.push(format!(
                    "{road:?} | {parent:?} | {child:?}: WALKED {by:?}: {coin}"
                ));
            }
        }
    }
    wrong
}

/// The roads that ask of a failed payment's locked coin: the re-check, each pass that
/// makes it, and `reconcile-outputs`.
const ASK_OF_A_COIN: [Way; 4] = [
    Way::Recheck,
    Way::ReconcileHold,
    Way::ReconcileRelease,
    Way::BackOn,
];

/// Whether a failed payment that GAVE ITS COINS BACK, `parent`, is over, so that a
/// failed one built on it waits for nothing: `Some(false)` where a broadcaster may
/// still have it, or nobody can say; `Some(true)` where all that is known of it is a
/// refusal or a silence that an end judged; `None` where a competitor is recorded,
/// whose hold and whose depth decide, or where a release let a word go.
fn over_and_done(parent: State) -> Option<bool> {
    if parent.dead() || parent.let_go() {
        return None;
    }
    let had = matches!(parent.word, Word::Took | Word::Contends | Word::InFlight)
        // Old notes do not tell it from a contention.
        || parent.word == Word::Orphan && matches!(parent.place, Place::Notes | Place::Hint);
    match had || parent.hold == Hold::Open || parent.place == Place::Purged {
        true => Some(false),
        false => (parent.rival == Rival::None).then_some(true),
    }
}

/// The wrong cells of a failed payment built on a failed one that gave its coins
/// back, as every end of a payment does: the coin that the later one keeps locked is
/// freed where the earlier is over, and by no road where it is not.
async fn wrong_over_one_given_back(bench: &mut Bench, pair: Pair, nets: &Nets) -> Vec<String> {
    let (parent, Some(child)) = pair else {
        return Vec::new();
    };
    if parent.status != Status::Failed || child != BUILT_ON_EVERY[0] {
        return Vec::new();
    }
    bench.plant(pair).await;
    bench::flipped(&bench.b.storage, &bench.b.parent).await;
    bench.first_opened_now().await;
    bench.keep(Snapshot::Pair).await;
    let mut wrong = Vec::new();
    for road in ASK_OF_A_COIN {
        bench.put_back(Snapshot::Pair).await;
        let cell = Cell::of(bench, pair).await;
        if road == Way::BackOn {
            cell.nobodys(bench.b.coins[2].1).await;
        }
        let before = cell.seen().await;
        assert!(!before.childs_coin, "{pair:?}: its coin is locked");
        let knew = cell.known().await;
        cell.checks_at("-1 hour").await;
        cell.go(road, &nets.parent).await;
        let after = cell.seen().await;
        let knows = cell.known().await;
        let mut say = |what: String| {
            wrong.push(format!(
                "{road:?} | {parent:?} GAVE BACK | {child:?}: {what}"
            ));
        };
        if over_and_done(parent).is_some_and(|over| over != after.childs_coin) {
            let did = if after.childs_coin { "FREED" } else { "KEPT" };
            say(format!("the CHILD's coin {did}"));
        }
        for at in [0, 1] {
            for word in knew[at].lost(knows[at], parent.dead()) {
                say(format!("{word} LOST"));
            }
        }
        for coin in cell.wrongly_on_offer().await {
            say(coin);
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
    for parent in states.iter().filter(|one| !one.ended_with_its_parent()) {
        for child in CHILD_KINDS {
            // Nothing is built on what has no txid yet.
            if parent.status != Status::Unsigned || child.is_none() {
                pairs.push((*parent, child));
            }
        }
    }
    for parent in PARENT_KINDS {
        for child in &states {
            // One ended with the payment it is built on stands on a beaten one:
            // what is built on both is a shape.
            let on_it = !child.ended_with_its_parent() || parent == DEEP;
            if on_it && !CHILD_KINDS.contains(&Some(*child)) {
                pairs.push((parent, Some(*child)));
            }
        }
    }
    pairs
}

/// The pairs this run drives: every pair whose place is `at` of each `of`,
/// where `EVERY_ROAD` says `at/of`; else those of the check ([`checked`]).
fn asked_for() -> Vec<Pair> {
    let every = pairs().into_iter().enumerate();
    let whole = std::env::var("EVERY_ROAD").ok().map(|asked| {
        let (at, of) = asked.split_once('/').expect("EVERY_ROAD is at/of");
        (at.parse::<usize>().unwrap(), of.parse::<usize>().unwrap())
    });
    let mine = every.filter(|(i, pair)| match whole {
        Some((at, of)) => i % of == at,
        None => checked(*pair),
    });
    // Of those, the pairs that name a fact: `EVERY_ROAD_ONLY=Hint`.
    let only = std::env::var("EVERY_ROAD_ONLY").ok();
    let names = |pair: &Pair| {
        let pair = format!("{pair:?}");
        let named = |only: &String| only.split(',').any(|fact| pair.contains(fact));
        only.as_ref().is_none_or(named)
    };
    mine.map(|(_, pair)| pair).filter(names).collect()
}

/// Whether the check drives `pair`: every state alone, on a failed payment, on a
/// live one, and under a failed one and a live one; and the kinds over the kinds.
fn checked((parent, child): Pair) -> bool {
    let bare = [FAILED, LIVE].contains(&parent) || child.is_some_and(State::ended_with_its_parent);
    let under = child.is_none_or(|child| BUILT_ON_EVERY.contains(&child));
    let kinds = PARENT_KINDS.contains(&parent) || NAMED.contains(&parent);
    let named = PARENT_KINDS.contains(&parent) && child == Some(NAMED_BEFORE);
    under || bare || named || kinds && CHILD_KINDS.contains(&child)
}

/// NO STATE IS LEFT OUT OF THE CHECK: each is driven alone, on both payments that
/// hide nothing of it, and under both that may still be mined; one that has no such
/// place on the one it can stand on.
#[test]
fn the_check_drives_every_state_alone_on_both_and_under_both() {
    let pairs: std::collections::HashSet<Pair> =
        pairs().into_iter().filter(|p| checked(*p)).collect();
    for state in state::every() {
        let over = |parent| pairs.contains(&(parent, Some(state)));
        if state.ended_with_its_parent() {
            assert!(over(DEEP), "{state:?}");
            continue;
        }
        assert!(pairs.contains(&(state, None)), "{state:?} alone");
        assert!(
            over(FAILED) && over(LIVE),
            "{state:?} as what is built on another"
        );
        let under = |child| pairs.contains(&(state, Some(child)));
        assert!(
            state.status == Status::Unsigned || BUILT_ON_EVERY.into_iter().all(under),
            "{state:?} as what another is built on"
        );
    }
    for parent in PARENT_KINDS {
        assert!(pairs.contains(&(parent, Some(NAMED_BEFORE))), "{parent:?}");
    }
}

/// The stores each part drives beside each other: most of a cell that climbs
/// is the library's pause between two asks.
const WORKERS: usize = 6;

/// The wrong cells of one part of the table.
async fn wrong_cells(part: usize) -> Vec<String> {
    let mine = asked_for().into_iter().skip(part).step_by(PARTS);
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
                    all.extend(Box::pin(wrong(&mut bench, pair, &nets)).await);
                    all.extend(Box::pin(wrong_over_one_given_back(&mut bench, pair, &nets)).await);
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
    assert_eq!((states, out.len(), cells), (2_137, 20, 693_820), "{out:#?}");
    let named = PARENT_KINDS.iter().chain(&NAMED);
    for kind in named
        .chain(CHILD_KINDS.iter().flatten())
        .chain([&NAMED_BEFORE])
    {
        assert!(state::every().contains(kind), "{kind:?}");
    }
}
