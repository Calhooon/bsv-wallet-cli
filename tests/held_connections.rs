//! One thousand connections held open against the wallet as a user runs it
//! (#753), a third silent, a third sending a head a byte at a time, a third
//! idle after an answer, each opened again soon after it is closed. All the
//! while a program and a listed page are answered on new connections within
//! a second, by doors that read the store, write it and call the header
//! service. Played under an open-file limit its operator raised, under a
//! launcher's 256, where they come in turn, never more at once than the
//! wallet's stated limit ([`Limit::at_once`]), and against another tenant of
//! one `serve-fleet`: each scene reads, in the process's own start line, the
//! places it took. One scene at a time ([`ONE_AT_A_TIME`]).
//!
//! Loopback only: the header service is this file's, the wallets are
//! throwaway, and no loop of theirs runs.
#![cfg(unix)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[path = "support/cli.rs"]
mod cli;
use cli::Running;

const HELD: usize = 1_000;
/// The most of them that have come and may not be let in yet: half of the
/// 128 a Mac's system queues for a port. A caller that finds that queue full
/// is not heard, and its system tries again a second later or more.
const COMING: usize = 64;
/// What one of them asks, but for the end of its head.
const HEAD: &str = "GET /getVersion HTTP/1.1\r\nhost: localhost\r\norigin: http://page.example\r\n";
const HEIGHT: &str = "812345";
/// What the kept connection's calls are numbered from: the same doors in
/// turn, and no serial number of the new connections'.
const KEPT: usize = 3 << 12;
/// The certifier a stored certificate names: any key.
const CERTIFIER: &str = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
/// The server's deadline for a first head, and how late a busy host may see
/// it.
const FIRST_HEAD: Duration = Duration::from_secs(15);
const LATE: Duration = Duration::from_secs(4);

/// Room for this side's own ends of the connections.
fn files_for_the_callers() {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
    let was = getrlimit(Resource::Nofile);
    let most = was.maximum.map_or(8_192, |hard| hard.min(8_192));
    if was.current.is_some_and(|now| now < most) {
        let current = Some(most);
        setrlimit(Resource::Nofile, Rlimit { current, ..was }).expect("this test's own limit");
    }
}

/// A header service whose every answer is its tip.
async fn headers() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = stream.read(&mut [0; 4_096]).await;
                let zero = "0".repeat(64);
                let body = format!(
                    r#"{{"status":"success","value":{{"height":{HEIGHT},"hash":"{zero}","version":1,"previousHash":"{zero}","merkleRoot":"{zero}","time":1,"bits":1,"nonce":1}}}}"#
                );
                let answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
            });
        }
    });
    addr
}

async fn free_port() -> u16 {
    let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
    probe.local_addr().unwrap().port()
}

/// The scenes run one at a time: three thousand connections at once are
/// more than a small runner serves within the scenes' own second.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The open-file limit a wallet is started under.
#[derive(Clone, Copy)]
enum Limit {
    /// Raised by the operator: every connection has its place.
    Raised,
    /// A launcher's: 256, which the process may raise and does not.
    Launchers,
}

impl Limit {
    /// The soft limit alone, in words every `sh` takes alike: with no `-S`
    /// one shell sets both limits.
    fn set(self) -> &'static str {
        match self {
            Limit::Raised => "ulimit -S -n 2048",
            Limit::Launchers => "ulimit -S -n 256",
        }
    }

    /// The connections the process then holds open at the most.
    fn places(self) -> usize {
        match self {
            Limit::Raised => bsv_wallet_cli::server::connections::MOST_OPEN,
            Limit::Launchers => 128,
        }
    }

    /// The held connections open at once at the most, inside what the wallet
    /// answers a caller beside within a second: all of them, or under a
    /// launcher's limit its places and [`COMING`] more, where about 250 is
    /// the most, the caller's own counted.
    fn at_once(self) -> usize {
        match self {
            Limit::Raised => HELD,
            Limit::Launchers => self.places() + COMING,
        }
    }
}

