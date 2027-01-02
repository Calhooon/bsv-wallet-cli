//! The spend guard on the binary's real coin selection (bsv-wallet-cli #28,
//! 0.10.0): which of the wallet's coins the toolbox's `createAction` may
//! allocate.
//!
//! The toolbox chooses the funding coins itself, inside its own store
//! transaction (`allocate_change_input`: a change output of the default
//! basket, unspent, its transaction `completed` or `unproven`). Like the
//! reference it allocates unproven change (`[SRC]` ts-stack `edf6e03`
//! `wallet-toolbox/src/storage/StorageKnex.ts:2222-2231`: `completed`,
//! `unproven`, and `sending` unless excluded), whoever made the coin, and
//! reads no depth. The stack's wallet charter (bsv-stack-lean
//! `docs/charters/wallet.md` section 2, rulings of 2026-10-12;
//! `lean/Wallet.lean` `offerable`, `ruleFor`, `guardDepth`) departs from it,
//! and this gate applies the departure. A coin is offered when, in this
//! order:
//!
//! 1. its creator's tracker word is `mined(h)`, our header at `h` carries
//!    the checked root now, the creator is not marked suspect (a fork or a
//!    split at or below `h`, read as the tracker left it: the guard never
//!    clears the mark, #164), and the block is `SPEND_DEPTH` deep (the tip
//!    is 1). **R3 (b)**: the depth is the host's parameter, 1 the floor
//!    ([`crate::tracker_host::read_creators`], the 0.9.0 `spend_guard` run
//!    over many creators at once); or
//! 2. its creator's word claims nothing about the chain (`pending`:
//!    `unknown`, `built`, `announced`, `seen`), the creator is an action of
//!    ours (`made`: change of a transaction this wallet created and signed),
//!    and the config names the rule, `SPEND_OWN_CHANGE` (default `1` for
//!    this host; `0` turns it off). **R1 (b)**: the one rule a host may name
//!    is for its own `made` change (`Rules .made`); a received coin
//!    (`internalizeAction`, any counterparty's payment) with no proof is
//!    never offered by a host setting (`ruleFor` reads no `received` arm
//!    host-wide); or
//! 3. its creator's word is `pending`, the coin was received, and the wallet
//!    library takes it. **The library judges such a coin, not this gate**
//!    (#746): below a node's word no action reaches it, named or not
//!    (`PaymentHeld`), and from that word on a pick takes it under the
//!    action's word alone. The gate hands the library the coin, and the
//!    caller's word as the library's own label (`action_rule_labels`), and the
//!    door carries its answer back. The action names the word at the door:
//!    `allowPending: "received"` on the served `/createAction`,
//!    `--allow-pending received` on `send`, `drain`, `split` and `gift-send`
//!    ([`GateOptions::allow_received`]). **R1 (d)**
//!    (the owner's ruling of 2026-10-18 00:1xZ; `lean/Wallet.lean`
//!    `receivedPending`, `ruleFor`): the word is the action's, never a
//!    host setting, and there is no environment variable for it.
//!    The body of every such coin was checked at internalize: the toolbox
//!    refuses an incomplete ancestry and checks every merkle root the BEEF
//!    carries against the header service in Strict mode
//!    (bsv-wallet-toolbox-rs 0.8.0 `storage/sqlx/internalize_action.rs`
//!    96-119), and `fund` refuses an invalid BEEF; so the one trusted word
//!    is the sender's broadcast. The action carries the word as a label,
//!    [`RECEIVED_PENDING_LABEL`], appended to its labels before the door, so
//!    the toolbox writes it inside the action's one transaction (a
//!    deferred-signing template keeps it when `signAction` signs it); shown
//!    by `actions` and `/listActions` as `underRule`. The word also passes
//!    the toolbox's [`TOOLBOX_RECEIVED_LABEL`], alone or, for a scoped word,
//!    once for each payment it names a coin of, without which its selection
//!    passes over a received coin whose transaction it does not hold as
//!    `completed`. Without the word the gate hands over neither, and a coin
//!    offered by 1. above whose transaction the toolbox has not completed
//!    yet waits as `RECEIVED_TAKE` says ([`for_the_library`]). A 0.15 store's
//!    records (`spend_gate_actions`, by txid or by reference) keep
//!    answering; nothing writes them from 0.16.
//!
//! A coin whose creator is `stale` (its proof's block left the chain, the
//! transaction confirming again) ranks as `seen` at the door, offered under
//! rule 2 or 3 as a `pending` creator's coin is and never with no rule (the
//! owner's ruling 7a of 2026-10-20, `lean/Wallet.lean` `doorWord`,
//! `stale_ranks_as_seen`). A coin whose creator is `rejected`, `conflicted`
//! or `abandoned` is never offered. Nor is our own coin whose creator's
//! lineage is dead, by any rule or word and whatever the creator's own
//! word, mined included: an input of the creator, or of an ancestor of ours
//! on the walk, was created by an action of this wallet, made or received,
//! whose word is dead, a held proof that checks reading mined for the walk
//! as for the door (the owner's lineage ruling of 2026-10-22,
//! `lean/Wallet.lean` `deadLineage`; held `dead lineage: ancestor <txid>
//! <word>` after the door, in the Lean's clause order;
//! [`lineage_candidates`], one read of the store per call, a dead word
//! beside a proof read only when one of its heirs is an eligible creator
//! of the call (for the allocation every eligible creator, later lazy
//! batches included; for the named door the eligible named creators), with
//! the creators in the gate's one reading and its one retry, then
//! [`Lineage::dead`]; the CLI's walk until the toolbox's
//! lands, toolbox #42). A coin an action of ours holds is the toolbox's
//! lock (`spent_by`) and is never a candidate. A frozen coin (the feed's
//! `frozen` event, recorded in `frozen_outpoints` by
//! [`crate::tracker_host::deliver_chain_event`]) is never offered, rule or
//! no rule (R6: never cleared here). A coin the store marks not spendable
//! with no action of ours spending it (`spendable = 0`, `spent_by` empty:
//! the relinquished record `reconcile-outputs` writes, the charter's
//! `lost(c)`) is the library's to pass over or refuse (#746), but in a payment
//! already made that a `sendWith` names: there it is held `lost`. A refusal for
//! funds still lists it ([`marked`]), once the library has answered, and each
//! received coin the library passes over, with the library's own sentence
//! ([`waiting`]).
//!
//! The gate itself still holds a received coin not proven yet, without the
//! word, in the places the library does not judge it ([`beyond_the_word`]):
//! outside a scoped word, in a payment already made that a `sendWith` sends,
//! where the library's record reads proven while our headers do not, and a
//! coin named in `inputs` that is no change of ours (a basket insertion).
//!
//! Coins a caller names (`createAction`'s `inputs`) pass the same per-coin judgment ([`assess_named`]); a named coin
//! the gate would hold refuses the action with the same `held[]` listing
//! (the charter's `onCreate`: every input offerable). Its record is read
//! before its creator (#197, #219): frozen, spent by, then the unspendable
//! record (`spendable = 0`, no spender): held by its creator's status, `its
//! transaction is <status>: not spendable until it is sent`. On `completed` or
//! `unproven` it is held for a `sendWith` alone (`lost: the store marks it not
//! spendable`), as a failed creator's coin is (`its transaction is failed:
//! never offered`), else the library refuses either.
//! A nosend coin is held even when its flag is 1. Other live
//! coins whose flag is 1 read their creator: made change under `SPEND_OWN_CHANGE`, and a received
//! coin not proven yet goes to the library. Toolbox 0.14
//! leaves a `noSend` action's output flags set; its status still holds them;
//! a `noSend` output named as an input is held `nosend` until its payment is
//! sent (`sendWith`, [`send_with`]). Every named hold is served as
//! `403 INPUT_NOT_OFFERED`; the scoped word keeps its earlier domain check
//! and its own 400. The tests separate the Lean's segment, where both
//! doors agree, from that scoped domain. A named outpoint that
//! is not a coin of this wallet is the toolbox's to answer (#746): it takes
//! the caller's own input whose transaction its `inputBEEF` carries whole (a
//! covenant, a puzzle), checks the BEEF and the caller's signer fields, and
//! refuses any other, nothing written; the door carries its refusal.
//!
//! # The shape: the offer
//!
//! The gate names the coins it offers and the toolbox allocates from those
//! only: one call, `Wallet::create_action_offering(args, originator,
//! offered)` (bsv-wallet-toolbox-rs 0.11.0; bsv-wallet-cli #44 beside
//! bsv-low #828). The toolbox's pre-check picks within the offer and its one
//! `BEGIN IMMEDIATE` transaction locks within it, so a coin outside it is
//! never allocated, under concurrency too, and the gate writes nothing
//! around the door: no hold before it, no restore after it (0.15 marked
//! every coin it did not offer `change = 0` for the call and restored it
//! after, a write after the broadcast; LOW's finding). The one leftover is
//! [`heal_holds`] for the holds a 0.15 process left behind: run once at
//! `daemon` and `serve` start (retried on the next served request when it
//! failed), and before the gate in `send`, `drain`, `split` and `gift-send`
//! when a hold is there ([`heal_if_held`]).
//!
//! The coins are read in the toolbox's own preference (completed first, then
//! the largest), a batch of creators at a time, until the coins offered
//! cover the outputs with a margin; the coins not read are not offered. Only
//! when the toolbox then finds no funds (or draws `Unspendable coin:`, a
//! coin offered it cannot carry) is every coin read, and the call run once
//! more; if that fails for funds, the refusal lists every coin held
//! back ([`Refusal`]). Nothing is fetched but the header service's tip and
//! headers: no chain scan, no explorer. The tip is asked at each read; the
//! headers are asked for together, and one this process was answered before is
//! not asked again while the header service's own chain says it still stands
//! ([`crate::tracker_host::HeaderMemory`], #788).
//!
//! # The word's scope (#63, 0.18.0)
//!
//! The word may name the coins it reaches: `allowPending: {"received":
//! ["txid:vout", ...]}` on the served `/createAction`, `--allow-pending
//! received --coin txid:vout` (repeatable) on the commands
//! ([`AllowPending::ReceivedOnly`]). Only the named received coins are
//! offered under it; every other received unproven coin is held as without
//! the word: `received, no proof; not named under allowPending: received`,
//! or `stale: its block left the chain; received, confirming again; not
//! named under allowPending: received` for a stale received coin
//! ([`NOT_NAMED_HINT`]). A named coin that is not a received coin this
//! wallet could spend (not ours, own change, consumed by another action, a
//! nosend) refuses the action before the door, naming it
//! ([`GateError::Scope`]). The scope narrows what the word reaches and
//! never widens it; the string form `"received"` stays every received coin.
//! The refusal says why, but to an origin whose call asks no spending power
//! (its outputs sum to 0, or it only sends) it says only which coin.
//!
//! # The header service's fault (#59, 0.18.0)
//!
//! A coin whose creator the gate could not check because the header service
//! did not answer (its tip or a header the check needs: a transport fault,
//! an outage) is held "headers unavailable: <the service's error>", and the
//! hold is marked as the service's ([`HeldCoin::headers_fault`]). Such a
//! hold is no verdict about the wallet: the gate reads those creators once
//! more after [`HEADER_RETRY_PAUSE`], once per gated call, and when the
//! coins still held on the fault could have covered the action (with what
//! was offered, the outputs' sum at least), the answer is "could not
//! verify now" ([`Refusal::headers_fault`], code `HEADERS_UNAVAILABLE`, the
//! route's 503 with `Retry-After`), never `INSUFFICIENT_FUNDS`. A shortfall
//! the faulted coins could not have covered is the funds' refusal as
//! before. A named input held on the fault alone is the same answer.

// A sum, a height or an output number that does not fit is refused or read as nothing, never
// wrapped (#751).
#![deny(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context, Result};
use bsv_sdk::wallet::{CreateActionArgs, CreateActionResult};
use bsv_tracker::Height;
use bsv_wallet_toolbox::wallet::normalize_label;
use bsv_wallet_toolbox::{StorageSqlx, Wallet, WalletServices};
use serde::Serialize;
use sqlx::{sqlite::SqliteRow, QueryBuilder, Row, Sqlite};

use crate::server::error::Kind;
use crate::tracker_host::{read_creators, CreatorReading, TickOptions};
use bsv_sdk::WalletRefusalClass;

/// The outputs of one authenticated user. A gate read requires this scope;
/// an outpoint belonging only to another user is absent from it.
#[derive(Clone, Copy)]
pub struct UserCoins<'a> {
    storage: &'a StorageSqlx,
    user_id: i64,
}

impl<'a> UserCoins<'a> {
    /// Bind the store to its authenticated user's id.
    #[must_use]
    pub fn new(storage: &'a StorageSqlx, user_id: i64) -> Self {
        Self { storage, user_id }
    }

