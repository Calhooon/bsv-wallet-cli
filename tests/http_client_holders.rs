//! Which shipped files hold an HTTP client (#751). `sync` once had a spend
//! probe of its own that read any failure as "not spent" and gave up a coin
//! on any 200, mined or not; the hermetic run would not object to another,
//! since its wall tolerates `WhatsOnChain` and Bitails by host. So the files
//! that hold a client are named here, by file and with no count: a new one is
//! a line of this list, for its review to read.
//!
//! A holder is a shipped file of `src/` that names `reqwest` at all, by path
//! or by a `use`. Test code is not read, nor the MCP companion, which holds
//! the one client of the wallet's own server and no coin.

mod arch_support;

use arch_support::{hits, judge_files, words};

/// `(file, what its client asks)`, as the tree does today.
const HOLDERS: &[(&str, &str)] = &[
    (
        "src/broadcast_verify.rs",
        "whether a payment is on chain: the chain indexes, and the broadcasters' own status",
    ),
    (
        "src/chain_feed.rs",
        "the header service's chain-event feed (CHAINTRACKS_URL)",
    ),
    (
        "src/commands/daemon_tenant.rs",
        "our own relay's /pull and /ack, the callbacks of a tenant",
    ),
    (
        "src/explorers.rs",
        "the couriers' first rung: a transaction's BEEF from WhatsOnChain",
    ),
];

#[test]
fn an_http_client_is_held_only_by_the_listed_files() {
    let found = hits(|l| {
        if l.source.file.starts_with("src/") {
            words(l.bare, "reqwest")
        } else {
            0
        }
    });
    judge_files(
        "a file that holds an HTTP client is on HOLDERS",
        &found,
        HOLDERS,
    );
}
