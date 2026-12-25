//! Rule A10 (#767): the store's raw writer is not named, anywhere. A store
//! holds one wallet, and the wallet library reads that rule inside each
//! write it begins (`write_tx`, and `WriteOne::write_on` for one
//! statement): a write that finds a second wallet writes nothing. A
//! statement run on the store's writer connection directly
//! (`StorageSqlx::writer()`) asks nothing, so it would still land after
//! another program added a wallet to the open store. No code of this
//! workspace names that road: not the shipped code, and not a test, a bench
//! or a fuzz target (unlike the other rules, this one reads them too), so
//! the library can take it out of its public surface.
//!
//! A site is a call of anything named `writer` (a method, `x.writer()`; a
//! path's function, `StorageSqlx::writer(&x)`; bare, after a helper of that
//! name) and a path that ends in it used as a value
//! (`.map(StorageSqlx::writer)`). A write goes through `write_on` or
//! `write_tx`; a read of what is committed through `pool()`; a test that
//! puts a second wallet in a store opens the file with a connection of its
//! own (`tests/shared_store.rs`), which is no store's writer.

mod arch_support;

use arch_support::{calls, Rule};

/// `(file, today's count, why)`. Empty at landing; it stays empty. Kept
/// open over two lines, as `tools/scoreboard` reads an allowlist.
#[rustfmt::skip]
const ALLOWED: &[(&str, usize, &str)] = &[
];

/// The raw writer named on one line of code, its literals blanked: every
/// call of the name, and the name at the end of a path that is not called
/// (a module of that name, `fmt::writer::MakeWriter`, is neither).
fn raw_writers(bare: &str) -> usize {
    let values = bare
        .match_indices("::writer")
        .filter(|(at, name)| {
            let after = &bare[at + name.len()..];
            let whole = !after.starts_with(|c: char| c.is_alphanumeric() || c == '_');
            whole && !after.starts_with('(') && !after.starts_with("::")
        })
        .count();
    calls(bare, "writer(") + values
}

const RULE: Rule = Rule {
    name: "A10: the store's raw writer named",
    homes: &[],
    allowed: ALLOWED,
    sites: |l| raw_writers(l.bare),
};

#[test]
fn no_code_names_the_stores_raw_writer() {
    RULE.check_everywhere();
}

#[test]
fn the_counter_sees_every_spelling_and_no_other_word() {
    for line in [
        r#"sqlx::query("DELETE FROM t").execute(storage.writer()).await?;"#,
        "let pool = ctx.wallet.storage().writer().clone();",
        "let held = StorageSqlx::writer(&store).acquire().await?;",
        "let pools = stores.iter().map(StorageSqlx::writer);",
        "let conn = crate::store::writer(storage).await?;",
        "let conn = writer(&storage).await?;",
        "    .writer()",
    ] {
        assert_eq!(raw_writers(&arch_support::views(line).1), 1, "{line}");
    }
    for line in [
        "tracing_subscriber::fmt().with_writer(std::io::stderr)",
        "fn make_writer(&'a self) -> Self {",
        "use tracing_subscriber::fmt::writer::MakeWriter;",
        "let mut writer = storage.write_tx().await?;",
        "writer.commit().await?;",
        "let w = self.writer;",
        "// storage.writer()",
        r#"let s = "storage.writer()";"#,
    ] {
        assert_eq!(raw_writers(&arch_support::views(line).1), 0, "{line}");
    }
}

/// The scan this rule runs reads what the other rules leave out: a test
/// under `tests/`, a test module of the shipped crate, a bench and a fuzz
/// target, each as code.
#[test]
fn the_scan_reads_the_tests_the_benches_and_the_fuzz_targets() {
    let read: Vec<String> = arch_support::every_source()
        .into_iter()
        .map(|s| s.file)
        .collect();
    for file in [
        "src/store.rs",
        "src/spend_gate/tests.rs",
        "mcp/src/tests.rs",
        "tests/shared_store.rs",
        "tests/arch_raw_writer.rs",
        "benches/common/mod.rs",
        "fuzz/fuzz_targets/beef_reader.rs",
    ] {
        assert!(read.iter().any(|f| f == file), "{file} is not read");
    }
    // A `#[cfg(test)]` item is read too, where the shipped scan blanks it.
    let planted = "#[cfg(test)]\nmod tests {\n    fn f(s: &S) { s.writer(); }\n}\n";
    let (_, bare) = arch_support::lexed(planted);
    let bare: String = bare.into_iter().collect();
    assert_eq!(bare.lines().map(raw_writers).sum::<usize>(), 1);
    assert_eq!(
        arch_support::views(planted)
            .1
            .lines()
            .map(raw_writers)
            .sum::<usize>(),
        0
    );
}
