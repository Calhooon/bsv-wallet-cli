#[cfg(test)]
mod arc_callback_tests;
pub mod audit;
pub mod broadcast_follow_up;
pub mod connections;
pub mod error;
pub mod handlers;
mod host_reads;
pub mod open_bounds;
pub mod origin_gate;
pub mod owner_door;
mod page_bounds;
pub mod post_word;
pub mod powers;
pub mod probes;
pub mod types;

use anyhow::Result;
use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bsv_wallet_toolbox::{Chain, Services, StorageSqlx, Wallet};
use serde_json::json;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tower_http::trace::TraceLayer;

use crate::config::{Config, ServerSettings};
use handlers::json_body::{Bounded, TooDeep};
use handlers::WalletState;
pub use origin_gate::{AllowedOrigins, OriginatorRule};

// One 5 s store busy ceiling fits; two do not. Leave time to deliver the
// answer before Arcade's 10 s POST timeout (arcade@1ae1208e64b77b64818044d606638939d9f1834a,
// config/config.go:1291, webhook.http_timeout_ms):
// https://github.com/bsv-blockchain/arcade/blob/1ae1208e64b77b64818044d606638939d9f1834a/config/config.go#L1291
const ARC_CALLBACK_DEADLINE: Duration = Duration::from_secs(8);

/// Serializes createAction; non-spending endpoints (encrypt, getPublicKey,
/// listOutputs, etc.) remain unaffected.
/// Why: With limited UTXOs, concurrent createAction calls race on SQLite's write lock
/// and the loser gets SQLITE_BUSY_SNAPSHOT instead of waiting for the winner's change
/// output. This lock queues them so each spending request sees the previous one's change.
pub type SpendingLock = Arc<tokio::sync::Mutex<()>>;

/// TLS configuration (cert + key paths).
#[derive(Clone)]
#[allow(dead_code)]
pub struct TlsConfig {
    pub cert_path: String,
    pub key_path: String,
}

/// Server configuration (auth, TLS, etc.)
#[derive(Clone)]
pub struct ServerConfig {
    /// Optional bearer token. When set, every request but an `OPTIONS` (CORS
    /// answers it) needs `Authorization: Bearer <token>`. None: auth is off.
    pub auth_token: Option<String>,
    /// The seed (`ALLOWED_ORIGINS`, #411, #414 question 6): the originators
    /// admitted at every door and host route during the seed window, with
    /// no row; empty seeds none, and every page is asked per power.
    pub allowed_origins: AllowedOrigins,
    /// The served doors' held calls (#414 L5b, `powers::Held`): their open
    /// rows, the cap's count and the shutdown, shared by every clone.
    pub held: powers::Held,
    /// The probe record's queue (#539, `probes::Probes`): started on the
    /// served wallet by [`make_router`], shared by every clone.
    pub probes: probes::Probes,
    /// The open doors' bound (#541): this process's counters, never the store's.
    pub bounds: open_bounds::OpenBounds,
    /// Optional TLS config. Requires `--features tls` at build time.
    pub tls: Option<TlsConfig>,
    /// Network the served wallet is on. Drives post-broadcast verification
    /// (which ARC / WoC endpoints to probe). Defaults to `Main`.
    pub chain: Chain,
    /// Address to bind (default `127.0.0.1`). Set `BIND_ADDR=0.0.0.0` for the
    /// tunnel/public-webhook case (`POST /arc-callback` behind cloudflared /
    /// tailscale funnel / direct TLS).
    pub bind_addr: std::net::IpAddr,
    /// Per-wallet ARC/Arcade callback token. When set, `POST /arc-callback`
    /// is enabled, authenticated by THIS token (`Authorization: Bearer` or
    /// `X-CallbackToken`) and EXEMPT from the wallet bearer auth above.
    pub callback_token: Option<String>,
    /// The configuration read at start: the spend gate's settings and the
    /// post-broadcast verifier are built from it once, in [`make_router`].
    pub settings: Arc<Config>,
    /// The spend gate's pause before its one header re-read
    /// ([`crate::spend_gate::HEADER_RETRY_PAUSE`], never configured); the
    /// wire harness sets it short (#506).
    pub header_retry_pause: std::time::Duration,
    /// The daemon's feed: its pull at use and the process's pauses (#618, #710).
    pub feed: crate::chain_feed::ServedFeed,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            auth_token: None,
            allowed_origins: AllowedOrigins::default(),
            held: powers::Held::default(),
            probes: probes::Probes::default(),
            bounds: open_bounds::OpenBounds::default(),
            tls: None,
            chain: Chain::Main,
            bind_addr: std::net::IpAddr::from([127, 0, 0, 1]),
            callback_token: None,
            settings: Arc::new(Config::default()),
            header_retry_pause: crate::spend_gate::HEADER_RETRY_PAUSE,
            feed: crate::chain_feed::ServedFeed::default(),
        }
    }
}

