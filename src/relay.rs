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
//! payloads: every statement on a queue names its token. Optionally,
//! `POST /register {"token": "..."}` with
//! `Authorization: Bearer <RELAY_ADMIN_TOKEN>` pre-registers tokens and
//! `RELAY_REQUIRE_REGISTER=1` disables auto-registration entirely.
//!
//! Both doors register a token of one shape only: 16 to 128 characters,
//! printable ASCII, no space. Another is 400 `WEAK_TOKEN` and nothing is
//! written. A token already in the table keeps working whatever its shape.
//!
//! # Endpoints
//!
//! Every door judges its caller before it reads what the caller sent. The
//! token is read from the request's headers (`/pull`: its query) and judged,
//! against the `tokens` table where the door asks one (a callback's queue
//! is asked for room with it); a caller it refuses
//! is answered from that alone. The relay does not ask for such a caller's
//! body: it is not buffered and not parsed, whatever it holds and however
//! long it is, and its answer is the token's refusal, never a word about
//! the body. A refused caller that has not sent its body yet is answered at
//! once, and its connection closed.
//!
//! | Route | The caller's token, judged first | Then, for a caller accepted |
//! |-------|------|----------|
//! | `GET /health` | none | `{"healthy":true}` |
//! | `POST /arc-callback` | the callback token (Bearer or `X-CallbackToken`): none is 401 `NO_TOKEN`, one not registered is 401 `UNKNOWN_TOKEN`; then its queue: one at its bound is 429 `QUEUE_FULL` | a body declared longer than 1,000,000 bytes is 413 `TOO_LARGE` at once; it is read, that many bytes at most, checked to be JSON nested 64 levels at most (400 otherwise) without a value being built of it, and its own bytes queued for that token; a queue it does not fit in refuses it, 429 `QUEUE_FULL` |
//! | `GET /pull?token=&after=&ack=` | the token in the query (registered at its first pull unless `RELAY_REQUIRE_REGISTER`: one not of the shape is 400 `WEAK_TOKEN`, at `RELAY_MAX_TOKENS` one takes an idle token's place or is 503 `REGISTRATION_FULL`) | delete `id <= ack`, then return the payloads with `id > after`: the first 100 at most, and of those the ones whose bodies fit in 1,048,576 bytes together (the first always); a stored payload that does not parse fails that row alone: it is returned as `null`, logged at warn by its id, and deleted by an `ack` as any other |
//! | `POST /register` | the `RELAY_ADMIN_TOKEN` bearer, compared in constant time: 404 `REGISTER_DISABLED` when none is set, 401 `UNAUTHORIZED` when the caller's is not it | the body is read, 1,000,000 bytes at most, and its `{"token": "..."}` registered when it is of the shape (400 `WEAK_TOKEN`) |
//!
//! # The body's bound
//!
//! `BODY_LIMIT`, 1,000,000 bytes, is the most either `POST` door reads of an
//! accepted caller's body, and the most a queued payload holds: one number,
//! so nothing is read that could not be stored. An event with one
//! transaction's merkle path at BRC-74's limit of 64 levels is about 6,000
//! bytes. A callback nests 64 levels at most, because a page of `GET /pull`
//! wraps it in two more and its reader takes 127.
//!
//! # What a token costs
//!
//! A queue's bounds are its token's own, so one token's holder takes nothing
//! from another's queue. What callers share is the table of tokens, the
//! connections and the places in flight; a place is held for the checks and
//! the database alone, never while a body arrives or an answer is sent. Each
//! bound is read once at start ([`RelayLimits::read`]), refused by name when
//! it is not a number in its range, and shown in the start line.
//!
//! | Setting | Default | At it |
//! |---------|---------|-------|
//! | `RELAY_MAX_TOKENS` | 1,000 | the tokens the relay holds, however each was registered. While the table holds this many, a new token's first pull takes the place of the token that asked least recently, when that one has no payload queued within its age and has neither pulled nor been registered for more than 24 hours as far as this run of the relay knows (kept in memory; a token not seen since the relay started counts from the start), logged at info (`relay_token_replaced`). A token that lost its place is one not in the table: its callbacks are 401 `UNKNOWN_TOKEN` until its wallet's next pull registers it as any new one. When there is no such token the pull is 503 `REGISTRATION_FULL`, and the operator is told at warn (`relay_registration_full`), once and then once an hour while pulls are still refused. `POST /register` is never refused by it and takes no token's place |
//! | `RELAY_TOKEN_MAX_ROWS` | 1,000 | a token's queue holds this many payloads; the next callback is 429 `QUEUE_FULL`, before its body is read, and nothing queued is dropped for it |
//! | `RELAY_TOKEN_MAX_BYTES` | 4,194,304 (4 MiB) | a token's queued bodies hold this many bytes together; a callback that would pass it is 429 `QUEUE_FULL` |
//! | `RELAY_ROW_MAX_AGE_SECS` | 604,800 (7 days) | a payload queued longer than this is deleted: all of them at start (a failure of that pass is logged at warn and the relay starts), and a token's own (its 200 oldest rows are looked at) at its next pull or callback, logged at info with a count (`relay_rows_aged`). A wallet away longer than this has its proofs by its own pass over its header service, which the relay never replaced |
//! | `RELAY_MAX_CONNECTIONS` | 200 | connections open at once ([`serve`]); a caller past it is accepted and waits for one to end. A wallet polling every 10 seconds keeps one open: raise it where more wallets than this connect. The process's open-file limit must exceed it by about 50 (its files, its database and its log): a service manager's default can be 256 |
//! | `RELAY_MAX_IN_FLIGHT` | 64 | requests being judged or stored, or whose page is being read, at once; one past it waits for a place, inside its own time. A body still arriving holds none, and `GET /health` takes none |
//! | `RELAY_HEAD_TIMEOUT_SECS` | 15 | a new connection, or one between two requests, sends a whole request head in this time or is closed; a caller that stops taking its answer is closed this long after the last byte it took |
//! | `RELAY_REQUEST_TIMEOUT_SECS` | 30 | a request is answered in this time, its body's reading included, or it is 408 `TIMEOUT` |
//! | `RELAY_CONN_MAX_SECS` | 300 | a connection this old is closed after its request in flight |
//!
//! Three things an operator plans for:
//!
//! - After a restart no place can be taken for 24 hours: the relay has not
//!   run long enough to know a token idle. A table that is full refuses
//!   every new token's first pull for that day (503 `REGISTRATION_FULL`);
//!   the tokens it holds are served as before.
//! - A token that loses its place has its callbacks refused (401
//!   `UNKNOWN_TOKEN`) until its wallet's next pull, which registers it again
//!   if there is room: a place under `RELAY_MAX_TOKENS`, or an idle token's.
//! - Nothing in the relay bounds one address's share of the connections: one
//!   party can hold them for the length of their timers. The cure is a
//!   per-address limit at whatever fronts the relay.
//!   `RELAY_REQUIRE_REGISTER=1` keeps the table of tokens to the ones the
//!   admin registers, so no other party takes a place or a queue there; the
//!   connections stay every caller's.
//!
//! The relay speaks HTTP/1 alone, a request's head is 16,384 bytes at most
//! (431 past it) and a connection holds one answer unsent at most
//! ([`serve`]). At the defaults the bodies arriving are then 200 of
//! 1,000,000 bytes at most, and the answers unsent 200 pages.
//!
//! The file's size is bounded too: the queued bodies are at most
//! `RELAY_MAX_TOKENS` times `RELAY_TOKEN_MAX_BYTES`, 4,194,304,000 bytes
//! (about 3.9 GiB) at the defaults, and each token the admin registers past
//! `RELAY_MAX_TOKENS` adds one `RELAY_TOKEN_MAX_BYTES` at most. A queue that
//! was past a bound before the bounds were set keeps its rows: it takes no
//! callback until its wallet's pulls or its rows' age bring it under.

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::rejection::{BytesRejection, JsonRejection, MissingJsonContentType};
use axum::extract::{DefaultBodyLimit, FromRequest, Query, Request, State};
use axum::http::{request::Parts, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_json::value::RawValue;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::sync::{RwLock, Semaphore, SemaphorePermit};

mod read;
mod serve;
mod settings;

pub use read::token_shape;
use read::{nested_deeper_than, CallbackWords, NESTING_MAX, TOO_DEEP};
pub use serve::serve;
pub use settings::RelaySettings;

/// What a token, a request and a connection may cost the relay (the
/// module's "What a token costs").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayLimits {
    /// `RELAY_MAX_TOKENS`: while the table holds this many tokens, a pull
    /// registers a new one only in the place of one idle for a day.
    pub max_tokens: u64,
    /// `RELAY_TOKEN_MAX_ROWS`: the payloads one token's queue holds.
    pub token_max_rows: u64,
    /// `RELAY_TOKEN_MAX_BYTES`: the bytes one token's queued bodies hold.
    pub token_max_bytes: u64,
    /// `RELAY_ROW_MAX_AGE_SECS`: how long a payload stays queued.
    pub row_max_age: Duration,
    /// `RELAY_MAX_CONNECTIONS`: connections open at once.
    pub max_connections: u32,
    /// `RELAY_MAX_IN_FLIGHT`: requests served at once.
    pub max_in_flight: u32,
    /// `RELAY_HEAD_TIMEOUT_SECS`: the time a request's head may take.
    pub head_timeout: Duration,
    /// `RELAY_REQUEST_TIMEOUT_SECS`: the time a request may take, whole.
    pub request_timeout: Duration,
    /// `RELAY_CONN_MAX_SECS`: the age a connection is closed at.
    pub conn_max: Duration,
}

