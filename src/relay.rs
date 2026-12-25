//! bsv-wallet-relay — store-and-forward ARC/Arcade callback receiver.
//!
//! ONE public callback receiver on a box; multiple wallet daemons (which may
//! be localhost-only) drain their own queue OUTBOUND by callback token:
//!
//! ```text
//! Arcade ──POST /arc-callback (Bearer <token>)──▶ relay (sqlite queue, per token)
//! wallet ──GET  /pull?token=<token>&after=<id>──▶ relay (returns queued payloads)
//! wallet ──GET  /pull?token=..&after=N&ack=N   ─▶ relay (deletes acked rows)
//! ```
//!
//! # Token registration (simpler-but-safe design, documented trade-off)
//!
//! A token is auto-registered the first time a wallet pulls with it — wallets
//! start polling at daemon boot, before any submit, so the token is always
//! registered before Arcade can call back. Callbacks with unknown tokens are
//! rejected (401) so the relay never stores unsolicited data. Tokens are
//! high-entropy (32 hex), so pulling with a guessed token yields nothing
//! (an empty, freshly-registered queue) and cannot read another wallet's
//! payloads. Optionally, `POST /register {"token": "..."}` with
//! `Authorization: Bearer <RELAY_ADMIN_TOKEN>` pre-registers tokens and
//! `RELAY_REQUIRE_REGISTER=1` disables auto-registration entirely.
//!
//! # Endpoints
//!
//! Every door judges its caller before it reads what the caller sent. The
//! token is read from the request's headers (`/pull`: its query) and judged,
//! against the `tokens` table where the door asks one; a caller it refuses
//! is answered from that alone. The relay does not ask for such a caller's
//! body: it is not buffered and not parsed, whatever it holds and however
//! long it is, and its answer is the token's refusal, never a word about
//! the body. A refused caller that has not sent its body yet is answered at
//! once, and its connection closed.
//!
//! | Route | The caller's token, judged first | Then, for a caller accepted |
//! |-------|------|----------|
//! | `GET /health` | none | `{"healthy":true}` |
//! | `POST /arc-callback` | the callback token (Bearer or `X-CallbackToken`): none is 401 `NO_TOKEN`, one not registered is 401 `UNKNOWN_TOKEN` | the body is read, 2,097,152 bytes at most, parsed as JSON and queued for that token (1,000,000 bytes at most as stored) |
//! | `GET /pull?token=&after=&ack=` | the token in the query (registered at its first pull unless `RELAY_REQUIRE_REGISTER`) | delete `id <= ack`, then return the payloads with `id > after` (max 100); a stored payload that does not parse fails that row alone: it is returned as `null`, logged at warn by its id, and deleted by an `ack` as any other |
//! | `POST /register` | the `RELAY_ADMIN_TOKEN` bearer: 404 `REGISTER_DISABLED` when none is set, 401 `UNAUTHORIZED` when the caller's is not it | the body is read, 2,097,152 bytes at most, and its `{"token": "..."}` registered |
//!
//! # The body's bound
//!
//! `BODY_LIMIT`, 2,097,152 bytes (2 MiB), is the most either `POST` door
//! reads of an accepted caller's body; a longer one is refused 413. It is
//! the default of the framework's buffering extractors (axum's
//! `DefaultBodyLimit`), the bound the relay read under before the number
//! was written here; written here, it is the relay's own and a framework
//! upgrade does not move it. It was never sized to a callback: an event
//! with one transaction's merkle path at BRC-74's limit of 64 levels is
//! about 6,000 bytes.

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, FromRequest, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::sync::Arc;

/// Shared relay state.
#[derive(Clone)]
pub struct RelayState {
    /// Payload queue database.
    pub pool: SqlitePool,
    /// Admin bearer for `POST /register` (None disables the route).
    pub admin_token: Option<Arc<String>>,
    /// When false, `/pull` with an unknown token auto-registers it.
    pub require_register: bool,
}

/// Open (and migrate) the relay sqlite database.
pub async fn open_relay_db(path: &str) -> anyhow::Result<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(opts)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tokens (
            token       TEXT PRIMARY KEY,
            created_at  TEXT NOT NULL
        )
        "#,
    )
    .execute(&pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS payloads (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            token       TEXT NOT NULL,
            received_at TEXT NOT NULL,
            body        TEXT NOT NULL
        )
        "#,
    )
    .execute(&pool)
    .await?;

    sqlx::query("CREATE INDEX IF NOT EXISTS idx_payloads_token_id ON payloads (token, id)")
        .execute(&pool)
        .await?;

    Ok(pool)
}