impl ServerConfig {
    /// The served wallet's server settings from the configuration
    /// (`BIND_ADDR`, `AUTH_TOKEN`, `TLS_CERT_PATH` with `TLS_KEY_PATH`), on
    /// `chain`. `/arc-callback` is enabled when a callback token exists: the
    /// Arcade runtime's (`arcade_token`), else an explicit `CALLBACK_TOKEN`.
    ///
    /// # Errors
    ///
    /// The [`OriginatorRule`] an `allowed_origins` entry breaks (a
    /// configuration built in-process rather than read from
    /// `ALLOWED_ORIGINS`, whose read refuses the same entry at start).
    pub fn from_config(
        settings: &Arc<Config>,
        chain: Chain,
        arcade_token: Option<String>,
    ) -> Result<Self, OriginatorRule> {
        let (server, services) = (&settings.server, &settings.services);
        let owned = |t: &crate::config::Secret| t.expose().to_string();
        let tls = (server.tls_cert_path.clone()).zip(server.tls_key_path.clone());
        Ok(Self {
            auth_token: server.auth_token.as_ref().map(owned),
            allowed_origins: AllowedOrigins::new(server.allowed_origins.iter().cloned())?,
            tls: tls.map(|(cert_path, key_path)| TlsConfig {
                cert_path,
                key_path,
            }),
            chain,
            bind_addr: server.bind_addr,
            callback_token: arcade_token.or_else(|| services.callback_token.as_ref().map(owned)),
            settings: settings.clone(),
            ..Self::default()
        })
    }
}

/// The bind guard (0.7.1). With no bearer token a served wallet answers any
/// caller that can reach it, and its two BEEF doors take a body of any size
/// (0.7.0), so an address beyond loopback needs a token or the operator's
/// explicit `allow_no_token`. An empty token, which the configuration refuses
/// at start (#800), never permits the bind. Loopback is
/// unchanged. Run at startup, before the wallet is opened or a socket bound.
pub fn refuse_open_bind(
    bind_addr: std::net::IpAddr,
    auth_token: Option<&str>,
    allow_no_token: bool,
) -> Result<()> {
    let has_token = auth_token.is_some_and(|t| !t.is_empty());
    if has_token || allow_no_token || bind_addr.to_canonical().is_loopback() {
        return Ok(());
    }
    anyhow::bail!(
        "refusing to bind {bind_addr}: no bearer token is configured, and a wallet served \
         beyond loopback without one answers anyone who can reach it. Set AUTH_TOKEN, or pass \
         --allow-no-token to bind it open deliberately."
    )
}

/// [`refuse_open_bind`] on the settings the served commands bind with
/// (`BIND_ADDR`, `AUTH_TOKEN`).
pub fn refuse_open_bind_for(settings: &ServerSettings, allow_no_token: bool) -> Result<()> {
    let token = settings.auth_token.as_ref().map(|t| t.expose());
    refuse_open_bind(settings.bind_addr, token, allow_no_token)
}

