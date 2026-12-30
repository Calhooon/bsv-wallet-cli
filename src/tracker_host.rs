//! The CLI as a host of the transaction tracker (`bsv-tracker`).
//!
//! The tracker holds one word per transaction, the evidence behind it, the
//! hints it has heard and the next re-ask. Only headers and proofs change a
//! word; every broadcaster word is a hint that schedules a re-ask. The crate
//! fetches nothing, reads no clock and stores nothing: the host supplies the
//! four things below, runs the re-asks, and keeps the state.
//!
//! # The four host things
//!
//! | the tracker's trait | here | what it is |
//! |---|---|---|
//! | `Headers` | [`HeaderSnapshot`] | the header service's tip and the headers at the heights a pass needs, read once per pass through the wallet's services, the headers together and not one after another (#788); a height not read is "no answer", a fault is a fault |
//! | `ProofFetcher` | [`Courier`] | `get_merkle_path` for one named transaction; what it carries is a raw path, checked by the tracker against the snapshot |
//! | `HintSource` | [`MemoryHints`] | the broadcast memory rows of the wallet's storage (what a broadcaster answered, what Arcade pushed over SSE or the webhook), each word fed once |
//! | `Clock` | [`SystemClock`] | seconds since the epoch |
//!
//! The tracker's traits are synchronous and the wallet's transports are
//! not, so a pass reads first (headers, memory rows, proofs for the re-asks
//! that are due) and steps second.
//!
//! # The state, in the CLI's storage
//!
//! One row per tracked transaction in `tracker_states`, in the wallet's own
//! database. A row holds inputs, never a trusted word: whether the host
//! built it, the hints in the order heard, and the raw merkle path. Loading
//! a row replays those inputs, so a stored path is checked again against
//! the active header every time it is read (the tracker has no
//! deserializer for a checked proof, by design). The `word`, `height` and
//! `reask` columns are what the tracker said at the last step, kept for
//! reading and for the indexes; nothing is decided from them.
//!
//! # What a pass asks, and what it never asks
//!
//! A pass ([`tick`]) names transactions; it never walks the chain and
//! never asks a chain index. It loads the rows that are not yet mined and
//! carries out each re-ask that is pending and due before it feeds the next
//! hint and before it ticks the clock, since the tracker keeps one slot for
//! the next re-ask and any step may write over it (#847). The act for each
//! kind, and its pace, is in [`reasks`]: one proof request for one
//! transaction, the proof of a competitor a broadcaster named, and once a
//! payment is past the age threshold with no proof, one post of it to each
//! broadcaster where no monitor of the library's runs. A word whose root moved
//! (`Reask::Reorg`) is asked ahead of the rest, at most [`REORG_ASKS_PER_PASS`] a pass.
//! A mined row is read again when a chain event of the header service's feed
//! names it, when a spend names it ([`spend_guard`]), or when a pass finds its
//! own block replaced: every pass keeps the last twelve tips and compares them
//! with our headers ([`reread`], #809). On an event the recheck of a mined
//! word against the headers is the crate's own step, once (bsv-tracker 0.7.0,
//! ruling (5) of 2026-10-20 19:4xZ, bsv-stack-lean
//! `docs/RULINGS-2026-10-12.md`). The spend guard
//! rechecks only a word not marked suspect; a suspect word (a fork or a
//! split at or below its height, a reorg's open recheck) is refused as it
//! stands, and only the tracker's own steps clear the mark (#164).
//!
//! Beside adopting creators the toolbox already proved, each pass hands
//! that stored proof to an existing `rejected`, `conflicted` or `abandoned`
//! row with no path of its own ([`adopt_proven`]). A checking root revives
//! its stored word to `mined`; a failed check leaves the word standing and
//! is stored once with its pause, so the row is not selected again until
//! the pause passes or a header at or below the toolbox's
//! `proven_txs.height` moves (the two clearing rules, alike for a path
//! that parsed and one that did not). A new creator whose path does not
//! parse or hold is tracked without it under the same mark, and adopted
//! when a later check reads a path that holds. Adoption and
//! revival share one [`MAX_ADOPT_PER_PASS`] bound, which a failing row
//! never holds twice in a row.
//!
//! # What the header service pushes
//!
//! The daemon's chain-event feed ([`crate::chain_feed`]) hands each
//! envelope to [`deliver_chain_event`]: the rows the event names by index
//! (the mined rows at or above a fork, reorg or split height, the rows
//! marked by an earlier event for a tip, the rows on an invalidated
//! block's hash) are loaded into a [`Tracker`], and `Tracker::on_chain`
//! rechecks each against the new branch's headers by its stored root. A
//! word whose root is still the active header's at its height stands, its
//! marks cleared, and nothing is fetched; a word whose root is gone is
//! `stale` with `Reask::Reorg`, the only one the pass asks a proof for; a
//! height where the service still answers a header a reorg deactivated or
//! an invalidation named has no answer, so the word stands suspect with
//! `Reask::Recheck` until the next tip. An invalidation deactivates each
//! named row's checked block: its hash matched the stored `header_hash`,
//! and its height and root come from the stored proof (`bump`). An event
//! that left a row anything but a plain checked `mined` is kept on the row
//! as one more input to replay (the `chain`
//! column), and the stored proof is replayed against the header the event
//! took away, so a `stale` or a suspect mark survives the next load; a new
//! proof, or a stored path dropped because it no longer checks, clears it.
//! The cursor is stored in the same transaction.
//!
//! # A `stale` word at the broadcasters
//!
//! A reorg is absorbed below the user (ruling 7 of 2026-10-20 20:1xZ,
//! bsv-stack-lean `docs/DECISIONS-2026-10-19.md` section 8c): a `stale`
//! word is served as `stale` with its tier, the word its hints give (read
//! as "confirming"), and its re-ask. Once per `stale` episode the pass
//! reads the transaction's status at the broadcasters; one that knows it
//! ends the matter, and only when every one that answered does not know it
//! is it announced, once ([`REORG_ASKS_PER_PASS`] words a pass at most). A
//! broadcaster's refusal of that announce is a hint on the row, never a
//! node's verdict: the word stays `stale` with its re-ask. The door
//! (what a coin whose creator is `stale` may do) is the gate's: a `stale`
//! creator reads as `seen`, offered under the rule a pending creator's coin
//! is and never with no rule (ruling 7a, [`crate::spend_gate::hold_reason`]).
//! The action's status is the toolbox's.
//!
//! One rule, not two: where the toolbox's monitor runs its reorg and review
//! tasks (the daemon), or the served pass starts them itself (`serve`,
//! [`crate::served_tasks`]; [`TickOptions::beside`]), the follow-up of the
//! episode is the toolbox's (bsv-wallet-toolbox-rs 0.10.0
//! `reask_lost_proof`, run once right after the demotion that starts the
//! episode), and this pass marks the row `monitor` and reads no status and
//! announces nothing. Where neither task runs (`tracker-tick`, and `serve`
//! with `CHAINTRACKS_URL=off`), the follow-up is this pass's. Either way one
//! status read and at most one announce per episode.
//!
//! One re-ask is an announce, not a proof request: a transaction a
//! broadcaster called not final (a forced `gift-claim` before its lock
//! time) is kept with its BEEF and handed to the broadcasters again at the
//! lock time ([`heard`], and the re-announce step of [`tick`]).
//!
//! # A record the wallet owes itself (#638, #620)
//!
//! A transaction the wallet built and whose outputs it has yet to take in
//! (a `gift-claim`) keeps the `internalizeAction` arguments on its row
//! (`on_accept`) from the moment a broadcaster takes it until the wallet
//! has made the record, and not a step less: the record does not leave the
//! row at the broadcaster's acceptance. The caller that holds the wallet
//! tries the door at once with the BEEF in hand ([`record_accepted`], and
//! `gift-claim` itself); a door that declines (a claim whose deposit is not
//! mined yet goes without the deposit's parents) leaves the record where it
//! is. Once the row's own proof has checked and its word is `mined`, the
//! pass hands the record over again, its BEEF now the transaction's bytes
//! and that checked path alone ([`owed_records`]), and the door, which
//! checks the path against the header service itself, takes the outputs
//! in. A try that fails waits a doubling pause, [`MAX_ASKS_PER_TX`] tries at
//! most; with no chain tracker nothing is tried and the pass names the
//! record in its faults. A record held and not made is named in the
//! report's `owed`, with the row's word: a transaction the network refused
//! leaves no coin, and its row says so.
//!
//! # A creator whose stored proof fails (#328)
//!
//! The adoption step of the pass checks the toolbox's stored proof of each
//! creator of a coin we hold. Three rules (the owner's word of 2026-11-01;
//! each one a change, none a "no change"):
//!
//! 1. Under the daemon's feed, the feed's tip event clears the dead-row
//!    marks as the served pass's header move does: a marked row is checked
//!    again on the next pass after a tip, not after its pause (up to 64
//!    times the age threshold).
//! 2. A failing row is reported once on its mark and again only on a
//!    change of its state (a different fault class, the mark cleared, the
//!    row offered again), never at each end of its pause.
//! 3. A could-not-look fault (`Unavailable`, `Headers`) takes the age
//!    re-ask's backoff like any other fault, never the parse fault's pause:
//!    no mark, nothing stored on the row, not selected again until the
//!    backoff passes.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::convert::Infallible;
use std::future::Future;
use std::task::Poll;

use crate::monitor_host::Beside;
use crate::proof_length::{self, SubjectRefusal};
use crate::receive_door::{take_in, TakenIn, HELD};
use crate::store::refusal_hold::{
    self,
    beaten::{HeldUnproven, Replaced},
};
use anyhow::Result;
use bsv_sdk::transaction::{Beef, MerklePath};
use bsv_sdk::wallet::{InternalizeActionArgs, WalletInterface};
use bsv_sdk::Txid;
use bsv_tracker::{
    decode_envelope, ChainEnvelope, ChainEvent, CheckError, Clock, Evidence, Header, HeaderError,
    Headers, Height, Hint, HintSource, HintStatus, HostAction, Input, NodeVerdict, Params, Proof,
    ProofFetcher, Reask, State, Timestamp, Tracker, TxId, Word,
};
use bsv_wallet_toolbox::services::PostBeefResult;
use bsv_wallet_toolbox::{
    BroadcastStatus, StorageSqlx, WalletServices, WriteOne, BROADCAST_STATUS_REJECTED,
};
use serde::{Deserialize, Serialize};
use sqlx::Row as _;

/// Default seconds without a new hint before an announced or seen
/// transaction is asked for its proof (`TRACKER_AGE_SECS`): one block
/// interval.
pub const DEFAULT_AGE_SECS: u64 = 600;
/// Default re-asks one pass runs (`TRACKER_MAX_ASKS`).
pub const DEFAULT_MAX_ASKS: usize = 20;
/// The pause between two re-asks of one transaction doubles up to this
/// many times (600 s, then 1200 s, up to 64 times the age threshold).
const MAX_BACKOFF_DOUBLINGS: u32 = 6;
/// A transaction asked this many times in a row with no proof is not asked
/// again until a new hint names it (about five days at the default age).
pub(crate) const MAX_ASKS_PER_TX: u32 = 16;

/// The fault a pass reports for a claim it holds unannounced because the
/// wallet could not record it (see `tick`).
pub const CLAIM_HELD_WITHOUT_A_TRACKER: &str = "claim held, not announced: no chain tracker \
     is configured (CHAINTRACKS_URL=off), so the wallet could not record it; it is announced \
     and recorded once CHAINTRACKS_URL names your header service";
/// The fault a pass reports for a record the wallet owes itself and could
/// not be handed: the transaction is mined and the door holds every
/// `internalizeAction` while no chain tracker is configured (see
/// [`owed_records`]).
pub const RECORD_HELD_WITHOUT_A_TRACKER: &str = "mined, and its record in the wallet is held: no \
     chain tracker is configured (CHAINTRACKS_URL=off), so the wallet could not record it; it is \
     recorded once CHAINTRACKS_URL names your header service";
/// The fault of a pass that found a block replaced and could not read how far
/// down: the height whose header was not answered follows.
const HEADER_UNREAD: &str = "a block was replaced and how far down could not be read: the mined \
     rows not reached stay as stored and are looked at again at the next pass; no header at";
/// The fault of a pass that could not read whether the block of a payment
/// proven since the ring of tips was last written stands.
const UNVOUCHED_UNREAD: &str = "whether the block of a payment proven since the last pass that \
     could look still stands could not be read: its row stays as stored and is looked at again at \
     the next pass; no header at";
/// Recent tips kept to see a moved header.
pub(crate) const TIP_RING: usize = 12;
/// Headers one read asks the header service for at once, at most: one batch of
/// the spend gate's creators, so that what a first read needs is one round
/// trip (#788).
const ASKED_TOGETHER: usize = 32;
/// Words whose root moved (`Reask::Reorg`) asked for a proof, and
/// followed up at the broadcasters, per pass at most: a few, the pacing
/// the host's (ruling (5); the bsv-tracker 0.7.0 migration note).
pub const REORG_ASKS_PER_PASS: usize = 4;
/// Default spend depth (`SPEND_DEPTH`), and its floor: a coin is offered
/// when the block holding its transaction is at or below the tip.
pub const DEFAULT_SPEND_DEPTH: Height = 1;

// ---------------------------------------------------------------------------
// Headers
// ---------------------------------------------------------------------------

/// One pass's view of the active chain: the tip and the headers at the
/// heights the pass named, read from the header service through the
/// wallet's services. Fails closed: a height that was not read has no
/// answer, a read that failed is a fault, and with no tip nothing checks.
#[derive(Debug, Clone)]
pub struct HeaderSnapshot {
    tip: std::result::Result<(Height, String), String>,
    headers: BTreeMap<Height, std::result::Result<Header, String>>,
}

impl HeaderSnapshot {
    /// Read the tip and the headers at `heights`.
    pub async fn take<V: WalletServices + ?Sized>(
        services: &V,
        heights: impl IntoIterator<Item = Height>,
    ) -> Self {
        let tip = services
            .get_chain_tip_header()
            .await
            .map(|h| (h.height, h.hash.to_ascii_lowercase()))
            .map_err(|e| e.to_string());
        let mut snapshot = Self {
            tip,
            headers: BTreeMap::new(),
        };
        snapshot.extend(services, heights).await;
        snapshot
    }

    /// A snapshot of nothing: no tip, no header. Every check fails closed.
    pub fn unread() -> Self {
        Self {
            tip: Err("the header service was not read".to_string()),
            headers: BTreeMap::new(),
        }
    }

    /// Read the headers at `heights` that this snapshot does not hold yet,
    /// [`ASKED_TOGETHER`] at most at once: a read waits about one round trip
    /// for them, not one each (#788). Each ask passes the header service's
    /// rate gate by itself, so once a 429 is answered the asks not yet made
    /// are refused without a request. They are asked for in the order given.
    pub async fn extend<V: WalletServices + ?Sized>(
        &mut self,
        services: &V,
        heights: impl IntoIterator<Item = Height>,
    ) {
        let mut named = BTreeSet::new();
        let missing: Vec<Height> = heights
            .into_iter()
            .filter(|height| !self.headers.contains_key(height) && named.insert(*height))
            .collect();
        let mut waiting = missing.into_iter().map(|height| {
            Box::pin(async move {
                let answer = match services.get_header_for_height(height).await {
                    Ok(bytes) => header_of(&bytes),
                    Err(e) => Err(e.to_string()),
                };
                (height, answer)
            })
        });
        let mut asked: Vec<_> = waiting.by_ref().take(ASKED_TOGETHER).collect();
        // Polled here, no task of their own. An answer makes room
        // for the next ask, which is begun before this waits again.
        std::future::poll_fn(|cx| loop {
            let before = asked.len();
            asked.retain_mut(|ask| match ask.as_mut().poll(cx) {
                Poll::Ready((height, answer)) => {
                    self.headers.insert(height, answer);
                    false
                }
                Poll::Pending => true,
            });
            if asked.is_empty() && waiting.len() == 0 {
                return Poll::Ready(());
            }
            if asked.len() == before {
                return Poll::Pending;
            }
            asked.extend(waiting.by_ref().take(ASKED_TOGETHER - asked.len()));
        })
        .await;
    }

    /// The tip's height and hash, when the header service gave one.
    pub fn tip(&self) -> Option<(Height, &str)> {
        self.tip.as_ref().ok().map(|(h, hash)| (*h, hash.as_str()))
    }
}

impl Headers for HeaderSnapshot {
    fn header_at(&self, height: Height) -> std::result::Result<Option<Header>, HeaderError> {
        match self.headers.get(&height) {
            Some(Ok(header)) => Ok(Some(header.clone())),
            Some(Err(fault)) => Err(HeaderError(fault.clone())),
            None => Ok(None),
        }
    }

    fn tip_height(&self) -> std::result::Result<Height, HeaderError> {
        self.tip
            .as_ref()
            .map(|(height, _)| *height)
            .map_err(|fault| HeaderError(fault.clone()))
    }
}

/// The tracker's header projection of an 80-byte block header: its hash
/// and its merkle root, both as displayed.
fn header_of(bytes: &[u8]) -> std::result::Result<Header, String> {
    if bytes.len() != 80 {
        return Err(format!("a header of {} bytes", bytes.len()));
    }
    let display = |raw: &[u8]| {
        let mut reversed = raw.to_vec();
        reversed.reverse();
        hex::encode(reversed)
    };
    Ok(Header {
        hash: display(&bsv_sdk::primitives::hash::sha256d(bytes)),
        merkle_root: display(&bytes[36..68]),
    })
}

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

/// The host's clock: seconds since the epoch.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

// ---------------------------------------------------------------------------
// Hints
// ---------------------------------------------------------------------------

/// The hints of one pass: the broadcast memory rows of the tracked
/// transactions whose `(provider, word)` the row has not heard yet. A word
/// a broadcaster repeats every minute is one hint, so a refreshed `seen`
/// never resets the age clock.
#[derive(Debug, Default)]
pub struct MemoryHints {
    queue: VecDeque<(TxId, Hint)>,
}

impl MemoryHints {
    async fn read(storage: &StorageSqlx, rows: &[TrackedRow]) -> Result<Self> {
        let txids: Vec<String> = rows.iter().map(|r| r.txid.clone()).collect();
        if txids.is_empty() {
            return Ok(Self::default());
        }
        let mut records = storage.broadcast_records(None, &txids).await?;
        records.sort_by_key(|r| r.seen_at);
        let mut queue = VecDeque::new();
        for record in records {
            let Some(status) = record.ladder_status() else {
                continue;
            };
            let txid = record.txid.to_ascii_lowercase();
            let Some(row) = rows.iter().find(|r| r.txid == txid) else {
                continue;
            };
            // A broadcaster's "mined" carries no height here and is no
            // proof: it reads as a word that disagrees and asks for one.
            let (label, status) = match status {
                BroadcastStatus::Accepted => ("accepted", HintStatus::Accepted),
                BroadcastStatus::Seen => ("seen", HintStatus::Seen),
                BroadcastStatus::Mined => ("mined", HintStatus::Unknown),
                // The library's memory keeps a double-spend word under its own
                // name; the hint it gives here is a refusal's, as before.
                BroadcastStatus::Rejected | BroadcastStatus::DoubleSpend => (
                    "rejected",
                    HintStatus::Rejected {
                        reason: BROADCAST_STATUS_REJECTED.to_string(),
                    },
                ),
                BroadcastStatus::Unknown => ("unknown", HintStatus::Unknown),
            };
            let source = format!("{}|{}", record.provider, label);
            if row.hints.iter().any(|h| h.source == source) {
                continue;
            }
            let observed = record.seen_at.timestamp().max(0) as Timestamp;
            queue.push_back((txid, Hint::new(source, status, observed)));
        }
        Ok(Self { queue })
    }
}

impl HintSource for MemoryHints {
    type Error = Infallible;

    fn next_hint(&mut self) -> std::result::Result<Option<(TxId, Hint)>, Self::Error> {
        Ok(self.queue.pop_front())
    }
}

// ---------------------------------------------------------------------------
// Proofs
// ---------------------------------------------------------------------------

/// The host's proof transport: `get_merkle_path` for the transactions whose
/// re-ask is due, read before the tracker steps. What it hands over is a
/// raw path bound to its txid; the tracker checks it.
#[derive(Debug, Default)]
pub struct Courier {
    carried: HashMap<TxId, std::result::Result<Option<Proof>, String>>,
    /// A path carried for a subject the host binds no path to
    /// ([`proof_length::bind`]): the fault, never a proof.
    refused: HashMap<TxId, CheckError>,
}

impl Courier {
    /// Ask for the proof of each of `txids`, once. A path is bound to its
    /// txid only through [`proof_length::bind`], on the subject's bytes
    /// as `storage` holds them.
    ///
    /// # Errors
    ///
    /// The store's fault when a subject's bytes could not be read.
    pub async fn carry<V: WalletServices + ?Sized>(
        storage: &StorageSqlx,
        services: &V,
        txids: &[TxId],
    ) -> Result<Self> {
        let mut carried = HashMap::new();
        let mut refused = HashMap::new();
        for txid in txids {
            let answer = match services.get_merkle_path(txid, false).await {
                Ok(found) => match found.merkle_path {
                    Some(hex) => match MerklePath::from_hex(&hex) {
                        Ok(path) => {
                            let subject = proof_length::read_subject(storage, txid).await?;
                            match proof_length::bind(txid, Some(&subject), path) {
                                Ok(proof) => Ok(Some(proof)),
                                Err(fault) if subject.is_err() => {
                                    refused.insert(txid.clone(), fault);
                                    continue;
                                }
                                Err(fault) => Err(fault.to_string()),
                            }
                        }
                        Err(e) => Err(format!("not a merkle path: {e}")),
                    },
                    None => Ok(None),
                },
                Err(e) => Err(e.to_string()),
            };
            carried.insert(txid.clone(), answer);
        }
        Ok(Self { carried, refused })
    }

    /// The fault of a carried path bound to no proof, once.
    fn refusal(&mut self, txid: &str) -> Option<CheckError> {
        self.refused.remove(txid)
    }

    fn heights(&self) -> Vec<Height> {
        self.carried
            .values()
            .filter_map(|answer| answer.as_ref().ok()?.as_ref().map(Proof::height))
            .collect()
    }
}

impl ProofFetcher for Courier {
    type Error = String;

    /// The re-ask is not read: our own proof is asked for by every kind, a
    /// kind a later tracker minor adds among them, with `get_merkle_path`
    /// for the txid, read before the step and checked by the tracker. What a
    /// kind asks beyond it is in [`reasks`]; of a new kind this host does no
    /// more until it names it, and the kind is surfaced meanwhile by its word
    /// in the row's `reask` column and on `/tx/:txid` ([`reask_label`];
    /// bsv-tracker 0.9.0-beta.9, `### Hosts`; #612).
    fn fetch(
        &mut self,
        txid: &str,
        _reask: &Reask,
    ) -> std::result::Result<Option<Proof>, Self::Error> {
        self.carried.remove(txid).unwrap_or(Ok(None))
    }
}

// ---------------------------------------------------------------------------
// The stored row
// ---------------------------------------------------------------------------

/// One heard hint as the row keeps it: the hint's source, the crate's own
/// stored form of its status flattened beside it (`HintStatus`'s serde
/// form, tagged `status` by [`HintStatus::label`], its payload as
/// `height`, `reason`, `competitors` or `courier`), and when it was heard.
/// No hand map: a kind a later tracker minor adds is stored and read by the
/// crate's words with no line of this host naming it, and a status the
/// crate's reader refuses (a word it does not know, a kind whose payload is
/// missing) is refused here, never read as `unknown` (bsv-tracker
/// 0.9.0-beta.9, `### Hosts`; #612). The text is the one the hand map of
/// 0.19.0-beta.8 wrote, key for key, so the rows already stored read as
/// they are and write back identical (`stored_hint_tests`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredHint {
    source: String,
    #[serde(flatten)]
    status: HintStatus,
    observed: Timestamp,
}

impl StoredHint {
    fn of(hint: &Hint) -> Self {
        Self {
            source: hint.source.clone(),
            status: hint.status.clone(),
            observed: hint.observed,
        }
    }

    fn hint(&self) -> Hint {
        Hint::new(self.source.clone(), self.status.clone(), self.observed)
    }
}

/// One tracked transaction as the CLI's storage holds it: inputs to replay.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackedRow {
    txid: TxId,
    built: bool,
    /// The last word written by the tracker; absent on a new replay row.
    stored_word: Option<String>,
    /// Oldest first.
    hints: Vec<StoredHint>,
    /// The raw merkle path, hex. Checked again on every load.
    bump: Option<String>,
    /// The hash of the header the stored word was checked against, as the
    /// row last stored it (none unless the word was `mined`).
    header_hash: Option<String>,
    asks: u32,
    next_ask_at: Option<Timestamp>,
    /// The BEEF to hand to the broadcasters again, and when.
    reannounce_beef: Option<Vec<u8>>,
    reannounce_at: Option<Timestamp>,
    /// What the wallet records once a broadcaster takes it: the
    /// `internalizeAction` arguments, JSON.
    on_accept: Option<String>,
    /// Chain events that left the checked word other than a plain
    /// `mined` (stale, or suspect), oldest first, as their envelopes.
    /// Replayed after the proof on every load.
    chain: Vec<String>,
    /// A node's verdict as an earlier release stored it, from a
    /// broadcaster's refusal of the one announce of a `stale` episode.
    /// Replayed last, as stored. Nothing writes it now: a refusal of that
    /// announce is a hint on the row (`follow_up_stale`).
    verdict: Option<StoredVerdict>,
    /// The follow-up of the current `stale` episode: `read` once the
    /// broadcasters were asked for the transaction's status, `announced`
    /// once it was handed to them, `monitor` when the toolbox's monitor
    /// holds it. Cleared when the word leaves `stale`.
    follow_up: Option<String>,
    /// What is kept of this host's acts on the tracker's re-asks.
    acts: reasks::Acts,
    /// The subject's bytes as the store holds them, judged
    /// ([`proof_length::read_subject`]) before the stored path is bound
    /// ([`proof_length::bind`]); `None` until read, which binds nothing.
    subject: Option<proof_length::Subject>,
    /// The row as it was loaded, by which what another task stored since is
    /// told.
    loaded: writers::Loaded,
}

/// What ended the payment as the row keeps it: a node's verdict (read and
/// replayed; this release writes none), or a competitor and its checked proof
/// ([`beaten`]). The verdicts' map onto the tracker's `NodeVerdict` stays
/// exhaustive: that enum is not `#[non_exhaustive]` and no ruled row
/// extends it, so a kind added to it stops this build at a compile error
/// here, the right place (#612).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum StoredVerdict {
    Rejected { reason: String },
    Conflicted { competitors: Vec<TxId> },
    Beaten(beaten::Beaten),
}

impl StoredVerdict {
    /// The evidence the replay feeds; none for a competitor with no proof on
    /// the row, or one whose stored proof no longer builds.
    fn evidence(&self) -> Option<Evidence> {
        Some(Evidence::Verdict(match self {
            Self::Rejected { reason } => NodeVerdict::Rejected {
                reason: reason.clone(),
            },
            Self::Conflicted { competitors } => NodeVerdict::Conflicted {
                competitors: competitors.clone(),
            },
            Self::Beaten(kept) => {
                let proof = kept.proof.as_ref()?.proof().ok()?;
                return Some(Evidence::Competitor(proof));
            }
        }))
    }
}

/// The pause after `asks` re-asks: the age threshold, doubling up to
/// [`MAX_BACKOFF_DOUBLINGS`] times.
pub(crate) fn backoff(age_threshold: Timestamp, asks: u32) -> Timestamp {
    age_threshold.saturating_mul(1 << asks.min(MAX_BACKOFF_DOUBLINGS))
}

/// No headers: the view for replaying the hints alone.
struct NoHeaders;

impl Headers for NoHeaders {
    fn header_at(&self, _height: Height) -> std::result::Result<Option<Header>, HeaderError> {
        Ok(None)
    }

    fn tip_height(&self) -> std::result::Result<Height, HeaderError> {
        Ok(0)
    }
}

impl TrackedRow {
    fn new(txid: &str) -> Self {
        Self {
            txid: txid.to_ascii_lowercase(),
            built: true,
            stored_word: None,
            hints: vec![],
            bump: None,
            header_hash: None,
            asks: 0,
            next_ask_at: None,
            reannounce_beef: None,
            reannounce_at: None,
            on_accept: None,
            chain: vec![],
            verdict: None,
            follow_up: None,
            acts: reasks::Acts::default(),
            subject: None,
            loaded: writers::Loaded::default(),
        }
    }

    /// The headers the stored reorgs or invalidations deactivated, by height,
    /// oldest event first: every deactivated hash at a height it shares with
    /// another is kept.
    fn deactivated(&self) -> Deactivated {
        merged(
            self.chain_events()
                .iter()
                .map(|event| deactivated_of(event, Some(self))),
        )
    }

    /// Whether this `mined` row is on another branch than the one whose
    /// headers a reorg `replaced`: the header its proof was checked against is
    /// none of them. It was proven on the new branch before the event arrived,
    /// or is on some other chain, which a pass's own look finds
    /// ([`reread`]): the event says nothing of it (#799). A row that keeps an
    /// earlier event is still being judged, and hears this one too.
    fn is_off(&self, replaced: &Deactivated) -> bool {
        let named = |hash: &String| {
            replaced
                .values()
                .flatten()
                .any(|header| header.hash == *hash)
        };
        self.chain.is_empty() && self.header_hash.as_ref().is_some_and(|hash| !named(hash))
    }