impl Default for RelayLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl RelayLimits {
    /// Each limit's default, as the module's table writes it.
    pub(crate) const DEFAULT: Self = Self {
        max_tokens: 1_000,
        token_max_rows: 1_000,
        token_max_bytes: 4 * 1_048_576,
        row_max_age: Duration::from_secs(7 * 24 * 3_600),
        max_connections: 200,
        max_in_flight: 64,
        head_timeout: Duration::from_secs(15),
        request_timeout: Duration::from_secs(30),
        conn_max: Duration::from_secs(300),
    };

    /// The limits as the environment sets them, each its default when unset
    /// or blank; one that is not a number in its range is refused by name
    /// in `raw`, and reads here as its default.
    fn read(raw: &settings::Reader) -> Self {
        let d = Self::DEFAULT;
        let count = "a number, at least 1";
        let secs = |name, default: Duration| {
            raw.number_from(name, "a number of seconds, at least 1", 1)
                .map_or(default, Duration::from_secs)
        };
        Self {
            max_tokens: raw
                .number_from("RELAY_MAX_TOKENS", count, 1)
                .unwrap_or(d.max_tokens),
            token_max_rows: raw
                .number_from("RELAY_TOKEN_MAX_ROWS", count, 1)
                .unwrap_or(d.token_max_rows),
            token_max_bytes: raw
                .number_from("RELAY_TOKEN_MAX_BYTES", "a number of bytes, at least 1", 1)
                .unwrap_or(d.token_max_bytes),
            row_max_age: secs("RELAY_ROW_MAX_AGE_SECS", d.row_max_age),
            max_connections: raw
                .number_from("RELAY_MAX_CONNECTIONS", count, 1)
                .unwrap_or(d.max_connections),
            max_in_flight: raw
                .number_from("RELAY_MAX_IN_FLIGHT", count, 1)
                .unwrap_or(d.max_in_flight),
            head_timeout: secs("RELAY_HEAD_TIMEOUT_SECS", d.head_timeout),
            request_timeout: secs("RELAY_REQUEST_TIMEOUT_SECS", d.request_timeout),
            conn_max: secs("RELAY_CONN_MAX_SECS", d.conn_max),
        }
    }

