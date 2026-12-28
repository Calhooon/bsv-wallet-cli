//! THE STATES OF A PAYMENT, the one enumeration both axes of the table use: a
//! parent is a payment like any other. Each fact a payment has is a dimension,
//! and the states are the product of the dimensions ([`every`]), each
//! combination either built or left out for a reason of this file
//! ([`State::left_out`]). What the rule says of a state is said here too,
//! from the facts alone: nothing here calls the code under test.

/// What the store's transaction reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Status {
    /// No bytes and no txid yet.
    Unsigned,
    /// Signed, handed to nobody.
    Unprocessed,
    NoSend,
    Sending,
    Unproven,
    Failed,
    Completed,
    /// Words of a store synced from another wallet: this wallet writes neither.
    NonFinal,
    Unfail,
}

/// Its hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Hold {
    None,
    Open,
    EndedOperator,
    /// Ended by a competitor's proof at the depth.
    EndedCompetitor,
    /// It reads `competitor` and no proof ended it: beaten under an earlier
    /// version.
    EndedUnproven,
    EndedProof,
    /// Never held: retired by a road of this wallet under
    /// `REFUSED_PAYMENT_COINS=release`, which its post record says.
    Retired,
}

/// The broadcasters' last word of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Word {
    None,
    Took,
    /// Kept beside another that spends the same coin.
    Contends,
    InFlight,
    /// A post nobody answered.
    Unanswered,
    /// Every broadcaster refused it.
    Refused,
    /// Kept for want of its parent.
    Orphan,
}

/// Where that word is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Place {
    /// The library's post record, a post of its own having reported last.
    Record,
    /// The same, a second broadcaster having refused it.
    BesideRefusal,
    /// The same, a second broadcaster having said nothing.
    BesideSilence,
    /// The same record, a post having left since that nobody reported: how a
    /// take known only as an ancestor carried by a child's post is left too.
    Masked,
    /// The notes of a version from before the library kept a post record.
    Notes,
    /// The one note that the releases before those left of a first post that
    /// nobody took: its outcome in a word (`immediateBroadcastHint`).
    Hint,
    /// What its request reads.
    Request,
    /// This wallet's tracker.
    Tracker,
    /// A hint on the tracker's row, behind a present word `conflicted` that an
    /// older release wrote with no proof.
    TrackerBehind,
    /// Nowhere any more: the library's purge deleted its request, and with it every
    /// word of its posts.
    Purged,
    /// `broadcast_seen`, beside a post nobody answered.
    Seen,
    /// `broadcast_seen`, beside a refusal.
    SeenRefused,
    /// Said after the operator's release, beside a refusal from before it, on the
    /// post record: a newer payment's post carried it.
    SinceRecord,
    /// The same, in `broadcast_seen`.
    SinceSeen,
    /// The same, by this wallet's tracker.
    SinceTracker,
}

/// The transaction that beat it. Beside a hold that is not open (but one ended
/// `competitor`), its request names it and nobody has looked: no hold is open
/// for it yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Rival {
    None,
    /// A checked proof short of the depth.
    Short,
    Deep,
    /// Named, and no proof of it is found yet: never asked for.
    Named,
    /// The same, asked for, and to be asked for again.
    Asked,
    /// Its proof let go with its block, and asked for until the asking is over.
    LetGo,
    /// The same, the payment held as refused before a competitor was recorded.
    LetGoHeldBefore,
    /// The block of the proof on its row, which ended the hold or keeps it open
    /// short of the depth, is replaced, and nobody has looked since.
    Replaced,
}

const STATUSES: [Status; 9] = [
    Status::Unsigned,
    Status::Unprocessed,
    Status::NoSend,
    Status::Sending,
    Status::Unproven,
    Status::Failed,
    Status::Completed,
    Status::NonFinal,
    Status::Unfail,
];
const HOLDS: [Hold; 7] = [
    Hold::None,
    Hold::Open,
    Hold::EndedOperator,
    Hold::EndedCompetitor,
    Hold::EndedUnproven,
    Hold::EndedProof,
    Hold::Retired,
];
const WORDS: [Word; 7] = [
    Word::None,
    Word::Took,
    Word::Contends,
    Word::InFlight,
    Word::Unanswered,
    Word::Refused,
    Word::Orphan,
];
const PLACES: [Place; 15] = [
    Place::Record,
    Place::BesideRefusal,
    Place::BesideSilence,
    Place::Masked,
    Place::Notes,
    Place::Hint,
    Place::Request,
    Place::Tracker,
    Place::TrackerBehind,
    Place::Purged,
    Place::Seen,
    Place::SeenRefused,
    Place::SinceRecord,
    Place::SinceSeen,
    Place::SinceTracker,
];
const RIVALS: [Rival; 8] = [
    Rival::None,
    Rival::Short,
    Rival::Deep,
    Rival::Named,
    Rival::Asked,
    Rival::LetGo,
    Rival::LetGoHeldBefore,
    Rival::Replaced,
];

