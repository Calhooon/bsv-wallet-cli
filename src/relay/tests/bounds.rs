//! What a token, a request and a connection may cost the relay: each bound
//! of the module's "What a token costs", and what the bounds leave as it
//! was.

use super::*;
use crate::relay::read::Dropped;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A relay over a fresh file, asked through its router.
struct Relay {
    router: Router,
    state: RelayState,
    pool: SqlitePool,
    _dir: tempfile::TempDir,
}

/// The admin bearer of the relays here that have one.
const ADMIN: &str = "admin-secret-0123";

impl Relay {
    /// A relay under `limits`, auto-registration on, [`ADMIN`] its admin
    /// bearer, and `tokens` registered by their first pulls.
    async fn pulled_by(limits: RelayLimits, tokens: &[&str]) -> Self {
        Self::idle_after(IDLE_AFTER, limits, tokens).await
    }

    /// The same, where a token that has not asked for longer than `idle` may
    /// lose its place.
    async fn idle_after(idle: Duration, limits: RelayLimits, tokens: &[&str]) -> Self {
        let (mut state, dir) = state_under(limits, false, Some(ADMIN)).await;
        state.idle_after = idle;
        let relay = Self {
            pool: state.pool.clone(),
            router: make_relay_router(state.clone()),
            state,
            _dir: dir,
        };
        for token in tokens {
            assert_eq!(relay.pull(token, 0, None).await, json(StatusCode::OK, "[]"));
        }
        relay
    }

