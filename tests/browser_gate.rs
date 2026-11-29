//! A wallet served with no bearer token answers a web page only from a host
//! the operator lists in `ALLOWED_ORIGINS`; a program's calls are answered
//! unchanged; with a bearer set every answer is the bearer's.
//!
//! Every request goes through the real router in process (`oneshot`); no
//! port is bound. The wallet is an in-memory store whose services are the
//! toolbox's mock: every post and every read the store makes goes to the
//! mock and is counted. The wallet's own `Services` is the configured type
//! the served state requires; no request here reaches a line that reads
//! it for the network: no `getHeight`, no header read (the one coin is our
//! own unmined change, which the spend gate offers from the store alone),
//! and every `createAction` is `noSend`, so nothing is broadcast.

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_cli::server::{self, ServerConfig};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{
    Chain, Services, ServicesOptions, StorageSqlx, Wallet, WalletServices, WalletStorageProvider,
    WalletStorageWriter,
};
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

type State = bsv_wallet_cli::server::handlers::WalletState;

/// A P2PKH script that is not the wallet's key: a build that reaches the
/// signer stops there, so nothing here can make a spendable transaction.
const LOCK: &str = "76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac";

struct Served {
    state: State,
    mock: Arc<MockWalletServices>,
    identity: String,
}

/// A wallet over an in-memory store whose services are the mock; `funded`
/// holds one coin of our own change, unmined (offered under the default
/// `SPEND_OWN_CHANGE`).
async fn served(funded: bool) -> Served {
    served_with(funded, PrivateKey::random()).await
}

/// [`served`] under the root key `key`.
async fn served_with(funded: bool, key: PrivateKey) -> Served {
    let storage = StorageSqlx::in_memory().await.unwrap();
    let identity = key.public_key().to_hex();
    storage.migrate("browser-gate", &identity).await.unwrap();
    storage.make_available().await.unwrap();
    if funded {
        fund(&storage, &identity).await;
    }
    let services =
        Services::with_options(Chain::Main, ServicesOptions::mainnet()).expect("services");
    let state = server::make_wallet_state(Wallet::new(Some(key), storage, services).await.unwrap());
    let mock = Arc::new(MockWalletServices::new());
    WalletStorageProvider::set_services(state.storage(), mock.clone() as Arc<dyn WalletServices>);
    Served {
        state,
        mock,
        identity,
    }
}

/// One change coin of 50,000 sats from an action of ours, unmined.
async fn fund(storage: &StorageSqlx, identity: &str) {
    let (user, _) = storage.find_or_insert_user(identity).await.unwrap();
    let basket = storage
        .find_or_create_default_basket(user.user_id)
        .await
        .unwrap()
        .basket_id;
    let when = chrono::Utc::now() - chrono::Duration::minutes(5);
    let txid = "c1".repeat(32);
    let tx_row = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'unproven', 'ref-gate', 1, 0, 1, 0, 'gate', ?, X'01000000', ?, ?)",
    )
    .bind(user.user_id)
    .bind(&txid)
    .bind(when)
    .bind(when)
    .execute(storage.writer())
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, 50000, ?, ?, 'P2PKH', 1, 1, 'storage', 'change', 'c', ?, ?)",
    )
    .bind(user.user_id)
    .bind(tx_row)
    .bind(basket)
    .bind(hex::decode(LOCK).unwrap())
    .bind(&txid)
    .bind(when)
    .bind(when)
    .execute(storage.writer())
    .await
    .unwrap();
}

/// The router over `s` with `config` and the list `list` (as
/// `ALLOWED_ORIGINS` holds it).
fn router(s: &Served, config: ServerConfig, list: &str) -> axum::Router {
    server::make_router_listing(
        s.state.clone(),
        config,
        server::HealOwed::default(),
        server::AllowedOrigins::parse(list).unwrap(),
    )
}

fn no_bearer() -> ServerConfig {
    ServerConfig::default()
}