/// Auth middleware — checks Bearer token if configured.
async fn auth_middleware(headers: HeaderMap, request: Request, next: Next) -> Response {
    // /arc-callback is EXEMPT from wallet bearer auth: it is authenticated by
    // the per-wallet callback token inside its own handler (ARC/Arcade call it
    // with `Authorization: Bearer <callback-token>`, not the wallet token).
    if request.uri().path() == "/arc-callback" {
        return next.run(request).await;
    }

    // Extract config from request extensions
    let token = request
        .extensions()
        .get::<ServerConfig>()
        .and_then(|c| c.auth_token.clone());

    if let Some(expected) = token {
        let provided = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));

        match provided {
            // The bearer's caller: its answer is written to its end whoever
            // needs a place.
            Some(t) if t == expected => connections::vouch(&request),
            _ => {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"code": "UNAUTHORIZED", "message": "Invalid or missing bearer token"})),
                )
                    .into_response();
            }
        }
    }

    next.run(request).await
}

/// Build the axum Router with all 28 WalletInterface endpoints.
/// The start-time heal of a 0.15 process's holds is still owed: it failed
/// at start (the store busy, say), so the next served request tries it
/// again, until one succeeds.
#[derive(Clone, Default)]
pub struct HealOwed(Arc<std::sync::atomic::AtomicBool>);

impl HealOwed {
    pub fn owed() -> Self {
        Self(Arc::new(std::sync::atomic::AtomicBool::new(true)))
    }

