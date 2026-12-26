//! The caller is judged first, then what it sent is read, and nothing is
//! built of a body before it is bounded (#753). "Not parsed" is
//! `json_body::parses`' count: each test's router runs on the test's thread.

use super::handlers::json_body::parses;
use super::owner_door_tests::wallet;
use super::powers_tests::{listed, open_rows, serve_at, until_open, PAGE};
use super::*;
use crate::store::origin_grants::{self as grants, Granting, Power, Reach};
use axum::body::{Body, Bytes};
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:3322";
const SEEDED: &str = "http://seed.example";
const DENIED: &str = r#"{"code":"ERR_PERMISSION_DENIED","message":"The user has denied the request for permission."}"#;
const DEEP: &str = r#"{"code":"VALIDATION_ERROR","message":"Failed to parse the request body as JSON: nested deeper than 64 levels"}"#;
const LONG: &str = r#"{"code":"TOO_LARGE","message":"payload too large"}"#;
const NO_BEARER: &str = r#"{"code":"UNAUTHORIZED","message":"Invalid or missing bearer token"}"#;
const NO_CALLBACK_TOKEN: &str =
    r#"{"code":"UNAUTHORIZED","message":"invalid or missing callback token"}"#;

/// The doors whose power no body changes.
const FIXED: [&str; 3] = [
    "/listCertificates",
    "/discoverByIdentityKey",
    "/discoverByAttributes",
];

/// The 28 doors.
const DOORS: [&str; 28] = [
    "/isAuthenticated",
    "/waitForAuthentication",
    "/getHeight",
    "/getNetwork",
    "/getVersion",
    "/getHeaderForHeight",
    "/getPublicKey",
    "/createSignature",
    "/verifySignature",
    "/encrypt",
    "/decrypt",
    "/createHmac",
    "/verifyHmac",
    "/createAction",
    "/signAction",
    "/abortAction",
    "/internalizeAction",
    "/listActions",
    "/listOutputs",
    "/relinquishOutput",
    "/acquireCertificate",
    "/listCertificates",
    "/proveCertificate",
    "/relinquishCertificate",
    "/discoverByIdentityKey",
    "/discoverByAttributes",
    "/revealCounterpartyKeyLinkage",
    "/revealSpecificKeyLinkage",
];

fn config() -> ServerConfig {
    ServerConfig {
        callback_token: Some("callback-test".into()),
        ..ServerConfig::admitting(["seed.example"]).unwrap()
    }
}