    /// One token's queue's bounds, rows then bytes, as the database counts.
    fn queue_bounds(&self) -> (i64, i64) {
        let count = |bound| i64::try_from(bound).unwrap_or(i64::MAX);
        (count(self.token_max_rows), count(self.token_max_bytes))
    }

    /// The time a row must have been received after to stay queued, as the
    /// relay writes a row's time; `None` when the age reaches before any
    /// time a row could hold.
    fn oldest_kept(&self) -> Option<String> {
        let age = chrono::TimeDelta::from_std(self.row_max_age).ok()?;
        Some(chrono::Utc::now().checked_sub_signed(age)?.to_rfc3339())
    }
}

/// Shared relay state.
#[derive(Clone)]
pub struct RelayState {
    /// Payload queue database.
    pub pool: SqlitePool,
    /// Admin bearer for `POST /register` (None disables the route).
    pub admin_token: Option<Arc<String>>,
    /// When false, `/pull` with an unknown token auto-registers it.
    pub require_register: bool,
    /// What a token, a request and a connection may cost.
    pub limits: RelayLimits,
    /// The places of the requests in flight, `limits.max_in_flight` of them
    /// ([`RelayState::place`]).
    in_flight: Arc<Semaphore>,
    /// The gate over the table's tokens and `asked`, so what is read or
    /// written of one and noted in the other is one step. Many tokens of
    /// the table ask at once ([`RelayState::asks`]), and the admin's
    /// registrations with them; a first pull's registration, the choice of
    /// a place included, is alone ([`register_by_pull`]). Taken after a
    /// place in flight and before a connection of `pool`, everywhere.
    gate: Arc<RwLock<()>>,
    /// When this state was made: the zero of `full_told`, and the time a
    /// token not in `asked` counts as asked at.
    since: Instant,
    /// When each token last pulled or was registered, as far as this run of
    /// the relay knows. Only a token of the table is written here, under
    /// `gate`, and one that loses its place there loses it here.
    asked: Arc<Mutex<HashMap<String, Instant>>>,
    /// How long a token has not asked when a new one may take its place:
    /// [`IDLE_AFTER`], but in a test.
    idle_after: Duration,
    /// The second after `since`, plus one, at which the operator was last
    /// told that registration is full; 0 while never.
    full_told: Arc<AtomicU64>,
}

/// How long the operator is not told again that registration is full.
const FULL_TOLD_EVERY_SECS: u64 = 3_600;

/// How long a token has not pulled, as far as this run of the relay knows,
/// when a new token may take its place in a full table.
const IDLE_AFTER: Duration = Duration::from_secs(24 * 3_600);

impl RelayState {
    /// The relay's state over `pool` under `limits`.
    #[must_use]
    pub fn new(
        pool: SqlitePool,
        admin_token: Option<Arc<String>>,
        require_register: bool,
        limits: RelayLimits,
    ) -> Self {
        Self {
            pool,
            admin_token,
            require_register,
            limits,
            in_flight: Arc::new(Semaphore::new(limits.max_in_flight as usize)),
            gate: Arc::default(),
            since: Instant::now(),
            asked: Arc::default(),
            idle_after: IDLE_AFTER,
            full_told: Arc::new(AtomicU64::new(0)),
        }
    }