    /// The word the hints alone give (`built`, `announced`, `seen`, ...):
    /// the tier a `stale` word stands on, its status before its proof
    /// (ruling 7b (b): the payment reads "confirming").
    fn tier(&self) -> &'static str {
        let params = Params::new(DEFAULT_AGE_SECS, u64::from(DEFAULT_SPEND_DEPTH));
        let mut state = State::new(self.txid.clone());
        if self.built {
            let _ = state.step(&params, &NoHeaders, Input::Host(HostAction::Build));
        }
        for hint in &self.hints {
            let _ = state.step(&params, &NoHeaders, Input::Hint(hint.hint()));
        }
        word_label(state.word())
    }

    /// The stored chain events, decoded with lowercase hashes, including
    /// events kept before delivery normalized them. One that no longer
    /// decodes is reported and not replayed.
    fn chain_events(&self) -> Vec<ChainEvent> {
        self.chain
            .iter()
            .filter_map(|json| match decode_envelope(json.as_bytes()) {
                Ok(event) => Some(lowercase_chain_event(event)),
                Err(fault) => {
                    tracing::warn!(txid = %self.txid, %fault, "a stored chain event does not decode");
                    None
                }
            })
            .collect()
    }

    /// Keep `event` on the row when it left the state anything but a
    /// plain checked `mined`; forget every kept event when it did. One
    /// `tip` is kept at most (each rechecks the same suspect mark).
    fn keep_chain(&mut self, state: &State, event: &ChainEvent) -> Result<()> {
        let plain = matches!(state.word(), Word::Mined(_)) && !state.suspect();
        if plain && state.reask().is_none() {
            self.chain.clear();
            return Ok(());
        }
        if matches!(event, ChainEvent::Tip { .. } | ChainEvent::TipAge { .. }) {
            self.chain.retain(|json| {
                !matches!(
                    decode_envelope(json.as_bytes()),
                    Ok(ChainEvent::Tip { .. } | ChainEvent::TipAge { .. })
                )
            });
        }
        self.chain
            .push(serde_json::to_string(&ChainEnvelope::new(event.clone()))?);
        Ok(())
    }

    /// The old and new branch over `headers` with `gone` deactivated; the old
    /// one answers this row's checked header (`header_hash`).
    fn branches<'a, H: Headers>(
        &'a self,
        headers: &'a H,
        gone: &'a Deactivated,
    ) -> (OldBranch<'a, H>, NewBranch<'a, H>) {
        let old = OldBranch {
            live: headers,
            deactivated: gone,
            checked: self.header_hash.as_deref(),
        };
        let new = NewBranch {
            live: headers,
            deactivated: gone,
        };
        (old, new)
    }

    /// Feed the stored inputs to `tracker`, as [`TrackedRow::replay`] feeds
    /// them to one state; `deactivated` adds the headers the event being
    /// delivered takes away.
    fn replay_into<H: Headers>(
        &self,
        tracker: &mut Tracker,
        headers: &H,
        deactivated: &Deactivated,
    ) {
        let gone = merged([self.deactivated(), deactivated.clone()]);
        let (old, new) = self.branches(headers, &gone);
        tracker.track(self.txid.clone());
        if self.built {
            let _ = tracker.apply(&self.txid, &new, Input::Host(HostAction::Build));
        }
        for hint in &self.hints {
            let _ = tracker.apply(&self.txid, &new, Input::Hint(hint.hint()));
        }
        if let Some(Ok(proof)) = self.proof() {
            let _ = tracker.apply(&self.txid, &old, Input::Evidence(Evidence::Proof(proof)));
        }
        for event in self.chain_events() {
            let _ = tracker.apply(&self.txid, &new, Input::Evidence(Evidence::Chain(event)));
        }
        if let Some(evidence) = self.verdict.as_ref().and_then(StoredVerdict::evidence) {
            let _ = tracker.apply(&self.txid, &new, Input::Evidence(evidence));
        }
    }

    fn proof(&self) -> Option<std::result::Result<Proof, CheckError>> {
        let hex = self.bump.as_deref()?;
        Some(
            MerklePath::from_hex(hex)
                .map_err(|e| CheckError::InvalidProof(e.to_string()))
                .and_then(|path| proof_length::bind(&self.txid, self.subject.as_ref(), path)),
        )
    }

    /// Read the subject's bytes for the stored path, before it is bound.
    async fn read_subject(&mut self, storage: &StorageSqlx) -> Result<()> {
        if self.bump.is_some() {
            self.subject = Some(proof_length::read_subject(storage, &self.txid).await?);
        }
        Ok(())
    }

    /// Keep `hint` on the row and feed it to the row's replayed `state`.
    fn hear<H: Headers>(&mut self, state: &mut State, params: &Params, headers: &H, hint: Hint) {
        let was = word_label(state.word());
        self.hints.push(StoredHint::of(&hint));
        let _ = state.step(params, headers, Input::Hint(hint));
        if word_label(state.word()) != was {
            self.acts.moved();
        }
    }

    /// [`Self::hear`] in a pass. A word that disagrees is asked about now,
    /// not after the pause an earlier re-ask earned. A re-ask kind this host
    /// does not name (a later tracker minor's) keeps the pause it has (#612).
    fn hear_now<H: Headers>(
        &mut self,
        state: &mut State,
        params: &Params,
        headers: &H,
        hint: Hint,
    ) {
        self.hear(state, params, headers, hint);
        if matches!(state.reask(), Some(Reask::Hint(_))) {
            self.asks = 0;
            self.next_ask_at = None;
        }
    }

    /// One more ask that brought nothing: the next one waits a pause that
    /// doubles with each ask, up to [`MAX_BACKOFF_DOUBLINGS`] times.
    fn pause(&mut self, age_threshold: Timestamp, now: Timestamp) {
        let pause = backoff(age_threshold, self.asks);
        self.asks = self.asks.saturating_add(1);
        self.next_ask_at = Some(now.saturating_add(pause));
    }

    fn proof_height(&self) -> Option<Height> {
        let path = MerklePath::from_hex(self.bump.as_deref()?).ok()?;
        path.compute_root(Some(Txid::from_hex(&self.txid).ok()?))
            .ok()?;
        Some(path.block_height)
    }

    /// The heights the replay reads a header at: the stored path's, and the
    /// competitor's when the row keeps one.
    fn heights(&self) -> impl Iterator<Item = Height> {
        let theirs = match &self.verdict {
            Some(StoredVerdict::Beaten(kept)) => kept.proof.as_ref().map(|p| p.height),
            _ => None,
        };
        self.proof_height().into_iter().chain(theirs)
    }

    /// Replay the stored inputs. The stored path is checked against
    /// `headers` like any other proof, except at a height a stored event
    /// deactivated, where it is checked against the header it was checked
    /// against then, so the event's recheck runs again on the new branch
    /// and a `stale` word stands with its `Reask::Reorg` until a new proof.
    /// A path that no longer checks leaves the hint-tier word and a re-ask,
    /// and is returned as the fault.
    fn replay<H: Headers>(&self, params: &Params, headers: &H) -> (State, Option<CheckError>) {
        let gone = self.deactivated();
        let (old, new) = self.branches(headers, &gone);
        let mut state = State::new(self.txid.clone());
        if self.built {
            let _ = state.step(params, &new, Input::Host(HostAction::Build));
        }
        for hint in &self.hints {
            let _ = state.step(params, &new, Input::Hint(hint.hint()));
        }
        let fault = match self.proof() {
            Some(Ok(proof)) => state
                .step(params, &old, Input::Evidence(Evidence::Proof(proof)))
                .err(),
            Some(Err(fault)) => Some(fault),
            None => None,
        };
        for event in self.chain_events() {
            let _ = state.step(params, &new, Input::Evidence(Evidence::Chain(event)));
        }
        if let Some(evidence) = self.verdict.as_ref().and_then(StoredVerdict::evidence) {
            let _ = state.step(params, &new, Input::Evidence(evidence));
        }
        (state, fault)
    }
}

/// Every label [`word_label`] produces, one per variant of the crate's
/// [`Word`]: a stored word outside them is not one the host wrote.
pub const WORD_LABELS: [&str; 10] = [
    "unknown",
    "built",
    "announced",
    "seen",
    "mined",
    "stale",
    "rejected",
    "conflicted",
    "abandoned",
    "handed",
];

/// A stored word, when it is one [`word_label`] produces.
fn known_word(stored: Option<&str>) -> Option<&'static str> {
    stored.and_then(|stored| WORD_LABELS.into_iter().find(|label| *label == stored))
}

/// The tracker's word, as one lowercase label.
pub fn word_label(word: &Word) -> &'static str {
    match word {
        Word::Unknown => "unknown",
        Word::Built => "built",
        Word::Announced => "announced",
        Word::Seen => "seen",
        Word::Mined(_) => "mined",
        Word::Stale => "stale",
        Word::Rejected { .. } => "rejected",
        Word::Conflicted { .. } => "conflicted",
        Word::Abandoned => "abandoned",
        Word::Handed => "handed",
    }
}

/// The pending re-ask as the row's `reask` column and `/tx/:txid` show it:
/// the crate's word ([`Reask::label`]), then the payload this host names
/// (`reorg@900`, `fork@900`, `proof_failed@900`, `hint:arcade|seen`). A
/// kind with no payload is its word alone (`recheck`, `age`, `spend`), and
/// so is a kind a later tracker minor adds, until this host names its
/// payload: kept and surfaced by the crate's word, never mapped to another
/// kind and never dropped (bsv-tracker 0.9.0-beta.9, `### Hosts`; #612).
fn reask_label(reask: &Reask) -> String {
    let word = reask.label();
    match reask {
        Reask::Reorg { height } | Reask::Fork { height } | Reask::ProofFailed { height } => {
            format!("{word}@{height}")
        }
        Reask::Hint(hint) => format!("{word}:{}", hint.source),
        _ => word.to_string(),
    }
}

/// Ensure the tracker tables used by its reads and the feed's status read.
pub(crate) async fn ensure_tables(storage: &StorageSqlx) -> Result<()> {
    // Read first: a store that has every table and column sends nothing to
    // the writer (the read paths call this too).
    let reader = storage.pool();
    if crate::store::has_column(reader, "tracker_states", "follow_up").await?
        && crate::store::has_column(reader, "tracker_states", "verdict").await?
        && crate::store::has_column(reader, "tracker_states", "acts").await?
        && crate::store::has_column(reader, "tracker_states", "chain").await?
        && crate::store::has_column(reader, "tracker_meta", "value").await?
        && crate::store::has_column(reader, "tracker_adopt_checks", "reported").await?
    {
        return Ok(());
    }
    // One write: the tables, and each column a later version added with
    // the read that says it is missing.
    let mut writer = storage.write_tx().await?;
    // Added with the dead row's reports (0.19.0, #328).
    crate::store::ensure_adopt_checks(&mut writer).await?;
    for sql in [
        "CREATE TABLE IF NOT EXISTS tracker_states (\
            txid TEXT PRIMARY KEY, \
            built INTEGER NOT NULL DEFAULT 1, \
            hints TEXT NOT NULL DEFAULT '[]', \
            bump TEXT, \
            word TEXT NOT NULL DEFAULT 'unknown', \
            height INTEGER, \
            header_hash TEXT, \
            reask TEXT, \
            asks INTEGER NOT NULL DEFAULT 0, \
            next_ask_at INTEGER, \
            reannounce_beef BLOB, \
            reannounce_at INTEGER, \
            on_accept TEXT, \
            updated_at INTEGER NOT NULL DEFAULT 0)",
        "CREATE INDEX IF NOT EXISTS tracker_states_word ON tracker_states (word)",
        "CREATE INDEX IF NOT EXISTS tracker_states_height ON tracker_states (height)",
        "CREATE TABLE IF NOT EXISTS tracker_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    ] {
        sqlx::query(sql).execute(&mut *writer).await?;
    }
    // Added with the chain-event feed (0.9.0); a table made before it
    // gains the column empty.
    let has_chain: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('tracker_states') WHERE name = 'chain'",
    )
    .fetch_one(&mut *writer)
    .await?;
    if has_chain == 0 {
        sqlx::query("ALTER TABLE tracker_states ADD COLUMN chain TEXT NOT NULL DEFAULT '[]'")
            .execute(&mut *writer)
            .await?;
    }
    // Added with the follow-up of a `stale` word (0.14.0, ruling 7d (c)).
    for (column, sql) in [
        (
            "verdict",
            "ALTER TABLE tracker_states ADD COLUMN verdict TEXT",
        ),
        (
            "follow_up",
            "ALTER TABLE tracker_states ADD COLUMN follow_up TEXT",
        ),
    ] {
        let has: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('tracker_states') WHERE name = ?",
        )
        .bind(column)
        .fetch_one(&mut *writer)
        .await?;
        if has == 0 {
            sqlx::query(sql).execute(&mut *writer).await?;
        }
    }
    reasks::ensure_column(&mut writer).await?;
    writer.commit().await?;
    Ok(())
}

const ROW_COLUMNS: &str = "txid, built, word, hints, bump, header_hash, asks, next_ask_at, \
     reannounce_beef, reannounce_at, on_accept, chain, verdict, follow_up, acts";

/// What a pass, a load and a delivery say of a row they hold: its stored
/// hints do not read, so it is not replayed and not written.
pub const HINTS_UNREADABLE: &str =
    "a stored hint does not read; the row is held as stored, not replayed and not written";

/// A stored row whose `hints` column does not read by the crate's stored
/// form of a status (a word this build's tracker does not know, a kind
/// whose payload is missing, a column that is not JSON). The row is the
/// inputs to replay, so a row with a hint it cannot read is another state:
/// it is kept exactly as stored, never replayed, never written back, and
/// named among the faults (#612). Its `word`, `height` and `reask` columns
/// stay what the last build that could read it wrote, and `/tx/:txid`
/// serves them as before.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HeldRow {
    txid: TxId,
    /// The last word stored for it.
    stored_word: Option<String>,
    /// The hints column's parse error.
    fault: String,
}

impl HeldRow {
    /// The fault line: `txid: what`, as every other fault of a pass.
    fn fault_line(&self) -> String {
        format!("{}: {HINTS_UNREADABLE}: {}", self.txid, self.fault)
    }

    /// The fault surfaced where no report is kept (a load, a delivery).
    fn warn(&self) {
        tracing::warn!(
            marker = "tracker_row_held",
            txid = %self.txid,
            fault = %self.fault,
            "{HINTS_UNREADABLE}"
        );
    }
}

/// Split loaded rows into the rows to replay and the rows held as stored.
fn readable(
    rows: impl IntoIterator<Item = std::result::Result<TrackedRow, HeldRow>>,
) -> (Vec<TrackedRow>, Vec<HeldRow>) {
    let (mut read, mut held) = (Vec::new(), Vec::new());
    for row in rows {
        match row {
            Ok(row) => read.push(row),
            Err(row) => held.push(row),
        }
    }
    (read, held)
}

fn row_of(row: &sqlx::sqlite::SqliteRow) -> std::result::Result<TrackedRow, HeldRow> {
    let hints: String = row.get("hints");
    let chain: String = row.get("chain");
    let hints = match serde_json::from_str(&hints) {
        Ok(hints) => hints,
        Err(e) => {
            return Err(HeldRow {
                txid: row.get("txid"),
                stored_word: row.get("word"),
                fault: format!("the hints column does not parse: {e}"),
            })
        }
    };
    let read = TrackedRow {
        txid: row.get("txid"),
        built: row.get::<i64, _>("built") != 0,
        stored_word: row.get("word"),
        hints,
        bump: row.get("bump"),
        header_hash: row.get("header_hash"),
        asks: row.get::<i64, _>("asks").max(0) as u32,
        next_ask_at: row
            .get::<Option<i64>, _>("next_ask_at")
            .map(|t| t.max(0) as Timestamp),
        reannounce_beef: row.get("reannounce_beef"),
        reannounce_at: row
            .get::<Option<i64>, _>("reannounce_at")
            .map(|t| t.max(0) as Timestamp),
        on_accept: row.get("on_accept"),
        chain: serde_json::from_str(&chain).unwrap_or_default(),
        verdict: row
            .get::<Option<String>, _>("verdict")
            .and_then(|v| serde_json::from_str(&v).ok()),
        follow_up: row.get("follow_up"),
        acts: row
            .get::<Option<String>, _>("acts")
            .and_then(|acts| serde_json::from_str(&acts).ok())
            .unwrap_or_default(),
        subject: None,
        loaded: writers::Loaded::default(),
    };
    Ok(TrackedRow {
        loaded: writers::Loaded::of(&read),
        ..read
    })
}

/// The stored row of `txid`, or the row held as stored when its hints do
/// not read ([`HeldRow`]).
async fn load_stored(
    storage: &StorageSqlx,
    txid: &str,
) -> Result<Option<std::result::Result<TrackedRow, HeldRow>>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROW_COLUMNS} FROM tracker_states WHERE txid = ?"
    )))
    .bind(txid.to_ascii_lowercase())
    .fetch_optional(storage.pool())
    .await?;
    Ok(row.as_ref().map(row_of))
}

/// The stored row of `txid`, its subject's bytes read for its stored path
/// ([`TrackedRow::read_subject`]); a row held as stored ([`HeldRow`]) is an
/// error naming it, so a caller with no answer of its own for one never
/// replays it or writes it back.
async fn load_row(storage: &StorageSqlx, txid: &str) -> Result<Option<TrackedRow>> {
    match load_stored(storage, txid).await? {
        Some(Ok(mut row)) => {
            row.read_subject(storage).await?;
            Ok(Some(row))
        }
        Some(Err(held)) => Err(anyhow::anyhow!(held.fault_line())),
        None => Ok(None),
    }
}

async fn store_row<H: Headers>(
    storage: &StorageSqlx,
    row: &TrackedRow,
    state: &State,
    now: Timestamp,
    view: (&Params, &H),
) -> Result<()> {
    store_word(storage, None, (row, state), now, view).await
}

/// [`store_row`], with `kept_word` written in place of the state's word
/// ([`store_word_in`]): one write of the store.
async fn store_word<H: Headers>(
    storage: &StorageSqlx,
    kept_word: Option<&str>,
    stepped: (&TrackedRow, &State),
    now: Timestamp,
    view: (&Params, &H),
) -> Result<()> {
    let mut tx = storage.write_tx().await?;
    let to = (storage, &mut *tx);
    let held = store_word_in(to, kept_word, stepped, now, None, view).await?;
    tx.commit().await?;
    crate::competitor_depth::log_held_unproven(held);
    Ok(())
}

/// The live hash that settled a proof checked on a deactivated header.
/// The crate clears the mark on a root match but retains its checked header.
/// Once the kept events clear, replay checks the proof on this live header,
/// consistent with #233: a kept event still deactivating the stored hash
/// continues to select that header in `OldBranch`.
fn settled_header_hash(
    state: &State,
    snapshot: &HeaderSnapshot,
    deactivated: &Deactivated,
) -> Option<String> {
    let Word::Mined(mined) = state.word() else {
        return None;
    };
    if state.suspect() || state.reask().is_some() {
        return None;
    }
    let checked = mined.checked();
    if !deactivated
        .get(&mined.height())?
        .iter()
        .any(|header| header.hash == checked.header().hash)
    {
        return None;
    }
    snapshot
        .header_at(mined.height())
        .ok()
        .flatten()
        .filter(|header| header.merkle_root == checked.root())
        .map(|header| header.hash)
}

/// [`store_row`] in the caller's write, with `kept_word` written in place of
/// the state's word: the dead word a failed check of the toolbox's proof
/// leaves standing ([`adopt_proven`]). The state's checked hash is stored
/// unless chain delivery supplies the live hash its completed recheck stood on
/// ([`settled_header_hash`]).
///
/// A stored `beaten` verdict stands whatever `row` carries: every pass reads
/// its rows, asks its services and writes them back, and a competitor's proof
/// kept in between, with the hold it ended, would be written over by the
/// verdict as it was read. That verdict is [`beaten::keep`]'s alone to change.
/// Every other column another task wrote since `row` was loaded is joined with
/// this one's, and the state is the joined row's replay under `view`
/// ([`writers`]).
async fn store_word_in<H: Headers>(
    (storage, conn): (&StorageSqlx, &mut sqlx::SqliteConnection),
    kept_word: Option<&str>,
    (row, state): (&TrackedRow, &State),
    now: Timestamp,
    settled_hash: Option<String>,
    view: (&Params, &H),
) -> Result<Option<HeldUnproven>> {
    let joined = Box::pin(writers::joined(storage, conn, (row, state), view)).await?;
    let (row, state, kept_word, settled_hash) = match &joined {
        Some(both) if both.unread => {
            writers::store_heard(conn, &both.row).await?;
            return Ok(None);
        }
        // A dead word that was to stand is the one stored by now. A `mined`
        // one stands with its height and block, or not at all.
        Some(both) => {
            let word = kept_word.and(both.word.as_deref());
            if word == Some("mined") && !matches!(both.state.word(), Word::Mined(_)) {
                writers::store_heard(conn, &both.row).await?;
                return Ok(None);
            }
            (&both.row, &both.state, word, None)
        }
        None => (row, state, kept_word, settled_hash),
    };
    let stored = refusal_hold::beaten::verdict_on(conn, &row.txid).await?;
    let verdict = match stored.filter(|stored| beaten::is_beaten(stored)) {
        Some(stored) => Some(stored),
        None => row
            .verdict
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?,
    };
    let said = (kept_word, verdict.as_deref());
    store_verdict_in(conn, said, row, state, now, settled_hash).await
}

/// The one statement that writes a row's word or its verdict, and so the one
/// place that says what may stand beside a competitor's kept proof (#785,
/// #794): with `verdict` keeping one, the word is `mined` or `conflicted`,
/// whatever the caller's replay or `kept_word` gave, since the lineage rule
/// reads the word ([`crate::store::dead_lineage_rows`]).
///
/// Such a proof is looked at by the hold's close step alone, so a write that
/// leaves one beside `conflicted` leaves the payment's hold open, whatever the
/// row read before it ([`refusal_hold::beaten::open_unproven_on`], which says
/// when an ended one stays ended): the close step then lets the proof go once
/// its block is gone, or ends the hold by it at the depth. A write that leaves
/// no such proof, or `mined`, reads nothing of the hold. Answers the hold it
/// opened, which the caller logs once its transaction has committed.
async fn store_verdict_in(
    conn: &mut sqlx::SqliteConnection,
    (kept_word, verdict): (Option<&str>, Option<&str>),
    row: &TrackedRow,
    state: &State,
    now: Timestamp,
    settled_hash: Option<String>,
) -> Result<Option<HeldUnproven>> {
    let said = kept_word.unwrap_or_else(|| word_label(state.word()));
    let unproven = said != "mined" && verdict.is_some_and(beaten::keeps_a_proof);
    let word = if unproven { "conflicted" } else { said };
    let left_mined = unproven
        && refusal_hold::beaten::word_beside_a_proof(conn, &row.txid)
            .await?
            .is_some_and(|before| before == "mined");
    let (height, header_hash) = match state.word() {
        Word::Mined(mined) => (
            Some(mined.height() as i64),
            Some(settled_hash.unwrap_or_else(|| mined.checked().header().hash.clone())),
        ),
        _ => (None, None),
    };
    if let ("mined", Word::Mined(mined), Some(hash)) = (word, state.word(), &header_hash) {
        crate::store::unvouched::record_on(conn, &row.txid, mined.height(), hash).await?;
    }
    sqlx::query(
        "INSERT INTO tracker_states \
            (txid, built, hints, bump, word, height, header_hash, reask, asks, next_ask_at, \
             reannounce_beef, reannounce_at, on_accept, chain, verdict, follow_up, acts, \
             updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(txid) DO UPDATE SET built = excluded.built, hints = excluded.hints, \
            bump = excluded.bump, \
            word = excluded.word, \
            height = excluded.height, \
            header_hash = excluded.header_hash, reask = excluded.reask, asks = excluded.asks, \
            next_ask_at = excluded.next_ask_at, reannounce_beef = excluded.reannounce_beef, \
            reannounce_at = excluded.reannounce_at, on_accept = excluded.on_accept, \
            chain = excluded.chain, \
            verdict = excluded.verdict, \
            follow_up = excluded.follow_up, \
            acts = excluded.acts, \
            updated_at = excluded.updated_at",
    )
    .bind(&row.txid)
    .bind(row.built as i64)
    .bind(serde_json::to_string(&row.hints)?)
    .bind(&row.bump)
    .bind(word)
    .bind(height)
    .bind(header_hash)
    .bind(state.reask().map(reask_label))
    .bind(row.asks as i64)
    .bind(row.next_ask_at.map(|t| t as i64))
    .bind(&row.reannounce_beef)
    .bind(row.reannounce_at.map(|t| t as i64))
    .bind(&row.on_accept)
    .bind(serde_json::to_string(&row.chain)?)
    .bind(verdict)
    // The follow-up belongs to one `stale` episode.
    .bind(
        row.follow_up
            .as_deref()
            .filter(|_| matches!(state.word(), Word::Stale)),
    )
    .bind(row.acts.stored()?)
    .bind(now as i64)
    .execute(&mut *conn)
    .await?;
    if !unproven {
        return Ok(None);
    }
    refusal_hold::beaten::open_unproven_on(conn, &row.txid, left_mined, look_again(now)?).await
}

/// What the storage holds for `txid`: the word, the mined height and the
/// pending re-ask the tracker gave at its last step. A view for a person;
/// nothing is decided from it.
pub async fn stored_word(
    storage: &StorageSqlx,
    txid: &str,
) -> Result<Option<(String, Option<Height>, Option<String>)>> {
    ensure_tables(storage).await?;
    let row = sqlx::query("SELECT word, height, reask FROM tracker_states WHERE txid = ?")
        .bind(txid.to_ascii_lowercase())
        .fetch_optional(storage.pool())
        .await?;
    Ok(row.map(|r| {
        (
            r.get("word"),
            r.get::<Option<i64>, _>("height").map(|h| h as Height),
            r.get("reask"),
        )
    }))
}

/// The tier a stored `stale` word stands on: the word its hints alone give
/// (`announced`, `seen`), its status before its proof. `None` for any
/// other word, and for a txid the tracker holds no row for. Ruling 7b (b)
/// of 2026-10-20 20:1xZ (bsv-stack-lean `docs/DECISIONS-2026-10-19.md`
/// section 8c): a payment whose transaction went `stale` returns to its
/// pre-proof status and reads "confirming".
pub async fn stored_tier(storage: &StorageSqlx, txid: &str) -> Result<Option<&'static str>> {
    ensure_tables(storage).await?;
    let word: Option<String> = sqlx::query_scalar("SELECT word FROM tracker_states WHERE txid = ?")
        .bind(txid.to_ascii_lowercase())
        .fetch_optional(storage.pool())
        .await?;
    if word.as_deref() != Some("stale") {
        return Ok(None);
    }
    match load_stored(storage, txid).await? {
        Some(Ok(row)) => Ok(Some(row.tier())),
        // The tier is the hints' replay, which a held row has none of
        // (#612): no tier is served, and the hold is surfaced; the word and
        // the re-ask the row last stored are served as they are.
        Some(Err(held)) => {
            held.warn();
            Ok(None)
        }
        None => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// What a broadcaster answered to a transaction the host just handed over
// ---------------------------------------------------------------------------

/// The broadcasters' answer to one post, read as a hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostAnswer {
    /// A broadcaster took it.
    Accepted { provider: String },
    /// None took it and one called it not final: its lock time has not
    /// passed for the node behind that broadcaster. Transient.
    NotFinal { provider: String, said: String },
    /// None took it, for some other reason (or none answered).
    Refused { said: String },
}

/// Does a broadcaster's refusal say "not final"? The node's word is
/// `non-final`; ARC and Arcade carry it under code 476, which the toolbox
/// reads as retryable (bsv-wallet-toolbox-rs `ARCADE_CODE_NON_FINAL`).
pub fn says_not_final(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["non-final", "nonfinal", "non final", "not final"]
        .iter()
        .any(|word| lower.contains(word))
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|token| token == "476")
}

/// Read the results of one `post_beef`.
pub fn read_post(results: &[PostBeefResult]) -> PostAnswer {
    if let Some(accepted) = results.iter().find(|r| r.is_success()) {
        return PostAnswer::Accepted {
            provider: accepted.name.clone(),
        };
    }
    let said: Vec<(String, String)> = results
        .iter()
        .map(|r| {
            let detail = r
                .error
                .clone()
                .or_else(|| r.txid_results.iter().find_map(|t| t.data.clone()))
                .unwrap_or_else(|| r.status.clone());
            (r.name.clone(), detail)
        })
        .collect();
    if let Some((provider, detail)) = said.iter().find(|(_, detail)| says_not_final(detail)) {
        return PostAnswer::NotFinal {
            provider: provider.clone(),
            said: detail.clone(),
        };
    }
    PostAnswer::Refused {
        said: if said.is_empty() {
            "none answered".to_string()
        } else {
            said.iter()
                .map(|(name, detail)| format!("{name}: {detail}"))
                .collect::<Vec<_>>()
                .join("; ")
        },
    }
}

/// A BEEF to hand to the broadcasters again, and when.
#[derive(Debug, Clone)]
pub struct Reannounce {
    /// The BEEF, as it was posted.
    pub beef: Vec<u8>,
    /// Not before this time (seconds since the epoch).
    pub at: Timestamp,
    /// What the wallet records when a broadcaster takes it then.
    pub on_accept: Option<InternalizeActionArgs>,
}

/// What the host keeps on a tracked row beside what it heard.
#[derive(Debug, Clone)]
pub enum Keep {
    /// Nothing more.
    Nothing,
    /// A broadcaster called it not final: the BEEF to hand over again, and
    /// when.
    Reannounce(Reannounce),
    /// A broadcaster took it: the record the wallet owes itself for it,
    /// kept until the wallet has made it (#638).
    Record(InternalizeActionArgs),
}

/// Track a transaction this wallet built and just handed to a broadcaster,
/// and feed what the broadcaster said, as a hint. `not_before` holds every
/// re-ask until that time (a transaction that cannot be mined before its
/// lock time has no proof to ask for before it); `keep` is what stays on
/// the row beside the hint: the BEEF to hand over again then, or the
/// record the wallet owes itself. Returns the tracker's word and its
/// pending re-ask.
pub async fn heard<C: Clock>(
    storage: &StorageSqlx,
    clock: &C,
    opts: &TickOptions,
    txid: &str,
    hint: Hint,
    not_before: Option<Timestamp>,
    keep: Keep,
) -> Result<(String, Option<String>)> {
    ensure_tables(storage).await?;
    let mut row = match load_stored(storage, txid).await? {
        // A row with a stored path is past this: its word is read, never
        // rewritten from a hint.
        Some(Ok(row)) if row.bump.is_some() => {
            let stored = stored_word(storage, txid).await?.unwrap_or_default();
            return Ok((stored.0, stored.2));
        }
        // A row whose stored hints do not read is held as stored (#612):
        // the hint is not added and nothing is written; its last word and
        // re-ask are read, and the hold is surfaced here and on each pass.
        Some(Err(held)) => {
            held.warn();
            let stored = stored_word(storage, txid).await?.unwrap_or_default();
            return Ok((stored.0, stored.2));
        }
        Some(Ok(row)) => row,
        None => TrackedRow::new(txid),
    };
    let params = opts.params();
    let headers = HeaderSnapshot::unread();
    let (mut state, _) = row.replay(&params, &headers);
    if !row.hints.iter().any(|h| h.source == hint.source) {
        row.hear(&mut state, &params, &headers, hint);
    }
    row.asks = 0;
    row.next_ask_at = not_before;
    if let Some(at) = not_before {
        row.acts.hold_until(at, opts.age_threshold);
    }
    (row.reannounce_beef, row.reannounce_at, row.on_accept) = match keep {
        Keep::Reannounce(again) => (
            Some(again.beef),
            Some(again.at),
            again
                .on_accept
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
        ),
        Keep::Record(args) => (None, None, Some(serde_json::to_string(&args)?)),
        Keep::Nothing => (None, None, None),
    };
    store_row(storage, &row, &state, clock.now(), (&params, &headers)).await?;
    Ok((
        word_label(state.word()).to_string(),
        state.reask().map(reask_label),
    ))
}

// ---------------------------------------------------------------------------
// The door's word for a received body
// ---------------------------------------------------------------------------

/// The door's word (#645, P1): after the wallet took in a body
/// (`internalizeAction`), give the transaction its tracker row. A body with
/// no proof is `built` at the door (bsv-stack-lean `590ca1a5`,
/// `conformance/wallet-gate-vectors.json`; `lean/Wallet.lean`
/// `onInternalize`: the tracker takes the host act `build`): the row is a
/// new [`TrackedRow`] whose replay feeds the crate's reducer
/// `HostAction::Build`, never a word set by hand.
///
/// Nothing is written, and `None` is returned, for a transaction the wallet
/// does not hold out and unproven (a body that arrived with its proof is
/// `completed`: the pass adopts it with its checked proof,
/// [`adopt_proven`], and the gate reads the stored proof meanwhile). A row
/// that exists is read, never reset: its asks, its pause and its re-announce
/// stay; a row with a stored path, and a row held as stored ([`HeldRow`]),
/// answer their stored word.
///
/// One row per transaction: `tracker_states` is keyed by the txid, as the
/// toolbox's broadcast memory (`broadcast_seen`, one row per txid and
/// provider) is, so two users of one store who hold the same transaction
/// read one word. The word is about the transaction (who took its bytes,
/// which block holds it), never about a user, and so is its take: a
/// broadcaster's acceptance of these bytes is the same fact whichever
/// user's door posted them.
///
/// **The take.** The toolbox posts a new body with no proof itself, at the
/// door, and answers `accepted` whatever the broadcasters said. What they
/// said is read here from the one record a broadcaster's answer leaves,
/// the broadcast memory: the wallet's services write a row for each
/// broadcaster that accepted the bytes, named by its provider, and each is
/// fed to the reducer as that provider's acceptance. The toolbox's request
/// status is never a take: it reads `unmined` after an accepted post, and
/// also with no post at all (a body whose proof the proof gate deferred is
/// stored with its request created `unmined`; the merge of a `noSend`
/// transaction advances its request to `unmined`). So the row reads
/// `announced` when a broadcaster took the bytes and stays `built` when
/// none did (a refusal, a fault, no broadcaster, no post).
///
/// **A courier's sighting.** `sighting` names a courier that handed this
/// host the transaction's bytes with no proof (`receive`'s couriers): a
/// node the host did not broadcast through holds it unmined, which is the
/// crate's `HintStatus::MempoolPresent`. Over `built` it reads `announced`,
/// as an acceptance does (bsv-tracker 0.7.0); it never writes `seen` or a
/// chain word.
///
/// Returns the word and the pending re-ask.
///
/// # Errors
///
/// A failed read or write of the store.
pub async fn door<C: Clock>(
    storage: &StorageSqlx,
    clock: &C,
    opts: &TickOptions,
    txid: &str,
    sighting: Option<&str>,
) -> Result<Option<(String, Option<String>)>> {
    ensure_tables(storage).await?;
    let txid = txid.to_ascii_lowercase();
    if !crate::store::held_unproven(storage.pool(), &txid).await? {
        return Ok(None);
    }
    let as_stored = |stored: Option<(String, Option<Height>, Option<String>)>| {
        stored.map(|(word, _, reask)| (word, reask))
    };
    let (row, new) = match load_stored(storage, &txid).await? {
        Some(Ok(row)) if row.bump.is_some() => {
            return Ok(as_stored(stored_word(storage, &txid).await?));
        }
        Some(Err(held)) => {
            held.warn();
            return Ok(as_stored(stored_word(storage, &txid).await?));
        }
        Some(Ok(row)) => (row, false),
        None => (TrackedRow::new(&txid), true),
    };
    let mut row = row;
    let params = opts.params();
    let headers = HeaderSnapshot::unread();
    let (mut state, _) = row.replay(&params, &headers);
    let now = clock.now();
    let heard = hear_takes(storage, &params, now, &mut row, &mut state, sighting).await?;
    if new || heard {
        store_row(storage, &row, &state, now, (&params, &headers)).await?;
    }
    Ok(Some((
        word_label(state.word()).to_string(),
        state.reask().map(reask_label),
    )))
}

