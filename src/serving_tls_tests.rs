//! The end of a connection over TLS (#753): the last answer of a caller
//! somebody vouched for is followed by the close record, which says that it
//! is the end and no road cut short. Loopback only.

use super::tests::{
    answer, body_of, doors, told_once_it_has_come, unread, unread_ask, vouched_for,
    ASK_LONG_VOUCHED, ASK_VOUCHED, LONG, NO_GREETING, RULES, UNREAD,
};
use super::*;
use crate::server::connections::tls;
use crate::test_support::tls::{certificate, client};
use crate::test_support::ONE_AT_A_TIME;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::ServerName;

/// The close record's length on the wire: no answer here has a record of it.
const CLOSE_RECORD: usize = 24;
/// How long the socket has no room for the close record where it is filled.
const NO_ROOM: Duration = Duration::from_millis(100);

/// A connection's socket whose send buffer the last answer has filled to its
/// last byte: the close record finds no room in it at first, and has it once
/// the caller has taken some.
struct Filled {
    socket: Socket,
    no_room: Duration,
    room: Option<Pin<Box<tokio::time::Sleep>>>,
}

impl Filled {
    fn has_room(&mut self, cx: &mut Context<'_>, length: usize) -> Poll<()> {
        if length != CLOSE_RECORD || self.no_room.is_zero() {
            return Poll::Ready(());
        }
        let no_room = self.no_room;
        let room = self
            .room
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(no_room)));
        if room.is_elapsed() {
            return Poll::Ready(());
        }
        room.as_mut().poll(cx)
    }
}

impl AsyncRead for Filled {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(cx, buf)
    }
}

impl AsyncWrite for Filled {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        std::task::ready!(self.has_room(cx, buf.len()));
        Pin::new(&mut self.socket).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

/// A caller's connection to `router`, in the one place of the places beside
/// it, the server's side of it [`Filled`] for `no_room` as it closes.
async fn connected(
    router: Router,
    no_room: Duration,
    rules: Rules,
) -> (TlsStream<TcpStream>, Arc<Places>) {
    let dir = tempfile::TempDir::new().unwrap();
    let (cert_path, key_path) = certificate(dir.path());
    let of = crate::server::TlsConfig {
        cert_path,
        key_path,
    };
    let tls = tls(&of).expect("the certificate made a moment ago");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let places = Arc::new(Places::new(1, true));
    let of = places.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let place = of.place(&rules, NO_GREETING).await;
        let socket = Socket(Arc::new(Mutex::new(stream)));
        let filled = Filled {
            socket: socket.clone(),
            no_room,
            room: None,
        };
        let stream = tls.accept(filled).await.unwrap();
        let (_stop, closing) = watch::channel(false);
        requests(stream, &socket, router, rules, closing, &place.open).await;
    });
    let stream = TcpStream::connect(addr).await.unwrap();
    let name = ServerName::try_from("localhost").unwrap();
    let mut stream = client().connect(name, stream).await.unwrap();
    // Its first answer: it is idle from here on.
    stream.write_all(ASK_VOUCHED).await.unwrap();
    assert!(answer(&mut stream).await.is_some());
    tokio::time::sleep(Duration::from_millis(20)).await;
    (stream, places)
}

/// What `stream`'s caller has taken by its end, a part at a time and late,
/// and how it ended: `Ok` at the close record alone.
async fn taken_to_its_end(stream: &mut TlsStream<TcpStream>) -> (Vec<u8>, io::Result<()>) {
    let (mut read, mut late, mut part) = (Vec::new(), 0, vec![0; 64 * 1024]);
    loop {
        match stream.read(&mut part).await {
            Ok(0) => return (read, Ok(())),
            Ok(n) => read.extend_from_slice(&part[..n]),
            Err(e) => return (read, Err(e)),
        }
        if read.len() >= late {
            tokio::time::sleep(Duration::from_millis(1)).await;
            late = read.len() + 256 * 1024;
        }
    }
}

