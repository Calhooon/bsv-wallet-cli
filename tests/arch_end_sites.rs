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
//! A road named beside a place reaches it, by the calls of the shipped code
//! ([`ENTRIES`]); a reason that a place is no road names the test that holds it.

mod arch_support;

use arch_support::{calls, root, sources};
use std::collections::{BTreeMap, BTreeSet};

/// The wallet library's calls that write what a payment or a coin is, and this
/// wallet's own functions that end or free what they are handed, or that say of
/// a payment that it is over, known to the network or to be looked at later: a
/// new caller of one is a new place.
const DOORS: [&str; 26] = [
    "ingest_merkle_proof",
    "apply_event",
    "relinquish_output",
    "internalize_action",
    "create_action",
    "sign_action",
    "run_once",
    "end(storage",
    "mark_judged",
    "put_off",
    "raise_seen_root",
    "abort_action",
    "abort_abandoned",
    "retire_poisoned_chain",
    "retire_poisoned_chain_from",
    "retire_undeliverable_txid",
    "recheck_locked_inputs",
    "turn_on",
    "end_by_operator",
    "end_by_competitor",
    "end_by_setting",
    "end_under_root",
    "claim_request",
    "retire_never_announced",
    "retire_judged",
    "recheck_locked",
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
    ("src/broadcast_reconcile.rs", "drain_sse", 1, No("the same word, replayed by the broadcaster's stream and read by the same library call", "every_arcade_webhook_body_gets_the_toolbox_verdict")),
    ("src/broadcast_reconcile.rs", "guarded_retire", 6, Roads(&["Sweep", "ReconcileHold", "ReconcileRelease", "CleanupSet", "Climb", "ReleaseHeld"])),
    ("src/broadcast_reconcile.rs", "recheck_locked", 4, Roads(&["Recheck", "Sweep", "ReconcileHold", "ReconcileRelease"])),
    ("src/broadcast_reconcile.rs", "retire_judged", 1, Roads(&["Sweep", "ReconcileHold", "ReconcileRelease", "CleanupSet", "Climb", "ReleaseHeld"])),
    ("src/broadcast_reconcile.rs", "run_pass", 2, Roads(&["ReconcileHold", "ReconcileRelease"])),
    ("src/broadcast_reconcile.rs", "run_sweep", 2, Roads(&["Sweep", "Recheck"])),
    ("src/commands/cleanup_abandoned.rs", "mark_failed", 2, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "reconcile_with", 6, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "retire_stale_reqs", 1, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "run", 1, Roads(&["CleanupSet", "Climb"])),
    ("src/commands/drain.rs", "run", 1, No("a new payment, made behind the spend gate of coins that it offers", "a_drain_and_a_split_are_sized_beside_a_held_coin")),
    ("src/commands/gift_send.rs", "run", 1, No("a new payment, made behind the spend gate of coins that it offers", "a_gift_send_reads_announced_once_taken")),
    ("src/commands/reconcile_outputs.rs", "link_spent", 1, No("a coin on offer that a confirmed transaction spends is turned off under its spender: locked, none freed", "phase_b_relinks_when_the_confirmed_spender_is_ours")),
    ("src/commands/reconcile_outputs.rs", "phase_a", 2, No("a coin on offer that a live payment of ours spends is turned off under it: locked, none freed", "phase_a_relinks_an_input_of_a_live_tx_the_db_shows_unspent")),
    ("src/commands/reconcile_outputs.rs", "phase_c", 1, Roads(&["BackOn"])),
    ("src/commands/sync.rs", "sync_leads", 1, No("a coin on offer that a proven transaction spends is taken off offer: none freed", "the_reconcile_relinquishes_only_on_a_spender_bound_by_bytes_outpoint_and_root")),
    ("src/commands/tick.rs", "run", 1, No("the wallet library's own passes under its monitor, once: no call of this wallet's", "the_tick_a_dry_run_and_three_monitor_passes_raise_no_seen_root")),
    ("src/receive_door.rs", "take_in", 1, No("a payment received: its outputs come in, and no payment of ours is ended", "a_valid_beef_over_the_old_body_cap_is_internalized")),
    ("src/refusal_hold.rs", "end", 1, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold.rs", "end_under_root", 1, Roads(&["CleanupHold", "CleanupRelease", "CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold.rs", "settle", 3, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold/beaten.rs", "end_judged", 2, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "claim", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "library_retire", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "release_open", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "retire", 1, Roads(&["ReleaseHeld"])),
    ("src/respend.rs", "settle", 1, No("the checked proof of a transaction that replaced one of ours: it is mined", "settle_the_replacements_own_bytes_and_root_move_its_input")),
    ("src/retire_guard.rs", "abort_on_store", 1, Roads(&["AbortOnStore"])),
    ("src/retire_guard.rs", "judge_by_the_setting", 1, Roads(&["FollowUpRelease", "ReconcileRelease", "CleanupRelease", "CloseRelease"])),
    ("src/server/broadcast_follow_up.rs", "retire_rejected_broadcast", 2, Roads(&["FollowUpHold", "FollowUpRelease"])),
    ("src/server/handlers.rs", "abort_guarded", 1, Roads(&["AbortServed"])),
    ("src/server/handlers.rs", "create_action", 2, No("a new payment, made behind the spend gate of coins that it offers", "a_named_input_the_gate_would_hold_is_refused")),
    ("src/server/handlers.rs", "relinquish_output", 1, No("a coin that its owner takes off offer: none of a payment's inputs is freed", "record_funded_relinquish_and_caller_input")),
    ("src/server/handlers.rs", "sign_action", 1, No("a payment built already, signed: it spends the coins that it locked", "the_deferred_path_tallies_its_reference_then_sign_action_fills_the_txid")),
    ("src/spend_gate/from.rs", "create_action_from", 1, No("the gate's own door for coins named by their transaction", "a_named_input_the_gate_would_hold_is_refused")),
    ("src/spend_guard.rs", "run", 1, No("the change of a payment that a status source holds: a coin that payment made, none that it spends", "the_heal_at_start_restores_the_holds_a_015_process_left")),
    ("src/store/back_on.rs", "turn_on", 1, Roads(&["BackOn"])),
    ("src/store/refusal_hold.rs", "claim_request", 1, Roads(&["ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_by_operator", 1, Roads(&["ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_in", 1, Roads(&["CleanupHold", "CleanupRelease", "CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "open_by_bytes", 1, No("a hold that opens, or opens again on its row: its coins are locked, none is let go", "a_hold_opens_where_a_coin_would_be_freed_and_lists_no_coin_on_offer")),
    ("src/store/refusal_hold.rs", "reopen", 1, No("the coins of a hold that opens again, listed anew in the same write: none is let go", "a_hold_ended_on_a_proof_is_opened_again_when_its_payment_is_definitively_absent")),
    ("src/store/refusal_hold.rs", "unclaim_request", 1, No("a request given back the word that the claim took from it, after a retire that wrote nothing", "release_held_gives_the_claimed_request_back_when_the_retire_faults")),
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

/// Every place of the shipped code: how many in each function.
fn found() -> BTreeMap<(String, String), usize> {
    let mut out = BTreeMap::new();
    for source in sources() {
        let (strings, bare) = apart(&source);
        let mut at = written_at(&strings);
        for name in DOORS {
            // A name with its first argument is the hold's end, one word of many.
            let call = match name.contains('(') {
                true => name.to_string(),
                false => format!("{name}("),
            };
            let sites = bare.match_indices(&call).filter(|(i, _)| {
                let line = bare[..*i].rfind('\n').map_or(0, |n| n + 1);
                calls(&bare[line..i + call.len()], &call) > calls(&bare[line..*i], &call)
            });
            at.extend(sites.map(|(i, _)| i));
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
    ("CleanupHold", "reconcile_with"),
    ("CleanupRelease", "reconcile_with"),
    ("CleanupNoInput", "reconcile_with"),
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
        let driven = table.contains(&format!("{enters}(")) || enters == "reconcile_with";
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