fn bearer() -> ServerConfig {
    ServerConfig {
        auth_token: Some("gate-bearer".to_string()),
        ..ServerConfig::default()
    }
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    fn code(&self) -> Value {
        self.json()["code"].clone()
    }

    /// Every `access-control-*` header, name and value.
    fn grant(&self) -> Vec<(String, String)> {
        self.headers
            .iter()
            .filter(|(n, _)| n.as_str().starts_with("access-control-"))
            .map(|(n, v)| (n.to_string(), v.to_str().unwrap_or("?").to_string()))
            .collect()
    }

    /// Every header but the `access-control-*` ones.
    fn rest(&self) -> Vec<(String, String)> {
        self.headers
            .iter()
            .filter(|(n, _)| !n.as_str().starts_with("access-control-"))
            .map(|(n, v)| (n.to_string(), v.to_str().unwrap_or("?").to_string()))
            .collect()
    }

    fn shown(&self) -> String {
        format!(
            "{} {:?} {}",
            self.status,
            self.grant(),
            String::from_utf8_lossy(&self.body)
        )
    }
}

async fn send(app: &axum::Router, request: Request<Body>) -> Answer {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec();
    Answer {
        status,
        headers,
        body,
    }
}

fn preflight(path: &str, origin: &str) -> Request<Body> {
    Request::builder()
        .method("OPTIONS")
        .uri(path)
        .header("Origin", origin)
        .header("Access-Control-Request-Method", "POST")
        .header("Access-Control-Request-Headers", "content-type")
        .body(Body::empty())
        .unwrap()
}

/// A JSON POST from `origin`, its browser's `Sec-Fetch-Site` when `site`
/// names one.
fn post(path: &str, origin: &str, site: Option<&str>, body: &Value) -> Request<Body> {
    let mut b = Request::post(path)
        .header("Origin", origin)
        .header("Content-Type", "application/json");
    if let Some(site) = site {
        b = b
            .header("Sec-Fetch-Site", site)
            .header("Sec-Fetch-Mode", "cors");
    }
    b.body(Body::from(serde_json::to_vec(body).unwrap()))
        .unwrap()
}

fn program(path: &str, body: &Value) -> Request<Body> {
    post(path, "http://localhost", None, body)
}

fn with_host(mut request: Request<Body>, host: &str) -> Request<Body> {
    request.headers_mut().insert("host", host.parse().unwrap());
    request
}

fn get(path: &str) -> Request<Body> {
    Request::get(path).body(Body::empty()).unwrap()
}

/// A spend of 1,000 sats to a script, not broadcast.
fn spend(description: &str) -> Value {
    json!({
        "description": description,
        "outputs": [{"lockingScript": LOCK, "satoshis": 1000, "outputDescription": "gate output"}],
        "options": {"noSend": true, "randomizeOutputs": false}
    })
}

async fn actions(s: &Served) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM transactions")
        .fetch_one(s.state.storage().pool())
        .await
        .unwrap()
}

fn audited(description: &str) -> bool {
    server::audit::snapshot()
        .iter()
        .any(|e| e.description.as_deref() == Some(description))
}

fn refused(a: &Answer, code: &str) {
    assert_eq!(a.status, StatusCode::FORBIDDEN, "{}", a.shown());
    assert_eq!(a.code(), json!(code), "{}", a.shown());
    assert!(a.grant().is_empty(), "{}", a.shown());
    let message = a.json()["message"].as_str().unwrap_or("").to_string();
    assert!(
        message.contains("ALLOWED_ORIGINS") && message.contains("AUTH_TOKEN"),
        "{message}"
    );
}

/// T1. With no bearer set, a preflight to `/createAction` from a public
/// origin the list does not name, and from a loopback page of another
/// port, is refused: 403 `ORIGIN_NOT_ALLOWED`, no `access-control-*`.
#[tokio::test]
async fn a_preflight_from_an_origin_not_listed_is_refused_with_no_grant() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "");
    for origin in ["https://app.example", "http://localhost:5173"] {
        let a = send(&app, preflight("/createAction", origin)).await;
        println!("T1 {origin}: {}", a.shown());
        refused(&a, "ORIGIN_NOT_ALLOWED");
    }
}