    /// A relay that started 48 hours ago and holds `max_tokens` tokens at
    /// most: `tokens`, each registered and last heard from that many hours
    /// ago. Its database is asked over one connection, first come first
    /// served, so requests that arrive together take turns at each statement
    /// ([`Relay::after`]).
    async fn of_two_days(max_tokens: u64, tokens: &[(&str, u64)]) -> Self {
        let limits = RelayLimits {
            max_tokens,
            ..RelayLimits::default()
        };
        let (mut state, dir) = state_under(limits, false, Some(ADMIN)).await;
        state.pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::new().filename(dir.path().join("relay.db")))
            .await
            .unwrap();
        let hours_ago = |hours| Instant::now().checked_sub(Duration::from_hours(hours));
        state.since = hours_ago(48).unwrap();
        for (token, hours) in tokens {
            write_token(&state.pool, token).await;
            let at = hours_ago(*hours).unwrap();
            state.asked().insert((*token).to_string(), at);
        }
        Self {
            pool: state.pool.clone(),
            router: make_relay_router(state.clone()),
            state,
            _dir: dir,
        }
    }

    /// What `request` answers when it begins `turns` statements late.
    async fn after<T>(&self, turns: usize, request: impl std::future::Future<Output = T>) -> T {
        for _ in 0..turns {
            sqlx::query("SELECT 1").execute(&self.pool).await.unwrap();
        }
        request.await
    }

    /// What the pulls of `one` and `other` answer together, each begun its
    /// number of `turns` late.
    async fn pull_both(&self, turns: (usize, usize), one: &str, other: &str) -> [Answer; 2] {
        let (one, other) = tokio::join!(
            self.after(turns.0, self.pull(one, 0, None)),
            self.after(turns.1, self.pull(other, 0, None)),
        );
        [one, other]
    }

    /// The same where there is a place for each: both are answered.
    async fn both_answered(&self, turns: (usize, usize), one: &str, other: &str) {
        let empty = [(); 2].map(|()| json(StatusCode::OK, "[]"));
        assert_eq!(self.pull_both(turns, one, other).await, empty, "{turns:?}");
    }

    /// The same where there is one place for the two: one is answered and
    /// the other told there is none. The one answered.
    async fn one_of_both<'a>(
        &self,
        turns: (usize, usize),
        one: &'a str,
        other: &'a str,
    ) -> &'a str {
        let answers = self.pull_both(turns, one, other).await;
        let empty = json(StatusCode::OK, "[]");
        let full = json(StatusCode::SERVICE_UNAVAILABLE, REGISTRATION_FULL);
        if answers == [empty.clone(), full.clone()] {
            return one;
        }
        assert_eq!(answers, [full, empty], "{turns:?}");
        other
    }

    /// The tokens of the table, in order; the relay's memory holds a time
    /// for these and for no other.
    async fn tokens(&self) -> Vec<String> {
        let table: Vec<String> = sqlx::query_scalar("SELECT token FROM tokens ORDER BY token")
            .fetch_all(&self.pool)
            .await
            .unwrap();
        let mut known: Vec<String> = self.state.asked().keys().cloned().collect();
        known.sort();
        assert_eq!(known, table, "the memory (left) is not the table (right)");
        table
    }

    async fn pull(&self, token: &str, after: i64, ack: Option<i64>) -> Answer {
        answer(&self.router, pull_req(token, after, ack)).await
    }

    /// The ids of the page `token` reads after `after`, acking `ack`.
    async fn page(&self, token: &str, after: i64, ack: Option<i64>) -> Vec<i64> {
        let (status, page) = send(&self.router, pull_req(token, after, ack)).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        let rows = page.as_array().unwrap().iter();
        rows.map(|row| row["id"].as_i64().unwrap()).collect()
    }

    /// A callback for `token` whose body is `body`, byte for byte.
    async fn callback(&self, token: &str, body: &[u8]) -> Answer {
        let bearer = [("authorization", &*format!("Bearer {token}"))];
        let asked = post("/arc-callback", &bearer, Some(JSON), body.to_vec());
        answer(&self.router, asked).await
    }

    /// A callback the relay queues.
    async fn queue(&self, token: &str, body: &[u8]) {
        let got = self.callback(token, body).await;
        assert_eq!(got, json(StatusCode::OK, OK), "a callback of {token}");
    }

    /// A callback the relay refuses because the token's queue is full.
    async fn refuse(&self, token: &str, body: &[u8]) {
        let got = self.callback(token, body).await;
        let full = json(StatusCode::TOO_MANY_REQUESTS, QUEUE_FULL);
        assert_eq!(got, full, "a callback of {token}");
    }

    /// A `POST /register` of `token` under the bearer header `bearer`.
    async fn register(&self, bearer: &str, token: &str) -> Answer {
        let body = serde_json::json!({ "token": token }).to_string();
        let auth = [("authorization", bearer)];
        let asked = post("/register", &auth, Some(JSON), body.into_bytes());
        answer(&self.router, asked).await
    }

    /// `token`'s stored bodies, oldest first.
    async fn stored(&self, token: &str) -> Vec<Vec<u8>> {
        sqlx::query_scalar("SELECT CAST(body AS BLOB) FROM payloads WHERE token = ? ORDER BY id")
            .bind(token)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    /// Store `bodies` for `token` as the relay's own insert would, each
    /// at `time`.
    async fn store(&self, token: &str, time: &str, bodies: &[&str]) {
        for body in bodies {
            sqlx::query("INSERT INTO payloads (token, received_at, body) VALUES (?, ?, ?)")
                .bind(token)
                .bind(time)
                .bind(*body)
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }

    async fn count(&self, table: &'static str) -> i64 {
        let sql = match table {
            "tokens" => "SELECT COUNT(*) FROM tokens",
            _ => "SELECT COUNT(*) FROM payloads",
        };
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }
}

const OK: &str = r#"{"ok":true}"#;
const QUEUE_FULL: &str =
    r#"{"code":"QUEUE_FULL","message":"this token's queue is full until its wallet pulls"}"#;
const TOO_LARGE: &str = r#"{"code":"TOO_LARGE","message":"payload too large"}"#;
const TIMEOUT: &str = r#"{"code":"TIMEOUT","message":"the request took too long"}"#;
const REGISTRATION_FULL: &str =
    r#"{"code":"REGISTRATION_FULL","message":"this relay registers no new token by a pull now"}"#;
const TOO_SHORT: &str = r#"{"code":"WEAK_TOKEN","message":"token too short (min 16 chars)"}"#;
const TOO_LONG: &str = r#"{"code":"WEAK_TOKEN","message":"token too long (max 128 chars)"}"#;
const NOT_PRINTABLE: &str =
    r#"{"code":"WEAK_TOKEN","message":"token must be printable ASCII without spaces"}"#;

fn json(status: StatusCode, body: &str) -> Answer {
    (status, JSON, body.to_string())
}

/// Write `token` in the table as an earlier run of the relay did: this one
/// has not heard from it.
async fn write_token(pool: &SqlitePool, token: &str) {
    sqlx::query("INSERT INTO tokens (token, created_at) VALUES (?, ?)")
        .bind(token)
        .bind(super::TIME)
        .execute(pool)
        .await
        .unwrap();
}

/// Two tokens of a wallet's shape.
fn two_tokens() -> (String, String) {
    ("a".repeat(32), "b".repeat(32))
}

// ---- What must not change ------------------------------------------------

/// A wallet with a generated token (32 hex) registers by its first pull,
/// has its callbacks queued, pulls them and acks them, and every answer it
/// reads is the one it read before the bounds, byte for byte. Written with
/// the helpers the tests had before the bounds, so the same test runs on
/// the relay as it was.
#[tokio::test]
async fn a_generated_tokens_round_trip_is_answered_byte_for_byte() {
    let (state, _dir) = test_state(false, None).await;
    let pool = state.pool.clone();
    let router = make_relay_router(state);
    let tok = "5f0c1d2e3a4b59687766554433221100";

    let empty = (StatusCode::OK, JSON, "[]".to_string());
    assert_eq!(answer(&router, pull_req(tok, 0, None)).await, empty);

    let seen = serde_json::json!({"txid": "ab".repeat(32), "txStatus": "SEEN_ON_NETWORK",
        "timestamp": "2026-12-25T00:00:00Z"});
    let mined = serde_json::json!({"blockHash": "cd".repeat(32), "blockHeight": 850_000,
        "merklePath": "fe".repeat(40), "txStatus": "MINED", "txid": "ab".repeat(32)});
    let queued = (StatusCode::OK, JSON, r#"{"ok":true}"#.to_string());
    for payload in [&seen, &mined] {
        assert_eq!(answer(&router, callback_req(tok, payload)).await, queued);
    }

    let times: Vec<String> = sqlx::query_scalar("SELECT received_at FROM payloads ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    let page = format!(
        r#"[{{"id":1,"payload":{seen},"receivedAt":"{}"}},{{"id":2,"payload":{mined},"receivedAt":"{}"}}]"#,
        times[0], times[1]
    );
    assert_eq!(
        answer(&router, pull_req(tok, 0, None)).await,
        (StatusCode::OK, JSON, page)
    );
    assert_eq!(answer(&router, pull_req(tok, 2, Some(2))).await, empty);
    assert_eq!(answer(&router, pull_req(tok, 0, None)).await, empty);
}

/// `RELAY_REQUIRE_REGISTER=1` as before: a token not in the table is 401
/// `UNKNOWN_TOKEN` at its pull whatever its shape and however full the
/// table is, and nothing is written.
#[tokio::test]
async fn require_register_answers_an_unknown_pull_as_before() {
    let limits = RelayLimits {
        max_tokens: 0,
        ..RelayLimits::default()
    };
    let (state, _dir) = state_under(limits, true, None).await;
    let pool = state.pool.clone();
    let router = make_relay_router(state);
    let unknown = json(StatusCode::UNAUTHORIZED, super::UNKNOWN_TOKEN);
    for token in ["short", "0123456789abcdef0123456789abcdef"] {
        assert_eq!(answer(&router, pull_req(token, 0, None)).await, unknown);
    }
    let registered: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tokens")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(registered, 0);
}

// ---- B1: a token's shape -------------------------------------------------

/// A pull registers a token of the one shape only: 16 to 128 characters,
/// printable ASCII, no space. Another is `/register`'s `WEAK_TOKEN` and
/// nothing is written; `/register` holds a token to the same shape.
#[tokio::test]
async fn both_doors_register_a_token_of_the_one_shape_only() {
    let relay = Relay::pulled_by(RelayLimits::default(), &[]).await;
    let a8 = "a".repeat(8);
    let a16 = "a".repeat(16);

    // As a pull's query spells each.
    let pulls = [
        ("a".repeat(15), TOO_SHORT),
        ("a".repeat(129), TOO_LONG),
        ("a".repeat(4_000), TOO_LONG),
        (format!("{a8}%20{a8}"), NOT_PRINTABLE),
        (format!("{a8}%0A{a8}"), NOT_PRINTABLE),
        (format!("{a16}%1B[2J"), NOT_PRINTABLE),
        (format!("{a16}%C3%A9"), NOT_PRINTABLE),
    ];
    for (token, why) in &pulls {
        let refused = json(StatusCode::BAD_REQUEST, why);
        assert_eq!(relay.pull(token, 0, None).await, refused, "{token:?}");
    }
    let bearer = format!("Bearer {ADMIN}");
    let registers = [
        ("a".repeat(15), TOO_SHORT),
        ("a".repeat(129), TOO_LONG),
        (format!("{a8} {a8}"), NOT_PRINTABLE),
    ];
    for (token, why) in &registers {
        let refused = json(StatusCode::BAD_REQUEST, why);
        assert_eq!(relay.register(&bearer, token).await, refused, "{token:?}");
    }
    assert_eq!(relay.count("tokens").await, 0);

    // The shape's two ends, at both doors; the third, every kind of
    // printable character, as its query spells it.
    let ok = json(StatusCode::OK, "[]");
    for token in [
        "p".repeat(16),
        "p".repeat(128),
        "!~%23$%26*%2B,-./:;=?@_".into(),
    ] {
        assert_eq!(relay.pull(&token, 0, None).await, ok, "{token:?}");
    }
    for token in ["r".repeat(16), "r".repeat(128)] {
        let registered = json(StatusCode::OK, OK);
        assert_eq!(relay.register(&bearer, &token).await, registered);
    }
    assert_eq!(relay.count("tokens").await, 5);
}

/// A token already in the table keeps working whatever its shape: its
/// pulls are answered and its callbacks queued.
#[tokio::test]
async fn a_token_already_registered_keeps_working_whatever_its_shape() {
    let relay = Relay::pulled_by(RelayLimits::default(), &[]).await;
    let long = "x".repeat(300);
    for token in ["t", "with space", long.as_str()] {
        write_token(&relay.pool, token).await;
        let in_a_query = token.replace(' ', "%20");
        assert_eq!(relay.page(&in_a_query, 0, None).await, [0_i64; 0]);
        relay.queue(token, br#"{"txStatus":"MINED"}"#).await;
        assert_eq!(relay.page(&in_a_query, 0, None).await.len(), 1, "{token:?}");
    }
}

// ---- B2: the tokens that register themselves -------------------------------

/// At the defaults: 1,000 tokens register by their pulls and the 1,001st
/// does not. It is 503 `REGISTRATION_FULL`, nothing is written for it, and
/// the operator is told once for the refusals of one hour. The tokens in
/// the table pull as before, and `/register` is not refused.
#[tokio::test]
async fn the_1001st_token_is_not_registered_by_its_pull() {
    let (markers, _capture) = crate::test_support::Markers::capture();
    let relay = Relay::pulled_by(RelayLimits::default(), &[]).await;
    let token = |n: u32| format!("{n:032x}");
    let empty = json(StatusCode::OK, "[]");

    for n in 0..1_000 {
        assert_eq!(relay.pull(&token(n), 0, None).await, empty, "token {n}");
    }
    assert_eq!(relay.count("tokens").await, 1_000);

    let full = json(StatusCode::SERVICE_UNAVAILABLE, REGISTRATION_FULL);
    for n in [1_000, 1_001, 1_000] {
        assert_eq!(relay.pull(&token(n), 0, None).await, full);
    }
    assert_eq!(relay.count("tokens").await, 1_000);
    let told = markers.named("relay_registration_full");
    let levels: Vec<_> = told.iter().map(|line| line.level).collect();
    assert_eq!(levels, [Some(tracing::Level::WARN)], "{told:?}");
    assert_eq!(told[0].fields["max_tokens"], "1000");

    // A token of the table is served, and its callbacks queued.
    assert_eq!(relay.pull(&token(999), 0, None).await, empty);
    relay.queue(&token(0), b"{}").await;

    // The admin's door is not refused by the bound, and its token pulls.
    let (bearer, admins) = (format!("Bearer {ADMIN}"), token(5_000));
    let registered = relay.register(&bearer, &admins).await;
    assert_eq!(registered, json(StatusCode::OK, OK));
    assert_eq!(relay.pull(&token(5_000), 0, None).await, empty);
}

/// The operator is told that registration is full at the first refusal and
/// then at the first of each hour after, not at each.
#[tokio::test]
async fn a_full_registration_is_told_once_and_then_once_an_hour() {
    let (state, _dir) = state_under(RelayLimits::default(), false, None).await;
    let told: Vec<bool> = [0, 0, 1, 3_599, 3_600, 3_601, 7_199, 7_200]
        .into_iter()
        .map(|second| state.tell_full(second))
        .collect();
    assert_eq!(told, [true, false, false, false, true, false, false, true]);
}

/// In a full table a new token takes the place of the one that asked least
/// recently. The one that lost it is a token not in the table: its next
/// callback is 401 `UNKNOWN_TOKEN`, and its next pull registers it as any
/// new one. The operator reads that it happened, and no token.
#[tokio::test]
async fn a_new_token_takes_the_place_of_the_one_idle_longest() {
    let (markers, _capture) = crate::test_support::Markers::capture();
    let limits = RelayLimits {
        max_tokens: 3,
        ..RelayLimits::default()
    };
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| name.repeat(32));
    let relay = Relay::idle_after(Duration::ZERO, limits, &[&a, &b, &c]).await;
    let empty = json(StatusCode::OK, "[]");
    assert_eq!(relay.pull(&a, 0, None).await, empty);

    assert_eq!(relay.pull(&d, 0, None).await, empty);
    assert_eq!(relay.count("tokens").await, 3);
    let unknown = json(StatusCode::UNAUTHORIZED, super::UNKNOWN_TOKEN);
    assert_eq!(relay.callback(&b, b"{}").await, unknown);
    for token in [&a, &c, &d] {
        relay.queue(token, b"{}").await;
    }
    let lines = markers.named("relay_token_replaced");
    let info = Some(tracing::Level::INFO);
    assert!(lines.len() == 1 && lines[0].level == info, "{lines:?}");
    let all = format!("{:?}", markers.all());
    assert!([&a, &b, &c, &d].iter().all(|t| !all.contains(*t)), "{all}");

    assert_eq!(relay.page(&d, 1, Some(9)).await, [0_i64; 0]);
    assert_eq!(relay.pull(&b, 0, None).await, empty);
    assert_eq!(relay.callback(&d, b"{}").await, unknown);
}

/// A token's idle time is what this run of the relay knows of it: one that
/// has not asked since the start counts from the start, and a pull and a
/// registration by the admin each count as asking.
#[tokio::test]
async fn a_token_keeps_its_place_while_it_has_asked_within_the_age() {
    let limits = RelayLimits {
        max_tokens: 2,
        ..RelayLimits::default()
    };
    let idle = Duration::from_millis(1_500);
    let relay = Relay::idle_after(idle, limits, &[]).await;
    let [pulls, silent, new, newer, admins] = ["1", "2", "3", "4", "5"].map(|name| name.repeat(32));
    for token in [&pulls, &silent] {
        write_token(&relay.pool, token).await;
    }
    let empty = json(StatusCode::OK, "[]");
    let full = json(StatusCode::SERVICE_UNAVAILABLE, REGISTRATION_FULL);
    assert_eq!(relay.pull(&new, 0, None).await, full);

    tokio::time::sleep(idle + Duration::from_millis(50)).await;
    assert_eq!(relay.pull(&pulls, 0, None).await, empty);
    assert_eq!(relay.pull(&new, 0, None).await, empty);
    let unknown = json(StatusCode::UNAUTHORIZED, super::UNKNOWN_TOKEN);
    assert_eq!(relay.callback(&silent, b"{}").await, unknown);
    relay.queue(&pulls, b"{}").await;

    // The admin's door writes a token past the bound and takes no place,
    // and the token it wrote is not idle.
    let registered = relay.register(&format!("Bearer {ADMIN}"), &admins).await;
    assert_eq!(registered, json(StatusCode::OK, OK));
    assert_eq!(relay.count("tokens").await, 3);
    assert_eq!(relay.pull(&newer, 0, None).await, full);
    assert_eq!(relay.count("tokens").await, 3);
}

/// A token whose queue holds a payload keeps its place however long it has
/// not asked; payloads past their age hold no place, and go with it.
#[tokio::test]
async fn a_token_whose_queue_holds_a_payload_keeps_its_place() {
    let limits = RelayLimits {
        max_tokens: 1,
        ..HOUR
    };
    let (held, new) = two_tokens();
    let relay = Relay::idle_after(Duration::ZERO, limits, &[&held]).await;
    relay.store(&held, &ago(7_200), &["{}"; 2]).await;
    relay.store(&held, &ago(60), &["{}"]).await;
    let full = json(StatusCode::SERVICE_UNAVAILABLE, REGISTRATION_FULL);
    assert_eq!(relay.pull(&new, 0, None).await, full);
    assert_eq!(relay.stored(&held).await.len(), 3);

    sqlx::query("DELETE FROM payloads WHERE id = 3")
        .execute(&relay.pool)
        .await
        .unwrap();
    assert_eq!(relay.pull(&new, 0, None).await, json(StatusCode::OK, "[]"));
    assert_eq!(relay.count("tokens").await, 1);
    assert_eq!(relay.count("payloads").await, 0);
}

/// How far apart two requests begin in the tests below, in statements, the
/// first or the second ahead: past the statements a first pull makes, so
/// each meets the other at every one of them.
fn turns() -> impl Iterator<Item = (usize, usize)> {
    (0..12).flat_map(|late| [(0, late), (late, 0)])
}

/// A token of the table that pulls while a first pull takes a place keeps
/// its own when it asked first, and is a token not in the table when it
/// did not: whichever way, one of the two is answered and holds the one
/// place, the other is told there is none, and the memory is the table's.
#[tokio::test]
async fn a_token_that_asks_beside_a_first_pull_keeps_its_place_or_is_told() {
    let (idle, new) = two_tokens();
    for at in turns() {
        let relay = Relay::of_two_days(1, &[(&idle, 47)]).await;
        let holds = relay.one_of_both(at, &idle, &new).await;
        assert_eq!(relay.tokens().await, [holds], "{at:?}");
    }
}

/// A token the admin registers while a first pull takes a place is not the
/// one replaced: the idle one is. The pull begins when the admin's row is
/// written and its request has not gone on from there.
#[tokio::test]
async fn a_token_registered_beside_a_first_pull_keeps_its_place() {
    use std::future::{poll_fn, Future};
    use std::task::Poll;

    let [idle, new, admins] = ["1", "2", "3"].map(|name| name.repeat(32));
    let relay = Relay::of_two_days(1, &[(&idle, 47)]).await;
    let state = RelayState {
        pool: open_relay_db(relay._dir.path().join("relay.db").to_str().unwrap())
            .await
            .unwrap(),
        ..relay.state.clone()
    };
    let router = make_relay_router(state);

    let bearer = format!("Bearer {ADMIN}");
    let body = serde_json::json!({ "token": admins }).to_string();
    let auth = [("authorization", &*bearer)];
    let asked = post("/register", &auth, Some(JSON), body.into_bytes());
    let mut registers = Box::pin(answer(&router, asked));
    while relay.count("tokens").await == 1 {
        let step = poll_fn(|cx| Poll::Ready(registers.as_mut().poll(cx).is_ready())).await;
        assert!(!step, "answered before its row was seen");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let mut pulls = Box::pin(answer(&router, pull_req(&new, 0, None)));
    let began = tokio::time::timeout(Duration::from_millis(500), &mut pulls).await;
    let registered = registers.await;
    let pulled = match began {
        Ok(pulled) => pulled,
        Err(_) => pulls.await,
    };
    assert_eq!(registered, json(StatusCode::OK, OK));
    assert_eq!(pulled, json(StatusCode::OK, "[]"));
    assert_eq!(relay.tokens().await, [new, admins]);
}

/// Two first pulls of one new token are one registration: it takes one
/// place, and the other idle token keeps its own.
#[tokio::test]
async fn two_first_pulls_of_one_token_take_one_place() {
    let [idle, idler, new] = ["1", "2", "3"].map(|name| name.repeat(32));
    for at in turns() {
        let (markers, _capture) = crate::test_support::Markers::capture();
        let relay = Relay::of_two_days(2, &[(&idle, 46), (&idler, 47)]).await;
        relay.both_answered(at, &new, &new).await;
        assert_eq!(relay.tokens().await, [&*idle, &*new], "{at:?}");
        assert_eq!(markers.named("relay_token_replaced").len(), 1);
    }
}

/// Two new tokens' first pulls at once in a full table: with one idle
/// place, one registers and the other is 503, and the one that registered
/// is not the one replaced; with two, each takes a place of its own. The
/// token that pulled an hour ago keeps its place in both.
#[tokio::test]
async fn first_pulls_at_once_take_different_idle_places() {
    let [busy, idle, idler, new, newer] = ["1", "2", "3", "4", "5"].map(|name| name.repeat(32));
    for at in turns() {
        let relay = Relay::of_two_days(2, &[(&busy, 1), (&idle, 47)]).await;
        let holds = relay.one_of_both(at, &new, &newer).await;
        assert_eq!(relay.tokens().await, [&*busy, holds], "{at:?}");

        let held = [(&*busy, 1), (&*idle, 46), (&*idler, 47)];
        let relay = Relay::of_two_days(3, &held).await;
        relay.both_answered(at, &new, &newer).await;
        assert_eq!(relay.tokens().await, [&*busy, &*new, &*newer], "{at:?}");
    }
}

/// A first pull that takes a place leaves in the memory the table's tokens
/// alone, whatever a request that was dropped had left there.
#[tokio::test]
async fn a_replacement_leaves_the_tables_tokens_in_the_memory() {
    let (idle, new) = two_tokens();
    let relay = Relay::of_two_days(1, &[(&idle, 47)]).await;
    relay.state.note_asked("a token the table does not hold");
    assert_eq!(relay.pull(&new, 0, None).await, json(StatusCode::OK, "[]"));
    assert_eq!(relay.tokens().await, [new]);
}

/// A callback is stored only for a token the table holds when it is
/// written: one whose token loses its place while its body arrives is 401
/// `UNKNOWN_TOKEN`, and nothing is stored.
#[tokio::test]
async fn a_callback_whose_token_loses_its_place_while_it_arrives_is_not_stored() {
    let (idle, new) = two_tokens();
    let served = Served::over(Relay::of_two_days(1, &[(&idle, 47)]).await).await;
    let head = callback_head(&idle, 2).replace("host: relay", "host: relay\r\nconnection: close");
    let mut caller = served.caller((head + "{").as_bytes()).await;
    let relay = &served.relay;
    assert_eq!(relay.pull(&new, 0, None).await, json(StatusCode::OK, "[]"));

    caller.write_all(b"}").await.unwrap();
    let (read, _) = read_to_the_end(caller).await.expect("not answered");
    assert!(read.starts_with("HTTP/1.1 401 "), "{read}");
    let refusal = read.rsplit_once("\r\n\r\n").unwrap().1;
    assert_eq!(refusal, super::UNKNOWN_TOKEN);
    assert_eq!(relay.count("payloads").await, 0);
}

// ---- B3: a token's queue ---------------------------------------------------

/// A relay under `limits` and the two tokens registered with it.
async fn relay_of_two(limits: RelayLimits) -> (Relay, String, String) {
    let (one, other) = two_tokens();
    let relay = Relay::pulled_by(limits, &[&one, &other]).await;
    (relay, one, other)
}

/// A queue at its bound of rows: the next callback is 429 `QUEUE_FULL`,
/// the queue is whole, another token's queue takes its callbacks, and the
/// full one takes them again once its wallet has acked a row.
#[tokio::test]
async fn a_queue_at_its_rows_refuses_the_next_callback_and_keeps_what_it_holds() {
    let limits = RelayLimits {
        token_max_rows: 3,
        ..RelayLimits::default()
    };
    let (relay, full, other) = relay_of_two(limits).await;

    let bodies = [br#"{"n":0}"#, br#"{"n":1}"#, br#"{"n":2}"#];
    for body in bodies {
        relay.queue(&full, body).await;
    }
    relay.refuse(&full, br#"{"n":3}"#).await;
    relay.refuse(&full, br#"{"n":3}"#).await;
    assert_eq!(relay.stored(&full).await, bodies);

    relay.queue(&other, br#"{"n":3}"#).await;
    assert_eq!(relay.page(&full, 1, Some(1)).await, [2, 3]);
    relay.queue(&full, br#"{"n":3}"#).await;
    assert_eq!(relay.stored(&full).await.len(), 3);
}

/// A queue at its bound of bytes: a callback that fits to the byte is
/// queued, one a byte over is 429 `QUEUE_FULL`, the queue is whole and
/// another token's queue takes the same body.
#[tokio::test]
async fn a_queue_at_its_bytes_refuses_the_next_callback_and_keeps_what_it_holds() {
    let limits = RelayLimits {
        token_max_bytes: 100,
        ..RelayLimits::default()
    };
    let (relay, full, other) = relay_of_two(limits).await;
    // A JSON string of `len` bytes.
    let body = |len: usize| format!("\"{}\"", "s".repeat(len - 2)).into_bytes();

    relay.queue(&full, &body(40)).await;
    relay.queue(&full, &body(40)).await;
    relay.refuse(&full, &body(21)).await;
    assert_eq!(relay.stored(&full).await, [body(40), body(40)]);
    relay.queue(&full, &body(20)).await;
    relay.refuse(&full, &body(2)).await;
    assert_eq!(relay.stored(&full).await, [body(40), body(40), body(20)]);

    relay.queue(&other, &body(21)).await;
}

// ---- B4: a row's age -------------------------------------------------------

/// A time `secs` before now, as the relay writes a row's time.
fn ago(secs: i64) -> String {
    (chrono::Utc::now() - chrono::TimeDelta::seconds(secs)).to_rfc3339()
}

/// Limits under which a row is aged after an hour.
const HOUR: RelayLimits = RelayLimits {
    row_max_age: Duration::from_hours(1),
    ..super::UNAGED
};

/// A row past its age is gone at its token's next pull: the page holds the
/// rows within the age, the row is deleted, another token's rows are not
/// looked at, and the line says how many and holds no body.
#[tokio::test]
async fn a_row_past_its_age_is_gone_at_its_tokens_next_pull() {
    let (markers, _capture) = crate::test_support::Markers::capture();
    let (mine, other) = two_tokens();
    let relay = Relay::pulled_by(HOUR, &[&mine, &other]).await;
    let old = r#"{"old":"a-stored-secret"}"#;
    relay.store(&mine, &ago(7_200), &[old]).await;
    relay.store(&mine, &ago(3_700), &[old]).await;
    relay.store(&mine, &ago(3_500), &[r#"{"kept":1}"#]).await;
    relay.store(&other, &ago(7_200), &[old]).await;

    assert_eq!(relay.page(&mine, 0, None).await, [3]);
    assert_eq!(relay.stored(&mine).await, [br#"{"kept":1}"#]);
    assert_eq!(relay.stored(&other).await.len(), 1, "another token's row");

    let lines = markers.named("relay_rows_aged");
    let said: Vec<_> = lines
        .iter()
        .map(|line| (line.level, line.fields["count"].as_str()))
        .collect();
    assert_eq!(said, [(Some(tracing::Level::INFO), "2")], "{lines:?}");
    let all = format!("{:?}", markers.all());
    assert!(!all.contains("a-stored-secret"), "{all}");
}

/// A callback finds its token's aged rows gone too, so a queue that was
/// full of them takes it; and the pass at start deletes every token's.
#[tokio::test]
async fn aged_rows_are_gone_at_a_callback_and_at_start() {
    let limits = RelayLimits {
        token_max_rows: 2,
        ..HOUR
    };
    let (mine, other) = two_tokens();
    let relay = Relay::pulled_by(limits, &[&mine, &other]).await;
    for token in [&mine, &other] {
        let old = [r#"{"old":1}"#, r#"{"old":2}"#];
        relay.store(token, &ago(7_200), &old).await;
    }
    relay.queue(&mine, br#"{"new":1}"#).await;
    assert_eq!(relay.stored(&mine).await, [br#"{"new":1}"#]);
    assert_eq!(relay.stored(&other).await.len(), 2);

    assert_eq!(drop_aged_rows(&relay.pool, &limits).await, 2);
    assert_eq!(relay.count("payloads").await, 1);
    assert_eq!(drop_aged_rows(&relay.pool, &limits).await, 0);
}

/// A pass at start that the database fails is logged at warn and ends
/// there: the relay goes on to serve.
#[tokio::test]
async fn a_failed_pass_at_start_is_logged_and_the_relay_goes_on() {
    let (markers, _capture) = crate::test_support::Markers::capture();
    let relay = Relay::pulled_by(HOUR, &[]).await;
    sqlx::query("DROP TABLE payloads")
        .execute(&relay.pool)
        .await
        .unwrap();
    assert_eq!(drop_aged_rows(&relay.pool, &HOUR).await, 0);
    let lines = markers.named("relay_rows_aged_failed");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].level, Some(tracing::Level::WARN));
}

/// One request's work on aged rows is bounded: it looks at its token's 200
/// oldest rows, and the next request at the next.
#[tokio::test]
async fn one_request_deletes_its_tokens_200_oldest_aged_rows_at_most() {
    let (mine, _) = two_tokens();
    let relay = Relay::pulled_by(HOUR, &[&mine]).await;
    relay.store(&mine, &ago(7_200), &["{}"; 250]).await;
    for left in [50, 0] {
        assert_eq!(relay.page(&mine, 0, None).await.len(), left);
        assert_eq!(relay.count("payloads").await, i64::try_from(left).unwrap());
    }
}

// ---- B5: a callback is never built into a value ----------------------------

/// A body of 400,001 values.
fn wide() -> String {
    format!("[{}0]", "0,".repeat(400_000))
}

/// What the relay reads of a body is a type that holds two short words at
/// most and nothing else of the body: a body of 400,001 values and one
/// nested 100 deep both read to no word at all.
#[test]
fn what_is_read_of_a_callback_holds_two_short_words_and_no_value() {
    let _: fn(CallbackWords) -> (Option<String>, Option<String>) = |w| (w.txid, w.status);
    assert_eq!(std::mem::size_of::<Dropped>(), 0);

    let wide = wide();
    let deep = format!("{}{}", "[".repeat(100), "]".repeat(100));
    let wide_member = format!(r#"{{"x":{wide},"y":{deep}}}"#);
    for body in [&wide, &deep, &wide_member] {
        let read: CallbackWords = serde_json::from_str(body).unwrap();
        assert_eq!(read, CallbackWords::default());
    }

    let txid = "0123456789abcdefABCDEF0123456789abcdef0123456789abcdef0123456789";
    let body = format!(r#"{{"x":{wide},"txid":"{txid}","txStatus":"SEEN_ON_NETWORK","z":[{{}}]}}"#);
    let read: CallbackWords = serde_json::from_str(&body).unwrap();
    let words = CallbackWords {
        txid: Some(txid.to_string()),
        status: Some("SEEN_ON_NETWORK".to_string()),
    };
    assert_eq!(read, words);
}

/// What is stored of a callback is the body's own bytes: a wide body, a
/// deep one, and one whose spacing, member order and repeated member a
/// value built of it would not keep.
#[tokio::test]
async fn a_callbacks_stored_bytes_are_the_bytes_it_sent() {
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(RelayLimits::default(), &[&tok]).await;

    let deep = format!("{}{}", "[".repeat(64), "]".repeat(64)).into_bytes();
    let spaced =
        b" {\n  \"txStatus\" : \"MINED\",\n  \"b\": 1.0, \"a\": 1e2, \"b\": 2\n}\n".to_vec();
    let sent = [wide().into_bytes(), deep, spaced];
    for body in &sent {
        relay.queue(&tok, body).await;
    }
    assert_eq!(relay.stored(&tok).await, sent);
}

/// `depth` arrays, each in the last.
fn nested(depth: usize) -> String {
    format!("{}{}", "[".repeat(depth), "]".repeat(depth))
}

/// Whether a body is JSON is judged as a parse into a value judges it: for
/// each body, the relay's answer is the one the framework's extractor gives
/// for a `serde_json::Value`, byte for byte, and a body refused stores
/// nothing.
#[tokio::test]
async fn a_callback_is_json_or_not_as_a_value_would_be() {
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(RelayLimits::default(), &[&tok]).await;

    let in_members = |depth: usize| format!("{}1{}", r#"{"a":"#.repeat(depth), "}".repeat(depth));
    let bodies: Vec<String> = [
        "{}",
        "[]",
        "null",
        "true",
        "0",
        "-1.5e3",
        r#""text""#,
        r#"{"txid":7,"txStatus":[]}"#,
        "",
        " ",
        "{",
        r#"{"a":}"#,
        r#"{"a":1,}"#,
        "[1,]",
        r#"{"a":1} x"#,
        "{'a':1}",
        r#"{"a":"\q"}"#,
        r#"{"a":"\ud800"}"#,
        "1e999",
        "01",
        r#"{"a":{"b":[1,{"c":tru}]}}"#,
        r#"{"txid":"\u00zz"}"#,
        r#"{"txStatus":nul}"#,
        "{1:2}",
    ]
    .into_iter()
    .map(str::to_string)
    .chain([63, 64, 128, 129, 5_000].map(nested))
    .chain([63, 64, 128, 129].map(in_members))
    .collect();

    let mut accepted = 0;
    for body in &bodies {
        let as_a_value = match Json::<serde_json::Value>::from_bytes(body.as_bytes()) {
            Ok(_) => {
                accepted += 1;
                json(StatusCode::OK, OK)
            }
            Err(refusal) => (refusal.status(), TEXT, refusal.body_text()),
        };
        let got = relay.callback(&tok, body.as_bytes()).await;
        let shown: String = body.chars().take(40).collect();
        assert_eq!(got, as_a_value, "a body of {} bytes, {shown:?}", body.len());
    }
    assert!(accepted >= 12 && accepted < bodies.len(), "{accepted}");
    assert_eq!(relay.stored(&tok).await.len(), accepted);

    // Bytes that are not text, inside a string and outside one.
    for body in [&b"\"\xff\xfe\""[..], &b"{\"a\":1}\xff"[..]] {
        let (status, kind, _) = relay.callback(&tok, body).await;
        assert_eq!((status, kind), (StatusCode::BAD_REQUEST, TEXT));
    }
    assert_eq!(relay.stored(&tok).await.len(), accepted);
}

/// A callback nests 64 levels at most: one deeper is 400, as a body that is
/// not JSON is, and stores nothing. A bracket inside a string is no level,
/// and levels side by side do not add up.
#[tokio::test]
async fn a_callback_nested_deeper_than_64_is_refused() {
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(RelayLimits::default(), &[&tok]).await;
    let mixed = |pairs: usize| format!("{}1{}", r#"{"a":["#.repeat(pairs), "]}".repeat(pairs));

    let refused = (StatusCode::BAD_REQUEST, TEXT, TOO_DEEP.to_string());
    for body in [nested(65), nested(127), mixed(33), mixed(63)] {
        assert_eq!(relay.callback(&tok, body.as_bytes()).await, refused);
    }
    assert_eq!(relay.count("payloads").await, 0);

    let strings = format!(r#"["{0}","\"{0}","\\",[]]"#, "[{".repeat(100));
    let beside = format!("[{}[]]", "[[]],".repeat(100));
    for body in [nested(64), mixed(32), strings, beside] {
        relay.queue(&tok, body.as_bytes()).await;
    }
}

/// A callback is 1,000,000 bytes at most, read and stored alike: one of
/// that length is queued, and one a byte longer is the relay's own 413,
/// whether its length is declared or only found as it arrives, and whether
/// or not it is JSON.
#[tokio::test]
async fn a_callback_longer_than_a_row_is_the_relays_413() {
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(RelayLimits::default(), &[&tok]).await;
    let too_large = json(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE);
    let bearer = format!("Bearer {tok}");
    for len in [1_000_001, 1_500_000, 2_097_153] {
        for body in [format!("\"{}\"", "s".repeat(len - 2)), "s".repeat(len)] {
            let got = relay.callback(&tok, body.as_bytes()).await;
            assert_eq!(got, too_large, "{len} bytes, declared");
            let stream = of_no_declared_length(body.into_bytes());
            let auth = [("authorization", &*bearer)];
            let mut asked = post("/arc-callback", &auth, Some(JSON), Vec::new());
            *asked.body_mut() = stream;
            let got = answer(&relay.router, asked).await;
            assert_eq!(got, too_large, "{len} bytes, not declared");
        }
    }
    let at_the_bound = format!("\"{}\"", "s".repeat(999_998));
    relay.queue(&tok, at_the_bound.as_bytes()).await;
    assert_eq!(relay.count("payloads").await, 1);
}

/// A body whose head does not say how long it is.
fn of_no_declared_length(bytes: Vec<u8>) -> Body {
    Body::from_stream(Body::from(bytes).into_data_stream())
}

/// A page of `GET /pull` is bounded in bytes as in rows: the rows whose
/// bodies fit in 1,048,576 bytes together, the first whatever its length.
/// A puller that asks as the wallet's does (`after` and `ack` its last id)
/// reads every row once, in order, and leaves the queue empty.
#[tokio::test]
async fn a_page_holds_the_rows_that_fit_and_the_puller_reads_them_all() {
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(super::UNAGED, &[&tok]).await;

    // Bodies of these lengths: three that fit two to a page, one longer
    // than a page (stored before the bounds), then small ones.
    let lengths = [500_000, 500_000, 500_000, 1_200_000, 10, 10];
    for (n, len) in lengths.into_iter().enumerate() {
        let body = format!("\"{n}{}\"", "s".repeat(len - 3));
        relay.store(&tok, super::TIME, &[&body]).await;
    }

    let mut pages = Vec::new();
    let mut cursor = 0;
    loop {
        // A page longer than the tests' `answer` reads.
        let asked = pull_req(&tok, cursor, Some(cursor));
        let answered = tower::ServiceExt::oneshot(relay.router.clone(), asked);
        let read = axum::body::to_bytes(answered.await.unwrap().into_body(), 4_000_000);
        let page: Vec<serde_json::Value> = serde_json::from_slice(&read.await.unwrap()).unwrap();
        let Some(last) = page.last() else { break };
        cursor = last["id"].as_i64().unwrap();
        // Each row's body is the one stored under its id, whole.
        let rows = page.iter().map(|row| {
            let (id, payload) = (
                row["id"].as_i64().unwrap(),
                row["payload"].as_str().unwrap(),
            );
            let n = usize::try_from(id).unwrap() - 1;
            assert_eq!(
                (&payload[..1], payload.len()),
                (&*n.to_string(), lengths[n] - 2)
            );
            id
        });
        pages.push(rows.collect::<Vec<_>>());
    }
    assert_eq!(pages, [vec![1, 2], vec![3], vec![4], vec![5, 6]]);
    assert_eq!(relay.count("payloads").await, 0);
}

/// A page holds 100 rows at most, as before.
#[tokio::test]
async fn a_page_holds_100_rows_at_most() {
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(super::UNAGED, &[&tok]).await;
    relay.store(&tok, super::TIME, &["{}"; 130]).await;
    assert_eq!(relay.page(&tok, 0, None).await.len(), 100);
    assert_eq!(relay.page(&tok, 100, Some(100)).await.len(), 30);
}

// ---- B7: the log -----------------------------------------------------------

/// The line of a queued callback shows its `txid` only when that is 64 hex
/// characters and its `txStatus` only when that is at most 32 of
/// `[A-Za-z0-9_]`; otherwise `?`. No line holds a byte of a word that is
/// not in its shape.
#[tokio::test]
async fn a_queued_callbacks_line_shows_its_two_words_only_in_their_shape() {
    let (markers, _capture) = crate::test_support::Markers::capture();
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(RelayLimits::default(), &[&tok]).await;

    let txid = "ab".repeat(32);
    let two_lines = "ab\n2026-12-25T00:00:00Z  INFO relay: second-line \u{1b}[2J";
    let (s32, s33) = ("S".repeat(32), "S".repeat(33));
    // Each body, and the two words its line shows.
    let cases = [
        (
            serde_json::json!({"txid": txid, "txStatus": "MINED"}),
            [&txid, "MINED"],
        ),
        (
            serde_json::json!({"txid": two_lines, "txStatus": two_lines}),
            ["?", "?"],
        ),
        (
            serde_json::json!({"txid": "f".repeat(100_000), "txStatus": s33}),
            ["?", "?"],
        ),
        (
            serde_json::json!({"txid": "ab".repeat(31) + "zz", "txStatus": "SEEN ON"}),
            ["?", "?"],
        ),
        (
            serde_json::json!({"txid": 7, "txStatus": {"a": 1}}),
            ["?", "?"],
        ),
        (serde_json::json!({"other": 1}), ["?", "?"]),
        (serde_json::json!([two_lines]), ["?", "?"]),
        (
            serde_json::json!({"txid": txid, "txStatus": s32}),
            [&txid, &s32],
        ),
        (
            serde_json::json!({"txid": txid, "txStatus": ""}),
            [&txid, ""],
        ),
        // A member of a member is not the body's own.
        (
            serde_json::json!({"txid": txid, "txStatus": "A", "t": {"txid": two_lines}}),
            [&txid, "A"],
        ),
    ];
    for (body, _) in &cases {
        relay.queue(&tok, body.to_string().as_bytes()).await;
    }
    // A member named twice: the last, as a parsed value holds it.
    let twice = format!(r#"{{"txid":"{txid}","txStatus":"A","txid":7,"txStatus":"B"}}"#);
    relay.queue(&tok, twice.as_bytes()).await;

    let shown: Vec<[&str; 2]> = cases.iter().map(|(_, words)| *words).collect();
    let lines = markers.named("relay_payload_queued");
    let queued: Vec<[&str; 2]> = lines
        .iter()
        .map(|line| {
            [
                line.fields["txid"].as_str(),
                line.fields["tx_status"].as_str(),
            ]
        })
        .collect();
    assert_eq!(queued[..cases.len()], shown);
    assert_eq!(queued[cases.len()..], [["?", "B"]]);
    let all = format!("{:?}", markers.all());
    for part in ["second-line", "\u{1b}", "[2J", "SEEN ON", "fffff", &s33] {
        assert!(!all.contains(part), "a line holds {part:?}");
    }
}

// ---- B8: the admin bearer --------------------------------------------------

/// The admin bearer is the whole of `RELAY_ADMIN_TOKEN` and nothing else:
/// a part of it, more than it and another case of it are 401.
#[tokio::test]
async fn the_admin_bearer_is_the_whole_token_and_nothing_else() {
    let relay = Relay::pulled_by(RelayLimits::default(), &[]).await;
    let bad = json(StatusCode::UNAUTHORIZED, super::BAD_ADMIN);
    for bearer in [
        "Bearer admin-secret-012",
        "Bearer admin-secret-01234",
        "Bearer ADMIN-SECRET-0123",
        "Bearer ",
        "Bearer",
        "admin-secret-0123",
        "bearer admin-secret-0123",
    ] {
        let got = relay.register(bearer, "0123456789abcdef").await;
        assert_eq!(got, bad, "{bearer:?}");
    }
    let got = relay.register("Bearer admin-secret-0123", "0123456789abcdef");
    assert_eq!(got.await, json(StatusCode::OK, OK));
}

/// The bearer is compared by `subtle`'s constant-time equality and by no
/// other comparison: read from the door's source, the one place a timing
/// cannot be read from an answer.
#[test]
fn the_admin_bearer_is_compared_in_constant_time() {
    let source = include_str!("../../relay.rs");
    let door = source
        .split_once("\nasync fn register(")
        .and_then(|(_, rest)| rest.split_once("\n}\n"))
        .map(|(door, _)| door)
        .unwrap();
    assert!(
        door.contains(".as_bytes().ct_eq(admin.as_bytes())"),
        "{door}"
    );
    for other in ["==", "!=", ".eq(", ".ne(", "starts_with", "cmp("] {
        assert!(!door.contains(other), "the door compares with `{other}`");
    }
}

// ---- B6: requests in flight, and time --------------------------------------

/// Limits whose timers a test can wait out.
const QUICK: RelayLimits = RelayLimits {
    head_timeout: Duration::from_millis(400),
    request_timeout: Duration::from_millis(600),
    conn_max: Duration::from_mins(1),
    ..super::UNAGED
};

/// How long a test waits for the relay to end a connection or answer one.
const WAIT: Duration = Duration::from_secs(8);

/// A relay served on a socket of its own, as the binary serves it.
struct Served {
    relay: Relay,
    at: std::net::SocketAddr,
    server: tokio::task::JoinHandle<()>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Served {
    /// Serve a relay under `limits`, `tokens` registered.
    async fn under(limits: RelayLimits, tokens: &[&str]) -> Self {
        Self::over(Relay::pulled_by(limits, tokens).await).await
    }

    /// Serve `relay` under its own limits.
    async fn over(relay: Relay) -> Self {
        let limits = relay.state.limits;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let router = relay.router.clone();
        let server = tokio::spawn(serve(listener, router, limits, async {
            let _ = stopped.await;
        }));
        Self {
            relay,
            at,
            server,
            stop: Some(stop),
        }
    }

    /// The same, where `token`'s page is longer than a socket's buffers
    /// hold: a row stored before the bounds, returned alone.
    async fn with_a_long_answer(limits: RelayLimits, token: &str) -> Self {
        let served = Self::under(limits, &[token]).await;
        let long = format!("\"{}\"", "s".repeat(8_000_000));
        served.relay.store(token, super::TIME, &[&long]).await;
        served
    }

    /// A caller that has sent `sent`.
    async fn caller(&self, sent: &[u8]) -> TcpStream {
        let mut caller = TcpStream::connect(self.at).await.unwrap();
        caller.write_all(sent).await.unwrap();
        // The relay has accepted it before the test goes on.
        tokio::time::sleep(Duration::from_millis(50)).await;
        caller
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// What a caller reads to its connection's end, and how long that took;
/// `None` when the relay has not closed in [`WAIT`].
async fn read_to_the_end(mut caller: impl AsyncReadExt + Unpin) -> Option<(String, Duration)> {
    let began = Instant::now();
    let mut read = Vec::new();
    let ended = tokio::time::timeout(WAIT, caller.read_to_end(&mut read)).await;
    ended.ok()?.ok()?;
    Some((String::from_utf8_lossy(&read).into_owned(), began.elapsed()))
}

const HEALTH: &[u8] = b"GET /health HTTP/1.1\r\nhost: relay\r\n\r\n";
const HEALTH_ONCE: &[u8] = b"GET /health HTTP/1.1\r\nhost: relay\r\nconnection: close\r\n\r\n";
const HEALTHY: &str = r#"{"healthy":true,"service":"bsv-wallet-relay"}"#;

/// A caller that never finishes its request's head, and one that sends
/// nothing at all, are each closed by the head's timer.
#[tokio::test]
async fn a_head_never_finished_is_ended_by_the_heads_timer() {
    let served = Served::under(QUICK, &[]).await;
    for unfinished in [
        &b"GET /health HTTP/1.1\r\nhost: relay\r\n"[..],
        b"",
        b"GET /pu",
        b"PRI * HT",
    ] {
        let caller = served.caller(unfinished).await;
        let Some((read, took)) = read_to_the_end(caller).await else {
            panic!("a caller that sent {unfinished:?} is still connected");
        };
        assert!(!read.contains("200 OK"), "{read}");
        assert!(took >= Duration::from_millis(250), "closed after {took:?}");
    }
}

/// A connection between two requests is held to the head's timer too: its
/// first request is answered, and it is closed when no next head comes.
#[tokio::test]
async fn a_connection_that_asks_no_more_is_ended_by_the_heads_timer() {
    an_idle_connection_is_closed(QUICK).await;
}

/// Under `limits` a caller that asks once and then nothing is answered,
/// and its connection closed after a time.
async fn an_idle_connection_is_closed(limits: RelayLimits) {
    let served = Served::under(limits, &[]).await;
    let caller = served.caller(HEALTH).await;
    let (read, took) = read_to_the_end(caller)
        .await
        .expect("the idle connection is still open");
    assert_eq!(read.rsplit_once("\r\n\r\n").unwrap().1, HEALTHY);
    assert!(took >= Duration::from_millis(250), "closed after {took:?}");
}

/// The relay serves HTTP/1 alone: the first bytes of an HTTP/2 connection,
/// its settings after them, are answered by no frame of that version and
/// the connection is closed at once, long before any timer.
#[tokio::test]
async fn an_http_2_preface_is_not_served() {
    let limits = RelayLimits {
        head_timeout: Duration::from_mins(1),
        ..QUICK
    };
    let served = Served::under(limits, &[]).await;
    for preface in [
        &b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0"[..],
        b"PRI * HTTP/2.0\r\n",
    ] {
        let (read, _) = read_to_the_end(served.caller(preface).await)
            .await
            .expect("the connection is still open");
        // No byte for the whole preface, HTTP/1's 400 for a part of it.
        let refused = read.is_empty() || read.starts_with("HTTP/1.1 400 ");
        assert!(refused, "{read:?}");
    }
}

/// A request's head longer than the connection's read buffer is answered
/// 431; one of a wallet's own with a kilobyte to spare is served.
#[tokio::test]
async fn a_head_longer_than_the_read_buffer_is_refused() {
    let served = Served::under(QUICK, &[]).await;
    let head = |padding: usize| {
        let x = "x".repeat(padding);
        format!("GET /health HTTP/1.1\r\nhost: relay\r\nx: {x}\r\nconnection: close\r\n\r\n")
    };
    for (padding, status) in [
        (1_000, "200 OK"),
        (15_000, "200 OK"),
        (40_000, "431 Request Header Fields Too Large"),
    ] {
        let mut caller = TcpStream::connect(served.at).await.unwrap();
        // The refusal may come before the whole head is written.
        let _ = caller.write_all(head(padding).as_bytes()).await;
        let mut first = [0_u8; 12];
        caller.read_exact(&mut first).await.unwrap();
        assert_eq!(&first[9..], &status.as_bytes()[..3], "{padding}");
    }
}

/// A connection holds one answer unsent at most: a second request sent
/// behind a first whose answer is not read is not begun (its `ack` deletes
/// nothing) until the first's answer is on its way.
#[tokio::test]
async fn a_connections_next_request_waits_for_its_last_answer_to_be_sent() {
    let (tok, _) = two_tokens();
    let limits = RelayLimits {
        conn_max: Duration::from_mins(1),
        head_timeout: Duration::from_mins(1),
        ..super::UNAGED
    };
    let served = Served::with_a_long_answer(limits, &tok).await;
    let ask = |ack: u8, then: &str| {
        format!("GET /pull?token={tok}&ack={ack} HTTP/1.1\r\nhost: relay\r\n{then}\r\n")
    };
    let both = ask(0, "") + &ask(1, "connection: close\r\n");
    let caller = served.caller(both.as_bytes()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(served.relay.count("payloads").await, 1);
    let (read, _) = read_to_the_end(caller).await.expect("not answered");
    assert!(read.ends_with("[]"));
    assert_eq!(served.relay.count("payloads").await, 0);
}

/// A callback's head under `token`, announcing a body of `length` bytes.
fn callback_head(token: &str, length: usize) -> String {
    format!(
        "POST /arc-callback HTTP/1.1\r\nhost: relay\r\nauthorization: Bearer {token}\r\n\
         content-type: application/json\r\ncontent-length: {length}\r\n\r\n"
    )
}

/// An accepted caller that trickles its body is answered 408 `TIMEOUT` by
/// the request's timer and its connection closed, while it is still
/// sending; nothing of it is stored.
#[tokio::test]
async fn a_body_trickled_is_ended_by_the_requests_timer() {
    let (tok, _) = two_tokens();
    let served = Served::under(QUICK, &[&tok]).await;
    let caller = served.caller(callback_head(&tok, 4_096).as_bytes()).await;
    let (reading, mut writing) = caller.into_split();
    let trickle = tokio::spawn(async move {
        while writing.write_all(b" ").await.is_ok() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });

    let ended = read_to_the_end(reading).await;
    trickle.abort();
    let (read, took) = ended.expect("the trickling caller is still connected");
    assert_eq!(
        read.split_once("\r\n").unwrap().0,
        "HTTP/1.1 408 Request Timeout"
    );
    assert_eq!(read.rsplit_once("\r\n\r\n").unwrap().1, TIMEOUT);
    assert!(
        took >= Duration::from_millis(450),
        "answered after {took:?}"
    );
    assert_eq!(served.relay.count("payloads").await, 0);
}

/// The second of two callers is served whole, and only once the first has
/// given its place back, `after` at the soonest.
async fn served_second(second: TcpStream, after: Duration) {
    let (read, took) = read_to_the_end(second)
        .await
        .expect("the second caller is not served");
    assert_eq!(read.split_once("\r\n").unwrap().0, "HTTP/1.1 200 OK");
    assert_eq!(read.rsplit_once("\r\n\r\n").unwrap().1, HEALTHY);
    assert!(took >= after, "served after {took:?}, the one place held");
}

/// The relay holds `RELAY_MAX_CONNECTIONS` connections open: with one
/// place, a second caller is served when the first's connection has ended
/// (here by the head's timer).
#[tokio::test]
async fn a_connection_past_the_bound_is_served_when_one_has_ended() {
    let limits = RelayLimits {
        max_connections: 1,
        ..QUICK
    };
    let served = Served::under(limits, &[]).await;
    let _first = served.caller(b"").await;
    let second = served.caller(HEALTH_ONCE).await;
    served_second(second, Duration::from_millis(200)).await;
}

/// The relay works on `RELAY_MAX_IN_FLIGHT` requests at once: while every
/// place is taken a pull waits, inside its own time (408 at its end), and
/// `/health`, which asks nothing of the database, is answered; the next
/// pull is served once a place is given back.
#[tokio::test]
async fn a_request_past_the_bound_waits_for_a_place_inside_its_time() {
    let limits = RelayLimits {
        max_in_flight: 1,
        ..QUICK
    };
    let (tok, _) = two_tokens();
    let relay = Relay::pulled_by(limits, &[&tok]).await;
    let held = relay.state.place().await;
    let timeout = json(StatusCode::REQUEST_TIMEOUT, TIMEOUT);
    assert_eq!(relay.pull(&tok, 0, None).await, timeout);
    let health = Request::get("/health").body(Body::empty()).unwrap();
    let healthy = json(StatusCode::OK, HEALTHY);
    assert_eq!(answer(&relay.router, health).await, healthy);
    drop(held);
    assert_eq!(relay.pull(&tok, 0, None).await, json(StatusCode::OK, "[]"));
}

/// Callers that send their bodies slowly hold no place in flight: with as
/// many of one token's as there are places, another token's pull and
/// callback and `/health` are each answered at once.
#[tokio::test]
async fn bodies_that_arrive_slowly_keep_no_other_token_waiting() {
    let limits = RelayLimits {
        request_timeout: Duration::from_mins(1),
        ..QUICK
    };
    let (slow, other) = two_tokens();
    let served = Served::under(limits, &[&slow, &other]).await;
    let mut arriving = Vec::new();
    for _ in 0..limits.max_in_flight {
        let mut caller = TcpStream::connect(served.at).await.unwrap();
        let begun = callback_head(&slow, 4_096) + "{";
        caller.write_all(begun.as_bytes()).await.unwrap();
        arriving.push(caller);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;

    let close = "host: relay\r\nconnection: close\r\n";
    let asked = [
        (HEALTH_ONCE.to_vec(), HEALTHY),
        (
            format!("GET /pull?token={other} HTTP/1.1\r\n{close}\r\n").into_bytes(),
            "[]",
        ),
        (
            format!(
                "POST /arc-callback HTTP/1.1\r\n{close}authorization: Bearer {other}\r\n\
                 content-type: application/json\r\ncontent-length: 2\r\n\r\n{{}}"
            )
            .into_bytes(),
            OK,
        ),
    ];
    for (request, body) in asked {
        let (read, took) = read_to_the_end(served.caller(&request).await)
            .await
            .expect("another token waits");
        assert_eq!(read.rsplit_once("\r\n\r\n").unwrap().1, body);
        assert!(took < Duration::from_secs(2), "answered after {took:?}");
    }
    assert_eq!(arriving.len(), 64);
}

/// A callback that is refused whatever its body holds is answered before a
/// byte of it is sent: one whose token's queue is at its rows or at its
/// bytes, and one that declares more than a callback's bound.
#[tokio::test]
async fn a_full_queue_and_a_long_body_are_answered_before_the_body() {
    let (rows, bytes) = two_tokens();
    let room = "c".repeat(32);
    let limits = RelayLimits {
        token_max_rows: 2,
        token_max_bytes: 100,
        request_timeout: Duration::from_mins(1),
        ..QUICK
    };
    let served = Served::under(limits, &[&rows, &bytes, &room]).await;
    served.relay.store(&rows, super::TIME, &["{}"; 2]).await;
    let hundred = format!("\"{}\"", "s".repeat(98));
    served.relay.store(&bytes, super::TIME, &[&hundred]).await;

    for (token, length, status, refusal) in [
        (&rows, 4_096, "429", QUEUE_FULL),
        (&bytes, 4_096, "429", QUEUE_FULL),
        (&room, 1_000_001, "413", TOO_LARGE),
    ] {
        let caller = served.caller(callback_head(token, length).as_bytes()).await;
        let (read, _) = read_to_the_end(caller).await.expect("the body is awaited");
        assert!(read[9..].starts_with(status), "{read}");
        assert_eq!(read.rsplit_once("\r\n\r\n").unwrap().1, refusal);
    }
}

/// Limits under which only a connection's age ends it.
const AGED_SOON: RelayLimits = RelayLimits {
    head_timeout: Duration::from_mins(1),
    request_timeout: Duration::from_millis(500),
    conn_max: Duration::from_millis(400),
    ..super::UNAGED
};

/// A caller that asks and then stops reading its answer does not hold its
/// connection: it is told to close at the connection's age and dropped one
/// request's time later, and its place serves the next caller.
#[tokio::test]
async fn a_caller_that_stops_reading_is_dropped_at_the_connections_age() {
    let limits = RelayLimits {
        max_connections: 1,
        ..AGED_SOON
    };
    let (tok, _) = two_tokens();
    let served = Served::with_a_long_answer(limits, &tok).await;

    let ask = format!("GET /pull?token={tok} HTTP/1.1\r\nhost: relay\r\n\r\n");
    let _stalled = served.caller(ask.as_bytes()).await;
    let next = served.caller(HEALTH_ONCE).await;
    let (read, _) = read_to_the_end(next)
        .await
        .expect("the next caller is not served");
    assert_eq!(read.rsplit_once("\r\n\r\n").unwrap().1, HEALTHY);
}

/// A connection between two requests is closed at the connection's age,
/// its request answered first.
#[tokio::test]
async fn a_connection_is_closed_at_its_age_after_its_request() {
    an_idle_connection_is_closed(AGED_SOON).await;
}

/// At its stop the relay tells its open connections to close and waits for
/// them: a connection between two requests, far from every timer of its
/// own, is closed, and `serve` returns once it has ended.
#[tokio::test]
async fn the_relay_stops_when_its_connections_have_ended() {
    let limits = RelayLimits {
        head_timeout: Duration::from_mins(1),
        request_timeout: Duration::from_mins(1),
        conn_max: Duration::from_mins(1),
        ..super::UNAGED
    };
    let mut served = Served::under(limits, &[]).await;
    let mut idle = served.caller(HEALTH).await;
    let mut answer = [0_u8; 15];
    idle.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 200 OK");

    served.stop.take().unwrap().send(()).unwrap();
    let ended = tokio::time::timeout(WAIT, &mut served.server).await;
    assert!(matches!(ended, Ok(Ok(()))), "{ended:?}");
    let closed = read_to_the_end(idle).await;
    assert!(closed.is_some(), "the connection is still open");
}
