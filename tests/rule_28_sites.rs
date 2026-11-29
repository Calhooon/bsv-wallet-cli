//! Rule 28 (bsv-stack-lean, the ruling of 2026-10-09): every explorer call
//! is either deleted, because a header, a proof or our own index already
//! answers the question, or it is an irreducible break-glass read that says
//! so at its site.
//!
//! This reads the crate's own source. The CLI holds the explorer request
//! lines below; each must carry, in the lines directly above it, the reason
//! no header, proof or own-index answer exists. A site not listed, or one
//! that loses its reason, fails here.
//!
//! 0.17.0 (#50): the CLI's own WhatsOnChain requests moved into one rung
//! (`src/explorers.rs`, behind its rate gate) with BananaBlocks beside it;
//! `sync`'s address scan left the CLI for the toolbox's ladder
//! (`get_utxo_status`), so `sync.rs`, `receive.rs`, `cleanup_abandoned.rs`
//! and `reconcile_outputs.rs` hold no request and no client.
//!
//! 0.18.2 (#196, toolbox #44): the spend probe's spender route (C7, WhatsOnChain's
//! `/tx/{txid}/{vout}/spent`) left the CLI for the toolbox's
//! `is_utxo_with_spender`, one ladder pass (four explorer requests in toolbox 0.13.1's bound-spender
//! witness); `src/explorers.rs` holds the
//! courier's request line alone (C2).

use std::path::{Path, PathBuf};

/// `(file, the request line, the tag its reason starts with)`.
const SITES: &[(&str, &str, &str)] = &[
    // #74: the two chain indexes read their bases from `ExplorerBases`
    // (`WOC_BASE`, `BITAILS_BASE`), so a hermetic run can point them at
    // its stub; the reason at the site is unchanged.
    (
        "src/broadcast_verify.rs",
        r#"format!("{}/tx/hash/{{txid}}", bases.woc)"#,
        "Break-glass (Rule 28, C1)",
    ),
    (
        "src/broadcast_verify.rs",
        r#"format!("{}/tx/{{txid}}", bases.bitails)"#,
        "Break-glass (Rule 28, C1)",
    ),
    (
        "src/broadcast_verify.rs",
        r#"format!("{}/tx/{{txid}}", normalize_base(base))"#,
        "Break-glass (Rule 28, C1; #50)",
    ),
    (
        "src/explorers.rs",
        r#"self.client.get(format!("{}{}", woc.base, path))"#,
        "Break-glass (Rule 28, C2)",
    ),
    (
        "src/explorers.rs",
        r#"format!("/tx/{txid}/beef")"#,
        "Break-glass (Rule 28, C2)",
    ),
];

/// How far above a request line its reason may start.
const WINDOW: usize = 12;

/// The files that may hold an HTTP client, each with why.
const HTTP_CLIENTS: &[(&str, &str)] = &[
    (
        "src/broadcast_verify.rs",
        "C1, and the broadcasters' own status reads",
    ),
    (
        "src/explorers.rs",
        "C2: the WhatsOnChain rung of the courier ladder (#50; the spender rung left for the toolbox's ladder in 0.18.2)",
    ),
    (
        "src/chain_feed.rs",
        "the header service's chain-event feed (CHAINTRACKS_URL), not an explorer",
    ),
    (
        "src/chain_feed_tests.rs",
        "the feed's own tests: a feed built for one delivery, its client never asked",
    ),
    (
        "src/chain_feed_f4_tests.rs",
        "the feed's tests of lane F4 (#710): a caller's GET /chain-feed to the tenant's own server on a loopback listener, not an explorer",
    ),
    (
        "src/commands/daemon_tenant.rs",
        "our own relay's /pull, not an explorer",
    ),
    (
        "src/server/powers_tests.rs",
        "the switch's router tests (#414 L5b): a page's and the owner's calls to the wallet's own router on a loopback listener, not an explorer",
    ),
    (
        "src/server/window_tests.rs",
        "the brief reconnect's window over the served router (#534): a page's and the owner's calls to the wallet's own router on a loopback listener, not an explorer",
    ),
    (
        "src/server/open_bounds_tests.rs",
        "the open doors' bound over the served router (#541): a page's and the owner's calls to the wallet's own router on a loopback listener, not an explorer",
    ),
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// A file's code above its test module.
fn code_of(path: &Path) -> String {
    let source = std::fs::read_to_string(path).expect("a source file");
    source
        .split("#[cfg(test)]")
        .next()
        .unwrap_or_default()
        .to_string()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a directory") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn relative(path: &Path) -> String {
    path.strip_prefix(root())
        .expect("under the crate")
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn every_explorer_request_line_says_why_at_its_site() {
    for (file, request, tag) in SITES {
        let code = code_of(&root().join(file));
        let lines: Vec<&str> = code.lines().collect();
        let at: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.contains(request))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            at.len(),
            1,
            "{file}: `{request}` appears {} times",
            at.len()
        );
        let from = at[0].saturating_sub(WINDOW);
        assert!(
            lines[from..at[0]].iter().any(|l| l.contains(tag)),
            "{file}:{}: `{request}` has no `{tag}` in the {WINDOW} lines above it",
            at[0] + 1
        );
    }
}

