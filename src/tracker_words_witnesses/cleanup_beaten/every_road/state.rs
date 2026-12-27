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
}

/// Its hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Hold {
    None,
    Open,
    EndedOperator,
    /// Ended by a competitor's proof at the depth.
    EndedCompetitor,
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
    /// The same record, a post having left since that nobody reported: how a
    /// take known only as an ancestor carried by a child's post is left too.
    Masked,
    /// What its request and its transaction read.
    Request,
    /// This wallet's tracker.
    Tracker,
    /// `broadcast_seen`.
    Seen,
}

/// The transaction that beat it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Rival {
    None,
    /// A checked proof short of the depth.
    Short,
    Deep,
    /// Its proof let go with its block, and asked for until the asking is over.
    LetGo,
    /// The same, the payment held as refused before a competitor was recorded.
    LetGoHeldBefore,
}

const STATUSES: [Status; 7] = [
    Status::Unsigned,
    Status::Unprocessed,
    Status::NoSend,
    Status::Sending,
    Status::Unproven,
    Status::Failed,
    Status::Completed,
];
const HOLDS: [Hold; 6] = [
    Hold::None,
    Hold::Open,
    Hold::EndedOperator,
    Hold::EndedCompetitor,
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
const PLACES: [Place; 5] = [
    Place::Record,
    Place::Masked,
    Place::Request,
    Place::Tracker,
    Place::Seen,
];
const RIVALS: [Rival; 5] = [
    Rival::None,
    Rival::Short,
    Rival::Deep,
    Rival::LetGo,
    Rival::LetGoHeldBefore,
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

    /// Why no payment is in this state, or why another state is the same one.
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
            (W::Took, _) | (_, P::Record) | (W::Contends | W::Orphan, P::Masked) => {}
            (W::Contends | W::Orphan, _) => {
                return Some("the post record alone keeps a contention or an orphan's word")
            }
            _ => return Some("only a word that a broadcaster keeps it has more than one place"),
        }
        // What was handed to nobody.
        if matches!(status, S::Unsigned | S::Unprocessed)
            && (hold, word, rival) != (H::None, W::None, R::None)
        {
            return Some(
                "not handed over: nobody has a word of it, and no hold or competitor is its",
            );
        }
        if status == S::NoSend {
            if hold != H::None || rival != R::None {
                return Some(
                    "no road holds a noSend payment, and the library fails one that is beaten",
                );
            }
            let carried = matches!((word, place), (W::Took, P::Masked) | (W::Unanswered, _));
            if word != W::None && !carried {
                return Some("a noSend payment leaves only inside the post of another");
            }
        }
        // What its own request and transaction say of a take.
        let by_its_rows = (word, place) == (W::Took, P::Request);
        if by_its_rows != matches!(status, S::Unproven | S::Completed) {
            return Some("`unproven`, `completed` and the request's word of a take are one write");
        }
        if status == S::Completed && !(matches!(hold, H::None | H::Open) && rival == R::None) {
            return Some("a mined payment is asked nothing but its proof");
        }
        // How a hold ended.
        match hold {
            H::EndedCompetitor if rival != R::Deep => {
                return Some("a hold ends `competitor` on a proof at the depth alone")
            }
            H::EndedProof if rival != R::None => {
                return Some("its own proof and a competitor's do not stand together")
            }
            H::EndedProof if !by_its_rows && (word, place) != (W::Took, P::Tracker) => {
                return Some("a proof let go is the tracker's `stale`: a take")
            }
            H::EndedOperator if matches!(rival, R::Short | R::Deep) => {
                return Some("release-held refuses below the depth, and at it the hold ends itself")
            }
            H::Retired if status != S::Failed || rival != R::None => {
                return Some("a retire under `release` fails the payment, and a beaten one is held")
            }
            H::Retired
                if !matches!(
                    (word, place),
                    (W::Refused | W::Unanswered, _) | (W::Took, P::Tracker | P::Seen)
                ) =>
            {
                return Some("a later word on the post record takes the mark of the retire off it")
            }
            H::None if rival != R::None => {
                return Some("each road opens the hold of a beaten payment before it judges one")
            }
            _ => {}
        }
        if rival == R::LetGoHeldBefore && (status != S::Failed || hold != H::Open) {
            return Some(
                "a payment recorded beaten is failed by that write; ended, its road is history",
            );
        }
        if (word, place) == (W::Took, P::Tracker) && matches!(rival, R::Short | R::Deep) {
            return Some("beside a competitor's proof the tracker's word is `conflicted`");
        }
        None
    }

    /// What its last words, its hold apart, say it waits for: `None` where no
    /// broadcaster may get it mined.
    pub(super) fn waits_for(self) -> Option<Exit> {
        // The operator, or the setting, judged every word a release waits for.
        let judged = self.status == Status::Failed
            && matches!(self.hold, Hold::EndedOperator | Hold::Retired);
        match self.word {
            Word::InFlight => Some(Exit::Refusal),
            // `release-held` says that a beaten payment may still be mined:
            // released, its own coins are given back all the same.
            Word::Took if judged && self.rival != Rival::None => None,
            Word::Took => Some(Exit::Network),
            _ if judged => None,
            Word::Contends => Some(Exit::Network),
            // A failed one is never offered again: it is held, and released.
            Word::Unanswered | Word::Orphan if self.status == Status::Failed => Some(Exit::Release),
            Word::Unanswered | Word::Orphan => Some(Exit::Refusal),
            Word::None | Word::Refused => None,
        }
    }

    /// What it waits for where it is built on another payment, which it keeps:
    /// `None` where it keeps nobody.
    pub(super) fn keeps(self) -> Option<Exit> {
        if self.rival == Rival::Deep {
            // It can never be mined, whatever a broadcaster says of it.
            return None;
        }
        if self.word == Word::Took {
            return Some(Exit::Network);
        }
        // Mined with its parent or not at all.
        let orphan = self.word == Word::Orphan && self.place == Place::Record;
        if orphan && self.rival == Rival::None {
            return None;
        }
        match (self.hold, self.waits_for()) {
            // `release-held` of it is refused until that proof is deep.
            (Hold::Open, _) if self.rival == Rival::Short => Some(Exit::Network),
            (Hold::Open, Some(Exit::Network)) if self.live() => Some(Exit::Network),
            (Hold::Open, Some(Exit::Refusal)) => Some(Exit::Refusal),
            (Hold::Open, _) => Some(Exit::Release),
            (_, waits) if !orphan => waits,
            _ => None,
        }
    }
}
