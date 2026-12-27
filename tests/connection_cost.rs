//! What one connection makes the served wallet hold (#753), counted, and
//! the sum of as many as may be open, held to [`MOST_HELD`].
//!
//! The wallet's router is served in this process on a loopback socket, by
//! the wallet's own loop, over a store in memory; no door asked here leaves
//! the wallet. The forms played, each on connections of its own, by a caller
//! the wallet does not admit and by its bearer's:
//!
//! - answered once at the greatest length (an answer repeats some of its
//!   request's lines), then all but the end of the longest head, and over
//!   TLS, where the feature is built, all but the end of the longest
//!   message;
//! - an answer not taken, and the longest head sent on behind it;
//! - over TLS, a handshake never finished.
//!
//! A test binary of its own: the process's allocator is counted, so its
//! tests run one at a time ([`ONE_AT_A_TIME`]). Each allocation counts as
//! the allocator's smallest block, 16 bytes, rounds it. The callers are in
//! the process too: they send from one shared block and keep nothing of
//! what they read. What the kernel holds of a connection in its own buffers
//! is not the process's and is not counted here; all of a form's callers
//! together send and are sent [`MOST_MOVED`] bytes at the most.

#[cfg(feature = "tls")]
#[path = "../src/test_support/tls.rs"]
#[allow(dead_code)]
mod tls;

use std::alloc::{GlobalAlloc, Layout, System};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_cli::server::{self, connections, ServerConfig};
use bsv_wallet_toolbox::{
    Chain, Services, ServicesOptions, StorageSqlx, Wallet, WalletStorageWriter,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The bytes allocated now.
static LIVE: AtomicUsize = AtomicUsize::new(0);

struct Counted;

#[global_allocator]
static COUNTED: Counted = Counted;

const fn block(size: usize) -> usize {
    size.next_multiple_of(16)
}

// SAFETY: every call is `System`'s own, counted.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(block(layout.size()), Ordering::Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(block(layout.size()), Ordering::Relaxed);
        System.dealloc(at, layout);
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        LIVE.fetch_add(block(size), Ordering::Relaxed);
        LIVE.fetch_sub(block(layout.size()), Ordering::Relaxed);
        System.realloc(at, layout, size)
    }
}

const MIB: usize = 1024 * 1024;

/// The most the wallet may hold for the connections open at once, whatever
/// their callers send.
const MOST_HELD: usize = 256 * MIB;

/// The most all the callers of one form send and are sent together.
const MOST_MOVED: usize = 64_000_000;

fn live() -> usize {
    LIVE.load(Ordering::Relaxed)
}

/// The tests of this binary run one at a time: what the allocator counts is
/// the whole process's.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The bearer of the wallet served here: a caller without it is refused
/// before anything of its request is read past its head.
const TOKEN: &str = "the-bearer-of-this-test";

/// The wallet's settings here, over TLS where `tls` names a certificate.
fn config(tls: Option<server::TlsConfig>) -> ServerConfig {
    ServerConfig {
        auth_token: Some(TOKEN.into()),
        tls,
        ..ServerConfig::default()
    }
}

/// A wallet over a store in memory.
async fn wallet() -> server::handlers::WalletState {
    let storage = StorageSqlx::in_memory().await.unwrap();
    let key = PrivateKey::random();
    let identity = key.public_key().to_hex();
    storage.migrate("connection-cost", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    let services = Services::with_options(Chain::Main, ServicesOptions::mainnet()).unwrap();
    server::make_wallet_state(Wallet::new(Some(key), storage, services).await.unwrap())
}

/// Room for both ends of every connection here: the places are sized by the
/// process's own limit, read when the first is served.
fn files_for_both_ends() {
    #[cfg(unix)]
    {
        use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
        let was = getrlimit(Resource::Nofile);
        let most = was.maximum.map_or(4_096, |hard| hard.min(4_096));
        if was.current.is_some_and(|now| now < most) {
            let current = Some(most);
            setrlimit(Resource::Nofile, Rlimit { current, ..was }).expect("this test's own limit");
        }
    }
}

/// The wallet served by its own loop, in the process's places.
async fn served() -> SocketAddr {
    files_for_both_ends();
    let app = server::make_router(wallet().await, config(None));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(connections::serve(listener, app, std::future::pending()));
    addr
}

/// The most of a head the loop holds unfinished: a byte under its bound.
const UNFINISHED: usize = 16_383;
/// The longest head the loop takes: what one read more brings.
const LONGEST: usize = UNFINISHED + 8_191;
/// Between two parts of a head, for the first to be read before the next.
const PACE: Duration = Duration::from_millis(10);
/// How often a head past the bound is sent at the most: see [`asks_at_length`].
const TRIES: u32 = 8;

/// Who asks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Who {
    /// A caller the wallet does not admit, at the one route whose answer to
    /// it repeats lines of its request.
    Stranger,
    /// The bearer's.
    Admitted,
}

