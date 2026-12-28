//! Which shipped files write the coin tables (#751). A coin's life is four
//! tables of the wallet library's (`outputs`, `transactions`,
//! `proven_tx_reqs`, `proven_txs`): a statement that sets `spendable = 1` in
//! a new place offers a spent or a held coin again, and that place's own
//! tests agree with it. So the files that write them are named here, by file
//! and with no count: a new writer is a line of this list, for its review to
//! read. A read is not a writer, nor is a call of the library's own doors.
//!
//! A writer is an `UPDATE`, an `INSERT` (or `REPLACE`) or a `DELETE` of one
//! of the four in a string literal of the shipped code, on one line or over
//! several, in any case; a table named at run time (`UPDATE {table}`) counts
//! as one of them.

mod arch_support;

use arch_support::{judge_files, sources, Hit};

/// The coin tables.
const TABLES: &[&str] = &["outputs", "transactions", "proven_tx_reqs", "proven_txs"];

/// `(file, what it writes)`, as the tree does today.
const WRITERS: &[(&str, &str)] = &[
    (
        "src/broadcast_reconcile.rs",
        "transactions, proven_tx_reqs: a payment a status source holds, its proof asked for; no coin",
    ),
    (
        "src/commands/cleanup_abandoned.rs",
        "outputs, transactions, proven_tx_reqs: a dead payment retired, its inputs given back or left off",
    ),
    (
        "src/commands/reconcile_outputs.rs",
        "outputs: a coin the chain says is spent, taken off",
    ),
    (
        "src/spend_gate.rs",
        "outputs: the change mark of a coin of the default basket",
    ),
    (
        "src/spend_guard.rs",
        "outputs: a coin no broadcaster took, held; the hold of an earlier version, healed",
    ),
    (
        "src/store/back_on.rs",
        "outputs: a coin that reads off with nothing keeping it off, put back",
    ),
    (
        "src/store/beside_failed.rs",
        "outputs: a coin that an ending hold would offer, locked under the earlier failed payment that spends it",
    ),
    (
        "src/store/refusal_hold.rs",
        "proven_tx_reqs: a held payment's request, its history and its status",
    ),
    (
        "src/store/refusal_hold/beaten/replaced.rs",
        "outputs: the coins of a beaten payment whose hold opens again, taken off",
    ),
    (
        "src/store/respend.rs",
        "outputs: the coins a respend takes from the payment it replaces",
    ),
];

/// The words an SQL `INTO` follows (`INSERT INTO`, `INSERT OR IGNORE INTO`).
const INSERTS: &[&str] = &["insert", "replace", "ignore", "abort", "fail", "rollback"];

/// The 1-based lines of `strings` (a file's string literals, every newline
/// kept) at which a statement that writes a coin table names it.
fn written_at(strings: &str) -> Vec<usize> {
    let mut words = Vec::new();
    for (n, line) in strings.lines().enumerate() {
        words.extend(
            line.split(|c: char| c.is_whitespace() || "\\\"`(;".contains(c))
                .filter(|w| !w.is_empty())
                .map(|w| (n + 1, w.to_ascii_lowercase())),
        );
    }
    let is = |at: usize, word: &str| words.get(at).is_some_and(|(_, w)| w == word);
    let mut out = Vec::new();
    for at in 0..words.len() {
        let insert = INSERTS.iter().any(|w| is(at, w)) && is(at + 1, "into");
        let delete = is(at, "delete") && is(at + 1, "from");
        let table = if is(at, "update") && is(at + 1, "or") {
            at + 3
        } else if is(at, "update") {
            at + 1
        } else if insert || delete {
            at + 2
        } else {
            continue;
        };
        if let Some((line, name)) = words.get(table) {
            let name = name.strip_prefix("main.").unwrap_or(name);
            if TABLES.contains(&name) || name.starts_with('{') {
                out.push(*line);
            }
        }
    }
    out
}

#[test]
fn the_coin_tables_are_written_only_by_the_listed_files() {
    let mut found = Vec::new();
    for source in sources() {
        // The literals' text: the code view where the bare view is blank.
        let strings: String = source
            .code
            .chars()
            .zip(source.bare.chars())
            .map(|(c, b)| if c == b && c != '\n' { ' ' } else { c })
            .collect();
        for line in written_at(&strings) {
            found.push(Hit {
                file: source.file.clone(),
                line,
                text: strings
                    .lines()
                    .nth(line - 1)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            });
        }
    }
    judge_files(
        "a file that writes a coin table is on WRITERS",
        &found,
        WRITERS,
    );
}

/// The scan sees each shape of a write and no read.
#[test]
fn the_scan_sees_a_write_and_no_read() {
    for write in [
        "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?",
        "update or ignore transactions set status = 'failed'",
        "INSERT INTO proven_txs (txid) VALUES (?)",
        "REPLACE INTO transactions (txid) VALUES (?)",
        "INSERT OR REPLACE INTO main.outputs(txid) VALUES (?)",
        "DELETE FROM proven_tx_reqs WHERE txid = ?",
        "UPDATE \\\n     outputs SET spendable = 0",
        "UPDATE {table} SET raw_tx = ? WHERE txid = ?",
    ] {
        assert_eq!(written_at(write).len(), 1, "{write}");
    }
    for read in [
        "SELECT spendable FROM outputs WHERE txid = ?",
        "UPDATE tracker_meta SET value = ? WHERE key IN (SELECT txid FROM outputs)",
        "INSERT INTO refusal_holds (txid) SELECT txid FROM transactions",
        "DELETE FROM refusal_hold_inputs WHERE txid = ?",
        "Split into {} UTXOs",
    ] {
        assert!(written_at(read).is_empty(), "{read}");
    }
}
