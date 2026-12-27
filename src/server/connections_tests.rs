//! Who gives way when every place is taken, whose clock runs, and whom the
//! wallet's layers admit, as the connection a call came on is told (#753).
//! The relay's tests hold the one loop to its other rules
//! (`relay/tests/bounds.rs`); `tests/held_connections.rs` plays them all
//! against the wallet as it is run.

use super::*;
use crate::server::owner_door_tests::wallet;
use crate::server::powers_tests::{answer, basket, held_listing, signature, until_open, PAGE};
use crate::serving::{Open, Rules};
use crate::store::origin_grants::{self as grants, Answer, Granting, Power, Reach};
use crate::test_support::ONE_AT_A_TIME;
use axum::body::Body;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tower::ServiceExt;

const RULES: Rules = Rules {
    who: "test",
    first_head: Duration::from_mins(1),
    idle: Duration::from_mins(1),
    marks: true,
    sends: None,
    age: None,
    stop: None,
};

/// `app` served under `rules` with one place, which gives way.
async fn one_place(app: Router, rules: Rules) -> SocketAddr {
    crate::serving::tests::served(app, 1, rules).await
}

async fn asking(addr: SocketAddr, request: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    stream
}

/// What comes until the server closes, or `None` when it does not `within`.
async fn read_out(mut stream: TcpStream, within: Duration) -> Option<Vec<u8>> {
    let mut read = Vec::new();
    let ended = tokio::time::timeout(within, stream.read_to_end(&mut read)).await;
    // A connection dropped with bytes unread is a reset.
    ended.ok().map(|_| read)
}

const VERSION: &str = "GET /getVersion HTTP/1.1\r\nhost: localhost\r\n\
                       origin: http://seed.example\r\nconnection: close\r\n\r\n";

/// A connection that asked nothing, one whose head is not whole, one idle
/// after its answer and one whose body a page is still sending each give
/// their place to a new caller.
#[tokio::test]
async fn whoever_waits_on_its_caller_gives_way() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (_dir, wallet) = wallet().await;
    let config = ServerConfig::admitting(["seed.example"]).unwrap();
    let addr = one_place(make_router(wallet, config), RULES).await;
    let sending = format!(
        "POST /createHmac HTTP/1.1\r\nhost: localhost\r\norigin: {PAGE}\r\n\
         content-type: application/json\r\ncontent-length: 99\r\n\r\n{{"
    );
    let idle = VERSION.replace("connection: close\r\n", "");
    for held in ["", "GET /getV", &idle, &sending] {
        let first = asking(addr, held).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let second = read_out(asking(addr, VERSION).await, Duration::from_secs(5)).await;
        let second = second.unwrap_or_else(|| panic!("{held:?} kept its place"));
        assert!(second.starts_with(b"HTTP/1.1 200 "), "{held:?}");
        let first = read_out(first, Duration::from_secs(1)).await;
        assert!(first.is_some(), "{held:?} is still open");
    }
}

/// A call held for the owner keeps its place: a new caller waits for it.
#[tokio::test]
async fn a_request_at_its_door_keeps_its_place() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (_dir, wallet) = wallet().await;
    let config = ServerConfig::admitting(["seed.example"]).unwrap();
    let app = make_router(wallet.clone(), config);
    let addr = one_place(app, RULES).await;
    let held = held_listing(addr, PAGE, "a basket");
    until_open(&wallet, 1).await;
    let second = tokio::spawn(read_out(
        asking(addr, VERSION).await,
        Duration::from_secs(5),
    ));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!held.is_finished() && !second.is_finished());
    held.abort();
    let second = second.await.unwrap().expect("served once there is a place");
    assert!(second.starts_with(b"HTTP/1.1 200 "));
}

