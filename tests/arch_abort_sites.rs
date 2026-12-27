//! Rule A11: a payment of ours is ended by the wallet library only behind
//! this wallet's own guard (#746). The library reads its own record of a
//! payment's posts; the tracker's posts and their answers are on this
//! wallet's rows, which the guard (`src/retire_guard.rs`) reads. So each call
//! of the library's aborts, and of its retires, stands in a function that
//! has asked the guard, or is reached only through one that has: the
//! allowlist names every site, and [`GUARDED`] the guard ahead of each.

mod arch_support;

use arch_support::{calls, sources, Rule};

/// The library's calls that end a payment.
const ENDS: [&str; 5] = [
    "abort_action",
    "abort_abandoned",
    "retire_poisoned_chain",
    "retire_poisoned_chain_from",
    "retire_undeliverable_txid",
];

#[rustfmt::skip]
const ALLOWED: &[(&str, usize, &str)] = &[
    ("src/broadcast_reconcile.rs", 3, "guarded_retire: the dry run that names the set, the retire of what is built on a payment beaten at the depth, then the set's once no member was taken"),
    ("src/refusal_hold/release.rs", 1, "library_retire, from the judged root, reached through retire, which asks retire_never_announced"),
    ("src/retire_guard.rs", 1, "abort_on_store: the abort of a pass that has no wallet at hand"),
    ("src/server/broadcast_follow_up.rs", 1, "retire_rejected_broadcast, reached once broadcaster_took said no"),
    ("src/server/handlers.rs", 1, "abort_guarded: the served abortAction and the CLI's abort-action"),
];

/// `(file, function, the guard, what it stands ahead of)`: the guard is
/// asked in the function's body before the first of what follows it.
const GUARDED: &[(&str, &str, &str, &str)] = &[
    (
        "src/server/handlers.rs",
        "abort_guarded",
        "abort_refused_for(",
        "abort_action(",
    ),
    (
        "src/retire_guard.rs",
        "abort_on_store",
        "abort_refused_for(",
        "abort_action(",
    ),
    // The dry run ahead of the guard writes nothing.
    (
        "src/broadcast_reconcile.rs",
        "guarded_retire",
        "objection(",
        "&dry.root, ",
    ),
    (
        "src/broadcast_reconcile.rs",
        "guarded_retire",
        "built_on_beaten(",
        "retire_poisoned_chain(",
    ),
    (
        "src/broadcast_reconcile.rs",
        "objection",
        "first_taken(",
        "kept_on_record(",
    ),
    (
        "src/refusal_hold/release.rs",
        "retire",
        "retire_never_announced(",
        "retire_claimed(",
    ),
    (
        "src/server/broadcast_follow_up.rs",
        "apply_presence_report",
        "broadcaster_took(",
        "absent_untaken(",
    ),
];

/// The functions between a guard and the library's call: each is called from
/// one place, so no road goes round the guard.
const ONCE: [&str; 4] = [
    "retire_claimed(",
    "library_retire(",
    "absent_untaken(",
    "retire_rejected_broadcast(",
];

/// The calls on one line of code, and the paths that end in one of the names
/// as a value (`.map(StorageSqlx::abort_action)`).
fn ends(bare: &str) -> usize {
    ENDS.iter()
        .map(|name| {
            let path = format!("::{name}");
            let value = bare.match_indices(&path).filter(|(at, path)| {
                let next = bare[at + path.len()..].chars().next();
                !next.is_some_and(|c| c == '(' || c == '_' || c.is_alphanumeric())
            });
            calls(bare, &format!("{name}(")) + value.count()
        })
        .sum()
}

const RULE: Rule = Rule {
    name: "A11: a payment ended outside this wallet's guard",
    homes: &[],
    allowed: ALLOWED,
    sites: |l| {
        // The router names its handler, which goes through `abort_guarded`.
        let route = l.bare.matches("handlers::abort_action)").count();
        ends(l.bare) - route
    },
};

#[test]
fn the_shipped_code_ends_a_payment_only_in_the_guarded_functions() {
    RULE.check();
}

/// The body of `fn name` in `bare`, its braces matched.
fn body<'a>(bare: &'a str, name: &str) -> Option<&'a str> {
    let at = [format!("fn {name}("), format!("fn {name}<")]
        .iter()
        .find_map(|opening| bare.find(opening))?;
    let open = at + bare[at..].find('{')?;
    let mut depth = 0usize;
    for (i, c) in bare[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(&bare[open..=open + i]);
        }
    }
    None
}

/// Whether `guard` is in `body` ahead of the first `act`, and `act` is there.
fn asked_first(body: &str, guard: &str, act: &str) -> bool {
    matches!((body.find(guard), body.find(act)), (Some(g), Some(a)) if g < a)
}

#[test]
fn the_guard_is_asked_before_each_call() {
    let sources = sources();
    for (file, function, guard, act) in GUARDED {
        let source = sources.iter().find(|s| s.file == *file);
        let source = source.unwrap_or_else(|| panic!("{file} is gone"));
        let body = body(&source.bare, function);
        let body = body.unwrap_or_else(|| panic!("{file}: no fn {function}"));
        assert!(
            asked_first(body, guard, act),
            "A11: {file}: {function} must ask {guard}..) before {act}"
        );
    }
    for name in ONCE {
        let sites: usize = sources
            .iter()
            .flat_map(|s| s.bare.lines())
            .map(|line| calls(line, name))
            .sum();
        assert_eq!(sites, 1, "A11: {name}..) is called behind its guard alone");
    }
}

#[test]
fn the_counter_sees_a_call_and_no_other_word() {
    for line in [
        "storage.abort_action(auth, args).await",
        "WalletStorageWriter::abort_action(&storage, auth, args)",
        "references.map(StorageSqlx::abort_action)",
        "storage.abort_abandoned(user).await",
    ] {
        assert_eq!(ends(&arch_support::views(line).1), 1, "{line}");
    }
    for line in [
        "pub async fn abort_action(",
        "let abort_action_result = abort_guarded(&wallet, args);",
        r#"let s = "storage.abort_action(args)";"#,
        "// storage.abort_action(args)",
    ] {
        assert_eq!(ends(&arch_support::views(line).1), 0, "{line}");
    }
    let late = "{ storage.abort_action(a); abort_refused_for(b); }";
    assert!(!asked_first(late, "abort_refused_for(", "abort_action("));
}