/// The most bytes of an accepted caller's body a `POST` door reads: the
/// framework's default for a buffered body (axum's `DefaultBodyLimit`, 2
/// MiB), the bound the relay read under before the number was written here
/// (the module's "The body's bound").
const BODY_LIMIT: usize = 2_097_152;

/// Build the relay router.
pub fn make_relay_router(state: RelayState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/arc-callback", post(arc_callback))
        .route("/pull", get(pull))
        .route("/register", post(register))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(state)
}

/// The body of a caller already accepted, read under [`BODY_LIMIT`] and
/// parsed as JSON by the framework's own extractor, so its refusals (a
/// content type that is not JSON, a body over the bound, one that does not
/// parse) are the ones the relay gave before the order changed. A door
/// calls it only after it has judged the caller's token: nothing before
/// this call asks the request for a byte of its body, and a handler that
/// named an extractor of the body among its arguments would read it first.
async fn accepted_body<T: DeserializeOwned>(request: Request) -> Result<T, JsonRejection> {
    Json::<T>::from_request(request, &())
        .await
        .map(|Json(body)| body)
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({"healthy": true, "service": "bsv-wallet-relay"}))
}

/// Extract the callback token from `Authorization: Bearer <tok>` (the ARC
/// webhook convention) or an `X-CallbackToken` header (accepted for
/// compatibility — implementations vary).
fn extract_callback_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
        if let Some(tok) = auth.strip_prefix("Bearer ") {
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    headers
        .get("x-callbacktoken")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

async fn token_registered(pool: &SqlitePool, token: &str) -> Result<bool, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as("SELECT token FROM tokens WHERE token = ?")
        .bind(token)
        .fetch_optional(pool)
        .await?;
    Ok(row.is_some())
}

async fn register_token(pool: &SqlitePool, token: &str) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT OR IGNORE INTO tokens (token, created_at) VALUES (?, ?)")
        .bind(token)
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(pool)
        .await?;
    Ok(())
}

fn err(status: StatusCode, code: &str, msg: &str) -> Response {
    (status, Json(json!({"code": code, "message": msg}))).into_response()
}

/// `POST /arc-callback` — queue a callback payload for its token. In this
/// order: the token is judged, from the headers and the `tokens` table; the
/// body is read, only for a caller whose token is registered; the payload
/// is queued.
async fn arc_callback(State(state): State<RelayState>, request: Request) -> Response {
    let Some(token) = extract_callback_token(request.headers()) else {
        return err(
            StatusCode::UNAUTHORIZED,
            "NO_TOKEN",
            "missing callback token",
        );
    };

    match token_registered(&state.pool, &token).await {
        Ok(true) => {}
        Ok(false) => {
            // Unknown token: never store unsolicited data.
            return err(
                StatusCode::UNAUTHORIZED,
                "UNKNOWN_TOKEN",
                "token not registered",
            );
        }
        Err(e) => {
            tracing::error!(error = %e, "relay: token lookup failed");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "storage error",
            );
        }
    }

    let payload: serde_json::Value = match accepted_body(request).await {
        Ok(payload) => payload,
        Err(refusal) => return refusal.into_response(),
    };
    queue(&state.pool, &token, &payload).await
}

/// Queue an accepted caller's payload for its token.
async fn queue(pool: &SqlitePool, token: &str, payload: &serde_json::Value) -> Response {
    let body = payload.to_string();
    if body.len() > 1_000_000 {
        return err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "TOO_LARGE",
            "payload too large",
        );
    }

    match sqlx::query("INSERT INTO payloads (token, received_at, body) VALUES (?, ?, ?)")
        .bind(token)
        .bind(chrono::Utc::now().to_rfc3339())
        .bind(&body)
        .execute(pool)
        .await
    {
        Ok(_) => {
            let txid = payload.get("txid").and_then(|v| v.as_str()).unwrap_or("?");
            let status = payload
                .get("txStatus")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            tracing::info!(txid = %txid, tx_status = %status, "relay: payload queued");
            (StatusCode::OK, Json(json!({"ok": true}))).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "relay: payload insert failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "storage error",
            )
        }
    }
}

