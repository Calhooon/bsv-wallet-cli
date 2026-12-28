//! Rule A12: every place of the shipped code that ends a payment or frees a
//! coin of one is a road of the table that says when it may (#746,
//! `src/tracker_words_witnesses/cleanup_beaten/every_road.rs`), or is on
//! [`SITES`] with the reason that it is none. A new place fails here until it
//! is a road of the table, where its cells are driven, or has such a reason.
//!
//! A place is a statement of SQL in a string literal that
//! - writes a payment's or a request's `status` as `failed`, `invalid` or
//!   `doubleSpend`, or as a value bound at run time;
//! - writes `spendable` as anything but 0, or `spent_by` as `NULL` or as a value
//!   bound at run time;
//! - puts a whole row in the place of one of those tables' (`REPLACE`), or
//!   names the column it sets at run time;
//! - ends a hold (`ended_at` or `ended_by` written as anything but `NULL`), or
//!   deletes a hold, a coin it lists, or a locked input's check;
//! - deletes a coin or a payment, or names its table at run time;
//!
//! or a call of the wallet library's that does one of those, or of this wallet's
//! own that says that a payment is over ([`DOORS`]). The library's own passes
//! under its monitor are not this wallet's calls; the one call that runs them is.
//!
//! THE ONE DOOR. The library's own calls that end a payment or give a coin back
//! ([`LIBRARY`]) stand in `src/retire_guard/door.rs` alone, found by their names:
//! it asks first whether an earlier failed payment, which may still be mined,
//! spends a coin that the call would free.
//!
//! A road named beside a place reaches it, by the calls of the shipped code
//! ([`ENTRIES`]); a reason that a place is no road names the test that holds it,
//! and that test comes to the place by the calls of the code.
//!
//! WHICH CALLS THOSE ARE is read from the library's own source, at the commit that
//! the lock names, not kept by hand (`tests/arch_support/library.rs`).

mod arch_support;

use arch_support::{calls, root, sources};
use std::collections::{BTreeMap, BTreeSet};

/// The wallet library's functions and tasks, at the pin, that come to a write of a
/// payment, a coin or a request and that no file but [`DOOR`] may name: the first
/// five are the ones it calls, and nothing of this wallet calls the rest. With
/// [`NO_ENDER`] and [`DOORS`] it is the whole list the library's own source gives
/// ([`arch_support::library::enders`]).
const LIBRARY: &[&str] = &[
    "abort_action",
    "retire_poisoned_chain",
    "retire_poisoned_chain_from",
    "retire_undeliverable_txid",
    "recheck_locked_inputs",
    "CheckForProofsTask",
    "CheckNoSendsTask",
    "ClockTask",
    "CompactBeefTask",
    "FailAbandonedTask",
    "MonitorCallHistoryTask",
    "NewHeaderTask",
    "PurgeTask",
    "ReorgTask",
    "ReviewProvenTxsTask",
    "ReviewStatusTask",
    "SendWaitingTask",
    "SyncWhenIdleTask",
    "UnfailTask",
    "abort_abandoned",
    "abort_action_internal",
    "acquire_certificate_issuance",
    "add_wallet_storage_provider",
    "adopt_unproven_transactions",
    "allocate_change_input",
    "announce_lost_proof",
    "apply_status_event",
    "ask_for_proof_next",
    "balance_and_utxos",
    "begin_transaction",
    "commit_transaction",
    "count_change_inputs",
    "create_action_at_door",
    "create_action_at_door_internal",
    "create_action_internal",
    "demote_stale_proof",
    "destroy",
    "destroy_for",
    "ensure_basket_access",
    "ensure_certificate_access",
    "ensure_protocol_permission",
    "find_certificates",
    "find_or_insert_sync_state",
    "find_or_insert_user",
    "find_output_baskets",
    "find_outputs",
    "find_proven_tx_reqs",
    "find_proven_txs_by_block_hash",
    "find_transactions",
    "get_auth",
    "get_known_txids",
    "get_sync_chunk",
    "index_inputs_again",
    "ingest_push_proof",
    "insert_certificate",
    "insert_certificate_field",
    "insert_certificate_with_fields",
    "internalize_action_internal",
    "list_failed_actions",
    "list_no_send_actions",
    "load_header_tracker_state",
    "mark_internalized_tx_failed",
    "mark_transaction_rejected",
    "mark_transaction_rejected_by",
    "mark_transaction_seen_on_network",
    "note_lost_proof_refusal",
    "observe",
    "process_action",
    "process_action_internal",
    "process_sync_chunk",
    "process_sync_chunk_internal",
    "process_sync_chunk_mapped",
    "purge_data",
    "queue_competitor_proof_asks",
    "reask_lost_proof",
    "release_task_lock",
    "reprove_block_hash",
    "reprove_moved_anchor",
    "reprove_moved_anchors",
    "review_status",
    "rollback_transaction",
    "run_as_reader",
    "run_as_sync",
    "run_as_writer",
    "run_now",
    "save_header_tracker_state",
    "send_waiting_transactions",
    "set_active",
    "set_proven_tx_block_hash_if_empty",
    "setup",
    "sweep_to_address",
    "sync_from_reader",
    "sync_to_writer",
    "synchronize_transaction_statuses",
    "try_acquire_task_lock",
    "un_fail",
    "update_backups",
    "update_proven_tx_req_status",
    "update_transaction_status_after_broadcast",
    "update_transaction_status_after_broadcast_internal",
    "update_transaction_status_after_post",
    "with_offer_pace",
];

