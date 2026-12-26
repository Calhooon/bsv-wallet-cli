//! bsv-wallet-relay — ONE public ARC/Arcade callback receiver for a fleet of
//! wallet daemons. Stores callback payloads per token; wallets drain their
//! queue OUTBOUND via `GET /pull` (connect/disconnect at will).
//!
//! Configuration (env, and a `.env` file read whole, read once at start by
//! `bsv_wallet_cli::config::RelaySettings`):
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
use bsv_wallet_cli::config::{load_env_file, RelaySettings};
use bsv_wallet_cli::relay::{drop_aged_rows, make_relay_router, open_relay_db, serve, RelayState};
use std::net::SocketAddr;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    // The `.env` file, all of it or none: one that cannot be read whole is
    // refused here, by its path and the line.
    let not_looked = load_env_file()?;
    // Read once, before anything binds (`bsv_wallet_cli::config`): a
    // malformed value is refused here, naming the variable.
    let settings = RelaySettings::load()?;
    tracing_subscriber::fmt()
        .with_env_filter(
            settings
                .rust_log
                .as_deref()
                .and_then(|directives| EnvFilter::try_new(directives).ok())
                .unwrap_or_else(|| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();
    // No `.env` was looked for above the working directory: said once.
    if let Some(not_looked) = not_looked {
        not_looked.warn();
    }
    let db_path = settings.db;
    let port = settings.port;
    let bind_addr = settings.bind_addr;
    let admin_token = settings
        .admin_token
        .map(|t| Arc::new(t.expose().to_string()));
    let require_register = settings.require_register;
    let limits = settings.limits;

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