/// What [`door`] hears of `row`'s transaction, fed to its `state` and kept
/// on the row: the broadcasters' takes, then a courier's `sighting`. Whether
/// anything was new. The caller stores the row.
///
/// Apart from [`door`] so that a test can hand it a state the stored inputs
/// do not give (one that was ended) and parameters this host never uses
/// (`Params::doors` on; `tests/arch_tracker_doors.rs` keeps them off in the
/// shipped code).
async fn hear_takes(
    storage: &StorageSqlx,
    params: &Params,
    now: Timestamp,
    row: &mut TrackedRow,
    state: &mut State,
    sighting: Option<&str>,
) -> Result<bool> {
    let headers = HeaderSnapshot::unread();
    let mut changed = false;
    // The take: what the broadcasters said of these bytes, as the
    // toolbox's broadcast memory holds it (the pass's hints, each
    // `(provider, word)` heard once). Nothing else is a take.
    let mut memory = MemoryHints::read(storage, std::slice::from_ref(row)).await?;
    while let Ok(Some((_, hint))) = memory.next_hint() {
        row.hear(state, params, &headers, hint);
        changed = true;
    }
    // A courier's sighting: the crate's mempool-presence hint, heard once
    // per courier.
    if let Some(courier) = sighting {
        let source = format!("{courier}|mempool_present");
        if !row.hints.iter().any(|h| h.source == source) {
            let status = HintStatus::MempoolPresent {
                source: courier.to_string(),
            };
            row.hear(state, params, &headers, Hint::new(source, status, now));
            changed = true;
        }
    }
    Ok(changed)
}

/// [`door`] on the host's clock and default parameters, for a caller that
/// has just taken a body in: the payment is stored whatever happens here,
/// so a fault is logged and never returned.
pub async fn door_word(storage: &StorageSqlx, txid: &str) {
    door_sighted(storage, txid, None).await;
}

/// The create door's word (#659): after this wallet signed an action of
/// its own, give the transaction its tracker row, `built` by the crate's
/// reducer (`HostAction::Build`, the host act the stack's wallet model
/// takes when the wallet signs: `onCreateD`), and hear what the
/// broadcasters' memory holds of it, as [`door`] does for a received body.
/// Called on every road this host signs by (the spend gate's door for the
/// served `createAction`, `send`, `drain`, `split` and `gift-send`; the
/// served `signAction`), before the post where
/// the host posts itself and after the toolbox's call where the toolbox
/// posts. A `noSend` action and a delayed one read `built` until sent. A
/// row that exists (the pass's adoption, the door's word, a claim's
/// announce) is read, never reset, so a second write changes nothing. The
/// action is signed whatever happens here: a fault is logged and never
/// returned.
pub async fn signed_word(storage: &StorageSqlx, txid: &str) {
    let opts = TickOptions::default();
    if let Err(fault) = door(storage, &SystemClock, &opts, txid, None).await {
        tracing::warn!(
            marker = "signed_word_not_written",
            %txid,
            %fault,
            "the signed action's tracker row was not written at signing; a pass adopts it once it is handed to a broadcaster"
        );
    }
}

/// [`door_word`], with the courier that handed the bytes over unproven.
pub async fn door_sighted(storage: &StorageSqlx, txid: &str, sighting: Option<&str>) {
    let opts = TickOptions::default();
    if let Err(fault) = door(storage, &SystemClock, &opts, txid, sighting).await {
        tracing::warn!(
            marker = "door_word_not_written",
            %txid,
            %fault,
            "the received transaction's tracker row was not written at the door; the next pass writes it"
        );
    }
}

// ---------------------------------------------------------------------------
// The pass
// ---------------------------------------------------------------------------

/// The host's parameters of a pass.
#[derive(Debug, Clone)]
pub struct TickOptions {
    /// Seconds without a new hint before an announced or seen transaction
    /// is asked for its proof (the tracker's `Params::age_threshold`).
    pub age_threshold: Timestamp,
    /// Re-asks one pass runs.
    pub max_asks: usize,
    /// How deep the block holding a coin's transaction must be before the
    /// coin is offered (`SPEND_DEPTH`): the tip is depth 1. The stack's
    /// wallet charter R3 (b), ruled 2026-10-12 (bsv-stack-lean
    /// `lean/Wallet.lean`, `guardDepth`): the spend depth is the host's
    /// parameter, named in its config, with 1 the floor; a number below 1
    /// reads as 1. Read by [`spend_guard`], where the host decides whether
    /// a coin may be spent.
    pub spend_depth: Height,
    /// What the toolbox's monitor does in this process (the daemon). Where it
    /// follows a `stale` episode up, the status read and the one announce are
    /// its own (`reask_lost_proof`, after its demotion) and the pass makes
    /// neither; where it posts, the age act does not ([`Self::posts_by_age`]).
    pub beside: Beside,
    /// `REFUSED_PAYMENT_COINS`: whether the hold of a beaten payment whose
    /// competitor was never found waits for a person (`hold`) or ends by
    /// itself (`release`) once the asking is over
    /// ([`crate::competitor_depth`]).
    pub refused_coins: crate::config::RefusedPaymentCoins,
    /// The headers this process remembers for [`read_creators`] (#788): its
    /// configuration's ([`TickOptions::from_config`]), else one of its own,
    /// empty.
    pub headers: HeaderMemory,
}

impl Default for TickOptions {
    /// The defaults: what [`TickOptions::from_config`] gives with
    /// `TRACKER_AGE_SECS`, `TRACKER_MAX_ASKS` and `SPEND_DEPTH` unset.
    fn default() -> Self {
        Self {
            age_threshold: DEFAULT_AGE_SECS,
            max_asks: DEFAULT_MAX_ASKS,
            spend_depth: DEFAULT_SPEND_DEPTH,
            beside: Beside::default(),
            refused_coins: crate::config::RefusedPaymentCoins::Hold,
            headers: HeaderMemory::default(),
        }
    }
}

impl TickOptions {
    /// `TRACKER_AGE_SECS`, `TRACKER_MAX_ASKS` and `SPEND_DEPTH` as the
    /// configuration read them at start (`crate::config::HostSettings`).
    #[must_use]
    pub fn from_config(config: &crate::config::Config) -> Self {
        let host = &config.host;
        Self {
            age_threshold: host.tracker_age_secs,
            max_asks: host.tracker_max_asks,
            spend_depth: host.spend_depth,
            refused_coins: host.refused_payment_coins,
            headers: config.headers.clone(),
            ..Self::default()
        }
        .floored()
    }

    /// The options with the spend depth at its floor of 1 or above (R3).
    #[must_use]
    pub fn floored(mut self) -> Self {
        self.spend_depth = self.spend_depth.max(DEFAULT_SPEND_DEPTH);
        self
    }

    /// Whether the age act posts, the one place that decides it: where the
    /// wallet library's monitor posts a waiting payment again at its own
    /// pace, this host only asks for the proof (#847).
    fn posts_by_age(&self) -> bool {
        !self.beside.posts
    }

    fn params(&self) -> Params {
        Params::new(self.age_threshold, u64::from(self.spend_depth))
    }
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TickReport {
    /// The tip this pass read, its height and its hash as displayed; `None`
    /// when the header service gave none.
    #[serde(skip)]
    pub tip: Option<(Height, String)>,
    /// Rows read this pass (never the mined ones, unless a header moved).
    pub tracked: usize,
    /// The wallet's own unproven transactions tracked for the first time.
    pub adopted: usize,
    /// Proven creators of coins we hold, newly tracked or revived from a
    /// dead word by the toolbox's stored proof replayed against the headers
    /// of the moment: `mined` when its root checks.
    pub adopted_mined: Vec<String>,
    /// The same, whose stored root does not meet the header at its height:
    /// tracked with the re-ask `proofFailed`, no word written.
    pub adopted_proof_failed: Vec<String>,
    /// New hints fed.
    pub hints: usize,
    /// Re-asks run: one proof request each.
    pub asked: usize,
    /// Transactions whose proof checked this pass: the word is `mined`.
    pub mined: Vec<String>,
    /// Re-asks that brought no proof; each is asked again after its pause.
    pub no_proof: Vec<String>,
    /// Payments whose named competitors were asked for, and an answer came.
    pub competitors_read: Vec<String>,
    /// Payments past the age threshold with no proof, posted again: once to
    /// each broadcaster.
    pub posted: Vec<String>,
    /// Mined rows whose stored path no longer meets the active header.
    pub moved: Vec<String>,
    /// The lowest height this pass cannot vouch for, when a block a past
    /// pass saw is no longer in the chain ([`reread::walk`]).
    pub moved_from: Option<Height>,
    /// Transactions handed to the broadcasters again and accepted.
    pub reannounced: Vec<String>,
    /// Transactions handed over again and still called not final; each is
    /// handed over again after a pause.
    pub not_final: Vec<String>,
    /// What the wallet is to record this pass (`txid`, the
    /// `internalizeAction` arguments): each transaction accepted on a
    /// re-announce, and each mined one whose record the wallet is still
    /// owed. The caller that holds the wallet runs [`record_accepted`].
    #[serde(skip)]
    pub on_accept: Vec<(String, String)>,
    /// Records the wallet owes itself that this pass holds and did not
    /// hand over (`txid: why`): a transaction not mined yet, one whose word
    /// says the network refused it, one tried [`MAX_ASKS_PER_TX`] times.
    pub owed: Vec<String>,
    /// `stale` words a broadcaster knows, read once this episode: no
    /// announce (ruling 7d (c)).
    pub stale_known: Vec<String>,
    /// `stale` words no broadcaster knew, announced once and taken.
    pub stale_announced: Vec<String>,
    /// `stale` words whose follow-up is the toolbox's monitor's
    /// ([`TickOptions::beside`]): no status read, no announce here.
    pub stale_to_monitor: Vec<String>,
    /// `stale` words whose one announce a broadcaster refused, the refusal
    /// kept on the row as a hint: `txid: rejected` or `txid: double_spend`.
    pub stale_refused: Vec<String>,
    /// Faults the host reports: `txid: what failed`.
    pub faults: Vec<String>,
    /// What the wallet's storage did with each checked proof.
    pub stored: Vec<String>,
}

impl TickReport {
    /// A row held as stored ([`HeldRow`]): logged, and named among the
    /// faults once.
    fn hold(&mut self, held: &HeldRow) {
        held.warn();
        let line = held.fault_line();
        if !self.faults.contains(&line) {
            self.faults.push(line);
        }
    }

    /// Nothing moved and nothing was asked.
    pub fn is_quiet(&self) -> bool {
        self.adopted == 0
            && self.adopted_mined.is_empty()
            && self.adopted_proof_failed.is_empty()
            && self.hints == 0
            && self.asked == 0
            && self.competitors_read.is_empty()
            && self.posted.is_empty()
            && self.reannounced.is_empty()
            && self.not_final.is_empty()
            && self.moved.is_empty()
            && self.stale_known.is_empty()
            && self.stale_announced.is_empty()
            && self.stale_to_monitor.is_empty()
            && self.stale_refused.is_empty()
            && self.faults.is_empty()
    }

    /// One line.
    pub fn summary(&self) -> String {
        format!(
            "tracker tick: {} tracked ({} new), {} proven creator(s) adopted ({} mined, {} proof failed), {} hint(s), {} announced again ({} still not final), {} re-ask(s): {} mined, {} without a proof, {} competitor read(s), {} posted again by age, {} moved, {} stale followed up ({} known, {} announced, {} refused (a hint), {} the monitor's), {} fault(s)",
            self.tracked,
            self.adopted,
            self.adopted_mined.len() + self.adopted_proof_failed.len(),
            self.adopted_mined.len(),
            self.adopted_proof_failed.len(),
            self.hints,
            self.reannounced.len(),
            self.not_final.len(),
            self.asked,
            self.mined.len(),
            self.no_proof.len(),
            self.competitors_read.len(),
            self.posted.len(),
            self.moved.len(),
            self.stale_known.len()
                + self.stale_announced.len()
                + self.stale_refused.len()
                + self.stale_to_monitor.len(),
            self.stale_known.len(),
            self.stale_announced.len(),
            self.stale_refused.len(),
            self.stale_to_monitor.len(),
            self.faults.len(),
        )
    }
}

/// The recent tips, newest last, each with its hash.
type Ring = Vec<(Height, String)>;

/// The ring of tips, read from `tracker_meta`.
async fn read_ring(storage: &StorageSqlx) -> Ring {
    sqlx::query("SELECT value FROM tracker_meta WHERE key = 'tips'")
        .fetch_optional(storage.pool())
        .await
        .ok()
        .flatten()
        .and_then(|r| serde_json::from_str(&r.get::<String, _>("value")).ok())
        .unwrap_or_default()
}

/// The heights of [`read_ring`]'s tips.
#[cfg(test)]
pub(crate) async fn ring_heights(storage: &StorageSqlx) -> Vec<Height> {
    let ring = read_ring(storage).await;
    ring.into_iter().map(|(height, _)| height).collect()
}

/// Keep `ring`, and in the same write say of the heights of `stand`, each
/// found standing under its last tip, that the ring vouches for them, and of
/// those `replaced` that it does not
/// ([`crate::store::unvouched::vouch_on`]).
async fn write_ring(
    storage: &StorageSqlx,
    ring: &[(Height, String)],
    stand: &[(Height, String)],
    replaced: &[Height],
) -> Result<()> {
    let mut tx = storage.write_tx().await?;
    crate::store::unvouched::vouch_on(&mut tx, stand, replaced).await?;
    sqlx::query(
        "INSERT INTO tracker_meta (key, value) VALUES ('tips', ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(serde_json::to_string(ring)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// What the ring says once its tips are compared with our headers: the
/// replacement it saw, if any ([`reread::walk`] then says how far down it
/// reaches, since a pass may have skipped blocks, #799), and the ring with the
/// replaced tips dropped and the tip appended, `None` where it is to stay as
/// stored. One header read when the tip advanced, none when it did not, and
/// one more per replaced tip of the ring.
///
/// A ring tip is replaced only by a header read at its height with another
/// hash. One above the tip the service answers (it restarted, or a copy
/// behind the others answered), or whose header is not answered, is unread:
/// where none was read as replaced nothing is concluded, and the hashes are
/// compared once the tip is back. One above a tip read as replaced went with
/// it.
async fn moved_since<V: WalletServices + ?Sized>(
    services: &V,
    snapshot: &mut HeaderSnapshot,
    mut ring: Ring,
) -> (Option<Replacement>, Option<Ring>) {
    let Some((tip_height, tip_hash)) = snapshot.tip().map(|(h, hash)| (h, hash.to_string())) else {
        return (None, None);
    };
    let mut replaced = None;
    let mut stands = None;
    let mut unread = None;
    for at in (0..ring.len()).rev() {
        let height = ring[at].0;
        let active = if height == tip_height {
            tip_hash.clone()
        } else if height > tip_height {
            unread = Some(height);
            continue;
        } else {
            snapshot.extend(services, [height]).await;
            let Ok(Some(header)) = snapshot.header_at(height) else {
                unread = Some(height);
                break;
            };
            header.hash
        };
        if active == ring[at].1 {
            stands = Some(height);
            break;
        }
        replaced = Some(height);
        unread = None;
        ring.truncate(at);
    }
    let replaced = replaced.map(|lowest| Replacement {
        lowest,
        stands,
        unread,
    });
    if unread.is_some() && replaced.is_none() {
        return (None, None);
    }
    if ring.last().map(|(h, _)| *h) != Some(tip_height) {
        ring.push((tip_height, tip_hash));
    }
    if ring.len() > TIP_RING {
        let extra = ring.len() - TIP_RING;
        ring.drain(..extra);
    }
    (replaced, Some(ring))
}

/// A hold ended on the tip of `snapshot`, which may be newer than the last one
/// a pass saw: the ring learns it, so that the next pass sees that block
/// replaced. Where a block the ring holds is gone already the ring is left as
/// it is, for the pass to find. The heights the ring does not vouch for stay
/// so: this looks at none of them.
pub(crate) async fn ring_learns<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    snapshot: &mut HeaderSnapshot,
) -> Result<()> {
    let kept = read_ring(storage).await;
    if let (None, Some(ring)) = moved_since(services, snapshot, kept.clone()).await {
        if ring != kept {
            write_ring(storage, &ring, &[], &[]).await?;
        }
    }
    Ok(())
}

/// The ring of tips says a block from `height` up was replaced, so each hold that ended on a
/// competitor mined there is opened again and judged anew
/// ([`crate::store::refusal_hold::beaten::open_again_on`]).
async fn held_again(storage: &StorageSqlx, height: Height, now: Timestamp) -> Result<()> {
    if !refusal_hold::readable(storage.pool()).await? {
        return Ok(());
    }
    let (now, look_at) = look_again(now)?;
    let mut tx = storage.write_tx().await?;
    let from = Replaced::From(height);
    let held = refusal_hold::beaten::open_again_on(&mut tx, &from, now, look_at).await?;
    tx.commit().await?;
    crate::competitor_depth::log_held_again(held);
    Ok(())
}

/// `now`, and when a payment whose competitor's block was replaced is looked
/// at next: ten minutes on, so that a header service behind the others does
/// not end its hold on the old block.
pub(crate) fn look_again(now: Timestamp) -> Result<(i64, i64)> {
    Ok((
        i64::try_from(now)?,
        i64::try_from(now.saturating_add(DEFAULT_AGE_SECS))?,
    ))
}

/// The blocks an event says are gone, `None` for one that replaces none.
fn replaced_by(event: &ChainEvent) -> Option<Replaced> {
    match event {
        ChainEvent::Fork { height: from, .. }
        | ChainEvent::Reorg {
            fork_height: from, ..
        }
        | ChainEvent::Split {
            fork_height: from, ..
        } => Some(Replaced::From(*from)),
        ChainEvent::Invalidated { block_hash } => Some(Replaced::Block(block_hash.clone())),
        ChainEvent::Tip { .. }
        | ChainEvent::SplitResolved { .. }
        | ChainEvent::Frozen { .. }
        | ChainEvent::TipAge { .. } => None,
    }
}

/// One pass of the host. See the module docs.
pub async fn tick<V: WalletServices + ?Sized, C: Clock>(
    storage: &StorageSqlx,
    services: &V,
    clock: &C,
    opts: &TickOptions,
) -> Result<TickReport> {
    ensure_tables(storage).await?;
    let params = opts.params();
    let now = clock.now();
    let mut report = TickReport::default();

    // The wallet's own transactions that are out and unproven, tracked
    // from the first pass that sees them. Never anyone else's.
    let adopted = sqlx::query(
        "INSERT OR IGNORE INTO tracker_states (txid, word, updated_at) \
         SELECT DISTINCT lower(txid), 'built', ? FROM transactions \
         WHERE txid IS NOT NULL AND status IN ('unproven', 'sending')",
    )
    .bind(now as i64)
    .write_on(storage)
    .await?;
    report.adopted = adopted.rows_affected() as usize;

    // Did a header we stood on move? Then the mined rows whose own header is
    // another now are read again, and no other mined row is. The feed's events
    // were delivered before this, where one is read: what they moved is not
    // found again here.
    let mut snapshot = HeaderSnapshot::take(services, []).await;
    report.tip = snapshot.tip().map(|(h, hash)| (h, hash.to_string()));
    let look = reread::look(storage, services, &mut snapshot).await?;
    report.moved_from = look.from;
    report.faults.extend(look.faults.iter().cloned());
    if let Some(from) = look.from {
        // Ahead of the ring's write: a pass that stops here does it again.
        held_again(storage, from, now).await?;
    }

    let (mut rows, held_as_stored) = readable(
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {ROW_COLUMNS} FROM tracker_states \
             WHERE word IN ('unknown', 'built', 'handed', 'announced', 'seen', 'stale') \
                OR {} \
             ORDER BY txid",
            crate::store::unvouched::MINED_AT_ONE_OF
        )))
        .bind(serde_json::to_string(&look.replaced)?)
        .fetch_all(storage.pool())
        .await?
        .iter()
        .map(row_of),
    );
    report.tracked = rows.len() + held_as_stored.len();
    // A row whose stored hints do not read is held as stored: it leaves
    // the pass before anything is read for it, is never replayed and never
    // written, and is named among the faults on every pass that selects it
    // (#612). Its word, height and re-ask columns stay as last written.
    for held in &held_as_stored {
        report.hold(held);
    }

    // Read: the subjects' bytes, the headers the stored paths name, and
    // the new hints.
    for row in &mut rows {
        row.read_subject(storage).await?;
    }
    snapshot
        .extend(services, rows.iter().flat_map(TrackedRow::heights))
        .await;
    let mut hints = MemoryHints::read(storage, &rows).await?;

    // Step: replay each row, feed its hints, tick its clock.
    let mut states: HashMap<TxId, State> = HashMap::new();
    for row in rows.iter_mut() {
        let (state, fault) = row.replay(&params, &snapshot);
        if let Some(fault) = fault {
            // The stored path does not check against the active header:
            // the row is back at its hint-tier word with a re-ask, due now.
            if matches!(fault, CheckError::RootMismatch(_)) {
                // The path proves inclusion in a block that is no longer
                // active: it is dropped, and a new one is asked for.
                row.bump = None;
                row.chain.clear();
                report.moved.push(row.txid.clone());
                tracing::warn!(
                    marker = "tracker_stored_proof_moved",
                    txid = %row.txid,
                    "a stored merkle path no longer meets the active header; asking again"
                );
            } else {
                report.faults.push(format!("{}: {fault}", row.txid));
            }
            row.asks = 0;
            row.next_ask_at = None;
        }
        states.insert(row.txid.clone(), state);
    }
    // What is pending is carried out before anything more is fed: the next
    // step may write over it (#847). A word whose root moved goes ahead.
    let mut acting = reasks::Acting::begin(storage, services, opts, &params, now);
    for reorgs in [true, false] {
        for row in rows.iter_mut() {
            let Some(state) = states.get_mut(&row.txid) else {
                continue;
            };
            if matches!(state.reask(), Some(Reask::Reorg { .. })) == reorgs {
                acting
                    .pending(row, state, &mut snapshot, &mut report)
                    .await?;
            }
        }
    }
    while let Ok(Some((txid, hint))) = hints.next_hint() {
        let (Some(state), Some(row)) = (
            states.get_mut(&txid),
            rows.iter_mut().find(|r| r.txid == txid),
        ) else {
            continue;
        };
        // Proven in this pass: the broadcast memory keeps the word, to be
        // heard should the block go.
        if matches!(state.word(), Word::Mined(_)) {
            continue;
        }
        row.hear_now(state, &params, &snapshot, hint);
        report.hints += 1;
        acting
            .pending(row, state, &mut snapshot, &mut report)
            .await?;
    }
    // Announce again what a broadcaster called not final, at its time.
    // The lock time passing on our clock is not the node's rule passing
    // (the node reads the median time past, about an hour behind; the rule
    // is the sibling's, bsv-script-lean `docs/BLOCK-CONSENSUS.md` section
    // 2.2), so "not final" again is expected and waits one more pause.
    //
    // A row that carries `on_accept` (the wallet's record of a claim, owed
    // once a broadcaster takes it) is held while this host has no chain
    // tracker: the toolbox's door holds every `internalizeAction` of such a
    // wallet (#509), so an announce would put the claim's outputs on chain
    // with no record of them. The test is the one the receiving commands
    // use (the services' `get_chain_tracker`, which reads configuration and
    // asks nothing), read once a pass and only when such a row is due. A
    // held row is not posted and not written: it keeps its BEEF, its time,
    // its record, its asks and its word, it leaves the rest of the pass,
    // and the report names it in `faults`.
    let mut tracker_present: Option<bool> = None;
    let mut held: Vec<TxId> = Vec::new();
    for row in rows.iter_mut() {
        let (Some(beef), Some(at)) = (row.reannounce_beef.clone(), row.reannounce_at) else {
            continue;
        };
        let Some(state) = states.get_mut(&row.txid) else {
            continue;
        };
        if at > now || matches!(state.word(), Word::Mined(_)) {
            continue;
        }
        if row.on_accept.is_some() {
            if tracker_present.is_none() {
                tracker_present = Some(services.get_chain_tracker().await.is_ok());
            }
            let present = tracker_present == Some(true);
            if !present {
                report
                    .faults
                    .push(format!("{}: {CLAIM_HELD_WITHOUT_A_TRACKER}", row.txid));
                held.push(row.txid.clone());
                continue;
            }
        }
        let again = now.saturating_add(opts.age_threshold);
        row.acts.hold_until(again, opts.age_threshold);
        let pause = Some(again);
        let answer = crate::host_post::post(storage, services, &beef, &row.txid).await;
        if let Ok(Some(e)) = answer.as_ref().map(|posted| &posted.unrecorded) {
            report.faults.push(format!(
                "{}: announced again, and its answer was not recorded: {e}",
                row.txid
            ));
        }
        match answer.map(|posted| read_post(&posted.words)) {
            Ok(PostAnswer::Accepted { provider }) => {
                let hint = Hint::new(format!("{provider}|accepted"), HintStatus::Accepted, now);
                row.hear(state, &params, &snapshot, hint);
                row.reannounce_beef = None;
                row.reannounce_at = None;
                row.asks = 0;
                row.next_ask_at = pause;
                report.reannounced.push(row.txid.clone());
                // The record stays on the row until the wallet has made it
                // (#620): the caller tries the door now, and a door that
                // declines leaves it for the pass after the proof.
                if let Some(args) = row.on_accept.clone() {
                    report.on_accept.push((row.txid.clone(), args));
                }
            }
            Ok(PostAnswer::NotFinal { .. }) => {
                row.asks = row.asks.saturating_add(1);
                row.next_ask_at = pause;
                if row.asks >= MAX_ASKS_PER_TX {
                    row.reannounce_at = None;
                    report.faults.push(format!(
                        "{}: still not final after {MAX_ASKS_PER_TX} announces; not announced again",
                        row.txid
                    ));
                } else {
                    row.reannounce_at = pause;
                    report.not_final.push(row.txid.clone());
                }
            }
            Ok(PostAnswer::Refused { said }) => {
                row.reannounce_at = None;
                row.next_ask_at = pause;
                report.faults.push(format!(
                    "{}: refused when announced again: {said}",
                    row.txid
                ));
            }
            Err(e) => {
                // Not sent, or no answer: the same again, one pause on.
                row.reannounce_at = pause;
                report
                    .faults
                    .push(format!("{}: could not announce again: {e}", row.txid));
            }
        }
    }
    rows.retain(|row| !held.contains(&row.txid));
    for txid in &held {
        states.remove(txid);
    }
    follow_up_stale(
        storage,
        services,
        opts.beside.follows_stale,
        (&params, &snapshot, now),
        &mut rows,
        &mut states,
        &mut report,
    )
    .await;
    // What the two steps above heard, then the clock, then the age act.
    for row in rows.iter_mut() {
        let Some(state) = states.get_mut(&row.txid) else {
            continue;
        };
        acting
            .pending(row, state, &mut snapshot, &mut report)
            .await?;
        row.tick(state, &params, &snapshot, now);
        acting.age(row, state, &mut snapshot, &mut report).await?;
    }

    // Keep the state, and hand each checked proof to the wallet's own
    // storage through its one proof funnel.
    for row in &rows {
        let state = &states[&row.txid];
        store_row(storage, row, state, now, (&params, &snapshot)).await?;
        if let (true, Word::Mined(mined)) = (report.mined.contains(&row.txid), state.word()) {
            let checked = mined.checked();
            let outcome = storage
                .ingest_merkle_proof(
                    &row.txid,
                    &checked.proof().path().to_binary()?,
                    checked.height(),
                    &checked.header().hash,
                    Some(checked.root()),
                )
                .await;
            report.stored.push(match outcome {
                Ok(outcome) => format!("{}: {outcome:?}", row.txid),
                Err(e) => format!("{}: not stored: {e}", row.txid),
            });
        }
    }
    adopt_proven(storage, services, &mut snapshot, &params, now, &mut report).await?;
    look.keep(storage).await?;
    // Last, so the pass's own work is stored whatever this step meets, and
    // a row this pass proved or adopted as `mined` is seen.
    owed_records(storage, services, opts.age_threshold, now, &mut report).await?;
    Ok(report)
}

