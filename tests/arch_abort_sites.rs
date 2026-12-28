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
    ("src/retire_guard/door.rs", 6, "the one door: the abort of the wallet and of the store, the retire of one found absent, the two dry runs that name a set, and the retire of a judged one"),
];

/// `(file, function, the guard, what it stands ahead of)`: the guard is
/// asked in the function's body before the first of what follows it.
const GUARDED: &[(&str, &str, &str, &str)] = &[
    (
        "src/retire_guard/door.rs",
        "abort_by_wallet",
        "abort_judged(",
        "abort_action(",
    ),
    (
        "src/retire_guard/door.rs",
        "abort_on_store",
        "abort_judged(",
        "abort_action(",
    ),
    (
        "src/retire_guard/door.rs",
        "abort_judged",
        "abort_refused(",
        "rows_named(",
    ),
    // The earlier failed payments that spend the coins: asked, then the call.
    (
        "src/retire_guard/door.rs",
        "through",
        "beside(",
        "call.await",
    ),
    (
        "src/retire_guard/door.rs",
        "retire_set",
        "takes_saved(",
        "through(",
    ),
    // The chain that the call takes along is read there, and its takes kept.
    (
        "src/retire_guard/door.rs",
        "takes_saved",
        "poisoned_descendants(",
        "takes::save(",
    ),
    // The dry run ahead of the guard writes nothing.
    (
        "src/broadcast_reconcile.rs",
        "guarded_retire",
        "objection(",
        "retire_judged(",
    ),
    (
        "src/broadcast_reconcile.rs",
        "retire_judged",
        "dry.outcome != PoisonOutcome::Retired",
        "retire_set(",
    ),
    (
        "src/retire_guard.rs",
        "abort_refused",
        "abort_refused_for(",
        "kept_above(",
    ),
    (
        "src/server/broadcast_follow_up.rs",
        "retire_rejected_broadcast",
        "kept_above(",
        "retire_absent(",
    ),
    (
        "src/broadcast_reconcile.rs",
        "guarded_retire",
        "built_on_beaten(",
        "set_of(",
    ),
    (
        "src/retire_guard.rs",
        "objection",
        "still_taken(",
        "may_be_mined(",
    ),
    // The one question: a take, an open hold, or who may still hold it.
    (
        "src/retire_guard.rs",
        "still_taken",
        "broadcaster_took(",
        "end_of(",
    ),
    (
        "src/retire_guard.rs",
        "may_be_mined",
        "still_taken(",
        "open_hold_of(",
    ),
    (
        "src/retire_guard.rs",
        "may_be_mined",
        "open_hold_of(",
        "may_hold_now(",
    ),
    // Before the first act of either road: the root's own post and hold.
    (
        "src/broadcast_reconcile.rs",
        "guarded_retire",
        "root_stands(",
        "set_from(",
    ),
    (
        "src/server/broadcast_follow_up.rs",
        "retire_rejected_broadcast",
        "root_stands(",
        "retire_absent(",
    ),
    // The re-check frees a coin and asks nothing itself.
    (
        "src/broadcast_reconcile.rs",
        "recheck_locked",
        "coins_kept_by(",
        "recheck_coins(",
    ),
    (
        "src/retire_guard.rs",
        "coins_kept_by",
        "root_kept(",
        "kept_above(",
    ),
    (
        "src/retire_guard.rs",
        "kept_above",
        "poisoned_descendants(",
        "objection(",
    ),
    // `cleanup-abandoned` ends a payment by its own writes, not the library's.
    (
        "src/commands/cleanup_abandoned.rs",
        "reconcile_asking",
        "kept_above(",
        "write_tx(",
    ),
    (
        "src/commands/cleanup_abandoned.rs",
        "reconcile_asking",
        "kept_above(",
        "mark_failed(",
    ),
    (
        "src/refusal_hold/release.rs",
        "claim_failed",
        "kept_above(",
        "claim(",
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
/// one place, so no road goes round the guard. A call whose last argument reads
/// `false` is a dry run, which writes nothing: it is not one of them.
const ONCE: [&str; 7] = [
    "recheck_locked_inputs(",
    "recheck_coins(",
    "mark_failed(",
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
            .filter(|line| !line.contains(", false)"))
            .map(|line| calls(line, name))
            .sum();
        assert_eq!(sites, 1, "A11: {name}..) is called behind its guard alone");
    }
}

/// The arguments of each call of `name` in `bare`.
fn arguments<'a>(bare: &'a str, name: &str) -> Vec<&'a str> {
    let opening = format!("{name}(");
    bare.match_indices(&opening)
        .filter_map(|(at, _)| bare[at + opening.len()..].split(')').next())
        .collect()
}

/// The two halves of the retire's rule: the library's real run is made only
/// behind a dry run that was judged, and from the root that one named. So the
/// entry that climbs is only ever a dry run, and the real run of a judged set
/// is one call, `retire_judged`'s of the door, from its report's root.
///
/// What the text cannot show: that the report handed to `retire_judged` is
/// the one the guard judged, in the same pass (the tests of
/// `judged_set_tests.rs` and `released.rs` do); a payment that joins the set
/// between the two (the log names it); and the library's own passes under its
/// monitor, which are not this wallet's calls.
#[test]
fn a_set_is_retired_from_its_judged_root_and_never_by_a_climb() {
    let mut climbs = 0;
    let mut real = Vec::new();
    let mut sets = Vec::new();
    let mut judged = Vec::new();
    for source in sources() {
        for asked in arguments(&source.bare, "retire_poisoned_chain_from") {
            climbs += 1;
            let words: Vec<&str> = asked.split(',').map(str::trim).collect();
            assert!(words.contains(&"false"), "A11: {}: {asked}", source.file);
        }
        for asked in arguments(&source.bare, "retire_poisoned_chain") {
            if asked.split(',').any(|word| word.trim() == "true") {
                real.push(source.file.clone());
            }
        }
        for asked in arguments(&source.bare, "door::retire_set") {
            sets.push((source.file.clone(), asked.contains("&dry.root")));
        }
        let calls = source
            .bare
            .lines()
            .map(|line| calls(line, "retire_judged("));
        judged.extend(std::iter::repeat_n(source.file.clone(), calls.sum()));
    }
    assert_eq!(climbs, 1, "A11: the dry run that names the set");
    let home = "src/broadcast_reconcile.rs".to_string();
    assert_eq!(real, ["src/retire_guard/door.rs"], "A11: the door's alone");
    // The other one takes what is built on a payment beaten at the depth, each
    // root of it judged by `built_on_beaten`.
    sets.sort();
    let whole = [(home.clone(), false), (home.clone(), true)];
    assert_eq!(sets, whole, "A11: from the judged root");
    judged.sort();
    let release = "src/refusal_hold/release.rs".to_string();
    assert_eq!(judged, [home, release], "A11: each behind the guard");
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
    let late = "{ storage.abort_action(a); abort_refused(b); }";
    assert!(!asked_first(late, "abort_refused(", "abort_action("));
}