/// An answer its caller takes slowly is written to its end, however long
/// past the idle time; one it stops taking is let go.
#[tokio::test]
async fn the_clock_runs_from_the_last_byte_taken() {
    let _alone = ONE_AT_A_TIME.lock().await;
    const LONG: usize = 24 * 1024 * 1024;
    let app = Router::new().route("/", get(|| async { vec![b'x'; LONG] }));
    let rules = Rules {
        idle: Duration::from_millis(600),
        ..RULES
    };
    let addr = one_place(app, rules).await;
    let request = "GET / HTTP/1.1\r\nhost: localhost\r\n\r\n";

    let mut slowly = asking(addr, request).await;
    let (began, mut read, mut part) = (std::time::Instant::now(), 0, vec![0; 1024 * 1024]);
    while read < LONG {
        let n = slowly.read(&mut part).await.unwrap();
        assert!(n > 0, "closed after {read} bytes");
        read += n;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(began.elapsed() > rules.idle * 2, "read too fast to tell");
    drop(slowly);

    let stopped = asking(addr, request).await;
    tokio::time::sleep(rules.idle * 3).await;
    let read = read_out(stopped, Duration::from_secs(5)).await;
    assert!(read.expect("still open").len() < LONG);
}

/// A caller that sends its requests ahead, each refused before the byte it
/// says it will send is read, and takes no answer, waits on its caller as
/// one that asks nothing does: a new caller has its place within a second,
/// at the gate's refusal, at the bearer's, and at a preflight's answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_takes_no_answer_gives_way_whatever_it_sent_ahead() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let ahead = |first: &str, lines: &str| {
        format!(
            "{first} /createAction HTTP/1.1\r\nhost: localhost\r\n{lines}\
             expect: 100-continue\r\ncontent-length: 1\r\n\r\nx"
        )
    };
    let preflight = format!("origin: {PAGE}\r\naccess-control-request-method: POST\r\n");
    let mut wrong = Vec::new();
    for (what, token, sent) in [
        ("the gate's refusal", None, ahead("POST", "")),
        ("the bearer's refusal", Some("token"), ahead("POST", "")),
        ("a preflight's answer", None, ahead("OPTIONS", &preflight)),
    ] {
        let (_dir, wallet) = wallet().await;
        let config = ServerConfig {
            auth_token: token.map(str::to_string),
            ..ServerConfig::admitting(["seed.example"]).unwrap()
        };
        let app = make_router(wallet, config);
        let addr = crate::serving::tests::one_small_place(app, RULES);
        let (taking_nothing, read_whole) =
            crate::serving::tests::sends_ahead(addr, sent.as_bytes()).await;
        if let Some(sent) = read_whole {
            wrong.push(format!(
                "{what}: all {sent} bytes read with no answer taken"
            ));
        }
        let bearer = token.map_or_else(String::new, |t| format!("authorization: Bearer {t}\r\n"));
        let version = VERSION.replace(
            "connection: close\r\n",
            &format!("{bearer}connection: close\r\n"),
        );
        let new = read_out(asking(addr, &version).await, Duration::from_secs(1)).await;
        if !new.is_some_and(|new| new.starts_with(b"HTTP/1.1 200 ")) {
            wrong.push(format!(
                "{what}: a new caller was not answered within a second"
            ));
        }
        drop(taking_nothing);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

const SEEDED: &str = "http://seed.example";
const GRANTED: &str = "http://granted.example";
const REVOKED: &str = "http://revoked.example";

/// A call to a loopback `Host` with `lines`, its body JSON where it has one.
fn asked(method: &str, path: &str, lines: &[(&str, &str)], body: Option<Value>) -> Request {
    let mut request = Request::builder().method(method).uri(path);
    if !lines.iter().any(|(name, _)| *name == "host") {
        request = request.header("host", "127.0.0.1:3322");
    }
    for (name, value) in lines {
        request = request.header(*name, *value);
    }
    match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap()
}

/// Whether the layers said to `request`'s connection that they admit its
/// caller, and the answer's status.
async fn told(app: &Router, mut request: Request) -> (bool, u16) {
    let open = Open::at_its_door();
    request.extensions_mut().insert(open.clone());
    let status = app.clone().oneshot(request).await.unwrap().status();
    (open.is_vouched(), status.as_u16())
}

/// `originator`'s live grant of the basket `name`.
async fn grant(wallet: &WalletState, originator: &str, name: &str) {
    let granting = Granting {
        originator,
        power: &Power::basket(name).unwrap(),
        amount: None,
        expiry: 0,
    };
    let now = owner_door::now().unwrap();
    grants::grant(wallet.storage(), &granting, now)
        .await
        .unwrap();
}

async fn each_is_told(app: &Router, callers: Vec<(&str, Request, (bool, u16))>) {
    for (what, request, said) in callers {
        assert_eq!(told(app, request).await, said, "{what}");
    }
}

/// The connection is told of every caller a layer of the wallet admits and
/// of no other: with no bearer set, a listed page, the owner at a route of
/// its own and at a host route, and a page whose call the owner's grants
/// admit.
#[tokio::test]
async fn the_connection_is_told_whom_the_wallet_admits() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (_dir, wallet) = wallet().await;
    grant(&wallet, "granted.example", "a basket").await;
    grant(&wallet, "revoked.example", "a basket").await;
    let now = owner_door::now().unwrap();
    grants::revoke(wallet.storage(), "revoked.example", &Reach::Every, now)
        .await
        .unwrap();
    let app = make_router(wallet, ServerConfig::admitting(["seed.example"]).unwrap());
    let from = |origin| [("origin", origin)];
    let get = |lines: &[(&str, &str)], path: &str| asked("GET", path, lines, None);
    let post = |lines: &[(&str, &str)], path: &str, body| asked("POST", path, lines, Some(body));
    let preflight = |origin| {
        let lines = [
            ("origin", origin),
            ("access-control-request-method", "POST"),
        ];
        asked("OPTIONS", "/createAction", &lines, None)
    };
    let (yes, no) = (true, false);
    let listing = || basket("a basket");
    each_is_told(
        &app,
        vec![
            (
                "a listed page",
                get(&from(SEEDED), "/getVersion"),
                (yes, 200),
            ),
            (
                "a listed page's body",
                post(&from(SEEDED), "/createHmac", json!({})),
                (yes, 400),
            ),
            (
                "a listed page at a host route",
                get(&from(SEEDED), "/health"),
                (yes, 200),
            ),
            ("the owner", get(&[], "/origins"), (yes, 200)),
            ("the owner at a host route", get(&[], "/health"), (yes, 200)),
            (
                "the owner's body at a host route",
                post(&[], "/permission-audit/reset", json!({})),
                (yes, 200),
            ),
            (
                "a page at the door of its grant",
                post(&from(GRANTED), "/listOutputs", listing()),
                (yes, 200),
            ),
            (
                "that page at an open door",
                get(&from(GRANTED), "/getVersion"),
                (no, 200),
            ),
            (
                "a page whose grant is revoked",
                post(&from(REVOKED), "/listOutputs", listing()),
                (no, 400),
            ),
            (
                "a page at an open door",
                get(&from(PAGE), "/getVersion"),
                (no, 200),
            ),
            (
                "a page at level 0",
                post(&from(PAGE), "/createSignature", signature("open gate", 0)),
                (no, 200),
            ),
            (
                "a page's body its door refuses",
                post(&from(PAGE), "/listOutputs", json!({})),
                (no, 400),
            ),
            ("a page's preflight", preflight(PAGE), (no, 200)),
            ("a listed page's preflight", preflight(SEEDED), (no, 200)),
            (
                "a page at the owner's route",
                get(&from(PAGE), "/origins"),
                (no, 403),
            ),
            (
                "a page at a host route",
                get(&from(PAGE), "/health"),
                (no, 400),
            ),
            (
                "a page at no route",
                get(&from(PAGE), "/nothing"),
                (no, 404),
            ),
            ("a call with no origin", get(&[], "/getVersion"), (no, 400)),
            (
                "the owner's route by another name",
                get(&[("host", "wallet.example")], "/origins"),
                (no, 403),
            ),
            (
                "the callback's door with no token set",
                post(&[], "/arc-callback", json!({})),
                (no, 404),
            ),
        ],
    )
    .await;
}