    #[allow(dead_code)] // read by the tests
    pub fn is_owed(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The heal of a 0.15 process's holds, at start or owed by a start that
/// failed: logged either way, never a request's error.
async fn heal_at_start(wallet: &WalletState) -> bool {
    match crate::spend_gate::heal_if_held(wallet.storage()).await {
        Ok(0) => true,
        Ok(n) => {
            tracing::info!(
                coins = n,
                "spend gate: healed the holds a 0.15 process left"
            );
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "spend gate: the holds a 0.15 process left were not healed; the next request tries again");
            false
        }
    }
}

/// A request after a start whose heal failed tries the heal once more,
/// before the request, after auth. Its own answer is unchanged by it.
async fn heal_owed(
    axum::extract::State(wallet): axum::extract::State<WalletState>,
    axum::Extension(owed): axum::Extension<HealOwed>,
    request: Request,
    next: middleware::Next,
) -> Response {
    if owed.0.swap(false, std::sync::atomic::Ordering::SeqCst) && !heal_at_start(&wallet).await {
        owed.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    next.run(request).await
}

/// The spend gate's settings [`make_router_owing`] serves: the
/// configuration's, with `config`'s pause before the header re-read.
fn gate_options(config: &ServerConfig) -> crate::spend_gate::GateOptions {
    crate::spend_gate::GateOptions {
        header_retry_pause: config.header_retry_pause,
        feed_at_use: config.feed.at_use.clone(),
        ..crate::spend_gate::GateOptions::from_config(&config.settings)
    }
}

#[allow(dead_code)] // the binary serves through `run`; the tests build it
pub fn make_router(wallet: WalletState, config: ServerConfig) -> Router {
    make_router_owing(wallet, config, HealOwed::default())
}

/// [`make_router`], with the start-time heal owed when `owed` says so.
pub fn make_router_owing(wallet: WalletState, config: ServerConfig, owed: HealOwed) -> Router {
    let cors = origin_gate::cors();
    let allowed = config.allowed_origins.clone();
    let held = config.held.clone();
    let probes = config.probes.started(&wallet);
    let cfg = config.clone();
    let spending_lock: SpendingLock = Arc::new(tokio::sync::Mutex::new(()));
    // Post-broadcast verifier — lets `/createAction` fail loudly when ARC
    // silently dropped an immediate broadcast (e.g. 465 fee-too-low on a deep
    // unconfirmed BEEF) instead of returning a phantom txid.
    let verifier = crate::broadcast_verify::BroadcastVerifier::new(config.chain, &config.settings);
    // The spend gate's settings, once: a request reads these, never the
    // environment.
    let gate = gate_options(&config);

    let doors = Router::new()
        // Status endpoints accept BOTH GET and POST: @bsv/sdk's HTTPWalletJSON substrate
        // POSTs every method (incl. these), while curl/CLI clients GET them. Supporting
        // both makes the server wire-compatible with browser WalletClient connections.
        .route(
            "/isAuthenticated",
            get(handlers::is_authenticated).post(handlers::is_authenticated),
        )
        .route("/getPublicKey", post(handlers::get_public_key))
        // PERMISSION AUDIT (not BRC-100): what a wallet with a human behind it
        // would have prompted for. See `audit.rs` — this daemon grants everything
        // silently, which is what makes it headless AND blind.
        .route("/permission-audit", get(host_reads::permission_audit))
        .route(
            "/permission-audit/reset",
            post(host_reads::permission_audit_reset),
        )
        // CHAIN FEED, HEALTH (not BRC-100): the feed's status; open refusal holds.
        .route("/chain-feed", get(host_reads::chain_feed_status))
        .route("/health", get(host_reads::health))
        // THE TRACKER'S WORD (not BRC-100): one transaction's stored word,
        // its height, its pending re-ask and, for `mined`, the stored
        // proof's root and height. Behind the same auth as `/chain-feed`.
        .route("/tx/{txid}", get(host_reads::tx_word))
        .route("/createSignature", post(handlers::create_signature))
        // The two doors that carry a caller's BEEF (`inputBEEF`, `tx`): no
        // body cap, a valid BEEF is never refused for its size (see
        // `BEEF_DOORS`).
        .route(
            "/createAction",
            post(handlers::create_action).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/internalizeAction",
            post(handlers::internalize_action).layer(DefaultBodyLimit::disable()),
        )
        // Batch 1: Status (GET + POST for HTTPWalletJSON compat)
        .route(
            "/getHeight",
            get(handlers::get_height).post(handlers::get_height),
        )
        .route(
            "/getNetwork",
            get(handlers::get_network).post(handlers::get_network),
        )
        .route(
            "/getVersion",
            get(handlers::get_version).post(handlers::get_version),
        )
        .route(
            "/waitForAuthentication",
            get(handlers::wait_for_authentication).post(handlers::wait_for_authentication),
        )
        // Batch 2: Header
        .route("/getHeaderForHeight", post(handlers::get_header_for_height))
        // Batch 3: Crypto
        .route("/verifySignature", post(handlers::verify_signature))
        .route("/encrypt", post(handlers::encrypt))
        .route("/decrypt", post(handlers::decrypt))
        .route("/createHmac", post(handlers::create_hmac))
        .route("/verifyHmac", post(handlers::verify_hmac))
        // Batch 4: Transaction workflow
        .route("/signAction", post(handlers::sign_action))
        .route("/abortAction", post(handlers::abort_action))
        .route("/listActions", post(handlers::list_actions))
        .route("/listOutputs", post(handlers::list_outputs))
        .route("/relinquishOutput", post(handlers::relinquish_output))
        // Batch 5: Certificates
        .route("/acquireCertificate", post(handlers::acquire_certificate))
        .route("/listCertificates", post(handlers::list_certificates))
        .route("/proveCertificate", post(handlers::prove_certificate))
        .route(
            "/relinquishCertificate",
            post(handlers::relinquish_certificate),
        )
        // Batch 6: Discovery + Key linkage
        .route(
            "/discoverByIdentityKey",
            post(handlers::discover_by_identity_key),
        )
        .route(
            "/discoverByAttributes",
            post(handlers::discover_by_attributes),
        )
        .route(
            "/revealCounterpartyKeyLinkage",
            post(handlers::reveal_counterparty_key_linkage),
        )
        .route(
            "/revealSpecificKeyLinkage",
            post(handlers::reveal_specific_key_linkage),
        )
        // ARC/Arcade proof-delivery webhook (callback-token auth, exempt from
        // wallet bearer auth — see auth_middleware).
        .route("/arc-callback", post(arc_callback))
        // The last layer added runs first: body limit, trace, extensions, the
        // preflight's gate (an OPTIONS with no Origin is refused, #411), CORS
        // (it answers every parsed Origin's OPTIONS and echoes it on every
        // answer, #414 L5b; a preflight carries no bearer, and the echo rides
        // a 401 so a browser reads it: #138), auth, the browser gate (#411,
        // #414), a revoked row the body cannot change (#753), all BEFORE the
        // body is read, the body; each door then asks its powers (`powers`).
        .layer(middleware::from_fn_with_state(wallet.clone(), heal_owed))
        .layer(middleware::from_fn(lenient_json_body))
        .layer(middleware::from_fn_with_state(
            wallet.clone(),
            powers::refuse_revoked,
        ))
        .layer(middleware::from_fn(origin_gate::gate))
        .layer(middleware::from_fn(auth_middleware))
        .layer(cors)
        .layer(middleware::from_fn(origin_gate::preflight))
        .with_state(wallet.clone());

    // The owner's routes (#414) take their own paths before the doors,
    // behind the owner's admission and the bearer, never the page gate,
    // the CORS layer or the preflight's gate; every other path is the
    // doors' as before. The extensions, the trace and the body cap below
    // serve both.
    owner_door::routes()
        .with_state(wallet)
        .fallback_service(doors)
        .layer(axum::Extension(allowed))
        .layer(axum::Extension(held))
        .layer(axum::Extension(probes))
        .layer(axum::Extension(cfg.bounds.clone()))
        .layer(axum::Extension(cfg))
        .layer(axum::Extension(spending_lock))
        .layer(axum::Extension(verifier))
        .layer(axum::Extension(gate))
        .layer(axum::Extension(
            crate::spend_gate::send_with::Deferred::default(),
        ))
        .layer(axum::Extension(owed))
        .layer(TraceLayer::new_for_http())
        .layer(DefaultBodyLimit::max(BODY_CAP))
}

/// `POST /arc-callback` — ARC/Arcade status webhook receiving push status
/// updates and (on MINED) the merkle path, straight into wallet storage.
///
/// Authenticated by the per-wallet callback token: ARC-convention
/// `Authorization: Bearer <callback-token>` or an `X-CallbackToken` header
/// (both accepted — broadcaster implementations vary). Returns 404 when no
/// callback token is configured (route effectively disabled).
///
/// Ingestion has an 8 s deadline, below Arcade's 10 s POST timeout:
/// <https://github.com/bsv-blockchain/arcade/blob/1ae1208e64b77b64818044d606638939d9f1834a/config/config.go#L1291>
/// Expiration is 503 `STORE_BUSY` with `Retry-After: 1`; an earlier typed
/// busy keeps its existing message.
async fn arc_callback(state: axum::extract::State<WalletState>, request: Request) -> Response {
    arc_callback_with_deadline(state, request, ARC_CALLBACK_DEADLINE).await
}

async fn arc_callback_with_deadline(
    axum::extract::State(wallet): axum::extract::State<WalletState>,
    request: Request,
    deadline: Duration,
) -> Response {
    let expected = request
        .extensions()
        .get::<ServerConfig>()
        .and_then(|c| c.callback_token.clone());
    let Some(expected) = expected else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"code": "CALLBACK_DISABLED", "message": "no callback token configured"})),
        )
            .into_response();
    };

    let headers = request.headers().clone();
    let provided = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string)
        .or_else(|| {
            headers
                .get("x-callbacktoken")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        });

    if provided.as_deref() != Some(expected.as_str()) {
        // Arcade authenticates its webhook POSTs as `Authorization: Bearer
        // <X-CallbackToken>` — a 401 here means a token mismatch and Arcade
        // will burn its (~10) retries, then permanently drop the submission.
        tracing::warn!(
            has_authorization = headers.contains_key("authorization"),
            has_x_callbacktoken = headers.contains_key("x-callbacktoken"),
            "arc-callback: rejected POST with invalid/missing callback token"
        );
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"code": "UNAUTHORIZED", "message": "invalid or missing callback token"})),
        )
            .into_response();
    }

    // The token's holder is the caller this door answers.
    connections::vouch(&request);
    match arc_payload(request).await {
        Ok(payload) => ingest_arc_before_deadline(wallet.storage(), &payload, deadline).await,
        Err(refused) => refused,
    }
}