    /// A place among the requests in flight, given back when what this
    /// returns is dropped. A door takes one around its checks and its work
    /// on the database and never while a body arrives, so a caller that
    /// sends slowly holds none.
    async fn place(&self) -> Option<SemaphorePermit<'_>> {
        self.in_flight.acquire().await.ok()
    }

    /// The times in `asked`; a thread that panicked holding them left them
    /// whole.
    fn asked(&self) -> MutexGuard<'_, HashMap<String, Instant>> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `token`, which the table holds, asked now.
    fn note_asked(&self, token: &str) {
        let now = Instant::now();
        let mut asked = self.asked();
        if let Some(at) = asked.get_mut(token) {
            *at = now;
        } else {
            asked.insert(token.to_string(), now);
        }
    }

    /// Whether the table holds `token`, which then asked now: one step
    /// beside a first pull that takes a place, so a token this answers
    /// `true` for is not the one replaced.
    async fn asks(&self, token: &str) -> Result<bool, sqlx::Error> {
        let _shared = self.gate.read().await;
        let registered = token_registered(&self.pool, token).await?;
        if registered {
            self.note_asked(token);
        }
        Ok(registered)
    }

    /// Of `tokens`, the ones that have not asked for longer than
    /// `idle_after`, the one that asked least recently first.
    fn idle(&self, tokens: Vec<String>) -> Vec<String> {
        let asked = self.asked();
        let mut idle: Vec<(Instant, String)> = tokens
            .into_iter()
            .map(|token| (asked.get(&token).copied().unwrap_or(self.since), token))
            .filter(|(at, _)| at.elapsed() > self.idle_after)
            .collect();
        // Stable: tokens of one time stay in the order they were given.
        idle.sort_by_key(|(at, _)| *at);
        idle.into_iter().map(|(_, token)| token).collect()
    }

    /// Whether a refusal at `now` (seconds after `since`) is one the
    /// operator is told of: the first, and then the first of each hour.
    /// Of callers that ask at once, one is answered `true`.
    fn tell_full(&self, now: u64) -> bool {
        let told = self.full_told.load(Ordering::Relaxed);
        let due = told == 0 || now.saturating_add(1) >= told.saturating_add(FULL_TOLD_EVERY_SECS);
        due && self
            .full_told
            .compare_exchange(
                told,
                now.saturating_add(1),
                Ordering::Relaxed,
                Ordering::Relaxed,
            )
            .is_ok()
    }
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

/// Delete every queued payload older than `limits.row_max_age`, whatever
/// its token: the relay's pass at start. Returns how many, logged at info
/// with that count alone. A failure is logged at warn and is `0`: the relay
/// starts, and the rows stay for their tokens' next requests.
pub async fn drop_aged_rows(pool: &SqlitePool, limits: &RelayLimits) -> u64 {
    let Some(oldest_kept) = limits.oldest_kept() else {
        return 0;
    };
    let aged = sqlx::query("DELETE FROM payloads WHERE received_at < ?")
        .bind(oldest_kept)
        .execute(pool)
        .await;
    match aged.map(|aged| aged.rows_affected()) {
        Ok(0) => 0,
        Ok(aged) => {
            tracing::info!(
                marker = "relay_rows_aged",
                count = aged,
                "relay: payloads past their age deleted at start"
            );
            aged
        }
        Err(e) => {
            tracing::warn!(
                marker = "relay_rows_aged_failed",
                error = %e,
                "relay: payloads past their age not deleted at start"
            );
            0
        }
    }
}

/// How many of a token's oldest rows one request looks at for their age:
/// rows are queued in the order of their times, so the aged ones are the
/// oldest, and a request's work on them is bounded.
const AGED_LOOK: i64 = 200;

/// Delete `token`'s payloads older than the limit among its [`AGED_LOOK`]
/// oldest: its pass at each pull and callback. A failure is logged and the
/// request goes on; the rows stay for the next.
async fn drop_aged_of(state: &RelayState, token: &str) {
    let Some(oldest_kept) = state.limits.oldest_kept() else {
        return;
    };
    let aged = sqlx::query(
        "DELETE FROM payloads WHERE token = ?1 AND received_at < ?2 AND id IN \
         (SELECT id FROM payloads WHERE token = ?1 ORDER BY id LIMIT ?3)",
    )
    .bind(token)
    .bind(oldest_kept)
    .bind(AGED_LOOK)
    .execute(&state.pool)
    .await;
    match aged {
        Ok(aged) if aged.rows_affected() > 0 => tracing::info!(
            marker = "relay_rows_aged",
            count = aged.rows_affected(),
            "relay: a token's payloads past their age deleted"
        ),
        Ok(_) => {}
        Err(e) => tracing::error!(error = %e, "relay: aged delete failed"),
    }
}