    /// Resolve the same user that `Wallet::new` puts in its storage auth.
    /// The toolbox keeps that id private, but exposes the identity key.
    ///
    /// # Errors
    /// Returns an error if the user cannot be read or is absent.
    pub async fn from_wallet<V: WalletServices + Send + Sync + 'static>(
        wallet: &'a Wallet<StorageSqlx, V>,
    ) -> Result<Self> {
        let storage = wallet.storage();
        let user = storage
            .find_user(wallet.identity_key())
            .await?
            .context("spend gate: wallet user is absent from storage")?;
        Ok(Self::new(storage, user.user_id))
    }

    /// The authenticated user's id, for a gate read keyed by the action's
    /// user (the rule labels, [`action_rules`]).
    #[must_use]
    pub fn user_id(self) -> i64 {
        self.user_id
    }

    /// The shared read for named inputs, scope, offers and locks.
    /// Every caller adds its selection after the mandatory owner filter.
    fn query(self) -> QueryBuilder<Sqlite> {
        let mut query = QueryBuilder::new(
            "SELECT o.output_id, t.txid, o.vout, o.satoshis, o.spent_by, o.spendable, \
                    o.change, t.is_outgoing, t.status, b.name AS basket, \
                    CAST((julianday('now') - julianday(o.created_at)) * 1440 AS INTEGER) AS age, \
                    COALESCE(s.txid, s.reference) AS holder, s.status AS spender_status, \
                    (COALESCE(o.purpose, '') = 'receive' AND t.is_outgoing = 0 \
                     AND t.status IN ('unproven', 'sending')) AS librarys, \
                    p.merkle_path, o.locking_script, o.derivation_prefix, \
                    o.derivation_suffix, o.sender_identity_key \
             FROM outputs o \
             JOIN transactions t ON o.transaction_id = t.transaction_id \
             LEFT JOIN output_baskets b ON o.basket_id = b.basket_id \
             LEFT JOIN transactions s ON o.spent_by = s.transaction_id \
             LEFT JOIN proven_txs p ON p.txid = t.txid \
             WHERE o.user_id = ",
        );
        query.push_bind(self.user_id);
        query
    }

    /// Look up an outpoint only among this user's outputs. The transaction is
    /// found by its txid's index, in either case, never by a scan (#757).
    pub(crate) async fn outpoint(self, txid: &str, vout: u32) -> Result<Option<SqliteRow>> {
        Ok(self
            .query()
            .push(" AND t.txid IN (")
            .push_bind(txid.to_ascii_lowercase())
            .push(", ")
            .push_bind(txid.to_ascii_uppercase())
            .push(")")
            .push(" AND o.vout = ")
            .push_bind(i64::from(vout))
            .build()
            .fetch_optional(self.storage.pool())
            .await?)
    }
}

mod from;
mod waiting;
pub use from::{create_action_from, from_satoshis};
mod pre_genesis;
pub mod send_with;
pub use pre_genesis::{
    pre_genesis_coins, pre_genesis_coins_for, GenesisHolder, PreGenesisCoin, PRE_GENESIS_WHY,
    SELF_SEND_PRE_GENESIS_WHY,
};

mod lineage;
pub use lineage::{join_pairs, lineage_candidates, DeadAncestor, Lineage, Pair, DEAD_LINEAGE};

/// `SPEND_OWN_CHANGE` when unset: this host chains payments, so its own
/// change is offered before it is mined (R1 (b)).
pub const DEFAULT_SPEND_OWN_CHANGE: bool = true;
/// Creators read per batch while the offered coins do not yet cover.
const BATCH: usize = 32;
/// Satoshis read beyond the outputs before the lazy read stops (fees).
const FEE_MARGIN: u64 = 10_000;
/// The most coins one offer names. The toolbox binds every offered output
/// id, with the coins other calls in flight hold and the coins it skips, as
/// variables of one statement (`create_action.rs` `AND o.output_id IN
/// (...)`), and SQLite refuses a statement past its bound-variable limit
/// (`SQLITE_MAX_VARIABLE_NUMBER`, 32766 since 3.32.0). Half of it leaves the
/// other half for the reservations and the skips. Past the cap the largest
/// coins by value are offered and the rest are left unread: a transaction
/// this many inputs wide is past any fee or size a host would pay, so a
/// shortfall the largest 16384 coins cannot cover is the funds' refusal.
pub const OFFER_CAP: usize = 16_384;
/// R1 (d)'s rule, by the ruling's name (`lean/Wallet.lean`
/// `receivedPending`), as recorded on an action that named it.
pub const RECEIVED_PENDING: &str = "received-pending";
/// R1 (d)'s rule as the action's label: the toolbox writes it with the
/// action, in its one transaction (bsv-wallet-cli #44). The host writes
/// nothing about the rule after the door.
pub const RECEIVED_PENDING_LABEL: &str = "spend-gate:received-pending";

/// The label of each coin a scoped word named (#63) is this, a colon and
/// `<txid>.<vout>`: beside [`RECEIVED_PENDING_LABEL`], it keeps the action's
/// word whole, so a later send of it (#147) admits no coin its own word did
/// not ([`AllowPending::of_labels`]).
pub const RECEIVED_COIN_LABEL: &str = "spend-gate:received";

/// The coin the label `label` names, as the gate writes it, if it is a
/// [`RECEIVED_COIN_LABEL`]'s.
fn coin_of_label(label: &str) -> Option<&str> {
    let (rule, coin) = label.rsplit_once(':')?;
    (rule == RECEIVED_COIN_LABEL).then_some(coin)
}
/// The wallet library's word for its received rule (#169): alone, for the
/// whole action; followed by a colon and a txid, for that one payment.
pub const TOOLBOX_RECEIVED_LABEL: &str = "underReceivedRule";
/// The door's one value for `allowPending`.
pub const ALLOW_PENDING_RECEIVED: &str = "received";
/// Appended to a held received `pending` coin's reason: what would offer it.
pub const ALLOW_PENDING_HINT: &str = "offered under allowPending: received";
/// Appended to a held received `pending` coin's reason when the action's
/// word is scoped and does not name it (#63).
pub const NOT_NAMED_HINT: &str = "not named under allowPending: received";
/// The pause before the one re-read of the creators the header service did
/// not answer for (#59): the blink seen on the 0.17.1 gate and on LOW's
/// vultr funder lasted about two seconds.
pub const HEADER_RETRY_PAUSE: Duration = Duration::from_secs(2);
/// The route's `Retry-After` on `HEADERS_UNAVAILABLE`, in seconds.
pub const HEADERS_RETRY_AFTER_SECS: u64 = 2;
/// The refusal's code when the header service's fault held the coins that
/// could have covered the action (#59).
pub const HEADERS_UNAVAILABLE: &str = Kind::HeadersUnavailable.code();
/// The reason prefix of a coin held on the header service's fault.
const HEADERS_UNAVAILABLE_PREFIX: &str = "headers unavailable: ";
/// The refusal's toolbox line when a coin a caller named is held.
pub const NAMED_INPUT_REFUSED: &str = "an input the spend guard does not offer";

/// The gate's two settings, and the tracker's parameters its reads run
/// under.
#[derive(Debug, Clone)]
pub struct GateOptions {
    /// `SPEND_DEPTH`, floor 1 (R3 (b)).
    pub spend_depth: Height,
    /// `SPEND_OWN_CHANGE` (R1 (b)): offer our own `made` change whose
    /// creator's word is `pending`.
    pub own_change: bool,
    /// R1 (d): this one action's word at the door ([`AllowPending`]).
    /// Never read from the configuration; off unless the caller says so.
    pub allow_pending: AllowPending,
    /// Who asks (#147): a `sendWith` sends only what its caller prepared.
    pub sender: send_with::Sender,
    /// The tracker's parameters (`TRACKER_AGE_SECS`, `TRACKER_MAX_ASKS`)
    /// the gate's reads of the creators run under.
    pub tracker: TickOptions,
    /// The pause before the one re-read of the creators the header service
    /// did not answer for: [`HEADER_RETRY_PAUSE`], never configured; a test
    /// sets it short (#506).
    pub header_retry_pause: Duration,
    /// The hold of `split` and of a `send` to the wallet's own address
    /// alone (#634): coins [`pre_genesis_coins_for`] names, held with their
    /// reason and [`HeldCoin::before_genesis`]. Empty for every other
    /// command, whose offer it never changes.
    pub genesis_hold: Vec<PreGenesisCoin>,
    /// The daemon's feed pulled at use (#618): set when its served pass is
    /// off (`BROADCAST_RECONCILE=0`), so the served `createAction`'s gate,
    /// about to read its creators, begins one page read of the header
    /// service's feed and waits for it the act's deadline at most, once a
    /// pass's interval at most ([`crate::chain_feed::FeedAtUse`]). `None`
    /// for `serve`, every command, and a daemon whose pass pulls the feed.
    pub feed_at_use: Option<std::sync::Arc<crate::chain_feed::FeedAtUse>>,
}

impl Default for GateOptions {
    fn default() -> Self {
        Self {
            spend_depth: crate::tracker_host::DEFAULT_SPEND_DEPTH,
            own_change: DEFAULT_SPEND_OWN_CHANGE,
            allow_pending: AllowPending::Off,
            sender: send_with::Sender::Owner,
            tracker: TickOptions::default(),
            header_retry_pause: HEADER_RETRY_PAUSE,
            genesis_hold: Vec::new(),
            feed_at_use: None,
        }
    }
}

/// The word test: on only for the one value `"received"`. The commands'
/// `--allow-pending` takes no other (clap's value parser); the served door
/// refuses any other value before this ([`AllowPending::from_json`]).
pub fn allow_pending(word: Option<&str>) -> bool {
    word == Some(ALLOW_PENDING_RECEIVED)
}

/// The refusal of an `allowPending` value that is not a word of this
/// wallet: the value as sent (at most 64 bytes of it; the body has no cap at
/// this door), then the words.
fn not_a_word(value: &serde_json::Value) -> String {
    let mut shown = value.to_string();
    if shown.len() > 64 {
        let mut end = 64;
        while !shown.is_char_boundary(end) {
            end -= 1;
        }
        shown.truncate(end);
        shown.push_str("...");
    }
    format!(
        "allowPending: {shown} is not a word of this wallet; the words are \"{ALLOW_PENDING_RECEIVED}\" \
         and {{\"{ALLOW_PENDING_RECEIVED}\": [\"txid:vout\", ...]}}"
    )
}

/// R1 (d)'s word at the door, as one action names it: off, every received
/// unproven coin, or only the named received coins (#63).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AllowPending {
    /// No received unproven coin is offered.
    #[default]
    Off,
    /// `allowPending: "received"`, `--allow-pending received`: every
    /// received unproven coin of the wallet is offered.
    Received,
    /// `allowPending: {"received": ["txid:vout", ...]}`, `--allow-pending
    /// received --coin txid:vout` (repeatable): only the named received
    /// coins are offered under the word; every other received unproven coin
    /// is held as without it. Never empty (an empty list is [`Self::Off`]);
    /// sorted, no repeats; txids lowercased.
    ReceivedOnly(Vec<(String, u32)>),
}

impl AllowPending {
    /// The word is on for this action: the action carries its label.
    pub fn is_on(&self) -> bool {
        !matches!(self, Self::Off)
    }

    /// The word reaches the received coin `txid:vout`.
    pub fn reaches(&self, txid: &str, vout: u32) -> bool {
        match self {
            Self::Off => false,
            Self::Received => true,
            Self::ReceivedOnly(coins) => coins.iter().any(|(t, v)| t == txid && *v == vout),
        }
    }