/// The library's others, that this wallet calls where it needs them, each with
/// why no payment is ended and no coin of one freed by it.
const NO_ENDER: &[(&str, &[&str])] = &[
    (
        "a reading: a row it notes on its way (a script, a proof's check) ends nothing",
        &[
            "balance",
            "discover_by_attributes",
            "discover_by_identity_key",
            "find_proven_txs_in_heights",
            "get_public_key",
            "list_actions",
            "list_certificates",
            "list_outputs",
            "max_acceptable_proof_height",
            "post_record",
            "review",
            "storage",
        ],
    ),
    (
        "a certificate: no payment, no coin and no request is of it",
        &[
            "acquire_certificate",
            "prove_certificate",
            "relinquish_certificate",
            "reverify_stored_certificates",
        ],
    ),
    (
        "the store opened: a coin on offer that a payment in it spends goes off offer",
        &["make_available", "migrate", "with_chain", "with_options"],
    ),
    (
        "a broadcaster's take: a payment goes up by it, and its coins are locked again",
        &["mark_transaction_seen_on_network_by"],
    ),
    (
        "a proof that a reorganisation moved: the payment was mined and is asked about again",
        &["reprove_anchor", "set_max_acceptable_proof_height"],
    ),
    (
        "the ancestors a stored payment carries are cut to what a broadcaster needs",
        &["compact_input_beefs"],
    ),
    (
        "the library's own passes, started: `Monitor::with_options` before it is the place",
        &["start"],
    ),
    (
        "one event read: `apply_event` is the place, and the task is never made here",
        &["ArcadeEventsTask"],
    ),
];

/// The one file that calls them.
const DOOR: &str = "src/retire_guard/door.rs";

/// The wallet library's other calls that write what a payment or a coin is, the
/// functions of [`DOOR`], and this wallet's own functions that end or free what
/// they are handed, or that say of a payment that it is over, known to the
/// network or to be looked at later: a new caller of one is a new place.
const DOORS: [&str; 35] = [
    "ingest_merkle_proof",
    "apply_event",
    "relinquish_output",
    "internalize_action",
    "create_action",
    "create_action_offering",
    "sign_action",
    "run_once",
    "Monitor::new",
    "Monitor::with_options",
    "end_hold",
    "end_hold_in",
    "mark_judged",
    "put_off",
    "put_off_again",
    "raise_seen_root",
    "abort_by_wallet",
    "abort_on_store",
    "retire_absent",
    "retire_set",
    "recheck_coins",
    "before_its_hold_ends",
    "lock_under",
    "heal_holds",
    "turn_on",
    "end_by_operator",
    "end_by_competitor",
    "end_by_setting",
    "end_under_root",
    "claim_request",
    "unclaim_request",
    "retire_never_announced",
    "retire_judged",
    "recheck_locked",
    "abort_guarded",
];

/// What a place is.
enum Is {
    /// Reached by these roads of the table alone, each by its name there.
    Roads(&'static [&'static str]),
    /// No road: why no payment that may still be mined is ended by it, and the
    /// test that holds the reason.
    No(&'static str, &'static str),
}
use Is::{No, Roads};

