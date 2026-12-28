//! What the pinned wallet library can do to a payment, a coin or a request, read
//! from its own source: rule A12's list of its enders is held to this one
//! (`tests/arch_end_sites.rs`), so no name of it is kept by hand alone.
//!
//! A public function of the library (or a method of a public trait of its, or one
//! of its monitor's tasks) is here when it comes, by the names that its body
//! calls, to a statement of SQL that writes, replaces or deletes a row of
//! [`WRITTEN`]. By name alone two functions of one name are one, so what is not
//! here comes to no such statement; what is here may come to none.

use super::{root, rust_files, test_files, views, Source};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The library's package.
const PACKAGE: &str = "bsv-wallet-toolbox-rs";

/// The tables whose rows say what a payment, a coin or a request is.
const WRITTEN: [&str; 3] = ["transactions", "outputs", "proven_tx_reqs"];

/// The library's parts that hold no store: its services and the client of a
/// remote store name their functions as the store does, and write no row here.
const NO_STORE: [&str; 3] = ["services/", "storage/client/", "benchmark_support.rs"];

/// Names that so many types give to one of their functions that a call of one says
/// nothing: a value's making, and a task's `run`, which stands here as the task.
/// None of theirs writes by itself.
const OF_MANY: [&str; 2] = ["new", "run"];

/// The source of the library at the very commit that `Cargo.lock` names, as cargo
/// checked it out to build this test.
pub fn source() -> PathBuf {
    let lock = std::fs::read_to_string(root().join("Cargo.lock")).expect("Cargo.lock");
    let named = format!("name = \"{PACKAGE}\"\n");
    let package = lock.split(&named).nth(1).expect("the library in the lock");
    let package = package.split("[[package]]").next().unwrap();
    let field = |name: &str| {
        let from = package.split(&format!("{name} = \"")).nth(1);
        let value = from.and_then(|v| v.split('"').next());
        value.unwrap_or_default().to_string()
    };
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").expect("CARGO_HOME or HOME")).join(".cargo")
    });
    let children = |dir: PathBuf| -> Vec<PathBuf> {
        let read = std::fs::read_dir(dir).into_iter().flatten().flatten();
        read.map(|one| one.path()).collect()
    };
    let name = |path: &PathBuf| path.file_name().unwrap().to_string_lossy().to_string();
    let found = match field("source").split_once('#') {
        Some((_, commit)) => children(home.join("git/checkouts"))
            .into_iter()
            .filter(|dir| name(dir).starts_with(PACKAGE))
            .flat_map(children)
            .find(|dir| commit.starts_with(&name(dir)) && dir.join("src").is_dir()),
        None => children(home.join("registry/src"))
            .into_iter()
            .map(|index| index.join(format!("{PACKAGE}-{}", field("version"))))
            .find(|dir| dir.join("src").is_dir()),
    };
    found.expect("the library's source in cargo's home: `cargo fetch --locked` puts it there")
}

/// The library's shipped files, each in its two views.
fn files() -> Vec<Source> {
    let home = source().join("src");
    let paths = rust_files(&home);
    let tests = test_files(&paths);
    // A `#[cfg(all(test, ..))]` module is test code too; its file says so.
    let named = |path: &PathBuf| path.to_string_lossy().ends_with("_tests.rs");
    let shipped = paths
        .into_iter()
        .filter(|path| !tests.contains(path) && !named(path));
    let named = shipped.map(|path| {
        let file = path.strip_prefix(&home).unwrap().to_string_lossy();
        (file.replace('\\', "/"), path)
    });
    named
        .filter(|(file, _)| !NO_STORE.iter().any(|at| file.starts_with(at)))
        .map(|(file, path)| {
            let text = std::fs::read_to_string(path).expect("a source file");
            let (code, bare) = views(&text);
            Source { file, code, bare }
        })
        .collect()
}

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Each word of `text` with the byte it starts at.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    text.split(|c| !ident(c)).filter_map(move |word| {
        let from = at;
        at = from + word.len();
        at += text[at..].chars().next().map_or(0, char::len_utf8);
        (!word.is_empty()).then_some((from, word))
    })
}

/// Whether the string literals of `code` hold a statement that writes, replaces or
/// deletes a row of [`WRITTEN`], or of a table named at run time.
fn writes(code: &str) -> bool {
    let words: Vec<String> = code
        .split(|c: char| c.is_whitespace() || "\\\"`;(),".contains(c))
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let row = |word: Option<&String>| {
        word.is_some_and(|word| {
            let word = word.strip_prefix("main.").unwrap_or(word);
            WRITTEN.contains(&word) || word.starts_with('{') && word.len() > 1
        })
    };
    (0..words.len()).any(|at| match words[at].as_str() {
        "update" if words.get(at + 1).is_some_and(|next| next == "or") => row(words.get(at + 3)),
        "update" => row(words.get(at + 1)),
        "replace" => words.get(at + 1).is_some_and(|next| next == "into") && row(words.get(at + 2)),
        "delete" => words.get(at + 1).is_some_and(|next| next == "from") && row(words.get(at + 2)),
        _ => false,
    })
}