/// T2. A `cross-site` call to `/getPublicKey` from an origin not listed is
/// 403 `ORIGIN_NOT_ALLOWED`; the body carries no key, the answer no grant.
#[tokio::test]
async fn a_cross_site_get_public_key_from_an_origin_not_listed_is_refused_with_no_key() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "");
    let a = send(
        &app,
        post(
            "/getPublicKey",
            "https://app.example",
            Some("cross-site"),
            &json!({"identityKey": true}),
        ),
    )
    .await;
    println!("T2: {}", a.shown());
    refused(&a, "ORIGIN_NOT_ALLOWED");
    assert!(!String::from_utf8_lossy(&a.body).contains(&s.identity));
    assert!(a.json().get("publicKey").is_none());
}

/// T3. A `cross-site` `/createAction` from an origin not listed, on a
/// funded wallet, is 403: no action on record, nothing posted to the
/// mock, no spend audited, and the spending lock free (a program's spend
/// after it is answered at once).
#[tokio::test]
async fn a_cross_site_create_action_from_an_origin_not_listed_builds_nothing() {
    let s = served(true).await;
    let app = router(&s, no_bearer(), "");
    let start = actions(&s).await;
    let description = "gate t3 cross-site spend";
    let a = send(
        &app,
        post(
            "/createAction",
            "https://app.example",
            Some("cross-site"),
            &spend(description),
        ),
    )
    .await;
    println!(
        "T3: {} actions {start}->{} posts {} audited {}",
        a.shown(),
        actions(&s).await,
        s.mock.call_count("post_beef"),
        audited(description)
    );
    refused(&a, "ORIGIN_NOT_ALLOWED");
    assert_eq!(actions(&s).await, start, "nothing built");
    assert_eq!(s.mock.call_count("post_beef"), 0, "nothing posted");
    assert!(!audited(description), "the door never ran");
    let after = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        send(&app, program("/createAction", &spend("gate t3 after"))),
    )
    .await
    .expect("the spending lock is free");
    assert_ne!(after.status, StatusCode::FORBIDDEN, "{}", after.shown());
}

/// T4. The same call marked `same-site` from a loopback page of another
/// port is 403.
#[tokio::test]
async fn a_same_site_create_action_from_another_loopback_port_is_refused() {
    let s = served(true).await;
    let app = router(&s, no_bearer(), "");
    let start = actions(&s).await;
    let description = "gate t4 same-site spend";
    let a = send(
        &app,
        post(
            "/createAction",
            "http://localhost:5173",
            Some("same-site"),
            &spend(description),
        ),
    )
    .await;
    println!("T4: {}", a.shown());
    refused(&a, "ORIGIN_NOT_ALLOWED");
    assert_eq!(actions(&s).await, start);
    assert!(!audited(description));
}

/// T5. The refusal comes before the body is read: a marked call from an
/// origin not listed whose body is not JSON is the 403, not a body error.
#[tokio::test]
async fn a_marked_call_is_refused_before_its_body_is_read() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "");
    for path in ["/createAction", "/getPublicKey"] {
        let request = Request::post(path)
            .header("Origin", "https://app.example")
            .header("Sec-Fetch-Site", "cross-site")
            .header("Content-Type", "application/json")
            .body(Body::from("this is not json {"))
            .unwrap();
        let a = send(&app, request).await;
        println!("T5 {path}: {}", a.shown());
        refused(&a, "ORIGIN_NOT_ALLOWED");
    }
}

