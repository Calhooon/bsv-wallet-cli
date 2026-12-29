//! The stack's wallet-gate vectors replayed against the spend gate (#130,
//! bsv-stack-lean #184): every row of `tests/vectors/wallet_gate_vectors.json`
//! is the Lean evaluator's answer (`lean/Wallet.lean` `offerableUnder` and
//! the definitions it calls) for one coin at one step of a witness trace,
//! and this test asks the CLI's gate the same question about the same state.
//!
//! The copy is pinned by `tests/vectors/wallet_gate_vectors.pin` (the stack's
//! commit and the file's sha256), checked before any row is read. For each
//! row a fresh in-memory store is built in the store's own records: the
//! creator's action (`is_outgoing` for `made`), the coin (its satoshis, its
//! lock as `spent_by` a live or a completed action of ours, `lost` as the
//! relinquished record `spendable = 0`), the creator's evidence as the host
//! keeps it (the toolbox's `proven_txs` path for `mined`; the tracker's row
//! for `built`, the hints `heard` stores for `announced` and `seen`, a stored
//! reorg for `stale`, a stored fork for the suspect mark, a stored verdict
//! for `rejected` and `conflicted`), for a row whose creator's lineage is
//! dead a conflicted parent of ours whose change the creator spent
//! (`gate_vectors_store::dead_parent`), and the mock header service at the row's tip with the
//! row's root at the creator's proof height. The gate is then asked
//! through its public doors, nothing restated here:
//!
//! - `read_creators`: the creator's reading. Its word must be the row's: a
//!   difference is this test's construction failing, never a finding. Its
//!   suspect mark is read after the guard (which never clears it, #164) and
//!   is compared.
//! - `lineage_candidates` and `Lineage::dead`: the creator's lineage, against
//!   `dead_lineage` (#163), a candidate's proof read as the gate reads it.
//! - `hold_reason` on that reading: the creator's door (`door_spendable`;
//!   `guard_depth` where the reason names the depth).
//! - the wallet library's own create step ([`librarys`]), where the gate
//!   leaves a received coin not proven yet to it (#746): its refusal is the
//!   door's answer. So is its refusal of a named coin the wallet does not
//!   hold ([`not_held`]).
//! - `assess_named` (a named input) and `assess` (the allocation's offer):
//!   `offerable`, and `offerable_clause` from the hold's reason. A row with
//!   `allow_received` true is asked under the plain word and under the
//!   scoped word naming its coin (#63); both must answer the row.
//!
//! A difference between the gate and the row is a finding: it is listed,
//! row and field, in `tests/vectors/wallet_gate_divergences.json` with the
//! finding it belongs to, and the list is exact (a new difference fails, a
//! listed one that no longer differs fails). Rows the CLI cannot hold are
//! in [`CANNOT_BE_HELD`] and rows not run in [`NOT_RUN`], exact too, and the
//! four classes sum to the rows. docs/GATE-VECTORS.md is the page.

mod gate_vectors_store;

use bsv_wallet_toolbox::WriteOne;
use std::collections::{BTreeMap, BTreeSet};

use bsv_sdk::primitives::hash::sha256;
use bsv_wallet_cli::spend_gate::{
    assess, assess_named, hold_reason, lineage_candidates, AllowPending, GateOptions, Origin,
    UserCoins, TOOLBOX_RECEIVED_LABEL,
};
use bsv_wallet_cli::tracker_host::{read_creators, TickOptions};
use bsv_wallet_toolbox::storage::{AuthId, CreateActionDoor, WalletStorageWriter};
use gate_vectors_store::{b, build, height, insert_output, key_of, n, s, Built};
use serde_json::Value;

const VECTORS: &[u8] = include_bytes!("vectors/wallet_gate_vectors.json");
const PIN: &str = include_str!("vectors/wallet_gate_vectors.pin");
const DIVERGENCES: &str = include_str!("vectors/wallet_gate_divergences.json");
const ROWS: usize = 1330;

