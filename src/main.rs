mod arc_ingest;
mod atomic_beef;
mod brc29;
mod broadcast_reconcile;
mod cli;
mod commands;
mod context;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tracker_words_witnesses;

use anyhow::Result;
// The verifier, the explorers' ladder and the server are the library's, one
// copy each (#400): a module the binary declared again was compiled into
// both crates, and cargo-mutants, which walks each crate's modules from its
// root, listed every mutant of the file twice.
use bsv_wallet_cli::{broadcast_verify, explorers, server};
// The configuration, read once at start: the crate's one reader of the
// environment.
use bsv_wallet_cli::config;
// The services' options too: built from the configuration's settings.
use bsv_wallet_cli::services_env;
// The chain-event feed is the library's: the daemon holds it, the server
// reads its status.
use bsv_wallet_cli::chain_feed;
// The tracker host is the library's, one copy: its spend guard and its
// reads are public API the binary does not call itself.
use bsv_wallet_cli::tracker_host;
// The retire guard is the library's too: every retire path asks it.
use bsv_wallet_cli::retire_guard;
// The replacement act uses the same host implementation as its harness.
use bsv_wallet_cli::respend;
// How deep a competitor stands: every retire and every re-check asks it.
use bsv_wallet_cli::competitor_depth;
// The spend guard too: every spend of the binary runs it first.
use bsv_wallet_cli::spend_guard;
// The hold record of a refused payment's coins: the served pass closes it.
use bsv_wallet_cli::refusal_hold;
// The spend gate: the guard on the toolbox's coin selection (0.10.0).
use bsv_wallet_cli::backstop_log::{BackstopFilter, BackstopLayer};
use bsv_wallet_cli::spend_gate;
// The store's two doors and the typed busy.
use bsv_wallet_cli::store;
use clap::{CommandFactory, FromArgMatches};
use cli::{Cli, Commands};
use std::sync::Arc;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

#[tokio::main]
async fn main() -> Result<std::process::ExitCode> {
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    match Box::pin(command(&cli, &matches)).await {
        Ok(()) => Ok(std::process::ExitCode::SUCCESS),
        Err(fault) => bsv_wallet_cli::not_settled::exit_code(fault, cli.json)
            .map(std::process::ExitCode::from),
    }
}