/// The most bytes of an accepted caller's body a `POST` door reads, and so
/// the most bytes of one queued payload (the module's "The body's bound").
const BODY_LIMIT: usize = 1_000_000;

/// The most rows of one page of `GET /pull`.
const PAGE_MAX_ROWS: i64 = 100;

/// The most bytes the bodies of one page of `GET /pull` hold together; its
/// first row is returned whatever its length.
const PAGE_MAX_BYTES: i64 = 1_048_576;

/// Build the relay router.
pub fn make_relay_router(state: RelayState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/arc-callback", post(arc_callback))
        .route("/pull", get(pull))
        .route("/register", post(register))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn_with_state(state.clone(), in_time))
        .with_state(state)
}

/// Every request's bound: it is answered in `RELAY_REQUEST_TIMEOUT_SECS`,
/// its body's reading and its wait for a place in flight included. One that
/// takes longer is answered 408 `TIMEOUT` and what it was doing is dropped.
async fn in_time(State(state): State<RelayState>, request: Request, next: Next) -> Response {
    match tokio::time::timeout(state.limits.request_timeout, next.run(request)).await {
        Ok(answer) => answer,
        Err(_) => err(
            StatusCode::REQUEST_TIMEOUT,
            "TIMEOUT",
            "the request took too long",
        ),
    }
}

/// What a `POST` door answers: its answer, or its refusal, at the first `?`
/// that meets one.
type Answered<T = Response> = axum::response::Result<T>;

/// An accepted caller's request, read in the framework's order by its own
/// extractors, so their refusals are the ones the relay has always given:
/// the content type is judged ([`Accepted::json`]) before a byte is read
/// ([`Accepted::bytes`]), and the bytes are parsed last ([`read_json`]). A
/// door calls these only after it has judged the caller's token: nothing
/// before them asks the request for a byte of its body, and a handler that
/// named an extractor of the body among its arguments would read it first.
struct Accepted {
    head: Parts,
    body: Body,
}

impl Accepted {
    /// The request, when its content type is JSON's.
    async fn json(request: Request) -> Result<Self, MissingJsonContentType> {
        let (head, body) = request.into_parts();
        // The extractor judges the content type before it reads: asked of
        // the head alone, it says so here, and what it says of no body is
        // not kept.
        let no_body = Request::from_parts(head.clone(), Body::empty());
        match Json::<IgnoredAny>::from_request(no_body, &()).await {
            Err(JsonRejection::MissingJsonContentType(not_json)) => Err(not_json),
            _ => Ok(Self { head, body }),
        }
    }

    /// The bytes the request's head says its body holds; 0 when it does not
    /// say.
    fn declared(&self) -> u64 {
        self.body.size_hint().lower()
    }

    /// The body's bytes, read under [`BODY_LIMIT`].
    async fn bytes(self) -> Result<Bytes, BytesRejection> {
        Bytes::from_request(Request::from_parts(self.head, self.body), &()).await
    }
}