impl Who {
    /// The path asked, and the line that says who asks.
    fn asks(self) -> (&'static str, String) {
        match self {
            Self::Stranger => ("/arc-callback", String::new()),
            Self::Admitted => (
                "/createAction",
                format!("authorization: Bearer {TOKEN}\r\n"),
            ),
        }
    }

    /// What the two values an answer repeats take together at the most here:
    /// for a caller not admitted the answer's head is then near the longest
    /// written to it, for one admitted as long as its request's lets it be.
    fn repeated(self) -> usize {
        match self {
            Self::Stranger => 7_400,
            Self::Admitted => LONGEST,
        }
    }
}

/// A preflight in a head of `length` bytes, which with `expect` says a byte
/// follows that its answer does not wait for. The room is in the two values
/// its answer repeats, up to `repeated`, and a line it does not; or with
/// `repeated` 0 in the names of a hundred lines.
fn preflight(addr: SocketAddr, who: Who, length: usize, repeated: usize, expect: bool) -> String {
    let (path, says) = who.asks();
    let follows = if expect {
        "expect: 100-continue\r\ncontent-length: 1\r\n"
    } else {
        ""
    };
    let first = format!(
        "OPTIONS {path} HTTP/1.1\r\nhost: {addr}\r\n{says}\
         access-control-request-method: POST\r\n{follows}origin: http://page.example"
    );
    let asked = "access-control-request-headers: ";
    let rest = if repeated == 0 {
        let lines = 100 - first.lines().count();
        let room = length - first.len() - 4;
        // Each line a name, a colon and its end; the first takes what does
        // not divide.
        let name = |line| room / lines - 6 + if line == 0 { room % lines } else { 0 };
        let named = |line| format!("n{line:02}{}:\r\n", "a".repeat(name(line)));
        format!("\r\n{}", (0..lines).map(named).collect::<String>())
    } else {
        let room = length - first.len() - asked.len() - 12;
        let repeated = room.min(repeated);
        let (one, other) = (
            "a".repeat(repeated / 2),
            "a".repeat(repeated - repeated / 2),
        );
        let rest = "a".repeat(room - repeated);
        format!("/{one}\r\n{asked}{other}\r\nx: {rest}\r\n")
    };
    let head = format!("{first}{rest}\r\n");
    assert_eq!(head.len(), length, "the head's length");
    head
}

/// What a caller's connection is made over: TLS with this client, or none.
#[cfg(feature = "tls")]
type Client = Option<tokio_rustls::TlsConnector>;
#[cfg(not(feature = "tls"))]
type Client = Option<std::convert::Infallible>;

