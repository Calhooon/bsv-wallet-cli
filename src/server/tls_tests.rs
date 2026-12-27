//! The serving loop over TLS (#753): HTTP/1.1 its one protocol, the first
//! head's deadline with the handshake inside it, and who gives way. Built
//! with the `tls` feature alone; the certificate is made here by the
//! `openssl` on `PATH`. Loopback only, a router of this file's own.

use super::connections;
use super::TlsConfig;
use crate::serving::tests::{answer, doors, small_buffered, small_listener, ASK, ASK_VOUCHED};
use crate::serving::{self, Places, Rules};
use crate::test_support::tls::{certificate, client, records, unfinished_handshake};
use crate::test_support::ONE_AT_A_TIME;
use axum::routing::get;
use axum::Router;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConnection, ContentType};

const FIRST_HEAD: Duration = Duration::from_secs(3);
const RULES: Rules = Rules {
    who: "test",
    first_head: FIRST_HEAD,
    idle: Duration::from_secs(60),
    marks: false,
    sends: None,
    age: None,
    stop: None,
};

/// `app` served over TLS on `listener` under `rules` with `most` places,
/// which give way: the directory of its certificate.
fn served_on(listener: TcpListener, app: Router, most: usize, rules: Rules) -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().unwrap();
    let (cert_path, key_path) = certificate(dir.path());
    let tls = connections::tls(&TlsConfig {
        cert_path,
        key_path,
    });
    let tls = tls.expect("the certificate made a moment ago");
    tokio::spawn(async move {
        let places = Arc::new(Places::new(most, true));
        let stop = std::future::pending();
        serving::serve(listener, app, (rules, &places), Some(tls), stop).await;
    });
    dir
}

/// A router served over TLS with two places, which give way.
async fn served() -> (SocketAddr, tempfile::TempDir) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/", get(|| async { "answered" }));
    (addr, served_on(listener, app, 2, RULES))
}

async fn handshaken(addr: SocketAddr) -> TlsStream<TcpStream> {
    handshaken_on(TcpStream::connect(addr).await.unwrap()).await
}

async fn handshaken_on(stream: TcpStream) -> TlsStream<TcpStream> {
    let name = ServerName::try_from("localhost").unwrap();
    client().connect(name, stream).await.expect("the handshake")
}

/// How long until the server closes `stream`, and what came before that.
async fn closed(mut stream: impl AsyncReadExt + Unpin, since: Instant) -> (Duration, Vec<u8>) {
    let mut read = Vec::new();
    let ended = tokio::time::timeout(FIRST_HEAD * 3, stream.read_to_end(&mut read));
    // A reset ends it as a close does.
    assert!(
        ended.await.is_ok(),
        "still open after {:?}",
        since.elapsed()
    );
    (since.elapsed(), read)
}

/// A client that offers HTTP/2 first is spoken to in HTTP/1.1, and
/// answered.
#[tokio::test]
async fn http_1_1_is_spoken_over_tls() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (addr, _dir) = served().await;
    let mut stream = handshaken(addr).await;
    assert_eq!(stream.get_ref().1.alpn_protocol(), Some(&b"http/1.1"[..]));
    let ask = b"GET / HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n";
    stream.write_all(ask).await.unwrap();
    let (_, read) = closed(stream, Instant::now()).await;
    let read = String::from_utf8_lossy(&read);
    assert!(
        read.starts_with("HTTP/1.1 200 ") && read.ends_with("answered"),
        "{read}"
    );
}

/// A connection whose handshake is never finished, and one that finishes
/// it and sends no head, are each closed at the first head's deadline.
#[tokio::test]
async fn the_first_heads_deadline_holds_the_handshake_too() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (addr, _dir) = served().await;
    let began = Instant::now();
    let mut unfinished = TcpStream::connect(addr).await.unwrap();
    unfinished
        .write_all(&unfinished_handshake(40_000))
        .await
        .unwrap();
    let silent = handshaken(addr).await;
    let (unfinished, silent) = tokio::join!(closed(unfinished, began), closed(silent, began));
    for (what, (after, read)) in [("unfinished", unfinished), ("no head", silent)] {
        let late = FIRST_HEAD + Duration::from_secs(3);
        assert!(
            (FIRST_HEAD..late).contains(&after),
            "{what}: closed after {after:?}"
        );
        assert!(read.is_empty(), "{what}: {read:?}");
    }
}