/// The most bytes of an accepted callback's body that are read.
const CALLBACK_CAP: usize = 1_000_000;

/// An accepted callback's payload: its body read, [`CALLBACK_CAP`] bytes at
/// most, bounded in depth, then parsed; the refusal otherwise. A body with a
/// content type is cleaned as the doors' are.
#[allow(clippy::result_large_err)] // The response is the refusal.
async fn arc_payload(request: Request) -> Result<serde_json::Value, Response> {
    let typed = (request.headers()).contains_key(axum::http::header::CONTENT_TYPE);
    let bytes = axum::body::to_bytes(request.into_body(), CALLBACK_CAP)
        .await
        .map_err(|_| too_large())?;
    let bad_json = |message: String| {
        let body = json!({"code": "BAD_JSON", "message": message});
        (StatusCode::BAD_REQUEST, Json(body)).into_response()
    };
    let too_deep = |_| bad_json(TooDeep::WORDS.into());
    let body = Bounded::of(&bytes).map_err(too_deep)?;
    let fixed = match sanitize_lone_surrogates(&bytes) {
        std::borrow::Cow::Owned(fixed) if typed => Some(fixed),
        _ => None,
    };
    let body = match &fixed {
        Some(fixed) => Bounded::of(fixed).map_err(too_deep)?,
        None => body,
    };
    serde_json::from_slice(body.to_parse()).map_err(|e| bad_json(e.to_string()))
}