/// The command `cli` names, run.
async fn command(cli: &Cli, matches: &clap::ArgMatches) -> Result<()> {
    let flags = flags(cli, matches);
    // `init` writes the working directory's `.env` and takes no setting: it
    // opens none, its own or one above.
    let config = match &cli.command {
        Commands::Init { .. } => config::Config::load_without_env_file(&flags),
        _ => config::Config::load(&flags),
    };
    let config = match config {
        Ok(config) => config,
        // A setting, or the `.env` file, refused at start: `config` prints the table with the
        // refused rows marked and exits 1, `init` asks no setting and runs
        // without them, and every other command refuses naming them all.
        Err(refused) => match &cli.command {
            Commands::Config => return commands::config::run(&refused.config, cli.json),
            Commands::Init { .. }
                if !refused
                    .errors
                    .0
                    .iter()
                    .any(|e| e.variable == "E2E_RNG_SEED") =>
            {
                *refused.config
            }
            _ => return Err(refused.into()),
        },
    };
    let config = Arc::new(config);

    // Init tracing: the filter in effect as the configuration reads it
    // (`--verbose`, else `RUST_LOG` when it parses, else the default), the
    // one `bsv-wallet config` shows.
    let filter = EnvFilter::new(config.wallet.log_filter().0);
    // Logs go to stderr so stdout stays clean machine-parseable output
    // (notably `--json`): tooling/agents can read stdout without log pollution.
    // Beside the filtered log, one layer reads the toolbox's two lines
    // behind a proof its monitor's backstop stored and says which provider
    // served the merkle path, at info (`backstop_log`).
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_filter(filter),
        )
        .with(BackstopLayer::logging().with_filter(BackstopFilter))
        .init();
    config.warn_of_env_file();
    config.warn_of_callback_token();

    // The wallet the configuration names, for the commands that open one: to
    // read it, or to spend, receive or settle (a dry run reads).
    let open = || context::WalletContext::load(&config, cli.json);
    let open_to_write = || context::WalletContext::load_to_write(&config, cli.json);
    let open_for = |execute: bool| async move {
        if execute {
            open_to_write().await
        } else {
            open().await
        }
    };
    match &cli.command {
        Commands::Init { key, force } => {
            commands::init::run(&cli.db, key.as_deref(), *force, &config).await?;
        }
        Commands::Identity => {
            let ctx = open().await?;
            commands::identity::run(&ctx).await?;
        }
        Commands::Certificates { .. } => {
            commands::certificates::run(&open().await?).await?;
        }
        Commands::Balance => {
            let ctx = open().await?;
            commands::balance::run(&ctx).await?;
        }
        Commands::Address => {
            let ctx = open().await?;
            commands::address::run(&ctx).await?;
        }
        Commands::Send {
            address,
            satoshis,
            allow_pending,
            coins,
            from,
        } => {
            let allow_pending = word(allow_pending, coins)?;
            let ctx = open_to_write().await?;
            commands::send::run(&ctx, address, *satoshis, allow_pending, &named_coins(from)?)
                .await?;
        }
        // Refused before the store is opened.
        Commands::Respend { txid, .. } => anyhow::bail!(respend::refusal(txid)),
        Commands::GiftSend {
            recipient,
            satoshis,
            unlock,
            fee_utxo,
            allow_pending,
            coins,
        } => {
            let allow_pending = word(allow_pending, coins)?;
            let ctx = open_to_write().await?;
            commands::gift_send::run(&ctx, recipient, *satoshis, unlock, *fee_utxo, allow_pending)
                .await?;
        }
        Commands::GiftInspect { txid } => {
            let ctx = open().await?;
            commands::gift_inspect::run(&ctx, txid).await?;
        }
        Commands::GiftClaim { txid, force } => {
            let ctx = open_to_write().await?;
            commands::gift_claim::run(&ctx, txid, *force).await?;
        }
        Commands::Drain {
            address,
            allow_pending,
            coins,
        } => {
            let allow_pending = word(allow_pending, coins)?;
            let ctx = open_to_write().await?;
            commands::drain::run(&ctx, address, allow_pending).await?;
        }
        Commands::Fund { beef_hex, vout } => {
            let ctx = open_to_write().await?;
            commands::fund::run(&ctx, beef_hex, *vout).await?;
        }
        Commands::Receive { txid, vout } => {
            let ctx = open_to_write().await?;
            commands::receive::run(&ctx, txid, *vout).await?;
        }
        Commands::Outputs { basket, tag } => {
            let ctx = open().await?;
            commands::outputs::run(&ctx, basket.as_deref(), tag.as_deref()).await?;
        }
        Commands::Actions {
            label,
            prepared,
            held,
        } => {
            let only = match (prepared, held) {
                (true, _) => commands::actions::Only::Prepared,
                (_, true) => commands::actions::Only::Held,
                _ => commands::actions::Only::All,
            };
            let ctx = open().await?;
            commands::actions::run(&ctx, label.as_deref(), only).await?;
        }
        Commands::AbortAction { action } => {
            commands::prepared::abort(&open_to_write().await?, action).await?;
        }
        Commands::Origins { all } => {
            commands::origins::list(&open().await?, *all).await?;
        }
        Commands::OriginGrant {
            target,
            power,
            amount,
            expires,
            once,
        } => {
            let asked = commands::origins::Grant::read(
                target,
                power.named(),
                *amount,
                expires.as_deref(),
                *once,
            )?;
            commands::origins::grant(&open().await?, &asked).await?;
        }
        Commands::OriginDeny { pending } => {
            let id = commands::origins::pending_id(pending)?;
            commands::origins::deny(&open().await?, id).await?;
        }
        Commands::OriginRevoke { originator, power } => {
            let reach = commands::origins::reach(power.named())?;
            commands::origins::revoke(&open().await?, originator, &reach).await?;
        }
        Commands::Sync { reconcile_spent } => {
            let ctx = open_to_write().await?;
            commands::sync::run(&ctx, *reconcile_spent).await?;
        }
        Commands::Tick => {
            commands::tick::run(&config, cli.json).await?;
        }
        Commands::TrackerTick => {
            let ctx = open_to_write().await?;
            commands::tracker_tick::run(&ctx).await?;
        }
        Commands::Daemon { allow_no_token } => {
            server::refuse_open_bind_for(&config.server, *allow_no_token)?;
            commands::daemon::run(&config).await?;
        }
        Commands::Serve { allow_no_token } => {
            server::refuse_open_bind_for(&config.server, *allow_no_token)?;
            let ctx = open_to_write().await?;
            commands::serve::run(ctx, cli.port).await?;
        }
        Commands::ServeFleet {
            wallet,
            daemon,
            allow_no_token,
        } => {
            server::refuse_open_bind_for(&config.server, *allow_no_token)?;
            commands::serve_fleet::run(wallet, *daemon, &config).await?;
        }
        Commands::Split {
            count,
            allow_pending,
            coins,
            from,
        } => {
            let allow_pending = word(allow_pending, coins)?;
            let ctx = open_to_write().await?;
            commands::split::run(&ctx, *count, allow_pending, &named_coins(from)?).await?;
        }
        Commands::Services => {
            commands::services::run(&config, cli.json).await?;
        }
        Commands::Config => {
            commands::config::run(&config, cli.json)?;
        }
        Commands::Ui { ui_port } => {
            let allowed =
                server::AllowedOrigins::new(config.server.allowed_origins.iter().cloned())?;
            let root_key = config.wallet.root_key.as_ref().map(|key| key.expose());
            commands::ui::run(&cli.db, config.chain(), root_key, *ui_port, allowed).await?;
        }
        Commands::Compact => {
            let ctx = open().await?;
            commands::compact::run(&ctx).await?;
        }
        Commands::Backup { to } => {
            commands::backup::run(&cli.db, to.clone()).await?;
        }
        Commands::ExportBeefs { to } => {
            let ctx = open().await?;
            commands::export_beefs::run(&ctx, to.clone()).await?;
        }
        Commands::CleanupAbandoned { execute } => {
            let ctx = open_for(*execute).await?;
            commands::cleanup_abandoned::run(&ctx, *execute).await?;
        }
        Commands::ReconcileBroadcasts {
            execute,
            max_probes,
        } => {
            let ctx = open_for(*execute).await?;
            commands::reconcile_broadcasts::run(&ctx, *execute, *max_probes).await?;
        }
        Commands::ReleaseHeld { txid, all, execute } => {
            let target = match (txid, all) {
                (Some(txid), false) => commands::release_held::Target::One(txid.clone()),
                _ => commands::release_held::Target::All,
            };
            commands::release_held::run(&open_for(*execute).await?, &target, *execute).await?;
        }
        Commands::ReconcileOutputs {
            execute,
            max_chain_checks,
        } => {
            let ctx = open_for(*execute).await?;
            commands::reconcile_outputs::run(&ctx, *execute, *max_chain_checks).await?;
        }
        Commands::RepairChain { execute, unchecked } => {
            commands::repair_chain::run(&config, *execute, *unchecked, cli.json).await?;
        }
        Commands::Reproof {
            since_height,
            all,
            execute,
        } => {
            let ctx = open_for(*execute).await?;
            commands::reproof::run(&ctx, *since_height, *all, *execute).await?;
        }
    }

    Ok(())
}