/// With every place taken by a handshake never finished, a new caller is
/// answered at once: the one that has waited longest gives way to it, and
/// the other keeps its place until its own deadline.
#[tokio::test]
async fn an_unfinished_handshake_gives_way() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (addr, _dir) = served().await;
    let began = Instant::now();
    let mut longest = TcpStream::connect(addr).await.unwrap();
    longest
        .write_all(&unfinished_handshake(40_000))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let other = TcpStream::connect(addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut new = handshaken(addr).await;
    new.write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut answer = [0; 12];
    new.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 200");
    assert!(began.elapsed() < FIRST_HEAD / 2, "{:?}", began.elapsed());

    let (gave, kept) = tokio::join!(closed(longest, began), closed(other, began));
    assert!(
        gave.0 < FIRST_HEAD / 2,
        "the longest left after {:?}",
        gave.0
    );
    assert!(kept.0 >= FIRST_HEAD, "the other left after {:?}", kept.0);
}

/// Over TLS too, a caller that sends its requests ahead, each answered
/// before the byte it says it will send is read, and takes no answer is
/// read no further than the buffers hold, and waits on its caller as one
/// that asks nothing does: a new caller has its place within a second.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_takes_no_answer_gives_way_whatever_it_sent_ahead() {
    let _alone = ONE_AT_A_TIME.lock().await;
    const MOST: usize = 4 * 1024 * 1024;
    let refused = || async { (axum::http::StatusCode::UNAUTHORIZED, "refused") };
    let app = Router::new().route("/", get(|| async { "answered" }).post(refused));
    let listener = small_listener();
    let addr = listener.local_addr().unwrap();
    let rules = Rules {
        marks: true,
        ..RULES
    };
    let _dir = served_on(listener, app, 1, rules);
    let mut ahead = handshaken_on(small_buffered().connect(addr).await.unwrap()).await;
    let ask = "POST / HTTP/1.1\r\nhost: localhost\r\nexpect: 100-continue\r\n\
               content-length: 1\r\n\r\nx";
    let asks = ask.repeat(16);
    let mut sent = 0;
    while sent < MOST {
        let wrote =
            tokio::time::timeout(Duration::from_millis(300), ahead.write_all(asks.as_bytes()));
        if !matches!(wrote.await, Ok(Ok(()))) {
            break;
        }
        sent += asks.len();
    }
    assert!(sent < MOST, "all {sent} bytes read with no answer taken");
    // Its handshake too is inside the second: it has no place before.
    let asked = Instant::now();
    let new = async {
        let mut new = handshaken(addr).await;
        let ask = b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n";
        new.write_all(ask).await.unwrap();
        let mut answer = [0; 12];
        new.read_exact(&mut answer).await.map(|_| answer)
    };
    let answered = tokio::time::timeout(Duration::from_secs(1), new).await;
    assert!(
        matches!(answered, Ok(Ok(answer)) if &answer == b"HTTP/1.1 200"),
        "a new caller waited {:?}",
        asked.elapsed()
    );
    drop(ahead);
}

/// The most one scene here sends, its bound on what may wait in the kernel's
/// buffers, which are every program's on the machine.
const MOST_SENT: usize = 64_000_000;

/// The start of a head on `client`'s connection, one byte of it in every
/// 33rd record and nothing in the rest: far under the longest head whatever
/// is sent of it, so that the server reads on for as long as it is sent.
fn head_in_small_records(client: ClientConnection, long: usize) -> Vec<u8> {
    let mut record = records(client);
    let mut wire = Vec::new();
    let begun = b"GET / HTTP/1.1\r\nx: "
        .iter()
        .chain(std::iter::repeat(&b'x'));
    for byte in begun.take(long) {
        wire.extend(record(ContentType::ApplicationData, &[*byte]));
        for _ in 0..32 {
            wire.extend(record(ContentType::ApplicationData, &[]));
        }
    }
    wire
}

