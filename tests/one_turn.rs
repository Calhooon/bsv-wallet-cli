//! One caller at a time (#746): a running `serve` and a `tick` of the same
//! wallet, as two processes, never run the wallet library's tasks at the same
//! moment. The library's own task lock is kept in one process's memory, so
//! what keeps the two apart is `served_tasks::take_turn`'s file.
//!
//! The binary is run as a user runs it, on a throwaway wallet and a header
//! service of this test's own; nothing leaves the machine.

#[path = "support/cli.rs"]
mod cli;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cli::Running;
use tempfile::TempDir;

/// The first header of the chain: its hash is what its fields hash to.
const TIP: &str = r#"{"status":"success","value":{"version":1,"previousHash":"0000000000000000000000000000000000000000000000000000000000000000","merkleRoot":"4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b","time":1231006505,"bits":486604799,"nonce":2083236893,"height":0,"hash":"000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f"}}"#;

/// A header service whose tip is [`TIP`]: its base. With `held`, a request for
/// the tip is told there and never answered.
fn header_service(held: Option<mpsc::Sender<TcpStream>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let body = if line.contains("/findChainTipHeaderHex") {
                if let Some(held) = &held {
                    let _ = held.send(stream);
                    continue;
                }
                TIP
            } else if line.contains("/getChain") {
                r#"{"status":"success","value":"main"}"#
            } else {
                r#"{"status":"success","value":0}"#
            };
            let length = body.len();
            let _ = write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}");
        }
    });
    base
}

/// `bsv-wallet` with `args` in `dir`, on the header service at `headers` and
/// nothing beyond this machine: any other host's request ends at a closed port.
fn wallet(dir: &TempDir, headers: &str, args: &[&str]) -> Command {
    let mut cmd = cli::wallet(dir);
    cmd.env("CHAINTRACKS_URL", headers)
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .args(["--db", "wallet.db"])
        .args(args);
    cmd
}

/// `serve` of the wallet in `dir`, a pass every five seconds, and its log.
fn serve(dir: &TempDir, headers: &str, port: u16) -> (Running, mpsc::Receiver<String>) {
    let mut child = wallet(dir, headers, &["--port", &port.to_string(), "serve"])
        .env("BROADCAST_RECONCILE", "1")
        .env("BROADCAST_RECONCILE_INTERVAL_SECS", "5")
        .env("ALLOWED_ORIGINS", "listed.example")
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = BufReader::new(child.stderr.take().unwrap());
    let (tell, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in stderr.lines().map_while(Result::ok) {
            let _ = tell.send(line);
        }
    });
    (Running(child), lines)
}

/// Wait for a line of `lines` that holds `word`.
fn until(lines: &mpsc::Receiver<String>, word: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut seen = String::new();
    while let Ok(line) = lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if line.contains(word) {
            return;
        }
        seen.push_str(&line);
        seen.push('\n');
    }
    panic!("no {word} within 30 s: {seen}");
}

/// The answer to a payment asked of the wallet at `port`.
fn a_payment(port: u16) -> String {
    let script = format!("76a914{}88ac", "5e".repeat(20));
    let body = format!(
        r#"{{"description":"a payment","outputs":[{{"lockingScript":"{script}","satoshis":1000,"outputDescription":"a payment"}}]}}"#
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let length = body.len();
    write!(stream, "POST /createAction HTTP/1.1\r\nhost: localhost\r\norigin: http://listed.example\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}").unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("answered");
    answer
}

fn said(out: &Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A `tick` is held in the middle of its tasks by a header service that does
/// not answer. Meanwhile `serve`'s pass skips its tasks and says so, a payment
/// asked of it is answered, and a second `tick` and a `tracker-tick` skip and
/// end well. The `tick` killed, the turn is free with it: `serve`'s next pass
/// runs the tasks.
#[test]
fn a_serve_and_a_tick_never_run_the_librarys_tasks_together() {
    let dir = TempDir::new().unwrap();
    cli::init(&dir);
    let (tell, asked) = mpsc::channel();
    let (silent, headers) = (header_service(Some(tell)), header_service(None));

    let quiet = || Stdio::null();
    let mut tick = Running(
        wallet(&dir, &silent, &["tick"])
            .stdout(quiet())
            .stderr(quiet())
            .spawn()
            .unwrap(),
    );
    let _unanswered = asked
        .recv_timeout(Duration::from_secs(30))
        .expect("the tick asks for the tip");

    // Free once it is read: the listener goes with the statement.
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port();
    let (_serve, log) = serve(&dir, &headers, port);
    until(&log, "served_tasks_turn_taken");
    let answer = a_payment(port);
    assert!(answer.contains("INSUFFICIENT_FUNDS"), "{answer}");

    let second = wallet(&dir, &headers, &["--json", "tick"])
        .output()
        .unwrap();
    let second: serde_json::Value = serde_json::from_str(&said(&second)).unwrap();
    let why = second["skipped"].as_str().expect("skipped");
    let pass = wallet(&dir, &headers, &["tracker-tick"]).output().unwrap();
    assert_eq!(said(&pass), format!("skipped: {why}"));

    assert!(tick.0.try_wait().unwrap().is_none(), "held throughout");
    drop(tick);
    until(&log, "New header queued");
}