/// What `T` reads of `body` as JSON.
fn read_json<T: DeserializeOwned>(body: &[u8]) -> Result<T, JsonRejection> {
    Json::from_bytes(body).map(|Json(read)| read)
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

/// Register `token` for the admin, noted as asked now.
async fn register_token(state: &RelayState, token: &str) -> Result<(), sqlx::Error> {
    let _shared = state.gate.read().await;
    sqlx::query("INSERT OR IGNORE INTO tokens (token, created_at) VALUES (?, ?)")
        .bind(token)
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(&state.pool)
        .await?;
    state.note_asked(token);
    Ok(())
}

/// Register `token` by its pull, one such pull at a time: while the table
/// holds fewer than `max_tokens`; at the bound, in the place of an idle
/// token ([`take_an_idle_place`]). One that another pull has registered
/// since the caller asked is registered already. `false`: nothing was
/// written.
async fn register_by_pull(state: &RelayState, token: &str) -> Result<bool, sqlx::Error> {
    let _alone = state.gate.write().await;
    let registered = token_registered(&state.pool, token).await?
        || sqlx::query(
            "INSERT INTO tokens (token, created_at) \
             SELECT ?1, ?2 WHERE (SELECT COUNT(*) FROM tokens) < ?3",
        )
        .bind(token)
        .bind(chrono::Utc::now().to_rfc3339())
        .bind(i64::try_from(state.limits.max_tokens).unwrap_or(i64::MAX))
        .execute(&state.pool)
        .await?
        .rows_affected()
            > 0
        || take_an_idle_place(state, token).await?;
    if registered {
        state.note_asked(token);
    }
    Ok(registered)
}

/// In a full table, write `token` over the token that asked least recently,
/// when that was longer ago than the state's `idle_after` as far as this
/// run of the relay knows (one that has not asked since the relay started
/// counts from the start) and its queue holds no payload; one whose
/// payloads are all past their age holds none, and they are deleted first.
/// The count of tokens stays what it was. The token written over is one not
/// in the table from then on: its wallet's next pull registers it as any
/// new one. Called alone under the gate, it also leaves in `asked` the
/// table's tokens only. `false`: no token's place could be taken.
async fn take_an_idle_place(state: &RelayState, token: &str) -> Result<bool, sqlx::Error> {
    if state.since.elapsed() <= state.idle_after {
        return Ok(false);
    }
    // A token's newest payload is its last, so one probe of the index tells
    // whether its queue holds any within the age.
    let oldest_kept = state.limits.oldest_kept().unwrap_or_default();
    let table: Vec<(String, bool)> = sqlx::query_as(
        "SELECT token, COALESCE((SELECT received_at < ?1 FROM payloads \
         WHERE payloads.token = tokens.token ORDER BY id DESC LIMIT 1), TRUE) \
         FROM tokens ORDER BY created_at, token",
    )
    .bind(&oldest_kept)
    .fetch_all(&state.pool)
    .await?;
    let held: HashSet<&str> = table.iter().map(|(token, _)| token.as_str()).collect();
    state
        .asked()
        .retain(|token, _| held.contains(token.as_str()));
    let empty = table.into_iter().filter(|(_, empty)| *empty);
    for idle in state.idle(empty.map(|(token, _)| token).collect()) {
        sqlx::query("DELETE FROM payloads WHERE token = ? AND received_at < ?")
            .bind(&idle)
            .bind(&oldest_kept)
            .execute(&state.pool)
            .await?;
        // Judged again in the statement that writes: a payload may have been
        // queued since the read.
        let replaced = sqlx::query(
            "UPDATE tokens SET token = ?1, created_at = ?2 WHERE token = ?3 \
             AND NOT EXISTS (SELECT 1 FROM payloads WHERE token = ?3)",
        )
        .bind(token)
        .bind(chrono::Utc::now().to_rfc3339())
        .bind(&idle)
        .execute(&state.pool)
        .await?
        .rows_affected();
        if replaced > 0 {
            state.asked().remove(&idle);
            tracing::info!(
                marker = "relay_token_replaced",
                idle_secs = state.idle_after.as_secs(),
                "relay: a new token took the place of one idle longer than this"
            );
            return Ok(true);
        }
    }
    Ok(false)
}

fn err(status: StatusCode, code: &str, msg: &str) -> Response {
    (status, Json(json!({"code": code, "message": msg}))).into_response()
}

/// The answer to a token that is not in the table, at a door that
/// registers none.
fn unknown_token() -> Response {
    err(
        StatusCode::UNAUTHORIZED,
        "UNKNOWN_TOKEN",
        "token not registered",
    )
}

/// The answer when the table could not be asked for a token, logged.
fn lookup_failed(e: &sqlx::Error) -> Response {
    tracing::error!(error = %e, "relay: token lookup failed");
    storage_error()
}

fn storage_error() -> Response {
    err(
        StatusCode::INTERNAL_SERVER_ERROR,
        "DB_ERROR",
        "storage error",
    )
}

/// The answer to a callback whose token's queue is at a bound.
fn queue_full() -> Response {
    err(
        StatusCode::TOO_MANY_REQUESTS,
        "QUEUE_FULL",
        "this token's queue is full until its wallet pulls",
    )
}

/// The answer to a callback longer than [`BODY_LIMIT`].
fn too_large() -> Response {
    err(
        StatusCode::PAYLOAD_TOO_LARGE,
        "TOO_LARGE",
        "payload too large",
    )
}

/// `POST /arc-callback` — queue a callback payload for its token. In this
/// order: the token is judged, from the headers and the `tokens` table; its
/// queue is asked whether it has room; the request's content type and the
/// length it declares are judged; the body is read, and checked to be JSON
/// with nothing kept of it but the two words the log shows; its bytes are
/// queued, when the queue still has room for them.
#[allow(clippy::result_large_err)] // The framework's own refusal type.
async fn arc_callback(State(state): State<RelayState>, request: Request) -> Answered {
    let Some(token) = extract_callback_token(request.headers()) else {
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "NO_TOKEN",
            "missing callback token",
        )
        .into());
    };
    judge_caller(&state, &token).await?;

    let accepted = Accepted::json(request).await?;
    if accepted.declared() > BODY_LIMIT as u64 {
        return Err(too_large().into());
    }
    let body = match accepted.bytes().await {
        Ok(body) => body,
        Err(long) if long.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return Err(too_large().into())
        }
        Err(unread) => return Err(unread.into()),
    };

    let _place = state.place().await;
    let words = read_json::<CallbackWords>(&body)?;
    if nested_deeper_than(NESTING_MAX, &body) {
        return Err((StatusCode::BAD_REQUEST, TOO_DEEP).into());
    }
    Ok(queue(&state, &token, &body, &words).await)
}

