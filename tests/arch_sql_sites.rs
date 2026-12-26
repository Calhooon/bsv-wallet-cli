//! Rule A2 (#73): SQL lives behind the storage boundary. The boundary is
//! `src/store.rs` and its module `src/store/origin_grants.rs` (the crate's
//! own tables beside the toolbox's, #414) with its probe record
//! `src/store/origin_grants/probes.rs` (#539) and its month's tally
//! `src/store/origin_grants/spends.rs` (#414 L6) and its window's rows
//! `src/store/origin_grants/window.rs` and its pending table's rebuilds
//! `src/store/origin_grants/rebuild.rs` (#534), its chain word's reads
//! and write `src/store/chain.rs` (#682), and its module
//! `src/store/subject.rs` (the places a transaction's bytes are kept,
//! BRC-237), and its module `src/store/refusal_hold.rs` (the hold record of
//! a refused payment's coins) with the one reading of what the holds keep
//! `src/store/refusal_hold/beside.rs`, its beaten payments' rows
//! `src/store/refusal_hold/beaten.rs` and `beaten/replaced.rs`, its upgrade pass's rows
//! `src/store/refusal_hold/upgrade.rs` and its release's rows
//! `src/store/refusal_hold/released.rs`, and its module `src/store/respend.rs` (the
//! respend's record, #660), and its module `src/store/competitors.rs` (what
//! the store records of a payment's competitors), and its module
//! `src/store/send_with.rs` (the payments a `sendWith` names, #147), and its
//! module `src/store/back_on.rs` (the coins that read off with nothing
//! keeping them off, #755), and its module `src/store/unvouched.rs` (the
//! heights the tracker's ring of tips does not vouch for, #799), and the
//! toolbox itself; every other file that holds an `sqlx` query call (by
//! path, `sqlx::query(`, or bare after a `use sqlx::query`, and that `use`
//! itself) or an SQL statement in a string literal is listed with its
//! count, and #89 moves them behind the boundary.

mod arch_support;

use arch_support::{calls, count, imports, Line, Rule};

/// The storage boundary.
const BOUNDARY: &[&str] = &[
    "src/store.rs",
    "src/store/back_on.rs",
    "src/store/origin_grants.rs",
    "src/store/origin_grants/probes.rs",
    "src/store/origin_grants/spends.rs",
    "src/store/origin_grants/window.rs",
    "src/store/origin_grants/rebuild.rs",
    "src/store/chain.rs",
    "src/store/subject.rs",
    "src/store/refusal_hold.rs",
    "src/store/refusal_hold/beaten.rs",
    "src/store/refusal_hold/beaten/replaced.rs",
    "src/store/refusal_hold/beside.rs",
    "src/store/refusal_hold/upgrade.rs",
    "src/store/refusal_hold/released.rs",
    "src/store/respend.rs",
    "src/store/competitors.rs",
    "src/store/send_with.rs",
    "src/store/unvouched.rs",
];

/// The words that open an SQL statement, as they appear in a literal.
const STATEMENTS: &[&str] = &[
    "SELECT ",
    "INSERT ",
    "UPDATE ",
    "DELETE FROM",
    "CREATE TABLE",
    "CREATE INDEX",
    "CREATE UNIQUE INDEX",
    "ALTER TABLE",
    "DROP TABLE",
    "PRAGMA ",
];

/// The `sqlx` functions and macros that run a statement, by name: by path
/// (`sqlx::query(`) or bare (after a `use sqlx::query`). A method of the
/// same name (`.query(`, a request builder's) is not one of them.
const CALLS: &[&str] = &[
    "query(",
    "query_as(",
    "query_as::<",
    "query_scalar(",
    "query_scalar::<",
    "raw_sql(",
    "query!(",
    "query_as!(",
    "query_scalar!(",
];

/// The same functions as names a `use` brings in.
const NAMES: &[&str] = &["query", "query_as", "query_scalar", "raw_sql"];

/// `(file, today's SQL sites, why)`. Only shrinks; #89 empties it.
const ALLOWED: &[(&str, usize, &str)] = &[
    (
        "src/broadcast_reconcile.rs",
        7,
        "the reconciler's reads of the toolbox's tables",
    ),
    (
        "src/chain_feed_status.rs",
        5,
        "the feed's status in tracker_meta, read and written (moved whole from src/chain_feed.rs, #710)",
    ),
    ("src/commands/balance.rs", 1, "the balance's direct sums"),
    ("src/commands/cleanup_abandoned.rs", 28, "a repair pass"),
    ("src/commands/reconcile_outputs.rs", 12, "a repair pass"),
    (
        "src/commands/ui.rs",
        29,
        "the database inspector, which runs read-only SQL by design",
    ),
    (
        "src/relay.rs",
        40,
        "the relay binary's own database, not the wallet's: its two tables, and each bound of a token's queue judged in the statement that writes",
    ),
    ("src/retire_guard.rs", 12, "the retire guard's reads"),
    (
        "src/server/broadcast_follow_up.rs",
        2,
        "the follow-up's request history",
    ),
    (
        "src/server/post_word.rs",
        2,
        "the post word's request history",
    ),
    (
        "src/spend_gate.rs",
        15,
        "the spend gate's reads of its own proof records (#89 moves them)",
    ),
    ("src/spend_guard.rs", 17, "the spend guard's reads"),
    (
        "src/tracker_host.rs",
        61,
        "the tracker host's reads and writes",
    ),
];