    /// The word an action was made under, by the labels it carries: the
    /// record [`action_rule_labels`] wrote, or the library's own label where
    /// it spent a received coin with no word. A prepared payment is sent as it
    /// was built, so either admits the coins it holds.
    pub(crate) fn of_labels<'a>(labels: impl IntoIterator<Item = &'a str>) -> Self {
        let library = normalize_label(TOOLBOX_RECEIVED_LABEL);
        let (mut on, mut coins) = (false, Vec::new());
        for label in labels {
            on |= label == RECEIVED_PENDING_LABEL || label == library;
            let coin = coin_of_label(label).and_then(|coin| coin.rsplit_once('.'));
            if let Some((txid, vout)) = coin {
                coins.extend(vout.parse().ok().map(|vout| (txid.to_string(), vout)));
            }
        }
        coins.sort();
        match (on, coins.is_empty()) {
            (false, _) => Self::Off,
            (true, true) => Self::Received,
            (true, false) => Self::ReceivedOnly(coins),
        }
    }

    /// This word and `other` together: a coin either reaches.
    pub(crate) fn and(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Received, _) | (_, Self::Received) => Self::Received,
            (Self::Off, word) | (word, Self::Off) => word.clone(),
            (Self::ReceivedOnly(a), Self::ReceivedOnly(b)) => {
                let mut coins = [a.as_slice(), b].concat();
                coins.sort();
                coins.dedup();
                Self::ReceivedOnly(coins)
            }
        }
    }

    /// The coins a scoped word names; none for the other two.
    pub fn named(&self) -> &[(String, u32)] {
        match self {
            Self::ReceivedOnly(coins) => coins,
            _ => &[],
        }
    }

    /// The served `/createAction`'s `allowPending`: absent (or `null`) is
    /// off; the string `"received"` is every received coin; an object
    /// `{"received": ["txid:vout", ...]}` is the scope (an empty list is
    /// off); an object of another shape, or an outpoint that does not
    /// parse, is the caller's error. Any other value, another string
    /// included, is the caller's error naming the words (#122 item 7: it
    /// was quietly off through 0.19.0-beta.4, while a wrong coin in the
    /// scoped form was refused).
    pub fn from_json(value: Option<&serde_json::Value>) -> std::result::Result<Self, String> {
        const SHAPE: &str = "allowPending: an object is {\"received\": [\"txid:vout\", ...]}";
        match value {
            None => Ok(Self::Off),
            Some(serde_json::Value::String(word)) if allow_pending(Some(word)) => {
                Ok(Self::Received)
            }
            Some(serde_json::Value::Object(map)) => {
                if map.len() != 1 {
                    return Err(SHAPE.to_string());
                }
                let Some(items) = map.get(ALLOW_PENDING_RECEIVED).and_then(|v| v.as_array()) else {
                    return Err(SHAPE.to_string());
                };
                let mut coins = Vec::with_capacity(items.len());
                for item in items {
                    let Some(text) = item.as_str() else {
                        return Err(SHAPE.to_string());
                    };
                    coins.push(parse_outpoint(text)?);
                }
                Ok(Self::scoped(coins))
            }
            Some(other) => Err(not_a_word(other)),
        }
    }

    /// A command's `--allow-pending <WORD>` with its `--coin <TXID:VOUT>`s:
    /// the word alone is every received coin; with coins, only those; a
    /// coin without the word is the caller's error.
    pub fn from_cli(word: Option<&str>, coins: &[String]) -> std::result::Result<Self, String> {
        if !allow_pending(word) {
            if coins.is_empty() {
                return Ok(Self::Off);
            }
            return Err(
                "--coin names a coin under --allow-pending received, which is not given"
                    .to_string(),
            );
        }
        if coins.is_empty() {
            return Ok(Self::Received);
        }
        let coins = coins
            .iter()
            .map(|c| parse_outpoint(c))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(Self::scoped(coins))
    }

    fn scoped(mut coins: Vec<(String, u32)>) -> Self {
        coins.sort();
        coins.dedup();
        if coins.is_empty() {
            Self::Off
        } else {
            Self::ReceivedOnly(coins)
        }
    }
}

/// An outpoint as a caller writes it, `txid:vout` (or `txid.vout`, as the
/// listings print one): the txid 64 hex characters, lowercased here.
pub fn parse_outpoint(text: &str) -> std::result::Result<(String, u32), String> {
    let text = text.trim();
    let Some((txid, vout)) = text.rsplit_once([':', '.']) else {
        return Err(format!("{text:?} is not an outpoint (txid:vout)"));
    };
    if txid.len() != 64 || !txid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "{text:?} is not an outpoint: the txid is not 64 hex characters"
        ));
    }
    let vout: u32 = vout
        .parse()
        .map_err(|_| format!("{text:?} is not an outpoint: the vout is not a number"))?;
    Ok((txid.to_ascii_lowercase(), vout))
}

impl GateOptions {
    /// `SPEND_DEPTH` and `SPEND_OWN_CHANGE` (`0`, `false`, `no`, `off` turn
    /// it off; anything else, or unset, leaves it on), as the configuration
    /// read them at start: built once, by the server at its start or by a
    /// command, never per spend.
    #[must_use]
    pub fn from_config(config: &crate::config::Config) -> Self {
        let tracker = TickOptions::from_config(config);
        Self {
            spend_depth: tracker.spend_depth,
            own_change: config.host.spend_own_change,
            allow_pending: AllowPending::Off,
            sender: send_with::Sender::Owner,
            tracker,
            header_retry_pause: HEADER_RETRY_PAUSE,
            genesis_hold: Vec::new(),
            feed_at_use: None,
        }
    }

    /// These settings, with the action's word for R1 (d): every received
    /// coin, or none.
    pub fn with_allow_received(mut self, allow: bool) -> Self {
        self.allow_pending = if allow {
            AllowPending::Received
        } else {
            AllowPending::Off
        };
        self
    }

    /// These settings, with the action's word for R1 (d) as given (#63).
    pub fn with_allow_pending(mut self, word: AllowPending) -> Self {
        self.allow_pending = word;
        self
    }

    /// These settings, for a call of `sender` (#147).
    #[must_use]
    pub fn with_sender(mut self, sender: send_with::Sender) -> Self {
        self.sender = sender;
        self
    }

    /// These settings, holding `coins` (#634): set by `split` and by a
    /// `send` to the wallet's own address alone.
    #[must_use]
    pub fn with_genesis_hold(mut self, coins: Vec<PreGenesisCoin>) -> Self {
        self.genesis_hold = coins;
        self
    }

    /// The Genesis hold of the coin `output_id`, if it names it.
    fn genesis_held(&self, output_id: i64) -> Option<&PreGenesisCoin> {
        self.genesis_hold.iter().find(|c| c.output_id == output_id)
    }

    fn tick(&self) -> TickOptions {
        TickOptions {
            spend_depth: self.spend_depth,
            ..self.tracker.clone()
        }
        .floored()
    }

    /// The feed pulled at use, when this gate holds it: one page when due,
    /// before anything the gate reads (its frozen record, its creators),
    /// waited on for the act's deadline at most; whatever the pull answers
    /// by then, the gate goes on with what the host holds.
    async fn pull_feed_at_use(&self) {
        if let Some(feed) = &self.feed_at_use {
            feed.pull_if_due(&self.tick()).await;
        }
    }
}

/// Who made a coin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Change of an action this wallet created and signed.
    Made,
    /// A payment `internalizeAction` took in.
    Received,
}

/// One coin the gate did not offer, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeldCoin {
    /// `txid.vout`.
    pub outpoint: String,
    pub satoshis: u64,
    /// The creator's tracker word (`mined`, `unknown`, `built`, ...), using
    /// its stored word when the creator's check faults. With no tracker
    /// row, a fault leaves the replay's label (`unknown` for a toolbox
    /// proof alone). The fault still decides the hold before the word.
    /// A named unspendable record lists the transaction's status (`nosend`,
    /// `unsigned`, `sending`, ...). A failed named coin reads `failed`
    /// whatever its flag; a live coin reads its creator only with flag 1.
    /// `locked` names a coin an action of ours consumed as an input;
    /// `frozen` and `lost` name the coin's own record. A received coin the gate
    /// did not hold itself and the library passes over has its transaction's
    /// status (`sending`, `unproven`).
    pub word: String,
    pub origin: Origin,
    /// Minutes since the wallet learned of the coin.
    pub age_minutes: i64,
    /// The setting or record that holds it: `depth 1: 0 blocks`, for a received
    /// coin that waits the wallet library's own sentence (and `; offered under
    /// allowPending: received` where that word would reach it;
    /// [`waiting::list`]), `own change,
    /// SPEND_OWN_CHANGE=0`, `stale: its block left the chain; own change,
    /// SPEND_OWN_CHANGE=0`, `stale: its block left the chain; received,
    /// confirming again; offered under allowPending: received` (or
    /// `not named under allowPending: received` under a scope),
    /// `spent by <txid> (unproven)`, `frozen: never offered`,
    /// `lost: the store marks it not spendable` (and `; the spend guard holds
    /// it: ...` where the guard made the mark), `its transaction
    /// is failed: never offered`, or `its transaction is <status>: not
    /// spendable until it is sent` for another unspendable named record.
    /// `spent by` is never a hold: the coin is an input an action of ours
    /// consumed, spent for good; it leaves the listing when that spender
    /// is completed (its proof lands) or failed (#53).
    pub reason: String,
    /// The hold is the header service's fault (the reason `headers
    /// unavailable: <its error>`): its error, no verdict on the coin; a
    /// later read may offer it (#59).
    #[serde(skip)]
    pub headers_fault: Option<String>,
    /// The hold of a coin mined before Genesis (#634,
    /// [`GateOptions::genesis_hold`]) and the command that holds it: the
    /// refusal ends in its [`GenesisHolder::why`], read from this and never
    /// from the reason's words.
    #[serde(skip)]
    pub before_genesis: Option<GenesisHolder>,
    /// The store's output id; not in the JSON.
    #[serde(skip)]
    pub output_id: i64,
}

/// The refusal: no offered coin covers the action. Every coin held back is
/// listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refusal {
    /// The toolbox's own words for the shortfall.
    pub toolbox: String,
    /// Satoshis the gate offered.
    pub offered_satoshis: u64,
    pub held: Vec<HeldCoin>,
    /// Offerable coins past the offer's cap, not offered (D3 of the #44
    /// delta review): named in the refusal's text, never silently absent.
    #[serde(skip)]
    pub capped: Option<Capped>,
    /// "Could not verify now" (#59): the header service's error, when its
    /// fault held coins that could have covered the action (or every named
    /// input held is held on it). The code is then `HEADERS_UNAVAILABLE`,
    /// never a verdict about the wallet.
    #[serde(skip)]
    pub headers_fault: Option<String>,
    /// The open refusal holds ([`crate::refusal_hold`]): how many, and the
    /// satoshis they hold, a coin once. `None` with no hold open; the funds'
    /// message then names nothing more.
    #[serde(skip)]
    pub refusal_holds: Option<Box<crate::store::refusal_hold::beaten::Sums>>,
}

/// Offerable coins left out of an offer by its cap ([`OFFER_CAP`]): how
/// many, their satoshis, and the cap they were past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capped {
    pub coins: usize,
    pub satoshis: u64,
    pub cap: usize,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(fault) = &self.headers_fault {
            let on_fault = self.held.iter().filter(|c| c.headers_fault.is_some());
            let (coins, sats) = on_fault.fold((0usize, 0u64), |(n, s), c| (n + 1, s + c.satoshis));
            if self.toolbox == NAMED_INPUT_REFUSED {
                write!(
                    f,
                    "Could not verify now: the header service did not answer ({fault}); a named input is held on it, no verdict ({coins} coin(s), {sats} sats)"
                )?;
            } else {
                write!(
                    f,
                    "Could not verify now: the header service did not answer ({fault}); {coins} coin(s), {sats} sats, held on it, no verdict ({}; {} sats offered, {} coin(s) held back)",
                    self.toolbox,
                    self.offered_satoshis,
                    self.held.len()
                )?;
            }
        } else if self.toolbox == NAMED_INPUT_REFUSED {
            write!(
                f,
                "Access denied: {} ({} coin(s) held back)",
                self.toolbox,
                self.held.len()
            )?;
        } else {
            self.write_funds(f)?;
        }
        for c in &self.held {
            write!(
                f,
                "\n  {} {} sats: {}, {}, {} min old: {}",
                c.outpoint,
                c.satoshis,
                c.word,
                match c.origin {
                    Origin::Made => "made",
                    Origin::Received => "received",
                },
                c.age_minutes,
                c.reason
            )?;
        }
        for holder in genesis_holders(&self.held) {
            write!(f, "\n{}", holder.why())?;
        }
        Ok(())
    }
}

/// The commands holding a coin of `held` mined before Genesis (#634), each
/// once, in the order met: the sentences a refusal ends with.
fn genesis_holders(held: &[HeldCoin]) -> Vec<GenesisHolder> {
    let mut holders = Vec::new();
    for holder in held.iter().filter_map(|c| c.before_genesis) {
        if !holders.contains(&holder) {
            holders.push(holder);
        }
    }
    holders
}

impl Refusal {
    /// The funds' refusal's opening line: the toolbox's words, the sats
    /// offered, the coins held back, the cap's and the open refusal holds'
    /// clauses when there are any.
    fn write_funds(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Insufficient funds: no offerable coin covers the action ({}; {} sats offered, {} coin(s) held back",
            self.toolbox,
            self.offered_satoshis,
            self.held.len()
        )?;
        if let Some(c) = &self.capped {
            write!(
                f,
                "; {} coins ({} sats) beyond the offer's cap of {}, the largest offered",
                c.coins, c.satoshis, c.cap
            )?;
        }
        if let Some(sums) = self.refusal_holds.as_deref() {
            let ((payments, sats), beaten) = (sums.all(), sums.beaten.0);
            if beaten == 0 {
                write!(
                    f,
                    "; {sats} sats are held by {payments} refused payment(s) until their proof or \
                     the operator (bsv-wallet actions --held)"
                )?;
            } else {
                write!(
                    f,
                    "; {sats} sats are held by {payments} payment(s) refused or beaten, {beaten} \
                     of them beaten by another transaction that is not SPEND_DEPTH blocks deep \
                     yet (bsv-wallet actions --held; bsv-wallet tracker-tick looks again)"
                )?;
            }
            if sums.change > 0 {
                write!(
                    f,
                    "; {} sats of change made by the beaten or by what is built on them are not \
                     offered unless the beaten payment is proven",
                    sums.change
                )?;
            }
        }
        write!(f, ")")
    }
}

impl std::error::Error for Refusal {}

impl Refusal {
    /// A coin the caller named is held: the action is refused before the
    /// toolbox runs.
    pub fn is_named_input(&self) -> bool {
        self.toolbox == NAMED_INPUT_REFUSED
    }

