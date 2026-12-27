//! Whom the wallet's layers admit, as the connection a request came on is
//! told (#753), and the callback's door, which judges its token before it
//! reads its body. Every request goes through the real router in process:
//! no port is bound, and no door asked here leaves the wallet.

use super::*;
use crate::serving::Open;
use crate::test_support::ONE_AT_A_TIME;
use axum::body::{Body, Bytes};
use bsv_wallet_toolbox::WalletStorageWriter;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tower::ServiceExt;

/// A wallet over a store in memory.
async fn wallet() -> WalletState {
    let storage = StorageSqlx::in_memory().await.unwrap();
    let key = bsv_sdk::primitives::PrivateKey::random();
    let identity = key.public_key().to_hex();
    storage.migrate("connections", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    let options = bsv_wallet_toolbox::ServicesOptions::mainnet();
    let services = Services::with_options(Chain::Main, options).unwrap();
    make_wallet_state(Wallet::new(Some(key), storage, services).await.unwrap())
}

/// The router with `listed.example` listed, under `config`.
fn router(wallet: WalletState, config: ServerConfig) -> Router {
    let listed = AllowedOrigins::parse("listed.example").unwrap();
    make_router_listing(wallet, config, HealOwed::default(), listed)
}

/// A request addressed to `localhost`, with `lines`.
fn asked(method: &str, path: &str, lines: &[(&str, &str)], body: impl Into<Body>) -> Request {
    let mut request = Request::builder().method(method).uri(path);
    if !lines.iter().any(|(name, _)| *name == "host") {
        request = request.header("host", "localhost");
    }
    for (name, value) in lines {
        request = request.header(*name, *value);
    }
    request.body(body.into()).unwrap()
}

/// Whether the layers said somebody vouched for `request`'s caller, to the
/// connection it came on, and the answer's status.
async fn said_vouched(app: &Router, mut request: Request) -> (bool, u16) {
    let open = Open::at_its_door();
    request.extensions_mut().insert(open.clone());
    let status = app.clone().oneshot(request).await.unwrap().status();
    (open.is_vouched(), status.as_u16())
}

const PROGRAM: (&str, &str) = ("originator", "tool.example");
const LISTED: (&str, &str) = ("origin", "http://listed.example");
const PAGE: (&str, &str) = ("origin", "http://page.example");
const CROSS_SITE: (&str, &str) = ("sec-fetch-site", "cross-site");
const PREFLIGHT: (&str, &str) = ("access-control-request-method", "POST");
const JSON: (&str, &str) = ("content-type", "application/json");

/// The connection is told of every caller the wallet admits and of no
/// other: with no bearer set, a program and a listed page; with one set,
/// its bearer's caller; at the callback's door, its token's.
#[tokio::test]
async fn the_connection_is_told_whom_the_wallet_admits() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let wallet = wallet().await;
    let app = router(wallet.clone(), ServerConfig::default());
    for (what, request, said) in [
        (
            "a program",
            asked("GET", "/getVersion", &[PROGRAM], ()),
            (true, 200),
        ),
        (
            "a listed page",
            asked("GET", "/getVersion", &[LISTED, CROSS_SITE], ()),
            (true, 200),
        ),
        (
            "a listed page's preflight",
            asked("OPTIONS", "/createAction", &[LISTED, PREFLIGHT], ()),
            (true, 200),
        ),
        (
            "a page not listed",
            asked("GET", "/getVersion", &[PAGE, CROSS_SITE], ()),
            (false, 403),
        ),
        (
            "its preflight",
            asked("OPTIONS", "/createAction", &[PAGE, PREFLIGHT], ()),
            (false, 403),
        ),
        (
            "a name the wallet is not called by",
            asked(
                "GET",
                "/getVersion",
                &[PROGRAM, ("host", "wallet.example")],
                (),
            ),
            (false, 403),
        ),
        (
            "the callback's door with no token set",
            asked("POST", "/arc-callback", &[JSON], "{}"),
            (false, 404),
        ),
    ] {
        assert_eq!(said_vouched(&app, request).await, said, "{what}");
    }

    let tokens = ServerConfig {
        auth_token: Some("token".into()),
        callback_token: Some("callback".into()),
        ..ServerConfig::default()
    };
    let app = router(wallet, tokens);
    let bearer = |token: &'static str| ("authorization", token);
    for (what, request, said) in [
        (
            "no bearer",
            asked("GET", "/getVersion", &[PROGRAM], ()),
            (false, 401),
        ),
        (
            "another's bearer",
            asked("GET", "/getVersion", &[PROGRAM, bearer("Bearer other")], ()),
            (false, 401),
        ),
        (
            "the bearer",
            asked("GET", "/getVersion", &[PROGRAM, bearer("Bearer token")], ()),
            (true, 200),
        ),
        (
            "the callback's door, another's token",
            asked(
                "POST",
                "/arc-callback",
                &[JSON, bearer("Bearer other")],
                "{",
            ),
            (false, 401),
        ),
        (
            "the callback's door, the wallet's bearer",
            asked(
                "POST",
                "/arc-callback",
                &[JSON, bearer("Bearer token")],
                "{",
            ),
            (false, 401),
        ),
        (
            "the callback's door, its token",
            asked(
                "POST",
                "/arc-callback",
                &[JSON, bearer("Bearer callback")],
                "{",
            ),
            (true, 400),
        ),
    ] {
        assert_eq!(said_vouched(&app, request).await, said, "{what}");
    }
}