/// A caller's side of a connection, without TLS or over it.
enum Caller {
    Plain(TcpStream),
    #[cfg(feature = "tls")]
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl Caller {
    /// A connection to `addr` whose socket takes little: what the server
    /// has written and nobody took stays the server's.
    async fn to(addr: SocketAddr, client: &Client) -> Self {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(16 * 1024).unwrap();
        let stream = socket.connect(addr).await.unwrap();
        // The end of a part goes with it, and not held back to meet the next.
        stream.set_nodelay(true).unwrap();
        match client {
            None => Self::Plain(stream),
            #[cfg(feature = "tls")]
            Some(client) => {
                let name = tokio_rustls::rustls::pki_types::ServerName::try_from("localhost");
                let stream = client.connect(name.unwrap(), stream).await.unwrap();
                Self::Tls(Box::new(stream))
            }
            #[cfg(not(feature = "tls"))]
            Some(never) => match *never {},
        }
    }

    /// Whether `bytes` were all handed to the socket within a moment: not
    /// where the server reads no more, or has closed.
    async fn sends(&mut self, bytes: &[u8]) -> bool {
        let sent = async {
            match self {
                Self::Plain(stream) => stream.write_all(bytes).await,
                #[cfg(feature = "tls")]
                Self::Tls(stream) => {
                    stream.write_all(bytes).await?;
                    stream.flush().await
                }
            }
        };
        let sent = tokio::time::timeout(Duration::from_millis(400), sent).await;
        matches!(sent, Ok(Ok(())))
    }

    /// An answer taken, whole or as much as came before its connection's
    /// end.
    async fn takes(&mut self) -> Vec<u8> {
        let (mut taken, mut some) = (Vec::new(), [0; 4096]);
        while !is_whole(&taken) {
            let read = match self {
                Self::Plain(stream) => stream.read(&mut some).await,
                #[cfg(feature = "tls")]
                Self::Tls(stream) => stream.read(&mut some).await,
            };
            match read {
                Ok(read) if read > 0 => taken.extend_from_slice(&some[..read]),
                _ => break,
            }
        }
        taken
    }

    /// Its socket alone, still open, and what is still to be sent on it:
    /// over TLS this side's own state is spent on the first `message` bytes
    /// of a message it never finishes. The server's is what is counted.
    fn leaves(self, message: usize) -> (TcpStream, Vec<u8>) {
        match self {
            Self::Plain(stream) => {
                assert_eq!(message, 0, "a message never finished is TLS's");
                (stream, Vec::new())
            }
            #[cfg(feature = "tls")]
            Self::Tls(stream) => {
                let (stream, this_side) = stream.into_inner();
                let unfinished = |sent| tls::unfinished_message(this_side, sent);
                (
                    stream,
                    Some(message)
                        .filter(|m| *m > 0)
                        .map_or_else(Vec::new, unfinished),
                )
            }
        }
    }
}

/// Whether `answer` is all there, by the length its head says.
fn is_whole(answer: &[u8]) -> bool {
    let answer = String::from_utf8_lossy(answer);
    let Some((head, body)) = answer.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        let named = name.eq_ignore_ascii_case("content-length");
        named.then(|| value.parse::<usize>().unwrap())
    });
    body.len() >= length.unwrap_or(0)
}

/// `asked`, a head past the loop's bound by what one read brings, sent on a
/// connection of its own: that connection, and its answer's length. All but
/// what one read brings goes first, then the rest: the loop takes the whole
/// where the first was read before the rest came, and refuses it as past its
/// bound where it was not. That is the machine's to say, so one refused is
/// sent again on another connection, its parts twice as far apart.
async fn asks_at_length(addr: SocketAddr, client: &Client, asked: &str) -> (Caller, usize) {
    let (first, rest) = asked.as_bytes().split_at(UNFINISHED);
    for apart in (0..TRIES).map(|tried| PACE * 2_u32.pow(tried)) {
        let mut caller = Caller::to(addr, client).await;
        assert!(caller.sends(first).await);
        tokio::time::sleep(apart).await;
        // One already refused may be closed before all of it is sent.
        caller.sends(rest).await;
        let answer = caller.takes().await;
        if !answer.is_empty() && !answer.starts_with(b"HTTP/1.1 431 ") {
            return (caller, answer.len());
        }
    }
    panic!("refused {TRIES} times");
}

/// Until what is held stands still to within a few lines of a head.
async fn still() -> usize {
    let mut last = live();
    loop {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let now = live();
        if now.abs_diff(last) < 512 {
            return now;
        }
        last = now;
    }
}

