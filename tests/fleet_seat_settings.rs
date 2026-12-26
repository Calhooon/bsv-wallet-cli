//! What a fleet says of a seat's `.env`: the seat's own key is taken, and a
//! line for a setting the fleet takes from its process alone is named at
//! start, by its key and never its value. The binary is run as a user runs
//! it, on throwaway wallets made by `init` and free local ports, with no
//! header service, the served loop off and any request a run would make
//! going to a closed local port.

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const CLOSED: &str = "http://127.0.0.1:9";

fn wallet(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bsv-wallet"));
    cmd.current_dir(dir)
        .env_clear()
        .env("CHAINTRACKS_URL", "off")
        .env("BROADCAST_RECONCILE", "0")
        .env("HTTPS_PROXY", CLOSED)
        .env("HTTP_PROXY", CLOSED);
    cmd
}

/// The seat `name` under `dir`: a wallet, its file ending with `lines`.
fn seat(dir: &Path, name: &str, lines: &str) {
    let seat = dir.join(name);
    std::fs::create_dir(&seat).expect("dir");
    let out = wallet(&seat)
        .args(["--db", "wallet.db", "init"])
        .output()
        .expect("run init");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let file = seat.join(".env");
    let text = std::fs::read_to_string(&file).expect("read") + lines;
    std::fs::write(file, text).expect("write");
}

/// The child is killed by its own pid when the guard drops, pass or fail.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What the fleet of these seats says on stderr until it serves.
fn said_until_serving(dir: &Path, seats: &[&str]) -> Vec<String> {
    let mut cmd = wallet(dir);
    // The process's own word, which a seat's equal line may repeat.
    cmd.env("BIND_ADDR", "127.0.0.1").arg("serve-fleet");
    // Held together, so that no two are the same.
    let probes: Vec<TcpListener> = seats
        .iter()
        .map(|_| TcpListener::bind("127.0.0.1:0").expect("probe"))
        .collect();
    for (seat, probe) in seats.iter().zip(&probes) {
        let port = probe.local_addr().expect("addr").port();
        cmd.arg("--wallet").arg(format!("{seat}:{port}"));
    }
    drop(probes);
    let child = cmd
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn");
    let mut running = Running(child);
    let stderr = running.0.stderr.take().expect("stderr");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut said = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Ok(line) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let serving = line.contains("wallet(s) serving");
        said.push(line);
        if serving {
            return said;
        }
    }
    panic!("the fleet did not serve: {said:#?}");
}

#[test]
fn a_seats_line_the_fleet_does_not_take_is_named_and_the_fleet_starts() {
    let dir = tempfile::tempdir().expect("temp dir");
    seat(
        dir.path(),
        "asks",
        "SPEND_DEPTH=6\nWOC_API_KEY=Zq7Xv\nBIND_ADDR=127.0.0.1\nANOTHERS=x\nSPEND_DEPTH=6\n",
    );
    seat(dir.path(), "plain", "BIND_ADDR=127.0.0.1\nANOTHERS=x\n");
    let said = said_until_serving(dir.path(), &["asks", "plain"]);
    let named: Vec<&String> = said.iter().filter(|l| l.contains("not taken")).collect();
    assert_eq!(named.len(), 1, "one line, of the one seat: {said:#?}");
    let line = named[0];
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains("fleet_seat_setting_not_taken"), "{line}");
    let words = "asks/.env: SPEND_DEPTH, WOC_API_KEY not taken: a fleet takes these settings \
                 from its process's environment alone, one value for every seat";
    assert!(line.contains(words), "{line}");
    let after_time = line.split_once("WARN").expect("the level").1;
    assert!(!after_time.contains('6'), "{line}");
    assert!(!said.concat().contains("Zq7Xv"), "{said:#?}");
}
