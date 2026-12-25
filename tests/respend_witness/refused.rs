//! `bsv-wallet respend` at the command line is refused by name before the
//! store is opened, with an older version's `--cancel` and without it, on a
//! store that is there and on none: exit 1, the way out named, no byte of
//! the store moved. The run is hermetic: no header service
//! (`CHAINTRACKS_URL=off`), the broadcaster, the explorers' bases and every
//! proxy at a closed local port or off, the environment otherwise cleared,
//! the working directory a fresh temporary one (so no `.env` is read).

use std::path::Path;
use std::process::{Command, Output};

/// A closed local port: anything sent there fails at once.
const CLOSED: &str = "http://127.0.0.1:9";

fn wallet(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bsv-wallet"))
        .current_dir(dir)
        .env_clear()
        .envs([
            ("ROOT_KEY", "11".repeat(32).as_str()),
            ("CHAINTRACKS_URL", "off"),
            ("ARC_URL", CLOSED),
            ("WOC_BASE", CLOSED),
            ("BITAILS_BASE", CLOSED),
            ("BANANABLOCKS_BASE", ""),
            ("ARC_GORILLAPOOL_URL", ""),
            ("HTTPS_PROXY", CLOSED),
            ("HTTP_PROXY", CLOSED),
            ("ALL_PROXY", CLOSED),
        ])
        .args(["--db", "wallet.db"])
        .args(args)
        .output()
        .unwrap()
}

fn assert_refused(dir: &Path, txid: &str) {
    for args in [
        &["respend", txid][..],
        &["respend", txid, "--cancel"],
        &["--json", "respend", txid, "--cancel"],
    ] {
        let out = wallet(dir, args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(stderr.contains("respend refused"), "{args:?}: {stderr}");
        assert!(
            stderr.contains(&format!("bsv-wallet abort-action {txid}")),
            "{args:?}: {stderr}"
        );
    }
}

#[test]
fn respend_is_refused_by_name_and_opens_no_store() {
    let dir = tempfile::TempDir::new().unwrap();
    assert_refused(dir.path(), &"ab".repeat(32));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "nothing is made"
    );
}

#[test]
fn respend_writes_nothing_to_a_store_that_is_there() {
    let dir = tempfile::TempDir::new().unwrap();
    let made = wallet(dir.path(), &["init", "--key", &"11".repeat(32)]);
    assert!(made.status.success(), "{made:?}");
    let files = || {
        let mut files: Vec<(std::ffi::OsString, Vec<u8>)> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|f| f.unwrap())
            .map(|f| (f.file_name(), std::fs::read(f.path()).unwrap()))
            .collect();
        files.sort();
        files
    };
    let before = files();
    assert!(before.iter().any(|(name, _)| name == "wallet.db"));
    assert_refused(dir.path(), &"ab".repeat(32));
    assert!(files() == before, "a file of the store moved");
}