/// The refusal of a body past the bytes its door reads.
fn too_large() -> Response {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        Json(json!({"code": "TOO_LARGE", "message": "payload too large"})),
    )
        .into_response()
}

async fn ingest_arc_before_deadline(
    storage: &StorageSqlx,
    payload: &serde_json::Value,
    deadline: Duration,
) -> Response {
    // The deadline covers the store and the header service's inline MINED root
    // check; it cannot identify which waited. timeout drops the ingest future.
    // Toolbox 0.13.0's Seen/InBlock/Mined paths have two separate writes:
    // broadcast memory's BEGIN IMMEDIATE (its busy is swallowed by
    // record_broadcast_status_quiet), then the request UPDATE, and no transaction
    // wraps both (toolbox #205 commits the status and the hint in one). sqlx rolls
    // back an unacknowledged BEGIN, but a running UPDATE can land after the 503:
    // request unmined, transaction sending, memory empty. A retry converges: the
    // status updates are conditional, the memory ladder upserts, ingest_merkle_proof
    // commits proof and completion links together, reusing a matching anchor. The
    // tests cover cancellation before any write on all three paths and after the
    // statuses land on MINED: one retry equals a clean delivery, a second is a no-op.
    match tokio::time::timeout(
        deadline,
        crate::arc_ingest::ingest_arc_payload(storage, payload),
    )
    .await
    {
        Ok(Ok(action)) => (
            StatusCode::OK,
            Json(json!({"ok": true, "action": format!("{:?}", action)})),
        )
            .into_response(),
        Ok(Err(e)) => {
            if let Some(busy) = error::AppError::of_store(&e) {
                return busy.into_response();
            }
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"code": "BAD_PAYLOAD", "message": e.to_string()})),
            )
                .into_response()
        }
        Err(_) => error::AppError::new(
            error::Kind::StoreBusy,
            format!("the arc-callback deadline of {deadline:?} elapsed before the toolbox answered (the store or the header service)"),
        )
        .into_response(),
    }
}