/// The follow-up of a `stale` word at the broadcasters, ruling 7d (c) of
/// 2026-10-20 20:1xZ (bsv-stack-lean `docs/DECISIONS-2026-10-19.md`
/// section 8c): once per `stale` episode, the status read at the
/// broadcasters (`get_broadcaster_statuses`: Arcade `GET /tx/{txid}`,
/// classic ARC `GET /v1/tx/{txid}`). A broadcaster that knows the
/// transaction ends the matter, its word kept as a hint. When every one
/// that answered does not know it, the transaction is announced once, its
/// stored BEEF handed over (the transaction as bytes, its parents with
/// their paths); never a second time in the same episode. A broadcaster's
/// refusal of that announce is a hint on the row (`<provider>|rejected`,
/// or `<provider>|double_spend` with the competitors it names), stepped
/// into the tracker as its reducer takes a refusal: it moves no word and
/// re-asks. It is never a node's verdict. No answer at all announces
/// nothing. Hints
/// are kept on the row and replay before the proof on the next load, so
/// the word stays `stale` with its `Reask::Reorg` until a new proof.
///
/// Load: one status read and at most one announce per `stale` word, for
/// at most [`REORG_ASKS_PER_PASS`] words a pass; bounded by our own
/// transactions, never a sweep.
///
/// With `monitor_follows` the episode's follow-up is the toolbox's
/// (`reask_lost_proof` after its demotion): the row is marked `monitor`,
/// once, and nothing is read or announced here, so the daemon makes one
/// status read and at most one announce per episode, not two.
async fn follow_up_stale<V: WalletServices + ?Sized, H: Headers>(
    storage: &StorageSqlx,
    services: &V,
    monitor_follows: bool,
    (params, headers, observed): (&Params, &H, Timestamp),
    rows: &mut [TrackedRow],
    states: &mut HashMap<TxId, State>,
    report: &mut TickReport,
) {
    let mut followed = 0;
    for row in rows.iter_mut() {
        if followed >= REORG_ASKS_PER_PASS {
            break;
        }
        let Some(state) = states.get_mut(&row.txid) else {
            continue;
        };
        if !matches!(state.word(), Word::Stale) || row.follow_up.is_some() {
            continue;
        }
        if monitor_follows {
            row.follow_up = Some("monitor".to_string());
            report.stale_to_monitor.push(row.txid.clone());
            continue;
        }
        followed += 1;
        let statuses = services.get_broadcaster_statuses(&row.txid).await;
        row.follow_up = Some("read".to_string());
        let known: Vec<(String, &'static str, HintStatus)> = statuses
            .iter()
            .filter_map(|(provider, status)| {
                let (label, hint) = match status {
                    BroadcastStatus::Accepted => ("accepted", HintStatus::Accepted),
                    BroadcastStatus::Seen => ("seen", HintStatus::Seen),
                    BroadcastStatus::Mined => ("mined", HintStatus::Unknown),
                    BroadcastStatus::Rejected | BroadcastStatus::DoubleSpend => (
                        "rejected",
                        HintStatus::Rejected {
                            reason: "rejected".to_string(),
                        },
                    ),
                    BroadcastStatus::Unknown => return None,
                };
                Some((provider.clone(), label, hint))
            })
            .collect();
        if !known.is_empty() {
            for (provider, label, status) in known {
                let source = format!("{provider}|{label}");
                if !row.hints.iter().any(|h| h.source == source) {
                    row.hints
                        .push(StoredHint::of(&Hint::new(source, status, observed)));
                }
            }
            report.stale_known.push(row.txid.clone());
            continue;
        }
        if statuses.is_empty() {
            report.faults.push(format!(
                "{}: stale, and no broadcaster answered the status read; not announced",
                row.txid
            ));
            continue;
        }
        // Every broadcaster that answered does not know it: one announce.
        row.follow_up = Some("announced".to_string());
        let beef = match stored_beef(storage, &row.txid).await {
            Ok(Some(beef)) => beef,
            Ok(None) => {
                report.faults.push(format!(
                    "{}: stale and unknown to the broadcasters, with no stored transaction to announce",
                    row.txid
                ));
                continue;
            }
            Err(e) => {
                report
                    .faults
                    .push(format!("{}: the stored BEEF did not read: {e}", row.txid));
                continue;
            }
        };
        let posted = match crate::host_post::post(storage, services, &beef, &row.txid).await {
            Ok(posted) => posted,
            Err(e) => {
                report
                    .faults
                    .push(format!("{}: could not announce: {e}", row.txid));
                continue;
            }
        };
        if let Some(e) = &posted.unrecorded {
            report.faults.push(format!(
                "{}: announced, and its answer was not recorded: {e}",
                row.txid
            ));
        }
        let results = posted.words;
        if let Some((provider, status)) = refusal_hint(&results, &row.txid) {
            let label = status.label();
            let source = format!("{provider}|{label}");
            if !row.hints.iter().any(|h| h.source == source) {
                let hint = Hint::new(source, status, observed);
                row.hear_now(state, params, headers, hint);
            }
            report.stale_refused.push(format!("{}: {label}", row.txid));
            continue;
        }
        match read_post(&results) {
            PostAnswer::Accepted { provider } => {
                let source = format!("{provider}|accepted");
                if !row.hints.iter().any(|h| h.source == source) {
                    row.hints.push(StoredHint::of(&Hint::new(
                        source,
                        HintStatus::Accepted,
                        observed,
                    )));
                }
                report.stale_announced.push(row.txid.clone());
            }
            PostAnswer::NotFinal { said, .. } | PostAnswer::Refused { said } => {
                report.faults.push(format!(
                    "{}: announced once, not taken and no node verdict: {said}",
                    row.txid
                ));
            }
        }
    }
}

/// A broadcaster's refusal of `txid`, when no broadcaster accepted it, as
/// the hint the tracker takes for it, with the broadcaster's name: a double
/// spend (the competitors named), or a refusal of the transaction itself.
/// A broadcaster's refusal is its word, never the node's verdict on the
/// bytes. A service fault, a missing parent (orphan mempool) and "not
/// final" are no refusal.
fn refusal_hint(results: &[PostBeefResult], txid: &str) -> Option<(String, HintStatus)> {
    if results.iter().any(PostBeefResult::is_success) {
        return None;
    }
    let ours = || {
        results.iter().flat_map(|r| {
            r.txid_results
                .iter()
                .filter(|t| t.txid.eq_ignore_ascii_case(txid))
                .map(move |t| (r, t))
        })
    };
    let competitors: Vec<TxId> = ours()
        .filter(|(_, t)| t.double_spend)
        .flat_map(|(_, t)| t.competing_txs.clone().unwrap_or_default())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if let Some((r, _)) = ours().find(|(_, t)| t.double_spend && !competitors.is_empty()) {
        return Some((r.name.clone(), HintStatus::DoubleSpend { competitors }));
    }
    ours()
        .find(|(_, t)| {
            !t.is_success()
                && !t.service_error
                && !t.orphan_mempool
                && !says_not_final(t.data.as_deref().unwrap_or_default())
        })
        .map(|(r, t)| {
            let reason = t.data.clone().unwrap_or_else(|| {
                if t.double_spend {
                    "double spend".to_string()
                } else {
                    t.status.clone()
                }
            });
            (r.name.clone(), HintStatus::Rejected { reason })
        })
}

/// The BEEF of one of the wallet's own transactions, from its stored
/// request (or its transaction row): its input BEEF with the transaction
/// merged as bytes, no path of its own. Once the wallet library's purge has
/// cleared both, from its proof's copy ([`purged_beef`]).
async fn stored_beef(storage: &StorageSqlx, txid: &str) -> Result<Option<Vec<u8>>> {
    let row: Option<(Vec<u8>, Option<Vec<u8>>)> = sqlx::query_as(
        "SELECT raw_tx, input_beef FROM proven_tx_reqs WHERE lower(txid) = ? AND raw_tx IS NOT NULL \
         UNION ALL \
         SELECT raw_tx, input_beef FROM transactions WHERE lower(txid) = ? AND raw_tx IS NOT NULL \
         LIMIT 1",
    )
    .bind(txid.to_ascii_lowercase())
    .bind(txid.to_ascii_lowercase())
    .fetch_optional(storage.pool())
    .await?;
    let Some((raw_tx, input_beef)) = row else {
        return purged_beef(storage.pool(), txid).await;
    };
    let mut beef = match input_beef.filter(|b| !b.is_empty()) {
        Some(bytes) => Beef::from_binary(&bytes)
            .map_err(|e| anyhow::anyhow!("the stored input BEEF does not parse: {e}"))?,
        None => Beef::new(),
    };
    beef.merge_raw_tx(raw_tx, None)?;
    Ok(Some(beef.to_binary()?))
}

/// The BEEF of a transaction only its proof's row still holds: that copy, no
/// path of its own, with each parent the store holds a proof of. `None` where
/// the copy is not the transaction's own.
async fn purged_beef(reader: &sqlx::SqlitePool, txid: &str) -> Result<Option<Vec<u8>>> {
    use crate::{respend::own_transaction, store::refusal_hold::beaten::proven};
    let Some((raw, _)) = proven(reader, &txid.to_ascii_lowercase()).await? else {
        return Ok(None);
    };
    let Some(tx) = own_transaction(&raw, txid) else {
        return Ok(None);
    };
    let mut beef = Beef::new();
    for (source, _) in crate::respend::outpoints(&tx)? {
        let Some((parent, path)) = proven(reader, &source).await? else {
            continue;
        };
        let Ok(path) = MerklePath::from_binary(&path) else {
            continue;
        };
        if beef.find_txid(source.parse()?).is_none() && own_transaction(&parent, &source).is_some()
        {
            let index = beef.merge_bump(path);
            beef.merge_raw_tx(parent, Some(index))?;
        }
    }
    beef.merge_raw_tx(raw, None)?;
    Ok(Some(beef.to_binary()?))
}

/// Proven creators adopted or revived per pass at most (`adopt_proven`).
pub const MAX_ADOPT_PER_PASS: usize = 100;

/// Track the creators the toolbox proved before the tracker held a row for
/// them, and revive dead rows with no path of their own. Its monitor's
/// backstop, `check_for_proofs`, moves a transaction to `completed` with
/// `proven_tx_id` set. Candidates create a coin we hold and have no tracker
/// row, or a `rejected`, `conflicted` or `abandoned` row with no `bump`
/// whose check is due (below), or a marked `unknown` or `built` row with
/// no `bump` (a creator tracked without its path) whose check is due on
/// the same rule. The stored path is replayed as the row's input against
/// the headers of the moment, as the guard's [`read_creators`] replays it: a root that checks gives the row the word
/// `mined` at its height with that path as its evidence; a root that does
/// not meet the header at its height gives a new row with the pending
/// re-ask `proofFailed`, which the next pass runs (the path dropped, a
/// fresh one asked for). A new creator whose stored path does not parse,
/// or does not hold for its txid, is tracked without it: its row holds the
/// word its hints give (`unknown` received, `built` made) and no `bump`,
/// with the dead row's mark below (one ask and its pause), and the tick
/// treats it as any of the wallet's rows; the guard still replays the
/// toolbox's path at every read. No hint makes a proof due for it (the
/// crate's age re-ask is only for `announced` and `seen`), so the mark is
/// what checks it again: when the pause has passed, or its header moved,
/// the toolbox's path is read once more and a path it repaired since (the
/// JSON-to-BUMP repair) adopts the row as `mined`. Such a txid's
/// `/tx/{txid}` serves the row's word (`unknown` or `built`) until then,
/// where with no row it was 404: the row is what keeps it out of the
/// limit. A header the service could not give, or a height above its tip,
/// adopts nothing and tracks nothing: the creator waits its backoff.
///
/// An existing dead row is revived only when the replay ends `mined` with
/// no check fault. A check that fails (a path that does not parse or does
/// not hold, a root that does not meet the header, a replay that ends
/// anything but `mined`) leaves its dead word standing, never revived, and
/// stores the failure once: no `bump`, the crate's re-ask for it
/// (`proofFailed` at the proof's height when the path parsed), and one
/// more ask with its pause (`asks`, `next_ask_at`: the tick's doubling
/// pause, up to 64 times the age threshold). The row is checked again when
/// that pause has passed, which reads any path the toolbox wrote since
/// (it rewrites one on a re-anchor, a repair or a sync), or on a pass whose
/// header moved at or below the toolbox's `proven_txs.height`
/// (`moved_from`), or after a tip of the daemon's feed,
/// which ends every such pause ([`crate::store::end_dead_row_pauses`],
/// #328 (1)). That height is the toolbox's column,
/// not the path's, so a row whose path does not parse (no re-ask, the
/// pause its only stored mark) is also checked again on such a move.
/// Until then the query does not select it, so the limit is never spent
/// on it again: [`MAX_ADOPT_PER_PASS`] bounds work that can move (#292).
/// A failing row is reported once, when marked, and again only on a
/// change of its state: a different fault class, the mark cleared (a new
/// mark again), or the row offered again (the toolbox's path
/// rewritten); never at each end of its pause (#328 (2), the state kept in
/// `tracker_adopt_checks` and dropped when the check passes). A
/// could-not-look fault (`Unavailable`, `Headers`) is no verdict: it marks
/// nothing and stores nothing on the row, and the creator takes the age
/// re-ask's backoff (the age threshold, doubling up to 64 times it, kept
/// in `tracker_adopt_checks`), never the parse fault's pause: it is not
/// selected again until the backoff passes, and a tip or a header move
/// does not end it (#328 (3)). New creators are
/// selected before dead rows. A revived row's verdict remains history:
/// replaying it after the proof leaves `mined` with `Reask::Recheck`. The
/// tick does not load an unchanged mined row, so that re-ask does not fetch
/// on every pass; on a tick whose header moved at or below the row's
/// height the row is loaded and asked once (one header read, one merkle
/// path), as any mined row with a verdict is, and the fresh proof clears
/// the re-ask, so the served re-ask reads `null` until a later replay
/// derives `recheck` again.
/// The toolbox's own rows are never written. The stack's wallet charter,
/// section 1: about a transaction the wallet believes only the tracker's
/// word, and each action hosts one tracker state.
///
/// Load: one selection query per pass, the existing row loader for each
/// revival, and one header read per height not already read this pass,
/// for at most [`MAX_ADOPT_PER_PASS`] creators across both kinds.
async fn adopt_proven<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    snapshot: &mut HeaderSnapshot,
    params: &Params,
    now: Timestamp,
    report: &mut TickReport,
) -> Result<()> {
    // The dead-word list matches `spend_gate::hold_reason`; a row with a
    // path already held is left to the usual replay and chain-event paths.
    let found = sqlx::query(
        "SELECT lower(t.txid) AS txid, MAX(t.is_outgoing) AS made, p.merkle_path, s.word, \
                c.reported, c.asks AS check_asks \
         FROM transactions t \
         JOIN proven_txs p ON p.proven_tx_id = t.proven_tx_id \
         LEFT JOIN tracker_states s ON s.txid = lower(t.txid) \
         LEFT JOIN tracker_adopt_checks c ON c.txid = lower(t.txid) \
         WHERE t.txid IS NOT NULL AND t.status = 'completed' \
           AND (s.txid IS NULL OR (s.bump IS NULL \
                                  AND (s.word IN ('rejected', 'conflicted', 'abandoned') \
                                       OR (s.word IN ('unknown', 'built', 'handed') \
                                           AND s.next_ask_at IS NOT NULL)) \
                                  AND (s.next_ask_at IS NULL OR s.next_ask_at <= ? \
                                       OR p.height >= ?))) \
           AND (c.next_at IS NULL OR c.next_at <= ?) \
           AND EXISTS (SELECT 1 FROM outputs o \
                       WHERE o.transaction_id = t.transaction_id AND o.spent_by IS NULL) \
         GROUP BY lower(t.txid) ORDER BY (s.txid IS NOT NULL), MIN(t.transaction_id) LIMIT ?",
    )
    .bind(i64::try_from(now)?)
    .bind(report.moved_from.map(i64::from))
    .bind(i64::try_from(now)?)
    .bind(MAX_ADOPT_PER_PASS as i64)
    .fetch_all(storage.pool())
    .await?;
    let mut rows = Vec::with_capacity(found.len());
    for r in &found {
        match proven_row(storage, r).await? {
            Some(Ok(row)) => rows.push((row, CheckRecord::of(r))),
            // Held as stored (#612): not checked, not written, named.
            Some(Err(held)) => report.hold(&held),
            None => {}
        }
    }
    let heights: Vec<Height> = rows.iter().flat_map(|(row, _)| row.heights()).collect();
    snapshot.extend(services, heights).await;
    let mut checks = Vec::new();
    for (mut row, record) in rows {
        let (state, fault) = row.replay(params, &*snapshot);
        let parsed = row.bump.is_some();
        let check = record.of_check(&row, fault.as_ref());
        // The query's dead words; a marked `unknown` or `built` row is a
        // creator tracked without its path, checked again as a new one.
        let dead = row
            .stored_word
            .clone()
            .filter(|word| matches!(word.as_str(), "rejected" | "conflicted" | "abandoned"));
        if let Some(fault @ (CheckError::Headers(_) | CheckError::Unavailable(_))) = &fault {
            // Could not look: no verdict on the stored proof, so no mark and
            // nothing stored on the row. The creator takes the age re-ask's
            // backoff, never the parse fault's pause (#328 (3)).
            let line = could_not_look(fault, dead.is_some(), &row);
            check.back_off(report, line, (params.age_threshold, now), &mut checks);
            continue;
        }
        let mined = parsed && fault.is_none() && matches!(state.word(), Word::Mined(_));
        if mined {
            report.adopted_mined.push(row.txid.clone());
            row.asks = 0;
            row.next_ask_at = None;
            store_row(storage, &row, &state, now, (params, &*snapshot)).await?;
            check.settle(&mut checks);
            continue;
        }
        if let Some(word) = dead {
            // The failed check is stored once; its dead word stands.
            check.report(report, proof_stands(&row), &mut checks);
            row.bump = None;
            row.pause(params.age_threshold, now);
            store_word(
                storage,
                Some(&word),
                (&row, &state),
                now,
                (params, &*snapshot),
            )
            .await?;
            continue;
        }
        match fault {
            Some(CheckError::RootMismatch(_)) => {
                tracing::warn!(
                    marker = "tracker_adopted_proof_failed",
                    txid = %row.txid,
                    reask = ?state.reask(),
                    "a proven creator's stored merkle path does not meet the active header; tracked with its re-ask"
                );
                report.adopted_proof_failed.push(row.txid.clone());
                check.settle(&mut checks);
            }
            // Tracked without the path, with the dead row's mark: checked
            // again when its pause passes or its header moves, so a path the
            // toolbox repairs is adopted (#292).
            Some(fault) => {
                row.bump = None;
                row.pause(params.age_threshold, now);
                let line = format!(
                    "{}: the stored proof does not hold: {fault}; tracked without it",
                    row.txid
                );
                check.report(report, line, &mut checks);
            }
            None if !parsed => {
                row.pause(params.age_threshold, now);
                let line = format!(
                    "{}: the stored proof does not parse; tracked without it",
                    row.txid
                );
                check.report(report, line, &mut checks);
            }
            None => {
                report.faults.push(format!(
                    "{}: not adopted: the stored proof gave the word {}",
                    row.txid,
                    word_label(state.word())
                ));
                continue;
            }
        }
        store_row(storage, &row, &state, now, (params, &*snapshot)).await?;
    }
    store_checks(storage, checks).await
}

/// Load a selected dead row intact, or build a newly adopted creator's row,
/// its `bump` the toolbox's stored path, or none when that does not parse;
/// its subject's bytes read for that path ([`TrackedRow::read_subject`]).
/// The query's dead words are the list in `spend_gate::hold_reason`.
async fn proven_row(
    storage: &StorageSqlx,
    found: &sqlx::sqlite::SqliteRow,
) -> Result<Option<std::result::Result<TrackedRow, HeldRow>>> {
    let txid: String = found.get("txid");
    let mut row = if found.get::<Option<String>, _>("word").is_some() {
        match load_stored(storage, &txid).await? {
            Some(Ok(row)) => row,
            Some(Err(held)) => return Ok(Some(Err(held))),
            None => return Ok(None),
        }
    } else {
        TrackedRow {
            built: found.get::<i64, _>("made") != 0,
            ..TrackedRow::new(&txid)
        }
    };
    let path: Option<Vec<u8>> = found.get("merkle_path");
    row.bump = path
        .as_deref()
        .and_then(|bytes| MerklePath::from_binary(bytes).ok())
        .and_then(|path| path.to_hex().ok());
    row.read_subject(storage).await?;
    Ok(Some(Ok(row)))
}

/// What the adoption pass last reported of a creator whose check fails
/// (#328 (2)): the state recorded in `tracker_adopt_checks`, and the
/// digest of the toolbox's stored path this pass reads.
struct CheckRecord {
    reported: Option<String>,
    path: String,
    /// A could-not-look fault's backoff: the asks so far.
    asks: u32,
}

impl CheckRecord {
    fn of(found: &sqlx::sqlite::SqliteRow) -> Self {
        let path: Option<Vec<u8>> = found.get("merkle_path");
        Self {
            reported: found.get("reported"),
            asks: found
                .get::<Option<i64>, _>("check_asks")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
            path: path.map_or_else(
                || "none".to_string(),
                |bytes| hex::encode(&bsv_sdk::primitives::sha256(&bytes)[..8]),
            ),
        }
    }

    /// This pass's check of `row`, before its mark is written.
    fn of_check(self, row: &TrackedRow, fault: Option<&CheckError>) -> Check {
        let class = match fault {
            None if row.bump.is_none() => "parse",
            None => "word",
            Some(CheckError::InvalidProof(_)) => "invalid",
            Some(CheckError::TxidMismatch) => "txid",
            Some(CheckError::RootMismatch(_)) => "root",
            Some(CheckError::Unavailable(_)) => "unavailable",
            Some(CheckError::Headers(_)) => "headers",
            Some(
                CheckError::AmbiguousLength
                | CheckError::LengthMismatch { .. }
                | CheckError::Unmeasured,
            ) => "length",
            Some(_) => "fault",
        };
        Check {
            txid: row.txid.clone(),
            state: format!("{class} {}", self.path),
            // The row held the dead row's mark, or the creator a
            // could-not-look backoff, before this check.
            marked: (row.stored_word.is_some() && row.next_ask_at.is_some()) || self.asks > 0,
            reported: self.reported,
            asks: self.asks,
        }
    }
}

/// One failing check's report: its line on a new mark (the row held no
/// mark before this check), or when its state changed since the last
/// report (the fault's class, or the stored path: the row offered again).
/// Never again at each pause's end with the same fault (#328 (2)).
struct Check {
    txid: TxId,
    state: String,
    marked: bool,
    reported: Option<String>,
    asks: u32,
}

impl Check {
    /// A fault that marks the row: reported as above, any backoff ended.
    fn report(&self, report: &mut TickReport, line: String, writes: &mut Vec<CheckWrite>) {
        if self.say(report, Some(line)) || self.asks > 0 {
            writes.push((self.txid.clone(), Some((self.state.clone(), 0, None))));
        }
    }

    /// A could-not-look fault (#328 (3)): reported as above, and the
    /// creator not selected again until the age re-ask's backoff passes
    /// (the age threshold, doubling up to 64 times it).
    fn back_off(
        &self,
        report: &mut TickReport,
        line: Option<String>,
        (age_threshold, now): (Timestamp, Timestamp),
        writes: &mut Vec<CheckWrite>,
    ) {
        self.say(report, line);
        let next_at = now.saturating_add(backoff(age_threshold, self.asks));
        let backoff = (
            self.state.clone(),
            self.asks.saturating_add(1),
            Some(next_at),
        );
        writes.push((self.txid.clone(), Some(backoff)));
    }

    /// Push `line` unless the same state was reported and still stands;
    /// whether the state changed.
    fn say(&self, report: &mut TickReport, line: Option<String>) -> bool {
        let same = self.reported.as_deref() == Some(self.state.as_str());
        if let Some(line) = line.filter(|_| !(same && self.marked)) {
            report.faults.push(line);
        }
        !same
    }

    /// The check no longer fails: its record goes.
    fn settle(&self, writes: &mut Vec<CheckWrite>) {
        if self.reported.is_some() {
            writes.push((self.txid.clone(), None));
        }
    }
}

/// A creator's record to write after the pass's checks: the state reported
/// with its backoff (`asks`, `next_at`), or none when the record goes.
type CheckWrite = (TxId, Option<(String, u32, Option<Timestamp>)>);

/// Write the pass's check records (`tracker_adopt_checks`) in one write.
async fn store_checks(storage: &StorageSqlx, records: Vec<CheckWrite>) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let mut writer = storage.write_tx().await?;
    for (txid, write) in records {
        match write {
            Some((state, asks, next_at)) => {
                let next_at = next_at.map(i64::try_from).transpose()?;
                crate::store::set_adopt_check(&mut writer, &txid, &state, asks, next_at).await?;
            }
            None => crate::store::drop_adopt_check(&mut writer, &txid).await?,
        }
    }
    writer.commit().await?;
    Ok(())
}

/// The line of a check that could not look (`Unavailable`, `Headers`):
/// none for a dead row the header service did not answer, the dead word
/// standing for one with no header at its height, "not adopted" for a new
/// creator.
fn could_not_look(fault: &CheckError, dead: bool, row: &TrackedRow) -> Option<String> {
    match (fault, dead) {
        (CheckError::Headers(_), true) => None,
        (_, true) => Some(proof_stands(row)),
        (_, false) => Some(format!("{}: not adopted: {fault}", row.txid)),
    }
}

/// A failed proof cannot replace the stored dead word.
fn proof_stands(row: &TrackedRow) -> String {
    format!(
        "{}: the stored proof does not check; its {} stands",
        row.txid,
        row.stored_word.as_deref().unwrap_or("unknown")
    )
}

/// The tally of the tries the passes have made at one owed record, as
/// `tracker_meta` keeps it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordTries {
    /// Tries made.
    tries: u32,
    /// No try before this time.
    next_at: Timestamp,
}

impl RecordTries {
    fn read(stored: Option<&str>) -> Self {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }

    /// One more try, and the pause before the next: the re-ask's, doubling.
    fn tried(self, age_threshold: Timestamp, now: Timestamp) -> Self {
        Self {
            tries: self.tries.saturating_add(1),
            next_at: now.saturating_add(backoff(age_threshold, self.tries)),
        }
    }
}

/// The words a row holds when the network refused its transaction: no
/// record is made for one, and no coin of it is the wallet's.
const DEAD_WORDS: [&str; 3] = ["rejected", "conflicted", "abandoned"];

/// The step of the pass for the records the wallet owes itself (see the
/// module docs): each row that keeps `on_accept` and whose word is `mined`
/// is handed to the caller that holds the wallet (`report.on_accept`),
/// its BEEF rebuilt from the transaction's bytes and the row's own checked
/// path ([`proven_record`]); a try is counted when it is handed over, and
/// [`record_made`] ends the count. A record whose transaction is not mined
/// yet is named in `report.owed` with the row's word, unless an announce
/// is still pending for it (the announce step's, which names it itself).
///
/// The row's stored word selects, and nothing is credited on it: the door
/// checks the path against the header service before it writes anything.
///
/// Load: one read per pass; for a record that is due, one write.
async fn owed_records<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    age_threshold: Timestamp,
    now: Timestamp,
    report: &mut TickReport,
) -> Result<()> {
    let mut tracker_present: Option<bool> = None;
    for (txid, word, bump, args, announce_pending, tally) in
        crate::store::owed_records(storage.pool()).await?
    {
        // Accepted on this pass's re-announce: tried now, as it stands.
        if report.on_accept.iter().any(|(held, _)| *held == txid) {
            continue;
        }
        let (Some(bump), "mined") = (bump, word.as_str()) else {
            if DEAD_WORDS.contains(&word.as_str()) {
                report.owed.push(format!(
                    "{txid}: its record in the wallet is not made: the transaction is {word}, and no coin of it is the wallet's"
                ));
            } else if !announce_pending {
                report.owed.push(format!(
                    "{txid}: its record in the wallet is kept and made once it is mined (its word is {word})"
                ));
            }
            continue;
        };
        let tally = RecordTries::read(tally.as_deref());
        if tally.tries >= MAX_ASKS_PER_TX {
            report.owed.push(format!(
                "{txid}: not recorded in the wallet after {MAX_ASKS_PER_TX} tries; `bsv-wallet receive {txid}` records it by hand, one output at a time (`--vout`)"
            ));
            continue;
        }
        if tally.next_at > now {
            continue;
        }
        if tracker_present.is_none() {
            tracker_present = Some(services.get_chain_tracker().await.is_ok());
        }
        if tracker_present != Some(true) {
            report
                .faults
                .push(format!("{txid}: {RECORD_HELD_WITHOUT_A_TRACKER}"));
            continue;
        }
        // A try is counted whether or not the record reads, so a record
        // that never will is named a bounded number of times.
        let tally = serde_json::to_string(&tally.tried(age_threshold, now))?;
        let mut tx = storage.write_tx().await?;
        crate::store::set_owed_tries(&mut tx, &txid, &tally).await?;
        tx.commit().await?;
        match proven_record(&args, &txid, &bump) {
            Ok(args) => report.on_accept.push((txid, args)),
            Err(e) => report.faults.push(format!(
                "{txid}: the record the wallet is owed does not read: {e}"
            )),
        }
    }
    Ok(())
}

/// The stored record of `txid` with its BEEF rebuilt for a mined
/// transaction: the transaction's own bytes, taken from the BEEF the
/// record was stored with, under the row's checked merkle path. A proven
/// transaction needs no parent, so the door can check this one whatever
/// the stored BEEF carried of its ancestry (#638).
fn proven_record(stored: &str, txid: &str, bump: &str) -> Result<String> {
    let id = Txid::from_hex(txid)?;
    let mut args = stored_follow_up::read(stored)?;
    let held = Beef::from_binary(&args.tx)
        .map_err(|e| anyhow::anyhow!("the stored BEEF does not parse: {e}"))?;
    let raw = held
        .find_txid(id)
        .and_then(|held| {
            held.raw_tx()
                .map(<[u8]>::to_vec)
                .or_else(|| held.tx().map(bsv_sdk::transaction::Transaction::to_binary))
        })
        .ok_or_else(|| anyhow::anyhow!("the stored BEEF does not carry the transaction's bytes"))?;
    let path = MerklePath::from_hex(bump)
        .map_err(|e| anyhow::anyhow!("the stored merkle path does not parse: {e}"))?;
    let mut beef = Beef::new();
    let index = beef.merge_bump(path);
    beef.merge_raw_tx(raw, Some(index))?;
    args.tx = beef.to_binary_atomic(id)?;
    Ok(serde_json::to_string(&args)?)
}

/// The wallet has made the record it owed itself for `txid`: the record
/// leaves the row, and not before (#620).
///
/// # Errors
///
/// The store's fault when the row could not be written.
pub async fn record_made(storage: &StorageSqlx, txid: &str) -> Result<()> {
    let mut tx = storage.write_tx().await?;
    crate::store::drop_owed_record(&mut tx, &txid.to_ascii_lowercase()).await?;
    tx.commit().await?;
    Ok(())
}

/// Hand one stored record to the wallet's door: whether it is made for good
/// (its row may go), and what to say. A record the door holds is on the
/// store and not in the balance, so its row stays until the pass that sees
/// the transaction mined hands it over once more.
async fn make_record<W: WalletInterface>(
    storage: &StorageSqlx,
    wallet: &W,
    txid: &str,
    stored: &str,
) -> std::result::Result<Option<String>, String> {
    const KEPT: &str = "its record is kept, and a pass makes it once it is mined";
    let args = stored_follow_up::read(stored)
        .map_err(|e| format!("{txid}: not recorded in the wallet (stored arguments: {e})"))?;
    // Not screened (proof_length::screen_beef): a bundle this wallet built after its own post.
    match take_in(wallet, storage, args, "bsv-wallet-cli").await {
        Ok(TakenIn::Accepted) => Ok(None),
        Ok(TakenIn::Held(_)) => Ok(Some(format!("{txid}: recorded in the wallet; {HELD}"))),
        Ok(TakenIn::Declined) => Err(format!(
            "{txid}: the wallet did not accept its own transaction; {KEPT}"
        )),
        Err(e) => Err(format!(
            "{txid}: not recorded in the wallet ({e}); {KEPT}, or `bsv-wallet receive {txid}` records it by hand then"
        )),
    }
}

/// Record in the wallet what a pass owes it (E4): the wallet's storage is
/// the verdict for its own actions, so a claim the wallet made is
/// internalized from the BEEF it already holds, and nothing scans the
/// chain for it. A record the door takes leaves its row ([`record_made`]);
/// one it declines stays there, and the pass hands it over again once the
/// transaction is mined ([`owed_records`]). Each outcome is added to
/// `report.stored`.
pub async fn record_accepted<W: WalletInterface>(
    storage: &StorageSqlx,
    wallet: &W,
    report: &mut TickReport,
) {
    for (txid, args) in std::mem::take(&mut report.on_accept) {
        let line = match make_record(storage, wallet, &txid, &args).await {
            Ok(Some(held)) => held,
            Ok(None) => {
                // A row that could not be written keeps the record; the
                // pass that hands it over again changes nothing.
                if let Err(e) = record_made(storage, &txid).await {
                    tracing::warn!(marker = "owed_record_not_cleared", %txid, error = %e);
                }
                format!("{txid}: recorded in the wallet")
            }
            Err(line) => {
                tracing::warn!(marker = "own_transaction_not_recorded", "{line}");
                line
            }
        };
        report.stored.push(line);
    }
}

mod stored_follow_up;

#[cfg(test)]
mod held_raws_tests;

/// Every copy of `txid`'s bytes the tracker's own row keeps, in the order
/// [`proof_length::read_subject`] reads them after the store's transaction
/// rows: the entry for `txid` in the BEEF of the record the wallet owes
/// itself (`on_accept`: a `gift-claim` whose deposit was not mined keeps
/// its bytes there alone, #638), then in the BEEF it re-announces. A place
/// that does not read gives nothing; the caller takes only bytes that hash
/// to `txid`.
///
/// # Errors
///
/// Propagates a failed read of the store.
pub(crate) async fn held_raws(storage: &StorageSqlx, txid: &str) -> Result<Vec<Vec<u8>>> {
    let Some((record, reannounce)) =
        crate::store::subject::tracker_held(storage.pool(), txid).await?
    else {
        return Ok(Vec::new());
    };
    let record_beef = record
        .as_deref()
        .and_then(|text| stored_follow_up::read(text).ok())
        .map(|args| args.tx);
    Ok([record_beef, reannounce]
        .into_iter()
        .flatten()
        .filter_map(|bytes| {
            let beef = Beef::from_binary(&bytes).ok()?;
            let entry = beef.find_txid(Txid::from_hex(txid).ok()?)?;
            entry
                .raw_tx()
                .map(<[u8]>::to_vec)
                .or_else(|| entry.tx().map(bsv_sdk::transaction::Transaction::to_binary))
        })
        .collect())
}

// ---------------------------------------------------------------------------
// The spend guard
// ---------------------------------------------------------------------------