/// What one connection holds that was answered once at the greatest length
/// `who` is answered at, its caller having taken that answer and then sent
/// all but the end of the longest head, and over TLS `message` bytes of a
/// message never finished: measured on 16.
async fn answered_at_length(addr: SocketAddr, who: Who, client: &Client, message: usize) -> usize {
    const COUNT: usize = 16;
    const { assert!((COUNT + 1) * 2 * (TRIES as usize * 2 * LONGEST + 65_536) < MOST_MOVED) };
    if who == Who::Stranger {
        // An answer that would repeat more than that is not written.
        let longer = preflight(addr, who, UNFINISHED + 1, who.repeated() + 1_000, false);
        let mut caller = Caller::to(addr, client).await;
        assert!(caller.sends(longer.as_bytes()).await);
        let answer = caller.takes().await;
        let refused = answer.starts_with(b"HTTP/1.1 431 ") && answer.len() < 512;
        assert!(refused, "an answer of {} bytes", answer.len());
    }
    let asked: Arc<str> = preflight(addr, who, LONGEST, who.repeated(), false).into();
    let unfinished = "x".repeat(UNFINISHED);
    let next: Arc<str> =
        format!("GET /getVersion HTTP/1.1\r\nhost: {addr}\r\nx: {unfinished}").into();
    drop(unfinished);
    let one = || async {
        let (mut caller, answer) = asks_at_length(addr, client, &asked).await;
        let longest = who.repeated().min(LONGEST - 512);
        assert!(answer > longest, "an answer of {answer} bytes");
        assert!(caller.sends(&next.as_bytes()[..UNFINISHED]).await);
        let (mut socket, unfinished) = caller.leaves(message);
        socket.write_all(&unfinished).await.unwrap();
        socket
    };
    // What the first such caller makes the wallet keep is not a connection's.
    drop(one().await);
    let before = still().await;
    let mut open = Vec::with_capacity(COUNT);
    for _ in 0..COUNT {
        open.push(one().await);
    }
    let each = still().await.saturating_sub(before) / COUNT;
    drop(open);
    each
}

/// What one connection holds whose caller takes no answer and sends ahead,
/// by turns, a request answered at length before the byte it says it will
/// send is read, and the longest head the loop takes, a hundred lines of
/// it: sent to until the wallet reads no more of it or closes it, which is
/// once the kernel takes no more of the answers: Linux's took those of 300
/// turns, its send buffer's most being 4 MiB, and a Mac's those of 60.
/// Measured on two, one at a time: the most of them.
async fn longest_head_ahead(addr: SocketAddr, who: Who, client: &Client) -> usize {
    const COUNT: usize = 2;
    const MOST_TURNS: usize = 430;
    // A turn is two heads, the one answered in no more than its own length
    // and the longest, which repeats nothing, in a few lines.
    const TURN: usize = 2 * (UNFINISHED + 2) + LONGEST + 1 + 1_024;
    const { assert!(COUNT * (MOST_TURNS + 1) * TURN < MOST_MOVED) };
    let answered = preflight(addr, who, UNFINISHED + 1, who.repeated(), true);
    let longest = preflight(addr, who, LONGEST, 0, true);
    let (begun, ended) = longest.as_bytes().split_at(UNFINISHED);
    // The one answered at length, and all of the longest but what one read
    // brings; then that, the byte it said, and the next turn's.
    let first: Arc<[u8]> = [answered.as_bytes(), b"x", begun].concat().into();
    let rest: Arc<[u8]> = [ended, b"x", &first].concat().into();
    drop((answered, longest));
    let (mut most, mut open) = (0, Vec::with_capacity(COUNT));
    for _ in 0..COUNT {
        let before = still().await;
        let mut caller = Caller::to(addr, client).await;
        let (mut sent, mut turns) = (caller.sends(&first).await, 0);
        while sent && turns < MOST_TURNS {
            tokio::time::sleep(PACE).await;
            sent = caller.sends(&rest).await;
            turns += 1;
        }
        assert!(!sent, "all {turns} turns read with no answer taken");
        open.push(caller.leaves(0).0);
        let each = still().await.saturating_sub(before);
        println!("{who:?}: sent ahead for {turns} turns, no answer taken: {each} bytes held");
        most = most.max(each);
    }
    drop(open);
    most
}