/// A reason and the rows it covers, each `case | step | coin`: the rows
/// under both values of the action's word (`allow_received`).
type Rows = (&'static str, &'static [&'static str]);

/// The rows whose state this door cannot hold, by reason. Exact: a row that
/// leaves this class, or a listed row the file does not have, fails the test.
const CANNOT_BE_HELD: &[Rows] = &[
    (
        ABANDONED,
        &[
            "WalletGate.contendedSteps | step 5 | T1.0",
            "Wallet.Check.heldGivenUp | step 2 | B.0",
            "Wallet.Default.Check.abortedParentChild | step 4 | T.0",
        ],
    ),
    (
        HANDED,
        &[
            "Wallet.Forms (cancel at handed) | step 6 | T.0",
            "Wallet.Forms (cancel at handed) | step 7 | T.0",
            "Wallet.Forms (cancel at handed) | step 8 | T.0",
            "Wallet.Forms (same seller at handed) | step 6 | T.0",
            "Wallet.Forms (same seller at handed) | step 7 | T.0",
            "Wallet.Handed (our own change) | step 3 | T.0",
            "Wallet.Handed (a received coin) | step 2 | B.0",
        ],
    ),
    (
        HELD_DOOR,
        &[
            "Wallet.Check.heldSeen (the word, mined) | step 1 | B.0",
            "Wallet.Check.heldSeen (the word, mined) | step 2 | B.0",
            "Wallet.Check.heldSeen (the word, mined) | step 3 | B.0",
            "Wallet.Check.heldSeen (the word, mined) | step 4 | B.0",
            "Wallet.Check.heldProofThenReorg | step 1 | B.0",
            "Wallet.Check.heldProofThenReorg | step 2 | B.0",
            "Wallet.Check.heldProofThenReorg | step 3 | B.0",
            "Wallet.Check.heldProofThenReorg | step 4 | B.0",
            "Wallet.Check.heldGivenUp | step 1 | B.0",
        ],
    ),
];

/// The rows not run, by reason, with what ends it. Exact, as
/// [`CANNOT_BE_HELD`] is. No row of this pin is computed at a spend depth
/// above one, so [`DEPTH`] lists none.
const NOT_RUN: &[Rows] = &[
    (ABOVE_TIP, &["Wallet.Check.depth_floor | step 1 | F.0"]),
    (DEPTH, &[]),
];

const ABANDONED: &str = "the creator's word is abandoned: no store this wallet opens keeps that \
     word. An action given up before it was announced is the wallet library's `failed`, the \
     status every other ended payment has";

const HANDED: &str = "the creator's word is handed: this host feeds its tracker no hand-over, so \
     no row of it reads `handed`; the library's memory of one is read as no word \
     (`MemoryHints`)";

const HELD_DOOR: &str = "the creator came through the held door (a body the reader's place rule \
     holds): neither this wallet nor the wallet library keeps that mark on a payment";

const ABOVE_TIP: &str = "the creator is mined at a height above the headers' tip: this door \
     refuses that state by design (a stored proof is checked against the headers on every read, \
     and one above the tip is refused). Ends: only if that design changes";

const DEPTH: &str =
    "the row is computed at a spend depth above one, which the wallet library does \
     not read yet. Ends: with Calhooon/bsv-wallet-toolbox-rs#1083";

/// The answer columns the CLI's gate gives no value for, with why. The rows'
/// inputs they read still drive the replay.
const COLUMNS_NOT_ANSWERED: &[(&str, &str)] = &[
    ("rule_for, rule_for_allows", "the gate names no rule per creator: the host's rule is SPEND_OWN_CHANGE (the made arm) and the action's word (allowPending), read inside hold_reason"),
    ("received_pending, door_word", "the gate's door reads the tracker's word itself; it computes no door word and no received-pending verdict apart from the hold"),
    ("coin_word, coin_word_data", "the gate answers offered or held with a reason; HeldCoin.word is the creator's tracker word, a named unspendable or failed record's transaction status, or locked, frozen, lost, not the coin's word"),
    ("host_answer, host_answer_data", "a row names its door (createAction, internalizeAction, ...) but carries none of its arguments (no BEEF, no outputs), so the host's answer at that door cannot be replayed from the row"),
];

/// The file's other columns this replay does not read, with why. Every column
/// is read, in [`COLUMNS_NOT_ANSWERED`] or here (`every_column_is_accounted_for`).
const COLUMNS_NOT_READ: &[(&str, &str)] = &[
    ("offerable_hold, offerable_hold_clause, offerable_cut, offerable_cut_clause, offerable_cut_named, offerable_machine, offerable_one", "answers of the model's later machines (a received coin offered at `seen` with no word, own change under no setting); this replay compares offerable, the guard under the row's own host rules and word"),
    ("creator_over_unproven, coin_contested", "marks offerable does not read; they are not planted, so a row that carries one agrees on offerable alone (offerable_cut and offerable_one read them)"),
    ("machine, params, host_rules, host_rule_made_allows, host_rule_received, headers, store_contended, store_wait_ms", "names and settings the replay does not take: SPEND_OWN_CHANGE is on where host_rule_made names a rule, whatever words that rule allows"),
    ("creator_under_received_rule", "the label of the action that made the creator; the gate judges the creator by its word"),
];

/// The columns the replay reads, as inputs or as answers it compares.
const COLUMNS_READ: &str = "case, scenario, step, coin, allow_received, door, spend_depth, \
     headers_tip, host_rule_made, coin_held, coin_satoshis, coin_frozen, coin_lock, \
     coin_lock_txid, creator, creator_held, creator_origin, creator_word, creator_word_data, \
     creator_suspect, creator_proof_height, creator_proof_root, header_root_at_proof_height, \
     dead_lineage, guard_depth, door_spendable, offerable, offerable_clause, creator_no_send, \
     creator_held_door, label";

/// Why the row is not replayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unreplayed {
    CannotBeHeld(&'static str),
    NotRun(&'static str),
}

/// Why this row is not replayed, or `None`. Read from the row alone.
fn unreplayed(row: &Value) -> Option<Unreplayed> {
    use Unreplayed::{CannotBeHeld, NotRun};
    let word = s(row, "creator_word");
    if n(row, "spend_depth") > Some(1) {
        Some(NotRun(DEPTH))
    } else if word == Some("mined") && n(row, "creator_proof_height") > n(row, "headers_tip") {
        Some(NotRun(ABOVE_TIP))
    } else if word == Some("abandoned") {
        Some(CannotBeHeld(ABANDONED))
    } else if word == Some("handed") {
        Some(CannotBeHeld(HANDED))
    } else if b(row, "creator_held_door") == Some(true) {
        Some(CannotBeHeld(HELD_DOOR))
    } else {
        None
    }
}

/// The Lean clause a hold's reason names.
fn clause_of(reason: Option<&str>) -> String {
    let Some(reason) = reason else {
        return "offered".to_string();
    };
    let clause = if reason.starts_with("frozen") {
        "frozen"
    } else if reason.starts_with("spent by")
        || reason.starts_with("lost:")
        || (reason.starts_with("its transaction is ")
            && reason.ends_with(": not spendable until it is sent"))
    {
        "held by a lock"
    } else if reason.starts_with("suspect:") {
        "creator suspect (fork in progress)"
    } else if reason.starts_with("dead lineage:") {
        "dead lineage"
    } else if reason.ends_with(": never offered") {
        "door: a chain word against the creator"
    } else if reason.contains("; received, no proof;")
        || reason.contains("; received, confirming again;")
        || reason.ends_with("; own change, SPEND_OWN_CHANGE=0")
    {
        "door: no rule for the creator's origin"
    } else if reason.starts_with("depth ") {
        "door: mined, shallower than the guard's depth"
    } else {
        return format!("(unmapped) {reason}");
    };
    clause.to_string()
}

/// A free received coin whose creator is built in the pinned vectors.
async fn free_received_coin() -> (Built, u32) {
    let rows: Value = serde_json::from_slice(VECTORS).unwrap();
    let row = rows["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            b(row, "coin_held") == Some(true)
                && s(row, "coin_lock") == Some("free")
                && b(row, "coin_frozen") == Some(false)
                && s(row, "creator_origin") == Some("received")
                && s(row, "creator_word") == Some("built")
                && unreplayed(row).is_none()
        })
        .expect("a free received coin with a built creator");
    (build(row).await, height(row, "spend_depth").unwrap())
}

/// An unspendable not-yet-sent record maps to the lock clause. Removing the
/// status hold offers these received coins under the word, so it bites. A coin
/// of a failed transaction is the library's to refuse (#746).
#[tokio::test]
async fn a_named_inputs_status_hold_maps_to_its_record_or_creator_clause() {
    let (built, spend_depth) = free_received_coin().await;
    let gate = GateOptions {
        spend_depth,
        own_change: true,
        allow_pending: AllowPending::Received,
        tracker: TickOptions::default(),
        ..GateOptions::default()
    };
    for status in ["nosend", "unsigned", "sending"] {
        built
            .storage
            .mark_internalized_tx_failed(&built.txid)
            .await
            .unwrap();
        sqlx::query("UPDATE transactions SET status = ? WHERE txid = ?")
            .bind(status)
            .bind(&built.txid)
            .write_on(&built.storage)
            .await
            .unwrap();
        let held = assess_named(
            UserCoins::new(&built.storage, built.user),
            &built.services,
            &gate,
            &[(built.txid.clone(), built.vout).into()],
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            held.len(),
            1,
            "{status} was offered under allowPending: received"
        );
        assert_eq!(held[0].word, status);
        assert_eq!(
            held[0].reason,
            format!("its transaction is {status}: not spendable until it is sent")
        );
        assert_eq!(clause_of(Some(&held[0].reason)), "held by a lock");
    }
}

/// The guard's depth a reason names (`depth N: ...`).
fn depth_of(reason: Option<&str>) -> Option<u64> {
    reason?
        .strip_prefix("depth ")?
        .split(':')
        .next()?
        .parse()
        .ok()
}

/// One difference between the gate and a row.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Divergence {
    key: String,
    door: String,
    field: String,
    lean: String,
    cli: String,
}

/// The differences of one row.
struct Checks<'a> {
    row: &'a Value,
    key: String,
    out: &'a mut Vec<Divergence>,
}