/// How many combinations the dimensions have.
pub(super) const COMBINATIONS: usize =
    STATUSES.len() * HOLDS.len() * WORDS.len() * PLACES.len() * RIVALS.len();

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct State {
    pub(super) status: Status,
    pub(super) hold: Hold,
    pub(super) word: Word,
    pub(super) place: Place,
    pub(super) rival: Rival,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}/{:?}/{:?}", self.status, self.hold, self.word)?;
        if self.place != Place::Record {
            write!(f, "@{:?}", self.place)?;
        }
        if self.rival != Rival::None {
            write!(f, "/{:?}", self.rival)?;
        }
        Ok(())
    }
}

/// Every combination of the dimensions.
fn product() -> impl Iterator<Item = State> {
    STATUSES.into_iter().flat_map(|status| {
        HOLDS.into_iter().flat_map(move |hold| {
            WORDS.into_iter().flat_map(move |word| {
                PLACES.into_iter().flat_map(move |place| {
                    RIVALS.into_iter().map(move |rival| State {
                        status,
                        hold,
                        word,
                        place,
                        rival,
                    })
                })
            })
        })
    })
}

/// Every state of a payment.
pub(super) fn every() -> Vec<State> {
    product().filter(|one| one.left_out().is_none()).collect()
}

/// How many combinations each reason leaves out.
pub(super) fn left_out() -> std::collections::BTreeMap<&'static str, usize> {
    let mut reasons = std::collections::BTreeMap::new();
    for why in product().filter_map(|one| one.left_out()) {
        *reasons.entry(why).or_default() += 1;
    }
    reasons
}

/// What ends a payment that may still be mined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Exit {
    /// The network's word: a proof, or the depth of a competitor.
    Network,
    /// A later offer of it that every broadcaster refuses.
    Refusal,
    /// `release-held` of it, once it is held.
    Release,
}

impl Place {
    /// Whether the word came after the operator's release, and not on the request.
    pub(super) const fn since_the_release(self) -> bool {
        matches!(
            self,
            Self::SinceRecord | Self::SinceSeen | Self::SinceTracker
        )
    }
}

impl State {
    pub(super) const fn of(status: Status, hold: Hold, word: Word) -> Self {
        Self {
            status,
            hold,
            word,
            place: Place::Record,
            rival: Rival::None,
        }
    }

    pub(super) fn live(self) -> bool {
        !matches!(self.status, Status::Failed | Status::Completed)
    }

    /// Whether it can never be mined, whatever a broadcaster says of it: another
    /// transaction beat it at the depth, or beat the payment it is built on, whose
    /// end ended its hold.
    pub(super) fn dead(self) -> bool {
        self.rival == Rival::Deep || self.hold == Hold::EndedCompetitor
    }

    /// Whether its hold ended with that of the payment it is built on.
    pub(super) fn ended_with_its_parent(self) -> bool {
        self.hold == Hold::EndedCompetitor && self.rival == Rival::None
    }

    /// Whether it was never handed over by itself: a broadcaster has it, if one
    /// does, from inside the post of another.
    pub(super) fn unsent(self) -> bool {
        matches!(
            self.status,
            Status::Unsigned | Status::Unprocessed | Status::NoSend | Status::NonFinal
        )
    }

    /// Whether its competitor stands on its request alone: recorded, and no
    /// hold opened for it.
    pub(super) fn unopened(self) -> bool {
        matches!(self.rival, Rival::Short | Rival::Deep | Rival::Named)
            && matches!(
                self.hold,
                Hold::None
                    | Hold::EndedOperator
                    | Hold::EndedProof
                    | Hold::EndedUnproven
                    | Hold::Retired
            )
    }

    /// Whether the operator, or the setting, let it go after a competitor of it
    /// was asked for and not found: told that it may still be mined. A release
    /// leaves no take on the request: one there came after it.
    fn let_go_by_a_word(self) -> bool {
        self.status == Status::Failed
            && !self.taken_since()
            && self.hold == Hold::EndedOperator
            && matches!(
                self.rival,
                Rival::Asked | Rival::LetGo | Rival::LetGoHeldBefore
            )
    }

    /// Whether that release holds of what a broadcaster said of it before.
    pub(super) fn let_go(self) -> bool {
        self.let_go_by_a_word()
    }

    /// Whether its competitor, recorded before its hold of another road was opened,
    /// is its request's word no more: a broadcaster's take is, and that hold waits
    /// for the network as any other of a taken payment.
    pub(super) fn taken_over_its_name(self) -> bool {
        (self.rival, self.place) == (Rival::LetGoHeldBefore, Place::Request)
    }