/// The statements in the line's string literals, its `sqlx` calls (not a
/// method of the same name), and the `use` that brings one in.
fn sql_sites(l: &Line) -> usize {
    let strings = l.strings();
    let statements: usize = STATEMENTS.iter().map(|w| count(&strings, w)).sum();
    let calls: usize = CALLS
        .iter()
        .map(|c| calls(l.bare, c).saturating_sub(count(l.bare, &format!(".{c}"))))
        .sum();
    statements + calls + imports(l, NAMES)
}

const RULE: Rule = Rule {
    name: "A2: SQL outside the storage boundary",
    homes: BOUNDARY,
    allowed: ALLOWED,
    sites: sql_sites,
};

#[test]
fn sql_lives_behind_the_storage_boundary() {
    RULE.check();
}

/// The tracker's word for bytes handed to a broadcaster that has not
/// answered. It stands beside `built` in every list of the stored words:
/// no row of this host reads it until the host feeds a hand-over, and a
/// list without it would read such a row in silence.
const HANDED: &str = "handed";

/// `(file, the list as written, why)`: a list of the stored words that
/// names `built` and not [`HANDED`], each with its reason. Empty today.
const BUILT_WITHOUT_HANDED: &[(&str, &str, &str)] = &[];

/// The labels the host writes for the tracker's words: `WORD_LABELS` as
/// `src/tracker_host.rs` declares it, the one list `word_label` is held to.
fn word_labels() -> Vec<String> {
    let text = std::fs::read_to_string(arch_support::root().join("src/tracker_host.rs"))
        .expect("the tracker host");
    let start = text
        .find("pub const WORD_LABELS")
        .expect("WORD_LABELS is declared in the tracker host");
    let body = &text[start..];
    let body = &body[body.find('=').expect("its value")..body.find("];").expect("its end")];
    body.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// The quoted words of each `word IN (` or `word NOT IN (` list in `strings`
/// (a line's string literals), as written.
fn word_lists(strings: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for opening in ["word IN (", "word NOT IN ("] {
        for (at, _) in strings.match_indices(opening) {
            let rest = &strings[at + opening.len()..];
            let list = rest.find(')').map_or(rest, |end| &rest[..end]);
            let words = list
                .split('\'')
                .skip(1)
                .step_by(2)
                .map(str::to_string)
                .collect();
            out.push((format!("{opening}{list})"), words));
        }
    }
    out
}

/// Every list of the tracker's stored words in the shipped code names only
/// the tracker's labels ([`word_labels`], and [`HANDED`]), on one line, and
/// a list that names `built` names `handed` too, unless
/// [`BUILT_WITHOUT_HANDED`] gives its reason.
#[test]
fn every_list_of_the_stored_words_holds_to_the_trackers_labels() {
    let labels = word_labels();
    assert!(labels.iter().any(|l| l == "built"), "{labels:?}");
    let faults = std::cell::RefCell::new(Vec::new());
    let found = arch_support::hits(|line| {
        let lists = word_lists(&line.strings());
        for (list, words) in &lists {
            let at = format!("{}:{}: {list}", line.source.file, line.number);
            let mut faults = faults.borrow_mut();
            if !list.ends_with("')") {
                faults.push(format!(
                    "{at}: a list of the stored words is read on one line"
                ));
            }
            for word in words {
                if word != HANDED && !labels.contains(word) {
                    faults.push(format!("{at}: `{word}` is no label of the tracker's words"));
                }
            }
            let built = words.iter().any(|w| w == "built");
            let handed = words.iter().any(|w| w == HANDED);
            let excused = BUILT_WITHOUT_HANDED
                .iter()
                .any(|(file, written, _)| *file == line.source.file && written == list);
            if built && !handed && !excused {
                faults.push(format!("{at}: names `built` and not `{HANDED}`"));
            }
        }
        lists.len()
    });
    let seen = found.len();
    let faults = faults.into_inner();
    assert!(seen > 0, "no list of the stored words was found");
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The scanner reads a list as written: a word outside the labels, a list
/// naming `built` without `handed`, and a list that does not close on its
/// line are each told apart from a list that holds.
#[test]
fn the_word_list_scanner_reads_each_list_as_written() {
    let lists = word_lists("WHERE s.word IN ('unknown', 'built') OR word NOT IN ('mined')");
    assert_eq!(
        lists,
        vec![
            (
                "word IN ('unknown', 'built')".to_string(),
                vec!["unknown".to_string(), "built".to_string()]
            ),
            (
                "word NOT IN ('mined')".to_string(),
                vec!["mined".to_string()]
            ),
        ]
    );
    let open = word_lists("WHERE word IN ('unknown', ");
    assert_eq!(open[0].0, "word IN ('unknown', )");
    assert!(!open[0].0.ends_with("')"));
    let labels = word_labels();
    for label in ["unknown", "built", "mined", "abandoned"] {
        assert!(labels.iter().any(|l| l == label), "{label}: {labels:?}");
    }
}
