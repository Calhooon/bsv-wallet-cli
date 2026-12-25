//! Rule A9: the shipped code never turns on the tracker's doors
//! (`Params::doors`, bsv-tracker 0.9.0). With them on, an ended transaction
//! can come back, and the host then owes what the crate's changelog lists
//! (its Hosts items 20 and 24): the coins locked again in the same write, the
//! change withheld, the order of an end and a take kept on the stored row.
//! This wallet does none of it yet, so the switch is not named at all; its
//! tests alone set it. The lane that builds those duties takes this rule out.

mod arch_support;

use arch_support::{count, words, Rule};

/// Empty, and it stays so. Written open, as `tools/scoreboard` reads it.
#[rustfmt::skip]
const ALLOWED: &[(&str, usize, &str)] = &[
];

/// The switch's two spellings on one line of code: the crate's builder, and
/// the field (`Params` is `#[non_exhaustive]`, so no literal sets it here).
fn switches(bare: &str) -> usize {
    words(bare, "with_doors") + count(bare, ".doors")
}

const RULE: Rule = Rule {
    name: "A9: the tracker's doors named in the shipped code",
    homes: &[],
    allowed: ALLOWED,
    sites: |l| switches(l.bare),
};

#[test]
fn the_shipped_code_never_turns_on_the_trackers_doors() {
    RULE.check();
}

#[test]
fn the_counter_sees_both_spellings_and_no_other_door() {
    for line in [
        "Params::new(age, depth).with_doors(true)",
        "params.doors = true;",
        "let on = Params::with_doors;",
    ] {
        assert_eq!(switches(&arch_support::views(line).1), 1, "{line}");
    }
    for line in [
        "let doors = Router::new();",
        ".fallback_service(doors)",
        "// params.doors = true",
        r#"let s = "with_doors(true)";"#,
    ] {
        assert_eq!(switches(&arch_support::views(line).1), 0, "{line}");
    }
}
