//! The per-wallet daemon composition, extracted from `daemon.rs` so ONE
//! process can run it for MANY wallets (`serve-fleet --daemon`, bsv-low plan
//! row D2 follow-up 2026-09-01).
//!
//! WHY the fleet needs DAEMON semantics, not bare `serve`: the harness's
//! serveWallet comment (bsv-low app/e2e/lib/cli.ts) — bare serve never proves
//! 0-conf ancestry, so back-to-back hands pile deep "unproven ancestor" BEEF
//! chains until createAction 502s mid-hand. Every tenant here gets its OWN
//! monitor (proof fetches, Arcade SSE when configured), its own auto-reconcile
//! task, and its own HTTP server — the same composition `daemon` runs for one
//! wallet, N times on one runtime.
//!
//! Env stays GLOBAL (services config, TLS, AUTH_TOKEN, BIND_ADDR, monitor
//! knobs): the fleet is uniform by design, and `serve_fleet` REFUSES a seat
//! whose own .env diverges on a service-relevant key before this module ever
//! runs (fail-fast beats a silently misconfigured tenant).

use anyhow::{Context, Result};
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::{ListOutputsArgs, WalletInterface};
use bsv_wallet_toolbox::{
    ArcadeMonitorConfig, Chain, Monitor, MonitorOptions, Services, StorageSqlx, Wallet,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::server::{self, ServerConfig, TlsConfig};
use crate::services_env;

/// A running tenant: the monitor (stop it on shutdown) + the server task.
pub struct TenantHandle {
    pub port: u16,
    pub monitor: Monitor<StorageSqlx, Services>,
    pub server: tokio::task::JoinHandle<Result<()>>,
}

/// Start one wallet's FULL daemon composition (monitor + reconcile task +
/// relay poller when configured + HTTP server) on `port`. Mirrors
/// `daemon::run` exactly, parameterized by (db, root key, port).
pub async fn start(db: &str, root_key_hex: &str, chain: Chain, port: u16) -> Result<TenantHandle> {
    let root_key = PrivateKey::from_hex(root_key_hex)?;

    // One store over the file (`store::open_shared`): the wallet's handle
    // and the monitor's share one writer pool and one reservation set.
    let (storage, storage_arc) = crate::store::open_shared(db).await?;

    let db_path = db.to_string();
    let make_services = |chain: Chain| -> anyhow::Result<Services> {
        let opts = services_env::services_options_from_env(chain, &db_path)?;
        Ok(Services::with_options(chain, opts)?)
    };

    let arcade_rt = services_env::arcade_runtime(chain, db)?;
    if let Some(ref rt) = arcade_rt {
        eprintln!(
            "[{port}] Arcade V2 mode: {} (SSE status stream enabled)",
            rt.url
        );
        if let Some(ref cb) = rt.public_callback_url {
            eprintln!("[{port}] Arcade webhook: {cb} (X-CallbackUrl on submits)");
        }
    }

    let services = make_services(chain)?;
    if let Some(ref ct) = services.chaintracks {
        storage.set_chain_tracker(ct.clone()).await;
    }
    let services_arc = Arc::new(services);

    let mut monitor_opts = MonitorOptions::default();
    if let Some(ref rt) = arcade_rt {
        monitor_opts.arcade = Some(ArcadeMonitorConfig {
            url: rt.url.clone(),
            callback_token: rt.callback_token.clone(),
        });
    }
    if let Some(secs) = std::env::var("MONITOR_CHECK_PROOFS_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|s| *s > 0)
    {
        monitor_opts.tasks.check_for_proofs.interval = std::time::Duration::from_secs(secs);
        monitor_opts.tasks.check_for_proofs.start_immediately = true;
    }
    // The monitor's reorg and review tasks demote a proof whose root moved
    // and re-ask its courier once (toolbox 0.10.0 `reask_lost_proof`): with
    // either running, a `stale` episode's follow-up is theirs, never the
    // served pass's too (`TickOptions::monitor_runs`).
    let monitor_runs =
        monitor_opts.tasks.reorg.enabled || monitor_opts.tasks.review_proven_txs.enabled;
    let monitor = Monitor::with_options(storage_arc.clone(), services_arc.clone(), monitor_opts);
    monitor
        .start()
        .await
        .map_err(|e| anyhow::anyhow!("{}", e))?;
    eprintln!("[{port}] Monitor started");

    // The header service's chain-event feed: one stream, one stored
    // cursor, every envelope to the tracker (`chain_feed`). `off` has no
    // header service and so no feed.
    let feed_url =
        services_env::chaintracks_url_for(std::env::var("CHAINTRACKS_URL").ok().as_deref())?;
    let feed_held = feed_url.is_some();
    if let Some(feed_url) = feed_url {
        let feed_storage = storage_arc.clone();
        let feed_services = services_arc.clone();
        eprintln!("[{port}] Chain-event feed: {feed_url}/events/stream");
        tokio::spawn(async move {
            crate::chain_feed::run(
                &feed_url,
                &feed_storage,
                &*feed_services,
                &crate::tracker_host::SystemClock,
                &crate::tracker_host::TickOptions::from_env(),
                &crate::chain_feed::FeedOptions::default(),
            )
            .await
        });
    }

    // The wallet takes its store and services by value: the store's other
    // handle (its chain tracker, set above, is every handle's) and its own
    // `Services`.
    let services2 = make_services(chain)?;
    let wallet = Wallet::new(Some(root_key), storage, services2)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e))?;
    let wallet_state = server::make_wallet_state(wallet);

    let tls = match (
        std::env::var("TLS_CERT_PATH").ok(),
        std::env::var("TLS_KEY_PATH").ok(),
    ) {
        (Some(cert_path), Some(key_path)) => Some(TlsConfig {
            cert_path,
            key_path,
        }),
        _ => None,
    };
    let callback_token = arcade_rt
        .as_ref()
        .map(|rt| rt.callback_token.clone())
        .or_else(|| {
            std::env::var("CALLBACK_TOKEN")
                .ok()
                .filter(|s| !s.is_empty())
        });
    let bind_addr = server::bind_addr_from_env();
    // Beside the bearer: the hosts whose web pages are answered without it.
    let origins = server::allowed_origins_from_env()?;
    let config = ServerConfig {
        auth_token: std::env::var("AUTH_TOKEN").ok(),
        tls,
        chain,
        bind_addr,
        callback_token,
    };

    // The served pass, as `serve` runs it (`broadcast_reconcile`): the
    // tracker's pass (the wallet's creators tracked, a proven creator
    // adopted from its stored proof, the re-asks that are due), the sweep
    // and the spend guard, every `BROADCAST_RECONCILE_INTERVAL_SECS`
    // (default 60; `BROADCAST_RECONCILE=0` turns it off). No SSE drain
    // here: the monitor holds Arcade's stream. With the feed held, the pass
    // keeps no ring of tips: a reorg reaches the mined words through the
    // feed and the crate's own recheck, and the pass asks a proof only for
    // a word whose root moved (ruling (5)). A `stale` word's follow-up at
    // the broadcasters is the monitor's (`monitor_runs`). The task lives as
    // long as the process.
    let _served = crate::broadcast_reconcile::spawn_served_loop(
        wallet_state.clone(),
        None,
        feed_held,
        monitor_runs,
    );

    // Periodic UTXO count check + auto-reconcile abandoned txs (#18, THE
    // RELEASE RULE 2026-08-29) — per tenant, same knobs as daemon.
    let min_utxos: usize = std::env::var("MIN_UTXOS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let check_wallet = wallet_state.clone();
    let reconcile_chain = chain;
    let reconcile_enabled = std::env::var("RECONCILE_ABANDONED")
        .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(true);
    let reconcile_min_age_secs: i64 = std::env::var("RECONCILE_ABANDONED_MIN_AGE_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3600);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            interval.tick().await;
            match check_wallet
                .list_outputs(
                    ListOutputsArgs {
                        basket: "default".to_string(),
                        tags: None,
                        tag_query_mode: None,
                        include: None,
                        include_custom_instructions: None,
                        include_tags: None,
                        include_labels: None,
                        limit: None,
                        offset: None,
                        seek_permission: None,
                    },
                    "bsv-wallet-daemon",
                )
                .await
            {
                Ok(result) => {
                    let count = result.outputs.len();
                    if count < min_utxos {
                        tracing::warn!(
                            utxo_count = count,
                            min_utxos = min_utxos,
                            port = port,
                            "Low UTXO count! Run `bsv-wallet split --count {}` to create more.",
                            min_utxos
                        );
                    }
                }
                Err(e) => {
                    tracing::debug!("UTXO check failed: {}", e);
                }
            }
            if reconcile_enabled {
                match crate::commands::cleanup_abandoned::reconcile(
                    check_wallet.storage(),
                    check_wallet.services(),
                    reconcile_chain,
                    reconcile_min_age_secs,
                    true,
                )
                .await
                {
                    Ok(r) if r.applied => {
                        tracing::warn!(
                            failed = r.failed,
                            absent = r.abandoned.len(),
                            absent_past_threshold = r.absent_past_threshold.len(),
                            conflicted = r.conflicted.len(),
                            reqs_retired = r.reqs_retired,
                            stale_reqs_retired = r.stale_reqs_retired.len(),
                            restored_count = r.restored_count,
                            restored_sats = r.restored_sats,
                            phantom_count = r.phantom_count,
                            phantom_sats = r.phantom_sats,
                            port = port,
                            "auto-reconciled abandoned tx(s): marked {} failed, retired {} proof request(s), restored {} input(s) ({} sats), invalidated {} phantom output(s) ({} sats)",
                            r.failed, r.reqs_retired, r.restored_count, r.restored_sats, r.phantom_count, r.phantom_sats
                        );
                    }
                    Ok(r) => {
                        if !r.absent_on_clock.is_empty() || !r.stale_reqs_known.is_empty() {
                            tracing::info!(
                                on_clock = ?r.absent_on_clock,
                                stale_reqs_known = ?r.stale_reqs_known,
                                port = port,
                                "abandoned-tx reconcile: absence clock running, or a failed transaction the chain index knows"
                            );
                        }
                    }
                    Err(e) => {
                        tracing::debug!("abandoned-tx reconcile skipped: {}", e);
                    }
                }
                // Poisoned chains: whatever a verdict (SSE, webhook, the
                // sweep above) failed, its unproven descendants go with it.
                match crate::broadcast_reconcile::run_sweep(
                    check_wallet.storage(),
                    check_wallet.services(),
                    true,
                )
                .await
                {
                    Ok(sweep) => {
                        if sweep.locked.restored > 0 || sweep.locked.spent > 0 {
                            tracing::warn!(
                                restored = sweep.locked.restored,
                                restored_sats = sweep.locked.restored_sats,
                                spent = sweep.locked.spent,
                                unknown = sweep.locked.unknown,
                                port = port,
                                "locked inputs re-checked"
                            );
                        }
                        let reports = sweep.poison;
                        for r in reports
                            .iter()
                            .filter(|r| r.outcome == bsv_wallet_toolbox::PoisonOutcome::Retired)
                        {
                            tracing::warn!(
                                root = %r.root,
                                txs = r.retirable_txids().len(),
                                restored = r.restored,
                                invalidated = r.invalidated,
                                internalized = r.internalized.len(),
                                port = port,
                                "auto-retired a poisoned chain"
                            );
                        }
                    }
                    Err(e) => tracing::debug!("poisoned-chain sweep skipped: {}", e),
                }
            }
        }
    });

    // Proof-delivery ladder rung (c): drain a bsv-wallet-relay queue.
    if let Ok(relay_url) = std::env::var("RELAY_URL") {
        if !relay_url.is_empty() {
            if let Some(relay_token) = config.callback_token.clone() {
                let relay_wallet = wallet_state.clone();
                let poll_secs: u64 = std::env::var("RELAY_POLL_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(10);
                let relay_base = relay_url.trim_end_matches('/').to_string();
                eprintln!("[{port}] Relay polling enabled: {relay_base} (every {poll_secs}s)");
                tokio::spawn(async move {
                    let client = reqwest::Client::new();
                    let mut refusals = RelayRefusals::new(port);
                    let mut last_id: i64 = 0;
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(poll_secs));
                    loop {
                        interval.tick().await;
                        let url = format!(
                            "{}/pull?token={}&after={}&ack={}",
                            relay_base, relay_token, last_id, last_id
                        );
                        let pulled = client.get(&url).send().await;
                        let Some(items) = refusals.items(pulled, &relay_token).await else {
                            continue;
                        };
                        for item in items {
                            let id = item.get("id").and_then(|v| v.as_i64()).unwrap_or(last_id);
                            if let Some(payload) = item.get("payload") {
                                match crate::arc_ingest::ingest_arc_payload(
                                    relay_wallet.storage(),
                                    payload,
                                )
                                .await
                                {
                                    // A refused proof (no tracker,
                                    // bad root) or a refused word
                                    // is not a success line.
                                    Ok(
                                        action @ (crate::arc_ingest::IngestAction::ProofRejected(_)
                                        | crate::arc_ingest::IngestAction::Refused(_)),
                                    ) => tracing::warn!(
                                        ?action,
                                        "relay: payload ingested, proof or word refused"
                                    ),
                                    Ok(action) => {
                                        tracing::info!(?action, "relay: payload ingested")
                                    }
                                    Err(e) => tracing::warn!(
                                        error = %e,
                                        "relay: payload ingest failed"
                                    ),
                                }
                            }
                            last_id = last_id.max(id);
                        }
                    }
                });
            } else {
                tracing::warn!(
                    "RELAY_URL set but no callback token available — relay polling disabled"
                );
            }
        }
    }

    let server = tokio::spawn(server::run_listing(wallet_state, port, config, origins));
    Ok(TenantHandle {
        port,
        monitor,
        server,
    })
}