/// Before a byte of a callback's body is read: whether its token is in the
/// table, and whether the token's queue, once its aged rows are gone, is
/// under both its bounds.
#[allow(clippy::result_large_err)] // The framework's own refusal type.
async fn judge_caller(state: &RelayState, token: &str) -> Answered<()> {
    let _place = state.place().await;
    match token_registered(&state.pool, token).await {
        Ok(true) => {}
        // Unknown token: never store unsolicited data.
        Ok(false) => return Err(unknown_token().into()),
        Err(e) => return Err(lookup_failed(&e).into()),
    }
    drop_aged_of(state, token).await;
    let (max_rows, max_bytes) = state.limits.queue_bounds();
    let full = sqlx::query_scalar(
        "SELECT COUNT(*) >= ?2 OR COALESCE(SUM(octet_length(body)), 0) >= ?3 \
         FROM payloads WHERE token = ?1",
    )
    .bind(token)
    .bind(max_rows)
    .bind(max_bytes)
    .fetch_one(&state.pool)
    .await;
    match full {
        Ok(false) => Ok(()),
        Ok(true) => Err(queue_full().into()),
        Err(e) => {
            tracing::error!(error = %e, "relay: queue read failed");
            Err(storage_error().into())
        }
    }
}

/// Queue an accepted caller's body, as its own bytes, for its token: only
/// while the table holds the token (it may have lost its place while the
/// body arrived), the queue holds fewer rows than its bound and the body
/// fits under its bound of bytes, judged and written in one statement.
async fn queue(state: &RelayState, token: &str, body: &[u8], words: &CallbackWords) -> Response {
    // What parsed as JSON is text.
    let Ok(body) = std::str::from_utf8(body) else {
        return err(StatusCode::BAD_REQUEST, "NOT_TEXT", "payload is not text");
    };
    let (max_rows, max_bytes) = state.limits.queue_bounds();
    let queued = sqlx::query(
        "INSERT INTO payloads (token, received_at, body) SELECT ?1, ?2, ?3 WHERE \
         EXISTS (SELECT 1 FROM tokens WHERE token = ?1) AND \
         (SELECT COUNT(*) < ?4 AND COALESCE(SUM(octet_length(body)), 0) + octet_length(?3) <= ?5 \
          FROM payloads WHERE token = ?1)",
    )
    .bind(token)
    .bind(chrono::Utc::now().to_rfc3339())
    .bind(body)
    .bind(max_rows)
    .bind(max_bytes)
    .execute(&state.pool)
    .await;
    match queued {
        Ok(queued) if queued.rows_affected() == 0 => {
            match token_registered(&state.pool, token).await {
                Ok(true) => queue_full(),
                Ok(false) => unknown_token(),
                Err(e) => lookup_failed(&e),
            }
        }
        Ok(_) => {
            let txid = words.txid.as_deref().unwrap_or(NOT_SHOWN);
            let status = words.status.as_deref().unwrap_or(NOT_SHOWN);
            tracing::info!(
                marker = "relay_payload_queued",
                txid = %txid,
                tx_status = %status,
                "relay: payload queued"
            );
            (StatusCode::OK, Json(json!({"ok": true}))).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "relay: payload insert failed");
            storage_error()
        }
    }
}

/// What the log shows for a callback's `txid` or `txStatus` that is absent,
/// not a string or not in its shape.
const NOT_SHOWN: &str = "?";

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
    let _place = state.place().await;

    // Auto-register on first pull (unless RELAY_REQUIRE_REGISTER).
    match state.asks(&q.token).await {
        Ok(true) => {}
        Ok(false) if !state.require_register => {
            if let Err(why) = token_shape(&q.token) {
                return err(StatusCode::BAD_REQUEST, "WEAK_TOKEN", why);
            }
            match register_by_pull(&state, &q.token).await {
                Ok(true) => tracing::info!("relay: auto-registered new token on first pull"),
                Ok(false) => return registration_full(&state),
                Err(e) => {
                    tracing::error!(error = %e, "relay: auto-register failed");
                    return storage_error();
                }
            }
        }
        Ok(false) => return unknown_token(),
        Err(e) => return lookup_failed(&e),
    }

    drop_aged_of(&state, &q.token).await;
    if let Some(ack) = q.ack {
        if let Err(e) = sqlx::query("DELETE FROM payloads WHERE token = ? AND id <= ?")
            .bind(&q.token)
            .bind(ack)
            .execute(&state.pool)
            .await
        {
            tracing::error!(error = %e, "relay: ack delete failed");
            return storage_error();
        }
    }

    match page(&state.pool, &q.token, q.after).await {
        Ok(rows) => {
            let items: Vec<PageRow<'_>> = rows
                .iter()
                .map(|(id, received_at, body)| PageRow {
                    id: *id,
                    payload: stored_payload(*id, body),
                    received_at: String::from_utf8_lossy(received_at),
                })
                .collect();
            (StatusCode::OK, Json(items)).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "relay: pull query failed");
            storage_error()
        }
    }
}