impl Checks<'_> {
    /// The row's `field` against the gate's answer through `door`.
    fn field(&mut self, door: &str, field: &str, cli: &dyn std::fmt::Display) {
        let lean = match &self.row[field] {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let cli = cli.to_string();
        if lean != cli {
            self.out.push(Divergence {
                key: self.key.clone(),
                door: door.to_string(),
                field: field.to_string(),
                lean,
                cli,
            });
        }
    }
}

/// The host's settings of the row, with the action's word: off, or for a
/// row with the word the plain word and the scoped word naming its coin.
fn words(row: &Value, built: &Built) -> Vec<(&'static str, GateOptions)> {
    let base = GateOptions {
        spend_depth: height(row, "spend_depth").unwrap(),
        own_change: s(row, "host_rule_made").is_some(),
        allow_pending: AllowPending::Off,
        tracker: TickOptions::default(),
        ..GateOptions::default()
    };
    if b(row, "allow_received") != Some(true) {
        return vec![("", base)];
    }
    let scope = AllowPending::ReceivedOnly(vec![(built.txid.clone(), built.vout)]);
    vec![
        ("", base.clone().with_allow_pending(AllowPending::Received)),
        (" (scoped)", base.with_allow_pending(scope)),
    ]
}

/// THE LIBRARY'S ANSWER for the coin `id` of a received payment not proven
/// yet, or for one marked not spendable with no spender, handed as the door hands it: named to be spent, or in the offer of a
/// plain spend, its label on the action where the caller gave the word. The
/// Lean clause of its refusal; `None` where its rule lets the coin be spent
/// (the row's creator has no ancestry, so the step then ends at its BEEF).
/// Below a node's word the library names the payment, whatever the caller's
/// word; a row with no word says first that no rule was named.
async fn librarys(built: &Built, id: i64, opts: &GateOptions, named: bool) -> Option<&'static str> {
    use bsv_wallet_toolbox::Error;
    const NO_RULE: &str = "door: no rule for the creator's origin";
    let word = opts.allow_pending.is_on();
    let args = serde_json::json!({"description": "gate vectors",
        "labels": if word { vec![TOOLBOX_RECEIVED_LABEL] } else { vec![] },
        "outputs": [{"lockingScript": "51", "satoshis": 1, "outputDescription": "one satoshi"}]});
    let args = serde_json::from_value(args).unwrap();
    let ids = [id];
    let door = CreateActionDoor {
        offer: Some(&ids),
        must_spend: if named { &ids } else { &[] },
        sign_and_process: None,
    };
    let auth = AuthId::with_user_id(format!("02{}", "ab".repeat(32)), built.user);
    let answer = built.storage.create_action_at_door(&auth, args, door).await;
    match answer.map_err(bsv_wallet_toolbox::storage::DoorRefusal::into_error) {
        Err(Error::UnspendableCoin { .. }) => None,
        Err(Error::PaymentHeld { txid, .. }) => {
            assert_eq!(txid, built.txid);
            Some(if word {
                "door: the rule refuses the creator's word"
            } else {
                NO_RULE
            })
        }
        Err(Error::ValidationError(why)) if why.ends_with("does not name underReceivedRule") => {
            Some(NO_RULE)
        }
        Err(Error::ValidationError(why)) if why.ends_with(" is spent or reserved") => {
            Some("held by a lock")
        }
        Err(Error::InsufficientFunds { .. }) if !named => Some(NO_RULE),
        other => panic!("{}: the library answered {other:?}", built.txid),
    }
}

