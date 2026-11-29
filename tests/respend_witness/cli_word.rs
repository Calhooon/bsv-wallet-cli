//! T1 at the command line: `bsv-wallet respend <txid>` with no `--cancel`
//! is refused by name before the store is opened, so nothing is read from
//! a service, built, posted or written: the store's file is never made.
//! The run is hermetic: no header service (`CHAINTRACKS_URL=off`), the
//! broadcaster, the explorers' bases and every proxy at a closed local
//! port or off, the environment otherwise cleared, the working directory
//! a fresh temporary one (so no `.env` is read).

use std::process::Command;

/// A closed local port: anything sent there fails at once.
const CLOSED: &str = "http://127.0.0.1:9";

#[test]
#[ignore = "red at the base: the command asks no word, opens the store and runs the respend"]
fn respend_with_no_word_is_refused_before_the_store_is_opened() {
    let dir = tempfile::TempDir::new().unwrap();
    let db = dir.path().join("wallet.db");
    let out = Command::new(env!("CARGO_BIN_EXE_bsv-wallet"))
        .current_dir(dir.path())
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
        .arg("--db")
        .arg(&db)
        .arg("respend")
        .arg("ab".repeat(32))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    println!("exit {:?}; stderr: {stderr}", out.status.code());
    assert!(!out.status.success());
    assert!(stderr.contains("--cancel"), "{stderr}");
    assert!(stderr.contains("back to itself"), "{stderr}");
    assert!(!db.exists(), "the store was never opened");
}