#[derive(Debug, Deserialize)]
struct PullQuery {
    token: String,
    /// Return payloads with `id > after` (default 0).
    #[serde(default)]
    after: i64,
    /// Delete payloads with `id <= ack` before returning (optional).
    ack: Option<i64>,
}

/// `GET /pull?token=<tok>&after=<id>[&ack=<id>]` — drain the queue.
async fn pull(State(state): State<RelayState>, Query(q): Query<PullQuery>) -> Response {
    if q.token.is_empty() {
        return err(StatusCode::BAD_REQUEST, "NO_TOKEN", "token required");
    }

    // Auto-register on first pull (unless RELAY_REQUIRE_REGISTER).
    match token_registered(&state.pool, &q.token).await {
        Ok(true) => {}
        Ok(false) if !state.require_register => {
            if let Err(e) = register_token(&state.pool, &q.token).await {
                tracing::error!(error = %e, "relay: auto-register failed");
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "DB_ERROR",
                    "storage error",
                );
            }
            tracing::info!("relay: auto-registered new token on first pull");
        }
        Ok(false) => {
            return err(
                StatusCode::UNAUTHORIZED,
                "UNKNOWN_TOKEN",
                "token not registered",
            );
        }
        Err(e) => {
            tracing::error!(error = %e, "relay: token lookup failed");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "storage error",
            );
        }
    }

    if let Some(ack) = q.ack {
        if let Err(e) = sqlx::query("DELETE FROM payloads WHERE token = ? AND id <= ?")
            .bind(&q.token)
            .bind(ack)
            .execute(&state.pool)
            .await
        {
            tracing::error!(error = %e, "relay: ack delete failed");
            return err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "storage error",
            );
        }
    }

    // The body and the time as their bytes: a row whose body is not text
    // fails in `stored_payload`, alone, and one whose time is not text is
    // shown with what is not text replaced. Neither fails the read of the
    // whole page.
    let rows: Result<Vec<(i64, Vec<u8>, Vec<u8>)>, sqlx::Error> = sqlx::query_as(
        "SELECT id, received_at, body FROM payloads WHERE token = ? AND id > ? ORDER BY id LIMIT 100",
    )
    .bind(&q.token)
    .bind(q.after)
    .fetch_all(&state.pool)
    .await;

    match rows {
        Ok(rows) => {
            let items: Vec<serde_json::Value> = rows
                .into_iter()
                .map(|(id, received_at, body)| {
                    let payload = stored_payload(id, &body);
                    let received_at = String::from_utf8_lossy(&received_at);
                    json!({"id": id, "receivedAt": received_at, "payload": payload})
                })
                .collect();
            (StatusCode::OK, Json(json!(items))).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "relay: pull query failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "storage error",
            )
        }
    }
}

/// A stored row's payload, parsed. Every row was JSON when the relay stored
/// it; one that no longer parses fails alone. Its payload is `null`, the
/// answer such a row has always had, so the puller's cursor passes it and
/// its `ack` deletes it, and the rest of the page is returned. The row is
/// named at warn by its id, its length and where the parse stopped, never
/// by its bytes.
fn stored_payload(id: i64, body: &[u8]) -> serde_json::Value {
    serde_json::from_slice(body).unwrap_or_else(|e| {
        tracing::warn!(
            marker = "relay_stored_payload_unparsed",
            id,
            len = body.len(),
            kind = ?e.classify(),
            line = e.line(),
            column = e.column(),
            "relay: a stored payload does not parse; returned as null"
        );
        serde_json::Value::Null
    })
}

#[derive(Debug, Deserialize)]
struct RegisterBody {
    token: String,
}