/// How long a refusal that lasts is not said again.
const RELAY_REFUSAL_SAID_EVERY: Duration = Duration::from_secs(3_600);

/// What the operator has been told of the relay's refusals: while the relay
/// answers this wallet's pulls with anything but a success, its callbacks do
/// not arrive, and that is said at warn when it begins and then once an hour
/// until a pull succeeds. A relay that gives no answer refuses nothing: it
/// is logged at debug, and neither begins a refusal nor ends one.
struct RelayRefusals {
    port: u16,
    /// When the refusal that lasts was last said; `None` while none does.
    said: Option<Instant>,
}

impl RelayRefusals {
    fn new(port: u16) -> Self {
        Self { port, said: None }
    }

    /// The items a pull made with `token` brought; `None` when it brought
    /// none to read, logged. No line holds the token: a failure's text is
    /// written without its URL, and of a refusal the status and the code.
    async fn items(
        &mut self,
        pulled: reqwest::Result<reqwest::Response>,
        token: &str,
    ) -> Option<Vec<serde_json::Value>> {
        let answer = pulled
            .map_err(|e| tracing::debug!(error = %e.without_url(), "relay: pull failed"))
            .ok()?;
        let status = answer.status();
        if status.is_success() {
            self.said = None;
            return answer
                .json()
                .await
                .map_err(|e| tracing::debug!(error = %e.without_url(), "relay: pull parse failed"))
                .ok();
        }
        if self.due(Instant::now()) {
            let refusal = answer.json().await.unwrap_or_default();
            tracing::warn!(
                marker = "relay_pull_refused",
                port = self.port,
                status = status.as_u16(),
                code = refusal_code(&refusal, token),
                "relay: this wallet's pulls are refused (RELAY_URL); no callback arrives by the \
                 relay until one is answered"
            );
        }
        None
    }