/// THE LIBRARY'S ANSWER for the row's coin named in `inputs`, where the
/// wallet does not hold it: the Lean's clause.
async fn not_held(built: &Built) -> &'static str {
    let outpoint = format!("{}.{}", built.txid, built.vout);
    let args = serde_json::json!({"description": "gate vectors",
        "inputs": [{"outpoint": outpoint, "inputDescription": "no coin", "unlockingScriptLength": 1}],
        "outputs": [{"lockingScript": "51", "satoshis": 1, "outputDescription": "one satoshi"}]});
    let args = serde_json::from_value(args).unwrap();
    let auth = AuthId::with_user_id(format!("02{}", "ab".repeat(32)), built.user);
    let door = CreateActionDoor::default();
    let answer = built.storage.create_action_at_door(&auth, args, door).await;
    match answer.map_err(bsv_wallet_toolbox::storage::DoorRefusal::into_error) {
        Err(bsv_wallet_toolbox::Error::ValidationError(why))
            if why.contains("not found in storage") =>
        {
            "no coin"
        }
        other => panic!("{outpoint}: the library answered {other:?}"),
    }
}

/// Whether the row's creator is a received payment the gate leaves to the
/// library where it does not hold it.
fn left_to_the_library(row: &Value) -> bool {
    s(row, "creator_origin") == Some("received") && s(row, "creator_word") != Some("mined")
}