/// `(file, function, how many places in it, what they are)`.
#[rustfmt::skip]
const SITES: &[(&str, &str, usize, Is)] = &[
    ("src/arc_ingest.rs", "ingest_arc_payload", 1, No("a broadcaster's pushed word: it raises a payment to taken or asks for a proof; a refusal is a hint and writes no end", "every_arcade_webhook_body_gets_the_toolbox_verdict")),
    ("src/broadcast_reconcile.rs", "drain_sse", 1, No("the same word, replayed by the broadcaster's stream and read by the same library call", "a_refusal_on_the_stream_ends_no_payment")),
    ("src/broadcast_reconcile.rs", "guarded_retire", 3, Roads(&["Sweep", "ReconcileHold", "ReconcileRelease", "CleanupSet", "Climb", "ReleaseHeld"])),
    ("src/broadcast_reconcile.rs", "recheck_locked", 5, Roads(&["Recheck", "Sweep", "ReconcileHold", "ReconcileRelease"])),
    ("src/broadcast_reconcile.rs", "retire_judged", 1, Roads(&["Sweep", "ReconcileHold", "ReconcileRelease", "CleanupSet", "Climb", "ReleaseHeld"])),
    ("src/broadcast_reconcile.rs", "run_pass", 2, Roads(&["ReconcileHold", "ReconcileRelease"])),
    ("src/broadcast_reconcile.rs", "run_sweep", 2, Roads(&["Sweep", "Recheck"])),
    ("src/commands/cleanup_abandoned.rs", "mark_failed", 2, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "reconcile_asking", 6, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "retire_stale_reqs", 1, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "run", 1, Roads(&["CleanupSet", "Climb"])),
    ("src/commands/drain.rs", "run", 1, No("a new payment, made behind the spend gate of coins that it offers", "a_drain_and_a_split_are_sized_beside_a_held_coin")),
    ("src/commands/gift_send.rs", "run", 1, No("a new payment, made behind the spend gate of coins that it offers", "a_gift_send_reads_announced_once_taken")),
    ("src/commands/reconcile_outputs.rs", "link_spent", 1, No("a coin on offer that a confirmed transaction spends is turned off under its spender: locked, none freed", "phase_b_relinks_when_the_confirmed_spender_is_ours")),
    ("src/commands/reconcile_outputs.rs", "phase_a", 2, No("a coin on offer that a live payment of ours spends is turned off under it: locked, none freed", "phase_a_relinks_an_input_of_a_live_tx_the_db_shows_unspent")),
    ("src/commands/reconcile_outputs.rs", "phase_c", 1, Roads(&["BackOn"])),
    ("src/commands/sync.rs", "sync_leads", 1, No("a coin on offer that a proven transaction spends is taken off offer: none freed", "missing_from_one_explorers_set_is_could_not_decide_never_spent")),
    ("src/commands/daemon_tenant.rs", "start", 1, No("the wallet library's own passes under its monitor: no call of this wallet's", "a_tenant_starts_the_librarys_passes_and_a_payment_out_stands")),
    ("src/commands/tick.rs", "run", 2, No("the wallet library's own passes under its monitor, once: no call of this wallet's", "tick_runs_the_librarys_passes_and_a_payment_out_stands")),
    ("src/receive_door.rs", "take_in", 1, No("a payment received: its outputs come in, and no payment of ours is ended", "a_valid_beef_over_the_old_body_cap_is_internalized")),
    ("src/refusal_hold.rs", "end_hold", 1, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold.rs", "end_under_root", 2, Roads(&["CleanupHold", "CleanupRelease", "CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold.rs", "settle", 3, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold/beaten.rs", "end_judged", 4, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "claim", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "library_retire", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "release_open", 2, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "retire", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "retire_claimed", 3, Roads(&["ReleaseHeld"])),
    ("src/respend.rs", "end_unsent", 1, Roads(&["AbortOnStore"])),
    ("src/respend.rs", "settle", 1, No("the checked proof of a transaction that replaced one of ours: it is mined", "settle_the_replacements_own_bytes_and_root_move_its_input")),
    ("src/retire_guard.rs", "judge_by_the_setting", 1, Roads(&["FollowUpRelease", "ReconcileRelease", "CleanupRelease", "CloseRelease"])),
    ("src/retire_guard/door.rs", "before_its_hold_ends", 1, Roads(&["ReleaseHeld", "CloseRelease", "CloseBeforeSpend"])),
    ("src/retire_guard/door.rs", "retire_absent", 1, Roads(&["FollowUpHold", "FollowUpRelease"])),
    ("src/retire_guard/door.rs", "retire_set", 1, Roads(&["Sweep", "ReconcileHold", "ReconcileRelease", "CleanupSet", "Climb", "ReleaseHeld"])),
    ("src/retire_guard/door/on_offer.rs", "take_off", 1, No("a coin on offer that a payment still spends is locked again under it: none is freed", "a_coin_turned_on_beside_the_gate_is_offered_to_nobody")),
    ("src/server/broadcast_follow_up.rs", "retire_rejected_broadcast", 1, Roads(&["FollowUpHold", "FollowUpRelease"])),
    ("src/server/handlers.rs", "abort_action", 1, Roads(&["AbortServed"])),
    ("src/server/handlers.rs", "abort_guarded", 1, Roads(&["AbortServed"])),
    ("src/server/handlers.rs", "create_action", 2, No("a new payment, made behind the spend gate of coins that it offers", "a_spend_the_toolbox_refuses_leaves_no_row_and_the_next_spend_is_admitted")),
    ("src/server/handlers.rs", "relinquish_output", 1, No("a coin that its owner takes off offer: none of a payment's inputs is freed", "record_funded_relinquish_and_caller_input")),
    ("src/server/handlers.rs", "sign_action", 1, No("a payment built already, signed: it spends the coins that it locked", "the_deferred_path_tallies_its_reference_then_sign_action_fills_the_txid")),
    ("src/spend_gate.rs", "heal_if_held", 1, No("a coin that a 0.15 process held back is change again: it was on offer before, and no payment spends it", "the_commands_heal_reads_first_and_heals_only_a_hold")),
    ("src/spend_gate.rs", "run_offered", 1, No("a new payment, made of the coins that the gate offers", "a_named_input_the_gate_would_hold_is_refused")),
    ("src/spend_gate/from.rs", "create_action_from", 2, No("the gate's own door for coins named by their transaction", "named_coins_refuse_foreign_duplicate_and_unmanaged_without_writes")),
    ("src/spend_gate/send_with.rs", "send", 1, No("payments built already, handed over: no coin is given back", "a_send_admits_only_the_coins_the_prepare_named")),
    ("src/spend_guard.rs", "run", 1, No("the change of a payment that a status source holds: a coin that payment made, none that it spends", "a_received_coin_the_spend_guard_holds_is_refused_under_the_received_word")),
    ("src/store/back_on.rs", "turn_on", 1, Roads(&["BackOn"])),
    ("src/store/beside_failed.rs", "lock_under", 1, No("a coin that an ending hold would offer is locked under the earlier failed payment that spends it: none is freed", "an_ending_hold_hands_its_coin_to_an_earlier_failed_payment")),
    ("src/store/refusal_hold.rs", "claim_request", 1, Roads(&["ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_by_competitor", 1, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_by_setting", 1, Roads(&["CloseRelease", "CloseBeforeSpend"])),
    ("src/store/refusal_hold.rs", "end_hold", 1, Roads(&["CloseHold", "CloseRelease", "ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_by_operator", 1, Roads(&["ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_hold_in", 1, Roads(&["CleanupHold", "CleanupRelease", "CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "open_by_bytes", 1, No("a hold that opens, or opens again on its row: its coins are locked, none is let go", "a_hold_opens_where_a_coin_would_be_freed_and_lists_no_coin_on_offer")),
    ("src/store/refusal_hold.rs", "reopen", 1, No("the coins of a hold that opens again, listed anew in the same write: none is let go", "a_hold_ended_on_a_proof_is_opened_again_when_its_payment_is_definitively_absent")),
    ("src/store/refusal_hold.rs", "unclaim_request", 1, No("a request given back the word that the claim took from it, where the retire wrote nothing", "release_held_gives_the_claimed_request_back_when_the_retire_faults")),
    ("src/store/refusal_hold/beaten.rs", "mark_first_open", 2, No("the first open of a store: a payment an earlier version ended gets the row of an ended hold; no coin moves", "an_upgrade_opens_no_hold_and_withholds_no_coin")),
    ("src/store/refusal_hold/beaten.rs", "open_in", 1, No("a beaten payment's hold that has no coin of ours to keep is written ended: no coin moves", "a_hold_with_nothing_to_keep_is_written_ended")),
    ("src/store/refusal_hold/beaten/replaced.rs", "lock_the_failed", 1, No("coins on offer that failed payments spend are locked again under them: none freed", "our_own_proof_locks_again_what_a_failed_child_spends")),
    ("src/store/respend.rs", "reserve", 1, No("a payment's inputs kept under it for the one that replaces it: locked, none freed", "an_ended_replacement_reserves_nothing")),
    ("src/store/respend.rs", "settle", 1, No("the inputs of a payment go to the proven one that spent them: locked, none freed", "settle_the_replacements_own_bytes_and_root_move_its_input")),
    ("src/tracker_host.rs", "tick", 1, No("a payment's own checked proof: it is mined", "an_event_after_the_tick_first_proved_the_payment_leaves_it_mined")),
];

/// The words of `text`, each with the byte it starts at; `=`, `,`, `(` and `)`
/// are words of their own.
fn words(text: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut open = false;
    for (at, c) in text.char_indices() {
        if c.is_whitespace() || "\\\"`;".contains(c) {
            open = false;
        } else if "=,()".contains(c) {
            out.push((at, c.to_string()));
            open = false;
        } else if open {
            out.last_mut().unwrap().1.push(c.to_ascii_lowercase());
        } else {
            out.push((at, c.to_ascii_lowercase().to_string()));
            open = true;
        }
    }
    out
}

/// Whether setting `column` of `table` to what starts with `value` ends a
/// payment or a hold, or frees a coin.
fn ends(table: &str, column: &str, value: &str) -> bool {
    match (table, column) {
        ("transactions" | "proven_tx_reqs", "status") => {
            matches!(value, "'failed'" | "'invalid'" | "'doublespend'") || !value.starts_with('\'')
        }
        ("outputs", "spendable") => value != "0",
        ("outputs", "spent_by") => value == "null" || !value.starts_with(char::is_alphanumeric),
        ("refusal_holds", "ended_at" | "ended_by") => value != "null",
        _ => false,
    }
}

/// The tables a row of which, deleted, frees a coin or a payment.
const KEPT: [&str; 6] = [
    "outputs",
    "transactions",
    "proven_tx_reqs",
    "refusal_holds",
    "refusal_hold_inputs",
    "locked_input_checks",
];

/// What a `SET` list that starts at `words[from]` sets, each column with the
/// first word of its value; a column named at run time, or one of a tuple, with
/// a value nobody knows. The list ends at the first word outside brackets that
/// is of no assignment.
fn sets(words: &[(usize, String)], from: usize) -> Vec<(String, String)> {
    const OVER: [&str; 9] = [
        "where",
        "update",
        "select",
        "returning",
        "from",
        "insert",
        "delete",
        "into",
        "set",
    ];
    let (mut depth, mut out) = (0_i32, Vec::new());
    let mut tuple: Vec<String> = Vec::new();
    for at in from..words.len() {
        let word = words[at].1.as_str();
        let next = words.get(at + 1).map_or("", |(_, w)| w.as_str());
        match word {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth < 0 {
                    break;
                }
                if depth == 0 && next == "=" {
                    out.extend(tuple.drain(..).map(|column| (column, "?".to_string())));
                }
                tuple.clear();
            }
            _ if depth == 0 && OVER.contains(&word) => break,
            _ if depth == 0 && next == "=" => {
                let value = words.get(at + 2).map_or("", |(_, w)| w.as_str());
                out.push((word.to_string(), value.to_string()));
            }
            _ if depth == 1 && word != "," => tuple.push(word.to_string()),
            _ => {}
        }
    }
    out
}

/// Whether one of `sets` ends a payment or frees a coin of `table`, or names
/// its column at run time.
fn one_ends(table: &str, sets: &[(String, String)]) -> bool {
    KEPT.contains(&table)
        && sets
            .iter()
            .any(|(column, value)| column.starts_with('{') || ends(table, column, value))
}

/// The byte of each statement of `strings` (a file's string literals alone)
/// that is such a place.
fn written_at(strings: &str) -> Vec<usize> {
    let words = words(strings);
    let is = |at: usize, word: &str| words.get(at).is_some_and(|(_, w)| w == word);
    let named = |at: usize| {
        let name = words.get(at).map_or("", |(_, w)| w.as_str());
        name.strip_prefix("main.").unwrap_or(name).to_string()
    };
    let mut out = Vec::new();
    for (at, (byte, word)) in words.iter().enumerate() {
        let hit = match word.as_str() {
            "delete" if is(at + 1, "from") => {
                let table = named(at + 2);
                KEPT.contains(&table.as_str()) || table.starts_with('{')
            }
            "update" => {
                let to = if is(at + 1, "or") { at + 3 } else { at + 1 };
                let table = named(to);
                // The table may have a name of its own here, `AS` or not.
                let set = (to + 1..=to + 3).find(|at| is(*at, "set"));
                set.is_some_and(|set| {
                    table.starts_with('{') || one_ends(&table, &sets(&words, set + 1))
                })
            }
            "into" => {
                let table = named(at + 1);
                let replaces = at > 0 && is(at - 1, "replace");
                // An upsert's `DO UPDATE SET`, or a row made ended.
                let row = || words[(at + 2).min(words.len())..].iter().enumerate();
                let over = |w: &str| ["into", "delete"].contains(&w);
                let mut mine = row().take_while(|(_, (_, w))| !over(w));
                let upsert = mine.find(|(i, (_, w))| w == "update" && is(at + 1 + i, "do"));
                let set = upsert.is_some_and(|(i, _)| one_ends(&table, &sets(&words, at + 4 + i)));
                let mut inserted = row().take_while(|(_, (_, w))| !over(w) && w != "update");
                let ended = inserted.any(|(_, (_, w))| w == "ended_at");
                replaces && (KEPT.contains(&table.as_str()) || table.starts_with('{'))
                    || table == "refusal_holds" && ended
                    || set
            }
            _ => false,
        };
        if hit {
            out.push(*byte);
        }
    }
    out
}

/// The name of the function `at` stands in.
fn function(bare: &str, at: usize) -> String {
    let before = &bare[..at];
    let opened = before.rmatch_indices("fn ").find(|(i, _)| {
        let edge = before[..*i].chars().next_back();
        !edge.is_some_and(|c| c.is_alphanumeric() || c == '_')
    });
    let name = opened.map_or("", |(i, _)| &before[i + 3..]);
    name.chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect()
}

/// `source` in two views of the same bytes, so a place's function is read by its
/// offset: its string literals alone, and its code without them.
fn apart(source: &arch_support::Source) -> (String, String) {
    let pairs = source.code.chars().zip(source.bare.chars());
    let (mut strings, mut bare) = (String::new(), String::new());
    for (c, b) in pairs {
        let kept = if c == b && c != '\n' { ' ' } else { c };
        let kept = if kept.is_ascii() { kept } else { '?' };
        strings.push(kept);
        bare.push(if b.is_ascii() { b } else { '?' });
    }
    (strings, bare)
}

/// The byte of each call of `name` in `bare`, and of each path that ends in it as
/// a value (`.map(StorageSqlx::abort_action)`): by the name, whatever it is given.
fn called_at(bare: &str, name: &str) -> Vec<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let named = bare.match_indices(name).filter(|(at, _)| {
        let (before, after) = (&bare[..*at], &bare[at + name.len()..]);
        let whole = !before.ends_with(word) && !after.starts_with(word);
        let made = before.trim_end().ends_with("fn");
        let bound = after.trim_start().starts_with("::<");
        let called = after.trim_start().starts_with('(') || bound;
        whole && !made && (called || before.ends_with("::") && !after.starts_with("::"))
    });
    named.map(|(at, _)| at).collect()
}

/// Every place of the shipped code: how many in each function.
fn found() -> BTreeMap<(String, String), usize> {
    let mut out = BTreeMap::new();
    for source in sources() {
        let (strings, bare) = apart(&source);
        let mut at = written_at(&strings);
        for name in DOORS {
            // The router names this wallet's own handler of that name.
            let calls = called_at(&bare, name).into_iter();
            at.extend(calls.filter(|at| !bare[..*at].ends_with("handlers::")));
        }
        for at in at {
            let place = (source.file.clone(), function(&bare, at));
            *out.entry(place).or_default() += 1;
        }
    }
    out
}

/// The roads of the table, by the names its own list gives them.
fn roads() -> Vec<String> {
    let table = root().join("src/tracker_words_witnesses/cleanup_beaten/every_road.rs");
    let text = std::fs::read_to_string(table).expect("the table");
    let list = text.split("const ROADS").nth(1).expect("its roads");
    let list = list.split("];").next().unwrap();
    list.split("Way::")
        .skip(1)
        .map(|road| road.split(',').next().unwrap().trim().to_string())
        .collect()
}

/// The byte of each time that `bare` names `name`, however it does: a call, with
/// space before its bracket or none, an import under another name, a word handed
/// to a macro. A definition of a function of that name is this wallet's own.
fn named_at(bare: &str, name: &str) -> Vec<usize> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let named = bare.match_indices(name).filter(|(at, _)| {
        let (before, after) = (&bare[..*at], &bare[at + name.len()..]);
        let whole = !before.ends_with(word) && !after.starts_with(word);
        whole && !before.trim_end().ends_with("fn")
    });
    named.map(|(at, _)| at).collect()
}

/// The library's own source says what the lists must hold: a function or a task of
/// it that comes to a write of a payment, a coin or a request is one that the door
/// alone may name, or a counted place, or says why it ends nothing. A pin that
/// brings another, or renames one, fails here.
#[test]
fn every_function_of_the_library_that_writes_a_payment_or_a_coin_is_listed() {
    let found = arch_support::library::enders();
    let reasoned = NO_ENDER.iter().flat_map(|(_, names)| *names);
    let mut listed = BTreeSet::new();
    for name in LIBRARY.iter().chain(reasoned) {
        assert!(!DOORS.contains(name), "A12: {name} is a place too");
        assert!(listed.insert(name.to_string()), "A12: {name} twice");
    }
    let new: Vec<_> = found
        .iter()
        .filter(|(name, _)| !listed.contains(*name) && !DOORS.contains(&name.as_str()))
        .collect();
    let gone: Vec<_> = listed
        .iter()
        .filter(|name| !found.contains_key(*name))
        .collect();
    assert!(
        new.is_empty() && gone.is_empty(),
        "A12: the library's and in no list: {new:#?}\nlisted and not the library's: {gone:#?}"
    );
}

/// The finder's blind forms are forbidden for the names whose calls are counted:
/// no import gives one another name, and no macro is handed one as a word.
#[test]
fn no_counted_name_goes_by_another() {
    let mut hidden = Vec::new();
    for source in sources() {
        let (_, bare) = apart(&source);
        for name in DOORS {
            let calls = called_at(&bare, name);
            for at in named_at(&bare, name) {
                let (before, after) = (&bare[..at], bare[at + name.len()..].trim_start());
                let from = before.rfind([';', '}']).map_or(0, |i| i + 1);
                let import = words_of(&before[from..]).any(|word| word == "use");
                let renamed = import && after.starts_with("as ");
                let handed = !calls.contains(&at) && in_a_macro(before);
                if renamed || handed {
                    hidden.push(format!("{}: {}: {name}", source.file, function(&bare, at)));
                }
            }
        }
        let task = "ArcadeEventsTask";
        for at in named_at(&bare, task) {
            let after = &bare[at + task.len()..];
            let one = after.starts_with(";") || after.starts_with("::<StorageSqlx>::apply_event");
            assert!(one, "A12: {}: the task itself", source.file);
        }
        for pasted in ["paste!", "concat_idents!"] {
            assert_eq!(bare.matches(pasted).count(), 0, "A12: {}", source.file);
        }
    }
    assert!(hidden.is_empty(), "A12: named and not seen: {hidden:#?}");
}

/// The words of code.
fn words_of(bare: &str) -> impl Iterator<Item = &str> {
    bare.split(|c: char| !(c.is_alphanumeric() || c == '_'))
}

/// Whether the end of `before` stands in the brackets of a macro's call.
fn in_a_macro(before: &str) -> bool {
    let mut depth = 0;
    for (at, c) in before.char_indices().rev() {
        match c {
            ')' | ']' | '}' => depth += 1,
            '(' | '[' | '{' if depth > 0 => depth -= 1,
            '(' | '[' | '{' if before[..at].ends_with('!') => return true,
            '{' => return false,
            _ => {}
        }
    }
    false
}

/// No other file names the library's ends, whatever the call is given, and in the
/// door's own file each stands behind [`through`]'s question or is a dry run.
#[test]
fn the_librarys_ends_are_called_through_the_one_door() {
    let mut outside = Vec::new();
    let mut door = BTreeMap::new();
    for source in sources() {
        let (_, bare) = apart(&source);
        for name in LIBRARY.iter().copied() {
            for at in named_at(&bare, name) {
                let place = function(&bare, at);
                // The router names this wallet's own handler of that name.
                let route = bare[..at].ends_with("handlers::");
                if source.file == DOOR {
                    *door.entry((place, name)).or_insert(0) += 1;
                } else if !route {
                    outside.push(format!("{}: {place}: {name}", source.file));
                }
            }
        }
    }
    assert!(outside.is_empty(), "A12: outside the door: {outside:#?}");
    let whole = [
        (("abort_by_wallet".to_string(), "abort_action"), 1),
        (("abort_on_store".to_string(), "abort_action"), 1),
        (("recheck_coins".to_string(), "recheck_locked_inputs"), 1),
        (
            ("retire_absent".to_string(), "retire_undeliverable_txid"),
            1,
        ),
        (("retire_set".to_string(), "retire_poisoned_chain"), 1),
        (("set_from".to_string(), "retire_poisoned_chain_from"), 1),
        (("set_of".to_string(), "retire_poisoned_chain"), 1),
    ];
    assert_eq!(door, BTreeMap::from(whole), "A12: the door's calls");
    let sources = sources();
    let file = sources.iter().find(|one| one.file == DOOR).expect(DOOR);
    let (_, bare) = apart(file);
    for (name, call) in door.keys() {
        let from = bare.find(&format!("fn {name}")).expect("the function");
        let body = &bare[from..];
        let body = &body[..body.find("\n}").unwrap_or(body.len())];
        let asks = calls(body, "through(") == 1;
        let dry = body[body.find(call).unwrap()..].contains("false");
        assert!(asks || dry, "A12: {name} calls {call} and asks nothing");
    }
}

#[test]
fn every_place_that_ends_a_payment_or_frees_a_coin_is_a_road_of_the_table_or_says_why_not() {
    let found = found();
    let mut listed = BTreeMap::new();
    for (file, function, count, _) in SITES {
        let again = listed.insert((file.to_string(), function.to_string()), *count);
        assert!(again.is_none(), "A12: {file}: {function} is listed twice");
    }
    let new: Vec<_> = found
        .iter()
        .filter(|(at, n)| listed.get(*at) != Some(n))
        .collect();
    let gone: Vec<_> = listed
        .iter()
        .filter(|(at, n)| found.get(*at) != Some(n))
        .collect();
    assert!(
        new.is_empty() && gone.is_empty(),
        "A12: not as listed (a new place is a road of the table, or says why it is none):\n\
         found: {new:#?}\nlisted: {gone:#?}"
    );
}

#[test]
fn every_road_of_the_table_has_a_place_and_no_place_names_another() {
    let roads = roads();
    let mut reached = Vec::new();
    let tests: Vec<String> = arch_support::every_source()
        .into_iter()
        .map(|source| source.code)
        .collect();
    for (file, function, _, is) in SITES {
        match is {
            Roads(names) => reached.extend(names.iter().map(|name| name.to_string())),
            No(why, held_by) => {
                assert!(why.len() > 20, "A12: {file}: {function}: say why");
                let test = format!("fn {held_by}(");
                assert!(
                    tests.iter().any(|text| text.contains(&test)),
                    "A12: {file}: {function}: no test {held_by} holds its reason"
                );
            }
        }
    }
    for name in &reached {
        assert!(roads.contains(name), "A12: the table has no road {name}");
    }
    for road in &roads {
        assert!(reached.contains(road), "A12: no place is reached by {road}");
    }
}

/// Where each road of the table enters the shipped code: the function that its
/// `drive` calls.
const ENTRIES: [(&str, &str); 18] = [
    ("AbortServed", "abort_guarded"),
    ("AbortOnStore", "abort_on_store"),
    ("FollowUpHold", "apply_presence_report"),
    ("FollowUpRelease", "apply_presence_report"),
    ("Sweep", "run_sweep"),
    ("Recheck", "run_sweep"),
    ("ReconcileHold", "run_pass"),
    ("ReconcileRelease", "run_pass"),
    ("CleanupHold", "reconcile_asking"),
    ("CleanupRelease", "reconcile_asking"),
    ("CleanupNoInput", "reconcile_asking"),
    ("CleanupSet", "retire_never_announced"),
    ("Climb", "retire_never_announced"),
    ("ReleaseHeld", "release"),
    ("CloseHold", "close_ended"),
    ("CloseRelease", "close_ended"),
    ("CloseBeforeSpend", "close_before_spend"),
    ("BackOn", "reconcile_after_close"),
];

/// The functions of the shipped code that each one names in a call, by name
/// alone: two of one name are one here, so what is not reached by this is not
/// reached.
fn named_calls() -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for source in sources() {
        let (_, bare) = apart(&source);
        for (at, _) in bare.match_indices('(') {
            let name = bare[..at].rsplit(|c: char| !(c.is_alphanumeric() || c == '_'));
            let name = name.clone().next().unwrap_or_default().to_string();
            let from = function(&bare, at);
            if !name.is_empty() && name != from {
                out.entry(from).or_default().insert(name);
            }
        }
    }
    out
}

/// Whether `from` comes to `to` by calls.
fn comes_to(calls: &BTreeMap<String, BTreeSet<String>>, from: &str, to: &str) -> bool {
    let (mut seen, mut next) = (BTreeSet::new(), vec![from.to_string()]);
    while let Some(at) = next.pop() {
        if at == to {
            return true;
        }
        if seen.insert(at.clone()) {
            next.extend(calls.get(&at).into_iter().flatten().cloned());
        }
    }
    false
}

/// The served doors that a place stands in, each with the path it is posted to: a
/// test that posts there calls it.
const ROUTES: [(&str, &str, &str); 6] = [
    ("/createAction", HANDLERS, "create_action"),
    ("/signAction", HANDLERS, "sign_action"),
    ("/relinquishOutput", HANDLERS, "relinquish_output"),
    ("/abortAction", HANDLERS, "abort_action"),
    ("/internalizeAction", HANDLERS, "internalize_action"),
    ("/arc-callback", "src/server/mod.rs", "arc_callback"),
];

/// The served doors' file.
const HANDLERS: &str = "src/server/handlers.rs";

/// One function: its file and its name.
type Fn = (String, String);

/// The files that have a function of each name, the shipped ones marked.
type Made = BTreeMap<String, BTreeMap<String, bool>>;

/// The last part of the module that `file` is.
fn module(file: &str) -> &str {
    let stem = file.trim_end_matches(".rs").trim_end_matches("/mod");
    stem.rsplit('/').next().unwrap_or(stem)
}

/// The function that a call in `file` of `name` is, said to be of the module `of`
/// where the call says one: the named module's, the file's own, the one shipped,
/// or the only one. A call that could be of several is of none.
fn resolved(made: &Made, file: &str, of: Option<&str>, name: &str) -> Option<Fn> {
    let files = made.get(name)?;
    let only = |mut found: Vec<&String>| match found.len() {
        1 => found.pop().cloned(),
        _ => None,
    };
    let own = files.contains_key(file) && matches!(of, None | Some("self" | "Self"));
    // A module's tests, and what it is made of, have its names (`use super::*`).
    let above = || {
        let mut at = file.trim_end_matches(".rs");
        while let Some((up, _)) = at.rsplit_once('/') {
            let home = format!("{up}.rs");
            if files.contains_key(&home) {
                return Some(home);
            }
            at = up;
        }
        None
    };
    // Of several, the only shipped one beside the caller in its own part of the crate.
    let nearest = || {
        let part = file.split('/').take(2).collect::<Vec<_>>().join("/");
        let part = part.trim_end_matches(".rs");
        let beside = |at: &str| {
            at.strip_prefix(part)
                .is_some_and(|at| at.starts_with(['/', '.']))
        };
        let shipped = files.iter().filter(|(at, s)| **s && beside(at));
        only(shipped.map(|(at, _)| at).collect())
    };
    let to = match own {
        true => Some(file.to_string()),
        // Two files may be of one module's name: the caller names the other one.
        false => matches!(of, None | Some("super"))
            .then(above)
            .flatten()
            .or_else(|| {
                only(
                    files
                        .keys()
                        .filter(|at| Some(module(at)) == of && *at != file)
                        .collect(),
                )
            })
            .or_else(|| {
                only(
                    files
                        .iter()
                        .filter(|(_, s)| **s)
                        .map(|(at, _)| at)
                        .collect(),
                )
            })
            .or_else(|| only(files.keys().collect()))
            .or_else(nearest),
    };
    Some((to?, name.to_string()))
}

/// The last word of `text`.
fn last_word(text: &str) -> &str {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    &text[text.rfind(|c| !word(c)).map_or(0, |i| i + 1)..]
}

/// The calls of every function of the crate and of its tests; a string that is a
/// served path is a call of its door.
fn every_call() -> BTreeMap<Fn, BTreeSet<Fn>> {
    let shipped: BTreeSet<String> = sources().into_iter().map(|one| one.file).collect();
    let every: Vec<_> = arch_support::every_source()
        .into_iter()
        .filter(|one| !one.file.starts_with("mcp/"))
        .map(|one| (one.file.clone(), apart(&one)))
        .collect();
    let opened = |bare: &str| -> Vec<(usize, String)> {
        let at = bare.match_indices("fn ").map(|(at, _)| at);
        at.filter(|at| last_word(&bare[..*at]).is_empty())
            .map(|at| (at, name_at(&bare[at + 3..])))
            .collect()
    };
    // A method is called of a value, and nothing else is.
    let (mut made, mut methods) = (Made::new(), Made::new());
    for (file, (_, bare)) in &every {
        for (at, name) in opened(bare) {
            let taken = bare[at..].split_once('(').map_or("", |(_, after)| after);
            let first = taken.split([',', ')']).next().unwrap_or_default();
            let kind = match first.split(':').next().map(last_word) {
                Some("self") => &mut methods,
                _ => &mut made,
            };
            let files = kind.entry(name).or_default();
            files.insert(file.clone(), shipped.contains(file));
        }
    }
    let mut out: BTreeMap<Fn, BTreeSet<Fn>> = BTreeMap::new();
    for (file, (strings, bare)) in &every {
        // A module that the file imports by another name.
        let renamed: BTreeMap<String, &str> = bare
            .match_indices(" as ")
            .map(|(at, _)| (name_at(&bare[at + 4..]), last_word(&bare[..at])))
            .collect();
        let opened = opened(bare);
        let within = |at: usize| {
            let n = opened.partition_point(|(from, _)| *from <= at);
            n.checked_sub(1)
                .map(|n| (file.clone(), opened[n].1.clone()))
        };
        for (at, _) in bare.match_indices('(') {
            let name = last_word(&bare[..at]);
            let before = &bare[..at - name.len()];
            if name.is_empty() || before.ends_with("fn ") {
                continue;
            }
            let of = before.strip_suffix("::").map(last_word);
            let of = of.map(|of| renamed.get(of).copied().unwrap_or(of));
            // `Type::method(value)` names one by its type.
            let to = match (before.ends_with('.'), of) {
                (true, _) => resolved(&methods, file, None, name),
                (false, None) => resolved(&made, file, of, name),
                (false, _) => {
                    resolved(&made, file, of, name).or_else(|| resolved(&methods, file, of, name))
                }
            };
            if let (Some(from), Some(to)) = (within(at), to) {
                out.entry(from).or_default().insert(to);
            }
        }
        // The router itself names every door, and calls none.
        for (route, home, door) in ROUTES.iter().filter(|_| file != "src/server/mod.rs") {
            for (at, _) in strings.match_indices(&format!("{route} ")) {
                let door = (home.to_string(), door.to_string());
                if let Some(from) = within(at) {
                    out.entry(from).or_default().insert(door);
                }
            }
        }
    }
    out
}

/// The name that `text` starts with.
fn name_at(text: &str) -> String {
    let word = |c: &char| c.is_alphanumeric() || *c == '_';
    text.chars().take_while(word).collect()
}

/// A test that holds a reason comes to the place that it excuses by the calls of
/// the code ([`every_call`]): one that drives another door says nothing of it.
#[test]
fn each_reason_is_held_by_a_test_that_calls_the_place() {
    let calls = every_call();
    let mut idle = Vec::new();
    for (file, place, _, is) in SITES {
        let No(_, held_by) = is else { continue };
        let place = (file.to_string(), place.to_string());
        let tests = calls.keys().filter(|(_, name)| name == held_by);
        let (mut seen, mut next) = (BTreeSet::new(), tests.cloned().collect::<Vec<Fn>>());
        while let Some(at) = next.pop() {
            if seen.insert(at.clone()) {
                next.extend(calls.get(&at).into_iter().flatten().cloned());
            }
        }
        if !seen.contains(&place) {
            idle.push(format!("{file}: {}: {held_by}", place.1));
        }
    }
    assert!(
        idle.is_empty(),
        "A12: tests that do not call the place: {idle:#?}"
    );
}

/// A road's NAME beside a place is no word alone: the road comes to the place by
/// the calls of the shipped code, or the place is what calls the road.
#[test]
fn each_road_named_beside_a_place_reaches_it() {
    let calls = named_calls();
    let table = root().join("src/tracker_words_witnesses/cleanup_beaten/every_road.rs");
    let table = std::fs::read_to_string(table).expect("the table");
    let entry = |road: &str| ENTRIES.iter().find(|(name, _)| *name == road);
    for (road, enters) in ENTRIES {
        assert!(calls.contains_key(enters), "A12: no function {enters}");
        // The table's own way into that one, with no age between two asks.
        let by = match enters {
            "reconcile_asking" => "reconcile_with",
            other => other,
        };
        let driven = table.contains(&format!("{by}("));
        assert!(driven, "A12: the table drives {road} by another door");
    }
    for (file, function, _, is) in SITES {
        let Roads(names) = is else { continue };
        for road in *names {
            let (_, enters) = entry(road).unwrap_or_else(|| panic!("A12: no entry of {road}"));
            let reached = comes_to(&calls, enters, function) || comes_to(&calls, function, enters);
            assert!(
                reached,
                "A12: {road} ({enters}) does not reach {file}: {function}"
            );
        }
    }
}

#[test]
fn the_scan_sees_each_end_and_no_other_write() {
    for end in [
        "UPDATE outputs SET spendable = 1 WHERE output_id = ?",
        "UPDATE outputs SET updated_at = 1, spent_by = NULL WHERE output_id = ?",
        "update or ignore transactions set status = 'failed'",
        "UPDATE proven_tx_reqs SET attempts = attempts + 1, \\\n status = ? WHERE txid = ?",
        "UPDATE refusal_holds SET ended_at = ?, ended_by = 'operator' WHERE txid = ?",
        "INSERT INTO refusal_holds (txid, ended_at) VALUES (?, ?)",
        "INSERT INTO outputs (a) VALUES (1) ON CONFLICT (a) DO UPDATE SET spendable = 1",
        "DELETE FROM locked_input_checks WHERE output_id = ?",
        "UPDATE {table} SET x = 1",
        "INSERT OR REPLACE INTO outputs (output_id) VALUES (?)",
        "REPLACE INTO transactions (txid) VALUES (?)",
        "UPDATE outputs AS o SET spendable = 1 WHERE o.output_id = ?",
        "UPDATE outputs o SET spent_by = ? WHERE o.output_id = ?",
        "UPDATE outputs SET spendable = (SELECT 1) WHERE output_id = ?",
        "UPDATE transactions SET updated_at = (SELECT 1 FROM x WHERE y = 2), status = 'failed'",
        "UPDATE outputs SET (spendable, spent_by) = (1, NULL) WHERE output_id = ?",
        "UPDATE outputs SET {column} = 1 WHERE output_id = ?",
        "UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?",
    ] {
        assert_eq!(written_at(end).len(), 1, "{end}");
    }
    for other in [
        "UPDATE outputs SET spendable = 0, spent_by = 7 WHERE spendable = 1",
        "UPDATE outputs SET satoshis = (SELECT spendable = 1 FROM x) WHERE spendable = 1",
        "INSERT OR REPLACE INTO tracker_states (txid) VALUES (?)",
        "UPDATE transactions SET status = 'completed' WHERE status = 'failed'",
        "UPDATE refusal_holds SET ended_at = NULL, ended_by = NULL WHERE ended_by = 'proof'",
        "SELECT 1 FROM outputs WHERE spendable = 1 AND spent_by = NULL",
        "INSERT INTO refusal_holds (txid, opened_at) VALUES (?, ?)",
        "DELETE FROM tracker_states WHERE txid = ?",
    ] {
        assert!(written_at(other).is_empty(), "{other}");
    }
}