    /// Whether a refusal at `now` is one to say: the first since a pull
    /// succeeded, and then one an hour after the last that was said.
    fn due(&mut self, now: Instant) -> bool {
        let due = self
            .said
            .is_none_or(|said| now.duration_since(said) >= RELAY_REFUSAL_SAID_EVERY);
        if due {
            self.said = Some(now);
        }
        due
    }
}

/// The `code` of a refusal's body as the log shows it: capital letters and
/// `_`, 32 at most, and not a word that holds the wallet's token; `?`
/// otherwise.
fn refusal_code<'a>(refusal: &'a serde_json::Value, token: &str) -> &'a str {
    refusal["code"]
        .as_str()
        .filter(|code| (1..=32).contains(&code.len()) && !code.contains(token))
        .filter(|code| code.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
        .unwrap_or("?")
}

/// Identity for a root key hex — used by callers for boot logging.
pub fn identity_of(root_key_hex: &str) -> Result<String> {
    let key = PrivateKey::from_hex(root_key_hex).context("bad ROOT_KEY hex")?;
    Ok(key.public_key().to_hex())
}

#[cfg(test)]
mod tests {
    use super::{refusal_code, RelayRefusals};
    use crate::test_support::LogFile;
    use bsv_wallet_cli::relay::{make_relay_router, open_relay_db, RelayLimits, RelayState};
    use serde_json::{json, Value};
    use std::time::{Duration, Instant};

