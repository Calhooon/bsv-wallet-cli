//! Rule A12: every place of the shipped code that ends a payment or frees a
//! coin of one is a road of the table that says when it may (#746,
//! `src/tracker_words_witnesses/cleanup_beaten/every_road.rs`), or is on
//! [`SITES`] with the reason that it is none. A new place fails here until it
//! is a road of the table, where its cells are driven, or has such a reason.
//!
//! A place is a statement of SQL in a string literal that
//! - writes a payment's or a request's `status` as `failed`, `invalid` or
//!   `doubleSpend`, or as a value bound at run time;
//! - writes `spendable` as anything but 0, or `spent_by` as `NULL`;
//! - ends a hold (`ended_at` or `ended_by` written as anything but `NULL`), or
//!   deletes a hold, a coin it lists, or a locked input's check;
//! - deletes a coin or a payment, or names its table at run time;
//!
//! or a call of the wallet library's that does one of those ([`DOORS`]). The
//! library's own passes under its monitor are not this wallet's calls.

mod arch_support;

use arch_support::{calls, root, sources};
use std::collections::BTreeMap;

/// The wallet library's calls that end a payment or free a coin of one,
/// and this wallet's own functions that do on what they are handed: a new
/// caller of one is a new place.
const DOORS: [&str; 14] = [
    "abort_action",
    "abort_abandoned",
    "retire_poisoned_chain",
    "retire_poisoned_chain_from",
    "retire_undeliverable_txid",
    "recheck_locked_inputs",
    "turn_on",
    "end_by_operator",
    "end_by_competitor",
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
    /// No road: why no payment that may still be mined is ended by it.
    No(&'static str),
}
use Is::{No, Roads};

/// `(file, function, how many places in it, what they are)`.
#[rustfmt::skip]
const SITES: &[(&str, &str, usize, Is)] = &[
    ("src/broadcast_reconcile.rs", "guarded_retire", 4, Roads(&["Sweep", "ReconcileHold", "ReconcileRelease", "CleanupSet", "Climb", "ReleaseHeld"])),
    ("src/broadcast_reconcile.rs", "recheck_locked", 1, Roads(&["Recheck", "Sweep", "ReconcileHold", "ReconcileRelease"])),
    ("src/broadcast_reconcile.rs", "retire_judged", 1, Roads(&["Sweep", "ReconcileHold", "ReconcileRelease", "CleanupSet", "Climb", "ReleaseHeld"])),
    ("src/broadcast_reconcile.rs", "run_pass", 2, Roads(&["ReconcileHold", "ReconcileRelease"])),
    ("src/broadcast_reconcile.rs", "run_sweep", 2, Roads(&["Sweep", "Recheck"])),
    ("src/commands/cleanup_abandoned.rs", "mark_failed", 2, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "reconcile_with", 5, Roads(&["CleanupHold", "CleanupRelease", "CleanupNoInput"])),
    ("src/commands/cleanup_abandoned.rs", "retire_stale_reqs", 1, No("the request of a payment that is failed already, so its proof is asked for no more: no coin")),
    ("src/commands/cleanup_abandoned.rs", "run", 1, Roads(&["CleanupSet", "Climb"])),
    ("src/commands/reconcile_outputs.rs", "phase_c", 1, Roads(&["BackOn"])),
    ("src/refusal_hold.rs", "close_by", 1, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold.rs", "end_under_root", 1, Roads(&["CleanupHold", "CleanupRelease", "CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold/beaten.rs", "close", 1, Roads(&["CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "claim", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "library_retire", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "release_open", 1, Roads(&["ReleaseHeld"])),
    ("src/refusal_hold/release.rs", "retire", 1, Roads(&["ReleaseHeld"])),
    ("src/retire_guard.rs", "abort_on_store", 1, Roads(&["AbortOnStore"])),
    ("src/server/broadcast_follow_up.rs", "retire_rejected_broadcast", 1, Roads(&["FollowUpHold", "FollowUpRelease"])),
    ("src/server/handlers.rs", "abort_guarded", 1, Roads(&["AbortServed"])),
    ("src/spend_guard.rs", "run", 1, No("the change of a payment that a status source holds: a coin that payment made, none that it spends")),
    ("src/store/back_on.rs", "turn_on", 1, Roads(&["BackOn"])),
    ("src/store/refusal_hold.rs", "claim_request", 1, Roads(&["ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_by_operator", 1, Roads(&["ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "end_in", 1, Roads(&["CleanupHold", "CleanupRelease", "CloseHold", "CloseRelease", "CloseBeforeSpend", "ReleaseHeld"])),
    ("src/store/refusal_hold.rs", "open_by_bytes", 2, No("a hold that opens, or opens again on its row: its coins are locked, none is let go")),
    ("src/store/refusal_hold.rs", "reopen", 1, No("the coins of a hold that opens again, listed anew in the same write: none is let go")),
    ("src/store/refusal_hold.rs", "unclaim_request", 1, No("a request given back the word that the claim took from it, after a retire that wrote nothing")),
    ("src/store/refusal_hold/beaten.rs", "mark_first_open", 2, No("the first open of a store: a payment an earlier version ended gets the row of an ended hold; no coin moves")),
    ("src/store/refusal_hold/beaten.rs", "open_in", 2, No("a beaten payment's hold that has no coin of ours to keep is written ended: no coin moves")),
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
        ("outputs", "spent_by") => value == "null",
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
                if table.starts_with('{') && is(to + 1, "set") {
                    out.push(*byte);
                    continue;
                }
                is(to + 1, "set") && {
                    let sets = words[(to + 2).min(words.len())..]
                        .iter()
                        .take_while(|(_, w)| w != "where" && w != "update" && w != "select");
                    let sets: Vec<&str> = sets.map(|(_, w)| w.as_str()).collect();
                    sets.windows(3)
                        .any(|three| three[1] == "=" && ends(&table, three[0], three[2]))
                }
            }
            // An upsert's `DO UPDATE SET`, or a row made ended.
            "into" => {
                let table = named(at + 1);
                let row: Vec<&str> = words[(at + 2).min(words.len())..]
                    .iter()
                    .take_while(|(_, w)| !["into", "update", "delete"].contains(&w.as_str()))
                    .map(|(_, w)| w.as_str())
                    .collect();
                let set = words[(at + 2).min(words.len())..]
                    .windows(3)
                    .take_while(|three| three[0].1 != "into")
                    .any(|three| three[1].1 == "=" && ends(&table, &three[0].1, &three[2].1));
                let upsert = words[(at + 2).min(words.len())..]
                    .iter()
                    .take_while(|(_, w)| w != "into")
                    .any(|(_, w)| w == "do");
                table == "refusal_holds" && row.contains(&"ended_at") || upsert && set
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

/// Every place of the shipped code: how many in each function.
fn found() -> BTreeMap<(String, String), usize> {
    let mut out = BTreeMap::new();
    for source in sources() {
        // The same bytes in both views, so a place's function is read by its
        // offset: a literal's own characters blank one for one.
        let pairs = source.code.chars().zip(source.bare.chars());
        let (mut strings, mut bare) = (String::new(), String::new());
        for (c, b) in pairs {
            let kept = if c == b && c != '\n' { ' ' } else { c };
            let kept = if kept.is_ascii() { kept } else { '?' };
            strings.push(kept);
            bare.push(if b.is_ascii() { b } else { '?' });
        }
        let mut at = written_at(&strings);
        for name in DOORS {
            let call = format!("{name}(");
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
    for (file, function, _, is) in SITES {
        match is {
            Roads(names) => reached.extend(names.iter().map(|name| name.to_string())),
            No(why) => assert!(why.len() > 20, "A12: {file}: {function}: say why"),
        }
    }
    for name in &reached {
        assert!(roads.contains(name), "A12: the table has no road {name}");
    }
    for road in &roads {
        assert!(reached.contains(road), "A12: no place is reached by {road}");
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
    ] {
        assert_eq!(written_at(end).len(), 1, "{end}");
    }
    for other in [
        "UPDATE outputs SET spendable = 0, spent_by = ? WHERE spendable = 1",
        "UPDATE transactions SET status = 'completed' WHERE status = 'failed'",
        "UPDATE refusal_holds SET ended_at = NULL, ended_by = NULL WHERE ended_by = 'proof'",
        "SELECT 1 FROM outputs WHERE spendable = 1 AND spent_by = NULL",
        "INSERT INTO refusal_holds (txid, opened_at) VALUES (?, ?)",
        "DELETE FROM tracker_states WHERE txid = ?",
    ] {
        assert!(written_at(other).is_empty(), "{other}");
    }
}