    /// The refusal's code: `HEADERS_UNAVAILABLE` when the header service's
    /// fault is the reason (#59), else `INPUT_NOT_OFFERED` for a named coin
    /// held, else `INSUFFICIENT_FUNDS`.
    pub fn code(&self) -> &'static str {
        if self.headers_fault.is_some() {
            Kind::HeadersUnavailable.code()
        } else if self.is_named_input() {
            Kind::InputNotOffered.code()
        } else {
            Kind::InsufficientFunds.code()
        }
    }

    /// "Could not verify now": the header service's fault, not a verdict.
    pub fn is_headers_fault(&self) -> bool {
        self.headers_fault.is_some()
    }

    /// The held coins, as the route and `--json` give them.
    pub fn held_json(&self) -> serde_json::Value {
        serde_json::Value::Array(
            self.held
                .iter()
                .map(|c| {
                    serde_json::json!({
                        "outpoint": c.outpoint,
                        "satoshis": c.satoshis,
                        "word": c.word,
                        "origin": c.origin,
                        "ageMinutes": c.age_minutes,
                        "reason": c.reason,
                    })
                })
                .collect(),
        )
    }

    /// The refusal as one JSON object, the route's body shape:
    /// `{code, message, offeredSatoshis, held}`.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "code": self.code(),
            "message": self.to_string(),
            "offeredSatoshis": self.offered_satoshis,
            "held": self.held_json(),
        })
    }
}

/// A command's gated `createAction`: under `--json` a refusal is printed as
/// [`Refusal::to_json`] on stdout and the process exits 1, as the text
/// refusal does, and so is the store busy, as [`busy_json`] (#44), and the
/// caller's own error, this wallet's or the library's, or the library's
/// "could not look", as `{code, message}`;
/// anything else is returned as it was.
pub fn refused_as_json<T>(
    result: std::result::Result<T, GateError>,
    json: bool,
) -> anyhow::Result<T> {
    match result {
        Ok(value) => Ok(value),
        Err(GateError::Refused(refusal)) if json => {
            println!("{}", refusal.to_json());
            std::process::exit(1);
        }
        Err(e) if json && e.is_store_busy() => {
            println!("{}", busy_json(&e.to_string()));
            std::process::exit(1);
        }
        Err(e @ GateError::CouldNotLook(_)) if json => {
            let code = Kind::HeadersUnavailable.code();
            println!(
                "{}",
                serde_json::json!({"code": code, "message": e.to_string()})
            );
            std::process::exit(1);
        }
        Err(
            e @ (GateError::Scope(_)
            | GateError::Wallet(bsv_sdk::Error::WalletRefusal {
                class: WalletRefusalClass::InvalidParameter,
                ..
            })),
        ) if json => {
            println!(
                "{}",
                serde_json::json!({"code": Kind::Validation.code(), "message": e.to_string()})
            );
            std::process::exit(1);
        }
        Err(e) => Err(e.into()),
    }
}

/// A command's spend-guard run before the gate: under `--json` the store
/// busy is printed as [`busy_json`] and the process exits 1; anything else
/// is returned as it was.
pub fn busy_as_json<T>(result: anyhow::Result<T>, json: bool) -> anyhow::Result<T> {
    match result {
        Err(e) if json && crate::store::is_store_busy(&e) => {
            println!("{}", busy_json(&format!("Storage error: spend guard: {e}")));
            std::process::exit(1);
        }
        other => other,
    }
}

/// The store busy as one JSON object, the route's 503 body: `{code:
/// "STORE_BUSY", message}`. Nothing was written, built, locked or posted;
/// the same command may be repeated.
pub fn busy_json(message: &str) -> serde_json::Value {
    serde_json::json!({"code": Kind::StoreBusy.code(), "message": message})
}

/// What a gated `createAction` failed on.
#[derive(Debug)]
pub enum GateError {
    /// No offerable coin covers it.
    Refused(Refusal),
    /// The toolbox's own error, as it gave it.
    Wallet(bsv_sdk::Error),
    /// The library could not look up a merkle root the action needs
    /// ([`Self::of_build`]): nothing is written and no coin taken, so the
    /// same call may be made again.
    CouldNotLook(bsv_sdk::Error),
    /// The store or the header service failed under the gate.
    Gate(anyhow::Error),
    /// The caller's scoped word names a coin that is not a received coin
    /// this wallet could spend (#63), or its `inputBEEF` proves a
    /// transaction of exactly 64 bytes (BRC-237): the caller's error,
    /// before the door.
    Scope(String),
}

impl std::fmt::Display for GateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(r) => r.fmt(f),
            Self::Wallet(e) | Self::CouldNotLook(e) => e.fmt(f),
            Self::Gate(e) => write!(f, "Storage error: spend gate: {e}"),
            Self::Scope(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for GateError {}

impl GateError {
    /// The library's error of a call that builds an action. Its typed fault
    /// (a `TransportFault`, or a `WalletFault` of the `Service` family) is the
    /// header service's: it comes ahead of the action's one write, and a post,
    /// after it, answers its faults as results. A call that only sends builds
    /// nothing and is not read so.
    fn of_build(e: bsv_sdk::Error) -> Self {
        use bsv_sdk::{Error, WalletFaultFamily};
        match &e {
            Error::TransportFault { .. } => Self::CouldNotLook(e),
            Error::WalletFault(fault) if fault.family == WalletFaultFamily::Service => {
                Self::CouldNotLook(e)
            }
            _ => Self::Wallet(e),
        }
    }

    /// The store busy, by its type (#44): the toolbox's `WalletBusy` from
    /// the door, or a pre-door read or write that hit SQLite's busy or the
    /// writer's ceiling. Never by its words.
    pub fn is_store_busy(&self) -> bool {
        match self {
            Self::Wallet(bsv_sdk::Error::WalletBusy { .. }) => true,
            Self::Gate(e) => crate::store::is_store_busy(e),
            _ => false,
        }
    }
}

/// A candidate coin, as the toolbox would see it.
#[derive(Debug, Clone)]
struct Candidate {
    output_id: i64,
    txid: String,
    vout: i64,
    satoshis: u64,
    origin: Origin,
    age_minutes: i64,
    proof: Option<Vec<u8>>,
    frozen: bool,
    /// The library's received rule judges the coin: a receipt by its own
    /// record, and one it does not hold as proven.
    librarys: bool,
}

impl Candidate {
    /// The hold the coin's own record makes, its creator unread: frozen.
    fn record_hold(&self) -> Option<(&'static str, &'static str)> {
        self.frozen.then_some(("frozen", FROZEN))
    }
}

/// The gate's verdict on the coins it read.
#[derive(Debug, Default, Clone)]
pub struct Assessment {
    /// Coins offered: (output id, satoshis).
    pub offered: Vec<(i64, u64)>,
    /// Coins held back, with why.
    pub held: Vec<HeldCoin>,
    /// Received coins neither this gate nor the library reads as proven, of a
    /// call that gives no word: the library is handed them and judges them ([`for_the_library`]). Counted
    /// in no sum here; a shortfall lists them as the coins it passed over.
    pub unproven: Vec<HeldCoin>,
    /// The coins of `held` and `unproven` listed because the action's word does
    /// not reach them ([`beyond_the_word`]): whether it could is the library's
    /// to say, and a refusal says it ([`waiting::list`]).
    beyond: HashSet<i64>,
    /// Coins not read (enough was offered before them), and the coins past
    /// the offer's cap; not offered.
    pub unread: Vec<i64>,
    /// The offerable coins the cap left out of the offer (also `unread`).
    pub capped: Option<Capped>,
    /// The header service did not answer for some creators and they were
    /// read once more after [`HEADER_RETRY_PAUSE`] (#59).
    pub headers_retried: bool,
}

impl Assessment {
    pub fn offered_satoshis(&self) -> u64 {
        self.offered.iter().map(|(_, s)| s).sum()
    }

    /// The offer: the output ids of the coins offered, as the toolbox's
    /// `create_action_offering` takes them.
    pub fn offer(&self) -> Vec<i64> {
        self.offered.iter().map(|(id, _)| *id).collect()
    }
}

/// The toolbox's `reference` string of a signable transaction, as
/// `signAction` / `abortAction` take it back.
pub fn reference_string(reference: &[u8]) -> String {
    bsv_sdk::primitives::to_base64(reference)
}

/// Strip R1 (d)'s labels from a caller's labels, in any case or padding: the
/// gate's record of the door's word, and the library's own word in either of
/// its forms, whatever follows its colon. A caller who could write the first
/// would read as `underRule` without ever naming `allowPending`, and one who
/// could write the second would spend a received coin below its proof. Every
/// door a caller's labels pass (the gate's `createAction`, one that only sends
/// among them, the served `internalizeAction`) strips them; `signAction` takes
/// no labels. A label is compared as the toolbox
/// stores it, through the toolbox's own normalization
/// ([`normalize_label`], toolbox 0.14.0-beta.5 `src/wallet/label.rs:62`,
/// public since toolbox #505): a padding the toolbox trims and this strip
/// kept would be stored as the gate's own label.
pub fn strip_rule_label(labels: &mut Option<Vec<String>>) {
    if let Some(labels) = labels.as_mut() {
        let library = normalize_label(TOOLBOX_RECEIVED_LABEL);
        labels.retain(|l| {
            let stored = normalize_label(l);
            let after = stored.strip_prefix(&library);
            let librarys = after.is_some_and(|rest| rest.is_empty() || rest.starts_with(':'));
            !librarys && stored != RECEIVED_PENDING_LABEL && coin_of_label(&stored).is_none()
        });
    }
}

/// The rule a label names, if it is one of the gate's.
pub fn rule_of_label(label: &str) -> Option<&'static str> {
    (label == RECEIVED_PENDING_LABEL).then_some(RECEIVED_PENDING)
}

/// The rules a listing shows as `underRule`: by txid, and for a template
/// not yet signed (listed with an all-zero txid) by its shape in the
/// listing, read off the toolbox row its reference names.
#[derive(Debug, Default, Clone)]
pub struct ActionRules {
    pub by_txid: HashMap<String, String>,
    /// [`template_key`] → rule, only where every unsigned toolbox row of
    /// that shape carries the same rule: a shape shared with a template
    /// under no rule, or another rule, names none.
    pub by_template: HashMap<String, String>,
}

/// A template's shape as a listing shows it: status, description, satoshis.
pub fn template_key(status: &str, description: &str, satoshis: i64) -> String {
    format!("{status}\u{1f}{description}\u{1f}{satoshis}")
}