/// What a caller somebody vouched for sends for its last answer.
fn asks_for_the_last() -> Vec<(String, Vec<u8>, usize)> {
    let close = [
        &ASK_LONG_VOUCHED[..ASK_LONG_VOUCHED.len() - 2],
        b"connection: close\r\n\r\n",
    ];
    let mut asks = vec![
        ("one request".into(), ASK_LONG_VOUCHED.to_vec(), LONG),
        ("more behind it".into(), ASK_LONG_VOUCHED.repeat(401), LONG),
        ("one it says is the last".into(), close.concat(), LONG),
    ];
    let turn_long = "#2answered".len() + 20_000;
    for body in UNREAD {
        let ask = unread_ask("/turn/long", body);
        asks.push((format!("a body not read, {body:?}"), ask, turn_long));
    }
    asks
}

/// The last answer of a caller somebody vouched for comes whole and is
/// followed by the close record, whether the socket has room for it when the
/// answer is written or not: where the connection was told before that request
/// was read, and where it closes for its caller's word and is told as it
/// does. Its place is free as soon as it has closed, whatever it had sent on
/// and whatever its door left unread.
#[tokio::test]
async fn the_last_answer_over_tls_is_followed_by_the_close_record() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let mut wrong = Vec::new();
    for (told_first, no_room) in [
        (true, NO_ROOM),
        (true, Duration::ZERO),
        (false, NO_ROOM),
        (false, Duration::ZERO),
    ] {
        for (what, ask, long) in asks_for_the_last() {
            // One not told closes only for its caller's word.
            if told_first || what == "one it says is the last" {
                let said = format!("told first {told_first}, no room {no_room:?}, {what}");
                let came = the_last_of(told_first, no_room, &ask, long).await;
                println!("{said}: {came:?}");
                if came.is_err() {
                    wrong.push(format!("{said}: {came:?}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What came of `ask`, the last request of a connection, answered with `long`
/// bytes: `Ok` where all of them did and its end was said.
async fn the_last_of(
    told_first: bool,
    no_room: Duration,
    ask: &[u8],
    long: usize,
) -> Result<(), String> {
    let router = if long == LONG {
        doors()
    } else {
        unread(&Arc::default())
    };
    let (mut stream, places) = connected(vouched_for(router), no_room, RULES).await;
    // Written to a socket with room: nothing else runs meanwhile.
    stream.write_all(ask).await.unwrap();
    stream.flush().await.unwrap();
    if told_first {
        told_once_it_has_come(&places);
    }
    // Somebody needs its place from then on, who looks again as often as
    // whoever told it would.
    let next = tokio::spawn(async move {
        tokio::time::sleep(LOOK_AGAIN).await;
        drop(places.place(&RULES, NO_GREETING).await);
    });
    let (read, ended) = taken_to_its_end(&mut stream).await;
    let came = body_of(&read);
    ended.map_err(|e| format!("{came:?} bytes, then {:?}", e.kind()))?;
    let given = tokio::time::timeout(Duration::from_secs(1), next).await;
    given
        .map_err(|_| "its place was not given".to_string())?
        .unwrap();
    if came != Some(long) {
        return Err(format!("{came:?} bytes of {long}"));
    }
    Ok(())
}

/// A connection that cannot close behind such an answer keeps its place no
/// longer than its idle clock from the answer's last byte, whoever needs it.
#[tokio::test]
async fn a_close_that_finds_no_room_ends_at_the_idle_clock() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let rules = Rules {
        idle: Duration::from_secs(1),
        ..RULES
    };
    let (mut stream, places) = connected(vouched_for(doors()), RULES.idle, rules).await;
    stream.write_all(ASK_VOUCHED).await.unwrap();
    stream.flush().await.unwrap();
    told_once_it_has_come(&places);
    assert!(answer(&mut stream).await.is_some());
    let since = std::time::Instant::now();
    let given = tokio::time::timeout(rules.idle * 3, places.place(&rules, NO_GREETING)).await;
    let waited = since.elapsed();
    assert!(given.is_ok(), "still open after {waited:?}");
    assert!(waited > rules.idle / 2, "ended after {waited:?}");
}