/// The creator's reading and its door.
async fn creator_checks(checks: &mut Checks<'_>, built: &Built, origin: Origin) {
    let words = words(checks.row, built);
    let tick = TickOptions {
        spend_depth: words[0].1.spend_depth,
        ..TickOptions::default()
    }
    .floored();
    let creators = [(built.txid.clone(), built.proof.clone())];
    let readings = read_creators(&built.storage, &built.services, &tick, &creators)
        .await
        .unwrap();
    let reading = &readings[&built.txid];
    assert_eq!(
        reading.word,
        s(checks.row, "creator_word").unwrap(),
        "{}: the store built for the row reads another creator word (the replay's \
         construction, not the gate)",
        checks.key
    );
    // The mark after the guard, which reads it and never clears it
    // (#164): the gate's answer, compared.
    checks.field("read_creators", "creator_suspect", &reading.suspect);
    // The door with the mark set aside, the guard's door and not the guard
    // recomputed: Wallet.lean `offerableUnder` checks the mark apart from
    // `doorSpendable`, and the gate's hold word says the mark first.
    let mut unmarked = reading.clone();
    unmarked.suspect = false;
    // The creator's door apart from the row's coin, which may be locked: the
    // library is asked for a free one beside it.
    let left = left_to_the_library(checks.row);
    let mut beside = None;
    if let (true, Some(tx_row)) = (left, built.tx_row) {
        let coin = (built.txid.as_str(), built.vout + 1, 1_000);
        beside = Some(insert_output(built, tx_row, coin, true, None).await);
    }
    for (tag, opts) in &words {
        let door = hold_reason(&unmarked, origin, opts);
        let name = format!("hold_reason{tag}");
        let refused = match beside {
            Some(id) if door.is_none() => librarys(built, id, opts, true).await.is_some(),
            _ => door.is_some(),
        };
        checks.field(&name, "door_spendable", &!refused);
        if let Some(depth) = depth_of(door.as_deref()) {
            checks.field(&name, "guard_depth", &depth);
        }
    }
}