/// Every recorded rule of the user `user_id`'s actions, as a listing shows
/// it: the action's label ([`RECEIVED_PENDING_LABEL`], written by
/// the toolbox with the action), then a 0.15 store's `spend_gate_actions`
/// rows (by txid, or by the reference of a template, which names its txid
/// once signed). Every read is the user's (#221): a label through the
/// action's user (the transaction's `user_id`, and the label's own the
/// same), a 0.15 record through the user's transaction its reference or
/// txid names, a template's shape among the user's templates; another
/// user's action of the same txid answers nothing here. Reads only.
/// `l.user_id = t.user_id` is defence in depth: the toolbox writes a
/// label under the action's user.
pub async fn action_rules(storage: &StorageSqlx, user_id: i64) -> Result<ActionRules> {
    let pool = storage.pool();
    // (txid or NULL, reference, label): one row per toolbox action of the
    // user that carries the gate's label.
    let labelled = sqlx::query(
        "SELECT lower(t.txid) AS txid, t.reference, l.label FROM transactions t \
         JOIN tx_labels_map m ON m.transaction_id = t.transaction_id AND m.is_deleted = 0 \
         JOIN tx_labels l ON l.tx_label_id = m.tx_label_id AND l.is_deleted = 0 \
         WHERE l.label = ? AND t.user_id = ? AND l.user_id = t.user_id",
    )
    .bind(RECEIVED_PENDING_LABEL)
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut by_txid: HashMap<String, String> = HashMap::new();
    let mut by_reference: HashMap<String, String> = HashMap::new();
    for r in &labelled {
        let Some(rule) = rule_of_label(&r.get::<String, _>("label")) else {
            continue;
        };
        match r.get::<Option<String>, _>("txid") {
            Some(txid) => {
                by_txid.insert(txid, rule.to_string());
            }
            None => {
                if let Some(reference) = r.get::<Option<String>, _>("reference") {
                    by_reference.insert(reference, rule.to_string());
                }
            }
        }
    }
    // A 0.15 store's records, read where the label says nothing: a record
    // names the user's action by its reference or its txid.
    if crate::store::has_column(pool, "spend_gate_actions", "reference").await? {
        let legacy = sqlx::query(
            "SELECT lower(COALESCE(g.txid, t.txid)) AS txid, g.reference, g.rule \
             FROM spend_gate_actions g JOIN transactions t ON t.user_id = ? \
             AND (t.reference = g.reference OR lower(t.txid) = lower(g.txid))",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await?;
        for r in &legacy {
            let rule: String = r.get("rule");
            match r.get::<Option<String>, _>("txid") {
                Some(txid) => {
                    by_txid.entry(txid).or_insert(rule);
                }
                None => {
                    if let Some(reference) = r.get::<Option<String>, _>("reference") {
                        by_reference.entry(reference).or_insert(rule);
                    }
                }
            }
        }
    }
    let rows = sqlx::query(
        "SELECT t.status, t.description, t.satoshis, t.reference FROM transactions t \
         WHERE t.txid IS NULL AND t.user_id = ?",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut shapes: HashMap<String, Option<String>> = HashMap::new();
    let mut ambiguous = std::collections::HashSet::new();
    for r in &rows {
        let key = template_key(
            &r.get::<String, _>("status"),
            &r.get::<String, _>("description"),
            r.get::<i64, _>("satoshis"),
        );
        let rule: Option<String> = r
            .get::<Option<String>, _>("reference")
            .and_then(|reference| by_reference.get(&reference).cloned());
        match shapes.get(&key) {
            Some(seen) if *seen != rule => {
                ambiguous.insert(key);
            }
            Some(_) => {}
            None => {
                shapes.insert(key, rule);
            }
        }
    }
    let by_template = shapes
        .into_iter()
        .filter(|(k, _)| !ambiguous.contains(k))
        .filter_map(|(k, rule)| rule.map(|r| (k, r)))
        .collect();
    Ok(ActionRules {
        by_txid,
        by_template,
    })
}

fn blocks(n: u64) -> String {
    if n == 1 {
        "1 block".to_string()
    } else {
        format!("{n} blocks")
    }
}

/// Why `reading` holds the coin of `origin`, or `None` when the gate does not
/// hold it: it is offered, or it was received and is not proven yet, which
/// the wallet library judges ([`beyond_the_word`]). A fault outranks every reading (the gate could not look);
/// then the mark, for every word and under every rule: the stack's
/// `Wallet.offerableUnder` checks `!a.tracker.suspect` apart from the door
/// (`lean/Wallet.lean` at 103c5bd, 261-267), so a suspect creator is held
/// whatever its word, not only a `mined` one (#211); then the door.
pub fn hold_reason(reading: &CreatorReading, origin: Origin, opts: &GateOptions) -> Option<String> {
    if let Some(fault) = &reading.fault {
        // A creator whose bytes the store cannot produce: a hold of its own
        // kind, the store's cause, which no wait cures.
        if !reading.headers_fault && fault == crate::proof_length::NOT_READ {
            return Some(crate::proof_length::NO_BYTES.to_string());
        }
        return Some(format!("{HEADERS_UNAVAILABLE_PREFIX}{fault}"));
    }
    if reading.suspect {
        return Some("suspect: a fork or an unresolved split at or below its height".to_string());
    }
    if reading.offered() {
        return None;
    }
    match reading.word {
        "mined" => Some(short_of_depth(reading, opts)),
        "rejected" | "conflicted" | "abandoned" => Some(format!("{}: never offered", reading.word)),
        // Our own change whose creator claims nothing about the chain, or is
        // `stale`, which ranks as `seen` at the door (the owner's ruling 7a
        // of 2026-10-20, `lean/Wallet.lean` `doorWord`): R1 (b)'s rule.
        _ if origin == Origin::Made && !opts.own_change => Some(format!(
            "{}; own change, SPEND_OWN_CHANGE=0",
            unproven_word(reading, opts)
        )),
        _ => None,
    }
}

/// The depth asked for and the creator's own.
fn short_of_depth(reading: &CreatorReading, opts: &GateOptions) -> String {
    let asked = opts
        .spend_depth
        .max(crate::tracker_host::DEFAULT_SPEND_DEPTH);
    format!("depth {asked}: {}", blocks(reading.depth))
}

/// What a reason says first of a creator that is not proven.
fn unproven_word(reading: &CreatorReading, opts: &GateOptions) -> String {
    if reading.word == "stale" {
        "stale: its block left the chain".to_string()
    } else {
        short_of_depth(reading, opts)
    }
}

/// What a caller is told of a received coin not proven yet that the action's
/// word does not reach. Whether it may be spent is the wallet library's
/// answer, and this is no hold, but in the four places the library does not
/// judge it: under a scoped word, whose payments it is told and whose coins
/// it is not; for a payment
/// already made, whose coins it does not read again (`sendWith`); where its
/// own record holds the payment as proven while our headers do not; and for a
/// coin named in `inputs` that is no change of ours, which keeps this line's
/// hold until the library's one setting for a received payment answers it.
fn beyond_the_word(
    reading: &CreatorReading,
    origin: Origin,
    (txid, vout): (&str, u32),
    opts: &GateOptions,
) -> Option<String> {
    let word = &opts.allow_pending;
    if origin == Origin::Made || reading.offered() || word.reaches(txid, vout) {
        return None;
    }
    let received = if reading.word == "stale" {
        "received, confirming again"
    } else {
        "received, no proof"
    };
    let hint = if word.is_on() {
        NOT_NAMED_HINT
    } else {
        ALLOW_PENDING_HINT
    };
    let first = unproven_word(reading, opts);
    Some(format!("{first}; {received}; {hint}"))
}

/// Why the gate holds a coin of `origin` made by `txid`: the creator's door
/// ([`hold_reason`]), then the lineage rule, in the Lean's clause order
/// (`WalletGate.clause`: the door, then `deadLineage`); a dead lineage
/// outranks a header fault, which only says the gate could not look. A
/// received coin's lineage is never read; `dead` is [`Lineage::dead`]'s
/// answer over the gate's own readings. The reason, and the header
/// service's error when the hold is its fault ([`HeldCoin::headers_fault`]).
fn coin_hold(
    reading: &CreatorReading,
    dead: &HashMap<String, DeadAncestor>,
    origin: Origin,
    txid: &str,
    opts: &GateOptions,
) -> Option<(String, Option<String>)> {
    let lineage = match origin {
        Origin::Made => dead.get(txid),
        Origin::Received => None,
    };
    match (hold_reason(reading, origin, opts), lineage) {
        (Some(_), Some(ancestor)) if reading.fault.is_some() => Some((ancestor.reason(), None)),
        (None, Some(ancestor)) => Some((ancestor.reason(), None)),
        (reason, _) => reason.map(|reason| (reason, headers_error(reading))),
    }
}

/// The lineage's candidates, the user's own (#221), read only when some
/// coin of ours is judged: a gate over received coins alone reads none.
async fn lineage_of(coins: UserCoins<'_>, any_made: bool) -> Result<Lineage> {
    if any_made {
        lineage_candidates(coins.storage, coins.user_id).await
    } else {
        Ok(Lineage::default())
    }
}

/// Read `batch` into `readings` against one read of the headers. When
/// `retry` and the assessment has not retried yet, the readings the header
/// service did not answer for are read once more after `pause`
/// ([`HEADER_RETRY_PAUSE`] served, #59), and the assessment says so.
async fn read_batch<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    tick: &TickOptions,
    (batch, retry, pause): (&[Pair], bool, Duration),
    readings: &mut HashMap<String, CreatorReading>,
    out: &mut Assessment,
) -> Result<()> {
    readings.extend(read_creators(storage, services, tick, batch).await?);
    if !retry || out.headers_retried {
        return Ok(());
    }
    let faulted: Vec<_> = batch
        .iter()
        .filter(|(t, _)| readings.get(t).is_some_and(|r| r.headers_fault))
        .cloned()
        .collect();
    if faulted.is_empty() {
        return Ok(());
    }
    out.headers_retried = true;
    let fault = readings
        .get(&faulted[0].0)
        .and_then(|r| r.fault.clone())
        .unwrap_or_default();
    tracing::warn!(
        creators = faulted.len(),
        pause_ms = u64::try_from(pause.as_millis()).unwrap_or(u64::MAX),
        fault = %fault,
        "spend gate: the header service did not answer; reading it once more"
    );
    tokio::time::sleep(pause).await;
    let again = read_creators(storage, services, tick, &faulted).await?;
    let answered = again.values().filter(|r| !r.headers_fault).count();
    tracing::info!(
        creators = faulted.len(),
        answered,
        "spend gate: the header service read once more"
    );
    readings.extend(again);
    Ok(())
}

/// Every coin the toolbox could allocate: a change output of a default
/// basket, spendable and unspent, its transaction `completed` or `unproven`. In the
/// toolbox's preference: completed first, then the largest.
///
/// One pass over the outputs, their transactions by row: the `+` keeps the
/// status and spendable indexes out of the plan; the first would visit every
/// completed transaction the wallet ever made to find the few with a coin left
/// (#757). A coin marked not spendable with no spender is in no offer of the
/// library's, so it is none of these (#746); a refusal for funds still lists it
/// ([`marked`]).
async fn candidates(coins: UserCoins<'_>) -> Result<Vec<Candidate>> {
    let storage = coins.storage;
    let frozen = crate::tracker_host::frozen_outpoints(storage, coins.user_id).await?;
    let rows = coins
        .query()
        .push(
            " AND b.name = 'default' AND o.change = 1 AND +o.spendable = 1 \
              AND o.spent_by IS NULL AND t.txid IS NOT NULL \
              AND +t.status IN ('completed', 'unproven') \
              ORDER BY CASE WHEN t.status = 'completed' THEN 0 ELSE 1 END, o.satoshis DESC",
        )
        .build()
        .fetch_all(storage.pool())
        .await?;
    Ok(rows
        .iter()
        .map(|r| Candidate {
            output_id: r.get("output_id"),
            txid: r.get::<String, _>("txid").to_ascii_lowercase(),
            vout: r.get("vout"),
            satoshis: u64::try_from(r.get::<i64, _>("satoshis")).unwrap_or(0),
            origin: if r.get::<i64, _>("is_outgoing") != 0 {
                Origin::Made
            } else {
                Origin::Received
            },
            age_minutes: r.get::<Option<i64>, _>("age").unwrap_or(0).max(0),
            proof: r.get("merkle_path"),
            frozen: frozen.contains(&(
                r.get::<String, _>("txid").to_ascii_lowercase(),
                r.get::<i64, _>("vout"),
            )),
            librarys: r.get::<i64, _>("librarys") != 0,
        })
        .collect())
}

/// The reason for a coin an action of ours consumed: `spent by <txid>
/// (unproven)` while the spender is live (any status but `completed` or
/// `failed`; `None` = known live), `spent by <txid>` once it is completed,
/// `spent by <txid> (failed)` for a failed spender not yet released.
pub(crate) fn spent_by_reason(spender: &str, spender_status: Option<&str>) -> String {
    match spender_status {
        Some("completed") => format!("spent by {spender}"),
        Some("failed") => format!("spent by {spender} (failed)"),
        _ => format!("spent by {spender} (unproven)"),
    }
}

/// The frozen record's hold (R6: never cleared here).
const FROZEN: &str = "frozen: never offered";
/// The lost record's hold: the store marks the coin not spendable
/// (`spendable = 0`) and no action of ours spends it (`spent_by` empty), as
/// `reconcile-outputs` and a relinquish write it (#165; the charter's
/// `lost(c)`, `Wallet.coinWord`), on a `completed` or `unproven` transaction.
/// Read for a payment a `sendWith` names and for a scoped word, and told in a
/// refusal for funds ([`marked`], #746).
const LOST: &str = "lost: the store marks it not spendable";

/// The hold of an input of an open refusal hold (place 4,
/// [`crate::refusal_hold`]): whatever the coin's `spendable` column reads,
/// it is never offered while the hold of `holder` is open.
/// A hold of road `upgrade` (a payment already `failed` before the hold
/// setting) ends by the operator's `bsv-wallet release-held` or its own
/// proof alone: the close step asks it nothing else. One of road `beaten`
/// ends once the transaction that beat `holder` is at the spend depth.
fn refusal_held_reason((holder, road): &(String, String)) -> String {
    use crate::refusal_hold::Road;
    if *road == Road::Beaten.as_str() {
        format!(
            "held: an input of payment {holder}, or of one built on it; another transaction beat \
             {holder} and is not at this wallet's spend depth yet (SPEND_DEPTH)"
        )
    } else if *road == Road::Upgrade.as_str() {
        format!(
            "held: an input of refused payment {holder}, held since the upgrade (retired before \
             the hold setting; its inputs were waiting for the re-check), until bsv-wallet \
             release-held or its own proof"
        )
    } else {
        format!(
            "held: an input of refused payment {holder} until its proof, a competitor's checked \
             proof or the operator (bsv-wallet release-held)"
        )
    }
}

/// The hold of what `maker`, a payment of our own making, made: it is the beaten
/// payment `holder` or is built on it, while the hold of road `beaten` is open
/// (#790): read from the hold and never from the payment's word, so it stands
/// while the other transaction is only named, with no proof of it found yet.
fn produced_held_reason(maker: &str, holder: &str) -> String {
    format!(
        "held: produced by {maker} while payment {holder}, which it is or is built on, is held: \
         another transaction is named as spending an input of {holder}; offered again if {holder} \
         is proven, never if the other one is"
    )
}

/// The word of a coin an open refusal hold keeps.
const REFUSAL_HELD: &str = "held";

/// The coins the open refusal holds keep back whatever their columns read
/// ([`crate::store::refusal_hold::kept_now`]).
struct Withheld(crate::store::refusal_hold::Kept);

impl Withheld {
    async fn read(storage: &StorageSqlx) -> Result<Self> {
        let now = chrono::Utc::now().timestamp();
        let (kept, found) = crate::store::refusal_hold::kept_now(storage, now).await?;
        crate::refusal_hold::beaten::log(&found.beaten);
        crate::refusal_hold::log_reopened(&found.alive);
        Ok(Self(kept))
    }

    /// Why the coin at `txid`.`vout` is kept back, if it is.
    fn reason(&self, txid: &str, vout: i64) -> Option<String> {
        self.reason_but_of(txid, vout, None)
    }

    /// [`Self::reason`], but for the hold of `payment` itself: a refused
    /// payment keeps its coins for itself, so sending it again moves nothing
    /// the hold keeps from it. A beaten payment is never sent again, and a
    /// coin another open hold lists too is kept back by that one. What a
    /// beaten payment's family made is kept back from every payment.
    fn reason_but_of(&self, txid: &str, vout: i64, payment: Option<&str>) -> Option<String> {
        let coin = (txid.to_ascii_lowercase(), vout);
        let mut holds = self.0.listed.get(&coin).into_iter().flatten();
        let listed = holds.find(|(holder, road)| {
            Some(holder.as_str()) != payment || *road == crate::refusal_hold::Road::Beaten.as_str()
        });
        listed.map(refusal_held_reason).or_else(|| {
            let holder = self.0.produced.get(&coin)?;
            Some(produced_held_reason(&coin.0, holder))
        })
    }
}

/// The hold of a payment's coin whose creator is failed ([`send_with`]).
const FAILED: &str = "its transaction is failed: never offered";

/// An unspendable named record whose live transaction has not been sent.
fn not_sent_reason(status: &str) -> String {
    format!("its transaction is {status}: not spendable until it is sent")
}

/// The coins a live action of ours consumed (`spent_by` an action not yet
/// `completed` or `failed`): listed in a refusal as `spent by <txid>
/// (unproven)`, never offered. Not a hold that clears: each is an input that
/// action spent for good, and it leaves the listing when the spender is
/// completed (its proof lands) or failed (#53).
async fn locked(coins: UserCoins<'_>) -> Result<Vec<HeldCoin>> {
    let rows = coins
        .query()
        .push(
            " AND b.name = 'default' AND o.change = 1 \
              AND s.status NOT IN ('completed', 'failed') \
              AND t.status IN ('completed', 'unproven')",
        )
        .build()
        .fetch_all(coins.storage.pool())
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let holder = r.get::<Option<String>, _>("holder").unwrap_or_default();
            told("locked", spent_by_reason(&holder, None), r)
        })
        .collect())
}

