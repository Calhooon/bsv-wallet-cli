//! A `CALLBACK_TOKEN` no relay would register, as a user meets it: the
//! command runs as before, and one line at warn on stderr, under the
//! default log filter, names the variable and never its value, when the
//! wallet has a relay. `config` is the command run: it opens no store and
//! asks nothing of the network.

use std::process::Command;

/// What `bsv-wallet config` says on stderr under `token` with `RELAY_URL`
/// set to `relay`, its exit checked.
fn said(token: &str, relay: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_bsv-wallet"))
        .current_dir(dir.path())
        .arg("config")
        .env_clear()
        .env("CHAINTRACKS_URL", "off")
        .env("CALLBACK_TOKEN", token)
        .env("RELAY_URL", relay)
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{stderr}");
    assert!(!String::from_utf8(out.stdout).unwrap().contains(token));
    stderr
}

const RELAY: &str = "http://127.0.0.1:3390";

#[test]
fn a_short_callback_token_is_one_line_at_warn_and_the_command_runs() {
    let stderr = said("short-token-015", RELAY);
    let lines: Vec<_> = stderr
        .lines()
        .filter(|line| line.contains("CALLBACK_TOKEN"))
        .collect();
    assert_eq!(lines.len(), 1, "{stderr}");
    assert!(lines[0].contains("WARN"), "{stderr}");
    assert!(!stderr.contains("short-token-015"), "{stderr}");

    for (token, relay) in [
        ("a-token-of-32-characters-exactly", RELAY),
        ("short-token-015", ""),
    ] {
        let stderr = said(token, relay);
        assert!(!stderr.contains("CALLBACK_TOKEN"), "{stderr}");
    }
}
