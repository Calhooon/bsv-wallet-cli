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
//! The configuration stays GLOBAL (services config, TLS, AUTH_TOKEN,
//! BIND_ADDR, monitor knobs: the process's one `Config`): the fleet is uniform by design, and `serve_fleet` REFUSES a seat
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

use crate::config::Config;
use crate::server::{self, ServerConfig};
use crate::services_env;

/// A running tenant: the monitor (stop it on shutdown) + the server task.
pub struct TenantHandle {
    pub port: u16,
    pub monitor: Monitor<StorageSqlx, Services>,
    pub server: tokio::task::JoinHandle<Result<()>>,
}

/// Start one wallet's FULL daemon composition (monitor + reconcile task +
/// relay poller when configured + HTTP server) on `port`. Mirrors
/// `daemon::run` exactly, parameterized by (db, root key, port), under the
/// process's one configuration. `pauses`: the process's pauses of the
/// header service's feed, made once at its start and the same for every
/// tenant (a 429 or a 403 one tenant meets holds them all, #710). `fleet`:
/// one tenant of `serve-fleet`, whose feed's lines name it by its port
/// (`tenant`); `daemon`'s name none.
pub async fn start(
    db: &str,
    root_key_hex: &str,
    chain: Chain,
    port: u16,
    (config, pauses, fleet): (&Arc<Config>, &Arc<crate::chain_feed::FeedPauses>, bool),
) -> Result<TenantHandle> {
    let root_key = PrivateKey::from_hex(root_key_hex)?;

    // One store over the file (`store::open_shared`): the wallet's handle
    // and the monitor's share one writer pool and one reservation set.
    // `open_shared` refuses a store whose settings' chain is not `chain`'s,
    // and one that holds another wallet than this root key's before
    // anything is written to it or started on it.
    let (storage, storage_arc) = crate::store::open_shared(
        db,
        &root_key.public_key().to_hex(),
        bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions {
            chain,
            ..config.wallet.storage_options()
        },
    )
    .await?;
    crate::refusal_hold::log_open_at_start(&storage).await;

    let db_path = db.to_string();
    let make_services = |chain: Chain| -> anyhow::Result<Services> {
        let opts = services_env::services_options(&config.services, chain, &db_path)?;
        Ok(Services::with_options(chain, opts)?)
    };

    let arcade_rt = services_env::arcade_runtime(&config.services, chain, db)?;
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
    if let Some(secs) = config.daemon.check_proofs_interval_secs {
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

    // The header service's chain-event feed, pulled by the served pass:
    // one page read from the stored cursor before each pass's tick, more
    // only while the page says `hasMore`, none between passes
    // (`chain_feed`, #618). `off` has no header service and so no feed.
    // With the pass off (`BROADCAST_RECONCILE=0`) the feed is pulled at
    // use: the served `createAction`'s spend gate begins one page read
    // before its creators when the last began a pass's interval ago or
    // more, waits for it a short deadline at most, and the read runs to
    // its end in a task of its own beside the server (#710); none while
    // the host is idle (no timer).
    let (feed, at_use) = match config.services.header_service()? {
        Some(feed_url) => {
            let pass_runs = config.reconcile.enabled;
            let puller = crate::chain_feed::FeedPuller::open_for(
                fleet.then_some(port),
                &feed_url,
                &storage_arc,
                &crate::tracker_host::SystemClock,
                pass_runs,
            )
            .await
            .with_interval(config.reconcile.interval_secs)
            .with_pauses(pauses.clone());
            if pass_runs {
                eprintln!("[{port}] Chain-event feed: {feed_url}/events (pulled each served pass)");
                (Some(puller), None)
            } else {
                eprintln!(
                    "[{port}] Chain-event feed: {feed_url}/events (pulled at use: the served createAction, once an interval at most; BROADCAST_RECONCILE=0)"
                );
                // The pull at use holds its own handles: it runs to its
                // end outside the act that began it (#710).
                let services: Arc<dyn bsv_wallet_toolbox::WalletServices> = services_arc.clone();
                let handles = (StorageSqlx::clone(&storage_arc), services);
                let (at_use, worker) =
                    crate::chain_feed::FeedAtUse::on_system_clock(puller, handles);
                (None, Some((Arc::new(at_use), worker)))
            }
        }
        None => (None, None),
    };

    // The wallet takes its store and services by value: the store's other
    // handle (its chain tracker, set above, is every handle's) and its own
    // `Services`.
    let services2 = make_services(chain)?;
    // On the tenant's chain, the store's word (`open_shared` refused any
    // other): `getNetwork` answers the chain the door judges by (#639).
    let wallet = Wallet::with_chain(
        Some(root_key),
        storage,
        services2,
        config.wallet.options(),
        chain,
    )
    .await
    .map_err(crate::store::shared::another_wallets(db))?;
    let wallet_state = server::make_wallet_state(wallet);

    let arcade_token = arcade_rt.as_ref().map(|rt| rt.callback_token.clone());
    let server_config = ServerConfig {
        feed: crate::chain_feed::ServedFeed {
            at_use: at_use.as_ref().map(|(at_use, _)| at_use.clone()),
            pauses: Some(pauses.clone()),
        },
        ..ServerConfig::from_config(config, chain, arcade_token)?
    };

    // The served pass, as `serve` runs it (`broadcast_reconcile`): the
    // tracker's pass (the wallet's creators tracked, a proven creator
    // adopted from its stored proof, the re-asks that are due), the sweep
    // and the spend guard, every `BROADCAST_RECONCILE_INTERVAL_SECS`
    // (default 60; `BROADCAST_RECONCILE=0` turns it off). No SSE drain
    // here: the monitor holds Arcade's stream. The feed is pulled before each
    // tick, so a reorg reaches the mined words through its event and the
    // crate's own recheck; one whose event has not come is found by the pass's
    // ring of tips (#809). A `stale` word's follow-up at the broadcasters is
    // the monitor's (`monitor_runs`). The task lives as long as the process.
    let _served = crate::broadcast_reconcile::spawn_served_loop(
        wallet_state.clone(),
        config,
        None,
        feed,
        monitor_runs,
    );

    // Periodic UTXO count check + auto-reconcile abandoned txs (#18, THE
    // RELEASE RULE 2026-08-29) — per tenant, same knobs as daemon.
    let min_utxos = config.daemon.min_utxos;
    let check_wallet = wallet_state.clone();
    let reconcile_chain = chain;
    let reconcile_config = config.clone();
    let reconcile_enabled = config.daemon.reconcile_abandoned;
    let reconcile_min_age_secs = config.daemon.reconcile_abandoned_min_age_secs;
    tokio::spawn(async move {
        let stale_asks = crate::commands::cleanup_abandoned::StaleAsks::default();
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
                    Some("bsv-wallet-daemon"),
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
                    &reconcile_config,
                    crate::refusal_hold::Road::Daemon,
                    (reconcile_min_age_secs, true),
                    &stale_asks,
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
                    (
                        reconcile_config.reconcile.absence_minutes,
                        &crate::tracker_host::TickOptions::from_config(&reconcile_config),
                    ),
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
    if let Some(relay_url) = &config.daemon.relay_url {
        if let Some(relay_token) = server_config.callback_token.clone() {
            let relay_wallet = wallet_state.clone();
            let poll_secs = config.daemon.relay_poll_secs;
            let relay_base = relay_url.trim_end_matches('/').to_string();
            eprintln!(
                "[{port}] Relay polling enabled: {} (every {poll_secs}s)",
                crate::config::shown_url(&relay_base)
            );
            tokio::spawn(async move {
                let client = reqwest::Client::new();
                let mut refusals = RelayRefusals::new(port);
                let mut last_id: i64 = 0;
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(poll_secs));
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
                    let (cursor, store_busy) =
                        ingest_relay_items(relay_wallet.storage(), &items, last_id).await;
                    last_id = cursor;
                    if store_busy {
                        wait_after_relay_busy(&mut interval).await;
                    }
                }
            });
        } else {
            tracing::warn!(
                "RELAY_URL set but no callback token available — relay polling disabled"
            );
        }
    }

    let worker = at_use.map(|(_, worker)| worker);
    let server = tokio::spawn(serve_and_pull(wallet_state, port, server_config, worker));
    Ok(TenantHandle {
        port,
        monitor,
        server,
    })
}

/// The tenant's server, and beside it the task of the pulls at use its
/// `createAction` begins (#710; lane F4: a task of its own, joined when the
/// server ends, so a panic in a pull reaches neither the server nor the
/// fleet; `chain_feed::serve_beside`).
async fn serve_and_pull(
    wallet_state: server::handlers::WalletState,
    port: u16,
    config: ServerConfig,
    worker: Option<crate::chain_feed::AtUseWorker>,
) -> Result<()> {
    let serve = server::run(wallet_state, port, config);
    crate::chain_feed::serve_beside(serve, worker, port).await
}

/// How long a refusal that lasts is not said again.
const RELAY_REFUSAL_SAID_EVERY: Duration = Duration::from_hours(1);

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

/// Wait one extra poll tick after a busy store. Reset because the default
/// `MissedTickBehavior::Burst` can consume missed ticks immediately when the
/// busy wait outlasts the poll period, otherwise leaving no back-off at all.
async fn wait_after_relay_busy(interval: &mut tokio::time::Interval) {
    interval.reset();
    interval.tick().await;
}

/// Consume the relay's id-ordered batch, returning the next cursor and whether
/// a typed store busy stopped it. Later items wait behind that unacked item.
async fn ingest_relay_items(
    storage: &StorageSqlx,
    items: &[serde_json::Value],
    mut cursor: i64,
) -> (i64, bool) {
    for item in items {
        let id = item.get("id").and_then(|v| v.as_i64()).unwrap_or(cursor);
        if let Some(payload) = item.get("payload") {
            match crate::arc_ingest::ingest_arc_payload(storage, payload).await {
                Ok(action) => log_relay_action(&action),
                Err(e) if crate::store::is_store_busy(&e) => {
                    tracing::warn!(
                        id,
                        error = %e,
                        "relay: store busy; the cursor stays, the item is read again next poll"
                    );
                    return (cursor, true);
                }
                Err(e) => tracing::warn!(error = %e, "relay: payload ingest failed"),
            }
        }
        cursor = cursor.max(id);
    }
    (cursor, false)
}

/// Log a refused proof or word as a warning, keeping successful actions distinct.
fn log_relay_action(action: &crate::arc_ingest::IngestAction) {
    use crate::arc_ingest::IngestAction;

    match action {
        IngestAction::ProofRejected(_) | IngestAction::Refused(_) => {
            tracing::warn!(?action, "relay: payload ingested, proof or word refused");
        }
        _ => tracing::info!(?action, "relay: payload ingested"),
    }
}

/// Identity for a root key hex — used by callers for boot logging.
pub fn identity_of(root_key_hex: &str) -> Result<String> {
    let key = PrivateKey::from_hex(root_key_hex).context("bad ROOT_KEY hex")?;
    Ok(key.public_key().to_hex())
}

#[cfg(test)]
mod tests {
    use super::{ingest_relay_items, refusal_code, wait_after_relay_busy, RelayRefusals};
    use crate::arc_ingest::{ingest_arc_payload, IngestAction};
    use crate::test_support::{
        busy_read_wallet, response_answer, seed_arc_requests, set_read_lock,
    };
    use bsv_wallet_cli::relay::{make_relay_router, open_relay_db, RelayLimits, RelayState};
    use bsv_wallet_toolbox::storage::{entities::ProvenTxReqStatus, FindProvenTxReqsArgs};
    use bsv_wallet_toolbox::WalletStorageReader;
    use serde_json::{json, Value};
    use std::time::{Duration, Instant};

    struct RelayFixture {
        _dir: tempfile::TempDir,
        wallet: crate::server::handlers::WalletState,
        holder: sqlx::SqliteConnection,
        items: Vec<Value>,
    }

    impl RelayFixture {
        async fn new() -> Self {
            let (dir, wallet, mut holder) = busy_read_wallet().await;
            // The relay's writes busy at once too: no test here reads the
            // wait, and SQLite's 5,000 ms under the lock never succeeds (#506).
            // The writer is told through a write, so once the lock is let go.
            set_read_lock(&mut holder, false).await;
            crate::test_support::no_busy_wait_on_writer(wallet.storage()).await;
            let txids = ["31".repeat(32), "42".repeat(32)];
            seed_arc_requests(wallet.storage(), &txids).await;
            let items = [
                (40, &txids[0], "RECEIVED"),
                (41, &txids[0], "SEEN_ON_NETWORK"),
                (42, &txids[1], "RECEIVED"),
                (43, &txids[1], "SEEN_ON_NETWORK"),
            ]
            .map(|(id, txid, status)| {
                json!({"id": id, "payload": {"txid": txid, "txStatus": status}})
            })
            .to_vec();
            Self {
                _dir: dir,
                wallet,
                holder,
                items,
            }
        }

        async fn assert_statuses(&self, expected: ProvenTxReqStatus) {
            let requests = self
                .wallet
                .storage()
                .find_proven_tx_reqs(FindProvenTxReqsArgs {
                    status: Some(vec![expected]),
                    ..Default::default()
                })
                .await
                .unwrap();
            // The toolbox decodes unsent/unmined as Pending; filter the
            // stored status itself so that lossy decoding cannot pass this.
            assert_eq!(requests.len(), 2, "stored status must be {expected:?}");
        }

        async fn retry_after_release(&mut self, cursor: i64) {
            set_read_lock(&mut self.holder, false).await;
            self.assert_statuses(ProvenTxReqStatus::Unsent).await;
            assert_eq!(
                ingest_relay_items(self.wallet.storage(), &self.items, cursor).await,
                (43, false)
            );
            self.assert_statuses(ProvenTxReqStatus::Unmined).await;
        }
    }

    #[tokio::test]
    async fn relay_busy_cursor_retries_after_release_in_order() {
        let mut fixture = RelayFixture::new().await;
        set_read_lock(&mut fixture.holder, true).await;
        let (cursor, busy) = ingest_relay_items(fixture.wallet.storage(), &fixture.items, 39).await;
        assert_eq!(
            cursor, 40,
            "the busy item and later items must stay unacked"
        );
        assert!(busy);
        fixture.retry_after_release(cursor).await;
    }

    #[tokio::test]
    async fn relay_busy_at_batch_start_keeps_cursor_and_ingests_nothing() {
        let mut fixture = RelayFixture::new().await;
        fixture.items[0]["payload"]["txStatus"] = json!("SEEN_ON_NETWORK");
        set_read_lock(&mut fixture.holder, true).await;
        assert_eq!(
            ingest_relay_items(fixture.wallet.storage(), &fixture.items, 39).await,
            (39, true)
        );
        fixture.retry_after_release(39).await;
    }

    #[tokio::test]
    async fn relay_busy_backoff_waits_a_full_period_after_missed_ticks() {
        let period = Duration::from_millis(40);
        let mut interval = tokio::time::interval(period);
        interval.tick().await;
        tokio::time::sleep(period * 5 / 2).await;
        let busy_returned = Instant::now();
        wait_after_relay_busy(&mut interval).await;
        interval.tick().await; // The poll loop's tick before its next pull.
        let waited = busy_returned.elapsed();
        eprintln!("relay back-off after missed ticks: {waited:?}; poll period: {period:?}");
        assert!(waited >= period, "next pull waited only {waited:?}");
    }

    #[tokio::test]
    async fn relay_malformed_payload_advances_cursor() {
        let fixture = RelayFixture::new().await;
        let mut items = fixture.items;
        items[1]["payload"]["blockHeight"] = json!("Store busy: database is locked (code: 517)");
        assert_eq!(
            ingest_relay_items(fixture.wallet.storage(), &items, 39).await,
            (43, false)
        );
        let requests = fixture
            .wallet
            .storage()
            .find_proven_tx_reqs(FindProvenTxReqsArgs {
                status: Some(vec![ProvenTxReqStatus::Unsent]),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(requests.len(), 1, "the valid later status was ingested");
    }

    #[tokio::test]
    async fn relay_refused_proof_advances_cursor() {
        let fixture = RelayFixture::new().await;
        let mut item = fixture.items[1].clone();
        let payload = &mut item["payload"];
        payload["txStatus"] = json!("MINED");
        payload["merklePath"] = json!("deadbeef");
        payload["blockHeight"] = json!(850_000);
        payload["blockHash"] = json!("ab".repeat(32));
        assert!(matches!(
            ingest_arc_payload(fixture.wallet.storage(), payload).await,
            Ok(IngestAction::ProofRejected(_))
        ));
        assert_eq!(
            ingest_relay_items(fixture.wallet.storage(), &[item], 40).await,
            (41, false)
        );
    }

    #[tokio::test]
    async fn relay_ok_items_advance_cursor_and_store_status() {
        let fixture = RelayFixture::new().await;
        assert_eq!(
            ingest_relay_items(fixture.wallet.storage(), &fixture.items, 39).await,
            (43, false)
        );
        fixture.assert_statuses(ProvenTxReqStatus::Unmined).await;
    }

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
        let (markers, _capture) = crate::test_support::Markers::capture();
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
            let (base, server) = crate::test_support::serve_router(app).await;

            let mut refusals = RelayRefusals::new(3322);
            let before = markers.all().len();
            for (asked, said) in [(token, 1), (token, 1), (known, 1), (token, 2), (token, 2)] {
                let pulled = client
                    .get(format!("{base}/pull?token={asked}"))
                    .send()
                    .await;
                let items = refusals.items(pulled, asked).await;
                assert_eq!(items, (asked == known).then(Vec::new));
                let lines = markers.named("relay_pull_refused");
                let new: Vec<_> = lines
                    .iter()
                    .filter(|line| line.fields["code"] == code)
                    .collect();
                assert_eq!(new.len(), said, "{lines:?}");
                assert!(new
                    .iter()
                    .all(|line| line.level == Some(tracing::Level::WARN)));
                assert!(new.iter().all(|line| line.fields["status"] == status));
            }
            server.abort();
            assert!(server.await.unwrap_err().is_cancelled());
            let pulled = client
                .get(format!("{base}/pull?token={token}"))
                .send()
                .await;
            assert_eq!(RelayRefusals::new(3322).items(pulled, token).await, None);
            let all = markers.all();
            let warned = all[before..]
                .iter()
                .filter(|line| line.marker == "relay_pull_refused");
            assert_eq!(warned.count(), 2);
            assert!(!format!("{all:?}").contains(token), "{all:?}");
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

    async fn relay_response(app: &axum::Router, uri: &str, payload: Option<Value>) -> Value {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let request = Request::builder()
            .method(if payload.is_some() { "POST" } else { "GET" })
            .uri(uri)
            .header("content-type", "application/json")
            .header("x-callbacktoken", "relay-test-token")
            .body(payload.map_or_else(Body::empty, |value| Body::from(value.to_string())))
            .unwrap();
        let (status, _, body) = response_answer(app.clone().oneshot(request).await.unwrap()).await;
        assert_eq!(status, axum::http::StatusCode::OK);
        body
    }

    #[tokio::test]
    async fn relay_router_retries_busy_items_in_order_and_deletes_acked_rows() {
        let (app, _, _dir) = a_relay(false, RelayLimits::default()).await;
        let pull = "/pull?token=relay-test-token&after=0&ack=0";
        assert_eq!(relay_response(&app, pull, None).await, json!([]));
        let mut fixture = RelayFixture::new().await;
        for item in &fixture.items {
            relay_response(&app, "/arc-callback", Some(item["payload"].clone())).await;
        }
        let items = relay_response(&app, pull, None).await;
        let items = items.as_array().unwrap();
        let ids: Vec<_> = items
            .iter()
            .map(|item| item["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids.len(), 4);
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]));
        set_read_lock(&mut fixture.holder, true).await;
        let (cursor, busy) = ingest_relay_items(fixture.wallet.storage(), items, 0).await;
        assert_eq!((cursor, busy), (ids[0], true));
        let ack = format!("/pull?token=relay-test-token&after={cursor}&ack={cursor}");
        let again = relay_response(&app, &ack, None).await;
        assert_eq!(again, json!(items[1..]));
        assert_eq!(relay_response(&app, pull, None).await, again);
        set_read_lock(&mut fixture.holder, false).await;
        fixture.assert_statuses(ProvenTxReqStatus::Unsent).await;
        let (cursor, busy) =
            ingest_relay_items(fixture.wallet.storage(), again.as_array().unwrap(), cursor).await;
        assert_eq!((cursor, busy), (ids[3], false));
        fixture.assert_statuses(ProvenTxReqStatus::Unmined).await;
        let ack = format!("/pull?token=relay-test-token&after={cursor}&ack={cursor}");
        assert_eq!(relay_response(&app, &ack, None).await, json!([]));
        assert_eq!(relay_response(&app, pull, None).await, json!([]));
    }
}
