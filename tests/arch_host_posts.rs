//! Rule A11 (#746): this wallet hands a transaction to a broadcaster in one
//! function, `src/host_post.rs`'s `post`, which writes the post's start and
//! its answer on the wallet library's record. The library ends an action by
//! age where that record says nobody was given the bytes, so a post made
//! anywhere else could be of a payment whose coins then come free while a
//! broadcaster holds it.
//!
//! Two sights of a post: the chain services' and their providers' post by any
//! of its names, and a send that is no GET, by a client's method in any
//! shipped file and by any spelling in a file that names `reqwest`.
//!
//! Read as text, line by line, so these pass unseen: a post under a name not
//! listed here, a `broadcast` passed as a value and never called, a socket
//! written by hand, a program started to do it, and in a file that never
//! names `reqwest` a built request handed to `execute(`.

mod arch_support;

use arch_support::{calls, count, judge, sources, words, Hit, Rule};

/// The chain services' and its providers' names for a post.
const POSTS: &[&str] = &[
    "post_beef",
    "post_beef_to_a_node",
    "post_beef_held",
    "post_beef_seen",
    "post_raw_tx",
    "post_raws",
];

/// `broadcast` is a field's name and a variable's too, so only its call counts.
fn posts(bare: &str) -> usize {
    let named: usize = POSTS.iter().map(|name| words(bare, name)).sum();
    named + calls(&plain(bare), "broadcast(")
}

/// `bare` with each turbofish of a call taken out: `post::<_>(` is `post(`.
fn plain(bare: &str) -> String {
    let mut out = String::new();
    let mut rest = bare;
    while let Some(at) = rest.find("::<") {
        let (before, fish) = rest.split_at(at);
        out.push_str(before);
        let mut depth = 0;
        let end = fish.char_indices().find_map(|(i, c)| {
            depth += i32::from(c == '<') - i32::from(c == '>');
            (c == '>' && depth == 0).then_some(i + 1)
        });
        let end = end.unwrap_or(fish.len());
        if !fish[end..].starts_with('(') {
            out.push_str(&fish[..end]);
        }
        rest = &fish[end..];
    }
    out + rest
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

/// A client's names for a request that carries a body.
const VERBS: &[&str] = &["post(", "put(", "patch(", "request("];

/// Such a request in a file that names `reqwest`. A `post` of the file's own
/// (`self.post(..)`) sends by one of these inside it.
fn sends(bare: &str) -> usize {
    let bare = plain(bare);
    let named: usize = VERBS.iter().map(|n| calls(&bare, n)).sum();
    named + words(&bare, "Method") - count(&bare, "self.post(")
}

/// Such a request in any other file: by a method (`client.post(`), by its
/// type's path (`Client::post(`, `Request::post(`), or by `hyper`'s
/// `send_request`. The server's own routes, `get(read).post(write)`, are none.
fn sends_unnamed(bare: &str) -> usize {
    let bare = plain(bare);
    let by = |path: &str| -> usize {
        let named = VERBS
            .iter()
            .map(|verb| count(&bare, &format!("{path}{verb}")));
        named.sum()
    };
    let routes = if calls(&bare, "get(") > count(&bare, ".get(") {
        count(&bare, ").post(")
    } else {
        0
    };
    by(".") + by("Client::") + by("Request::") + words(&bare, "send_request")
        - count(&bare, "self.post(")
        - routes
}

#[test]
fn no_file_sends_a_body_past_it() {
    let mut found = Vec::new();
    for source in sources() {
        let sends = if words(&source.bare, "reqwest") == 0 {
            sends_unnamed
        } else {
            sends
        };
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
        "arcade.post_beef_seen(&beef, &txids, seen).await",
        "arc.post_raw_tx(&raw, None).await",
        "bitails.post_raws(&raws).await",
        "bitails.broadcast(&raw).await",
        "Bitails::broadcast(&bitails, &raw).await",
        "services.post_beef::<Vec<_>>(&beef)",
        "bitails.broadcast::<Vec<_>>(&raw)",
    ] {
        assert_eq!(posts(&bare(line)), 1, "{line}");
    }
    for line in [
        "post_beef_ladder(&opts)",
        "// services.post_beef(&beef, &txids)",
        r#"call_count("post_beef")"#,
        "let broadcast = post_word_of(&words);",
        "retire_rejected_broadcast(storage, services, txid).await;",
    ] {
        assert_eq!(posts(&bare(line)), 0, "{line}");
    }
    for line in [
        "client.post(url).body(raw).send().await",
        "client.request(verb, url)",
        "let verb = reqwest::Method::PUT;",
        "client.post::<Url>(url).send().await",
        "post::<Vec<_>>(url)",
    ] {
        assert_eq!(sends(&bare(line)), 1, "{line}");
    }
    assert_eq!(sends(&bare("client.get(url).send().await")), 0);
    for line in [
        "self.client.post(url).body(raw).send().await",
        ".post(url)",
        "client.post::<Url>(url).body(raw)",
        "client().post(url)",
        "client.request(built).await",
        "sender.send_request(built).await",
        "Client::post(&client, url)",
        "hyper::Request::post(uri).body(raw)",
    ] {
        assert_eq!(sends_unnamed(&bare(line)), 1, "{line}");
    }
    for line in [
        ".route(path, post(handlers::encrypt))",
        "get(handlers::get_height).post(handlers::get_height),",
        "if request.method() == Method::POST {",
        "self.post(row, state).await?;",
        "host_post::post(storage, services, &beef, &txid).await",
        "client.get(url).send().await",
    ] {
        assert_eq!(sends_unnamed(&bare(line)), 0, "{line}");
    }
}