/// `inner`'s object with one more member, the whole nested `levels` deep.
fn nested(inner: &str, levels: usize) -> String {
    let (open, close) = ("[".repeat(levels - 1), "]".repeat(levels - 1));
    let comma = if inner.is_empty() { "" } else { "," };
    format!(r#"{{{inner}{comma}"nest":{open}{close}}}"#)
}

/// A body one byte over the doors' cap.
fn too_long() -> Bytes {
    vec![b' '; BODY_CAP + 1].into()
}

fn call(path: &str, headers: &[(&str, &str)], body: impl Into<Body>) -> Request {
    let request = Request::post(path)
        .header("host", HOST)
        .header("content-type", "application/json");
    let request = headers.iter().fold(request, |r, (k, v)| r.header(*k, *v));
    request.body(body.into()).unwrap()
}

/// The answer, its bytes, and how many times a body was parsed for it.
async fn answered(app: &Router, request: Request) -> (u16, String, usize) {
    parses::taken();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    (status, text, parses::taken())
}

/// `originator`'s row for the level-1 protocol `name`, granted then revoked.
async fn revoke(wallet: &WalletState, originator: &str, name: &str) {
    let power = Power::protocol(false, 1, name, None).unwrap();
    let granting = Granting {
        originator,
        power: &power,
        amount: None,
        expiry: 0,
    };
    let now = owner_door::now().unwrap();
    let storage = wallet.storage();
    grants::grant(storage, &granting, now).await.unwrap();
    let rows = grants::revoke(storage, originator, &Reach::Every, now)
        .await
        .unwrap();
    assert!(!rows.is_empty());
}

async fn revoke_fixed(wallet: &WalletState, originator: &str) {
    revoke(wallet, originator, powers::CERTIFICATE_LIST).await;
    revoke(wallet, originator, powers::IDENTITY_RESOLUTION).await;
}

/// A revoked row at a door whose power no body changes is the denial
/// whatever the body is, and the body is not parsed.
#[tokio::test]
async fn a_revoked_origin_is_refused_with_its_body_unparsed() {
    let (_dir, wallet) = wallet().await;
    revoke_fixed(&wallet, "page.example").await;
    let app = make_router(wallet.clone(), config());
    let mut wrong = Vec::new();
    for door in FIXED {
        for (what, body) in [
            ("not JSON", Bytes::from_static(b"not json")),
            ("too deep", nested("", 65).into()),
            ("too long", too_long()),
            ("well formed", Bytes::from_static(b"{}")),
        ] {
            let read = answered(&app, call(door, &[("origin", PAGE)], body)).await;
            if read != (400, DENIED.to_string(), 0) {
                wrong.push((door, what, read));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(open_rows(&wallet).await.is_empty(), "no prompt is written");
}

/// The denial from the headers is the door's own power's: a row revoked for
/// another power refuses nothing here, the seed is asked nothing, and a
/// method the door does not answer is the router's 405.
#[tokio::test]
async fn only_the_doors_own_revoked_power_refuses_it() {
    let (_dir, wallet) = wallet().await;
    revoke(&wallet, "page.example", powers::CERTIFICATE_LIST).await;
    revoke_fixed(&wallet, "seed.example").await;
    let app = make_router(wallet, config());
    let page = [("origin", PAGE)];
    let other = answered(&app, call(FIXED[1], &page, "not json")).await;
    assert!(other.1.contains("VALIDATION_ERROR"), "{other:?}");
    assert!(other.2 > 0, "its body is read: {other:?}");
    let seeded = answered(&app, call(FIXED[0], &[("origin", SEEDED)], "not json")).await;
    assert!(seeded.1.contains("VALIDATION_ERROR"), "{seeded:?}");
    let mut get = call(FIXED[0], &page, "");
    *get.method_mut() = axum::http::Method::GET;
    assert_eq!(answered(&app, get).await.0, 405);
}

/// A body nested 65 deep is refused as not JSON at every door and to every
/// caller, nothing parsed and no prompt written: a page with no grant, the
/// seed, and the owner at the host routes and the owner's own.
#[tokio::test]
async fn a_body_nested_past_64_is_refused_at_every_door_unparsed() {
    let (_dir, wallet) = wallet().await;
    let app = make_router(wallet.clone(), config());
    let page = [("origin", PAGE)];
    let seed = [("origin", SEEDED)];
    let pages = DOORS
        .iter()
        .flat_map(|d| [(*d, &page[..]), (*d, &seed[..])]);
    let owners = [
        "/permission-audit/reset",
        "/origins/answer",
        "/origins/grant",
        "/origins/revoke",
    ];
    let mut wrong = Vec::new();
    for (door, headers) in pages.chain(owners.map(|d| (d, &[][..]))) {
        let read = answered(&app, call(door, headers, nested("", 65))).await;
        if read != (400, DEEP.to_string(), 0) {
            wrong.push((door, headers, read));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let rows = listed(wallet.storage(), true).await;
    assert!(rows.pending.is_empty(), "no prompt is written");
}

/// A body nested 64 deep is read as before: the call is held on its prompt.
#[tokio::test]
async fn a_body_nested_64_is_held_on_its_prompt() {
    let (_dir, wallet) = wallet().await;
    let app = make_router(wallet.clone(), config());
    let body = nested(r#""basket":"todo items""#, 64);
    let request = call("/listOutputs", &[("origin", PAGE)], body);
    let held = tokio::spawn(app.oneshot(request));
    let rows = until_open(&wallet, 1).await;
    assert_eq!(rows[0].originator, "page.example");
    assert!(!held.is_finished());
    held.abort();
}

/// A body one byte past the cap is 413, as before, and not parsed.
#[tokio::test]
async fn a_body_past_the_cap_is_refused_unparsed() {
    let (_dir, wallet) = wallet().await;
    let app = make_router(wallet, config());
    for origin in [PAGE, SEEDED] {
        let read = answered(&app, call("/encrypt", &[("origin", origin)], too_long())).await;
        assert_eq!(read, (413, LONG.to_string(), 0), "{origin}");
    }
}

/// The callback's token is judged before its body is read; an accepted
/// callback nested past 64 is the callback's refusal of a body that is not
/// JSON, unparsed; one with a lone surrogate is cleaned as before.
#[tokio::test]
async fn a_callback_is_judged_by_its_token_then_bounded() {
    let (_dir, wallet) = wallet().await;
    let app = make_router(wallet, config());
    let wrong = [("x-callbacktoken", "wrong")];
    for body in [Bytes::from_static(b"not json"), too_long()] {
        let read = answered(&app, call("/arc-callback", &wrong, body)).await;
        assert_eq!(read, (401, NO_CALLBACK_TOKEN.to_string(), 0));
    }
    let right = [("x-callbacktoken", "callback-test")];
    let deep = answered(&app, call("/arc-callback", &right, nested("", 65))).await;
    let refusal = DEEP.replace("VALIDATION_ERROR", "BAD_JSON");
    assert_eq!(deep, (400, refusal, 0));
    let long = vec![b' '; CALLBACK_CAP + 1];
    let long = answered(&app, call("/arc-callback", &right, long)).await;
    assert_eq!(long, (413, LONG.to_string(), 0));
    let cleaned = call("/arc-callback", &right, r#"{"note":"\ud83d"}"#);
    let cleaned = answered(&app, cleaned).await;
    assert!(cleaned.1.contains("BAD_PAYLOAD"), "{cleaned:?}");
}

/// A caller at `door` that announces a body and sends none of it: what it
/// reads until the server closes, `None` when nothing came in ten seconds.
async fn read_with_the_body_unsent(addr: SocketAddr, door: &str, header: &str) -> Option<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let head = format!(
        "POST {door} HTTP/1.1\r\nhost: {addr}\r\n{header}\r\n\
         content-type: application/json\r\ncontent-length: 40000000\r\n\r\n"
    );
    let mut caller = tokio::net::TcpStream::connect(addr).await.unwrap();
    caller.write_all(head.as_bytes()).await.unwrap();
    let mut read = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), caller.read_to_end(&mut read))
        .await
        .ok()?
        .unwrap();
    Some(String::from_utf8(read).unwrap())
}

/// On the served socket, each caller its headers refuse is answered while
/// its body is unsent.
#[tokio::test]
async fn a_caller_its_headers_refuse_is_answered_while_its_body_is_unsent() {
    let (_dir, wallet) = wallet().await;
    revoke_fixed(&wallet, "page.example").await;
    let locked = ServerConfig {
        auth_token: Some("bearer-test".into()),
        ..config()
    };
    let open = serve_at(&wallet, config()).await;
    let locked = serve_at(&wallet, locked).await;
    let page = "origin: http://page.example";
    let no_origin = r#"{"code":"VALIDATION_ERROR","message":"Origin header is required"}"#;
    let callers = [
        (locked, "/createAction", page, 401, NO_BEARER),
        (locked, "/origins/grant", "x-owner: 1", 401, NO_BEARER),
        (
            open,
            "/arc-callback",
            "x-callbacktoken: wrong",
            401,
            NO_CALLBACK_TOKEN,
        ),
        (open, "/encrypt", "x-none: 1", 400, no_origin),
        (open, "/permission-audit/reset", page, 400, DENIED),
        (open, FIXED[0], page, 400, DENIED),
        (open, FIXED[1], page, 400, DENIED),
        (open, FIXED[2], page, 400, DENIED),
    ];
    let asked = callers.map(|(addr, door, header, status, refusal)| {
        let read = tokio::spawn(read_with_the_body_unsent(addr, door, header));
        (door, status, refusal, read)
    });
    let mut unanswered = Vec::new();
    for (door, status, refusal, read) in asked {
        let read = read.await.unwrap();
        let refused = read.as_deref().is_some_and(|text| {
            text.starts_with(&format!("HTTP/1.1 {status} ")) && text.ends_with(refusal)
        });
        if !refused {
            unanswered.push((door, read));
        }
    }
    assert!(unanswered.is_empty(), "{unanswered:#?}");
}