/// The most one connection of `who` holds in the two forms, with each of
/// `messages` unfinished after the first.
async fn most_held(addr: SocketAddr, who: Who, client: &Client, messages: &[usize]) -> usize {
    let mut most = longest_head_ahead(addr, who, client).await;
    for message in messages {
        let answered = answered_at_length(addr, who, client, *message).await;
        println!(
            "{who:?}: answered at length, then all but the end of the longest head and a message of {message} bytes unfinished: {answered} bytes held"
        );
        most = most.max(answered);
    }
    most
}

/// `most` connections of either caller hold less than the bar, and one of a
/// caller not admitted no more than the sum on paper counts it at.
fn held_to_the_bar(path: &str, (stranger, admitted): (usize, usize), most: usize, paper: usize) {
    println!(
        "{path}: a connection holds {stranger} bytes at the most, counted as {paper}, and {admitted} of a caller admitted; {most} of them are {}, on paper {}, and {}, of {MOST_HELD}",
        most * stranger,
        most * paper,
        most * admitted
    );
    assert!(stranger <= paper, "{path}: {stranger}, counted as {paper}");
    assert!(most * paper < MOST_HELD);
    assert!(most * admitted < MOST_HELD, "{path}: {admitted} bytes each");
}

/// A connection of a caller not admitted holds no more than the sum on paper
/// counts it at, whatever the length of its heads and of the answers that
/// repeat them, and whatever is sent ahead of an answer not taken; and as
/// many as may be open, whoever their callers are, hold less than the bar.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_connection_holds_is_bounded() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let addr = served().await;
    let stranger = most_held(addr, Who::Stranger, &None, &[0]).await;
    let admitted = most_held(addr, Who::Admitted, &None, &[0]).await;
    let (most, paper) = (connections::MOST_OPEN, connections::HOLDS);
    held_to_the_bar("without TLS", (stranger, admitted), most, paper);
}

/// The wallet served over TLS as `serve` serves it, with a certificate made
/// here: its address, and the directory of the certificate.
#[cfg(feature = "tls")]
async fn served_over_tls() -> (SocketAddr, tempfile::TempDir) {
    files_for_both_ends();
    let dir = tempfile::TempDir::new().unwrap();
    let (cert_path, key_path) = tls::certificate(dir.path());
    let config = config(Some(server::TlsConfig {
        cert_path,
        key_path,
    }));
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);
    let none = server::AllowedOrigins::default();
    tokio::spawn(server::run_listing(
        wallet().await,
        addr.port(),
        config,
        none,
    ));
    while TcpStream::connect(addr).await.is_err() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (addr, dir)
}

/// What one connection over TLS holds whose handshake is never finished, all
/// but the end of the longest message one may send having come: measured on
/// 200.
#[cfg(feature = "tls")]
async fn a_handshake_never_finished(addr: SocketAddr) -> usize {
    const COUNT: usize = 200;
    const { assert!(COUNT * 65_536 < MOST_MOVED) };
    let mut most = 0;
    for sent in [1_000, 16_000, 33_000, 65_000] {
        let hello: Arc<[u8]> = tls::unfinished_handshake(sent).into();
        let before = still().await;
        let mut open = Vec::with_capacity(COUNT);
        for _ in 0..COUNT {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream.write_all(&hello).await.unwrap();
            open.push(stream);
        }
        let each = still().await.saturating_sub(before) / COUNT;
        println!("a handshake of {sent} bytes, unfinished: {each} bytes held");
        most = most.max(each);
        drop(open);
    }
    most
}

/// The same over TLS, where a connection holds more and fewer are held open:
/// no more in all than without it.
#[cfg(feature = "tls")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_connection_over_tls_holds_is_bounded() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (addr, _dir) = served_over_tls().await;
    let client = Some(tls::client());
    let unfinished = a_handshake_never_finished(addr).await;
    let messages = [0, 16_000, 33_000, 65_000];
    let stranger = most_held(addr, Who::Stranger, &client, &messages).await;
    let admitted = most_held(addr, Who::Admitted, &client, &messages).await;
    let (most, paper) = (connections::MOST_OPEN_TLS, connections::HOLDS_TLS);
    let held = (stranger.max(unfinished), admitted);
    held_to_the_bar("over TLS", held, most, paper);
    assert!(most * paper <= connections::MOST_OPEN * connections::HOLDS);
}