/// The coins the store marks not spendable with no spender (#746): change of
/// the default basket, as the offer's candidates are but for the mark, the
/// larger first. Read for the text of a refusal the library has already made,
/// so no offer, pick or refusal is decided by it. A frozen one is listed by
/// that word; one the spend guard marked names the guard.
async fn marked(coins: UserCoins<'_>) -> Result<Vec<HeldCoin>> {
    #[cfg(test)]
    marked_reads::count();
    let reader = coins.storage.pool();
    let frozen = crate::tracker_host::frozen_outpoints(coins.storage, coins.user_id).await?;
    // The guard makes its table at its first run.
    let guarded: HashSet<i64> =
        if crate::store::has_column(reader, "spend_guard_holds", "output_id").await? {
            let ids = sqlx::query_scalar("SELECT output_id FROM spend_guard_holds");
            ids.fetch_all(reader).await?.into_iter().collect()
        } else {
            HashSet::new()
        };
    let rows = coins
        .query()
        .push(
            " AND b.name = 'default' AND o.change = 1 AND +o.spendable = 0 \
              AND o.spent_by IS NULL AND t.txid IS NOT NULL \
              AND +t.status IN ('completed', 'unproven') ORDER BY o.satoshis DESC",
        )
        .build()
        .fetch_all(reader)
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let txid = r.get::<String, _>("txid").to_ascii_lowercase();
            if frozen.contains(&(txid, r.get("vout"))) {
                told("frozen", FROZEN.to_string(), r)
            } else if guarded.contains(&r.get("output_id")) {
                let guard = crate::store::back_on::GUARDED;
                told("lost", format!("{LOST}; {guard}"), r)
            } else {
                told("lost", LOST.to_string(), r)
            }
        })
        .collect())
}

/// How many times [`marked`] read on this thread, a test's own.
#[cfg(test)]
mod marked_reads {
    use std::cell::Cell;

    thread_local!(static READS: Cell<usize> = const { Cell::new(0) });

    pub(super) fn count() {
        READS.with(|n| n.set(n.get() + 1));
    }

    /// The count since the last call, which starts it again.
    pub(super) fn taken() -> usize {
        READS.with(|n| n.replace(0))
    }
}

/// A refusal's entry for the coin of `row`, held by its own record.
fn told(word: &str, reason: String, row: &SqliteRow) -> HeldCoin {
    HeldCoin {
        outpoint: format!(
            "{}.{}",
            row.get::<String, _>("txid"),
            row.get::<i64, _>("vout")
        ),
        satoshis: u64::try_from(row.get::<i64, _>("satoshis")).unwrap_or(0),
        word: word.to_string(),
        origin: if row.get::<i64, _>("is_outgoing") != 0 {
            Origin::Made
        } else {
            Origin::Received
        },
        age_minutes: row.get::<Option<i64>, _>("age").unwrap_or(0).max(0),
        reason,
        headers_fault: None,
        before_genesis: None,
        output_id: row.get("output_id"),
    }
}

/// Read the coins and judge each. With `need`, stop reading once the coins
/// offered reach it (the rest are `unread`); with `None`, read every coin.
/// The header service is read once; [`assess_retrying`] is the door's
/// read.
pub async fn assess<V: WalletServices + ?Sized>(
    coins: UserCoins<'_>,
    services: &V,
    opts: &GateOptions,
    need: Option<u64>,
) -> Result<Assessment> {
    assess_inner(coins, services, opts, need, false).await
}

/// [`assess`], and when the header service did not answer for a batch's
/// creators, those creators read once more after [`HEADER_RETRY_PAUSE`]
/// (#59): once per assessment, and only when `retry` (the door's first
/// read; its full read retries only if the first did not).
pub async fn assess_retrying<V: WalletServices + ?Sized>(
    coins: UserCoins<'_>,
    services: &V,
    opts: &GateOptions,
    need: Option<u64>,
    retry: bool,
) -> Result<Assessment> {
    assess_inner(coins, services, opts, need, retry).await
}

async fn assess_inner<V: WalletServices + ?Sized>(
    coins: UserCoins<'_>,
    services: &V,
    opts: &GateOptions,
    need: Option<u64>,
    retry: bool,
) -> Result<Assessment> {
    let storage = coins.storage;
    opts.pull_feed_at_use().await;
    let all = candidates(coins).await?;
    let tick = opts.tick();
    let withheld = Withheld::read(storage).await?;
    let judged =
        |c: &&Candidate| c.record_hold().is_none() && withheld.reason(&c.txid, c.vout).is_none();
    let lineage = lineage_of(
        coins,
        all.iter().filter(judged).any(|c| c.origin == Origin::Made),
    )
    .await?;
    // Only a coin its own record does not hold needs its creator read: a
    // creator whose coins are all frozen or held by a refused payment
    // is never fetched.
    let mut by_creator: Vec<Pair> = Vec::new();
    join_pairs(
        &mut by_creator,
        all.iter()
            .filter(judged)
            .map(|c| (c.txid.clone(), c.proof.clone())),
    );
    let batch_end = |next: usize| match need {
        Some(_) => (next + BATCH).min(by_creator.len()),
        None => by_creator.len(),
    };
    let mut readings: HashMap<String, CreatorReading> = HashMap::new();
    let mut out = Assessment::default();
    let mut next = 0;
    // Bound the proofs by all eligible creators, including later lazy
    // batches, so their ancestors still share this read and its one retry.
    let proofs = lineage.proofs(&by_creator);
    if !proofs.is_empty() {
        next = batch_end(0);
        let mut first = proofs;
        join_pairs(&mut first, by_creator[..next].iter().cloned());
        read_batch(
            storage,
            services,
            &tick,
            (&first, retry, opts.header_retry_pause),
            &mut readings,
            &mut out,
        )
        .await?;
    }
    let dead = lineage.dead(&readings);
    for c in &all {
        let covered = need.is_some_and(|need| out.offered_satoshis() >= need);
        let record = c
            .record_hold()
            .map(|(w, r)| (w, r.to_string()))
            .or_else(|| Some((REFUSAL_HELD, withheld.reason(&c.txid, c.vout)?)));
        if let Some((word, reason)) = record {
            out.held.push(HeldCoin {
                outpoint: format!("{}.{}", c.txid, c.vout),
                satoshis: c.satoshis,
                word: word.to_string(),
                origin: c.origin,
                age_minutes: c.age_minutes,
                reason,
                headers_fault: None,
                before_genesis: None,
                output_id: c.output_id,
            });
            continue;
        }
        if !readings.contains_key(&c.txid) {
            if covered {
                out.unread.push(c.output_id);
                continue;
            }
            let end = batch_end(next);
            let batch: Vec<_> = by_creator[next..end]
                .iter()
                .filter(|(t, _)| !readings.contains_key(t))
                .cloned()
                .collect();
            next = end;
            read_batch(
                storage,
                services,
                &tick,
                (&batch, retry, opts.header_retry_pause),
                &mut readings,
                &mut out,
            )
            .await?;
        }
        let Some(reading) = readings.get(&c.txid) else {
            out.unread.push(c.output_id);
            continue;
        };
        // An output number no transaction has names no coin to judge.
        let Ok(vout) = u32::try_from(c.vout) else {
            out.unread.push(c.output_id);
            continue;
        };
        // The gate's own holds, then the Genesis hold (#634).
        let hold = coin_hold(reading, &dead, c.origin, &c.txid, opts)
            .map(|(reason, fault)| (reason, fault, None))
            .or_else(|| {
                opts.genesis_held(c.output_id)
                    .map(|held| (held.reason.clone(), None, Some(held.holder)))
            });
        let listed = |(reason, headers_fault, before_genesis)| HeldCoin {
            outpoint: format!("{}.{}", c.txid, c.vout),
            satoshis: c.satoshis,
            word: reading.word.to_string(),
            origin: c.origin,
            age_minutes: c.age_minutes,
            reason,
            headers_fault,
            before_genesis,
            output_id: c.output_id,
        };
        let beyond = || beyond_the_word(reading, c.origin, (&c.txid, vout), opts);
        if let Some(hold) = hold {
            out.held.push(listed(hold));
        } else if let Some(reason) = beyond() {
            // The library's label names a payment, not a coin of it: a scoped
            // word's coins are the offer.
            let coin = listed((reason, None, None));
            out.beyond.insert(c.output_id);
            if c.librarys && !opts.allow_pending.is_on() {
                out.unproven.push(coin);
            } else {
                out.held.push(coin);
            }
        } else if covered {
            out.unread.push(c.output_id);
        } else {
            out.offered.push((c.output_id, c.satoshis));
        }
    }
    cap_offer(&mut out, OFFER_CAP);
    Ok(out)
}

/// At most `cap` ([`OFFER_CAP`]) coins offered: the largest by value stay
/// offered (in the order read), the rest go unread and are counted in
/// `capped`, so a refusal names them.
fn cap_offer(out: &mut Assessment, cap: usize) {
    if out.offered.len() <= cap {
        return;
    }
    let mut by_value: Vec<usize> = (0..out.offered.len()).collect();
    by_value.sort_by(|a, b| out.offered[*b].1.cmp(&out.offered[*a].1).then(a.cmp(b)));
    let mut keep = vec![false; out.offered.len()];
    for i in &by_value[..cap] {
        keep[*i] = true;
    }
    let offered = std::mem::take(&mut out.offered);
    let mut capped = Capped {
        coins: 0,
        satoshis: 0,
        cap,
    };
    for (coin, kept) in offered.into_iter().zip(keep) {
        if kept {
            out.offered.push(coin);
        } else {
            out.unread.push(coin.0);
            capped.coins += 1;
            capped.satoshis += coin.1;
        }
    }
    out.capped = Some(capped);
}

/// A named outpoint; for an input of a payment a `sendWith` names, the
/// payment that already spends it.
pub struct NamedInput {
    outpoint: (String, u32),
    payment: Option<send_with::Spender>,
}

impl NamedInput {
    fn of_payment(outpoint: (String, u32), payment: send_with::Spender) -> Self {
        Self {
            payment: Some(payment),
            ..Self::from(outpoint)
        }
    }
}

impl From<(String, u32)> for NamedInput {
    fn from(outpoint: (String, u32)) -> Self {
        Self {
            outpoint,
            payment: None,
        }
    }
}

impl From<&bsv_sdk::wallet::CreateActionInput> for NamedInput {
    fn from(input: &bsv_sdk::wallet::CreateActionInput) -> Self {
        Self {
            outpoint: (input.outpoint.txid.to_string(), input.outpoint.vout),
            payment: None,
        }
    }
}