#[test]
fn no_explorer_is_named_outside_the_listed_sites() {
    let mut files = Vec::new();
    rust_files(&root().join("src"), &mut files);
    let listed: Vec<&str> = SITES.iter().map(|(f, _, _)| *f).collect();
    for path in files {
        let file = relative(&path);
        if file == "src/test_support.rs" {
            continue;
        }
        let code = code_of(&path);
        for host in ["api.whatsonchain.com", "api.bitails.io"] {
            assert!(
                !code.contains(host) || listed.contains(&file.as_str()),
                "{file} names the explorer host {host} and is not a listed site"
            );
        }
        let holds_a_client = code.contains("reqwest::Client") || code.contains("use reqwest");
        assert!(
            !holds_a_client || HTTP_CLIENTS.iter().any(|(f, _)| *f == file),
            "{file} holds an HTTP client and is not listed with a reason"
        );
        // A request line of an explorer's shape that the list does not know.
        for (n, line) in code.lines().enumerate() {
            let is_request = line.contains(".get(format!(") || line.contains(".post(format!(");
            if is_request {
                assert!(
                    SITES.iter().any(|(f, r, _)| *f == file && line.contains(r)),
                    "{file}:{}: an unlisted request line: {}",
                    n + 1,
                    line.trim()
                );
            }
        }
    }
}

/// The toolbox's explorer base constants (toolbox 0.13.0,
/// `services::providers::{whatsonchain, bitails, bananablocks}`) and its
/// `WhatsOnChain` and Bitails providers, by the names a CLI file would use.
const EXPLORER_BASES: &[&str] = &[
    "WOC_MAINNET_URL",
    "WOC_TESTNET_URL",
    "BITAILS_MAINNET_URL",
    "BITAILS_TESTNET_URL",
    "BANANABLOCKS_MAINNET_URL",
    "BANANABLOCKS_TESTNET_URL",
    "WhatsOnChain::new",
    "WhatsOnChainConfig",
    "Bitails::new",
    "BitailsConfig",
];

/// The files that may name them, each with why.
const EXPLORER_BASE_HOLDERS: &[(&str, &str)] = &[
    (
        "src/services_env.rs",
        "`ExplorerBases::defaults`, the one place a CLI base falls back to the toolbox's",
    ),
    (
        "src/explorers.rs",
        "the WhatsOnChain rung's rate gate, the toolbox provider's own (`WhatsOnChain::new`)",
    ),
];

/// #74: the hermetic e2e run tolerates walled attempts at `WhatsOnChain` and
/// Bitails because the toolbox's own providers for them take no base
/// (toolbox #98). The tolerance is by host, so it would also hide a new CLI
/// site that reached those hosts by the toolbox's constants or providers
/// rather than through `ExplorerBases`; this bans that. Temporary, as the
/// tolerance is: when toolbox #98 lands, the tolerance goes and this stays.
#[test]
fn no_cli_site_reaches_an_explorer_past_explorer_bases() {
    let mut files = Vec::new();
    rust_files(&root().join("src"), &mut files);
    for path in files {
        let file = relative(&path);
        if EXPLORER_BASE_HOLDERS.iter().any(|(f, _)| *f == file) {
            continue;
        }
        let code = code_of(&path);
        for name in EXPLORER_BASES {
            assert!(
                !code.contains(name),
                "{file} names the toolbox's `{name}`; an explorer base comes from `ExplorerBases` (src/services_env.rs)"
            );
        }
    }
}