/// The global flags as the configuration takes them, with the ones given on
/// the command line (the rest are clap's defaults).
fn flags(cli: &Cli, matches: &clap::ArgMatches) -> config::Flags {
    let given = [("db", "--db"), ("testnet", "--testnet"), ("port", "--port")]
        .into_iter()
        .filter(|(id, _)| {
            matches!(
                given_in(matches, id),
                Some(clap::parser::ValueSource::CommandLine)
            )
        })
        .map(|(_, flag)| flag)
        .collect();
    config::Flags {
        db: cli.db.clone(),
        testnet: cli.testnet,
        port: cli.port,
        verbose: cli.verbose,
        given,
    }
}

/// Where a global argument's value came from, read at the deepest
/// subcommand (a global given after the subcommand is recorded there).
fn given_in(matches: &clap::ArgMatches, id: &str) -> Option<clap::parser::ValueSource> {
    let mut m = matches;
    while let Some((_, sub)) = m.subcommand() {
        m = sub;
    }
    m.value_source(id)
}

/// The `--allow-pending` flag, with its `--coin`s, as the gate's word for
/// this one action (R1 (d); the scope, #63). Read before the wallet is
/// opened: a coin that does not parse is the caller's error, not the
/// wallet's.
fn word(allow_pending: &Option<String>, coins: &[String]) -> Result<spend_gate::AllowPending> {
    spend_gate::AllowPending::from_cli(allow_pending.as_deref(), coins)
        .map_err(|e| anyhow::anyhow!("Invalid argument: {e}"))
}

fn named_coins(from: &[String]) -> Result<Vec<(String, u32)>> {
    from.iter()
        .map(|coin| spend_gate::parse_outpoint(coin).map_err(|e| anyhow::anyhow!("--from: {e}")))
        .collect()
}
