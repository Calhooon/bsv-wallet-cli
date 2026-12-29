//! Rule A11 (#746): this wallet hands a transaction to a broadcaster in one
//! function, `src/host_post.rs`'s `post`, which writes the post's start and
//! its answer on the wallet library's record. The library ends an action by
//! age where that record says nobody was given the bytes, so a post made
//! anywhere else could be of a payment whose coins then come free while a
//! broadcaster holds it.
//!
//! Two sights of a post: the chain services' post by any of its names, and a
//! send that is no GET in a shipped file that holds an HTTP client.

mod arch_support;

use arch_support::{calls, count, judge, sources, words, Hit, Rule};

/// The chain services' and its providers' names for a post.
const POSTS: &[&str] = &["post_beef", "post_beef_to_a_node", "post_beef_held"];

fn posts(bare: &str) -> usize {
    POSTS.iter().map(|name| words(bare, name)).sum()
}

const RULE: Rule = Rule {
    name: "A11: a post made outside src/host_post.rs",
    homes: &["src/host_post.rs"],
    allowed: &[],
    sites: |l| posts(l.bare),
};

#[test]
fn every_post_is_made_by_the_one_function() {
    RULE.check();
    let home = std::fs::read_to_string(arch_support::root().join("src/host_post.rs")).unwrap();
    let home = arch_support::views(&home).1;
    let at = |step: &str| {
        assert_eq!(count(&home, step), 1, "{step}");
        home.find(step).unwrap()
    };
    let (start, post, report) = (at(".host_post("), at(".post_beef("), at(".report("));
    assert!(
        start < post && post < report,
        "the start, the post, the report"
    );
}

/// `(file, today's count, why)`. Only shrinks.
#[rustfmt::skip]
const SENDS: &[(&str, usize, &str)] = &[
    ("src/chain_feed.rs", 1, "its own function of that name, which asks for a page of the feed"),
    ("mcp/src/main.rs", 5, "the companion's calls of the wallet's own server and of our relay"),
];

/// A request that carries a body, by the client's names for one. A `post` of
/// the file's own (`self.post(..)`) sends by one of these inside it.
fn sends(bare: &str) -> usize {
    let named = ["post(", "put(", "patch(", "request("];
    let named: usize = named.iter().map(|n| calls(bare, n)).sum();
    named + words(bare, "Method") - count(bare, "self.post(")
}

#[test]
fn no_file_with_an_http_client_sends_a_body_past_it() {
    let mut found = Vec::new();
    for source in sources() {
        if words(&source.bare, "reqwest") == 0 {
            continue;
        }
        for (n, line) in source.bare.lines().enumerate() {
            found.extend((0..sends(line)).map(|_| Hit {
                file: source.file.clone(),
                line: n + 1,
                text: line.trim().to_string(),
            }));
        }
    }
    judge("A11: a body sent by an HTTP client", &found, SENDS);
}

#[test]
fn the_counters_see_every_spelling_and_no_other_word() {
    let bare = |line: &str| arch_support::views(line).1;
    for line in [
        "services.post_beef(&beef, &txids).await",
        "WalletServices::post_beef(services, &beef, &txids)",
        "services.post_beef_to_a_node(&beef, &txids).await",
        "let send = Services::post_beef;",
    ] {
        assert_eq!(posts(&bare(line)), 1, "{line}");
    }
    for line in [
        "post_beef_ladder(&opts)",
        "// services.post_beef(&beef, &txids)",
        r#"call_count("post_beef")"#,
    ] {
        assert_eq!(posts(&bare(line)), 0, "{line}");
    }
    for line in [
        "client.post(url).body(raw).send().await",
        "client.request(verb, url)",
        "let verb = reqwest::Method::PUT;",
    ] {
        assert_eq!(sends(&bare(line)), 1, "{line}");
    }
    assert_eq!(sends(&bare("client.get(url).send().await")), 0);
}