/// The same with a bearer and a callback's token set: the bearer's caller,
/// and at the callback's door its token's.
#[tokio::test]
async fn the_connection_is_told_whom_a_token_admits() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (_dir, wallet) = wallet().await;
    let config = ServerConfig {
        auth_token: Some("token".into()),
        callback_token: Some("callback".into()),
        ..ServerConfig::admitting(["seed.example"]).unwrap()
    };
    let app = make_router(wallet, config);
    let get = |origin: Option<&str>, path: &str, bearer: Option<&str>| {
        let origin = origin.map(|origin| ("origin", origin));
        let bearer = bearer.map(|bearer| ("authorization", bearer));
        let lines: Vec<_> = origin.into_iter().chain(bearer).collect();
        asked("GET", path, &lines, None)
    };
    let callback = |token| {
        let lines = [("authorization", token)];
        asked("POST", "/arc-callback", &lines, Some(json!({})))
    };
    let (yes, no) = (true, false);
    let (right, wrong) = (Some("Bearer token"), Some("Bearer other"));
    each_is_told(
        &app,
        vec![
            (
                "no bearer",
                get(Some(SEEDED), "/getVersion", None),
                (no, 401),
            ),
            (
                "another's bearer",
                get(Some(SEEDED), "/getVersion", wrong),
                (no, 401),
            ),
            (
                "the bearer",
                get(Some(SEEDED), "/getVersion", right),
                (yes, 200),
            ),
            (
                "a page with the bearer",
                get(Some(PAGE), "/getVersion", right),
                (yes, 200),
            ),
            (
                "the owner without it",
                get(None, "/origins", None),
                (no, 401),
            ),
            (
                "the owner with it",
                get(None, "/origins", right),
                (yes, 200),
            ),
            (
                "the callback, another's token",
                callback("Bearer other"),
                (no, 401),
            ),
            (
                "the callback, the wallet's bearer",
                callback("Bearer token"),
                (no, 401),
            ),
            (
                "the callback, its token",
                callback("Bearer callback"),
                (yes, 400),
            ),
        ],
    )
    .await;
}