/// A body whose caller never sends it.
struct NeverSent;

impl hyper::body::Body for NeverSent {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        Poll::Pending
    }
}

/// The callback's door judges its token before it reads its body: a caller
/// without the token is answered though the body it says is JSON never
/// comes, with a token set and with none.
#[tokio::test]
async fn the_callbacks_door_judges_its_token_before_it_reads_a_body() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let wallet = wallet().await;
    for (token, status) in [(Some("callback"), 401), (None, 404)] {
        let config = ServerConfig {
            callback_token: token.map(str::to_string),
            ..ServerConfig::default()
        };
        let app = router(wallet.clone(), config);
        let lines = [JSON, ("authorization", "Bearer other")];
        let request = asked("POST", "/arc-callback", &lines, Body::new(NeverSent));
        let answered = tokio::time::timeout(Duration::from_secs(2), app.oneshot(request));
        let answered = answered.await.expect("answered with no body read");
        assert_eq!(answered.unwrap().status().as_u16(), status, "{token:?}");
    }
}

/// Its own caller's body is read as before: one that says it is JSON has
/// its lone surrogate escapes rewritten, as at every other door, and one
/// that does not is read as sent.
#[tokio::test]
async fn the_callbacks_own_body_is_read_as_before() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let config = ServerConfig {
        callback_token: Some("callback".into()),
        ..ServerConfig::default()
    };
    let app = router(wallet().await, config);
    let lone = r#"{"txid":"\ud83d"}"#;
    for (kind, code) in [
        (JSON, "BAD_PAYLOAD"),
        (("content-type", "text/plain"), "BAD_JSON"),
    ] {
        let lines = [kind, ("authorization", "Bearer callback")];
        let request = asked("POST", "/arc-callback", &lines, lone);
        let answer = app.clone().oneshot(request).await.unwrap();
        assert_eq!(answer.status().as_u16(), 400, "{kind:?}");
        let body = axum::body::to_bytes(answer.into_body(), 4_096).await;
        let body: serde_json::Value = serde_json::from_slice(&body.unwrap()).unwrap();
        assert_eq!(body["code"], code, "{kind:?}: {body}");
    }
}

const RULES: crate::serving::Rules = crate::serving::Rules {
    who: "test",
    first_head: Duration::from_secs(60),
    idle: Duration::from_secs(60),
    marks: true,
    sends: None,
    age: None,
    stop: None,
};

/// What comes on a new connection to `addr` that sends `request`, until the
/// server closes it, or `None` when it does not `within`.
async fn answer_to(addr: SocketAddr, request: &str, within: Duration) -> Option<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut read = Vec::new();
    let ended = tokio::time::timeout(within, stream.read_to_end(&mut read)).await;
    // A connection dropped with bytes unread is a reset.
    ended.ok().map(|_| read)
}