/// Browser wallets accept JSON whose strings carry lone UTF-16 surrogate escapes
/// (`"\ud83d"` without its pair); serde does not, so a page whose keyID or data
/// happened to contain one got `400 Failed to parse the request body as JSON:
/// keyID: lone leading surrogate` from this wallet while MetaNet Desktop served
/// the same call (beta soak, 2026-09-02, two logins lost). A browser's encoder
/// turns such a code unit into U+FFFD when it hashes the string, so the same
/// substitution here yields the same bytes the JS wallet would derive from.
pub fn sanitize_lone_surrogates(input: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if !input.windows(2).any(|w| w == b"\\u") {
        return std::borrow::Cow::Borrowed(input);
    }
    let hex4 = |b: &[u8]| -> Option<u32> {
        if b.len() < 4 {
            return None;
        }
        std::str::from_utf8(&b[..4])
            .ok()
            .and_then(|h| u32::from_str_radix(h, 16).ok())
    };
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    let mut changed = false;
    while i < input.len() {
        if input[i] == b'\\' && i + 1 < input.len() && input[i + 1] == b'u' {
            if let Some(cu) = hex4(&input[i + 2..]) {
                let is_lead = (0xD800..=0xDBFF).contains(&cu);
                let is_trail = (0xDC00..=0xDFFF).contains(&cu);
                if is_lead {
                    let next = &input[i + 6..];
                    let paired = next.len() >= 6
                        && next[0] == b'\\'
                        && next[1] == b'u'
                        && hex4(&next[2..]).is_some_and(|t| (0xDC00..=0xDFFF).contains(&t));
                    if paired {
                        out.extend_from_slice(&input[i..i + 12]);
                        i += 12;
                        continue;
                    }
                    out.extend_from_slice(b"\\ufffd");
                    changed = true;
                    i += 6;
                    continue;
                }
                if is_trail {
                    out.extend_from_slice(b"\\ufffd");
                    changed = true;
                    i += 6;
                    continue;
                }
                out.extend_from_slice(&input[i..i + 6]);
                i += 6;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    if changed {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(input)
    }
}

/// The routes whose JSON body carries a caller's BEEF. Their body is read
/// whole with no cap: the BRC-100 JSON wire carries the BEEF as one array, so
/// the body is held in memory (linear in the BEEF, about four bytes of body
/// per byte of BEEF) and the BEEF is then judged by the toolbox's streaming
/// reader for invalid bytes only. Every other route keeps
/// [`BODY_CAP`].
const BEEF_DOORS: [&str; 2] = ["/createAction", "/internalizeAction"];

/// The body cap of the routes that carry no BEEF.
const BODY_CAP: usize = 50 * 1024 * 1024;

/// Rewrite lone surrogate escapes in request bodies before the `Json`
/// extractors see them (see [`sanitize_lone_surrogates`]): any content type,
/// as the doors read JSON under any (#122 item 3); with none, `{}` is read.
/// A body whose `originator` disagrees with the admitted `Origin` is
/// refused here, once it is read (#411). A body past the cap is 413
/// `TOO_LARGE`, and one nested deeper than 64 levels is refused as a body
/// that is not JSON, each before anything is parsed of it (#753). While the
/// body of a page no layer has admitted yet is still arriving, its
/// connection gives way as one that asks nothing does. The callback's body
/// is not read here: its door judges its token first.
async fn lenient_json_body(request: Request, next: Next) -> Response {
    let typed = (request.headers()).contains_key(axum::http::header::CONTENT_TYPE);
    if !typed || request.uri().path() == origin_gate::EXEMPT {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let cap = if BEEF_DOORS.contains(&parts.uri.path()) {
        usize::MAX
    } else {
        BODY_CAP
    };
    let arriving = origin_gate::admitted_by_none(&parts.extensions)
        .then(|| connections::receives(&parts.extensions));
    let bytes = match axum::body::to_bytes(body, cap).await {
        Ok(b) => b,
        Err(_) => return too_large(),
    };
    drop(arriving);
    let body = match Bounded::of(&bytes) {
        Ok(body) => body,
        Err(deep) => return deep.into_response(),
    };
    let fixed = match sanitize_lone_surrogates(&bytes) {
        std::borrow::Cow::Borrowed(_) => None,
        std::borrow::Cow::Owned(fixed) => {
            tracing::warn!(
                path = %parts.uri.path(),
                "json body carried a lone UTF-16 surrogate escape; substituted U+FFFD"
            );
            Some(fixed)
        }
    };
    // The body as the door reads it: its originator is judged there.
    let read = match fixed.as_deref().map_or(Ok(body), Bounded::of) {
        Ok(read) => read,
        Err(deep) => return deep.into_response(),
    };
    if let Some(refused) = origin_gate::refuse_body(&parts.extensions, read) {
        return refused;
    }
    let body = fixed.map_or_else(|| axum::body::Body::from(bytes), axum::body::Body::from);
    next.run(Request::from_parts(parts, body)).await
}

pub async fn run(wallet: WalletState, port: u16, config: ServerConfig) -> Result<()> {
    connections::ready(config.tls.is_some());
    // Once at start (daemon and serve both come here): the holds a 0.15
    // process left in `spend_gate_holds` are change again. The gate writes
    // no hold from 0.16: it offers (`create_action_offering`). A heal that
    // fails here is owed, and the next served request tries it again.
    let owed = if heal_at_start(&wallet).await {
        HealOwed::default()
    } else {
        HealOwed::owed()
    };
    // Once at start, before the server binds (#414 L5b): no caller survives
    // a restart, so every open pending row is withdrawn; the seed is logged
    // by name.
    crate::store::origin_grants::sweep_open(wallet.storage())
        .await
        .map_err(|e| e.context("origin grants: the open requests of a previous run"))?;
    config.allowed_origins.log_seed();
    let tls = config.tls.clone();
    let bind_addr = config.bind_addr;
    let held = config.held.clone();
    let app = make_router_owing(wallet, config, owed);
    let addr = SocketAddr::from((bind_addr, port));

    let scheme = if tls.is_some() { "HTTPS" } else { "HTTP" };
    let tls = tls.as_ref().map(connections::tls).transpose()?;
    tracing::info!("{scheme} server listening on {addr}");
    eprintln!("{scheme} server listening on {addr}");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    let (signal_fault, mut signal_fault_rx) = tokio::sync::oneshot::channel();
    let shutdown = shutdown_signal(signal_fault, held);
    connections::serve_over(listener, app, tls, shutdown).await;
    // A listener that could not be installed shuts the server down and is
    // the caller's error, never a panic.
    if let Ok(e) = signal_fault_rx.try_recv() {
        return Err(anyhow::Error::new(e).context("failed to listen for ctrl-c"));
    }

    Ok(())
}

pub fn make_wallet_state(wallet: Wallet<StorageSqlx, Services>) -> WalletState {
    Arc::new(wallet)
}

/// Build a `WalletState` from an existing `Arc<Wallet>`.
///
/// Use this when the caller is already holding an `Arc<Wallet>` and wants the
/// HTTP server to share the *same* wallet instance — same identity key, same
/// balance, same UTXO set. Avoids opening a second `Wallet` handle against
/// the same SQLite DB (which would work via busy_timeout but adds write
/// contention and a second instance of any in-memory caches).
#[allow(dead_code)] // public API for external callers; not used inside this binary
pub fn make_wallet_state_from_arc(wallet: Arc<Wallet<StorageSqlx, Services>>) -> WalletState {
    wallet
}

/// Ctrl-c, then the held calls' shutdown: `with_graceful_shutdown` waits
/// for in-flight requests, and a held call would hold it, so each answers
/// 503 `WALLET_BRIDGE_UNAVAILABLE` and withdraws its row (#414 L5b, W13).
async fn shutdown_signal(fault: tokio::sync::oneshot::Sender<std::io::Error>, held: powers::Held) {
    if let Err(e) = tokio::signal::ctrl_c().await {
        let _ = fault.send(e);
        held.shut_down();
        return;
    }
    eprintln!("\nShutting down...");
    held.shut_down();
}

/// Host-route store faults keep their code unless the store is busy by
/// type (#203, #227). The position tests feed a real busy error at each read
/// and require 503 with the shared body and retry header. Helper tests
/// check that store reads preserve its type, including the proof query.
fn host_route_fault(e: &anyhow::Error, code: &str) -> Response {
    if let Some(busy) = error::AppError::of_store(e) {
        return busy.into_response();
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "code": code, "message": e.to_string() })),
    )
        .into_response()
}

#[cfg(test)]
mod lenient_json_tests;

#[cfg(test)]
mod body_order_tests;

#[cfg(test)]
mod bearer_tests;

#[cfg(test)]
mod bind_guard_tests;

#[cfg(test)]
mod connections_tests;

#[cfg(test)]
#[cfg(feature = "tls")]
mod tls_tests;

#[cfg(test)]
mod owner_door_tests;

#[cfg(test)]
mod retry_pause_tests;

#[cfg(test)]
mod powers_tests;

#[cfg(test)]
mod probes_tests;