    /// A relay under `limits` over a fresh file: its router, its database
    /// and the file's folder.
    async fn a_relay(
        require_register: bool,
        limits: RelayLimits,
    ) -> (axum::Router, sqlx::SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("relay.db");
        let pool = open_relay_db(db.to_str().unwrap()).await.unwrap();
        let state = RelayState::new(pool.clone(), None, require_register, limits);
        (make_relay_router(state), pool, dir)
    }

    /// A relay that refuses this wallet's pulls is said at warn when it
    /// begins, with the status and the code and never the token, and not at
    /// each poll; a pull that is answered ends it, and the next refusal is
    /// said again. One that cannot be reached is not a refusal.
    #[tokio::test]
    async fn a_relay_that_refuses_the_pulls_is_said_at_warn_with_its_code() {
        let client = reqwest::Client::new();
        let known = "a-token-the-relay-holds";
        for (max_tokens, require_register, token, status, code) in [
            (
                0,
                false,
                "a-token-with-no-place",
                "503",
                "REGISTRATION_FULL",
            ),
            (9, false, "short-token-015", "400", "WEAK_TOKEN"),
            (9, true, "a-token-not-registered", "401", "UNKNOWN_TOKEN"),
        ] {
            let (log, _capture) = LogFile::capture(tracing::Level::DEBUG);
            let limits = RelayLimits {
                max_tokens,
                ..RelayLimits::default()
            };
            let (app, pool, _dir) = a_relay(require_register, limits).await;
            sqlx::query("INSERT INTO tokens (token, created_at) VALUES (?, '')")
                .bind(known)
                .execute(&pool)
                .await
                .unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move { axum::serve(listener, app).await });

            let mut refusals = RelayRefusals::new(3322);
            for (asked, said) in [(token, 1), (token, 1), (known, 1), (token, 2), (token, 2)] {
                let pulled = client
                    .get(format!("{base}/pull?token={asked}"))
                    .send()
                    .await;
                let items = refusals.items(pulled, asked).await;
                assert_eq!(items, (asked == known).then(Vec::new));
                let lines = log.named("relay_pull_refused");
                assert_eq!(lines.len(), said, "{lines:?}");
                let words = format!(" port=3322 status={status} code=\"{code}\"");
                for line in &lines {
                    assert!(line.contains(" WARN ") && line.ends_with(&words), "{line}");
                }
            }
            server.abort();
            assert!(server.await.unwrap_err().is_cancelled());
            let pulled = client
                .get(format!("{base}/pull?token={token}"))
                .send()
                .await;
            assert_eq!(RelayRefusals::new(3322).items(pulled, token).await, None);
            assert_eq!(log.named("relay_pull_refused").len(), 2);
            let all = log.all();
            assert!(all.contains("relay: pull failed"), "{all}");
            assert!(!all.contains(token), "{all}");
        }
    }

    /// A refusal that lasts is said once an hour.
    #[test]
    fn a_refusal_that_lasts_is_said_once_an_hour() {
        let mut refusals = RelayRefusals::new(3322);
        let began = Instant::now();
        let said = [0, 10, 3_599, 3_600, 3_610, 7_199, 7_200]
            .map(|second| refusals.due(began + Duration::from_secs(second)));
        assert_eq!(said, [true, false, false, true, false, false, true]);
    }

    /// The code of a refusal is shown in its shape alone, and never when it
    /// holds the token.
    #[test]
    fn a_refusals_code_is_shown_only_in_its_shape() {
        let shown =
            |code: Value| refusal_code(&json!({ "code": code }), "TOKEN_IN_CAPITALS").to_string();
        assert_eq!(shown(json!("REGISTRATION_FULL")), "REGISTRATION_FULL");
        for hidden in [
            json!("ITS_TOKEN_IN_CAPITALS"),
            json!("lower"),
            json!("A".repeat(33)),
            json!(""),
            json!(7),
            Value::Null,
        ] {
            assert_eq!(shown(hidden.clone()), "?", "{hidden}");
        }
        assert_eq!(refusal_code(&Value::Null, "t"), "?");
    }
}