/// T6. A program's call (`Origin: http://localhost`, no mark, JSON, and a
/// `Host` line as a program sends it: `localhost:3322` and `127.0.0.1:3322`
/// in turn) with the list unset is answered as a bearer's call is (the
/// router's answer with the gate not running): the same status, body and
/// headers but the `access-control-*` ones, of which it carries none; a
/// funded `createAction` among them.
#[tokio::test]
async fn a_programs_calls_are_answered_unchanged_with_no_grant() {
    // Two wallets of one key, each with its own coin: the gated router's
    // answer beside the bearer's, the one spend each.
    let key = PrivateKey::random();
    let s = served_with(true, key.clone()).await;
    let twin = served_with(true, key).await;
    let gated = router(&s, no_bearer(), "");
    let open = router(&twin, bearer(), "");
    let calls: Vec<(&str, Option<Value>)> = vec![
        ("/isAuthenticated", None),
        ("/getVersion", None),
        ("/getPublicKey", Some(json!({"identityKey": true}))),
        (
            "/getPublicKey",
            Some(json!({"protocolID": [2, "3241645161d8"], "keyID": "1", "counterparty": "self"})),
        ),
        (
            "/createHmac",
            Some(json!({"data": [1, 2, 3], "protocolID": [2, "gate hmac"], "keyID": "1"})),
        ),
        (
            "/createSignature",
            Some(
                json!({"data": [1, 2, 3], "protocolID": [2, "gate signature"], "keyID": "1", "counterparty": "self"}),
            ),
        ),
        ("/listOutputs", Some(json!({"basket": "default"}))),
        ("/listActions", Some(json!({"labels": []}))),
        ("/createAction", Some(spend("gate t6 program spend"))),
    ];
    for (i, (path, body)) in calls.into_iter().enumerate() {
        let host = if i % 2 == 0 {
            "localhost:3322"
        } else {
            "127.0.0.1:3322"
        };
        let request = |bearer: bool| {
            let mut r = match &body {
                Some(b) => program(path, b),
                None => {
                    let mut r = get(path);
                    r.headers_mut()
                        .insert("origin", "http://localhost".parse().unwrap());
                    r
                }
            };
            if bearer {
                r.headers_mut()
                    .insert("authorization", "Bearer gate-bearer".parse().unwrap());
            }
            with_host(r, host)
        };
        let now = send(&gated, request(false)).await;
        println!("T6 {path} {host}: {}", now.shown());
        assert!(now.grant().is_empty(), "{path}: {}", now.shown());
        assert_ne!(now.status, StatusCode::FORBIDDEN, "{path}: {}", now.shown());
        let bearers = send(&open, request(true)).await;
        if path == "/createAction" {
            // A spend's answer names its own fresh derivation: compared by
            // status and code.
            assert_eq!(
                (now.status, now.code()),
                (bearers.status, bearers.code()),
                "{path}: {} / {}",
                now.shown(),
                bearers.shown()
            );
            continue;
        }
        assert_eq!(now.status, bearers.status, "{path}: {}", now.shown());
        assert_eq!(now.body, bearers.body, "{path}: {}", now.shown());
        assert_eq!(now.rest(), bearers.rest(), "{path}");
    }
}

/// T7. A listed origin (`ALLOWED_ORIGINS=app.example`): its preflight is
/// granted with the router's headers (the origin echoed, credentials, the
/// method and the headers asked); its marked call is served with the
/// grant; another port of the same host is granted; a host the list does
/// not name is not.
#[tokio::test]
async fn a_listed_origin_is_granted_and_served() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "app.example");
    for origin in ["https://app.example", "https://app.example:8443"] {
        let a = send(&app, preflight("/createAction", origin)).await;
        println!("T7 preflight {origin}: {}", a.shown());
        assert_eq!(a.status, StatusCode::OK, "{}", a.shown());
        let mut grant = a.grant();
        grant.sort();
        assert_eq!(
            grant,
            vec![
                ("access-control-allow-credentials".into(), "true".into()),
                ("access-control-allow-headers".into(), "content-type".into()),
                ("access-control-allow-methods".into(), "POST".into()),
                ("access-control-allow-origin".into(), origin.to_string()),
            ],
            "{origin}"
        );
    }
    let a = send(
        &app,
        post(
            "/getPublicKey",
            "https://app.example",
            Some("cross-site"),
            &json!({"identityKey": true}),
        ),
    )
    .await;
    println!("T7 call: {}", a.shown());
    assert_eq!(a.status, StatusCode::OK);
    assert_eq!(a.json()["publicKey"], json!(s.identity));
    let mut grant = a.grant();
    grant.sort();
    assert_eq!(
        grant,
        vec![
            ("access-control-allow-credentials".into(), "true".into()),
            (
                "access-control-allow-origin".into(),
                "https://app.example".into()
            ),
            ("access-control-expose-headers".into(), "retry-after".into()),
        ]
    );
    let a = send(&app, preflight("/createAction", "https://other.example")).await;
    println!("T7 not listed: {}", a.shown());
    refused(&a, "ORIGIN_NOT_ALLOWED");
}