/// The byte past the brace that closes the one at `open`.
fn closed(bare: &str, open: usize) -> usize {
    let mut depth = 0;
    for (at, c) in bare[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return open + at + 1;
        }
    }
    bare.len()
}

/// One function, constant or static of the library.
struct Item {
    name: String,
    public: bool,
    writes: bool,
    /// What its body names: each call, and each constant.
    names: BTreeSet<String>,
}

/// Every function, constant and static of `file`; a function of a trait, or of a
/// type's own making of one, is as public as the trait.
fn items(file: &Source) -> Vec<Item> {
    let bare = &file.bare;
    // The two views are of one length in characters; the bytes are not.
    let code: Vec<char> = file.code.chars().collect();
    let made: Vec<(usize, &str)> = words(bare).collect();
    let mut traits: Vec<(usize, usize)> = Vec::new();
    let mut out = Vec::new();
    for (n, (at, word)) in made.iter().enumerate() {
        let head = &bare[*at..];
        let open = head
            .find(['{', ';'])
            .filter(|open| head[*open..].starts_with('{'));
        match *word {
            "trait" | "impl" => {
                let line = bare[..*at].rsplit('\n').next().unwrap_or_default();
                let starts = line.split_whitespace().all(|w| w == "pub" || w == "unsafe");
                let of =
                    open.is_some_and(|open| *word == "trait" || head[..open].contains(" for "));
                if let (true, true, Some(open)) = (starts, of, open) {
                    traits.push((*at, closed(bare, at + open)));
                }
            }
            "fn" | "const" | "static" if !bare[..*at].ends_with('\'') => {
                let Some((_, name)) = made.get(n + 1).filter(|(_, next)| *next != "fn") else {
                    continue;
                };
                let end = match (*word, open) {
                    ("fn", Some(open)) => closed(bare, at + open),
                    ("fn", None) => at + head.find(';').unwrap_or(head.len()),
                    _ => at + head.find(";\n").unwrap_or(head.len()),
                };
                let body = &bare[*at..end];
                let from = bare[..*at].chars().count();
                let text: String = code[from..from + body.chars().count()].iter().collect();
                let line = bare[..*at].rsplit('\n').next().unwrap_or_default();
                let public = line.trim_start().starts_with("pub ")
                    || traits.iter().any(|(from, to)| (*from..*to).contains(at));
                let names = words(body).filter(|(at, word)| {
                    let after = body[at + word.len()..].trim_start();
                    let called = after.starts_with('(') || after.starts_with("::<");
                    let path = body[..*at].ends_with("::") && !after.starts_with("::");
                    called || path || word.chars().all(|c| !c.is_lowercase())
                });
                out.push(Item {
                    name: name.to_string(),
                    public: public && *word == "fn",
                    writes: writes(&text),
                    names: names.map(|(_, word)| word.to_string()).collect(),
                });
            }
            _ => {}
        }
    }
    out
}

/// Every public function, trait's method and task of the library that comes to
/// such a statement, by name, each with the first file that has it.
pub fn enders() -> BTreeMap<String, String> {
    let files = files();
    let mut all: Vec<(String, Item)> = Vec::new();
    for file in &files {
        all.extend(items(file).into_iter().map(|one| (file.file.clone(), one)));
    }
    let own = |one: &&(String, Item)| one.1.writes && OF_MANY.contains(&&*one.1.name);
    assert!(all.iter().find(own).is_none(), "a `new` or a `run` writes");
    let mut reach: BTreeSet<String> = BTreeSet::new();
    loop {
        let more: Vec<String> = all
            .iter()
            .filter(|(_, one)| !reach.contains(&one.name) && !OF_MANY.contains(&&*one.name))
            .filter(|(_, one)| one.writes || one.names.iter().any(|name| reach.contains(name)))
            .map(|(_, one)| one.name.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        reach.extend(more);
    }
    let mut out = BTreeMap::new();
    for (file, one) in &all {
        if one.public && reach.contains(&one.name) {
            out.entry(one.name.clone()).or_insert_with(|| file.clone());
        }
    }
    for file in files.iter().filter(|one| one.file.starts_with("monitor/")) {
        let words: Vec<_> = words(&file.bare).map(|(_, word)| word).collect();
        for pair in words.windows(2) {
            if pair[0] == "struct" && pair[1].ends_with("Task") {
                out.insert(pair[1].to_string(), file.file.clone());
            }
        }
    }
    out
}