/// A caller that sends its requests ahead, each refused before the byte it
/// says it will send is read, and takes no answer, waits on its caller as
/// one that asks nothing does: a caller the wallet admits has its place
/// within a second, at the gate's refusal of a page and of its preflight,
/// at the bearer's and at the callback's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_takes_no_answer_gives_way_whatever_it_sent_ahead() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let ahead = |first: &str, path: &str, lines: &str| {
        format!(
            "{first} {path} HTTP/1.1\r\nhost: localhost\r\n{lines}\
             expect: 100-continue\r\ncontent-length: 1\r\n\r\nx"
        )
    };
    let page = "origin: http://page.example\r\nsec-fetch-site: cross-site\r\n";
    let preflight = "origin: http://page.example\r\naccess-control-request-method: POST\r\n";
    let callback = "content-type: application/json\r\nauthorization: Bearer other\r\n";
    let mut wrong = Vec::new();
    for (what, token, sent) in [
        (
            "the gate's refusal",
            None,
            ahead("POST", "/createAction", page),
        ),
        (
            "the gate's refusal of a preflight",
            None,
            ahead("OPTIONS", "/createAction", preflight),
        ),
        (
            "the bearer's refusal",
            Some("token"),
            ahead("POST", "/createAction", ""),
        ),
        (
            "the callback's refusal",
            Some("token"),
            ahead("POST", "/arc-callback", callback),
        ),
    ] {
        let config = ServerConfig {
            auth_token: token.map(str::to_string),
            callback_token: Some("callback".into()),
            ..ServerConfig::default()
        };
        let app = router(wallet().await, config);
        let addr = crate::serving::tests::one_small_place(app, RULES);
        let (taking_nothing, read_whole) =
            crate::serving::tests::sends_ahead(addr, sent.as_bytes()).await;
        if let Some(sent) = read_whole {
            wrong.push(format!(
                "{what}: all {sent} bytes read with no answer taken"
            ));
        }
        let bearer = token.map_or_else(String::new, |t| format!("authorization: Bearer {t}\r\n"));
        let version = format!(
            "GET /getVersion HTTP/1.1\r\nhost: localhost\r\noriginator: tool.example\r\n\
             {bearer}connection: close\r\n\r\n"
        );
        let new = answer_to(addr, &version, Duration::from_secs(1)).await;
        if !new.is_some_and(|new| new.starts_with(b"HTTP/1.1 200 ")) {
            wrong.push(format!(
                "{what}: a caller the wallet admits was not answered within a second"
            ));
        }
        drop(taking_nothing);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Every one of sixteen places taken by a caller that takes no answer and
/// sends requests ahead, at the one route that answers a caller without the
/// bearer: once an answer of its cannot be written, what it sent behind it
/// ends its connection, with nobody asking for its place; and the bearer's own caller is answered on a
/// new connection within a second throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callers_that_take_no_answer_and_send_ahead_keep_nobody_out() {
    let _alone = ONE_AT_A_TIME.lock().await;
    use crate::serving::tests::{all_free_within, small_buffered, small_listener};
    use tokio::io::AsyncWriteExt;
    const PLACES: usize = 16;
    // What one of them sends at the most, and all of them together with what
    // they are answered: it waits in the kernel's buffers, which are every
    // program's on the machine.
    const AHEAD: usize = 1_500_000;
    const { assert!(PLACES * 2 * AHEAD < 64_000_000) };
    // Few requests and long answers: one repeats its request's `Origin`, and
    // is no longer than the request.
    let ahead: Arc<str> = format!(
        "OPTIONS /arc-callback HTTP/1.1\r\nhost: localhost\r\n\
         access-control-request-method: POST\r\norigin: http://page.example/{}\r\n\
         expect: 100-continue\r\ncontent-length: 1\r\n\r\nx",
        "a".repeat(7_000)
    )
    .into();
    let config = ServerConfig {
        auth_token: Some("token".into()),
        ..ServerConfig::default()
    };
    let app = router(wallet().await, config);
    let listener = small_listener();
    let addr = listener.local_addr().unwrap();
    let places = Arc::new(crate::serving::Places::new(PLACES, true));
    let serving = places.clone();
    tokio::spawn(async move {
        let stop = std::future::pending();
        crate::serving::serve(listener, app, (RULES, &serving), None, stop).await;
    });

    // Each has come before anybody else asks for a place.
    let mut taking = Vec::with_capacity(PLACES);
    for _ in 0..PLACES {
        taking.push(small_buffered().connect(addr).await.unwrap());
    }
    let mut sending = tokio::task::JoinSet::new();
    for mut stream in taking {
        let ahead = ahead.clone();
        sending.spawn(async move {
            let mut sent = 0;
            while sent + ahead.len() <= AHEAD {
                let wrote = stream.write_all(ahead.as_bytes());
                let wrote = tokio::time::timeout(Duration::from_millis(300), wrote).await;
                if !matches!(wrote, Ok(Ok(()))) {
                    break;
                }
                sent += ahead.len();
            }
            stream
        });
    }
    let version = "GET /getVersion HTTP/1.1\r\nhost: localhost\r\noriginator: tool.example\r\n\
                   authorization: Bearer token\r\nconnection: close\r\n\r\n";
    let mut longest = Duration::ZERO;
    let mut held = Vec::with_capacity(PLACES);
    // While they send, and once more when all have been ended.
    loop {
        let asked = std::time::Instant::now();
        let new = answer_to(addr, version, Duration::from_secs(1)).await;
        let waited = asked.elapsed();
        assert!(
            new.is_some_and(|new| new.starts_with(b"HTTP/1.1 200 ")),
            "not answered within a second ({waited:?})"
        );
        longest = longest.max(waited);
        if held.len() == PLACES {
            break;
        }
        held.push(sending.join_next().await.unwrap().unwrap());
    }
    let freed = all_free_within(&places, Duration::from_secs(1)).await;
    println!("every place free in {freed:?}; the longest wait {longest:?}");
    assert!(freed.is_some(), "one is still open with its caller silent");
}