/// The answer to a pull that would register a token while the table is
/// full, and the operator's line, when one is due.
fn registration_full(state: &RelayState) -> Response {
    if state.tell_full(state.since.elapsed().as_secs()) {
        tracing::warn!(
            marker = "relay_registration_full",
            max_tokens = state.limits.max_tokens,
            "relay: the tokens table holds RELAY_MAX_TOKENS tokens and none is idle for a day \
             with an empty queue; a token not in it is not registered by its pull until one \
             is, the setting is raised or it is registered at /register"
        );
    }
    err(
        StatusCode::SERVICE_UNAVAILABLE,
        "REGISTRATION_FULL",
        "this relay registers no new token by a pull now",
    )
}

/// One page of `token`'s queue after `after`: its first [`PAGE_MAX_ROWS`]
/// rows at most and, of those, the ones whose bodies hold
/// [`PAGE_MAX_BYTES`] together at most; the first is returned whatever its
/// length, so a puller always moves. The lengths are read first and the
/// bodies only of the rows that fit. The puller's next pull, from its new
/// cursor, reads the rows after them.
async fn page(pool: &SqlitePool, token: &str, after: i64) -> Result<Vec<StoredRow>, sqlx::Error> {
    let lengths: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, octet_length(body) FROM payloads WHERE token = ? AND id > ? ORDER BY id LIMIT ?",
    )
    .bind(token)
    .bind(after)
    .bind(PAGE_MAX_ROWS)
    .fetch_all(pool)
    .await?;
    let mut bytes = 0_i64;
    let mut last = None;
    for (id, length) in lengths {
        bytes = bytes.saturating_add(length);
        if last.is_some() && bytes > PAGE_MAX_BYTES {
            break;
        }
        last = Some(id);
    }
    let Some(last) = last else {
        return Ok(Vec::new());
    };
    // The body and the time as their bytes: a row whose body is not text
    // fails in `stored_payload`, alone, and one whose time is not text is
    // shown with what is not text replaced. Neither fails the read of the
    // whole page.
    sqlx::query_as(
        "SELECT id, received_at, body FROM payloads WHERE token = ? AND id > ? AND id <= ? ORDER BY id",
    )
    .bind(token)
    .bind(after)
    .bind(last)
    .fetch_all(pool)
    .await
}

/// A stored row as the page reads it: its id, its time and its body, the
/// last two as their bytes.
type StoredRow = (i64, Vec<u8>, Vec<u8>);

/// A row as the page answers it, its members in the order the answer has
/// always had. The payload is the stored body's own text, checked to be
/// JSON and not built into a value.
#[derive(Serialize)]
struct PageRow<'a> {
    id: i64,
    payload: Option<&'a RawValue>,
    #[serde(rename = "receivedAt")]
    received_at: Cow<'a, str>,
}

/// A stored row's payload, checked to be JSON. Every row was JSON when the
/// relay stored it; one that no longer parses fails alone. Its payload is
/// `null`, the answer such a row has always had, so the puller's cursor
/// passes it and its `ack` deletes it, and the rest of the page is
/// returned. The row is named at warn by its id, its length and where the
/// parse stopped, never by its bytes.
fn stored_payload(id: i64, body: &[u8]) -> Option<&RawValue> {
    serde_json::from_slice(body)
        .map_err(|e| {
            tracing::warn!(
                marker = "relay_stored_payload_unparsed",
                id,
                len = body.len(),
                kind = ?e.classify(),
                line = e.line(),
                column = e.column(),
                "relay: a stored payload does not parse; returned as null"
            );
        })
        .ok()
}

#[derive(Debug, Deserialize)]
struct RegisterBody {
    token: String,
}

/// `POST /register {"token": "..."}` with the admin bearer. The bearer is
/// judged first, from the headers, in a time that does not tell how much
/// of it was right; the body is read only for the admin.
#[allow(clippy::result_large_err)] // The framework's own refusal type.
async fn register(State(state): State<RelayState>, request: Request) -> Answered {
    let Some(admin) = state.admin_token.as_ref() else {
        return Err(err(
            StatusCode::NOT_FOUND,
            "REGISTER_DISABLED",
            "set RELAY_ADMIN_TOKEN to enable /register",
        )
        .into());
    };

    let provided = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let is_admin =
        provided.is_some_and(|provided| bool::from(provided.as_bytes().ct_eq(admin.as_bytes())));
    if !is_admin {
        return Err(err(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "bad admin token").into());
    }

    let body = Accepted::json(request).await?.bytes().await?;
    let _place = state.place().await;
    let RegisterBody { token } = read_json(&body)?;
    if let Err(why) = token_shape(&token) {
        return Err(err(StatusCode::BAD_REQUEST, "WEAK_TOKEN", why).into());
    }

    match register_token(&state, &token).await {
        Ok(()) => Ok((StatusCode::OK, Json(json!({"ok": true}))).into_response()),
        Err(e) => {
            tracing::error!(error = %e, "relay: register failed");
            Err(storage_error().into())
        }
    }
}

#[cfg(test)]
mod tests;
