//! The `.env` file as a person meets it: which lines the loader
//! reads, and what the settings are. Each run is in a fresh
//! temporary directory with no wallet: no store is opened, nothing is built
//! or posted, and any request a run would make goes to a closed local port.

use std::process::{Command, Output};

use tempfile::TempDir;

/// Where any request a run would make goes: a closed local port.
const CLOSED: &str = "http://127.0.0.1:9";

/// A value no output may hold a part of.
const VALUE: &str = "Zq7Xv";

/// The kinds of line the loader (dotenvy 0.15.7) does not read, by name.
fn unreadable() -> Vec<(&'static str, String)> {
    vec![
        (
            "a space in an unquoted value",
            format!("NOTE={VALUE} {VALUE}"),
        ),
        ("an unterminated single quote", format!("NOTE='{VALUE}")),
        ("an unterminated double quote", format!("NOTE=\"{VALUE}")),
        (
            "an apostrophe in an unquoted value",
            format!("NOTE={VALUE}'s"),
        ),
        ("a hyphen in the name", format!("MY-NOTE={VALUE}")),
        ("a digit first in the name", format!("1NOTE={VALUE}")),
        ("JSON unquoted", format!("NOTE={{\"a\": \"{VALUE}\"}}")),
        ("a line with only =", "=".to_string()),
        ("a name with no =", VALUE.to_string()),
        ("an escape it does not know", format!("NOTE=\"{VALUE}\\d\"")),
        ("an unfinished ${", format!("NOTE=${{{VALUE}")),
        (
            "words after a closing quote",
            format!("NOTE=\"{VALUE}\" {VALUE}"),
        ),
    ]
}

/// `bsv-wallet --json config` in `dir`, with only this test's settings in
/// its environment.
fn config(dir: &TempDir) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bsv-wallet"))
        .current_dir(dir.path())
        .env_clear()
        .env("CHAINTRACKS_URL", "off")
        .env("HTTPS_PROXY", CLOSED)
        .env("HTTP_PROXY", CLOSED)
        .args(["--json", "config"])
        .output()
        .expect("run the command")
}

/// The value of the row `name` of `config --json`.
fn value(out: &Output, name: &str) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).expect("JSON");
    let row = rows.into_iter().find(|r| r["name"] == name);
    row.expect("the row")["value"].clone()
}

/// What the settings of a file holding each kind of line are.
#[test]
fn a_file_with_a_line_the_loader_does_not_read() {
    let dir = TempDir::new().expect("temp dir");
    for (kind, line) in unreadable() {
        let text = format!("MIN_UTXOS=7\n{line}\nMIN_UTXOS=8\n");
        std::fs::write(dir.path().join(".env"), text).expect("write");
        let out = config(&dir);
        assert_eq!(out.status.code(), Some(0), "{kind}");
        assert_eq!(value(&out, "MIN_UTXOS"), "7", "{kind}");
    }
}

/// The lines that look odd and are read.
#[test]
fn a_file_the_loader_reads_whole_gives_every_setting() {
    let dir = TempDir::new().expect("temp dir");
    for (kind, text) in [
        ("plain", format!("MIN_UTXOS=7\nAUTH_TOKEN={VALUE}\n")),
        (
            "a byte-order mark",
            format!("\u{feff}MIN_UTXOS=7\nAUTH_TOKEN={VALUE}\n"),
        ),
        (
            "CRLF endings",
            format!("MIN_UTXOS=7\r\nAUTH_TOKEN={VALUE}\r\n"),
        ),
        (
            "a trailing comment",
            format!("MIN_UTXOS=7 # it's \"seven\nAUTH_TOKEN={VALUE}\n"),
        ),
        (
            "blank lines, comments, export",
            format!("\n  \n# it's\nexport MIN_UTXOS = 7\nAUTH_TOKEN={VALUE}"),
        ),
        (
            "quoted spaces",
            format!("A='b c'\nB=\"d e\"\nC=f\\ g\nMIN_UTXOS=7\nAUTH_TOKEN={VALUE}\n"),
        ),
        (
            "a value over two lines",
            format!("A='b\nc'\nMIN_UTXOS=7\nAUTH_TOKEN={VALUE}\n"),
        ),
    ] {
        std::fs::write(dir.path().join(".env"), text).expect("write");
        let out = config(&dir);
        assert_eq!(out.status.code(), Some(0), "{kind}");
        assert_eq!(value(&out, "MIN_UTXOS"), "7", "{kind}");
        assert_eq!(value(&out, "AUTH_TOKEN"), "<set>", "{kind}");
    }
}
