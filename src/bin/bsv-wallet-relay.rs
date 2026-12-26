//! bsv-wallet-relay — ONE public ARC/Arcade callback receiver for a fleet of
//! wallet daemons. Stores callback payloads per token; wallets drain their
//! queue OUTBOUND via `GET /pull` (connect/disconnect at will).
//!
//! Configuration (env):
//! - `RELAY_DB` — sqlite queue path (default `relay.db`)
//! - `RELAY_PORT` — listen port (default `3390`)
//! - `BIND_ADDR` — bind address (default `0.0.0.0` — this IS the public
//!   receiver; front it with TLS/tunnel)
//! - `RELAY_ADMIN_TOKEN` — enables `POST /register` with this bearer (at
//!   least 16 characters)
//! - `RELAY_REQUIRE_REGISTER=1` — disable auto-registration on first /pull
//! - `RELAY_MAX_TOKENS`, `RELAY_TOKEN_MAX_ROWS`, `RELAY_TOKEN_MAX_BYTES`,
//!   `RELAY_ROW_MAX_AGE_SECS`, `RELAY_MAX_CONNECTIONS`,
//!   `RELAY_MAX_IN_FLIGHT`, `RELAY_HEAD_TIMEOUT_SECS`, `RELAY_REQUEST_TIMEOUT_SECS`,
//!   `RELAY_CONN_MAX_SECS` — what a token, a request and a connection may
//!   cost (`bsv_wallet_cli::relay`, "What a token costs")
//!
//! See `bsv_wallet_cli::relay` for the endpoint contract.

use anyhow::Result;
use bsv_wallet_cli::environment::{load_env_file, require_text, RELAY_VARIABLES};
use bsv_wallet_cli::relay::{
    drop_aged_rows, make_relay_router, open_relay_db, serve, RelaySettings, RelayState,
};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    // The `.env` file, all of it or none, and every variable held to be
    // text: refused here, before anything reads one.
    let not_looked = load_env_file()?;
    require_text(RELAY_VARIABLES)?;
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    // No `.env` was looked for above the working directory: said once.
    if let Some(not_looked) = not_looked {
        not_looked.warn();
    }
    // Read once, before anything opens or binds: a malformed value is
    // refused here, naming the variable.
    let settings = RelaySettings::load()?;
    let limits = settings.limits;

    let db_path = std::env::var("RELAY_DB").unwrap_or_else(|_| "relay.db".to_string());
    let port: u16 = std::env::var("RELAY_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3390);
    let bind_addr: IpAddr = std::env::var("BIND_ADDR")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| "0.0.0.0".parse().unwrap());
    let admin_token = settings.admin_token.map(Arc::new);
    let require_register = std::env::var("RELAY_REQUIRE_REGISTER")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let pool = open_relay_db(&db_path).await?;
    drop_aged_rows(&pool, &limits).await;
    let app = make_relay_router(RelayState::new(pool, admin_token, require_register, limits));

    let addr = SocketAddr::from((bind_addr, port));
    tracing::info!(
        %addr,
        db = %db_path,
        require_register,
        max_tokens = limits.max_tokens,
        token_max_rows = limits.token_max_rows,
        token_max_bytes = limits.token_max_bytes,
        row_max_age_secs = limits.row_max_age.as_secs(),
        max_connections = limits.max_connections,
        max_in_flight = limits.max_in_flight,
        head_timeout_secs = limits.head_timeout.as_secs(),
        request_timeout_secs = limits.request_timeout.as_secs(),
        conn_max_secs = limits.conn_max.as_secs(),
        "bsv-wallet-relay listening"
    );
    eprintln!("bsv-wallet-relay listening on {addr} (db: {db_path})");

    let listener = tokio::net::TcpListener::bind(addr).await?;
    serve(listener, app, limits, async {
        tokio::signal::ctrl_c().await.ok();
        eprintln!("\nShutting down relay...");
    })
    .await;

    Ok(())
}