/// Every place taken by callers that ask nothing, `SENDERS` of them, who
/// have waited longest, always with something of a head at the server's
/// socket: a new caller is answered within a second, its handshake inside
/// it, and before any of them has sent all it has to send.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoever_keeps_sending_a_head_gives_way() {
    let _alone = ONE_AT_A_TIME.lock().await;
    const PLACES: usize = 4;
    const SENDERS: usize = 1;
    const LONG: usize = 16_000;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new().route("/", get(|| async { "answered" }));
    let rules = Rules {
        first_head: Duration::from_secs(60),
        marks: true,
        ..RULES
    };
    let _dir = served_on(listener, app, PLACES, rules);
    let mut senders = Vec::new();
    for _ in 0..SENDERS {
        let (stream, client) = handshaken(addr).await.into_inner();
        senders.push((stream, head_in_small_records(client, LONG)));
    }
    let whole: usize = senders.iter().map(|(_, wire)| wire.len()).sum();
    assert!(whole <= MOST_SENT, "{whole} bytes");
    let mut silent = Vec::new();
    for _ in SENDERS..PLACES {
        silent.push(handshaken(addr).await);
    }
    let sent = Arc::new(AtomicUsize::new(0));
    let mut sending = tokio::task::JoinSet::new();
    for (mut stream, wire) in senders {
        let sent = sent.clone();
        sending.spawn(async move {
            for part in wire.chunks(16 * 1024) {
                if stream.write_all(part).await.is_err() {
                    return;
                }
                sent.fetch_add(part.len(), Ordering::SeqCst);
            }
            // All of it sent and its place not yet needed: it stays.
            std::future::pending::<()>().await;
        });
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let asked = Instant::now();
    let new = async {
        let mut new = handshaken(addr).await;
        let ask = b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n";
        new.write_all(ask).await.unwrap();
        let mut answer = [0; 12];
        new.read_exact(&mut answer).await.map(|_| answer)
    };
    let answered = tokio::time::timeout(Duration::from_secs(1), new).await;
    let (waited, sent) = (asked.elapsed(), sent.load(Ordering::SeqCst));
    println!("{answered:?} after {waited:?}, {sent} of {whole} bytes sent");
    assert!(
        matches!(answered, Ok(Ok(answer)) if &answer == b"HTTP/1.1 200") && sent < whole,
        "a new caller waited {waited:?}, {sent} of {whole} bytes sent"
    );
}

/// This side of a connection over a slow road: what the server answers its
/// hello with is seen `late`, and so its next flight leaves that much later.
/// The rest of the road is as fast as the machine's own.
struct Slow {
    stream: TcpStream,
    late: Pin<Box<tokio::time::Sleep>>,
}

