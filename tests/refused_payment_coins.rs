//! `REFUSED_PAYMENT_COINS`, what a refused payment's coins do (the hold
//! default, the owner's word of 2026-11-28), as a user meets it: the row
//! `bsv-wallet config` prints, in the table and under `--json` (T1), and a
//! value that is neither `hold` nor `release` refused at start by name
//! before any command acts (T2). Each run is in a fresh temporary directory
//! with no wallet: no store is opened, nothing is built or posted, and any
//! request a run would make goes to a closed local port.

use std::process::{Command, Output};

use tempfile::TempDir;

/// The variables a run must not take from the shell.
const UNSET: [&str; 5] = [
    "ROOT_KEY",
    "ARC_MODE",
    "ARCADE",
    "ARC_URL",
    "REFUSED_PAYMENT_COINS",
];
/// The variables a run is given: no header service, and any request the
/// run would make goes to a closed local port.
const SET: [(&str, &str); 4] = [
    ("CHAINTRACKS_URL", "off"),
    ("HTTPS_PROXY", "http://127.0.0.1:9"),
    ("HTTP_PROXY", "http://127.0.0.1:9"),
    ("RUST_LOG", "warn"),
];

fn run(dir: &TempDir, setting: Option<&str>, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bsv-wallet"));
    cmd.current_dir(dir.path())
        .envs(SET)
        .args(["--db", "wallet.db"])
        .args(args);
    for name in UNSET {
        cmd.env_remove(name);
    }
    if let Some(value) = setting {
        cmd.env("REFUSED_PAYMENT_COINS", value);
    }
    cmd.output().expect("run the command")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The `REFUSED_PAYMENT_COINS` line of `config`'s table, its words split.
fn table_row(dir: &TempDir, setting: Option<&str>) -> Vec<String> {
    let out = run(dir, setting, &["config"]);
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", text(&out.stderr));
    let line = stdout
        .lines()
        .find(|l| l.starts_with("REFUSED_PAYMENT_COINS "))
        .unwrap_or_else(|| panic!("no REFUSED_PAYMENT_COINS row: {stdout}"));
    line.split("  ")
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The `REFUSED_PAYMENT_COINS` object of `config --json`.
fn json_row(dir: &TempDir, setting: Option<&str>) -> serde_json::Value {
    let out = run(dir, setting, &["--json", "config"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).expect("JSON");
    rows.into_iter()
        .find(|r| r["name"] == "REFUSED_PAYMENT_COINS")
        .expect("a REFUSED_PAYMENT_COINS row")
}

/// T1: unset and blank read the default, `hold`; `RELEASE ` (any case,
/// trimmed) reads `release` from the environment.
#[test]
#[ignore = "red until the setting is read (lane L1a's second commit)"]
fn refused_payment_coins_reads_hold_by_default_and_release_when_set() {
    let dir = TempDir::new().expect("temp dir");
    for unset in [None, Some(""), Some("   ")] {
        let source = if unset.is_none() { "default" } else { "env" };
        assert_eq!(
            table_row(&dir, unset),
            ["REFUSED_PAYMENT_COINS", "hold (default)", source],
            "{unset:?}"
        );
        let row = json_row(&dir, unset);
        assert_eq!(row["value"], "hold (default)", "{unset:?}: {row}");
        assert_eq!(row["source"], source, "{unset:?}: {row}");
    }
    assert_eq!(
        table_row(&dir, Some("RELEASE ")),
        ["REFUSED_PAYMENT_COINS", "release", "env"]
    );
    let row = json_row(&dir, Some("release"));
    assert_eq!(
        (&row["value"], &row["source"]),
        (&"release".into(), &"env".into())
    );
    assert!(
        !dir.path().join("wallet.db").exists(),
        "config opens no store"
    );
}

/// T2: `maybe` is refused at start by name, in the house's refusal form,
/// by every command that reads the setting and by any other: each exits 1
/// with the refusal before it opens a store. `config` prints its table with
/// the row marked and exits 1.
#[test]
#[ignore = "red until the setting is read (lane L1a's second commit)"]
fn refused_payment_coins_refuses_any_other_value_by_name() {
    let refusal = "REFUSED_PAYMENT_COINS is \"maybe\", which is not what a refused payment's \
                   coins do: `hold` (the default) or `release`: set it so, or unset it for the \
                   default";
    let dir = TempDir::new().expect("temp dir");
    let commands: [&[&str]; 6] = [
        &["serve", "--port", "9"],
        &["daemon", "--port", "9"],
        &["cleanup-abandoned"],
        &["reconcile-broadcasts"],
        &["balance"],
        &["identity"],
    ];
    for args in commands {
        let out = run(&dir, Some(" maybe "), args);
        let stderr = text(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains(refusal), "{args:?}: {stderr}");
        assert!(
            !dir.path().join("wallet.db").exists(),
            "{args:?} opened a store"
        );
    }
    let out = run(&dir, Some("maybe"), &["config"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = text(&out.stdout);
    let line = stdout
        .lines()
        .find(|l| l.starts_with("REFUSED_PAYMENT_COINS "))
        .unwrap_or_else(|| panic!("no row: {stdout}"));
    assert!(
        line.contains("maybe") && line.contains("REFUSED: not what a refused payment's coins do"),
        "{line}"
    );
    assert!(text(&out.stderr).contains(refusal), "{}", text(&out.stderr));
}