/// A call held for the owner is told to its connection once the owner has
/// said yes to it, before its door answers, and never where the owner says
/// no.
#[tokio::test]
async fn a_held_call_is_told_by_the_owners_yes() {
    let _alone = ONE_AT_A_TIME.lock().await;
    for (word, said) in [(Answer::Grant, (true, 200)), (Answer::Deny, (false, 400))] {
        let (_dir, wallet) = wallet().await;
        let app = make_router(wallet.clone(), ServerConfig::default());
        let open = Open::at_its_door();
        let lines = [("origin", PAGE)];
        let mut call = asked("POST", "/listOutputs", &lines, Some(basket("a basket")));
        call.extensions_mut().insert(open.clone());
        let held = tokio::spawn(app.oneshot(call));
        let row = until_open(&wallet, 1).await[0].pending_id;
        assert!(!open.is_vouched(), "held: the owner has not answered");
        answer(&wallet, row, word).await;
        let status = held.await.unwrap().unwrap().status().as_u16();
        assert_eq!((open.is_vouched(), status), said, "{word:?}");
    }
}

/// A page's spend is told to its connection where the owner's ceiling admits
/// it, before anything of it is built, and past the ceiling once the owner
/// admits that one call; never where the owner refuses it. The wallet holds
/// no coin, so an admitted one is refused for that.
#[tokio::test]
async fn a_spend_is_told_by_the_ceiling_or_the_owners_yes() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (_dir, wallet) = wallet().await;
    let granting = Granting {
        originator: "granted.example",
        power: &Power::Spending,
        amount: Some(1_000),
        expiry: 0,
    };
    let now = owner_door::now().unwrap();
    grants::grant(wallet.storage(), &granting, now)
        .await
        .unwrap();
    let app = make_router(wallet.clone(), ServerConfig::default());
    let spend = |satoshis: u64| {
        let output = json!({
            "lockingScript": "51",
            "satoshis": satoshis,
            "outputDescription": "a payment",
        });
        let body = json!({ "description": "a payment", "outputs": [output] });
        asked("POST", "/createAction", &[("origin", GRANTED)], Some(body))
    };
    assert_eq!(
        told(&app, spend(1_000)).await,
        (true, 402),
        "at the ceiling"
    );
    for (word, said) in [(Answer::Once, (true, 402)), (Answer::Deny, (false, 400))] {
        let open = Open::at_its_door();
        let mut call = spend(1_001);
        call.extensions_mut().insert(open.clone());
        let held = tokio::spawn(app.clone().oneshot(call));
        let row = until_open(&wallet, 1).await[0].pending_id;
        assert!(!open.is_vouched(), "held: the owner has not answered");
        answer(&wallet, row, word).await;
        let status = held.await.unwrap().unwrap().status().as_u16();
        assert_eq!((open.is_vouched(), status), said, "{word:?}");
    }
}

/// Every one of sixteen places taken by a caller that takes no answer and
/// sends requests ahead: once an answer of its cannot be written, what it
/// sent behind it ends its connection, with nobody asking for its place;
/// and the bearer's own caller is answered on a new connection within a
/// second throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callers_that_take_no_answer_and_send_ahead_keep_nobody_out() {
    let _alone = ONE_AT_A_TIME.lock().await;
    use crate::serving::tests::{all_free_within, small_buffered, small_listener};
    const PLACES: usize = 16;
    // What one of them sends at the most, and all of them together with what
    // they are answered: it waits in the kernel's buffers, which are every
    // program's on the machine.
    const AHEAD: usize = 1_500_000;
    const { assert!(PLACES * 2 * AHEAD < 64_000_000) };
    // Few requests and long answers: one repeats its request's `Origin`, and
    // is no longer than the request.
    let ahead: Arc<str> = format!(
        "OPTIONS /createAction HTTP/1.1\r\nhost: localhost\r\n\
         access-control-request-method: POST\r\norigin: http://page.example/{}\r\n\
         expect: 100-continue\r\ncontent-length: 1\r\n\r\nx",
        "a".repeat(7_000)
    )
    .into();
    let (_dir, wallet) = wallet().await;
    let config = ServerConfig {
        auth_token: Some("token".into()),
        ..ServerConfig::admitting(["seed.example"]).unwrap()
    };
    let app = make_router(wallet, config);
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
    let bearer = "authorization: Bearer token\r\nconnection: close\r\n";
    let version = VERSION.replace("connection: close\r\n", bearer);
    let mut longest = Duration::ZERO;
    let mut held = Vec::with_capacity(PLACES);
    // While they send, and once more when all have been ended.
    loop {
        let since = std::time::Instant::now();
        let new = read_out(asking(addr, &version).await, Duration::from_secs(1)).await;
        let waited = since.elapsed();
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
