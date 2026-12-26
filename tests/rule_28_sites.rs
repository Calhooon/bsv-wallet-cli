//! Rule 28 (bsv-stack-lean, the ruling of 2026-10-09), the part a hermetic
//! run cannot see: no file of `src/` reaches an explorer past the settings.
//! Which files may hold an HTTP client at all is `tests/http_client_holders.rs`.

use std::path::{Path, PathBuf};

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