/// T9. The host: on a loopback bind with no bearer a request addressed to
/// a foreign name is 403 `HOST_NOT_ALLOWED`, and so is a name under
/// `.localhost` the list does not name; `localhost` in any case, with a
/// trailing dot, and the addresses with a port are answered; a listed host
/// (`wallet.example`, `wallet.localhost`) is answered; on a bind beyond
/// loopback a name is answered; a request with no host is answered.
#[tokio::test]
async fn a_loopback_wallet_answers_its_own_names_and_refuses_a_foreign_one() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "");
    let a = send(
        &app,
        with_host(get("/isAuthenticated"), "wallet.example:3322"),
    )
    .await;
    println!("T9 foreign: {}", a.shown());
    refused(&a, "HOST_NOT_ALLOWED");
    let a = send(
        &app,
        with_host(
            program("/getPublicKey", &json!({"identityKey": true})),
            "rebound.example",
        ),
    )
    .await;
    refused(&a, "HOST_NOT_ALLOWED");
    for host in [
        "localhost",
        "LOCALHOST",
        "localhost.",
        "localhost:3322",
        "127.0.0.1:3322",
        "[::1]:3322",
    ] {
        let a = send(&app, with_host(get("/isAuthenticated"), host)).await;
        assert_eq!(a.status, StatusCode::OK, "{host}: {}", a.shown());
    }
    for host in ["wallet.localhost", "wallet.localhost:3322"] {
        let a = send(&app, with_host(get("/isAuthenticated"), host)).await;
        println!("T9 {host}: {}", a.shown());
        refused(&a, "HOST_NOT_ALLOWED");
    }
    let a = send(&app, get("/isAuthenticated")).await;
    assert_eq!(a.status, StatusCode::OK, "no host: {}", a.shown());

    let listed = router(&s, no_bearer(), "wallet.example");
    let a = send(
        &listed,
        with_host(get("/isAuthenticated"), "wallet.example:3322"),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "listed: {}", a.shown());
    let listed = router(&s, no_bearer(), "wallet.localhost");
    let a = send(
        &listed,
        with_host(get("/isAuthenticated"), "wallet.localhost:3322"),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "listed: {}", a.shown());

    let open_bind = ServerConfig {
        bind_addr: std::net::IpAddr::from([0, 0, 0, 0]),
        ..ServerConfig::default()
    };
    let beyond = router(&s, open_bind, "");
    let a = send(
        &beyond,
        with_host(get("/isAuthenticated"), "wallet.example:3322"),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "beyond loopback: {}", a.shown());
}

/// Every `Host` line and the request line's authority are judged, on a
/// loopback bind with no bearer: two `Host` lines `localhost` and a
/// foreign name, in either order, are 403 `HOST_NOT_ALLOWED`; a `Host`
/// line that is not text is 403; an absolute-form target naming a foreign
/// name under `Host: localhost` is 403; one naming the address is answered.
#[tokio::test]
async fn a_loopback_wallet_judges_every_host_line_and_the_authority() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "");
    for lines in [
        ["localhost:3322", "wallet.example"],
        ["wallet.example", "localhost:3322"],
    ] {
        let mut r = get("/isAuthenticated");
        for line in lines {
            r.headers_mut().append("host", line.parse().unwrap());
        }
        let a = send(&app, r).await;
        println!("T9 two Host lines {lines:?}: {}", a.shown());
        refused(&a, "HOST_NOT_ALLOWED");
    }
    let mut r = get("/isAuthenticated");
    r.headers_mut().insert(
        "host",
        axum::http::HeaderValue::from_bytes(b"local\xffhost").unwrap(),
    );
    let a = send(&app, r).await;
    println!("T9 Host not text: {}", a.shown());
    refused(&a, "HOST_NOT_ALLOWED");
    let a = send(
        &app,
        with_host(
            get("http://wallet.example:3322/isAuthenticated"),
            "localhost:3322",
        ),
    )
    .await;
    println!("T9 absolute form, foreign: {}", a.shown());
    refused(&a, "HOST_NOT_ALLOWED");
    let a = send(
        &app,
        with_host(
            get("http://127.0.0.1:3322/isAuthenticated"),
            "localhost:3322",
        ),
    )
    .await;
    println!("T9 absolute form, the address: {}", a.shown());
    assert_eq!(a.status, StatusCode::OK, "{}", a.shown());
}