/// The coins a caller named (`createAction`'s `inputs`), judged coin by
/// coin in record order: frozen, locked (`spent_by`), then an
/// unspendable record with no spender whose transaction is not sent. Such a
/// record of a `completed` or `unproven` transaction, and any coin of a
/// failed one, is the library's to refuse, but for a payment a `sendWith`
/// names; they and a live coin with flag 1 read their creator. Returns every named coin it
/// holds. An outpoint that is
/// not one of this wallet's outputs is left to the toolbox (#746): the
/// caller's own input, carried whole in its `inputBEEF`, or the toolbox's
/// refusal. When `retry` (the
/// named door's read) and the header service did not answer for a reading
/// of the call (a creator's or a lineage candidate's), those readings are
/// read once more after [`HEADER_RETRY_PAUSE`] (#59), through
/// [`read_batch`] as the allocation's are, and the dead set is derived
/// after; without it the header service is read once.
///
/// An input of a payment a `sendWith` names ([`send_with`]) is judged the
/// same but for its own payment: being spent by it, or listed by its own
/// refusal hold, does not hold the coin, and an input that is not a coin of
/// this wallet is the payment's as it was made.
pub async fn assess_named<V: WalletServices + ?Sized>(
    coins: UserCoins<'_>,
    services: &V,
    opts: &GateOptions,
    named: &[NamedInput],
    retry: bool,
) -> std::result::Result<Vec<HeldCoin>, GateError> {
    let storage = coins.storage;
    opts.pull_feed_at_use().await;
    let frozen = crate::tracker_host::frozen_outpoints(storage, coins.user_id)
        .await
        .map_err(GateError::Gate)?;
    let mut named_coins = Vec::new();
    for input in named {
        let (txid, vout) = &input.outpoint;
        let txid = txid.to_ascii_lowercase();
        let row = coins
            .outpoint(&txid, *vout)
            .await
            .map_err(GateError::Gate)?;
        if let Some(r) = row {
            named_coins.push((txid, *vout, r, input.payment.as_ref()));
        }
    }
    let withheld = Withheld::read(storage).await.map_err(GateError::Gate)?;
    let record_hold = |txid: &str, vout: u32, r: &SqliteRow, by: Option<&send_with::Spender>| {
        let frozen = frozen.contains(&(txid.to_string(), i64::from(vout)));
        named_record_hold(r, frozen, by.map(|p| p.id)).or_else(|| {
            withheld
                .reason_but_of(txid, i64::from(vout), by.map(|p| p.txid.as_str()))
                .map(|reason| (REFUSAL_HELD.to_string(), reason))
        })
    };
    // Only an eligible coin whose record does not hold it needs its creator read.
    let creators: Vec<Pair> = named_coins
        .iter()
        .filter(|(t, v, r, by)| record_hold(t, *v, r, *by).is_none())
        .map(|(t, _, r, _)| (t.clone(), r.get("merkle_path")))
        .collect();
    let any_made = named_coins.iter().any(|(t, _, r, _)| {
        r.get::<i64, _>("is_outgoing") != 0 && creators.iter().any(|(c, _)| c == t)
    });
    let lineage = lineage_of(coins, any_made).await.map_err(GateError::Gate)?;
    // One reading of the creators and the lineage's candidates holding a
    // proof, against one read of the headers and retried together: one
    // word per creator.
    let proofs = lineage.proofs(&creators);
    let mut reads = creators;
    join_pairs(&mut reads, proofs);
    let mut readings = HashMap::new();
    if !reads.is_empty() {
        read_batch(
            storage,
            services,
            &opts.tick(),
            (&reads, retry, opts.header_retry_pause),
            &mut readings,
            &mut Assessment::default(),
        )
        .await
        .map_err(GateError::Gate)?;
    }
    let dead = lineage.dead(&readings);
    let mut held = Vec::new();
    for (txid, vout, r, by) in named_coins {
        let origin = if r.get::<i64, _>("is_outgoing") != 0 {
            Origin::Made
        } else {
            Origin::Received
        };
        let reading = readings.get(&txid);
        let mut headers_fault = None;
        let (word, reason) = if let Some((word, reason)) = record_hold(&txid, vout, &r, by) {
            (word, Some(reason))
        } else {
            match reading {
                Some(reading) => {
                    let judged = coin_hold(reading, &dead, origin, &txid, opts);
                    // The library judges a received coin it does not hold as
                    // proven, but it is not told a word's coins, and it
                    // judges no coin of a payment already made. A coin that is
                    // no change of ours, named in `inputs`, keeps this wallet's
                    // hold as on every other road of this line: the library's
                    // `inputs` path reads the node's word alone today (toolbox
                    // `create_action/inputs.rs:60-73`; `must_spend.rs:157`
                    // reads the caller's word too), and whether such a coin is
                    // spent or refused with no word is becoming ONE setting of
                    // the library's (`received_take`, its issue 1088). This line
                    // goes with the pin of that change, at either value.
                    let ours = by.is_some()
                        || opts.allow_pending.is_on()
                        || r.get::<i64, _>("change") == 0
                        || r.get::<i64, _>("librarys") == 0;
                    let beyond = || beyond_the_word(reading, origin, (&txid, vout), opts);
                    let reason = match judged {
                        Some((reason, fault)) => {
                            headers_fault = fault;
                            Some(reason)
                        }
                        None => ours.then(beyond).flatten(),
                    };
                    (reading.word.to_string(), reason)
                }
                None => ("unknown".to_string(), Some("not read".to_string())),
            }
        };
        if let Some(reason) = reason {
            held.push(HeldCoin {
                outpoint: format!("{txid}.{vout}"),
                satoshis: u64::try_from(r.get::<i64, _>("satoshis")).unwrap_or(0),
                word,
                origin,
                age_minutes: r.get::<Option<i64>, _>("age").unwrap_or(0).max(0),
                reason,
                headers_fault,
                before_genesis: None,
                output_id: r.get("output_id"),
            });
        }
    }
    Ok(held)
}

/// A named coin's record before its creator: frozen, spent by, then `spendable = 0` with no spender.
/// That record holds by its status, `not spendable until it is sent`; lost, on
/// `completed` or `unproven`, and a coin of a failed transaction are the
/// library's to refuse, and are held here only for a `sendWith`. They and a
/// live coin with flag 1 proceed to the creator. `check_scope` keeps its own reads and 400 text:
/// `spent by <holder>`, while this door adds `(unproven)` or `(failed)`.
/// Its broader status refusal belongs to the scoped domain (#63, #197).
/// `payment` is the action the coin is judged for when it already spends it
/// ([`send_with`]): its own lock is not a hold.
fn named_record_hold(
    row: &SqliteRow,
    frozen: bool,
    payment: Option<i64>,
) -> Option<(String, String)> {
    if frozen {
        return Some(("frozen".to_string(), FROZEN.to_string()));
    }
    let spent_by: Option<i64> = row.get("spent_by");
    let own = spent_by.is_some() && spent_by == payment;
    if spent_by.is_some() && !own {
        return Some((
            "locked".to_string(),
            spent_by_reason(
                &row.get::<Option<String>, _>("holder").unwrap_or_default(),
                row.get::<Option<String>, _>("spender_status").as_deref(),
            ),
        ));
    }
    let status: String = row.get("status");
    // The library refuses such a coin named by a caller, whatever its flag
    // (#746). A payment already made it queues for a later post with no look
    // at its ancestors (toolbox `process_action.rs`), so a `sendWith` keeps
    // this hold.
    if status == "failed" {
        return payment.map(|_| (status, FAILED.to_string()));
    }
    if status == "nosend" {
        let reason = not_sent_reason(&status);
        return Some((status, reason));
    }
    let spendable: i64 = row.get("spendable");
    if spendable != 0 || spent_by.is_some() {
        return None;
    }
    if offered_status(&status) {
        // As a failed creator's: the library's to refuse, but for a payment
        // already made, whose coins it does not read again.
        return payment.map(|_| ("lost".to_string(), LOST.to_string()));
    }
    let reason = not_sent_reason(&status);
    Some((status, reason))
}

/// Heal the holds a 0.15 process left: every coin listed in
/// `spend_gate_holds` that still reads `change = 0` is change again, and the
/// list is emptied, in one transaction. 0.15 held the coins it did not offer
/// for the call and restored them after; a call that did not finish left its
/// holds behind. From 0.16 the gate offers instead and writes no hold, so
/// the table is read only here (kept readable for this; nothing writes a
/// row). Run once at `daemon` and `serve` start (and on the next served
/// request when that failed), and in a spending command's gated path
/// ([`heal_before_spend`]); a store without the table is left untouched.
/// Returns the coins made change again.
pub async fn heal_holds(storage: &StorageSqlx) -> Result<u64> {
    if !crate::store::has_column(storage.pool(), "spend_gate_holds", "output_id").await? {
        return Ok(0);
    }
    let mut tx = storage.write_tx().await?;
    let healed = sqlx::query(
        "UPDATE outputs SET change = 1 WHERE change = 0 \
         AND output_id IN (SELECT output_id FROM spend_gate_holds)",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query("DELETE FROM spend_gate_holds")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(healed)
}

/// [`heal_holds`] only when there is a hold to heal: a read on the reader
/// first (the table, then `EXISTS` a row), so a store with nothing to heal
/// never queues for the writer. Returns the coins made change again.
pub async fn heal_if_held(storage: &StorageSqlx) -> Result<u64> {
    if !crate::store::has_column(storage.pool(), "spend_gate_holds", "output_id").await? {
        return Ok(0);
    }
    let held: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM spend_gate_holds)")
        .fetch_one(storage.pool())
        .await?;
    if !held {
        return Ok(0);
    }
    heal_holds(storage).await
}

/// The heal in a spending command's gated path (`send`, `drain`, `split`,
/// `gift-send`): a user who never runs `daemon` or `serve` still gets back
/// the coins a 0.15 process held. Logged either way, never the command's
/// error: a coin left held is only not offered, and the gate's refusal
/// stays true.
///
/// Then one round of the close step for the holds of beaten payments, when
/// one is open ([`crate::refusal_hold::beaten::close_before_spend`]), so that
/// the same user gets back the coins of a payment whose competitor is deep
/// enough by now.
pub async fn heal_before_spend<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    tick: &TickOptions,
) {
    match heal_if_held(storage).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(
            coins = n,
            "spend gate: healed the holds a 0.15 process left"
        ),
        Err(e) => tracing::warn!(
            error = %e,
            "spend gate: the holds a 0.15 process left were not healed"
        ),
    }
    crate::refusal_hold::beaten::close_before_spend(storage, services, tick).await;
}

/// The offer the library is handed: the coins the gate offers, then, up to the
/// offer's cap, the received coins not proven yet of a call that gives no word,
/// which the library judges by its own rule. The library's label is the
/// caller's word and never added here: a received coin the gate reads as mined
/// while the library has not completed its transaction is the library's to
/// judge as any other (#746).
fn for_the_library(assessment: &Assessment) -> Vec<i64> {
    let mut offer = assessment.offer();
    let room = OFFER_CAP.saturating_sub(offer.len());
    offer.extend(assessment.unproven.iter().map(|c| c.output_id).take(room));
    offer
}

/// One toolbox call, offered the coins the assessment offers: the door.
async fn run_offered<V: WalletServices + Send + Sync + 'static>(
    wallet: &Wallet<StorageSqlx, V>,
    args: CreateActionArgs,
    originator: &str,
    assessment: &Assessment,
) -> std::result::Result<CreateActionResult, GateError> {
    let offer = for_the_library(assessment);
    let answer = wallet
        .create_action_offering(args, Some(originator), &offer, &[])
        .await;
    #[cfg(test)]
    let _ = tests::AT_THE_DOOR.try_with(|at| at());
    answer.map_err(GateError::of_build)
}

/// `createAction` through the gate: the toolbox allocates only coins the
/// gate offers. The caller holds the spending lock.
pub async fn create_action<V: WalletServices + Send + Sync + 'static>(
    wallet: &Wallet<StorageSqlx, V>,
    mut args: CreateActionArgs,
    originator: &str,
    opts: &GateOptions,
) -> std::result::Result<CreateActionResult, GateError> {
    // BRC-237, ahead of the door: a caller's `inputBEEF` with a proven
    // entry of exactly 64 bytes is refused by name before anything is read.
    if let Some(input_beef) = args.input_beef.as_deref() {
        crate::proof_length::screen_beef(input_beef)
            .map_err(|refused| GateError::Scope(refused.to_string()))?;
    }
    let coins = UserCoins::from_wallet(wallet)
        .await
        .map_err(GateError::Gate)?;
    // A scoped word names coins this wallet could spend under it, or it is
    // the caller's error (#63), before anything is read for the action.
    check_action_scope(coins, opts, tells_why(&opts.sender, &args)).await?;
    // The payments a `sendWith` names are judged before anything is built or
    // sent; a call that names them alone builds nothing.
    let named = send_with::Named::admit(coins, wallet.services(), opts, &args).await?;
    named.give_to(&mut args);
    let made = if send_with::only_sends(&args) {
        strip_rule_label(&mut args.labels);
        send_with::send(wallet, args, originator).await
    } else {
        build(coins, wallet, args, originator, opts).await
    };
    named.answer(wallet.storage(), made).await
}