/// The coin through the two doors: a named input and the allocation.
async fn coin_checks(checks: &mut Checks<'_>, built: &Built) {
    let coin = [(built.txid.clone(), built.vout).into()];
    for (tag, opts) in &words(checks.row, built) {
        let held = assess_named(
            UserCoins::new(&built.storage, built.user),
            &built.services,
            opts,
            &coin,
            false,
        )
        .await
        .unwrap();
        let door = format!("assess_named{tag}");
        let left = left_to_the_library(checks.row);
        let lost = s(checks.row, "coin_lock") == Some("lost");
        let refused = match (built.output_id, held.as_slice()) {
            // Marked not spendable with no spender: the library's too (#746).
            (Some(id), []) if left || lost => librarys(built, id, opts, true).await,
            // A coin the wallet does not hold is the library's to refuse
            // (#746): the Lean's 'no coin', not offerable.
            (None, _) => Some(not_held(built).await),
            _ => None,
        };
        let offerable = refused.is_none() && held.is_empty();
        checks.field(&door, "offerable", &offerable);
        if built.output_id.is_some() {
            let reason = held.first().map(|c| c.reason.as_str());
            let clause = refused.map_or_else(|| clause_of(reason), str::to_string);
            checks.field(&door, "offerable_clause", &clause);
        }

        let a = assess(
            UserCoins::new(&built.storage, built.user),
            &built.services,
            opts,
            None,
        )
        .await
        .unwrap();
        let door = format!("assess{tag}");
        let mut offered = built
            .output_id
            .is_some_and(|id| a.offered.iter().any(|(o, _)| *o == id));
        // What the gate leaves to the library is in the offer; its answer
        // decides, and what a caller is told of a coin passed over is listed.
        let listed = a
            .unproven
            .iter()
            .find(|c| Some(c.output_id) == built.output_id);
        if let Some(id) = built
            .output_id
            .filter(|_| left && (offered || listed.is_some()))
        {
            let refused = librarys(built, id, opts, false).await;
            let told = listed.map(|c| clause_of(Some(&c.reason)));
            assert_eq!(refused, told.as_deref(), "{}", checks.key);
            offered = refused.is_none();
        }
        checks.field(&door, "offerable", &offered);
        let held = built
            .output_id
            .and_then(|id| a.held.iter().chain(&a.unproven).find(|c| c.output_id == id));
        // A coin neither offered nor held is no candidate (locked, lost or
        // absent): its clause is the store's, not a reason.
        if offered || held.is_some() {
            let clause = clause_of(held.map(|c| c.reason.as_str()));
            checks.field(&door, "offerable_clause", &clause);
        }
    }
}

/// Ask the gate about one row; push every difference.
async fn replay(row: &Value, out: &mut Vec<Divergence>) {
    let built = build(row).await;
    let mut checks = Checks {
        row,
        key: key_of(row),
        out,
    };
    if let Some(origin) = built.origin {
        creator_checks(&mut checks, &built, origin).await;
    }
    // The creator's lineage as the gate reads it (#163), a dead candidate's
    // proof read with the door's options.
    let tick = TickOptions {
        spend_depth: height(row, "spend_depth").unwrap(),
        ..TickOptions::default()
    }
    .floored();
    let lineage = lineage_candidates(&built.storage, built.user)
        .await
        .unwrap();
    let proofs = lineage.proofs(&[(built.txid.clone(), None)]);
    let readings = match proofs.as_slice() {
        [] => std::collections::HashMap::new(),
        proofs => read_creators(&built.storage, &built.services, &tick, proofs)
            .await
            .unwrap(),
    };
    let dead = lineage.dead(&readings);
    checks.field(
        "Lineage::dead",
        "dead_lineage",
        &dead.contains_key(&built.txid),
    );
    coin_checks(&mut checks, &built).await;
}

fn pin_line<'a>(name: &str) -> &'a str {
    PIN.lines()
        .find_map(|l| l.strip_prefix(&format!("{name} ")))
        .unwrap_or_else(|| panic!("the pin names no {name}"))
        .trim()
}