/// The wallet spend guard on one replayed state. A word marked suspect is
/// refused as it stands and nothing is fed: the guard reads the mark and
/// never clears it (bsv-wallet-cli #164; the keeper's reading there of
/// 2026-10-24; bsv-stack-lean `docs/charters/wallet.md` lines 75 and 102,
/// `docs/charters/tracker.md` lines 86-87, 115, 121 and 132;
/// `lean/Wallet.lean` `offerableUnder`, which reads `!a.tracker.suspect`
/// and writes nothing). A fork or a split at or below the word's height
/// marks it with `Reask::Fork` (bsv-tracker 0.8.0 `src/state.rs`, as
/// in 0.7.0, `on_chain`), and while the fork is in progress our header at the height
/// still carries the root on both branches, so the crate's `recheck`
/// (`src/state.rs` 424-450), which clears the mark whenever the root holds,
/// proves nothing at the door; and `SpendAttempt` would write `Reask::Spend`
/// over the fork's re-ask (`on_host`, 348). The mark clears only by the
/// tracker's own steps: a tip's or a resolved split's recheck through
/// [`deliver_chain_event`], a reorg's recheck, or a new proof.
///
/// No `Recheck` is fed to a suspect word under any re-ask. A row is
/// replayed from its inputs, never restored from compact bytes, so the
/// crate's restore rule (`State::from_compact`, a restored `mined` suspect
/// with `Reask::Recheck` until rechecked) never reaches the guard: the
/// stored proof is checked again against this snapshot, and every mark the
/// replayed state carries was set by a stored chain event replayed against
/// this snapshot's new branch. The one suspect word under `Reask::Recheck`
/// a replay gives is a reorg's open recheck (the header service still
/// answers, at the word's height, the header the reorg deactivated, which
/// the new branch reads as no answer); a recheck here, against the plain
/// snapshot, would read that deactivated header, find the root, and clear
/// a mark the reorg's own recheck had just held.
///
/// A word that is not `mined` is refused with nothing fed: `SpendAttempt`
/// would write `Reask::Spend` over the re-ask that is pending, and the pass
/// would never see it (#847). A `mined` one with a re-ask pending is
/// rechecked first.
///
/// A `mined` word not suspect runs the crate's guard: `SpendAttempt`,
/// then the scheduled `Recheck` (the stack's `Tracker.spend_guard`), and an
/// unavailable header is an error that prevents the spend. Its proof was
/// checked against the same headers in the replay, so the recheck moves no
/// word; it executes the `Reask::Spend` just scheduled, and the row stored
/// back is byte for byte what it was.
fn guard_state<H: Headers>(
    state: &mut State,
    params: &Params,
    headers: &H,
) -> std::result::Result<bool, CheckError> {
    if state.suspect() {
        return Ok(false);
    }
    if !matches!(state.word(), Word::Mined(_)) {
        return Ok(false);
    }
    if state.reask().is_some() {
        state.step(params, headers, Input::Evidence(Evidence::Recheck))?;
    }
    state.step(params, headers, Input::Host(HostAction::SpendAttempt))?;
    state.step(params, headers, Input::Evidence(Evidence::Recheck))?;
    Ok(matches!(state.word(), Word::Mined(_)) && !state.suspect())
}

/// Run the spend guard for a coin of the tracked transaction `txid`, as
/// the host: the row is loaded (its stored path checked against a fresh
/// header), the guard runs on it ([`guard_state`]), and the row is stored
/// again. A suspect row is stored with its mark's re-ask (`fork@h` for a
/// fork or a split) and its `chain` column as loaded, which replays the
/// mark on the next load. `Ok(true)` only for a checked, non-suspect `mined`; `Err` when the
/// header service could not answer. A transaction the host does not track
/// is not mined.
pub async fn spend_guard<V: WalletServices + ?Sized, C: Clock>(
    storage: &StorageSqlx,
    services: &V,
    clock: &C,
    opts: &TickOptions,
    txid: &str,
) -> Result<std::result::Result<bool, CheckError>> {
    ensure_tables(storage).await?;
    let Some(row) = load_row(storage, txid).await? else {
        return Ok(Ok(false));
    };
    let params = opts.params();
    let snapshot = HeaderSnapshot::take(services, row.heights()).await;
    let (mut state, fault) = row.replay(&params, &snapshot);
    match fault {
        // Could not look (no tip, no header at the height, a path that
        // does not parse): an error, no spend, and the row is left as it
        // was. "Could not look" changes no word.
        Some(fault) if !matches!(fault, CheckError::RootMismatch(_)) => return Ok(Err(fault)),
        _ => {}
    }
    let split = under_split(state.word(), open_split_floor(storage).await?);
    let verdict = guard_state(&mut state, &params, &snapshot).and_then(|offered| {
        Ok(offered && !split && deep_enough(&state, &snapshot, opts.spend_depth)?)
    });
    store_row(storage, &row, &state, clock.now(), (&params, &snapshot)).await?;
    Ok(verdict)
}

/// The guard's reading of one coin's creator, for the coin gate
/// ([`crate::spend_gate`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatorReading {
    /// The tracker's word after the guard, as its label. On a check fault,
    /// the known stored word, or the replay's label if none is held.
    pub word: &'static str,
    /// How deep the creator's block is under the tip (the tip is 1); 0 for
    /// a word with no block.
    pub depth: u64,
    /// A fork in progress, or a split not yet resolved, at or below its
    /// height marks it suspect.
    pub suspect: bool,
    /// The guard's door with the mark set aside: a checked `mined` word
    /// whose block is deep enough under the spend depth (floor 1), suspect
    /// or not. False for every other word, whose door is the rule's, read
    /// by [`crate::spend_gate::hold_reason`] from the origin and the
    /// options. The stack's `Wallet.doorSpendable` reads no mark
    /// (`offerableUnder` checks `!a.tracker.suspect` apart from the door);
    /// the gate's answer is [`CreatorReading::offered`].
    pub door: bool,
    /// Could not look (no tip, no header at the height, a stored path that
    /// does not parse): the fault. Nothing is offered on it. For the
    /// header service's own fault (`CheckError::Headers`) this is the
    /// service's error in its own words, not the variant's name.
    pub fault: Option<String>,
    /// The fault is the header service's: its tip or a header the pass
    /// needed could not be read (a transport fault, an outage), so a later
    /// read may answer where this one did not. Never set for a snapshot that
    /// simply holds no header at the height (`Unavailable`), a path that
    /// does not parse, or a root that does not match (bsv-wallet-cli #59).
    pub headers_fault: bool,
}

impl CreatorReading {
    /// The gate's answer: the door with the mark read. `mined`, checked
    /// against the headers of the moment, not suspect (no fork or open
    /// split at or below its height, no open recheck), at the spend depth
    /// (floor 1): the guard offers it with no rule. A reading with a fault
    /// has its door closed, so it is never offered.
    #[must_use]
    pub fn offered(&self) -> bool {
        self.door && !self.suspect
    }
}

/// A check fault as a reading carries it: the header service's own error for
/// a `Headers` fault (the toolbox's words, e.g. "Service error:
/// get_chain_tip_header: no header service answered (...)"), the variant
/// otherwise.
fn fault_text(fault: &CheckError) -> String {
    match fault {
        CheckError::Headers(e) => e.to_string(),
        other => other.to_string(),
    }
}

/// Run the spend guard over many creators against one read of the headers:
/// the tip, then the header at each height a stored path names, the ones this
/// process remembers and that still stand not asked for again
/// ([`header_memory`]) and the rest asked for together. Each
/// creator replays its tracked row when the tracker holds one, filling a
/// missing path from the toolbox's stored merkle path (`proven_txs`, given
/// here as its bytes). With no row the path is replayed as a new row's
/// input: a stored proof is checked again against the
/// headers of the moment, never trusted by age. A creator with neither
/// reads `unknown`. Nothing is written: the tracker's rows are not stored
/// back and no row is adopted.
pub async fn read_creators<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    creators: &[(String, Option<Vec<u8>>)],
) -> Result<HashMap<String, CreatorReading>> {
    ensure_tables(storage).await?;
    let params = opts.params();
    let mut rows = Vec::with_capacity(creators.len());
    let mut readings = HashMap::with_capacity(creators.len());
    for (txid, stored_path) in creators {
        let mut row = match load_stored(storage, txid).await? {
            Some(Ok(row)) => row,
            // A row whose stored hints do not read is held as stored
            // (#612): no replay, nothing offered on it, the hold as its
            // fault, the word the row last stored.
            Some(Err(held)) => {
                held.warn();
                let word = known_word(held.stored_word.as_deref()).unwrap_or("unknown");
                readings.insert(
                    held.txid.clone(),
                    CreatorReading {
                        word,
                        depth: 0,
                        suspect: false,
                        door: false,
                        fault: Some(format!("{HINTS_UNREADABLE}: {}", held.fault)),
                        headers_fault: false,
                    },
                );
                continue;
            }
            None => TrackedRow {
                built: false,
                ..TrackedRow::new(txid)
            },
        };
        if row.bump.is_none() {
            row.bump = stored_path
                .as_deref()
                .and_then(|bytes| MerklePath::from_binary(bytes).ok())
                .and_then(|path| path.to_hex().ok());
        }
        row.read_subject(storage).await?;
        rows.push(row);
    }
    let heights = rows.iter().flat_map(TrackedRow::heights).collect();
    // A row that keeps a chain event doubts its block: asked, never recalled.
    let doubted = rows
        .iter()
        .filter(|row| !row.chain.is_empty())
        .flat_map(TrackedRow::heights)
        .collect();
    let read = opts.headers.read(services, heights, &doubted).await;
    let split_floor = open_split_floor(storage).await?;
    let snapshot = read.judged(services, split_floor).await;
    for row in rows {
        let (mut state, fault) = row.replay(&params, &snapshot);
        let fault = match fault {
            Some(fault) if !matches!(fault, CheckError::RootMismatch(_)) => Some(fault),
            _ => None,
        };
        // The door: a `mined` word deep enough, the mark set aside. A tip
        // the depth could not read is the guard's fault for a word it
        // offers, as before; for a suspect word, which the guard refuses
        // before the depth, it closes the door and is no fault.
        let verdict = match fault {
            Some(_) => Ok(false),
            None => guard_state(&mut state, &params, &snapshot).and_then(|offered| {
                if !matches!(state.word(), Word::Mined(_)) {
                    return Ok(false);
                }
                match deep_enough(&state, &snapshot, opts.spend_depth) {
                    Err(e) if offered => Err(e),
                    deep => Ok(deep.unwrap_or(false)),
                }
            }),
        };
        let depth = match (state.word().height(), snapshot.tip()) {
            (Some(height), Some((tip, _))) => {
                (u64::from(tip) + 1).saturating_sub(u64::from(height))
            }
            _ => 0,
        };
        let (door, fault) = match verdict {
            Ok(door) => (door, fault),
            Err(e) => (false, fault.or(Some(e))),
        };
        // A creator whose bytes this host does not hold is the store's
        // fault, not the header service's: no re-read cures it, and the
        // gate holds its coin under the store's words (`hold_reason`).
        let unread = matches!(row.subject, Some(Err(SubjectRefusal::NotRead)));
        let headers_fault = !unread && matches!(fault, Some(CheckError::Headers(_)));
        let split = under_split(state.word(), split_floor);
        // A failed check cannot replace the last stored word with the
        // replay's starting tier. Unknown stored strings use that tier.
        let word = known_word(fault.as_ref().and(row.stored_word.as_deref()))
            .unwrap_or_else(|| word_label(state.word()));
        readings.insert(
            row.txid.clone(),
            CreatorReading {
                word,
                depth,
                suspect: state.suspect() || split,
                door,
                fault: fault.as_ref().map(fault_text),
                headers_fault,
            },
        );
    }
    Ok(readings)
}

/// Is the block holding a `mined` word's transaction at least
/// `spend_depth` deep under `headers`' tip (the tip is depth 1; the stack's
/// `Tracker.depth hd h = hd.tip + 1 - h`)? The depth reads as 1 at least
/// (R3's floor). An unreadable tip is an error, as for the guard.
fn deep_enough<H: Headers>(
    state: &State,
    headers: &H,
    spend_depth: Height,
) -> std::result::Result<bool, CheckError> {
    let Some(height) = state.word().height() else {
        return Ok(false);
    };
    let tip = headers.tip_height().map_err(CheckError::Headers)?;
    let depth = (u64::from(tip) + 1).saturating_sub(u64::from(height));
    Ok(depth >= u64::from(spend_depth.max(DEFAULT_SPEND_DEPTH)))
}

// ---------------------------------------------------------------------------
// Chain events from the header service's feed
// ---------------------------------------------------------------------------

/// The key shape is the crate's `valid_split_key`: `split:` and 64 ASCII
/// hex digits. This is an identifier shape, not an error classification.
/// A stored key without that prefix is read as it is and holds the floor as
/// beta did; the crate refuses malformed keys before delivery.
fn lowercase_split_key(key: &mut str) {
    if key.get(.."split:".len()) == Some("split:") {
        if let Some(hash) = key.get_mut("split:".len()..) {
            hash.make_ascii_lowercase();
        }
    }
}

/// The splits the feed has delivered and not yet seen resolved: each
/// split's key and its `forkHeight` (`tracker_meta`, key `open_splits`),
/// written in the delivery's transaction.
async fn read_open_splits<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    executor: E,
) -> Result<BTreeMap<String, Height>> {
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = 'open_splits'")
            .fetch_optional(executor)
            .await?;
    let stored: BTreeMap<String, Height> = match value {
        Some(v) => serde_json::from_str(&v)?,
        None => BTreeMap::new(),
    };
    // A stored record can predate delivery's key normalization. Case variants
    // collapse to one entry, keeping the lower height: the floor is the lowest
    // open split, so retaining every affected coin's hold is the only safe read.
    let mut open = BTreeMap::new();
    for (mut key, height) in stored {
        lowercase_split_key(&mut key);
        open.entry(key)
            .and_modify(|h: &mut Height| *h = (*h).min(height))
            .or_insert(height);
    }
    Ok(open)
}

/// The lowest `forkHeight` of the splits still open, if any. The guard
/// holds every coin whose creator is mined at or above it until its
/// `splitResolved`: the header service answers one branch, and which
/// branch stands is open (depth is the host's; the ruling of 2026-10-16,
/// the scenario `tracker-split-observation-writes-no-word.md` column 4).
pub async fn open_split_floor(storage: &StorageSqlx) -> Result<Option<Height>> {
    ensure_tables(storage).await?;
    Ok(read_open_splits(storage.pool()).await?.into_values().min())
}

/// Is a `mined` word at `height` above an open split?
fn under_split(word: &Word, floor: Option<Height>) -> bool {
    matches!((word, floor), (Word::Mined(m), Some(floor)) if floor <= m.height())
}

/// The feed's stored cursor: the last envelope delivered, `0` at birth.
/// One row of `tracker_meta`, beside the tracker's rows.
pub async fn feed_cursor(storage: &StorageSqlx) -> Result<u64> {
    ensure_tables(storage).await?;
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = 'feed_cursor'")
            .fetch_optional(storage.pool())
            .await?;
    Ok(match value {
        Some(v) => v
            .parse()
            .map_err(|e| anyhow::anyhow!("the stored feed cursor {v:?}: {e}"))?,
        None => 0,
    })
}

/// The frozen record: an outpoint the feed's `frozen` event named, with
/// the envelope's cursor and when it was delivered. The spend gate reads it
/// and never offers such a coin (R6: nothing here clears a row).
async fn ensure_frozen(storage: &StorageSqlx) -> Result<()> {
    if crate::store::has_column(storage.pool(), "frozen_outpoints", "frozen_at").await? {
        return Ok(());
    }
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS frozen_outpoints (\
            txid TEXT NOT NULL, \
            vout INTEGER NOT NULL, \
            cursor INTEGER NOT NULL, \
            frozen_at INTEGER NOT NULL, \
            PRIMARY KEY (txid, vout))",
    )
    .write_on(storage)
    .await?;
    Ok(())
}

/// Every frozen outpoint that is an output of the user `user_id`:
/// (lowercase txid, vout). The record is the host's, one row per outpoint
/// whoever holds it; the gate reads only its user's coins (#221), so the
/// outpoint is joined to that user's outputs through their transaction's
/// txid, as the gate's own coin read names them (`UserCoins`). For the
/// user's own coins the answer is the whole record's; another user's
/// frozen coin is absent from it. [`frozen_count`] stays the whole record.
/// The record is read first and each outpoint's transaction found by its
/// txid's index, in either case: an empty record reads no output (#757).
pub async fn frozen_outpoints(
    storage: &StorageSqlx,
    user_id: i64,
) -> Result<std::collections::HashSet<(String, i64)>> {
    ensure_frozen(storage).await?;
    let rows = sqlx::query(
        "SELECT f.txid, f.vout FROM frozen_outpoints f \
         CROSS JOIN transactions t ON t.txid IN (f.txid, upper(f.txid)) \
         CROSS JOIN outputs o ON o.transaction_id = t.transaction_id \
           AND o.vout = f.vout AND o.user_id = ?",
    )
    .bind(user_id)
    .fetch_all(storage.pool())
    .await?;
    Ok(rows
        .iter()
        .map(|r| (r.get::<String, _>("txid"), r.get::<i64, _>("vout")))
        .collect())
}

/// How many outpoints the frozen record holds, every user's (the
/// inspector's count).
pub async fn frozen_count(storage: &StorageSqlx) -> Result<u64> {
    ensure_frozen(storage).await?;
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM frozen_outpoints")
        .fetch_one(storage.pool())
        .await?;
    Ok(n.max(0) as u64)
}

/// What one delivered envelope did to one tracked transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainMove {
    /// The transaction the event named, by index.
    pub txid: String,
    /// The tracker's word after the event.
    pub word: String,
    /// Its pending re-ask, if any.
    pub reask: Option<String>,
    /// Marked by a fork or a split, awaiting a recheck.
    pub suspect: bool,
    /// The tracker's fault for this transaction, reported, if any.
    pub fault: Option<String>,
}

/// One delivered envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainDelivery {
    /// The envelope's cursor, now stored.
    pub cursor: u64,
    /// The event's kind.
    pub kind: &'static str,
    /// The transactions it named.
    pub moved: Vec<ChainMove>,
}

/// The event's wire kind.
pub fn event_kind(event: &ChainEvent) -> &'static str {
    match event {
        ChainEvent::Tip { .. } => "tip",
        ChainEvent::Fork { .. } => "fork",
        ChainEvent::Reorg { .. } => "reorg",
        ChainEvent::Invalidated { .. } => "invalidated",
        ChainEvent::Frozen { .. } => "frozen",
        ChainEvent::TipAge { .. } => "tipAge",
        ChainEvent::Split { .. } => "split",
        ChainEvent::SplitResolved { .. } => "splitResolved",
    }
}

/// Lowercase the hash, root and txid fields to match the host's stored values.
/// `Tip` has its hash and header; `Fork` its competing headers; `Reorg` its
/// deactivated headers and new tip; `TipAge` its tip header. Every header has
/// a hash, merkle root and previous hash. `Invalidated` has its block hash,
/// `Frozen` its outpoint txid, and `Split` its tips' hashes. The bsv-tracker
/// 0.8.0 contract defines each split key as `split:<64 hex digits>`: the common
/// ancestor's display-order hash accepts either case. Both `Split` and
/// `SplitResolved` lowercase that hash; the `split:` prefix stays as defined.
/// Other key shapes are refused by the decoder before delivery. Chain work and
/// rung names stay as sent.
fn lowercase_chain_event(mut event: ChainEvent) -> ChainEvent {
    let lowercase_header = |header: &mut bsv_tracker::EventHeader| {
        header.hash.make_ascii_lowercase();
        header.merkle_root.make_ascii_lowercase();
        header.previous_hash.make_ascii_lowercase();
    };
    match &mut event {
        ChainEvent::Tip { hash, header, .. } => {
            hash.make_ascii_lowercase();
            lowercase_header(header);
        }
        ChainEvent::Fork { competing_tips, .. } => {
            for header in competing_tips {
                lowercase_header(header);
            }
        }
        ChainEvent::Reorg {
            deactivated_headers,
            new_tip,
            ..
        } => {
            for header in deactivated_headers {
                lowercase_header(header);
            }
            lowercase_header(new_tip);
        }
        ChainEvent::Invalidated { block_hash } => block_hash.make_ascii_lowercase(),
        ChainEvent::Frozen { outpoint } => outpoint.txid.make_ascii_lowercase(),
        ChainEvent::TipAge { tip, .. } => lowercase_header(tip),
        ChainEvent::Split { key, tips, .. } => {
            lowercase_split_key(key);
            for tip in tips {
                tip.hash.make_ascii_lowercase();
            }
        }
        ChainEvent::SplitResolved { key, .. } => lowercase_split_key(key),
    }
    event
}

/// Every header a reorg or invalidation deactivated, by height, in the
/// order the events and their headers came: two deactivated hashes at one
/// height are both kept, never one in place of the other.
type Deactivated = BTreeMap<Height, Vec<Header>>;

/// The deactivated sets merged in order: a header joins its height's list
/// unless the list holds it already.
fn merged(sets: impl IntoIterator<Item = Deactivated>) -> Deactivated {
    let mut all = Deactivated::new();
    for (height, header) in sets
        .into_iter()
        .flatten()
        .flat_map(|(height, headers)| headers.into_iter().map(move |h| (height, h)))
    {
        let at = all.entry(height).or_default();
        if !at.contains(&header) {
            at.push(header);
        }
    }
    all
}

/// The headers an event deactivated, by height, lowercase: a reorg's
/// supplied headers, or an invalidation's matched hash with the named
/// row's height and root from its stored proof (`bump`). The same inputs
/// reconstruct the old header when the stored invalidation is replayed.
fn deactivated_of(event: &ChainEvent, row: Option<&TrackedRow>) -> Deactivated {
    if let ChainEvent::Invalidated { block_hash } = event {
        return row
            .and_then(TrackedRow::proof)
            .and_then(Result::ok)
            .and_then(|proof| {
                proof.root().ok().map(|merkle_root| {
                    Deactivated::from([(
                        proof.height(),
                        vec![Header {
                            hash: block_hash.clone(),
                            merkle_root,
                        }],
                    )])
                })
            })
            .unwrap_or_default();
    }
    let ChainEvent::Reorg {
        deactivated_headers,
        ..
    } = event
    else {
        return Deactivated::new();
    };
    merged(deactivated_headers.iter().map(|h| {
        Deactivated::from([(
            h.height,
            vec![Header {
                hash: h.hash.clone(),
                merkle_root: h.merkle_root.clone(),
            }],
        )])
    }))
}

/// What one delivery deactivates: the event's own headers (an invalidation's
/// for each named row, from its stored proof), and every header the named
/// rows keep with the event's joined after them, the set the new branch reads.
fn delivery_deactivated(event: &ChainEvent, rows: &[TrackedRow]) -> (Deactivated, Deactivated) {
    let own = if matches!(event, ChainEvent::Invalidated { .. }) {
        merged(rows.iter().map(|row| deactivated_of(event, Some(row))))
    } else {
        deactivated_of(event, None)
    };
    let gone = merged(
        rows.iter()
            .map(TrackedRow::deactivated)
            .chain([own.clone()]),
    );
    (own, gone)
}

/// The branch a reorg or invalidation took away, over the host's headers:
/// a stored proof is replayed against the header it was checked against (a deactivated
/// header at its height; the tip no lower than the highest of them), so
/// the tracker holds the `mined` word the event names. Only proofs are
/// stepped through this view; it writes no `mined` word on the new branch.
///
/// The invariant: a stored proof replays against the header it was checked
/// against, never against another deactivated header at the same height.
/// Where several deactivated headers share the proof's height (a kept
/// invalidation of one block and a reorg naming another), the answer is the
/// one whose hash is the row's stored `header_hash`, so a kept invalidation
/// still names the replayed word's checked block and re-marks it. A row whose
/// `header_hash` is none of them was never on that branch and is checked
/// against our own header (#799). A row that stores none (every `stale` one)
/// gets the latest event's header at that height, the one it was checked
/// against when that event was delivered.
struct OldBranch<'a, H: Headers + ?Sized> {
    live: &'a H,
    deactivated: &'a Deactivated,
    /// The row's stored `header_hash`.
    checked: Option<&'a str>,
}

impl<H: Headers + ?Sized> Headers for OldBranch<'_, H> {
    fn header_at(&self, height: Height) -> std::result::Result<Option<Header>, HeaderError> {
        let Some(gone) = self.deactivated.get(&height) else {
            return self.live.header_at(height);
        };
        let Some(checked) = self.checked else {
            return Ok(gone.last().cloned());
        };
        match gone.iter().find(|h| h.hash == checked) {
            Some(header) => Ok(Some(header.clone())),
            None => self.live.header_at(height),
        }
    }

    fn tip_height(&self) -> std::result::Result<Height, HeaderError> {
        let live = self.live.tip_height()?;
        Ok(self
            .deactivated
            .keys()
            .next_back()
            .map_or(live, |top| live.max(*top)))
    }
}

/// The new branch, as the crate's recheck must see it (ruling (5) of
/// 2026-10-20 19:4xZ, bsv-stack-lean `docs/RULINGS-2026-10-12.md`; the
/// bsv-tracker 0.7.0 migration note): the host's headers, except that a
/// height where the header service still answers any header a reorg or
/// invalidation deactivated at that height has no answer (every deactivated
/// hash at a height counts, so a later event's header never lifts a kept
/// one). A service that has not moved yet leaves the
/// word suspect with `Reask::Recheck` until the next tip, never `mined` on
/// the old branch's header.
struct NewBranch<'a, H: Headers + ?Sized> {
    live: &'a H,
    deactivated: &'a Deactivated,
}

impl<H: Headers + ?Sized> Headers for NewBranch<'_, H> {
    fn header_at(&self, height: Height) -> std::result::Result<Option<Header>, HeaderError> {
        let header = self.live.header_at(height)?;
        Ok(header.filter(|h| {
            self.deactivated
                .get(&height)
                .is_none_or(|gone| gone.iter().all(|g| g.hash != h.hash))
        }))
    }

    fn tip_height(&self) -> std::result::Result<Height, HeaderError> {
        self.live.tip_height()
    }
}