    /// Whether its competitor was named on its request alone, which was purged: it is
    /// held as beaten, and nobody can look for what beat it.
    pub(super) fn name_forgotten(self) -> bool {
        (self.rival, self.place) == (Rival::Named, Place::Purged)
    }

    /// Whether a broadcaster took it after it was released.
    pub(super) fn taken_since(self) -> bool {
        let on_the_request = self.place == Place::Request;
        self.hold == Hold::EndedOperator
            && self.word == Word::Took
            && (on_the_request || self.place.since_the_release())
    }

    /// Why no payment is in this state, or why another state is the same one.
    /// Each is a writer's rule: [`shapes`](super::shapes) drives the writer
    /// where the reason names one of this wallet's or of the library's.
    fn left_out(self) -> Option<&'static str> {
        use {Hold as H, Place as P, Rival as R, Status as S, Word as W};
        let Self {
            status,
            hold,
            word,
            place,
            rival,
        } = self;
        // Where a word is known.
        match (word, place) {
            (W::Took, P::Hint) => {
                return Some("the library left that note only of a post that nobody took")
            }
            (W::Unanswered, P::Purged) => {}
            (_, P::Purged) => {
                return Some("a word that its request alone kept is gone with it, whatever it was")
            }
            (W::Took, _) | (_, P::Record) => {}
            (W::Contends | W::Orphan, P::BesideRefusal | P::BesideSilence | P::Masked) => {}
            (W::Unanswered, P::BesideRefusal) => {}
            (W::Contends | W::Orphan | W::Unanswered | W::Refused, P::Notes | P::Hint) => {}
            (W::Contends | W::Orphan, _) => {
                return Some("its posts' records alone keep a contention or an orphan's word")
            }
            _ => return Some("a silence, a refusal or a post in flight is the same one there"),
        }
        if place == P::Purged && (status != S::Failed || self.unopened()) {
            return Some("the library purges a failed payment's request, and the name on it");
        }
        let asked_for = matches!(rival, R::Asked | R::LetGo | R::LetGoHeldBefore);
        let let_go = (status, hold) == (S::Failed, H::EndedOperator) && asked_for;
        if place.since_the_release() && !let_go {
            return Some(
                "only the release of a beaten payment lets a take go: else its time is nothing",
            );
        }
        if status == S::Unsigned && (hold, word, rival) != (H::None, W::None, R::None) {
            return Some("not signed: it has no bytes and no txid, so nobody has a word of it");
        }
        if self.unsent() {
            if hold != H::None {
                return Some("no road holds a payment that was not handed over by itself");
            }
            if rival != R::None {
                return Some("no road looks for a competitor of one that was not handed over");
            }
            // The library's delayed send posts one before it writes the word, and
            // an older version noted each payment that a post carried.
            let noted = status == S::Unprocessed
                && matches!(place, P::Record | P::BesideRefusal | P::BesideSilence)
                || status == S::NoSend && place == P::Notes;
            let its_own = matches!(
                (word, place),
                (_, P::BesideRefusal | P::BesideSilence | P::Notes | P::Hint)
                    | (W::Refused | W::Took | W::Contends | W::Orphan, P::Record)
            );
            if its_own && !noted {
                return Some("a post that carries it leaves its record as one not reported on");
            }
        }
        let looked_at_again =
            (word, place, rival) == (W::Took, P::Request, R::None) && hold != H::EndedCompetitor;
        if status == S::Unfail && !looked_at_again {
            return Some("`unfail` is a request looked at again, which reads as a take");
        }
        if status == S::Completed && (word, place) != (W::Took, P::Request) {
            return Some("a mined payment's own row is its last word");
        }
        // How a hold ended, and what is recorded of a competitor.
        match (hold, rival) {
            (H::EndedCompetitor, R::Deep | R::Replaced) => {}
            // Ended with the payment it is built on, which that proof beat.
            (H::EndedCompetitor, R::None) if status == S::Failed => {}
            (H::EndedCompetitor, _) => {
                return Some("a hold ends `competitor` on a proof at the depth alone")
            }
            (H::Open, R::Replaced) => {}
            // Mined after all, by the block that replaced the competitor's; and that
            // one replaced in its turn.
            (H::EndedProof, R::Replaced)
                if matches!(status, S::Completed | S::Unproven)
                    && (word, place) == (W::Took, P::Request) => {}
            (_, R::Replaced) => return Some("a proof is kept on the row of a payment held for it"),
            // Named on its request, or by no one.
            (H::EndedUnproven, R::None | R::Short | R::Deep | R::Named) => {}
            (H::EndedUnproven, _) => {
                return Some("nobody asked for the competitor of an earlier version's")
            }
            (H::Open, _) | (_, R::None | R::Short | R::Deep | R::Named) => {}
            (H::EndedOperator | H::EndedProof, _) => {}
            _ => return Some("the write that asks for a competitor keeps its payment's hold open"),
        }
        let recorded = self.unopened() || (hold, rival) == (H::Open, R::Named);
        // Its own proof came while its hold stood, and no pass has closed that.
        let proven_since = (status, hold) == (S::Completed, H::Open);
        let named = recorded || rival == R::LetGoHeldBefore;
        if status != S::Failed && named && !proven_since {
            return Some("the write that names a competitor on the request fails the payment");
        }
        if place == P::Request && self.unopened() {
            return Some("a name on a request that reads no `doubleSpend` is the same as none");
        }
        let taken_again = (word, place, rival) == (W::Took, P::Request, R::None)
            && matches!(status, S::Unproven | S::Completed | S::Unfail);
        if hold == H::EndedUnproven && status != S::Failed && !taken_again {
            return Some("an earlier version's beaten payment is failed until it is taken again");
        }
        if hold == H::Retired
            && !matches!(
                (word, place),
                (W::None | W::InFlight | W::Refused | W::Unanswered, _)
                    | (
                        W::Took,
                        P::Request
                            | P::Tracker
                            | P::TrackerBehind
                            | P::Seen
                            | P::SeenRefused
                            | P::Notes
                    )
            )
        {
            return Some("a later word on the post record takes the mark of the retire off it");
        }
        None
    }

    /// What its last words, its hold apart, say it waits for: `None` where no
    /// broadcaster may get it mined.
    pub(super) fn waits_for(self) -> Option<Exit> {
        if self.word == Word::InFlight {
            return Some(Exit::Refusal);
        }
        if self.let_go_by_a_word() {
            // `release-held` says that a beaten payment may still be mined:
            // released, its own coins are given back all the same.
            return None;
        }
        if self.word == Word::Took {
            return Some(Exit::Network);
        }
        let failed = self.status == Status::Failed;
        let before = self.hold == Hold::EndedUnproven;
        let asked_for = self.hold == Hold::Open
            && !self.name_forgotten()
            && matches!(self.rival, Rival::Named | Rival::Asked | Rival::Replaced);
        if !before && (self.unopened() || asked_for) {
            // Its competitor is still to be looked for.
            return Some(Exit::Network);
        }
        // The operator, or the setting, judged every word a release waits for; the
        // setting's mark is gone with the request.
        let judged = match self.hold {
            Hold::EndedOperator => true,
            Hold::Retired => self.place != Place::Purged,
            _ => false,
        };
        if failed && judged {
            return None;
        }
        match self.word {
            // Nothing tells its silence from a contention.
            Word::Unanswered if before && self.place == Place::Purged => Some(Exit::Network),
            Word::Contends => Some(Exit::Network),
            // Old notes do not tell it from a contention.
            Word::Orphan if before && matches!(self.place, Place::Notes | Place::Hint) => {
                Some(Exit::Network)
            }
            // Left as it was when this version came: nobody waits for it.
            Word::Unanswered | Word::Orphan if before => None,
            // A failed one is never offered again: it is held, and released.
            Word::Unanswered | Word::Orphan if failed => Some(Exit::Release),
            Word::Unanswered | Word::Orphan => Some(Exit::Refusal),
            _ => None,
        }
    }

    /// What it waits for where it is built on another payment, which it keeps:
    /// `None` where it keeps nobody.
    pub(super) fn keeps(self) -> Option<Exit> {
        if self.dead() {
            return None;
        }
        if self.let_go_by_a_word() && self.word != Word::InFlight {
            return None;
        }
        if self.word == Word::Took {
            return Some(Exit::Network);
        }
        // Mined with its parent or not at all: every broadcaster that has it
        // keeps it for want of that parent.
        let orphan =
            self.word == Word::Orphan && matches!(self.place, Place::Record | Place::BesideRefusal);
        let beaten = self.hold == Hold::Open && self.rival != Rival::None;
        if orphan && !beaten && !(self.unopened() && self.hold != Hold::EndedUnproven) {
            return None;
        }
        match (self.hold, self.waits_for()) {
            // `release-held` of it is refused until that proof is deep.
            (Hold::Open, _) if matches!(self.rival, Rival::Short | Rival::Replaced) => {
                Some(Exit::Network)
            }
            (Hold::Open, Some(Exit::Network)) if self.live() => Some(Exit::Network),
            (Hold::Open, Some(Exit::Refusal)) => Some(Exit::Refusal),
            (Hold::Open, _) => Some(Exit::Release),
            (_, waits) => waits,
        }
    }
}