/// `POST /register {"token": "..."}` with the admin bearer. The bearer is
/// judged first, from the headers; the body is read only for the admin.
async fn register(State(state): State<RelayState>, request: Request) -> Response {
    let Some(admin) = state.admin_token.as_ref() else {
        return err(
            StatusCode::NOT_FOUND,
            "REGISTER_DISABLED",
            "set RELAY_ADMIN_TOKEN to enable /register",
        );
    };

    let provided = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    if provided != Some(admin.as_str()) {
        return err(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "bad admin token");
    }

    let body: RegisterBody = match accepted_body(request).await {
        Ok(body) => body,
        Err(refusal) => return refusal.into_response(),
    };

    if body.token.len() < 16 {
        return err(
            StatusCode::BAD_REQUEST,
            "WEAK_TOKEN",
            "token too short (min 16 chars)",
        );
    }

    match register_token(&state.pool, &body.token).await {
        Ok(()) => (StatusCode::OK, Json(json!({"ok": true}))).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "relay: register failed");
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "storage error",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;

    async fn test_state(
        require_register: bool,
        admin: Option<&str>,
    ) -> (RelayState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("relay.db");
        let pool = open_relay_db(db.to_str().unwrap()).await.unwrap();
        (
            RelayState {
                pool,
                admin_token: admin.map(|s| Arc::new(s.to_string())),
                require_register,
            },
            dir,
        )
    }

    /// The whole answer a caller reads: its status, its content type and
    /// its body, byte for byte.
    type Answer = (StatusCode, &'static str, String);

    const JSON: &str = "application/json";
    const TEXT: &str = "text/plain; charset=utf-8";

    async fn answer(router: &Router, req: Request<Body>) -> Answer {
        use tower::ServiceExt;
        let resp = router.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let kind = match resp.headers().get("content-type") {
            Some(kind) if kind == JSON => JSON,
            Some(kind) if kind == TEXT => TEXT,
            other => panic!("an answer of content type {other:?}"),
        };
        let bytes = axum::body::to_bytes(resp.into_body(), 1_000_000)
            .await
            .unwrap();
        (status, kind, String::from_utf8(bytes.to_vec()).unwrap())
    }

    async fn send(router: &Router, req: Request<Body>) -> (StatusCode, serde_json::Value) {
        let (status, _, body) = answer(router, req).await;
        let value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        (status, value)
    }

    fn callback_req(token: &str, payload: &serde_json::Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/arc-callback")
            .header("authorization", format!("Bearer {}", token))
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap()
    }

    fn pull_req(token: &str, after: i64, ack: Option<i64>) -> Request<Body> {
        let mut uri = format!("/pull?token={}&after={}", token, after);
        if let Some(a) = ack {
            uri.push_str(&format!("&ack={}", a));
        }
        Request::builder()
            .method("GET")
            .uri(uri)
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn health_ok() {
        let (state, _dir) = test_state(false, None).await;
        let router = make_relay_router(state);
        let (status, body) = send(
            &router,
            Request::builder()
                .method("GET")
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["healthy"], true);
    }

    #[tokio::test]
    async fn queue_round_trip_with_ack() {
        let (state, _dir) = test_state(false, None).await;
        let router = make_relay_router(state);
        let tok = "a1b2c3d4e5f60718293a4b5c6d7e8f90";

        // 1. Wallet registers by pulling first (auto-register) — empty queue.
        let (status, body) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_array().unwrap().len(), 0);

        // 2. Arcade posts two callbacks.
        let p1 = serde_json::json!({"txid": "aa".repeat(32), "txStatus": "SEEN_ON_NETWORK"});
        let p2 = serde_json::json!({"txid": "aa".repeat(32), "txStatus": "MINED",
            "blockHeight": 850000, "blockHash": "bb".repeat(32), "merklePath": "deadbeef"});
        let (s1, _) = send(&router, callback_req(tok, &p1)).await;
        let (s2, _) = send(&router, callback_req(tok, &p2)).await;
        assert_eq!(s1, StatusCode::OK);
        assert_eq!(s2, StatusCode::OK);

        // 3. Wallet drains the queue.
        let (status, body) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(status, StatusCode::OK);
        let items = body.as_array().unwrap().clone();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["payload"]["txStatus"], "SEEN_ON_NETWORK");
        assert_eq!(items[1]["payload"]["txStatus"], "MINED");
        let last_id = items[1]["id"].as_i64().unwrap();

        // 4. Ack deletes; nothing left after the acked id.
        let (status, body) = send(&router, pull_req(tok, last_id, Some(last_id))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body.as_array().unwrap().len(), 0);

        // 5. Even pulling from 0 again returns nothing — rows deleted.
        let (_, body) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(body.as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn callback_with_unknown_token_rejected() {
        let (state, _dir) = test_state(false, None).await;
        let router = make_relay_router(state);

        let p = serde_json::json!({"txid": "aa".repeat(32), "txStatus": "MINED"});
        let (status, body) = send(&router, callback_req("never-registered-token", &p)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["code"], "UNKNOWN_TOKEN");
    }

    #[tokio::test]
    async fn callback_without_token_rejected() {
        let (state, _dir) = test_state(false, None).await;
        let router = make_relay_router(state);

        let req = Request::builder()
            .method("POST")
            .uri("/arc-callback")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, _) = send(&router, req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn x_callback_token_header_accepted() {
        let (state, _dir) = test_state(false, None).await;
        let router = make_relay_router(state);
        let tok = "ffeeddccbbaa99887766554433221100";

        // register via pull
        let _ = send(&router, pull_req(tok, 0, None)).await;

        let p = serde_json::json!({"txid": "cc".repeat(32), "txStatus": "SEEN_ON_NETWORK"});
        let req = Request::builder()
            .method("POST")
            .uri("/arc-callback")
            .header("x-callbacktoken", tok)
            .header("content-type", "application/json")
            .body(Body::from(p.to_string()))
            .unwrap();
        let (status, _) = send(&router, req).await;
        assert_eq!(status, StatusCode::OK);

        let (_, body) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(body.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn tokens_are_isolated() {
        let (state, _dir) = test_state(false, None).await;
        let router = make_relay_router(state);
        let tok_a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let tok_b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let _ = send(&router, pull_req(tok_a, 0, None)).await;
        let _ = send(&router, pull_req(tok_b, 0, None)).await;

        let p = serde_json::json!({"txid": "dd".repeat(32), "txStatus": "MINED"});
        let _ = send(&router, callback_req(tok_a, &p)).await;

        let (_, body_b) = send(&router, pull_req(tok_b, 0, None)).await;
        assert_eq!(
            body_b.as_array().unwrap().len(),
            0,
            "token B must not see token A's queue"
        );
        let (_, body_a) = send(&router, pull_req(tok_a, 0, None)).await;
        assert_eq!(body_a.as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn require_register_blocks_unknown_pull() {
        let (state, _dir) = test_state(true, Some("admin-secret")).await;
        let router = make_relay_router(state);
        let tok = "1234567890abcdef1234567890abcdef";

        let (status, _) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Admin registers the token.
        let req = Request::builder()
            .method("POST")
            .uri("/register")
            .header("authorization", "Bearer admin-secret")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::json!({"token": tok}).to_string()))
            .unwrap();
        let (status, _) = send(&router, req).await;
        assert_eq!(status, StatusCode::OK);

        let (status, _) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn register_requires_admin_bearer() {
        let (state, _dir) = test_state(true, Some("admin-secret")).await;
        let router = make_relay_router(state);

        let req = Request::builder()
            .method("POST")
            .uri("/register")
            .header("authorization", "Bearer wrong")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({"token": "1234567890abcdef"}).to_string(),
            ))
            .unwrap();
        let (status, _) = send(&router, req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    /// The token refusals, as this relay has always written them.
    const NO_TOKEN: &str = r#"{"code":"NO_TOKEN","message":"missing callback token"}"#;
    const UNKNOWN_TOKEN: &str = r#"{"code":"UNKNOWN_TOKEN","message":"token not registered"}"#;
    const BAD_ADMIN: &str = r#"{"code":"UNAUTHORIZED","message":"bad admin token"}"#;
    const REGISTER_DISABLED: &str =
        r#"{"code":"REGISTER_DISABLED","message":"set RELAY_ADMIN_TOKEN to enable /register"}"#;

    /// A `POST` to `uri` carrying `auth`'s headers, `kind` as its content
    /// type when it has one, and `body`.
    fn post(uri: &str, auth: &[(&str, &str)], kind: Option<&str>, body: Vec<u8>) -> Request<Body> {
        let mut req = Request::builder().method("POST").uri(uri);
        for (name, value) in auth
            .iter()
            .copied()
            .chain(kind.map(|k| ("content-type", k)))
        {
            req = req.header(name, value);
        }
        req.body(Body::from(body)).unwrap()
    }

    /// Bodies whose reading shows in the answer, each with the content type
    /// it is sent under: one that is not JSON (read and parsed, it is the
    /// parser's 400), one a byte longer than the bound (read, it is the
    /// bound's 413) and one sent as no JSON (handed to the body's extractor,
    /// it is a 415).
    fn telltale_bodies() -> [(&'static str, Option<&'static str>, Vec<u8>); 3] {
        [
            ("that is not JSON", Some(JSON), b"not json".to_vec()),
            (
                "longer than the bound",
                Some(JSON),
                vec![b' '; BODY_LIMIT + 1],
            ),
            ("of no JSON content type", None, b"{}".to_vec()),
        ]
    }

    /// The caller `auth` describes is refused at `uri` with `refusal`: the
    /// answer a well-formed body gets, which reached the token's judgment
    /// before the order changed too, and the same answer, byte for byte, for
    /// every telltale body. The answer alone shows that the body was not
    /// read: had it been, the answer would be the body's 400, 413 or 415.
    /// Returns every answer that differs, so one failure names them all.
    async fn answers_that_are_not(
        router: &Router,
        uri: &str,
        auth: &[(&str, &str)],
        refusal: (StatusCode, &str),
    ) -> Vec<String> {
        let refusal = (refusal.0, JSON, refusal.1.to_string());
        let well_formed = br#"{"token":"0123456789abcdef"}"#.to_vec();
        let mut bodies = vec![("that is well formed", Some(JSON), well_formed)];
        bodies.extend(telltale_bodies());
        let mut differing = Vec::new();
        for (what, kind, body) in bodies {
            let got = answer(router, post(uri, auth, kind, body)).await;
            if got != refusal {
                differing.push(format!("{uri} {auth:?}, a body {what}: {got:?}"));
            }
        }
        differing
    }

    #[tokio::test]
    async fn a_callback_is_refused_by_its_token_before_its_body_is_read() {
        let (state, _dir) = test_state(false, None).await;
        let pool = state.pool.clone();
        let router = make_relay_router(state);

        let no_token = (StatusCode::UNAUTHORIZED, NO_TOKEN);
        let unknown = (StatusCode::UNAUTHORIZED, UNKNOWN_TOKEN);
        let callers: [(&[(&str, &str)], _); 4] = [
            (&[], no_token),
            (&[("authorization", "Bearer ")], no_token),
            (&[("authorization", "Bearer never-registered")], unknown),
            (&[("x-callbacktoken", "never-registered")], unknown),
        ];
        let mut differing = Vec::new();
        for (auth, refusal) in callers {
            differing.extend(answers_that_are_not(&router, "/arc-callback", auth, refusal).await);
        }
        assert!(differing.is_empty(), "{differing:#?}");

        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM payloads")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, 0, "a refused caller stores nothing");
    }

    #[tokio::test]
    async fn a_register_is_refused_by_its_bearer_before_its_body_is_read() {
        let (state, _dir) = test_state(true, Some("admin-secret")).await;
        let pool = state.pool.clone();
        let router = make_relay_router(state);
        // With no admin token the door is closed to every caller, whatever
        // bearer it sends.
        let (closed, _closed_dir) = test_state(false, None).await;
        let closed = make_relay_router(closed);

        let bad_admin = (StatusCode::UNAUTHORIZED, BAD_ADMIN);
        let disabled = (StatusCode::NOT_FOUND, REGISTER_DISABLED);
        let callers: [(&Router, &[(&str, &str)], _); 3] = [
            (&router, &[], bad_admin),
            (&router, &[("authorization", "Bearer wrong")], bad_admin),
            (
                &closed,
                &[("authorization", "Bearer admin-secret")],
                disabled,
            ),
        ];
        let mut differing = Vec::new();
        for (router, auth, refusal) in callers {
            differing.extend(answers_that_are_not(router, "/register", auth, refusal).await);
        }
        assert!(differing.is_empty(), "{differing:#?}");

        let registered: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tokens")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(registered, 0, "a refused caller registers nothing");
    }

    /// An accepted caller's body is refused as it was before the order
    /// changed, byte for byte: these answers are the framework's extractor's,
    /// which the doors still call, now after the token. Green before the
    /// change and after it: what it pins is that nothing moved.
    #[tokio::test]
    async fn an_accepted_callers_body_is_refused_as_before() {
        let (state, _dir) = test_state(false, Some("admin-secret")).await;
        let router = make_relay_router(state);
        let tok = "0123456789abcdef0123456789abcdef";
        let _ = send(&router, pull_req(tok, 0, None)).await;
        let callback = [("authorization", "Bearer 0123456789abcdef0123456789abcdef")];
        let admin = [("authorization", "Bearer admin-secret")];

        let refusals = [
            (
                StatusCode::BAD_REQUEST,
                "Failed to parse the request body as JSON: expected ident at line 1 column 2",
            ),
            (
                StatusCode::PAYLOAD_TOO_LARGE,
                "Failed to buffer the request body: length limit exceeded",
            ),
            (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Expected request with `Content-Type: application/json`",
            ),
        ];
        for (uri, auth) in [("/arc-callback", callback), ("/register", admin)] {
            for ((what, kind, body), (status, text)) in telltale_bodies().into_iter().zip(refusals)
            {
                let got = answer(&router, post(uri, &auth, kind, body)).await;
                assert_eq!(
                    got,
                    (status, TEXT, text.to_string()),
                    "{uri}: a body {what}"
                );
            }
        }

        // The bound, from below: a body of exactly `BODY_LIMIT` bytes is
        // read whole and parsed, and refused only by what it would store.
        let mut at_the_bound = vec![b'a'; BODY_LIMIT];
        at_the_bound[0] = b'"';
        at_the_bound[BODY_LIMIT - 1] = b'"';
        let got = answer(
            &router,
            post("/arc-callback", &callback, Some(JSON), at_the_bound),
        )
        .await;
        let too_large = r#"{"code":"TOO_LARGE","message":"payload too large"}"#;
        assert_eq!(
            got,
            (StatusCode::PAYLOAD_TOO_LARGE, JSON, too_large.to_string())
        );

        // `/register`: JSON that is no registration.
        let got = answer(
            &router,
            post("/register", &admin, Some(JSON), b"{}".to_vec()),
        )
        .await;
        let text = "Failed to deserialize the JSON body into the target type: \
                    missing field `token` at line 1 column 2";
        assert_eq!(
            got,
            (StatusCode::UNPROCESSABLE_ENTITY, TEXT, text.to_string())
        );
    }

    /// What a caller reads to its connection's end after it has sent a
    /// request's head announcing a body of 4,096 bytes and no byte of that
    /// body; `None` when the relay has not answered and closed in ten
    /// seconds.
    async fn read_with_the_body_unsent(
        relay: std::net::SocketAddr,
        door: &str,
        auth: &str,
    ) -> Option<String> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let head = format!(
            "POST {door} HTTP/1.1\r\nhost: relay\r\n{auth}\
             content-type: application/json\r\ncontent-length: 4096\r\n\r\n"
        );
        let mut caller = tokio::net::TcpStream::connect(relay).await.unwrap();
        caller.write_all(head.as_bytes()).await.unwrap();
        let mut read = Vec::new();
        let wait = std::time::Duration::from_secs(10);
        tokio::time::timeout(wait, caller.read_to_end(&mut read))
            .await
            .ok()?
            .unwrap();
        Some(String::from_utf8(read).unwrap())
    }

    /// On the served socket: a refused caller that announces a body and
    /// sends none of it is answered, and its connection closed, while the
    /// body is unsent. The answer did not wait for a byte of it.
    #[tokio::test]
    async fn a_refused_caller_is_answered_while_its_body_is_unsent() {
        let (state, _dir) = test_state(true, Some("admin-secret")).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = listener.local_addr().unwrap();
        let server =
            tokio::spawn(async move { axum::serve(listener, make_relay_router(state)).await });

        let callers = [
            ("/arc-callback", "", NO_TOKEN),
            (
                "/arc-callback",
                "authorization: Bearer never-registered\r\n",
                UNKNOWN_TOKEN,
            ),
            ("/register", "authorization: Bearer wrong\r\n", BAD_ADMIN),
        ];
        let asked = callers.map(|(door, auth, refusal)| {
            let read = tokio::spawn(read_with_the_body_unsent(relay, door, auth));
            (door, auth, refusal, read)
        });
        let mut unanswered = Vec::new();
        for (door, auth, refusal, read) in asked {
            let read = read.await.unwrap();
            let refused = read.as_deref().is_some_and(|text| {
                text.starts_with("HTTP/1.1 401 Unauthorized\r\n") && text.ends_with(refusal)
            });
            if !refused {
                unanswered.push((door, auth, read));
            }
        }
        server.abort();
        assert!(unanswered.is_empty(), "{unanswered:#?}");
    }

    /// A queue of three rows whose middle row's stored body is `bad`: the
    /// page is all three, the bad row's payload `null` and the others'
    /// whole; the bad row is named at warn by its id and never by its
    /// bytes; and an `ack` deletes it with the rest.
    async fn a_bad_row_fails_alone(bad: &[u8]) {
        let (state, dir) = test_state(false, None).await;
        // The lines logged at warn or above, as the relay's own subscriber
        // would write them.
        let log = dir.path().join("relay.log");
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_ansi(false)
            .with_writer(std::sync::Arc::new(std::fs::File::create(&log).unwrap()))
            .finish();
        let _capture = tracing::subscriber::set_default(subscriber);
        let pool = state.pool.clone();
        let router = make_relay_router(state);
        let tok = "c0ffee00c0ffee00c0ffee00c0ffee00";
        let _ = send(&router, pull_req(tok, 0, None)).await;

        let good = serde_json::json!({"txid": "ee".repeat(32), "txStatus": "MINED"});
        let good_stored = good.to_string();
        for body in [good_stored.as_bytes(), bad, good_stored.as_bytes()] {
            // `CAST`: the column holds text, as the relay's own insert
            // writes it, whatever the bytes are.
            sqlx::query(
                "INSERT INTO payloads (token, received_at, body) \
                 VALUES (?, '2026-12-25T00:00:00Z', CAST(? AS TEXT))",
            )
            .bind(tok)
            .bind(body)
            .execute(&pool)
            .await
            .unwrap();
        }

        let (status, page) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let rows: Vec<(i64, &serde_json::Value)> = page
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (row["id"].as_i64().unwrap(), &row["payload"]))
            .collect();
        let null = serde_json::Value::Null;
        assert_eq!(rows, [(1, &good), (2, &null), (3, &good)]);

        let logged = std::fs::read_to_string(&log).unwrap();
        let named: Vec<&str> = logged
            .lines()
            .filter(|line| line.contains("marker=\"relay_stored_payload_unparsed\""))
            .collect();
        assert_eq!(named.len(), 1, "{logged}");
        assert!(
            named[0].contains(" WARN ") && named[0].contains(" id=2 "),
            "{logged}"
        );
        let bytes = String::from_utf8_lossy(bad);
        // A field may be written as it is or with its quotes escaped.
        let escaped = bytes.escape_debug().to_string();
        assert!(
            !logged.contains(&*bytes) && !logged.contains(&escaped),
            "the log holds the row's bytes: {logged}"
        );

        let (status, page) = send(&router, pull_req(tok, 3, Some(3))).await;
        assert_eq!((status, page), (StatusCode::OK, serde_json::json!([])));
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM payloads")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, 0, "an ack deletes the bad row with the rest");
    }

    #[tokio::test]
    async fn a_stored_row_that_is_not_json_fails_alone() {
        a_bad_row_fails_alone(br#"{"txid": a-stored-secret"#).await;
    }

    #[tokio::test]
    async fn a_stored_row_that_is_not_text_fails_alone() {
        a_bad_row_fails_alone(&[0xff, 0xfe, b'{', b'}']).await;
    }

    /// A row whose `received_at` is not text. The page read that column as
    /// a string, so one such row failed every pull of its token with 500
    /// and the puller's cursor never passed it. It is read as its bytes:
    /// the page is whole, the row's payload with it, its time shown with
    /// what is not text replaced, and an `ack` deletes it.
    #[tokio::test]
    async fn a_stored_row_whose_time_is_not_text_is_returned_with_its_page() {
        let (state, _dir) = test_state(false, None).await;
        let pool = state.pool.clone();
        let router = make_relay_router(state);
        let tok = "c0ffee00c0ffee00c0ffee00c0ffee00";
        let _ = send(&router, pull_req(tok, 0, None)).await;

        let good = serde_json::json!({"txid": "ee".repeat(32), "txStatus": "MINED"});
        let times: [&[u8]; 2] = [&[0xff, 0xfe], b"2026-12-25T00:00:00Z"];
        for at in times {
            sqlx::query(
                "INSERT INTO payloads (token, received_at, body) VALUES (?, CAST(? AS TEXT), ?)",
            )
            .bind(tok)
            .bind(at)
            .bind(good.to_string())
            .execute(&pool)
            .await
            .unwrap();
        }

        let (status, page) = send(&router, pull_req(tok, 0, None)).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let shown = serde_json::json!([
            {"id": 1, "receivedAt": "\u{fffd}\u{fffd}", "payload": good},
            {"id": 2, "receivedAt": "2026-12-25T00:00:00Z", "payload": good},
        ]);
        assert_eq!(page, shown);

        let (status, page) = send(&router, pull_req(tok, 2, Some(2))).await;
        assert_eq!((status, page), (StatusCode::OK, serde_json::json!([])));
    }
}