/// Every `Sec-Fetch-Site` line is read: a call from an origin not listed
/// is 403 `ORIGIN_NOT_ALLOWED` when any line carries a value other than
/// `same-origin` or `none`: the two lines `same-origin` and `cross-site`
/// in either order, `cross-site, same-origin` in one line, an unknown
/// value. Lines of `same-origin` and `none` alone are no mark: the call is
/// answered.
#[tokio::test]
async fn a_call_marked_on_any_sec_fetch_site_line_is_refused() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "");
    let call = |lines: &[&str]| {
        let mut r = post(
            "/getPublicKey",
            "https://app.example",
            None,
            &json!({"identityKey": true}),
        );
        for line in lines {
            r.headers_mut()
                .append("sec-fetch-site", line.parse().unwrap());
        }
        r
    };
    for lines in [
        &["same-origin", "cross-site"][..],
        &["cross-site", "same-origin"][..],
        &["cross-site, same-origin"][..],
        &["unheard-of"][..],
    ] {
        let a = send(&app, call(lines)).await;
        println!("mark {lines:?}: {}", a.shown());
        refused(&a, "ORIGIN_NOT_ALLOWED");
        assert!(!String::from_utf8_lossy(&a.body).contains(&s.identity));
    }
    for lines in [&["same-origin"][..], &["same-origin", "none"][..]] {
        let a = send(&app, call(lines)).await;
        println!("no mark {lines:?}: {}", a.shown());
        assert_eq!(a.status, StatusCode::OK, "{lines:?}: {}", a.shown());
        assert!(a.grant().is_empty(), "{}", a.shown());
    }
}