impl AsyncRead for Slow {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if !self.late.is_elapsed() {
            std::task::ready!(self.late.as_mut().poll(cx));
        }
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Slow {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// How long a new connection over TLS is not closed for another.
const GREETED: Duration = Duration::from_millis(250);

/// A caller somebody vouched for asks on a new connection whose handshake
/// takes `late` more than the machine's own: how long its answer took, or
/// why it has none and after how long. One closed once it is [`GREETED`] old
/// (a busy machine may take that long over what `late` leaves of it) had
/// what the rule gives it: it asks again inside the same second, counted in
/// `again`. One closed before that is not answered.
async fn asks_over_a_slow_road(
    addr: SocketAddr,
    late: Duration,
    again: &mut usize,
) -> Result<Duration, String> {
    let asked = Instant::now();
    let once = || async {
        let stream = TcpStream::connect(addr).await?;
        let late = Box::pin(tokio::time::sleep(late));
        let name = ServerName::try_from("localhost").unwrap();
        let mut stream = client().connect(name, Slow { stream, late }).await?;
        stream.write_all(ASK_VOUCHED).await?;
        let ended = || io::Error::from(io::ErrorKind::UnexpectedEof);
        answer(&mut stream).await.ok_or_else(ended)
    };
    let answered = async {
        loop {
            let began = Instant::now();
            match once().await {
                Err(_) if began.elapsed() >= GREETED => *again += 1,
                came => return came,
            }
        }
    };
    let why = match tokio::time::timeout(Duration::from_secs(1), answered).await {
        Ok(Ok(_)) => return Ok(asked.elapsed()),
        Ok(Err(e)) => format!("{:?}", e.kind()),
        Err(_) => "nothing".to_string(),
    };
    Err(format!("{why} after {:?}", asked.elapsed()))
}

/// A caller nobody vouched for, near the server, over and over: a handshake,
/// and then, where it `asks`, its next request as soon as its last is
/// answered; one that does not sends nothing more. It connects again whenever
/// it is closed. `opened` counts its connections. It ends its own side at
/// once, so that no port of this machine waits on it.
async fn comes_again(addr: SocketAddr, asks: bool, opened: Arc<AtomicUsize>) {
    let client = client();
    loop {
        let Ok(stream) = TcpStream::connect(addr).await else {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
        };
        opened.fetch_add(1, Ordering::Relaxed);
        stream.set_zero_linger().unwrap();
        let name = ServerName::try_from("localhost").unwrap();
        let Ok(mut stream) = client.connect(name, stream).await else {
            continue;
        };
        if asks {
            while stream.write_all(ASK).await.is_ok() && answer(&mut stream).await.is_some() {}
        } else {
            let _ = stream.read(&mut [0; 16]).await;
        }
    }
}

/// How often the caller somebody vouched for asks in one scene.
const ASKS: usize = 12;
/// The most one of the callers below has outstanding, both ways together: a
/// handshake's flights, or one request and one short answer.
const OF_ONE: usize = 16 * 1024;

/// `strangers` callers nobody vouched for that come again, at `places`
/// places; and a caller somebody vouched for, on a new connection each time,
/// whose handshake is `late`: what came of each of its asks.
async fn asks_among(
    (strangers, places): (usize, usize),
    asks: bool,
    late: Duration,
) -> Vec<Result<Duration, String>> {
    assert!((strangers + 1) * OF_ONE <= MOST_SENT, "{strangers} callers");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let rules = Rules {
        marks: true,
        ..RULES
    };
    let _dir = served_on(listener, doors(), places, rules);
    let opened = Arc::new(AtomicUsize::new(0));
    let mut coming = tokio::task::JoinSet::new();
    for _ in 0..strangers {
        coming.spawn(comes_again(addr, asks, opened.clone()));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (mut came, mut again) = (Vec::new(), 0);
    for _ in 0..ASKS {
        came.push(asks_over_a_slow_road(addr, late, &mut again).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    coming.shutdown().await;
    let opened = opened.load(Ordering::Relaxed);
    println!(
        "{strangers} at {places} places, asking {asks}, {opened} connections, {late:?}, {again} asked again: {came:?}"
    );
    // Most are answered on their first.
    assert!(2 * again <= ASKS, "{again} asked again for {ASKS} asks");
    // Every one of them came, and some had to come again.
    assert!(opened > strangers, "{opened} connections of {strangers}");
    came
}

/// More callers that come again than there are places, whether they keep
/// asking or only shake hands: a caller somebody vouched for is answered
/// within a second, and on the first connection it is not too slow to ask
/// on, though its handshake takes longer than theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callers_that_come_again_keep_no_handshake_from_its_end() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let mut came = Vec::new();
    for late in [0, 20, 50, 200].map(Duration::from_millis) {
        came.push((true, late, asks_among((40, 16), true, late).await));
    }
    // Those that only shake hands leave the machine idle: at once.
    let mut idle = tokio::task::JoinSet::new();
    for late in [0, 50, 200].map(Duration::from_millis) {
        idle.spawn(async move { (false, late, asks_among((40, 16), false, late).await) });
    }
    came.extend(idle.join_all().await);
    let mut wrong = Vec::new();
    for (asks, late, came) in came {
        let kept_out = came.iter().filter(|came| came.is_err()).count();
        if kept_out > 0 {
            wrong.push(format!("asking {asks}, {late:?}: {kept_out} of {ASKS}"));
        }
    }
    assert!(wrong.is_empty(), "not answered: {wrong:#?}");
}
