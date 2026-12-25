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
    let rows: Result<Vec<StoredRow>, sqlx::Error> = sqlx::query_as(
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

/// A stored row as the page reads it: its id, its time and its body, the
/// last two as their bytes.
type StoredRow = (i64, Vec<u8>, Vec<u8>);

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
mod tests;