/// Deliver one chain envelope (already decoded, at `cursor`) to the
/// tracked transactions it names, through `Tracker::on_chain` with the new
/// branch's headers (`NewBranch`: a height where the service still
/// answers a deactivated header has no answer), and store the moved rows
/// and the cursor in one transaction. A reorg deactivates its supplied
/// headers; an invalidation deactivates the block whose hash matched each
/// named row's `header_hash`, at the stored proof's height. Its root is
/// computed from that stored proof (`bump`), never from the live snapshot.
/// The deactivated set keeps every hash at a height: the event's headers join
/// the ones the named rows keep, never replacing one, so a kept invalidation
/// survives a reorg's header at its height and the reverse (#233).
/// The crate rechecks each named word by its stored root (bsv-tracker
/// 0.7.0): the same root, it stands; a
/// moved root, `stale` with `Reask::Reorg`; no header, suspect with
/// `Reask::Recheck` until the next tip. A tip reads kept reorgs and
/// invalidations alike. When replay cleared its mark before
/// `Tracker::on_chain` selected rows, a tip stores only plain `mined`
/// (not suspect, no re-ask), clearing its kept events and stored re-ask.
/// A cursor at or below the stored one was delivered before (delivery is
/// at least once) and changes nothing.
///
/// The rows are named by index, never by a scan of the chain: a fork, a
/// reorg or a split names the mined rows at or above its height, but a reorg
/// none that is on another branch than the one it replaces
/// ([`TrackedRow::is_off`]); a tip,
/// the rows an earlier event marked; an invalidated block, the rows on its
/// hash; a freeze or a tip age names none here (they are the spend and
/// freshness guards' inputs). A freeze writes its outpoint to the frozen
/// record ([`frozen_outpoints`]) in the same transaction as the cursor. The header service is read only when a row
/// is named: the tip and the heights of the named rows' proofs.
pub async fn deliver_chain_event<V: WalletServices + ?Sized, C: Clock>(
    storage: &StorageSqlx,
    services: &V,
    clock: &C,
    opts: &TickOptions,
    cursor: u64,
    event: ChainEvent,
) -> Result<ChainDelivery> {
    let event = lowercase_chain_event(event);
    let kind = event_kind(&event);
    if cursor <= feed_cursor(storage).await? {
        return Ok(ChainDelivery {
            cursor,
            kind,
            moved: vec![],
        });
    }
    let named = format!("SELECT {ROW_COLUMNS} FROM tracker_states");
    let query = match &event {
        ChainEvent::Fork { height: from, .. }
        | ChainEvent::Reorg {
            fork_height: from, ..
        }
        | ChainEvent::Split {
            fork_height: from, ..
        }
        | ChainEvent::SplitResolved {
            fork_height: from, ..
        } => Some(
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "{named} WHERE word = 'mined' AND height >= ? ORDER BY txid"
            )))
            .bind(i64::from(*from))
            .fetch_all(storage.pool())
            .await?,
        ),
        ChainEvent::Tip { .. } => Some(
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "{named} WHERE word = 'mined' AND chain <> '[]' ORDER BY txid"
            )))
            .fetch_all(storage.pool())
            .await?,
        ),
        ChainEvent::Invalidated { block_hash } => Some(
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "{named} WHERE header_hash = ? ORDER BY txid"
            )))
            .bind(block_hash)
            .fetch_all(storage.pool())
            .await?,
        ),
        ChainEvent::Frozen { .. } | ChainEvent::TipAge { .. } => None,
    };
    // A named row whose stored hints do not read is held as stored: not
    // rechecked, not written, surfaced (#612). The cursor still advances.
    let (mut rows, held_as_stored) = readable(query.iter().flatten().map(row_of));
    for held in &held_as_stored {
        held.warn();
    }
    if let ChainEvent::Reorg { .. } = &event {
        let replaced = deactivated_of(&event, None);
        rows.retain(|row| !row.is_off(&replaced));
    }
    for row in &mut rows {
        row.read_subject(storage).await?;
    }

    let now = clock.now();
    let (mut moved, mut unproven) = (Vec::new(), Vec::new());
    if matches!(event, ChainEvent::Frozen { .. }) {
        ensure_frozen(storage).await?;
    }
    // A hold that ended on a competitor in a block this event replaces is
    // opened again in the event's own write.
    let replaced = match replaced_by(&event) {
        Some(replaced) if refusal_hold::readable(storage.pool()).await? => Some(replaced),
        _ => None,
    };
    // The header service is read before the write lock: no write
    // transaction is held across a service await.
    let snapshot = if rows.is_empty() {
        None
    } else {
        Some(HeaderSnapshot::take(services, rows.iter().flat_map(TrackedRow::heights)).await)
    };
    let mut tx = storage.write_tx().await?;
    if let ChainEvent::Frozen { outpoint } = &event {
        sqlx::query(
            "INSERT INTO frozen_outpoints (txid, vout, cursor, frozen_at) VALUES (?, ?, ?, ?) \
             ON CONFLICT(txid, vout) DO NOTHING",
        )
        .bind(&outpoint.txid)
        .bind(i64::from(outpoint.vout))
        .bind(cursor as i64)
        .bind(now as i64)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(snapshot) = snapshot {
        // The stored proofs replay against the branch the event (and any
        // reorg or invalidation a row keeps) took away; the event's recheck
        // reads the new branch, with no answer at a height the service has not moved.
        let (deactivated, gone) = delivery_deactivated(&event, &rows);
        let new_branch = NewBranch {
            live: &snapshot,
            deactivated: &gone,
        };
        let params = opts.params();
        let mut tracker = Tracker::new(params.clone());
        for row in &rows {
            row.replay_into(&mut tracker, &snapshot, &deactivated);
        }
        for update in tracker.on_chain(&new_branch, event.clone()) {
            let (Some(state), Some(row)) = (
                tracker.get(&update.txid),
                rows.iter_mut().find(|r| r.txid == update.txid),
            ) else {
                continue;
            };
            let header_hash = settled_header_hash(state, &snapshot, &gone);
            row.keep_chain(state, &event)?;
            if matches!(update.reask, Some(Reask::Reorg { .. })) {
                // Asked now, not after the pause an earlier re-ask earned.
                // Any other kind, one this host does not name among them,
                // is stored with its pause and its word (#612).
                row.asks = 0;
                row.next_ask_at = None;
            }
            let to = (storage, &mut *tx);
            let view = (&params, &snapshot);
            unproven.extend(store_word_in(to, None, (row, state), now, header_hash, view).await?);
            let fault = update.result.err().map(|e| e.to_string());
            if let Some(fault) = &fault {
                tracing::warn!(txid = %update.txid, kind, cursor, %fault, "a chain event's recheck could not look");
            }
            moved.push(ChainMove {
                txid: update.txid,
                word: word_label(state.word()).to_string(),
                reask: state.reask().map(reask_label),
                suspect: state.suspect(),
                fault,
            });
        }
        // A named row the event did not select (a tip names only suspect
        // words) whose replay moved it: a kept reorg or invalidation was
        // rechecked against the new branch in the replay, the crate's own
        // step. A moved root reads `stale`. A tip stores a completed same-root
        // recheck only when it is plain `mined` (not suspect, no re-ask),
        // clearing its kept events through `keep_chain` and stored re-ask.
        // A stored verdict's recheck leaves the row untouched here.
        for row in rows.iter_mut() {
            if moved.iter().any(|m| m.txid == row.txid) {
                continue;
            }
            let Some(state) = tracker.get(&row.txid) else {
                continue;
            };
            let header_hash = settled_header_hash(state, &snapshot, &gone);
            let settled = matches!(event, ChainEvent::Tip { .. })
                && !state.suspect()
                && state.reask().is_none();
            if matches!(state.word(), Word::Mined(_)) && !settled {
                continue;
            }
            row.keep_chain(state, &event)?;
            // As above: `reorg` is asked now; any other kind keeps its
            // pause and is stored by its word (#612).
            if matches!(state.reask(), Some(Reask::Reorg { .. })) {
                row.asks = 0;
                row.next_ask_at = None;
            }
            let to = (storage, &mut *tx);
            let view = (&params, &snapshot);
            unproven.extend(store_word_in(to, None, (row, state), now, header_hash, view).await?);
            moved.push(ChainMove {
                txid: row.txid.clone(),
                word: word_label(state.word()).to_string(),
                reask: state.reask().map(reask_label),
                suspect: state.suspect(),
                fault: None,
            });
        }
    }
    if matches!(event, ChainEvent::Tip { .. }) {
        // The feed's tip is the header move for the dead row's pause
        // (#328 (1)): the daemon's pass reads no `moved_from`.
        crate::store::end_dead_row_pauses(&mut *tx, i64::try_from(now)?).await?;
    }
    if let ChainEvent::Split {
        key, fork_height, ..
    }
    | ChainEvent::SplitResolved {
        key, fork_height, ..
    } = &event
    {
        let mut open = read_open_splits(&mut *tx).await?;
        if matches!(event, ChainEvent::Split { .. }) {
            open.insert(key.clone(), *fork_height);
        } else {
            open.remove(key);
        }
        sqlx::query(
            "INSERT INTO tracker_meta (key, value) VALUES ('open_splits', ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(serde_json::to_string(&open)?)
        .execute(&mut *tx)
        .await?;
    }
    let mut held = Vec::new();
    if let Some(replaced) = &replaced {
        let (now, look_at) = look_again(now)?;
        held = refusal_hold::beaten::open_again_on(&mut tx, replaced, now, look_at).await?;
    }
    sqlx::query(
        "INSERT INTO tracker_meta (key, value) VALUES ('feed_cursor', ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(cursor.to_string())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    crate::competitor_depth::log_held_again(held);
    crate::competitor_depth::log_held_unproven(unproven);
    Ok(ChainDelivery {
        cursor,
        kind,
        moved,
    })
}

pub(crate) mod beaten;
mod header_memory;
mod reasks;
mod reread;
mod writers;
pub use header_memory::HeaderMemory;
use reread::Replacement;

#[cfg(test)]
mod beaten_word_tests;

#[cfg(test)]
mod dead_proof_tests;

#[cfg(test)]
mod every_pass_tests;

#[cfg(test)]
mod late_event_tests;

#[cfg(test)]
mod pass_rules_tests;

#[cfg(test)]
mod reask_tests;

#[cfg(test)]
mod ring_gap_tests;

#[cfg(test)]
mod unvouched_tests;

#[cfg(test)]
mod writers_tests;

#[cfg(test)]
mod announce_rules_tests;

#[cfg(test)]
mod store_rules_tests;

#[cfg(test)]
mod stored_hint_tests;

#[cfg(test)]
mod subject_64_tests;

#[cfg(test)]
pub(crate) mod take_door_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
    use bsv_wallet_toolbox::services::{BlockHeader, GetMerklePathResult};
    use bsv_wallet_toolbox::{
        WalletStorageWriter, BROADCAST_STATUS_ACCEPTED, BROADCAST_STATUS_MINED,
    };
    use chrono::Utc;

    /// A clock the test sets.
    pub(crate) struct FixedClock(pub Timestamp);
    impl Clock for FixedClock {
        fn now(&self) -> Timestamp {
            self.0
        }
    }

    pub(crate) fn opts() -> TickOptions {
        TickOptions::default()
    }

    /// The key of the one user of [`wallet_storage`]'s store: a wallet a
    /// test serves over that store is this user's.
    pub(crate) fn wallet_key() -> bsv_sdk::primitives::PrivateKey {
        bsv_sdk::primitives::PrivateKey::from_hex(&"07".repeat(32)).unwrap()
    }

    /// A migrated wallet's store with one user, [`wallet_key`]'s.
    pub(crate) async fn wallet_storage() -> (StorageSqlx, i64) {
        let storage = crate::test_support::file_store().await;
        storage
            .migrate("tracker-tests", &("02".to_string() + &"ab".repeat(32)))
            .await
            .unwrap();
        storage.make_available().await.unwrap();
        let (user, _) = storage
            .find_or_insert_user(&wallet_key().public_key().to_hex())
            .await
            .unwrap();
        (storage, user.user_id)
    }

    pub(crate) async fn insert_tx(storage: &StorageSqlx, user_id: i64, txid: &str, status: &str) {
        sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
             VALUES (?, ?, ?, 1, 0, 1, 0, 'd', ?, ?, ?, ?)",
        )
        .bind(user_id)
        .bind(status)
        .bind(&txid[..8])
        .bind(txid)
        .bind(crate::test_support::fixture_raw(txid))
        .bind(Utc::now())
        .bind(Utc::now())
        .write_on(storage)
        .await
        .unwrap();
    }

    /// A coin of ours whose creator `txid` the toolbox's monitor proved
    /// before the tracker saw it: the transaction `completed` with
    /// `proven_tx_id` set to a stored proof at `height` (its root the
    /// txid), one unspent change output of `satoshis` in the default
    /// basket. A received coin (`is_outgoing` 0), as `fund` makes one.
    pub(crate) async fn proven_coin(
        storage: &StorageSqlx,
        user_id: i64,
        txid: &str,
        height: u32,
        satoshis: i64,
    ) {
        let path = MerklePath::from_coinbase_txid(txid.parse().unwrap(), height);
        let raw = crate::test_support::fixture_raw(txid);
        let proof = (txid, path.to_binary().unwrap(), raw);
        proven_coin_under(storage, user_id, txid, height, satoshis, proof).await;
    }

    /// [`proven_coin`] whose stored proof is `(root, path, raw)`: its merkle
    /// root, its path's bytes, and the transaction's bytes as both the
    /// proof and the transaction rows store them.
    pub(crate) async fn proven_coin_under(
        storage: &StorageSqlx,
        user_id: i64,
        txid: &str,
        height: u32,
        satoshis: i64,
        (root, path, raw): (&str, Vec<u8>, Vec<u8>),
    ) {
        let basket = storage
            .find_or_create_default_basket(user_id)
            .await
            .unwrap()
            .basket_id;
        let proven = sqlx::query(
            "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, raw_tx, created_at, updated_at) \
             VALUES (?, ?, 0, ?, ?, ?, ?, ?, ?)",
        )
        .bind(txid)
        .bind(height as i64)
        .bind("bb".repeat(32))
        .bind(root)
        .bind(path)
        .bind(&raw)
        .bind(Utc::now())
        .bind(Utc::now())
        .write_on(storage)
        .await
        .unwrap()
        .last_insert_rowid();
        let tx = sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, proven_tx_id, created_at, updated_at) \
             VALUES (?, 'completed', ?, 0, ?, 1, 0, 'Internalize external funding', ?, ?, ?, ?, ?)",
        )
        .bind(user_id)
        .bind(&txid[..8])
        .bind(satoshis)
        .bind(txid)
        .bind(&raw)
        .bind(proven)
        .bind(Utc::now())
        .bind(Utc::now())
        .write_on(storage)
        .await
        .unwrap()
        .last_insert_rowid();
        sqlx::query(
            "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, output_description, created_at, updated_at) \
             VALUES (?, ?, ?, 0, ?, X'76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac', ?, 'P2PKH', 1, 1, 'storage', 'change', 'c', ?, ?)",
        )
        .bind(user_id)
        .bind(tx)
        .bind(basket)
        .bind(satoshis)
        .bind(txid)
        .bind(Utc::now())
        .bind(Utc::now())
        .write_on(storage)
        .await
        .unwrap();
    }

    /// A header at `height` whose merkle root is `root`.
    pub(crate) fn header(height: u32, root: &str, nonce: u32) -> BlockHeader {
        BlockHeader {
            version: 1,
            previous_hash: crate::test_support::fixture_txid(0x00),
            merkle_root: root.to_string(),
            time: 1_700_000_000,
            bits: 0x1d00_ffff,
            nonce,
            hash: String::new(),
            height,
        }
    }

    /// A path proving `txid` alone in a block at `height`: its root is the
    /// txid.
    pub(crate) fn path_of(txid: &str, height: u32) -> String {
        MerklePath::from_coinbase_txid(txid.parse().unwrap(), height)
            .to_hex()
            .unwrap()
    }

    pub(crate) fn proof_answer(path: Option<String>) -> MockResponse<GetMerklePathResult> {
        MockResponse::Success(GetMerklePathResult {
            name: Some("Services".to_string()),
            merkle_path: path,
            header: None,
            error: None,
            notes: vec![],
        })
    }

    /// E3 (the rulings of 2026-10-09). The wallet's own unproven
    /// transaction is tracked, a broadcaster's acceptance announces it, and
    /// its age asks for a proof: one request, for that transaction. The
    /// proof checks against the header service's header and the word is
    /// `mined`. The row is in the wallet's database, and the next pass
    /// reads no mined row and asks nothing.
    #[tokio::test]
    async fn a_pass_tracks_announces_and_proves_one_named_transaction() {
        let (storage, user) = wallet_storage().await;
        let txid = crate::test_support::fixture_txid(0xa1);
        insert_tx(&storage, user, &txid, "unproven").await;
        storage
            .record_broadcast_status(&txid, "arcade", BROADCAST_STATUS_ACCEPTED)
            .await
            .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(Some(path_of(&txid, 900))))
            .build();
        services.set_header_for_height(header(900, &txid, 0));
        let now = Utc::now().timestamp() as u64;

        // Young: announced on the hint, nothing asked.
        let report = tick(&storage, &services, &FixedClock(now), &opts())
            .await
            .unwrap();
        assert_eq!((report.adopted, report.hints, report.asked), (1, 1, 0));
        assert_eq!(
            stored_word(&storage, &txid).await.unwrap(),
            Some(("announced".to_string(), None, None))
        );
        assert_eq!(services.call_count("get_merkle_path"), 0);

        // Past the age threshold: the re-ask runs, the proof checks.
        let report = tick(&storage, &services, &FixedClock(now + 601), &opts())
            .await
            .unwrap();
        assert_eq!(report.asked, 1);
        assert_eq!(report.mined, vec![txid.clone()]);
        assert_eq!(
            stored_word(&storage, &txid).await.unwrap(),
            Some(("mined".to_string(), Some(900), None))
        );
        assert_eq!(services.call_count("get_merkle_path"), 1);

        // A mined row is not read again while no header moved.
        let report = tick(&storage, &services, &FixedClock(now + 1300), &opts())
            .await
            .unwrap();
        assert_eq!((report.tracked, report.asked), (0, 0));
        assert_eq!(services.call_count("get_merkle_path"), 1);
    }

    /// The evidence rule in the host: a broadcaster's "mined" is a hint. It
    /// asks for the proof at once; with no proof the word does not move,
    /// and the same transaction is not asked again until its pause is over.
    #[tokio::test]
    async fn a_broadcasters_mined_is_a_hint_that_asks_for_the_proof() {
        let (storage, user) = wallet_storage().await;
        let txid = crate::test_support::fixture_txid(0xb2);
        insert_tx(&storage, user, &txid, "unproven").await;
        storage
            .record_broadcast_status(&txid, "arcade", BROADCAST_STATUS_MINED)
            .await
            .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(None))
            .build();
        let now = Utc::now().timestamp() as u64;

        let report = tick(&storage, &services, &FixedClock(now), &opts())
            .await
            .unwrap();
        assert_eq!(report.asked, 1);
        assert_eq!(report.no_proof, vec![txid.clone()]);
        assert!(report.mined.is_empty());
        let (word, height, reask) = stored_word(&storage, &txid).await.unwrap().unwrap();
        assert_eq!((word.as_str(), height), ("built", None));
        assert_eq!(reask.as_deref(), Some("hint:arcade|mined"));

        // One minute later: the pause is not over, nothing is asked.
        let report = tick(&storage, &services, &FixedClock(now + 60), &opts())
            .await
            .unwrap();
        assert_eq!(report.asked, 0);
        // After the pause it is asked again, and the pause doubles.
        let report = tick(&storage, &services, &FixedClock(now + 600), &opts())
            .await
            .unwrap();
        assert_eq!(report.asked, 1);
        let report = tick(&storage, &services, &FixedClock(now + 1200), &opts())
            .await
            .unwrap();
        assert_eq!(report.asked, 0);
        assert_eq!(services.call_count("get_merkle_path"), 2);
    }

    /// A header we stood on moved: the mined rows above the last ring tip
    /// that stands, at 150, are read again and asked again, and a mined row
    /// below it is not touched.
    #[tokio::test]
    async fn a_moved_header_reasks_the_rows_at_or_above_it_and_no_other() {
        let (storage, user) = wallet_storage().await;
        // The pass asks in txid order, as the answers are queued.
        let mut pair = [
            crate::test_support::fixture_txid(0xc3),
            crate::test_support::fixture_txid(0xd4),
        ];
        pair.sort();
        let [low, high] = pair;
        let services = MockWalletServices::builder()
            .get_merkle_path_response(MockResponse::Sequence(vec![
                proof_answer(Some(path_of(&low, 100))),
                proof_answer(Some(path_of(&high, 200))),
                proof_answer(Some(path_of(&high, 201))),
            ]))
            .build();
        services.set_header_for_height(header(100, &low, 0));
        services.set_header_for_height(header(200, &high, 0));
        let stands = header_with_hash(150, &crate::test_support::fixture_txid(0xe5), 0);
        ensure_tables(&storage).await.unwrap();
        write_ring(&storage, &[(150, stands.hash.clone())], &[], &[])
            .await
            .unwrap();
        services.set_header_for_height(stands);
        services.set_tip_header(header_with_hash(200, &high, 0));
        let now = Utc::now().timestamp() as u64;
        for txid in [&low, &high] {
            insert_tx(&storage, user, txid, "unproven").await;
            storage
                .record_broadcast_status(txid, "arcade", BROADCAST_STATUS_MINED)
                .await
                .unwrap();
        }
        let report = tick(&storage, &services, &FixedClock(now), &opts())
            .await
            .unwrap();
        assert_eq!(report.mined.len(), 2, "{report:?}");

        // Height 200 is replaced by a block without `high`; it is mined
        // again at 201.
        services.set_header_for_height(header(200, &crate::test_support::fixture_txid(0xee), 7));
        services.set_header_for_height(header(201, &high, 0));
        services.set_tip_header(header_with_hash(201, &high, 0));
        let report = tick(&storage, &services, &FixedClock(now + 60), &opts())
            .await
            .unwrap();
        assert_eq!(report.moved_from, Some(151));
        assert_eq!(
            report.tracked, 1,
            "only the row at or above the moved header"
        );
        assert_eq!(report.moved, vec![high.clone()]);
        assert_eq!(report.mined, vec![high.clone()]);
        assert_eq!(
            stored_word(&storage, &high).await.unwrap().unwrap().1,
            Some(201)
        );
        assert_eq!(
            stored_word(&storage, &low).await.unwrap().unwrap().1,
            Some(100)
        );
    }

    /// `txid` called not final by a broadcaster an hour before `lock`, held
    /// with a BEEF to be announced again at `lock` and no record owed: the
    /// stored word.
    async fn held_not_final(
        storage: &StorageSqlx,
        txid: &str,
        lock: u64,
    ) -> (String, Option<String>) {
        let hint = Hint::new(
            "Arcade|rejected",
            HintStatus::Rejected {
                reason: "476 non-final".to_string(),
            },
            lock - 3600,
        );
        let mut beef = Beef::new();
        let raw = crate::test_support::fixture_raw(txid);
        beef.merge_raw_tx(raw, None).unwrap();
        let beef = beef.to_binary().unwrap();
        let again = Reannounce {
            beef,
            at: lock,
            on_accept: None,
        };
        heard(
            storage,
            &FixedClock(lock - 3600),
            &opts(),
            txid,
            hint,
            Some(lock),
            Keep::Reannounce(again),
        )
        .await
        .unwrap()
    }

    /// E2 (the rulings of 2026-10-09). A transaction a broadcaster called
    /// not final is held with its BEEF: nothing is asked or announced
    /// before its lock time; at the lock time it is announced again; "not
    /// final" again (the node's clock is behind ours) waits one pause; an
    /// acceptance announces it, and from there its age asks for the proof.
    #[tokio::test]
    async fn a_not_final_transaction_is_announced_again_at_its_lock_time() {
        use bsv_wallet_toolbox::services::mock::{
            error_post_beef_result, success_post_beef_result,
        };
        let (storage, _user) = wallet_storage().await;
        let txid = crate::test_support::fixture_txid(0xc7);
        let lock = 2_000_000_000u64;
        let services = MockWalletServices::builder()
            .post_beef_response(MockResponse::Sequence(vec![
                MockResponse::Success(vec![error_post_beef_result("Arcade", "476 non-final")]),
                MockResponse::Success(vec![success_post_beef_result("Arcade", &[&txid])]),
            ]))
            .get_merkle_path_response(proof_answer(None))
            .build();

        let word = held_not_final(&storage, &txid, lock).await;
        assert_eq!(
            word,
            (
                "built".to_string(),
                Some("hint:Arcade|rejected".to_string())
            )
        );

        // Before the lock time: nothing announced, no proof asked.
        let report = tick(&storage, &services, &FixedClock(lock - 1), &opts())
            .await
            .unwrap();
        assert_eq!((report.tracked, report.asked), (1, 0), "{report:?}");
        assert_eq!(services.call_count("post_beef"), 0);

        // At the lock time: announced again; the node still says not final.
        let report = tick(&storage, &services, &FixedClock(lock), &opts())
            .await
            .unwrap();
        assert_eq!(report.not_final, vec![txid.clone()]);
        assert_eq!(services.call_count("post_beef"), 1);
        let report = tick(&storage, &services, &FixedClock(lock + 60), &opts())
            .await
            .unwrap();
        assert!(report.not_final.is_empty() && report.reannounced.is_empty());
        assert_eq!(services.call_count("post_beef"), 1, "one pause between two");

        // One pause on: accepted. The word is the tracker's `announced`.
        let report = tick(&storage, &services, &FixedClock(lock + 600), &opts())
            .await
            .unwrap();
        assert_eq!(report.reannounced, vec![txid.clone()]);
        assert_eq!(services.call_count("post_beef"), 2);
        assert_eq!(
            stored_word(&storage, &txid).await.unwrap().unwrap().0,
            "announced"
        );
        assert_eq!(services.call_count("get_merkle_path"), 0);

        // It is not announced a third time; its age asks for the proof.
        let report = tick(&storage, &services, &FixedClock(lock + 1300), &opts())
            .await
            .unwrap();
        assert_eq!(report.asked, 1);
        assert_eq!(services.call_count("post_beef"), 2);
        assert_eq!(services.call_count("get_merkle_path"), 1);
    }

    /// The stable line's 0.18.6, ported: the hold of a claim with no chain tracker is for a row the
    /// wallet is owed a record of. A row with no `on_accept` (nothing to
    /// record) is announced again at its time as before, with no tracker.
    #[tokio::test]
    async fn a_row_with_no_record_owed_is_announced_again_with_no_chain_tracker() {
        use crate::test_support::NoTracker;
        use bsv_wallet_toolbox::services::mock::success_post_beef_result;
        let (storage, _user) = wallet_storage().await;
        let txid = crate::test_support::fixture_txid(0xc8);
        let lock = 2_000_000_000u64;
        let services = NoTracker(
            MockWalletServices::builder()
                .post_beef_response(MockResponse::Success(vec![success_post_beef_result(
                    "Arcade",
                    &[&txid],
                )]))
                .get_merkle_path_response(proof_answer(None))
                .build(),
        );
        held_not_final(&storage, &txid, lock).await;

        let report = tick(&storage, &services, &FixedClock(lock), &opts())
            .await
            .unwrap();
        assert_eq!(services.call_count("post_beef"), 1);
        assert_eq!(report.reannounced, vec![txid.clone()]);
        assert!(report.on_accept.is_empty());
        assert!(report.faults.is_empty(), "{report:?}");
        assert_eq!(
            stored_word(&storage, &txid).await.unwrap().unwrap().0,
            "announced"
        );
        let row = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!((row.reannounce_beef, row.reannounce_at), (None, None));
    }

    /// A courier's mempool presence (tracker 0.5.0) survives the stored row,
    /// its courier with it. A presence row without one, and a `mined` row
    /// without its height, are refused by the crate's reader; until
    /// bsv-tracker 0.9.0-beta.9 the host's hand map read both as `unknown`
    /// (#612; neither text was ever written by this host).
    #[test]
    fn a_mempool_presence_hint_round_trips_through_the_stored_row() {
        let hint = Hint::new(
            "arcade".to_string(),
            HintStatus::MempoolPresent {
                source: "courier-a".to_string(),
            },
            1_700_000_000,
        );
        let stored = StoredHint::of(&hint);
        let json = serde_json::to_string(&stored).unwrap();
        assert_eq!(
            json,
            r#"{"source":"arcade","status":"mempool_present","courier":"courier-a","observed":1700000000}"#
        );
        let back: StoredHint = serde_json::from_str(&json).unwrap();
        assert_eq!(back.hint(), hint);

        for bare in [
            r#"{"source":"arcade","status":"mempool_present","observed":1700000000}"#,
            r#"{"source":"arcade","status":"mined","observed":1700000000}"#,
        ] {
            assert!(
                serde_json::from_str::<StoredHint>(bare).is_err(),
                "{bare} must be refused, never read as unknown"
            );
        }
    }

    /// Ruling (2) of 2026-10-20 19:4xZ (bsv-stack-lean
    /// `docs/RULINGS-2026-10-12.md`; bsv-tracker 0.7.0): a courier's mempool
    /// presence on a `built` transaction reads `announced`, as a
    /// broadcaster's acceptance does; until 0.7.0 it left `built`. A stored
    /// row replays to the new word, and the tier it serves moves with it.
    #[test]
    fn a_stored_presence_hint_on_a_built_transaction_replays_to_announced() {
        let mut row = TrackedRow::new(&crate::test_support::fixture_txid(0xe7));
        row.hints.push(StoredHint::of(&Hint::new(
            "courier-a|mempool_present".to_string(),
            HintStatus::MempoolPresent {
                source: "courier-a".to_string(),
            },
            1_700_000_000,
        )));
        let (state, fault) = row.replay(&opts().params(), &NoHeaders);
        assert_eq!(fault, None);
        assert_eq!(word_label(state.word()), "announced");
        assert_eq!(row.tier(), "announced");
    }

    /// The words that mean "not final", and one that does not.
    #[test]
    fn not_final_is_read_from_the_refusal() {
        for said in [
            "476 non-final",
            "bad-txns-nonfinal",
            "tx is not final",
            "code 476",
        ] {
            assert!(says_not_final(said), "{said}");
        }
        for said in [
            "fee too low",
            "DOUBLE_SPEND_ATTEMPTED",
            "txid 4476aa",
            "HTTP 500",
        ] {
            assert!(!says_not_final(said), "{said}");
        }
    }

    /// A tip header carrying the hash its bytes have.
    pub(crate) fn header_with_hash(height: u32, root: &str, nonce: u32) -> BlockHeader {
        let mut h = header(height, root, nonce);
        h.hash = header_of(&h.to_binary()).unwrap().hash;
        h
    }

    /// R3 (b): the spend depth is the host's, named in its config, 1 the
    /// floor. A coin whose block is the tip (one block deep) is offered at
    /// depth 1 and held at depth 3; two blocks later it is offered at 3; a
    /// depth of 0 reads as 1.
    #[tokio::test]
    async fn the_spend_depth_holds_a_coin_until_its_block_is_deep_enough() {
        let (storage, user) = wallet_storage().await;
        let txid = crate::test_support::fixture_txid(0xe7);
        insert_tx(&storage, user, &txid, "unproven").await;
        storage
            .record_broadcast_status(&txid, "arcade", BROADCAST_STATUS_MINED)
            .await
            .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(Some(path_of(&txid, 900))))
            .build();
        services.set_header_for_height(header(900, &txid, 0));
        services.set_tip_header(header_with_hash(900, &txid, 0));
        let clock = FixedClock(Utc::now().timestamp() as u64);
        tick(&storage, &services, &clock, &opts()).await.unwrap();
        let at = |spend_depth| TickOptions {
            spend_depth,
            ..opts()
        };

        let one = spend_guard(&storage, &services, &clock, &at(1), &txid)
            .await
            .unwrap();
        let three = spend_guard(&storage, &services, &clock, &at(3), &txid)
            .await
            .unwrap();
        let zero = spend_guard(&storage, &services, &clock, &at(0), &txid)
            .await
            .unwrap();
        println!("one block deep: depth 1 {one:?}, depth 3 {three:?}, depth 0 {zero:?}");
        assert_eq!(one, Ok(true));
        assert_eq!(three, Ok(false));
        assert_eq!(zero, Ok(true), "0 reads as the floor, 1");

        services.set_tip_header(header_with_hash(902, &"0c".repeat(32), 0));
        let three = spend_guard(&storage, &services, &clock, &at(3), &txid)
            .await
            .unwrap();
        println!("three blocks deep: depth 3 {three:?}");
        assert_eq!(three, Ok(true));
        assert_eq!(
            TickOptions {
                spend_depth: 0,
                ..opts()
            }
            .floored()
            .spend_depth,
            1
        );
    }

    /// The wallet spend guard ([`guard_state`]), run by the host over a
    /// stored row. Three runs: the
    /// header is the one the proof was checked against; the header service
    /// cannot answer; the header moved.
    #[tokio::test]
    async fn the_spend_guard_runs_as_the_host() {
        let (storage, user) = wallet_storage().await;
        let txid = crate::test_support::fixture_txid(0xe5);
        insert_tx(&storage, user, &txid, "unproven").await;
        storage
            .record_broadcast_status(&txid, "arcade", BROADCAST_STATUS_MINED)
            .await
            .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(Some(path_of(&txid, 900))))
            .build();
        services.set_header_for_height(header(900, &txid, 0));
        let clock = FixedClock(Utc::now().timestamp() as u64);
        tick(&storage, &services, &clock, &opts()).await.unwrap();

        // 1. Mined, checked, not suspect: the coin may be spent.
        let guard = spend_guard(&storage, &services, &clock, &opts(), &txid)
            .await
            .unwrap();
        println!(
            "spend guard, header in place:   {guard:?}, stored {:?}",
            stored_word(&storage, &txid).await.unwrap().unwrap()
        );
        assert_eq!(guard, Ok(true));

        // 2. No tip from the header service: an error, and no spend.
        services.set_tip_unavailable();
        let guard = spend_guard(&storage, &services, &clock, &opts(), &txid)
            .await
            .unwrap();
        println!(
            "spend guard, no header service: {guard:?}, stored {:?}",
            stored_word(&storage, &txid).await.unwrap().unwrap()
        );
        assert!(matches!(guard, Err(CheckError::Headers(_))), "{guard:?}");
        assert_eq!(
            stored_word(&storage, &txid).await.unwrap().unwrap().0,
            "mined",
            "could not look changes no word"
        );

        // 3. The header at the height moved: not mined, a re-ask pending.
        services.set_tip_header(header_with_hash(901, &"00".repeat(32), 1));
        services.set_header_for_height(header(900, &crate::test_support::fixture_txid(0xee), 7));
        let guard = spend_guard(&storage, &services, &clock, &opts(), &txid)
            .await
            .unwrap();
        println!(
            "spend guard, header moved:      {guard:?}, stored {:?}",
            stored_word(&storage, &txid).await.unwrap().unwrap()
        );
        assert_eq!(guard, Ok(false));

        // A transaction the host does not track is not mined.
        let guard = spend_guard(&storage, &services, &clock, &opts(), &"f6".repeat(32))
            .await
            .unwrap();
        assert_eq!(guard, Ok(false));

        // The guard's own error path, on a state held in memory: mined,
        // then the header service loses the height.
        let params = opts().params();
        services.set_tip_header(header_with_hash(900, &txid, 0));
        services.set_header_for_height(header(900, &txid, 0));
        let held = HeaderSnapshot::take(&services, [900]).await;
        let row = load_row(&storage, &txid).await.unwrap().unwrap();
        let (mut state, fault) = row.replay(&params, &held);
        assert_eq!(fault, None);
        let lost = HeaderSnapshot::take(&services, []).await;
        let guard = guard_state(&mut state, &params, &lost);
        println!("spend guard, height unanswered: {guard:?}");
        assert_eq!(guard, Err(CheckError::Unavailable(900)));
    }

    /// A creator mined at 900, the tip at 905, the header service's header
    /// at 900 the one its proof checks against.
    pub(crate) async fn mined_at_900(txid: &str) -> (StorageSqlx, MockWalletServices, FixedClock) {
        let (storage, user) = wallet_storage().await;
        insert_tx(&storage, user, txid, "unproven").await;
        storage
            .record_broadcast_status(txid, "arcade", BROADCAST_STATUS_MINED)
            .await
            .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(Some(path_of(txid, 900))))
            .build();
        services.set_header_for_height(header(900, txid, 0));
        services.set_tip_header(header_with_hash(905, &"0a".repeat(32), 0));
        let clock = FixedClock(Utc::now().timestamp().cast_unsigned());
        tick(&storage, &services, &clock, &opts()).await.unwrap();
        assert_eq!(
            stored_word(&storage, txid).await.unwrap().unwrap().0,
            "mined"
        );
        (storage, services, clock)
    }

    /// The stored row of `txid` and its replay against the headers its
    /// proof height reads now, the replay without a fault.
    async fn replay_stored(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        txid: &str,
    ) -> (TrackedRow, State) {
        let row = load_row(storage, txid).await.unwrap().unwrap();
        let checked_on = HeaderSnapshot::take(services, row.proof_height()).await;
        let (state, fault) = row.replay(&opts().params(), &checked_on);
        assert_eq!(fault, None);
        (row, state)
    }

    /// `index`, refused at compile time when `WORD_LABELS` has no label there.
    const fn label_at(index: usize) -> usize {
        assert!(index < WORD_LABELS.len(), "WORD_LABELS has no label here");
        index
    }

    /// The index in `WORD_LABELS` of `word`'s label. The match has no `_`
    /// arm and each index is checked against `WORD_LABELS` at compile time:
    /// a variant the crate adds, or a label dropped from the constant,
    /// breaks the compile here; a variant not built in the test below
    /// leaves its index unhit (#286, the PR 295 review).
    fn witness(word: &Word) -> usize {
        match word {
            Word::Unknown => const { label_at(0) },
            Word::Built => const { label_at(1) },
            Word::Announced => const { label_at(2) },
            Word::Seen => const { label_at(3) },
            Word::Mined(_) => const { label_at(4) },
            Word::Stale => const { label_at(5) },
            Word::Rejected { .. } => const { label_at(6) },
            Word::Conflicted { .. } => const { label_at(7) },
            Word::Abandoned => const { label_at(8) },
            Word::Handed => const { label_at(9) },
        }
    }

    /// `WORD_LABELS` is exactly the set `word_label` produces over the
    /// crate's words (#286): each variant built here, the mined word from
    /// the host's replay of a checked proof (`Mined` has no public
    /// constructor), each hitting its own index of `WORD_LABELS` through
    /// [`witness`]; a string outside the set is not a known label.
    #[tokio::test]
    async fn word_labels_are_exactly_the_labels_word_label_produces() {
        let txid = crate::test_support::fixture_txid(0xc4);
        let (storage, services, _) = mined_at_900(&txid).await;
        let (_, mined) = replay_stored(&storage, &services, &txid).await;
        let words = [
            Word::Unknown,
            Word::Built,
            Word::Announced,
            Word::Seen,
            mined.word().clone(),
            Word::Stale,
            Word::Rejected {
                reason: "r".to_string(),
            },
            Word::Conflicted {
                competitors: vec![crate::test_support::fixture_txid(0xd5)],
            },
            Word::Abandoned,
            Word::Handed,
        ];
        let mut hits = vec![0_usize; WORD_LABELS.len()];
        for word in &words {
            let index = witness(word);
            hits[index] += 1;
            assert_eq!(word_label(word), WORD_LABELS[index], "{word:?}");
        }
        assert_eq!(
            hits,
            vec![1; WORD_LABELS.len()],
            "each label of WORD_LABELS is produced by exactly one built word"
        );
        for outside in ["", "Mined", "mined ", "orphaned"] {
            assert!(!WORD_LABELS.contains(&outside), "{outside:?} read as known");
        }
    }

    /// An event header, as the feed carries one.
    pub(crate) fn event_header(height: u32, hash: &str, root: &str) -> serde_json::Value {
        serde_json::json!({
            "version": 1, "previousHash": crate::test_support::fixture_txid(0x00), "merkleRoot": root,
            "time": 1_700_000_000u32, "bits": 0x1d00_ffffu32, "nonce": 0, "height": height,
            "hash": hash, "chainWork": format!("{}10", "00".repeat(31)),
        })
    }

    /// The chain event that takes the block at `height` whose one transaction
    /// is `txid`, under a new tip at `tip` whose root is `root`.
    pub(crate) fn block_gone(height: u32, txid: &str, (tip, root): (u32, &str)) -> ChainEvent {
        let gone = header_with_hash(height, txid, 0).hash;
        let envelope = serde_json::json!({
            "v": 1, "kind": "reorg", "forkHeight": height, "depth": 1,
            "deactivatedHeaders": [event_header(height, &gone, txid)],
            "newTip": event_header(tip, &"b7".repeat(32), root),
        });
        bsv_tracker::decode_envelope(&serde_json::to_vec(&envelope).unwrap()).unwrap()
    }

    /// A creator whose proof a reorg took, as the host stores it: the
    /// tracker row with the path at `height` (its root the txid) and the
    /// stored reorg that deactivated the header the path was checked in.
    /// The caller's header service answers another root at `height`, so the
    /// row replays `stale` (the recheck on the new branch).
    pub(crate) async fn stale_row(storage: &StorageSqlx, txid: &str, height: u32) {
        stale_state(storage, txid, height).await;
        crate::test_support::store_subject(storage, txid).await;
    }

    /// [`stale_row`]'s tracker row alone, for a transaction the store holds.
    pub(crate) async fn stale_state(storage: &StorageSqlx, txid: &str, height: u32) {
        ensure_tables(storage).await.unwrap();
        let gone = header_with_hash(height, txid, 0).hash;
        let reorg = serde_json::json!({
            "v": 1, "kind": "reorg", "forkHeight": height, "depth": 1,
            "deactivatedHeaders": [event_header(height, &gone, txid)],
            "newTip": event_header(height + 1, &crate::test_support::fixture_txid(0xb3), &crate::test_support::fixture_txid(0xee)),
        });
        sqlx::query(
            "INSERT INTO tracker_states (txid, bump, word, chain) VALUES (?, ?, 'stale', ?)",
        )
        .bind(txid)
        .bind(path_of(txid, height))
        .bind(serde_json::json!([reorg.to_string()]).to_string())
        .write_on(storage)
        .await
        .unwrap();
    }

    async fn deliver(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        clock: &FixedClock,
        cursor: u64,
        envelope: serde_json::Value,
    ) {
        let event = decode_envelope(envelope.to_string().as_bytes()).unwrap();
        deliver_chain_event(storage, services, clock, &opts(), cursor, event)
            .await
            .unwrap();
    }

    fn fork_at(height: u32, txid: &str) -> serde_json::Value {
        serde_json::json!({
            "v": 1, "kind": "fork", "height": height, "depth": 1,
            "competingTips": [
                event_header(height, &crate::test_support::fixture_txid(0xd1), txid),
                event_header(height, &crate::test_support::fixture_txid(0xd2), &crate::test_support::fixture_txid(0xee)),
            ],
        })
    }

    async fn guard_of(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        clock: &FixedClock,
        txid: &str,
    ) -> std::result::Result<bool, CheckError> {
        spend_guard(storage, services, clock, &opts(), txid)
            .await
            .unwrap()
    }

    async fn word(storage: &StorageSqlx, txid: &str) -> (String, Option<Height>, Option<String>) {
        stored_word(storage, txid).await.unwrap().unwrap()
    }

    async fn reading(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        txid: &str,
    ) -> CreatorReading {
        reading_of(storage, services, txid, None).await
    }

    /// The spend gate's reading of `txid` as a coin's creator, with the
    /// toolbox's stored path handed over as the gate hands it.
    pub(crate) async fn reading_of(
        storage: &StorageSqlx,
        services: &(impl WalletServices + ?Sized),
        txid: &str,
        path: Option<Vec<u8>>,
    ) -> CreatorReading {
        read_creators(storage, services, &opts(), &[(txid.to_string(), path)])
            .await
            .unwrap()
            .remove(txid)
            .unwrap()
    }

    /// #164: a fork in progress at the creator's height holds its coin
    /// until the chain moves. The guard refuses the coin and clears
    /// nothing: the stored row keeps `fork@900` and its `chain`, the mark
    /// survives a reload, and `read_creators` reads it suspect, not
    /// offered, while our header at 900 still carries the root. The next
    /// tip rechecks the word through the feed, the tracker's own step, and
    /// the coin is offered again.
    #[tokio::test]
    async fn a_fork_at_the_creators_height_holds_its_coin_until_a_tip_rechecks_it() {
        let txid = crate::test_support::fixture_txid(0xe8);
        let (storage, services, clock) = mined_at_900(&txid).await;
        deliver(&storage, &services, &clock, 1, fork_at(900, &txid)).await;
        let fork = ("mined".to_string(), Some(900), Some("fork@900".to_string()));
        assert_eq!(word(&storage, &txid).await, fork);

        let guard = guard_of(&storage, &services, &clock, &txid).await;
        let stored = word(&storage, &txid).await;
        println!("spend guard under a fork at 900: {guard:?}, stored {stored:?}");
        assert_eq!(guard, Ok(false));
        assert_eq!(
            stored, fork,
            "the refused spend clears no mark, writes no re-ask"
        );

        let row = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!(row.chain.len(), 1, "the fork stays on the row");
        let snapshot = HeaderSnapshot::take(&services, row.proof_height()).await;
        let (state, fault) = row.replay(&opts().params(), &snapshot);
        assert_eq!(fault, None);
        assert!(state.suspect(), "the mark survives a reload");
        assert_eq!(state.reask(), Some(&Reask::Fork { height: 900 }));

        let held = reading(&storage, &services, &txid).await;
        println!("read_creators under the fork: {held:?}");
        assert_eq!(
            (held.word, held.suspect, held.offered(), held.fault),
            ("mined", true, false, None)
        );
        let again = guard_of(&storage, &services, &clock, &txid).await;
        assert_eq!(again, Ok(false), "a second attempt is refused the same");

        let tip = serde_json::json!({
            "v": 1, "kind": "tip", "height": 906, "hash": crate::test_support::fixture_txid(0xd3),
            "time": 1_700_000_000u32,
            "header": event_header(906, &crate::test_support::fixture_txid(0xd3), &crate::test_support::fixture_txid(0xef)),
        });
        deliver(&storage, &services, &clock, 2, tip).await;
        assert_eq!(
            word(&storage, &txid).await,
            ("mined".to_string(), Some(900), None)
        );
        let offered = reading(&storage, &services, &txid).await;
        println!("read_creators after the tip: {offered:?}");
        assert_eq!((offered.suspect, offered.offered()), (false, true));
        let guard = guard_of(&storage, &services, &clock, &txid).await;
        assert_eq!(guard, Ok(true));
    }

    /// The reading's door sets the mark aside: a suspect `mined` creator 6
    /// blocks deep has its door open and is not offered (the stack's
    /// `offerableUnder`, `!a.tracker.suspect && doorSpendable ...`); at a
    /// spend depth of 7 the same creator is too shallow and both are false.
    #[tokio::test]
    async fn a_suspect_creators_door_is_its_depth_and_its_answer_is_held() {
        let txid = crate::test_support::fixture_txid(0xeb);
        let (storage, services, clock) = mined_at_900(&txid).await;
        deliver(&storage, &services, &clock, 1, fork_at(900, &txid)).await;
        let deep = reading(&storage, &services, &txid).await;
        println!("read_creators under the fork, spend depth 1: {deep:?}");
        assert_eq!(
            (deep.depth, deep.suspect, deep.door, deep.offered()),
            (6, true, true, false)
        );
        let shallow_opts = TickOptions {
            spend_depth: 7,
            ..opts()
        };
        let shallow = read_creators(&storage, &services, &shallow_opts, &[(txid.clone(), None)])
            .await
            .unwrap()
            .remove(&txid)
            .unwrap();
        println!("read_creators under the fork, spend depth 7: {shallow:?}");
        assert_eq!(
            (shallow.suspect, shallow.door, shallow.offered()),
            (true, false, false)
        );
    }

    /// A fork above the creator's block marks nothing: the coin is offered
    /// and the guard answers as before.
    #[tokio::test]
    async fn a_fork_above_the_creators_height_leaves_its_coin_offered() {
        let txid = crate::test_support::fixture_txid(0xe9);
        let (storage, services, clock) = mined_at_900(&txid).await;
        deliver(&storage, &services, &clock, 1, fork_at(901, &txid)).await;
        let offered = reading(&storage, &services, &txid).await;
        println!("read_creators under a fork at 901: {offered:?}");
        assert_eq!(
            (offered.word, offered.suspect, offered.offered()),
            ("mined", false, true)
        );
        let guard = guard_of(&storage, &services, &clock, &txid).await;
        assert_eq!(guard, Ok(true));
        assert_eq!(
            word(&storage, &txid).await,
            ("mined".to_string(), Some(900), None)
        );
    }

    /// A reorg's open recheck: the reorg at 900 deactivated the header the
    /// proof was checked against, and the header service still answers it,
    /// so the new branch has no answer at 900 and the word stands suspect
    /// with `Reask::Recheck`. The guard reads the plain snapshot, where that
    /// deactivated header still carries the root; it refuses the coin and
    /// leaves the mark for the next tip.
    #[tokio::test]
    async fn a_reorgs_open_recheck_is_not_cleared_by_the_guard() {
        let txid = crate::test_support::fixture_txid(0xea);
        let (storage, services, clock) = mined_at_900(&txid).await;
        let gone = header_of(&header(900, &txid, 0).to_binary()).unwrap().hash;
        let reorg = serde_json::json!({
            "v": 1, "kind": "reorg", "forkHeight": 900, "depth": 1,
            "deactivatedHeaders": [event_header(900, &gone, &txid)],
            "newTip": event_header(901, &crate::test_support::fixture_txid(0xb3), &crate::test_support::fixture_txid(0xee)),
        });
        deliver(&storage, &services, &clock, 1, reorg).await;
        let open = ("mined".to_string(), Some(900), Some("recheck".to_string()));
        assert_eq!(word(&storage, &txid).await, open);

        let guard = guard_of(&storage, &services, &clock, &txid).await;
        let stored = word(&storage, &txid).await;
        println!("spend guard on the reorg's open recheck: {guard:?}, stored {stored:?}");
        assert_eq!(guard, Ok(false));
        assert_eq!(stored, open);
        let held = reading(&storage, &services, &txid).await;
        assert_eq!((held.suspect, held.offered()), (true, false));
    }

    /// A lagging service keeps the reorg open until a new header and tip arrive.
    async fn reorg_on_lagging_service_then_tip(
        txid: &str,
        root: &str,
    ) -> (StorageSqlx, MockWalletServices, FixedClock) {
        let (storage, services, clock) = mined_at_900(txid).await;
        let gone = header_with_hash(900, txid, 0).hash;
        deliver(&storage, &services, &clock, 1, reorg_at_900(&gone, txid)).await;
        let open = ("mined".to_string(), Some(900), Some("recheck".to_string()));
        assert_eq!(word(&storage, txid).await, open);
        let row = load_row(&storage, txid).await.unwrap().unwrap();
        assert_eq!(row.chain.len(), 1);
        assert!(matches!(row.chain_events()[0], ChainEvent::Reorg { .. }));
        tip_after_invalidation(&storage, &services, &clock, root).await;
        (storage, services, clock)
    }

    /// #228: the stored word settles with the door when replay clears the mark.
    #[tokio::test]
    async fn a_reorg_on_a_lagging_service_then_a_same_root_tip_settles_the_row() {
        let txid = crate::test_support::fixture_txid(0xd4);
        let (storage, services, clock) = reorg_on_lagging_service_then_tip(&txid, &txid).await;
        let stored = word(&storage, &txid).await;
        println!("a kept reorg after a same-root tip: {stored:?}");
        assert_eq!(stored, ("mined".to_string(), Some(900), None));
        let settled = load_row(&storage, &txid).await.unwrap().unwrap();
        assert!(settled.chain.is_empty());
        let offered = reading(&storage, &services, &txid).await;
        assert!(!offered.suspect && offered.offered());
        assert_eq!(stored.0, offered.word);
        assert_eq!(guard_of(&storage, &services, &clock, &txid).await, Ok(true));
    }

    /// A guard of beta's moved-root behaviour, unchanged by #228.
    #[tokio::test]
    async fn a_reorg_on_a_lagging_service_then_a_moved_root_tip_reads_stale() {
        let txid = crate::test_support::fixture_txid(0xd5);
        let (storage, services, _) =
            reorg_on_lagging_service_then_tip(&txid, &crate::test_support::fixture_txid(0xef))
                .await;
        let stored = word(&storage, &txid).await;
        assert_eq!(
            stored,
            ("stale".to_string(), None, Some("reorg@900".to_string()))
        );
        assert_stale_creator_reading(&storage, &services, &txid).await;
        assert_eq!(word(&storage, &txid).await, stored);
    }

    /// Settling removes the row from the next tip's stored-event selection.
    #[tokio::test]
    async fn a_settled_row_is_not_selected_by_the_next_tip() {
        let txid = crate::test_support::fixture_txid(0xd6);
        let (storage, services, clock) = reorg_on_lagging_service_then_tip(&txid, &txid).await;
        let before = load_row(&storage, &txid).await.unwrap().unwrap();
        assert!(before.chain.is_empty(), "the earlier tip settled the row");
        let before_word = word(&storage, &txid).await;
        let tip = decode_envelope(
            serde_json::json!({
                "v": 1, "kind": "tip", "height": 907, "hash": crate::test_support::fixture_txid(0xd7),
                "time": 1_700_000_000u32,
                "header": event_header(907, &crate::test_support::fixture_txid(0xd7), &crate::test_support::fixture_txid(0xef)),
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let delivered = deliver_chain_event(&storage, &services, &clock, &opts(), 3, tip)
            .await
            .unwrap();
        println!("the next tip after the reorg settled: {delivered:?}");
        assert!(delivered.moved.is_empty());
        let after = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!(after, before);
        assert_eq!(word(&storage, &txid).await, before_word);
    }

    /// A verdict's recheck stays open even when the kept reorg finds the same root.
    #[tokio::test]
    async fn same_root_tips_leave_a_kept_reorg_with_a_stored_verdict_unchanged() {
        let txid = crate::test_support::fixture_txid(0xd8);
        let (storage, services, clock) = mined_at_900(&txid).await;
        let gone = header_with_hash(900, &txid, 0).hash;
        deliver(&storage, &services, &clock, 1, reorg_at_900(&gone, &txid)).await;
        let mut before = load_row(&storage, &txid).await.unwrap().unwrap();
        before.verdict = Some(StoredVerdict::Rejected {
            reason: "rejected".to_string(),
        });
        sqlx::query("UPDATE tracker_states SET verdict = ? WHERE txid = ?")
            .bind(serde_json::to_string(&before.verdict).unwrap())
            .bind(&txid)
            .write_on(&storage)
            .await
            .unwrap();
        let before_word = word(&storage, &txid).await;
        assert_eq!(before.chain_events().len(), 1);
        assert!(matches!(before.chain_events()[0], ChainEvent::Reorg { .. }));
        services.set_header_for_height(header(900, &txid, 1));
        let snapshot = HeaderSnapshot::take(&services, [900]).await;
        let (state, fault) = before.replay(&opts().params(), &snapshot);
        assert_eq!(fault, None);
        assert!(matches!(state.word(), Word::Mined(_)) && !state.suspect());
        assert_eq!(state.reask(), Some(&Reask::Recheck));
        let mut observed = Vec::new();
        for (cursor, height) in [(2, 906), (3, 907)] {
            let tip = header_with_hash(height, &"0b".repeat(32), 1);
            services.set_tip_header(tip.clone());
            let event = decode_envelope(
                serde_json::json!({
                    "v": 1, "kind": "tip", "height": height, "hash": tip.hash,
                    "time": tip.time, "header": event_header(height, &tip.hash, &tip.merkle_root),
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
            let delivered =
                deliver_chain_event(&storage, &services, &clock, &opts(), cursor, event)
                    .await
                    .unwrap();
            let row = load_row(&storage, &txid).await.unwrap().unwrap();
            let stored = word(&storage, &txid).await;
            let chain: Vec<_> = row.chain_events().iter().map(event_kind).collect();
            println!("same-root tip {cursor}: {delivered:?}; word={stored:?}; chain={chain:?}");
            observed.push((delivered, row, stored));
        }
        for (delivered, row, stored) in observed {
            assert!(
                delivered.moved.is_empty(),
                "a verdict's recheck is not settled"
            );
            assert_eq!(stored, before_word);
            assert_eq!(row, before);
        }
    }

    async fn mined_row_at_900(
        txid: &str,
    ) -> (StorageSqlx, MockWalletServices, FixedClock, TrackedRow) {
        let (storage, services, clock) = mined_at_900(txid).await;
        let row = load_row(&storage, txid).await.unwrap().unwrap();
        (storage, services, clock, row)
    }

    async fn invalidated_at_900(txid: &str) -> (StorageSqlx, MockWalletServices, FixedClock) {
        let (storage, services, clock) = mined_at_900(txid).await;
        let gone = header_of(&header(900, txid, 0).to_binary()).unwrap().hash;
        deliver(
            &storage,
            &services,
            &clock,
            1,
            serde_json::json!({ "v": 1, "kind": "invalidated", "blockHash": gone }),
        )
        .await;
        (storage, services, clock)
    }

    async fn tip_after_invalidation(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        clock: &FixedClock,
        root: &str,
    ) {
        services.set_header_for_height(header(900, root, 1));
        let tip = header_with_hash(906, &"0b".repeat(32), 1);
        services.set_tip_header(tip.clone());
        deliver(
            storage,
            services,
            clock,
            2,
            serde_json::json!({
                "v": 1, "kind": "tip", "height": 906, "hash": tip.hash,
                "time": tip.time, "header": event_header(906, &tip.hash, &tip.merkle_root),
            }),
        )
        .await;
    }

    async fn coin_of_tracked_creator(storage: &StorageSqlx, txid: &str) -> i64 {
        let user: i64 = sqlx::query_scalar("SELECT user_id FROM transactions WHERE txid = ?")
            .bind(txid)
            .fetch_one(storage.pool())
            .await
            .unwrap();
        let basket = storage
            .find_or_create_default_basket(user)
            .await
            .unwrap()
            .basket_id;
        sqlx::query(
            "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, \
             txid, type, spendable, change, provided_by, purpose, output_description, created_at, updated_at) \
             SELECT user_id, transaction_id, ?, 0, 1000, X'51', txid, 'P2PKH', 1, 1, 'storage', \
             'change', 'invalidation test', created_at, updated_at FROM transactions WHERE txid = ?",
        )
        .bind(basket)
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
        user
    }

    async fn assess_tracked_coin(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        user: i64,
        own_change: bool,
    ) -> crate::spend_gate::Assessment {
        let gate = crate::spend_gate::GateOptions {
            spend_depth: 1,
            own_change,
            tracker: opts(),
            ..crate::spend_gate::GateOptions::default()
        };
        crate::spend_gate::assess(
            crate::spend_gate::UserCoins::new(storage, user),
            services,
            &gate,
            None,
        )
        .await
        .unwrap()
    }

    async fn assert_stale_creator_reading(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        txid: &str,
    ) {
        let read = reading(storage, services, txid).await;
        assert_eq!(
            (read.word, read.suspect, read.offered(), read.fault),
            ("stale", false, false, None)
        );
    }

    /// #206: the alert cannot re-prove a word with the header it invalidated.
    /// Its mark survives storage, the guard and the gate's assessment; a new
    /// header carrying the same root lets the next tip clear it.
    #[tokio::test]
    async fn an_invalidated_block_holds_its_coin_until_a_tip_rechecks_it() {
        let txid = crate::test_support::fixture_txid(0xf1);
        let (storage, services, clock) = invalidated_at_900(&txid).await;
        let open = ("mined".to_string(), Some(900), Some("recheck".to_string()));
        println!(
            "invalidated with its header still served: {:?}",
            word(&storage, &txid).await
        );
        assert_eq!(word(&storage, &txid).await, open);

        let row = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!(row.chain.len(), 1);
        let held = reading(&storage, &services, &txid).await;
        println!("read_creators after invalidation: {held:?}");
        assert!(
            held.suspect && !held.offered(),
            "the mark survives a reload"
        );
        assert_eq!(held.word, "mined");
        assert!(held.fault.is_none());
        assert_eq!(
            guard_of(&storage, &services, &clock, &txid).await,
            Ok(false)
        );
        assert_eq!(word(&storage, &txid).await, open);

        let user = coin_of_tracked_creator(&storage, &txid).await;
        let held = assess_tracked_coin(&storage, &services, user, true).await;
        println!("assess after invalidation: {held:?}");
        assert!(held.offered.is_empty());
        assert_eq!(held.held.len(), 1);
        assert!(held.held[0].reason.starts_with("suspect: "));
        assert_eq!(word(&storage, &txid).await, open);

        tip_after_invalidation(&storage, &services, &clock, &txid).await;
        assert_eq!(
            word(&storage, &txid).await,
            ("mined".to_string(), Some(900), None)
        );
        let row = load_row(&storage, &txid).await.unwrap().unwrap();
        assert!(row.chain.is_empty());
        let recovered = reading(&storage, &services, &txid).await;
        assert!(!recovered.suspect && recovered.offered());
        let offered = assess_tracked_coin(&storage, &services, user, true).await;
        println!("assess after the new header's tip: {offered:?}");
        assert!(offered.held.is_empty());
        assert_eq!(offered.offered_satoshis(), 1000);
    }

    #[tokio::test]
    async fn an_invalidated_blocks_moved_root_reads_stale_after_the_next_tip() {
        let txid = crate::test_support::fixture_txid(0xf2);
        let (storage, services, clock) = invalidated_at_900(&txid).await;
        tip_after_invalidation(
            &storage,
            &services,
            &clock,
            &crate::test_support::fixture_txid(0xef),
        )
        .await;
        let stale = ("stale".to_string(), None, Some("reorg@900".to_string()));
        println!(
            "invalidated, then a moved root: {:?}",
            word(&storage, &txid).await
        );
        assert_eq!(word(&storage, &txid).await, stale);
        assert_stale_creator_reading(&storage, &services, &txid).await;
        assert_eq!(word(&storage, &txid).await, stale);
    }

    /// #206, the charter's reading: the service already carries another
    /// root when the invalidation arrives. Delivery and the next tick keep
    /// the word stale, its proof and event retained; #162's pending rule
    /// decides whether its coin is offered.
    #[tokio::test]
    async fn an_invalidated_block_whose_root_already_moved_reads_stale_at_delivery() {
        let txid = crate::test_support::fixture_txid(0xf4);
        let (storage, services, clock, before) = mined_row_at_900(&txid).await;
        let gone = header_of(&header(900, &txid, 0).to_binary()).unwrap().hash;
        let event = serde_json::json!({ "v": 1, "kind": "invalidated", "blockHash": gone });
        services.set_header_for_height(header(900, &crate::test_support::fixture_txid(0xef), 1));
        deliver(&storage, &services, &clock, 1, event.clone()).await;

        let stored = word(&storage, &txid).await;
        println!("invalidated after the root already moved: {stored:?}");
        assert_eq!(
            stored,
            ("stale".to_string(), None, Some("reorg@900".to_string()))
        );
        let row = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!(row.bump, before.bump);
        assert_eq!(
            row.chain_events(),
            vec![decode_envelope(event.to_string().as_bytes()).unwrap()]
        );
        assert_stale_creator_reading(&storage, &services, &txid).await;

        tick(&storage, &services, &clock, &opts()).await.unwrap();
        let stored = word(&storage, &txid).await;
        println!("the next tick on the moved root: {stored:?}");
        assert_eq!(
            stored,
            (
                "stale".to_string(),
                None,
                Some("proof_failed@900".to_string())
            )
        );
        let after = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!(after.bump, row.bump);
        assert_eq!(after.chain, row.chain);
        assert_stale_creator_reading(&storage, &services, &txid).await;

        let user = coin_of_tracked_creator(&storage, &txid).await;
        let held = assess_tracked_coin(&storage, &services, user, false).await;
        assert!(held.offered.is_empty());
        assert_eq!(held.held.len(), 1);
        assert_eq!(
            held.held[0].reason,
            "stale: its block left the chain; own change, SPEND_OWN_CHANGE=0"
        );
        let offered = assess_tracked_coin(&storage, &services, user, true).await;
        println!("the stale coin under the own-change rule: {offered:?}");
        assert!(offered.held.is_empty());
        assert_eq!(offered.offered_satoshis(), 1000);
    }

    /// A guard of beta's behaviour, not evidence of the #206 fix: an
    /// unmatched hash names no row, so delivery builds no deactivated set.
    /// The row, proof and offered coin stay untouched. This passes with
    /// the invalidation fix reverted too.
    #[tokio::test]
    async fn an_invalidated_hash_no_row_was_checked_against_changes_nothing() {
        let txid = crate::test_support::fixture_txid(0xf3);
        let (storage, services, clock, before) = mined_row_at_900(&txid).await;
        let before_word = word(&storage, &txid).await;
        let event = ChainEvent::Invalidated {
            block_hash: crate::test_support::fixture_txid(0xff),
        };
        let delivered = deliver_chain_event(&storage, &services, &clock, &opts(), 1, event)
            .await
            .unwrap();
        println!("an unrelated invalidation: {delivered:?}");
        assert!(delivered.moved.is_empty());
        assert_eq!(feed_cursor(&storage).await.unwrap(), 1);
        let after = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!(after, before);
        assert_eq!(word(&storage, &txid).await, before_word);
        let offered = reading(&storage, &services, &txid).await;
        assert_eq!((offered.suspect, offered.offered()), (false, true));
    }

    /// A reorg at 900 whose deactivated header is `hash` with root `root`.
    pub(crate) fn reorg_at_900(hash: &str, root: &str) -> serde_json::Value {
        serde_json::json!({
            "v": 1, "kind": "reorg", "forkHeight": 900, "depth": 1,
            "deactivatedHeaders": [event_header(900, hash, root)],
            "newTip": event_header(901, &crate::test_support::fixture_txid(0xb3), &crate::test_support::fixture_txid(0xee)),
        })
    }

    /// The stored word open, the row's checked header `checked` and its kept
    /// events of `kinds`, and the coin held on `read_creators` and by the
    /// gate's assessment.
    async fn assert_held_with_kept(
        storage: &StorageSqlx,
        services: &MockWalletServices,
        txid: &str,
        checked: &str,
        kinds: &[&str],
    ) {
        let open = ("mined".to_string(), Some(900), Some("recheck".to_string()));
        assert_eq!(word(storage, txid).await, open);
        let stored: Option<String> =
            sqlx::query_scalar("SELECT header_hash FROM tracker_states WHERE txid = ?")
                .bind(txid)
                .fetch_one(storage.pool())
                .await
                .unwrap();
        assert_eq!(stored.as_deref(), Some(checked));
        let row = load_row(storage, txid).await.unwrap().unwrap();
        let kept: Vec<_> = row.chain_events().iter().map(event_kind).collect();
        assert_eq!(kept, kinds);
        let held = reading(storage, services, txid).await;
        println!("read_creators with both deactivated hashes kept: {held:?}");
        assert_eq!(
            (held.word, held.suspect, held.offered(), held.fault),
            ("mined", true, false, None)
        );
        let user = coin_of_tracked_creator(storage, txid).await;
        let assessed = assess_tracked_coin(storage, services, user, true).await;
        assert!(assessed.offered.is_empty());
        assert_eq!(assessed.held.len(), 1);
        assert!(assessed.held[0].reason.starts_with("suspect: "));
        assert_eq!(word(storage, txid).await, open);
    }

    /// #233, the probe: a kept invalidation of the header Y the proof was
    /// checked against, the service still answering Y, then a reorg that
    /// deactivates another header X at 900 (a sibling carrying the same
    /// root). X joins Y at 900 instead of taking its place: the replay checks
    /// the proof against Y, the kept invalidation re-marks the word, Y on the
    /// new branch has no answer, and the coin stays held on delivery, on
    /// `read_creators` and in the gate's assessment.
    #[tokio::test]
    async fn a_reorg_at_a_kept_invalidations_height_keeps_the_invalidation() {
        let txid = crate::test_support::fixture_txid(0xf5);
        let (storage, services, clock) = invalidated_at_900(&txid).await;
        let invalidated = header_with_hash(900, &txid, 0).hash;
        let sibling = header_with_hash(900, &txid, 7).hash;
        deliver(
            &storage,
            &services,
            &clock,
            2,
            reorg_at_900(&sibling, &txid),
        )
        .await;
        println!(
            "a reorg of X at the kept invalidation's height: {:?}",
            word(&storage, &txid).await
        );
        assert_held_with_kept(
            &storage,
            &services,
            &txid,
            &invalidated,
            &["invalidated", "reorg"],
        )
        .await;
    }

    /// #233, the mirror: a row checked against Y keeps a reorg of X at 900
    /// and the service answers X; an invalidation of Y then arrives. Y joins
    /// X: X on the new branch still has no answer, so the kept reorg is not
    /// lifted by the later event's header. The row is seeded as stored (a
    /// delivered reorg of X would store X as its checked header, #228's path).
    #[tokio::test]
    async fn an_invalidation_at_a_kept_reorgs_height_keeps_the_reorg() {
        let txid = crate::test_support::fixture_txid(0xf6);
        let (storage, services, clock) = mined_at_900(&txid).await;
        let checked = header_with_hash(900, &txid, 0).hash;
        let sibling = header_with_hash(900, &txid, 7).hash;
        sqlx::query("UPDATE tracker_states SET chain = ?, reask = 'recheck' WHERE txid = ?")
            .bind(serde_json::json!([reorg_at_900(&sibling, &txid).to_string()]).to_string())
            .bind(&txid)
            .write_on(&storage)
            .await
            .unwrap();
        services.set_header_for_height(header(900, &txid, 7));
        deliver(
            &storage,
            &services,
            &clock,
            1,
            serde_json::json!({ "v": 1, "kind": "invalidated", "blockHash": checked }),
        )
        .await;
        println!(
            "an invalidation of Y at the kept reorg's height: {:?}",
            word(&storage, &txid).await
        );
        assert_held_with_kept(
            &storage,
            &services,
            &txid,
            &checked,
            &["reorg", "invalidated"],
        )
        .await;
    }

    /// #233, `OldBranch`'s invariant: a row whose two kept events deactivate
    /// two hashes at 900 (an invalidation of its own header Y, a reorg of X
    /// carrying another root) replays its stored proof against Y, its stored
    /// `header_hash`, never against X: no root mismatch, the checked header
    /// Y, and the word held by the kept invalidation.
    #[tokio::test]
    async fn two_kept_events_at_one_height_replay_the_proof_against_its_own_header() {
        let txid = crate::test_support::fixture_txid(0xf7);
        let (storage, services, clock) = invalidated_at_900(&txid).await;
        let own = header_with_hash(900, &txid, 0).hash;
        let other = crate::test_support::fixture_txid(0xe7);
        deliver(
            &storage,
            &services,
            &clock,
            2,
            reorg_at_900(&other, &crate::test_support::fixture_txid(0xee)),
        )
        .await;
        let snapshot = HeaderSnapshot::take(&services, [900]).await;
        let row = load_row(&storage, &txid).await.unwrap().unwrap();
        assert_eq!(row.deactivated()[&900].len(), 2);
        let (state, fault) = row.replay(&opts().params(), &snapshot);
        println!("the replay of two deactivated hashes at 900: {fault:?}, {state:?}");
        assert_eq!(fault, None);
        let Word::Mined(mined) = state.word() else {
            panic!("the stored proof no longer replays: {:?}", state.word());
        };
        assert_eq!(mined.checked().header().hash, own);
        assert_eq!(
            (state.suspect(), state.reask()),
            (true, Some(&Reask::Recheck))
        );
        assert_held_with_kept(&storage, &services, &txid, &own, &["invalidated", "reorg"]).await;
    }

    /// #258: settlement records the live header so its invalidation holds the coin.
    async fn assert_settled_header_is_invalidated(
        txid: &str,
        storage: &StorageSqlx,
        services: &MockWalletServices,
        clock: &FixedClock,
        cursor: u64,
    ) {
        let settled = load_row(storage, txid).await.unwrap().unwrap();
        let stored = word(storage, txid).await;
        let new_hash = header_with_hash(900, txid, 1).hash;
        let event = ChainEvent::Invalidated {
            block_hash: new_hash.clone(),
        };
        let delivered = deliver_chain_event(storage, services, clock, &opts(), cursor, event)
            .await
            .unwrap();
        let held = reading(storage, services, txid).await;
        println!(
            "settled header={:?}; chain={:?}; word={stored:?}; new-block invalidation: moved={:?}; offered={}",
            settled.header_hash, settled.chain, delivered.moved, held.offered()
        );
        assert_eq!(settled.header_hash.as_deref(), Some(new_hash.as_str()));
        assert_eq!(stored, ("mined".into(), Some(900), None));
        assert!(settled.chain.is_empty());
        assert_eq!(delivered.moved.len(), 1);
        let moved = &delivered.moved[0];
        assert_eq!((moved.txid.as_str(), moved.word.as_str()), (txid, "mined"));
        assert!(moved.suspect);
        assert_eq!(moved.reask.as_deref(), Some("recheck"));
        assert_held_with_kept(storage, services, txid, &new_hash, &["invalidated"]).await;
    }

    #[tokio::test]
    async fn a_settled_reorg_tracks_the_new_header_and_holds_its_invalidated_coin() {
        let txid = crate::test_support::fixture_txid(0xb4);
        let (storage, services, clock) = reorg_on_lagging_service_then_tip(&txid, &txid).await;
        assert_settled_header_is_invalidated(&txid, &storage, &services, &clock, 3).await;
    }

    #[tokio::test]
    async fn a_settled_invalidation_tracks_the_new_header_and_holds_its_invalidated_coin() {
        let txid = crate::test_support::fixture_txid(0xb5);
        let (storage, services, clock) = invalidated_at_900(&txid).await;
        tip_after_invalidation(&storage, &services, &clock, &txid).await;
        assert_settled_header_is_invalidated(&txid, &storage, &services, &clock, 3).await;
    }

    #[tokio::test]
    async fn an_immediate_settle_tracks_the_new_header_and_holds_its_invalidated_coin() {
        let txid = crate::test_support::fixture_txid(0xb7);
        let (storage, services, clock) = mined_at_900(&txid).await;
        services.set_header_for_height(header(900, &txid, 1));
        let event = ChainEvent::Invalidated {
            block_hash: header_with_hash(900, &txid, 0).hash,
        };
        deliver_chain_event(&storage, &services, &clock, &opts(), 1, event)
            .await
            .unwrap();
        assert_settled_header_is_invalidated(&txid, &storage, &services, &clock, 2).await;
    }

    #[tokio::test]
    async fn plain_mined_without_kept_events_stores_its_checked_header() {
        let txid = crate::test_support::fixture_txid(0xb6);
        let (storage, services, _) = mined_at_900(&txid).await;
        let (row, state) = replay_stored(&storage, &services, &txid).await;
        let Word::Mined(mined) = state.word() else {
            panic!("expected a checked mined word");
        };
        assert!(!state.suspect() && state.reask().is_none() && row.chain.is_empty());
        assert_eq!(
            row.header_hash.as_deref(),
            Some(mined.checked().header().hash.as_str())
        );
        services.set_header_for_height(header(900, &txid, 1));
        let live = HeaderSnapshot::take(&services, [900]).await;
        assert_eq!(settled_header_hash(&state, &live, &row.deactivated()), None);
    }

    /// Two independent stores with identical inputs, including hint timestamps.
    async fn twin_mined_rows_at_900(
        txid: &str,
    ) -> [(StorageSqlx, MockWalletServices, FixedClock); 2] {
        let (storage, services, clock, mut row) = mined_row_at_900(txid).await;
        let (twin, twin_services, _, twin_row) = mined_row_at_900(txid).await;
        // Stored as a change of the twin's own row: its hint, stamped by a
        // later clock read, is replaced and not joined.
        row.loaded = twin_row.loaded;
        let snapshot = HeaderSnapshot::take(&services, [900]).await;
        let (state, fault) = row.replay(&opts().params(), &snapshot);
        assert_eq!(fault, None);
        let view = (&opts().params(), &snapshot);
        store_row(&twin, &row, &state, clock.now(), view)
            .await
            .unwrap();
        [
            (storage, services, FixedClock(clock.now())),
            (twin, twin_services, clock),
        ]
    }

    async fn assert_hash_case_pair<T: std::fmt::Debug + PartialEq>(
        txid: &str,
        mut run: impl std::ops::AsyncFnMut(StorageSqlx, MockWalletServices, FixedClock, bool) -> T,
    ) {
        let [(lower, services, clock), (upper, upper_services, upper_clock)] =
            twin_mined_rows_at_900(txid).await;
        let expected = run(lower, services, clock, false).await;
        let actual = run(upper, upper_services, upper_clock, true).await;
        assert_eq!(actual, expected);
    }

    /// #229: an accepted uppercase alert names the same lowercase stored
    /// header as a lowercase alert, keeps its recheck and holds its coin.
    #[tokio::test]
    async fn an_uppercase_invalidated_alert_matches_the_lowercase_alert() {
        let txid = crate::test_support::fixture_txid(0xfa);
        assert_hash_case_pair(&txid, async |storage, services, clock, uppercase| {
            let gone = header_with_hash(900, &txid, 0).hash;
            let hash = if uppercase {
                gone.to_ascii_uppercase()
            } else {
                gone.clone()
            };
            deliver(
                &storage,
                &services,
                &clock,
                1,
                serde_json::json!({ "v": 1, "kind": "invalidated", "blockHash": hash }),
            )
            .await;
            let stored = word(&storage, &txid).await;
            let row = load_row(&storage, &txid).await.unwrap().unwrap();
            let read = reading(&storage, &services, &txid).await;
            println!(
                "uppercase={uppercase}: {stored:?}, chain {:?}, reading {read:?}",
                row.chain
            );
            assert_eq!(stored, ("mined".into(), Some(900), Some("recheck".into())));
            assert_eq!(
                row.chain_events(),
                vec![ChainEvent::Invalidated { block_hash: gone }]
            );
            assert_eq!(
                (read.suspect, read.offered(), &read.fault),
                (true, false, &None)
            );
            (row, read)
        })
        .await;
    }

    /// #229: delivery normalizes a frozen outpoint before recording it,
    /// so the gate holds the lowercase coin just as for a lowercase event.
    #[tokio::test]
    async fn an_uppercase_frozen_outpoint_is_recorded_lowercase_and_held() {
        let txid = crate::test_support::fixture_txid(0xab);
        assert_hash_case_pair(&txid, async |storage, services, clock, uppercase| {
            let user = coin_of_tracked_creator(&storage, &txid).await;
            let before = load_row(&storage, &txid).await.unwrap().unwrap();
            let offered = assess_tracked_coin(&storage, &services, user, true).await;
            assert_eq!(offered.offered.len(), 1);
            assert!(offered.held.is_empty());
            let event_txid = if uppercase {
                txid.to_ascii_uppercase()
            } else {
                txid.clone()
            };
            deliver(
                &storage,
                &services,
                &clock,
                1,
                serde_json::json!({
                    "v": 1, "kind": "frozen", "outpoint": {"txid": event_txid, "vout": 0},
                }),
            )
            .await;
            let frozen = frozen_outpoints(&storage, user).await.unwrap();
            let gate = assess_tracked_coin(&storage, &services, user, true).await;
            println!(
                "uppercase={uppercase}: frozen {frozen:?}, held {:?}",
                gate.held
            );
            assert_eq!(frozen, std::collections::HashSet::from([(txid.clone(), 0)]));
            assert!(gate.offered.is_empty());
            assert_eq!(gate.held.len(), 1);
            let held = &gate.held[0];
            assert_eq!(held.outpoint, format!("{txid}.0"));
            assert_eq!(
                (held.word.as_str(), held.reason.as_str()),
                ("frozen", "frozen: never offered")
            );
            let row = load_row(&storage, &txid).await.unwrap().unwrap();
            assert_eq!(row, before);
            assert_eq!(feed_cursor(&storage).await.unwrap(), 1);
            (frozen, row, gate.held)
        })
        .await;
    }

    /// #229: a pre-fix row can keep the alert's case. Read-only replay and
    /// a later tip must read that row exactly as they read a lowercase one.
    #[tokio::test]
    async fn an_uppercase_kept_invalidation_matches_lowercase_on_read_and_tip() {
        let txid = crate::test_support::fixture_txid(0xfb);
        assert_hash_case_pair(&txid, async |storage, services, clock, uppercase| {
            let mut hash = header_with_hash(900, &txid, 0).hash;
            if uppercase {
                hash.make_ascii_uppercase();
            }
            let kept = serde_json::json!({ "v": 1, "kind": "invalidated", "blockHash": hash });
            sqlx::query("UPDATE tracker_states SET chain = ?, reask = 'recheck' WHERE txid = ?")
                .bind(serde_json::json!([kept.to_string()]).to_string())
                .bind(&txid)
                .write_on(&storage)
                .await
                .unwrap();
            let before = load_row(&storage, &txid).await.unwrap().unwrap();
            let held = reading(&storage, &services, &txid).await;
            assert_eq!((held.suspect, held.offered()), (true, false));
            assert_eq!(load_row(&storage, &txid).await.unwrap().unwrap(), before);
            let tip = header_with_hash(905, &"0a".repeat(32), 0);
            deliver(
                &storage,
                &services,
                &clock,
                1,
                serde_json::json!({
                    "v": 1, "kind": "tip", "height": 905, "hash": tip.hash,
                    "time": tip.time, "header": event_header(905, &tip.hash, &tip.merkle_root),
                }),
            )
            .await;
            let pending = load_row(&storage, &txid)
                .await
                .unwrap()
                .unwrap()
                .chain_events();
            assert_eq!(pending.len(), 2, "the invalidation and the tip stay kept");
            assert_eq!(reading(&storage, &services, &txid).await, held);
            tip_after_invalidation(&storage, &services, &clock, &txid).await;
            let read = reading(&storage, &services, &txid).await;
            let row = load_row(&storage, &txid).await.unwrap().unwrap();
            assert_eq!(
                word(&storage, &txid).await,
                ("mined".into(), Some(900), None)
            );
            assert!(row.chain.is_empty());
            assert_eq!((read.suspect, read.offered()), (false, true));
            (held, pending, row, read)
        })
        .await;
    }

    /// Every kept event accepts either hash case, including a split key's
    /// hash. Chain work and rung names retain their original spelling.
    #[test]
    fn kept_events_normalize_hash_fields_in_every_arm() {
        let hashes = [
            crate::test_support::fixture_txid(0xab),
            crate::test_support::fixture_txid(0xcd),
            crate::test_support::fixture_txid(0xef),
        ];
        let [hash, root, previous] = &hashes;
        let mut header = event_header(900, hash, root);
        header["previousHash"] = previous.clone().into();
        header["chainWork"] = "AF".repeat(32).into();
        let mut other = header.clone();
        other["hash"] = root.clone().into();
        let key = format!("split:{}", crate::test_support::fixture_txid(0xab));
        let envelopes = [
            serde_json::json!({"v": 1, "kind": "tip", "height": 900, "hash": hash,
                "time": 1_700_000_000u32, "header": header}),
            serde_json::json!({"v": 1, "kind": "fork", "height": 900, "depth": 1,
                "competingTips": [header, other]}),
            serde_json::json!({"v": 1, "kind": "reorg", "forkHeight": 900, "depth": 1,
                "deactivatedHeaders": [header], "newTip": other}),
            serde_json::json!({"v": 1, "kind": "invalidated", "blockHash": hash}),
            serde_json::json!({"v": 1, "kind": "frozen", "outpoint": {"txid": root, "vout": 2}}),
            serde_json::json!({"v": 1, "kind": "tipAge", "seconds": 600, "tip": header}),
            serde_json::json!({"v": 2, "kind": "split", "key": key, "forkHeight": 900,
            "tips": [
                {"hash": hash, "height": 900, "chainWork": "AF".repeat(32), "rungs": ["Rung-A"]},
                {"hash": root, "height": 901, "chainWork": "AF".repeat(32), "rungs": ["Rung-B"]}
            ]}),
            serde_json::json!({"v": 2, "kind": "splitResolved", "key": key, "forkHeight": 900}),
        ];
        for envelope in envelopes {
            let json = envelope.to_string();
            let expected = decode_envelope(json.as_bytes()).unwrap();
            let uppercase = hashes.iter().fold(json, |json, hash| {
                json.replace(hash, &hash.to_ascii_uppercase())
            });
            let row = TrackedRow {
                chain: vec![uppercase],
                ..TrackedRow::new(hash)
            };
            assert_eq!(row.chain_events(), vec![expected]);
        }
    }

    /// #229: the crate's reorg arm selects by height, not by hash. The
    /// host still uses the deactivated hashes and roots for proof replay;
    /// their case must change neither the stored row nor its reading.
    #[tokio::test]
    async fn an_uppercase_reorg_matches_the_lowercase_reorg() {
        let txid = crate::test_support::fixture_txid(0xfc);
        assert_hash_case_pair(&txid, async |storage, services, clock, uppercase| {
            let gone = header_with_hash(900, &txid, 0).hash;
            let case = |s: &str| {
                if uppercase {
                    s.to_ascii_uppercase()
                } else {
                    s.to_string()
                }
            };
            let mut old = event_header(900, &case(&gone), &case(&txid));
            old["previousHash"] = case(&crate::test_support::fixture_txid(0xab)).into();
            let mut tip = event_header(
                901,
                &case(&crate::test_support::fixture_txid(0xb3)),
                &case(&crate::test_support::fixture_txid(0xee)),
            );
            tip["previousHash"] = case(&crate::test_support::fixture_txid(0xcd)).into();
            deliver(
                &storage,
                &services,
                &clock,
                1,
                serde_json::json!({
                    "v": 1, "kind": "reorg", "forkHeight": 900, "depth": 1,
                    "deactivatedHeaders": [old], "newTip": tip,
                }),
            )
            .await;
            let row = load_row(&storage, &txid).await.unwrap().unwrap();
            let read = reading(&storage, &services, &txid).await;
            assert_eq!(
                word(&storage, &txid).await,
                ("mined".into(), Some(900), Some("recheck".into()))
            );
            assert_eq!(row.chain.len(), 1);
            assert!(read.suspect && !read.offered());
            assert!(read.fault.is_none());
            (row, read)
        })
        .await;
    }

    async fn store_open_splits(storage: &StorageSqlx, splits: &serde_json::Value) {
        sqlx::query("INSERT INTO tracker_meta (key, value) VALUES ('open_splits', ?)")
            .bind(splits.to_string())
            .write_on(storage)
            .await
            .unwrap();
    }

    fn split_at(key: &str, height: Height) -> serde_json::Value {
        serde_json::json!({
            "v": 2, "kind": "split", "key": key, "forkHeight": height,
            "tips": [
                {"hash": crate::test_support::fixture_txid(0xa1), "height": height,
                 "chainWork": "AF".repeat(32), "rungs": ["Rung-A"]},
                {"hash": crate::test_support::fixture_txid(0xa2), "height": height,
                 "chainWork": "AF".repeat(32), "rungs": ["Rung-B"]},
            ],
        })
    }

    async fn assert_split_resolution(opens: &[(&str, Height)], resolved: &str, stored: bool) {
        let txid = crate::test_support::fixture_txid(0xad);
        let (storage, services, clock) = mined_at_900(&txid).await;
        let user = coin_of_tracked_creator(&storage, &txid).await;
        if stored {
            let entries: BTreeMap<_, _> = opens.iter().copied().collect();
            store_open_splits(&storage, &serde_json::json!(entries)).await;
        } else {
            for (cursor, (key, height)) in opens.iter().enumerate() {
                deliver(
                    &storage,
                    &services,
                    &clock,
                    cursor as u64 + 1,
                    split_at(key, *height),
                )
                .await;
            }
        }
        assert_eq!(open_split_floor(&storage).await.unwrap(), Some(900));
        assert_eq!(read_open_splits(storage.pool()).await.unwrap().len(), 1);
        let held = assess_tracked_coin(&storage, &services, user, true).await;
        assert_eq!((held.offered.len(), held.held.len()), (0, 1));
        deliver(
            &storage,
            &services,
            &clock,
            opens.len() as u64 + 1,
            serde_json::json!({
                "v": 2, "kind": "splitResolved", "key": resolved, "forkHeight": 900,
            }),
        )
        .await;
        let floor = open_split_floor(&storage).await.unwrap();
        let offered = assess_tracked_coin(&storage, &services, user, true).await;
        println!(
            "stored={stored}, resolved={resolved}: floor={floor:?}, offered={}, held={}",
            offered.offered.len(),
            offered.held.len()
        );
        assert_eq!(floor, None);
        assert_eq!((offered.offered.len(), offered.held.len()), (1, 0));
        assert_eq!(
            word(&storage, &txid).await,
            ("mined".into(), Some(900), None)
        );
    }

    #[tokio::test]
    async fn a_split_opened_uppercase_resolved_lowercase_clears_its_floor_and_offers_its_coin() {
        let upper = format!("split:{}", "AB".repeat(32));
        assert_split_resolution(&[(&upper, 900)], &upper.to_ascii_lowercase(), false).await;
    }

    #[tokio::test]
    async fn a_split_opened_lowercase_resolved_uppercase_clears_its_floor_and_offers_its_coin() {
        let lower = format!("split:{}", "ab".repeat(32));
        let upper = format!("split:{}", "AB".repeat(32));
        assert_split_resolution(&[(&lower, 900)], &upper, false).await;
    }

    #[tokio::test]
    async fn a_stored_uppercase_split_resolved_lowercase_clears_its_floor_and_offers_its_coin() {
        let upper = format!("split:{}", "AB".repeat(32));
        assert_split_resolution(&[(&upper, 900)], &upper.to_ascii_lowercase(), true).await;
    }

    #[tokio::test]
    async fn a_split_resolved_in_the_same_case_clears_its_floor_and_offers_its_coin() {
        for hash in ["ab", "AB"] {
            let key = format!("split:{}", hash.repeat(32));
            assert_split_resolution(&[(&key, 900)], &key, false).await;
        }
    }

    #[tokio::test]
    async fn stored_split_case_variants_keep_the_lower_floor_until_resolved() {
        let upper = format!("split:{}", "AB".repeat(32));
        let lower = upper.to_ascii_lowercase();
        assert_split_resolution(&[(&upper, 900), (&lower, 901)], &lower, true).await;
    }

    #[tokio::test]
    async fn malformed_stored_split_keys_hold_the_open_floor_without_panicking() {
        let txid = crate::test_support::fixture_txid(0xad);
        for key in ["bad", "splité-x"] {
            let (storage, services, clock) = mined_at_900(&txid).await;
            let user = coin_of_tracked_creator(&storage, &txid).await;
            store_open_splits(&storage, &serde_json::json!({ key: 900 })).await;
            println!("reading stored split key {key:?}");
            let floor = open_split_floor(&storage).await.unwrap();
            assert_eq!(floor, Some(900));
            assert_eq!(
                read_open_splits(storage.pool()).await.unwrap(),
                BTreeMap::from([(key.to_string(), 900)])
            );
            let held = assess_tracked_coin(&storage, &services, user, true).await;
            let spendable = spend_guard(&storage, &services, &clock, &opts(), &txid)
                .await
                .unwrap()
                .unwrap();
            println!(
                "key={key:?}: floor={floor:?}, offered={}, held={}, spendable={spendable}",
                held.offered.len(),
                held.held.len()
            );
            assert_eq!((held.offered.len(), held.held.len()), (0, 1));
            assert!(!spendable);
        }
    }

    /// Ruling 7a at the reading: a creator whose proof a reorg took reads
    /// `stale` with no fault (its stored path checks against the header the
    /// reorg deactivated, and the recheck on the new branch is the word, not
    /// a fault; never the header service's), not suspect, its door closed
    /// as for every word but a deep checked `mined`. The door is the rule's:
    /// `hold_reason` offers our own change under `SPEND_OWN_CHANGE=1`.
    #[tokio::test]
    async fn a_stale_creators_reading_has_no_fault_and_its_door_is_the_rules() {
        let txid = crate::test_support::fixture_txid(0xee);
        let (storage, _user) = wallet_storage().await;
        stale_row(&storage, &txid, 900).await;
        let services = MockWalletServices::builder().build();
        services.set_header_for_height(header(900, &crate::test_support::fixture_txid(0x0c), 0));
        services.set_tip_header(header_with_hash(905, &"0a".repeat(32), 0));
        let stale = reading(&storage, &services, &txid).await;
        println!("a stale creator's reading: {stale:?}");
        assert_eq!(
            stale,
            CreatorReading {
                word: "stale",
                depth: 0,
                suspect: false,
                door: false,
                fault: None,
                headers_fault: false,
            }
        );
        let gate = |own_change| crate::spend_gate::GateOptions {
            spend_depth: 1,
            own_change,
            tracker: opts(),
            ..crate::spend_gate::GateOptions::default()
        };
        let hold = |own_change| {
            crate::spend_gate::hold_reason(
                &stale,
                crate::spend_gate::Origin::Made,
                &gate(own_change),
            )
        };
        assert_eq!(hold(true), None);
        assert_eq!(
            hold(false).as_deref(),
            Some("stale: its block left the chain; own change, SPEND_OWN_CHANGE=0")
        );
    }

    #[tokio::test]
    async fn faulted_creator_with_an_invalid_path_uses_only_known_stored_words() {
        let txid = crate::test_support::fixture_txid(0xe4);
        for (stored, expected) in [("stale", "stale"), ("future-word", "built")] {
            let (storage, _user) = wallet_storage().await;
            stale_row(&storage, &txid, 900).await;
            sqlx::query("UPDATE tracker_states SET word = ?, bump = 'not-hex' WHERE txid = ?")
                .bind(stored)
                .bind(&txid)
                .write_on(&storage)
                .await
                .unwrap();
            let services = MockWalletServices::builder().build();
            services.set_tip_header(header_with_hash(905, &"0a".repeat(32), 0));
            let read = reading(&storage, &services, &txid).await;
            println!("stored={stored}: {read:?}");
            assert_eq!(read.word, expected);
            assert!(read.fault.as_deref().unwrap().contains("InvalidProof"));
            assert!(!read.headers_fault && !read.door && !read.suspect);
            assert_eq!(read.depth, 0);
        }
    }

    #[tokio::test]
    async fn faulted_creator_above_the_tip_keeps_its_stored_word_without_a_service_fault() {
        let txid = crate::test_support::fixture_txid(0xe5);
        let (storage, services, _clock) = mined_at_900(&txid).await;
        services.set_tip_header(header_with_hash(899, &"0a".repeat(32), 0));
        let read = reading(&storage, &services, &txid).await;
        println!("header above the tip: {read:?}");
        assert_eq!(read.word, "mined");
        assert_eq!(read.fault.as_deref(), Some("Unavailable(900)"));
        assert!(!read.headers_fault && !read.door && !read.suspect);
        assert_eq!(read.depth, 0);
    }

    #[tokio::test]
    async fn faulted_creator_word_fallback_does_not_apply_to_a_root_mismatch() {
        let txid = crate::test_support::fixture_txid(0xe6);
        let (storage, services, _clock) = mined_at_900(&txid).await;
        services.set_header_for_height(header(900, &crate::test_support::fixture_txid(0x0c), 0));
        let read = reading(&storage, &services, &txid).await;
        println!("root mismatch: {read:?}");
        assert_eq!(
            read.word,
            load_row(&storage, &txid).await.unwrap().unwrap().tier()
        );
        assert_ne!(read.word, "mined");
        assert!(read.fault.is_none());
        assert!(!read.headers_fault && !read.door && !read.suspect);
    }

    /// `CreatorReading::offered` is the answer `read_creators` stored as a
    /// field before (`door && !state.suspect() && !split`) on every kind of
    /// reading it produces: a plain deep creator is offered; a shallow one,
    /// a suspect one, one under an open split with no mark on its row, and
    /// one whose tip could not be read are not. The fault's reading has its
    /// door closed (its replay faults, the stored word is `mined`, unmarked): a
    /// closed door is the guard's answer when it cannot look.
    #[tokio::test]
    async fn the_offered_method_is_the_stored_answer_on_every_kind_of_reading() {
        let txid = crate::test_support::fixture_txid(0xec);
        let (storage, services, _clock) = mined_at_900(&txid).await;
        let plain = reading(&storage, &services, &txid).await;
        let deep_opts = TickOptions {
            spend_depth: 7,
            ..opts()
        };
        let shallow = read_creators(&storage, &services, &deep_opts, &[(txid.clone(), None)])
            .await
            .unwrap()
            .remove(&txid)
            .unwrap();

        let marked = crate::test_support::fixture_txid(0xed);
        let (m_storage, m_services, m_clock) = mined_at_900(&marked).await;
        deliver(&m_storage, &m_services, &m_clock, 1, fork_at(900, &marked)).await;
        let suspect = reading(&m_storage, &m_services, &marked).await;

        store_open_splits(
            &storage,
            &serde_json::json!({ format!("split:{}", crate::test_support::fixture_txid(0x5a)): 900 }),
        )
        .await;
        let split = reading(&storage, &services, &txid).await;
        assert_eq!(
            word(&storage, &txid).await,
            ("mined".to_string(), Some(900), None),
            "the split marks no row: the reading's suspect is the split's"
        );

        services.set_tip_unavailable();
        let fault = reading(&storage, &services, &txid).await;

        for (kind, r, door, suspect, offered) in [
            ("plain", &plain, true, false, true),
            ("shallow", &shallow, false, false, false),
            ("suspect", &suspect, true, true, false),
            ("open split", &split, true, true, false),
            ("fault", &fault, false, false, false),
        ] {
            println!("{kind}: {r:?}, offered() {}", r.offered());
            assert_eq!(
                (r.door, r.suspect, r.offered()),
                (door, suspect, offered),
                "{kind}"
            );
        }
        assert!(plain.fault.is_none() && fault.fault.is_some(), "{fault:?}");
    }

    /// F1 of the stack's coin read (bsv-stack-lean #164): the daemon's
    /// served pass tracks the wallet's creators. An `unproven` creator is
    /// adopted as before; a `completed` creator the toolbox's monitor proved
    /// first is adopted by replaying its stored path against the headers of
    /// the moment: `mined` with its evidence when the header at its height
    /// carries the root, the re-ask `proofFailed` and no word when it does
    /// not. A creator tracked while unproven keeps its row when the toolbox
    /// moves it to `completed`. The toolbox's rows are not written, and the
    /// next pass adopts nothing.
    #[tokio::test]
    async fn the_served_pass_adopts_an_unproven_creator_and_a_proven_completed_one() {
        let (storage, user) = wallet_storage().await;
        let unproven = crate::test_support::fixture_txid(0xd1);
        let earlier = crate::test_support::fixture_txid(0xd2);
        insert_tx(&storage, user, &unproven, "unproven").await;
        insert_tx(&storage, user, &earlier, "unproven").await;
        let services = MockWalletServices::builder().build();
        services.set_tip_header(header_with_hash(960, &"0a".repeat(32), 0));
        let now = Utc::now().timestamp() as u64;
        let pass = crate::broadcast_reconcile::run_served_pass(
            &storage,
            &services,
            &FixedClock(now),
            &opts(),
            None,
            None,
        )
        .await
        .unwrap();
        println!("{}", pass.summary());
        assert_eq!(pass.tracker.adopted, 2);
        assert_eq!(
            stored_word(&storage, &earlier).await.unwrap(),
            Some(("built".to_string(), None, None))
        );

        // The toolbox's monitor proves `earlier` (completed), and two coins
        // arrive already proven: one whose root the header service's
        // header at 900 carries, one whose header at 950 carries another.
        sqlx::query("UPDATE transactions SET status = 'completed' WHERE txid = ?")
            .bind(&earlier)
            .write_on(&storage)
            .await
            .unwrap();
        let checks = crate::test_support::fixture_txid(0xd3);
        let moved = crate::test_support::fixture_txid(0xd4);
        proven_coin(&storage, user, &checks, 900, 3_000).await;
        proven_coin(&storage, user, &moved, 950, 2_000).await;
        services.set_header_for_height(header(900, &checks, 0));
        services.set_header_for_height(header(950, &crate::test_support::fixture_txid(0xee), 0));
        let toolbox_before: Vec<(String, String, Option<i64>)> =
            sqlx::query_as("SELECT txid, status, proven_tx_id FROM transactions ORDER BY txid")
                .fetch_all(storage.pool())
                .await
                .unwrap();

        let pass = crate::broadcast_reconcile::run_served_pass(
            &storage,
            &services,
            &FixedClock(now + 60),
            &opts(),
            None,
            None,
        )
        .await
        .unwrap();
        println!("{}", pass.summary());
        assert_eq!(pass.tracker.adopted_mined, vec![checks.clone()]);
        assert_eq!(pass.tracker.adopted_proof_failed, vec![moved.clone()]);
        assert_eq!(
            stored_word(&storage, &checks).await.unwrap(),
            Some(("mined".to_string(), Some(900), None))
        );
        let row = load_row(&storage, &checks).await.unwrap().unwrap();
        assert_eq!(
            row.bump,
            Some(path_of(&checks, 900)),
            "the evidence is the stored path"
        );
        assert!(!row.built, "a received coin's creator was not built here");
        assert_eq!(
            stored_word(&storage, &moved).await.unwrap(),
            Some((
                "unknown".to_string(),
                None,
                Some("proof_failed@950".to_string())
            ))
        );
        assert_eq!(
            stored_word(&storage, &earlier).await.unwrap(),
            Some(("built".to_string(), None, None)),
            "a creator tracked while unproven keeps its row"
        );
        let toolbox_after: Vec<(String, String, Option<i64>)> =
            sqlx::query_as("SELECT txid, status, proven_tx_id FROM transactions ORDER BY txid")
                .fetch_all(storage.pool())
                .await
                .unwrap();
        assert_eq!(
            toolbox_after, toolbox_before,
            "no write to the toolbox's rows"
        );
        assert_eq!(services.call_count("get_merkle_path"), 0);

        let pass = crate::broadcast_reconcile::run_served_pass(
            &storage,
            &services,
            &FixedClock(now + 120),
            &opts(),
            None,
            None,
        )
        .await
        .unwrap();
        println!("{}", pass.summary());
        assert!(pass.tracker.adopted_mined.is_empty());
        assert!(pass.tracker.adopted_proof_failed.is_empty());
    }
}