/// The copy is the pinned file: its sha256 is the pin's.
#[test]
fn the_copy_is_the_pinned_file() {
    assert_eq!(pin_line("repo"), "bsv-stack-lean");
    assert_eq!(pin_line("path"), "conformance/wallet-gate-vectors.json");
    assert_eq!(pin_line("commit").len(), 40);
    assert_eq!(
        hex::encode(sha256(VECTORS)),
        pin_line("sha256"),
        "tests/vectors/wallet_gate_vectors.json is not the pinned file: move the pin with the \
         copy (docs/GATE-VECTORS.md)"
    );
    let doc: Value = serde_json::from_slice(VECTORS).unwrap();
    assert_eq!(doc["schema"], "wallet-gate-vectors/1");
    assert_eq!(doc["row_count"], ROWS);
    assert_eq!(doc["rows"].as_array().unwrap().len(), ROWS);
}

/// The recorded divergences, by (row, door, field): (lean, cli, finding).
type Recorded = BTreeMap<(String, String, String), (String, String, String)>;

fn recorded() -> Recorded {
    let doc: Value = serde_json::from_str(DIVERGENCES).unwrap();
    assert_eq!(
        doc["vectors_sha256"].as_str(),
        Some(pin_line("sha256")),
        "tests/vectors/wallet_gate_divergences.json was recorded against another copy"
    );
    let catalogue = doc["findings"].as_object().unwrap();
    for (name, finding) in catalogue {
        let whose = finding["whose"].as_str().unwrap();
        assert!(WHOSE.contains(&whose), "{name} says it is {whose:?}'s");
        assert!(finding["what"].is_string(), "{name} says nothing");
    }
    doc["divergences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let f = |k: &str| d[k].as_str().unwrap().to_string();
            assert!(
                catalogue.contains_key(&f("finding")),
                "a divergence names the finding {:?}, which the file does not describe",
                f("finding")
            );
            (
                (f("row"), f("door"), f("field")),
                (f("lean"), f("cli"), f("finding")),
            )
        })
        .collect()
}

/// Whose a finding is.
const WHOSE: [&str; 3] = [
    "this wallet's gate",
    "the wallet library's record or rule",
    "the row",
];

/// Every difference found is recorded, every recorded one found; each
/// differing row and the counts by finding printed.
fn check_divergences(found: &[Divergence]) {
    let recorded = recorded();
    let mut rows_by_finding: BTreeMap<&str, (usize, BTreeSet<&str>, BTreeSet<&str>)> =
        BTreeMap::new();
    let mut unlisted = Vec::new();
    let mut seen = BTreeSet::new();
    for d in found {
        let k = (d.key.clone(), d.door.clone(), d.field.clone());
        match recorded.get(&k) {
            Some((lean, cli, finding)) if *lean == d.lean && *cli == d.cli => {
                let entry = rows_by_finding.entry(finding).or_default();
                entry.0 += 1;
                entry.1.insert(&d.key);
                if d.field == "offerable" {
                    entry.2.insert(&d.key);
                }
                seen.insert(k);
            }
            _ => unlisted.push(d),
        }
    }
    for (finding, (_, rows, _)) in &rows_by_finding {
        for row in rows {
            println!("gate vectors: differs: {row}: {finding}");
        }
    }
    let gone: Vec<_> = recorded.keys().filter(|k| !seen.contains(*k)).collect();
    println!(
        "gate vectors: {} divergences, every one recorded: {}",
        found.len(),
        unlisted.is_empty() && gone.is_empty()
    );
    for (finding, (count, rows, offerable)) in &rows_by_finding {
        println!(
            "gate vectors: finding {finding}: {count} differences over {} rows, offerable \
             differs on {} rows",
            rows.len(),
            offerable.len()
        );
    }
    for d in &unlisted {
        let line = serde_json::json!({"row": d.key, "door": d.door, "field": d.field, "lean": d.lean, "cli": d.cli, "finding": "?"});
        println!("DIVERGENCE {line}");
    }
    for k in &gone {
        println!("NO LONGER DIVERGES {k:?}");
    }
    assert!(
        unlisted.is_empty() && gone.is_empty(),
        "{} divergence(s) not recorded in tests/vectors/wallet_gate_divergences.json and {} \
         recorded that no longer diverge (each printed above, with its row and field)",
        unlisted.len(),
        gone.len()
    );
}