/// A marked call that carries no `Origin` is 403 `ORIGIN_NOT_ALLOWED`.
#[tokio::test]
async fn a_marked_call_with_no_origin_is_refused() {
    let s = served(false).await;
    let app = router(&s, no_bearer(), "");
    let a = send(
        &app,
        Request::post("/getPublicKey")
            .header("Content-Type", "application/json")
            .header("Sec-Fetch-Site", "cross-site")
            .body(Body::from(r#"{"identityKey":true}"#))
            .unwrap(),
    )
    .await;
    println!("marked, no Origin: {}", a.shown());
    refused(&a, "ORIGIN_NOT_ALLOWED");
    assert!(!String::from_utf8_lossy(&a.body).contains(&s.identity));
}

/// T10. With a bearer set the gate does nothing: a preflight from any
/// origin is answered by the bearer's rule (the bearer's 401, since a
/// preflight carries none); a marked call with the bearer is served with
/// the grant; without it, 401; a named host is answered.
#[tokio::test]
async fn with_a_bearer_set_every_answer_is_the_bearers() {
    let s = served(false).await;
    let app = router(&s, bearer(), "");
    let a = send(&app, preflight("/createAction", "https://app.example")).await;
    println!("T10 preflight: {}", a.shown());
    assert_eq!(a.status, StatusCode::UNAUTHORIZED, "{}", a.shown());
    assert_eq!(a.code(), json!("UNAUTHORIZED"));

    let mut call = post(
        "/getPublicKey",
        "https://app.example",
        Some("cross-site"),
        &json!({"identityKey": true}),
    );
    call.headers_mut()
        .insert("authorization", "Bearer gate-bearer".parse().unwrap());
    let a = send(&app, with_host(call, "wallet.example")).await;
    println!("T10 bearer: {}", a.shown());
    assert_eq!(a.status, StatusCode::OK);
    assert_eq!(a.json()["publicKey"], json!(s.identity));
    assert_eq!(
        a.headers
            .get("access-control-allow-origin")
            .map(|v| v.to_str().unwrap()),
        Some("https://app.example")
    );

    let a = send(
        &app,
        post(
            "/getPublicKey",
            "https://app.example",
            Some("cross-site"),
            &json!({"identityKey": true}),
        ),
    )
    .await;
    println!("T10 no bearer: {}", a.shown());
    assert_eq!(a.status, StatusCode::UNAUTHORIZED);
    assert_eq!(a.code(), json!("UNAUTHORIZED"));
}

/// T11. `/arc-callback` carries its own token: under a foreign name, a
/// `cross-site` mark and no wallet bearer it reaches its handler (the
/// callback token's answer, the same as an unmarked call's).
#[tokio::test]
async fn the_arc_callback_reaches_its_handler_under_any_name_and_mark() {
    let s = served(false).await;
    let config = ServerConfig {
        callback_token: Some("cb-token".to_string()),
        ..ServerConfig::default()
    };
    let app = router(&s, config, "");
    let call = |marked: bool, token: &str| {
        let mut r = post(
            "/arc-callback",
            "https://broadcaster.example",
            marked.then_some("cross-site"),
            &json!({}),
        );
        r.headers_mut()
            .insert("x-callbacktoken", token.parse().unwrap());
        with_host(r, "wallet.example")
    };
    for token in ["cb-token", "wrong"] {
        let marked = send(&app, call(true, token)).await;
        let plain = send(&app, call(false, token)).await;
        println!("T11 {token}: {} / {}", marked.shown(), plain.shown());
        assert_ne!(marked.status, StatusCode::FORBIDDEN, "{}", marked.shown());
        assert_eq!(marked.status, plain.status);
        assert_eq!(marked.body, plain.body);
    }
    let a = send(&app, call(true, "wrong")).await;
    assert_eq!(a.status, StatusCode::UNAUTHORIZED);
}

/// T12. A body not declared JSON (`text/plain`, a form's, none) at each
/// door that signs, spends, writes or deletes is not served: the `Json`
/// extractor's 415 (and `/permission-audit/reset` the same), unmarked and
/// from the wallet's own name.
#[tokio::test]
async fn a_body_not_declared_json_is_not_served_at_a_door_that_signs_or_changes_state() {
    let s = served(true).await;
    let app = router(&s, no_bearer(), "");
    let start = actions(&s).await;
    let doors = [
        "/createAction",
        "/signAction",
        "/abortAction",
        "/internalizeAction",
        "/relinquishOutput",
        "/createSignature",
        "/createHmac",
        "/encrypt",
        "/decrypt",
        "/acquireCertificate",
        "/proveCertificate",
        "/relinquishCertificate",
        "/revealCounterpartyKeyLinkage",
        "/revealSpecificKeyLinkage",
        "/permission-audit/reset",
    ];
    let body = serde_json::to_vec(&spend("gate t12 not json")).unwrap();
    for door in doors {
        for ct in [
            Some("text/plain"),
            Some("application/x-www-form-urlencoded"),
            Some("multipart/form-data; boundary=x"),
            None,
        ] {
            let mut b = Request::post(door).header("Origin", "http://localhost");
            if let Some(ct) = ct {
                b = b.header("Content-Type", ct);
            }
            let a = send(&app, b.body(Body::from(body.clone())).unwrap()).await;
            println!("T12 {door} {ct:?}: {}", a.shown());
            assert_eq!(
                a.status,
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "{door} {ct:?}: {}",
                a.shown()
            );
        }
    }
    assert_eq!(actions(&s).await, start);
    assert!(!audited("gate t12 not json"));
    let a = send(&app, program("/permission-audit/reset", &json!({}))).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.shown());
}