/// The places the process said, in its start line, that it took.
fn places_taken(dir: &TempDir) -> usize {
    let log = std::fs::read_to_string(dir.path().join("serve.log")).unwrap();
    let line = log.lines().find(|l| l.contains("connections held open"));
    let line = line.unwrap_or_else(|| panic!("no start line names the places:\n{log}"));
    // The line's colours, where it has them, are not its words.
    let mut plain = String::new();
    let mut colour = false;
    for c in line.chars() {
        match (colour, c) {
            (false, '\u{1b}') => colour = true,
            (false, c) => plain.push(c),
            (true, 'm') => colour = false,
            (true, _) => {}
        }
    }
    let said = plain.split("connections=").nth(1).unwrap_or_default();
    let digits: String = said.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or_else(|_| panic!("{plain}"))
}

/// `bsv-wallet` with `args` under `limit`, its wallets listening on
/// `ports`, its log in `serve.log`: it took the places that limit leaves.
async fn started(dir: &TempDir, limit: Limit, args: &[String], ports: &[u16]) -> Running {
    let as_run = cli::wallet(dir);
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let mut command = std::process::Command::new("sh");
    command
        .current_dir(dir.path())
        .args(["-c", &format!("{} && exec \"$0\" \"$@\"", limit.set())])
        .arg(as_run.get_program())
        .args(args)
        .stdout(log.try_clone().unwrap())
        .stderr(log);
    for (name, value) in as_run.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    command
        .env("CHAINTRACKS_URL", format!("http://{}", headers().await))
        .env("ALLOWED_ORIGINS", "listed.example")
        // The start line that names the places is said at info.
        .env("RUST_LOG", "warn,bsv_wallet::server::connections=info");
    let mut running = Running(command.spawn().unwrap());
    let by = Instant::now() + Duration::from_secs(60);
    for port in ports {
        while TcpStream::connect(("127.0.0.1", *port)).await.is_err() {
            assert!(running.0.try_wait().unwrap().is_none(), "it ended");
            assert!(Instant::now() < by, "nothing listens on {port}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    assert_eq!(places_taken(dir), limit.places(), "the places it took");
    running
}

/// What the held connections met.
#[derive(Default)]
struct Met {
    open: AtomicUsize,
    /// How many were opened, those opened again too.
    opened: AtomicUsize,
    /// How long those that never finished a head were let be.
    lives: Mutex<Vec<Duration>>,
}

/// How the held connections come: so many open at once, and [`COMING`] at
/// the most of them not known to be let in.
struct Coming {
    open: Semaphore,
    turns: Semaphore,
    came: AtomicUsize,
}

impl Coming {
    fn new(at_once: usize) -> Self {
        Self {
            open: Semaphore::new(at_once),
            turns: Semaphore::new(COMING),
            came: AtomicUsize::new(0),
        }
    }

    /// Give the turns of those that came to the next, over and over, once
    /// they are let in. A port's callers are let in in the order they came:
    /// one that comes after them and is answered, or closed, says they were.
    async fn let_in(&self, port: u16) {
        loop {
            let came = self.came.load(Ordering::SeqCst);
            if came > 0 {
                if let Ok(mut last) = TcpStream::connect(("127.0.0.1", port)).await {
                    last.set_zero_linger().unwrap();
                    let _ = ask(&mut last, &format!("{HEAD}\r\n")).await;
                    self.came.fetch_sub(came, Ordering::SeqCst);
                    self.turns.add_permits(came);
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

/// One of the held connections, over and over: `kind` 0 is silent, 1 sends
/// its head a byte at a time, 2 asks once and then nothing.
async fn hold(port: u16, kind: usize, met: Arc<Met>, coming: Arc<Coming>) {
    let head = HEAD.as_bytes();
    loop {
        // Its own until its connection is closed.
        let open = coming.open.acquire().await.unwrap();
        coming.turns.acquire().await.unwrap().forget();
        let connected = TcpStream::connect(("127.0.0.1", port)).await;
        coming.came.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut stream) = connected {
            let since = Instant::now();
            met.open.fetch_add(1, Ordering::Relaxed);
            met.opened.fetch_add(1, Ordering::Relaxed);
            let (mut read, mut write) = stream.split();
            let asking = async {
                if kind == 2 {
                    let _ = write.write_all(&[head, b"\r\n"].concat()).await;
                } else if kind == 1 {
                    for byte in head {
                        if write.write_all(&[*byte]).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(400)).await;
                    }
                }
                std::future::pending::<()>().await;
            };
            let reading = async {
                let mut some = [0; 1_024];
                while matches!(read.read(&mut some).await, Ok(1..)) {}
            };
            tokio::select! {
                () = asking => {}
                () = reading => {}
            }
            met.open.fetch_sub(1, Ordering::Relaxed);
            if kind < 2 {
                met.lives.lock().unwrap().push(since.elapsed());
            }
        }
        drop(open);
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// `request` sent on `stream`, and its answer: its status and body.
async fn ask(stream: &mut TcpStream, request: &str) -> Option<(u16, String)> {
    stream.write_all(request.as_bytes()).await.ok()?;
    whole_answer(stream, &mut Vec::new()).await
}

/// The next answer on `stream`, its status and body, or `None` where the
/// connection closed before it was whole: `read` is what had come.
async fn whole_answer(stream: &mut TcpStream, read: &mut Vec<u8>) -> Option<(u16, String)> {
    loop {
        let mut some = [0; 4_096];
        let n = stream.read(&mut some).await.ok().filter(|n| *n > 0)?;
        read.extend_from_slice(&some[..n]);
        let text = String::from_utf8_lossy(read);
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let length = head.lines().find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            let named = name.eq_ignore_ascii_case("content-length");
            named.then(|| value.parse::<usize>().unwrap())
        });
        if body.len() >= length.unwrap_or(0) {
            return Some((head.get(9..12)?.parse().ok()?, body.to_string()));
        }
    }
}

/// A serial number of the certificate call `n`: three bytes in base64.
fn serial(n: usize) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let letter = |shift: usize| char::from(LETTERS[(n >> shift) & 63]);
    [18, 12, 6, 0].map(letter).iter().collect()
}

/// The calls of a caller the wallet admits: a store read and a store write
/// from a program, and from a listed page a call that leaves the wallet,
/// with a part of each one's answer.
fn vouched(port: u16, n: usize) -> (String, &'static str) {
    let host = format!("host: localhost:{port}");
    let posted = |door: &str, body: String| {
        let length = body.len();
        format!(
            "POST {door} HTTP/1.1\r\n{host}\r\noriginator: tool.example\r\n\
             content-type: application/json\r\ncontent-length: {length}\r\n\r\n{body}"
        )
    };
    match n % 3 {
        0 => (
            posted("/listOutputs", r#"{"basket":"default"}"#.to_string()),
            "\"totalOutputs\"",
        ),
        1 => {
            let serial = serial(n);
            let body = format!(
                r#"{{"certificateType":"dGVzdA==","certifier":"{CERTIFIER}","acquisitionProtocol":"direct","fields":{{"name":"held"}},"serialNumber":"{serial}","revocationOutpoint":"{}.0","signature":"deadbeef","keyringRevealer":"certifier","keyringForSubject":{{}}}}"#,
                "de".repeat(32)
            );
            (posted("/acquireCertificate", body), CERTIFIER)
        }
        _ => (
            format!(
                "GET /getHeight HTTP/1.1\r\n{host}\r\norigin: http://listed.example\r\n\
                 sec-fetch-site: cross-site\r\n\r\n"
            ),
            HEIGHT,
        ),
    }
}

/// For `lasting`, and until enough was asked and held to tell, `HELD` callers
/// hold connections against `held`, as many at once as `limit` says, while
/// each new connection to `asked` is answered within a second. With `keeps`,
/// the one tool that stays connected is answered on its one connection
/// throughout.
async fn play(held: u16, asked: u16, limit: Limit, lasting: Duration, keeps: bool) -> Arc<Met> {
    let met = Arc::new(Met::default());
    let mut tool = TcpStream::connect(("127.0.0.1", asked)).await.unwrap();
    let mut holding = JoinSet::new();
    let coming = Arc::new(Coming::new(limit.at_once()));
    for n in 0..HELD {
        holding.spawn(hold(held, n % 3, met.clone(), coming.clone()));
    }
    holding.spawn(async move { coming.let_in(held).await });
    let (began, mut longest, mut calls) = (Instant::now(), Duration::ZERO, 0);
    let mut most_open = 0;
    let tells = |calls| calls > 30 && met.opened.load(Ordering::Relaxed) >= HELD;
    while began.elapsed() < lasting || (!tells(calls) && began.elapsed() < lasting * 3) {
        let (request, part) = vouched(asked, calls);
        let since = Instant::now();
        let answer = tokio::time::timeout(Duration::from_secs(5), async {
            let mut stream = TcpStream::connect(("127.0.0.1", asked)).await.ok()?;
            ask(&mut stream, &request).await
        });
        let answer = answer.await.ok().flatten();
        longest = longest.max(since.elapsed());
        let (status, body) = answer.unwrap_or_else(|| panic!("call {calls} was not answered"));
        assert!(status == 200 && body.contains(part), "{status} {body}");
        if keeps && calls % 10 == 0 {
            // The same door, a serial number of its own.
            let (request, _) = vouched(asked, calls + KEPT);
            let kept = ask(&mut tool, &request).await;
            assert_eq!(kept.map(|a| a.0), Some(200), "the kept connection");
        }
        calls += 1;
        most_open = most_open.max(met.open.load(Ordering::Relaxed));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let opened = met.opened.load(Ordering::Relaxed);
    println!(
        "{calls} calls, the longest {longest:?}; {opened} opened, at most {most_open} at once"
    );
    assert!(longest < Duration::from_secs(1), "waited {longest:?}");
    assert!(calls > 30, "{calls} calls");
    // Where fewer are open at once, the others came by places given away.
    assert!(opened >= HELD, "{opened} were opened");
    if keeps {
        assert!(most_open >= HELD * 99 / 100, "{most_open} were open");
    }
    met
}

/// A wallet of its own served under `limit`: its port, and what ends it.
async fn served(limit: Limit) -> (u16, (Running, TempDir)) {
    files_for_the_callers();
    let dir = TempDir::new().unwrap();
    cli::init(&dir);
    let port = free_port().await;
    let args = ["--db", "wallet.db", "--port", &port.to_string(), "serve"].map(String::from);
    (port, (started(&dir, limit, &args, &[port]).await, dir))
}

/// Under a limit its operator raised: all are held, none has to give way,
/// and a head never finished is ended at its deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_vouched_for_caller_is_answered_beside_a_thousand_held_connections() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (port, _wallet) = served(Limit::Raised).await;
    let met = play(port, port, Limit::Raised, FIRST_HEAD + LATE, true).await;
    let lives = met.lives.lock().unwrap();
    assert!(lives.len() >= HELD * 6 / 10, "{} were ended", lives.len());
    for life in lives.iter() {
        // Its own clock starts once it has seen itself connected.
        let soonest = FIRST_HEAD.checked_sub(Duration::from_secs(2)).unwrap();
        assert!(
            (soonest..FIRST_HEAD + LATE).contains(life),
            "ended at {life:?}"
        );
    }
}

/// Under a launcher's limit fewer are held than come, and a new caller still
/// gets in: places are given away to a thousand in turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launchers_limit_keeps_no_vouched_for_caller_out() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (port, _wallet) = served(Limit::Launchers).await;
    let lasting = Duration::from_secs(10);
    play(port, port, Limit::Launchers, lasting, false).await;
}

/// Connections held against one tenant of a fleet keep nobody from another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tenants_held_connections_keep_nobody_from_another() {
    let _alone = ONE_AT_A_TIME.lock().await;
    files_for_the_callers();
    let dir = TempDir::new().unwrap();
    let (held, asked) = (free_port().await, free_port().await);
    let mut args = vec!["serve-fleet".to_string()];
    for (seat, port) in [("held", held), ("asked", asked)] {
        std::fs::create_dir(dir.path().join(seat)).unwrap();
        let init = ["--db", &format!("{seat}/wallet.db"), "init"].map(String::from);
        let out = cli::wallet(&dir).args(init).output().unwrap();
        assert!(out.status.success());
        // `init` writes its key beside where it is run.
        let made = [dir.path().join(".env"), dir.path().join(seat).join(".env")];
        if made[0].exists() {
            std::fs::rename(&made[0], &made[1]).unwrap();
        }
        args.extend(["--wallet".into(), format!("{seat}:{port}")]);
    }
    let _fleet = started(&dir, Limit::Launchers, &args, &[held, asked]).await;
    let lasting = Duration::from_secs(10);
    play(held, asked, Limit::Launchers, lasting, false).await;
}

/// A caller the wallet does not admit that keeps asking (a page of a host not
/// listed, by the mark a browser puts on its calls: without the mark it would
/// be a program, which this wallet admits): it is refused, and its next
/// request is sent as soon as its last is answered, one at a time, on a
/// connection it opens again whenever that one is closed. `opened` counts
/// them. It ends its own side at once: no port of this machine waits on it.
async fn keeps_asking(port: u16, opened: Arc<AtomicUsize>) {
    let request = "GET /getVersion HTTP/1.1\r\nhost: localhost\r\n\
                   origin: http://page.example\r\nsec-fetch-site: cross-site\r\n\r\n";
    loop {
        let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)).await else {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
        };
        opened.fetch_add(1, Ordering::Relaxed);
        stream.set_zero_linger().unwrap();
        while let Some((status, body)) = ask(&mut stream, request).await {
            assert!(status == 403, "{status} {body}");
        }
    }
}

/// `request` asked on a new connection of `port`, and again on another where
/// that one closed with no byte of an answer, as any caller may: its answer,
/// or `None` where none was whole within a second of the first attempt or a
/// connection closed after a part of one. `attempts` counts them.
async fn asks_until_answered(
    port: u16,
    request: &str,
    attempts: &AtomicUsize,
) -> Option<(u16, String)> {
    let answered = async {
        loop {
            attempts.fetch_add(1, Ordering::Relaxed);
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
            // A write that fails finds the connection closed: what came is
            // read.
            let _ = stream.write_all(request.as_bytes()).await;
            let mut read = Vec::new();
            let answer = whole_answer(&mut stream, &mut read).await;
            if answer.is_some() || !read.is_empty() {
                return answer;
            }
        }
    };
    let within = tokio::time::timeout(Duration::from_secs(1), answered);
    within.await.ok().flatten()
}

/// Under a launcher's limit, more callers that keep asking than there are
/// places: a caller somebody vouched for, on a new connection each time, is
/// answered whole within a second of its first attempt. A connection that
/// closes before its request has come gives no answer, and it asks again
/// inside that second; it is not closed so as a habit: three attempts for two
/// asks at the most, over them all. (One request and one short answer of each
/// are outstanding at the most.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callers_that_keep_asking_keep_no_vouched_for_caller_out() {
    const ASKING: usize = 160;
    const ASKS: usize = 20;
    let _alone = ONE_AT_A_TIME.lock().await;
    let (port, _wallet) = served(Limit::Launchers).await;
    let opened = Arc::new(AtomicUsize::new(0));
    let mut asking = JoinSet::new();
    for _ in 0..ASKING {
        asking.spawn(keeps_asking(port, opened.clone()));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let attempts = AtomicUsize::new(0);
    let mut waits = Vec::new();
    for n in 0..ASKS {
        let (request, part) = vouched(port, n);
        let since = Instant::now();
        let answer = asks_until_answered(port, &request, &attempts).await;
        waits.push(since.elapsed());
        let (status, body) = answer.unwrap_or_else(|| panic!("call {n} was not answered"));
        assert!(status == 200 && body.contains(part), "{status} {body}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(asking.try_join_next().is_none(), "one was not refused");
    drop(asking);
    waits.sort();
    let (median, longest) = (waits[waits.len() / 2], waits[waits.len() - 1]);
    let opened = opened.load(Ordering::Relaxed);
    println!("{ASKING} asking, {opened} connections: median {median:?}, longest {longest:?}");
    let attempts = attempts.into_inner();
    println!("{} resends of {ASKS} asks", attempts - ASKS);
    // Every one of them came, and some had to come again.
    assert!(opened > ASKING, "{opened} connections of {ASKING} callers");
    assert!(longest < Duration::from_secs(1), "waited {longest:?}");
    assert!(
        2 * attempts <= 3 * ASKS,
        "{attempts} attempts of {ASKS} asks"
    );
}