/// Every row replayed against the gate.
#[tokio::test]
async fn every_row_is_the_gates_answer() {
    assert_eq!(hex::encode(sha256(VECTORS)), pin_line("sha256"), "the pin");
    let doc: Value = serde_json::from_slice(VECTORS).unwrap();
    let rows = doc["rows"].as_array().unwrap();

    let mut keys = BTreeSet::new();
    let mut cannot = BTreeMap::new();
    let mut not_run = BTreeMap::new();
    let mut agrees = 0;
    let mut found = Vec::new();
    let mut differs = 0;
    for row in rows {
        let key = key_of(row);
        assert!(keys.insert(key.clone()), "two rows share the key {key}");
        match unreplayed(row) {
            Some(Unreplayed::CannotBeHeld(why)) => drop(cannot.insert(key, why)),
            Some(Unreplayed::NotRun(why)) => drop(not_run.insert(key, why)),
            None => {
                let before = found.len();
                replay(row, &mut found).await;
                if found.len() == before {
                    agrees += 1;
                } else {
                    differs += 1;
                }
            }
        }
    }

    println!(
        "gate vectors: {} rows: {agrees} agree, {differs} differ, {} cannot be held at this \
         door, {} not run",
        rows.len(),
        cannot.len(),
        not_run.len()
    );
    assert_eq!(
        agrees + differs + cannot.len() + not_run.len(),
        rows.len(),
        "a row is in no class"
    );
    for (class, lists) in [("cannot be held", CANNOT_BE_HELD), ("not run", NOT_RUN)] {
        for (why, names) in lists {
            println!("gate vectors: {class}: {} rows: {why}", 2 * names.len());
            for name in *names {
                println!("gate vectors: {class}: {name}, under both words");
            }
        }
    }
    for (columns, why) in COLUMNS_NOT_ANSWERED {
        println!("gate vectors: not answered by the gate: {columns}: {why}");
    }
    for (columns, why) in COLUMNS_NOT_READ {
        println!("gate vectors: not read: {columns}: {why}");
    }
    assert_eq!(
        cannot,
        listed(CANNOT_BE_HELD),
        "CANNOT_BE_HELD is not exact"
    );
    assert_eq!(not_run, listed(NOT_RUN), "NOT_RUN is not exact");
    check_divergences(&found);
}

/// A class's list by row key, each row under both values of the word.
fn listed(class: &[Rows]) -> BTreeMap<String, &'static str> {
    let mut out = BTreeMap::new();
    for (why, names) in class {
        for name in *names {
            for allow in [false, true] {
                out.insert(format!("{name} | allow_received {allow}"), *why);
            }
        }
    }
    out
}

/// A row at a spend depth above one is not run, whatever else it says; no
/// row of this pin is one.
#[test]
fn a_row_above_depth_one_is_not_run() {
    let doc: Value = serde_json::from_slice(VECTORS).unwrap();
    let rows = doc["rows"].as_array().unwrap();
    assert!(rows.iter().all(|row| n(row, "spend_depth") <= Some(1)));
    let mut row = rows[0].clone();
    assert_eq!(unreplayed(&row), None);
    row["spend_depth"] = 2.into();
    assert_eq!(unreplayed(&row), Some(Unreplayed::NotRun(DEPTH)));
    assert!(DEPTH.contains("bsv-wallet-toolbox-rs#1083"));
}

/// No column of the file is passed over in silence.
#[test]
fn every_column_is_accounted_for() {
    let doc: Value = serde_json::from_slice(VECTORS).unwrap();
    let not = COLUMNS_NOT_ANSWERED.iter().chain(COLUMNS_NOT_READ);
    let said: BTreeSet<&str> = not
        .map(|(columns, _)| *columns)
        .chain([COLUMNS_READ])
        .flat_map(|columns| columns.split(", "))
        .collect();
    for row in doc["rows"].as_array().unwrap() {
        let columns: BTreeSet<&str> = row
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(columns, said, "{}", key_of(row));
    }
}