/// [`create_action`] of a call that builds an action.
async fn build<V: WalletServices + Send + Sync + 'static>(
    coins: UserCoins<'_>,
    wallet: &Wallet<StorageSqlx, V>,
    mut args: CreateActionArgs,
    originator: &str,
    opts: &GateOptions,
) -> std::result::Result<CreateActionResult, GateError> {
    let named: Vec<NamedInput> = args.inputs.iter().flatten().map(NamedInput::from).collect();
    if !named.is_empty() {
        // A reading the header service did not answer for, a named coin's
        // creator or a lineage candidate, is read once more (#59), as the
        // allocation's are.
        let held = assess_named(coins, wallet.services(), opts, &named, true).await?;
        from::reject_held(held)?;
    }
    // The action carries the word it was created under (R1 (d)) as its
    // label: the toolbox writes it inside the action's one transaction, and
    // nothing is written after the door.
    // A caller's own copy of the label is stripped first (F4 of the #44 CLI
    // review): only the door's word writes it.
    action_rule_labels(&mut args, &opts.allow_pending);
    let made = run_gated(coins, wallet, args, originator, opts).await?;
    signed(wallet.storage(), &made).await;
    Ok(made)
}

/// The create door's word (#659): an action the toolbox signed is `built`
/// from its signing ([`crate::tracker_host::signed_word`]), its post's take
/// heard from the broadcast memory. An unsigned template carries no txid
/// and gets no row.
pub(crate) async fn signed(storage: &StorageSqlx, made: &CreateActionResult) {
    if let Some(txid) = made.txid.as_ref() {
        crate::tracker_host::signed_word(storage, &txid.to_string()).await;
    }
}

/// The satoshis a call asks its originator's spending power for: its outputs'
/// sum (W6). At 0, a call that only sends among them, no power is asked.
pub(crate) fn amount_of(args: &CreateActionArgs) -> u64 {
    let sums = args.outputs.iter().flatten().map(|o| o.satoshis);
    sums.fold(0, u64::saturating_add)
}

/// Whether `sender` is told why a coin its scope names is refused: the owner,
/// and an origin admitted to spend for this very call. Any page can make a
/// call that asks no spending power, and the reason would tell it what this
/// wallet holds.
fn tells_why(sender: &send_with::Sender, args: &CreateActionArgs) -> bool {
    matches!(sender, send_with::Sender::Owner) || amount_of(args) > 0
}

/// Refuse a scoped word naming a coin it does not reach ([`check_scope`]):
/// with the reason if the caller is `told`, else logged and left out.
async fn check_action_scope(
    coins: UserCoins<'_>,
    opts: &GateOptions,
    told: bool,
) -> std::result::Result<(), GateError> {
    let refused = check_scope(coins, opts.allow_pending.named()).await;
    let Some((coin, why)) = refused.map_err(GateError::Gate)? else {
        return Ok(());
    };
    let what = "a received coin this wallet could spend under it";
    if told {
        let refusal = named_refusal("allowPending: received", &coin, what, &why);
        return Err(GateError::Scope(refusal));
    }
    tracing::info!(sender = ?opts.sender, %coin, %why, "allowPending: a named coin refused");
    Err(GateError::Scope(format!(
        "Invalid argument: allowPending: received names {coin}, which is not {what}"
    )))
}

/// The labels the door's word adds, after a caller's own copies are stripped:
/// R1 (d)'s record, with one label for each coin a scoped word named, and the
/// library's own word, one to one: [`TOOLBOX_RECEIVED_LABEL`] for the whole
/// word, `underReceivedRule:<txid>` for each payment a scoped word names a
/// coin of. Without the word the gate hands over none, whatever the caller
/// sent.
fn action_rule_labels(args: &mut CreateActionArgs, rule: &AllowPending) {
    strip_rule_label(&mut args.labels);
    let labels = match rule {
        AllowPending::Off => return,
        AllowPending::Received => vec![TOOLBOX_RECEIVED_LABEL.to_string()],
        AllowPending::ReceivedOnly(coins) => {
            let payments: BTreeSet<&str> = coins.iter().map(|(txid, _)| txid.as_str()).collect();
            let payments = payments.into_iter();
            let payments = payments.map(|txid| format!("{TOOLBOX_RECEIVED_LABEL}:{txid}"));
            let coins = coins.iter();
            let coins = coins.map(|(txid, vout)| format!("{RECEIVED_COIN_LABEL}:{txid}.{vout}"));
            payments.chain(coins).collect()
        }
    };
    let record = [RECEIVED_PENDING_LABEL.to_string()];
    let its = args.labels.get_or_insert_with(Vec::new);
    its.extend(record.into_iter().chain(labels));
}

/// The header service's error a coin is held on.
fn service_error(coin: &HeldCoin) -> Option<String> {
    coin.headers_fault.clone()
}

/// The header service's error when it is the reading's fault: the words
/// [`hold_reason`] gives after `headers unavailable: `.
fn headers_error(reading: &CreatorReading) -> Option<String> {
    reading.fault.clone().filter(|_| reading.headers_fault)
}

/// Why a named outpoint is refused when it is not an output of this wallet:
/// the scoped word's ([`check_scope`]) and `--from`'s.
pub const NOT_HELD: &str = "not a coin of this wallet";

/// The caller's error for a coin it names (the 400 of [`GateError::Scope`]):
/// `word` names `outpoint`, which is not `what`, because `why`.
fn named_refusal(word: &str, outpoint: &str, what: &str, why: &str) -> String {
    format!("Invalid argument: {word} names {outpoint}, which is not {what}: {why}")
}

/// A transaction status the offer path reads a coin of ([`candidates`]:
/// `completed` or `unproven`).
fn offered_status(status: &str) -> bool {
    matches!(status, "completed" | "unproven")
}

/// The coins a scoped word names (#63), checked before the door: each must
/// be a received coin this wallet could spend under the word (an output of
/// ours, change of the default basket, not consumed, not frozen or lost,
/// its transaction `completed` or `unproven`, not an action of ours). The
/// first that is not is answered with why, for the caller's error: the word
/// never reaches own change, a nosend, a coin another action consumed, a
/// coin its own record holds (frozen, or lost: the store's `spendable = 0`
/// with no spender, #165), or a coin that is not ours. A named coin already
/// mined is offered as any mined coin is: the word is moot for it, not
/// wrong.
///
/// Not ours and own change are read before the coin's word begins: the
/// scoped word names received coins only, so both are its domain (#197, the
/// owner's ruling). For the received coin left, the order is the Lean's
/// `coinWord` (`lean/Wallet.lean`): frozen, then the lock (spent by, then
/// lost), then the creator's word (the transaction's status), then the
/// basket and change. Lost carries the qualifier the offer path has ([`candidates`]
/// keeps only a `completed` or `unproven` transaction before it reads
/// spendable): it is the store's `spendable = 0` with no spender on such a
/// transaction. A `failed` transaction's `spendable = 0` is the toolbox's own
/// write at the failure (0.13.0 `mark_internalized_tx_failed`), so a failed
/// coin reads its status, never lost; a failed and frozen coin reads frozen,
/// and a spent coin of any status reads spent by.
async fn check_scope(
    coins: UserCoins<'_>,
    named: &[(String, u32)],
) -> Result<Option<(String, String)>> {
    if named.is_empty() {
        return Ok(None);
    }
    let storage = coins.storage;
    let frozen = crate::tracker_host::frozen_outpoints(storage, coins.user_id).await?;
    for (txid, vout) in named {
        let row = coins.outpoint(txid, *vout).await?;
        let why = match row {
            None => NOT_HELD.to_string(),
            Some(r) => {
                let status: String = r.get("status");
                if r.get::<i64, _>("is_outgoing") != 0 {
                    "own change of an action of this wallet, not a received coin".to_string()
                } else if frozen.contains(&(txid.to_ascii_lowercase(), i64::from(*vout))) {
                    FROZEN.to_string()
                } else if r.get::<Option<i64>, _>("spent_by").is_some() {
                    format!(
                        "spent by {}",
                        r.get::<Option<String>, _>("holder")
                            .unwrap_or_else(|| "an action of this wallet".to_string())
                    )
                } else if offered_status(&status) && r.get::<i64, _>("spendable") == 0 {
                    LOST.to_string()
                } else if !offered_status(&status) {
                    format!("its transaction is {status}")
                } else if r.get::<Option<String>, _>("basket").as_deref() != Some("default")
                    || r.get::<i64, _>("change") != 1
                {
                    "not a change coin of the default basket".to_string()
                } else {
                    continue;
                }
            }
        };
        return Ok(Some((format!("{txid}:{vout}"), why)));
    }
    Ok(None)
}

async fn run_gated<V: WalletServices + Send + Sync + 'static>(
    coins: UserCoins<'_>,
    wallet: &Wallet<StorageSqlx, V>,
    args: CreateActionArgs,
    originator: &str,
    opts: &GateOptions,
) -> std::result::Result<CreateActionResult, GateError> {
    let outputs = amount_of(&args);
    let need = outputs.saturating_add(FEE_MARGIN);
    let first = assess_inner(coins, wallet.services(), opts, Some(need), true)
        .await
        .map_err(GateError::Gate)?;
    let lazy = !first.unread.is_empty();
    match run_offered(wallet, args.clone(), originator, &first).await {
        Ok(result) => return Ok(result),
        // An unspendable coin in the lazy offer: the coins not read may
        // cover without it (F7 of the #44 CLI review).
        Err(GateError::Wallet(bsv_sdk::Error::WalletRefusal {
            class: WalletRefusalClass::InvalidOperation,
            ..
        })) if lazy => {}
        // A coin past the first offer may need no root nobody could look up.
        Err(GateError::CouldNotLook(_)) if lazy => {}
        Err(GateError::Wallet(e)) if is_shortfall(&e) => {
            if !lazy {
                return Err(
                    refusal((coins, wallet.identity_key()), opts, &first, &e, outputs).await,
                );
            }
        }
        Err(e) => return Err(e),
    }
    // The lazy read left coins unread: read every coin and try once more
    // (the header service read once more only if the first read did not).
    let full = assess_inner(coins, wallet.services(), opts, None, !first.headers_retried)
        .await
        .map_err(GateError::Gate)?;
    match run_offered(wallet, args, originator, &full).await {
        Err(GateError::Wallet(e)) if is_shortfall(&e) => {
            Err(refusal((coins, wallet.identity_key()), opts, &full, &e, outputs).await)
        }
        answer => answer,
    }
}

/// The library's typed shortfall.
fn is_shortfall(e: &bsv_sdk::Error) -> bool {
    matches!(
        e,
        bsv_sdk::Error::WalletRefusal {
            class: WalletRefusalClass::InsufficientFunds,
            ..
        }
    )
}

/// The funds' refusal, or "could not verify now" (#59) when the coins held
/// on the header service's fault, with what was offered, reach `outputs`
/// (the outputs' sum, the floor of what the action needs: a shortfall they
/// could not have covered is the funds' refusal whatever the service said).
async fn refusal(
    (coins, identity_key): (UserCoins<'_>, &str),
    opts: &GateOptions,
    assessment: &Assessment,
    e: &bsv_sdk::Error,
    outputs: u64,
) -> GateError {
    let mut held = assessment.held.clone();
    held.extend(assessment.unproven.iter().cloned());
    match locked(coins).await {
        Ok(mut l) => held.append(&mut l),
        Err(fault) => return GateError::Gate(fault),
    }
    let on_fault: u64 = held
        .iter()
        .filter(|c| c.headers_fault.is_some())
        .map(|c| c.satoshis)
        .sum();
    let headers_fault =
        if on_fault > 0 && assessment.offered_satoshis().saturating_add(on_fault) >= outputs {
            held.iter().find_map(service_error)
        } else {
            None
        };
    // For the text alone, after everything the refusal decides: a failed read
    // is logged and leaves these coins out. One marked since the gate read it
    // is listed already.
    match marked(coins).await {
        Ok(mut coins) => {
            coins.retain(|c| held.iter().all(|h| h.output_id != c.output_id));
            held.append(&mut coins);
        }
        Err(fault) => {
            tracing::warn!(error = %fault, "the coins marked not spendable were not read; the 402 names none");
        }
    }
    // For the text alone too: the library's own word on each received coin
    // that waits.
    let word = &opts.allow_pending;
    let whose = (coins, identity_key);
    if let Err(fault) = waiting::list(whose, word, &assessment.beyond, &mut held).await {
        tracing::warn!(error = %fault, "why received coins wait was not read; the 402 lists what the gate read");
    }
    // The toolbox's own line: a typed refusal's message without bsv-rs's
    // `wallet error: ` Display, any other error as it displays.
    let toolbox = match e {
        bsv_sdk::Error::WalletRefusal { message, .. } => message.clone(),
        other => other.to_string(),
    };
    // A failed read of the holds' sum leaves the clause out and is logged:
    // it never turns the 402 into a 500.
    let sums = crate::store::refusal_hold::beaten::sums(coins.storage.pool()).await;
    let refusal_holds = match sums {
        Ok(sums) if sums.all().0 == 0 => None,
        Ok(sums) => Some(Box::new(sums)),
        Err(fault) => {
            tracing::warn!(error = %fault, "refusal holds: the held sum was not read; the 402 names none");
            None
        }
    };
    GateError::Refused(Refusal {
        toolbox,
        offered_satoshis: assessment.offered_satoshis(),
        held,
        capped: assessment.capped,
        headers_fault,
        refusal_holds,
    })
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a test's own small literals"
)]
mod tests;
