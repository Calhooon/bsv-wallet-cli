//! The configuration of the wallet's binaries: every setting read from the
//! process environment and the command line, read once at start, typed and
//! checked (#80).
//!
//! [`Config::load`] first puts the `.env` file's variables in the process
//! environment, all of them or none ([`load_env_file`]: a file that cannot
//! be read whole is refused), then reads the environment once, before a
//! command runs: each
//! variable `bsv-wallet` knows is parsed into its group ([`ServicesSettings`],
//! [`HostSettings`], [`ReconcileSettings`], [`VerifySettings`],
//! [`ServerSettings`], [`DaemonSettings`]), and the command line's `--db`,
//! `--testnet` and `--port` into [`WalletSettings`]. Everything after reads
//! the [`Config`] it was given: the request path never reads the
//! environment (the spend gate's settings are built from it once, at the
//! server's start). `bsv-wallet-relay` reads its own settings through
//! [`RelaySettings::load`]. This file is the crate's one reader of the
//! environment (the architecture rule A7, `tests/arch_config_env.rs`).
//!
//! Malformed settings return typed [`ConfigError`]s together in [`Refused`].
//! `config` shows every refused row. `init` needs no services and opens no
//! `.env` ([`Config::load_without_env_file`]), but also refuses a seed
//! outside the hermetic wall. Other commands refuse all
//! malformed settings before acting; unset or blank retains the default,
//! but for `AUTH_TOKEN`, whose blank is refused (#800).
//! [`ServicesSettings::header_service`] requires `CHAINTRACKS_URL` only
//! when services are built.
//!
//! A key or a token is a [`Secret`]: its `Debug` and `Display` print
//! `<set>`. [`Config::knobs`] lists every setting with its effective value
//! and its [`Source`]; `bsv-wallet config` prints that list, and `daemon`
//! and `serve` log it as one line ([`Config::log_line`]) at start.

use std::fmt;
use std::net::IpAddr;

use anyhow::Context;
use bsv_tracker::{Height, Timestamp};
use bsv_wallet_toolbox::Chain;
use serde::Serialize;

mod arc_mode;
mod env_file;
mod knobs;
pub mod originator;
#[cfg(test)]
mod origins_tests;
mod read;
pub mod received_take;
pub mod refused_coins;
#[cfg(test)]
mod seed_tests;
#[cfg(test)]
mod tests;
mod trust;
#[cfg(test)]
mod trust_tests;
mod words;

pub use arc_mode::ArcMode;
pub use env_file::{EnvFile, EnvFileRefused, Found, NotLookedAbove};
pub(crate) use knobs::url_or;
pub use knobs::{Knob, Value};
pub(crate) use read::Reader;
pub use refused_coins::{RefusedPaymentCoins, DEFAULT_REFUSED_PAYMENT_COINS};
pub use trust::Trust;
pub use words::{shown_url, ConfigError, Secret};
pub(crate) use words::{Raw, SET_OR_DEFAULT};

/// The global flags the configuration takes, as [`Config::knobs`] names
/// them.
pub const FLAG_NAMES: &[&str] = &["--db", "--testnet", "--port"];

/// `bsv-wallet`'s log filter when `RUST_LOG` is unset or does not parse.
pub const DEFAULT_LOG_FILTER: &str = "bsv_wallet=info,tower_http=info";

/// The one read of the process environment, at start: every variable, as
/// a snapshot the settings are parsed from. A value that is not valid
/// UTF-8 is refused by name when a setting reads it ([`Raw`]).
fn environment() -> Raw {
    Raw::read(std::env::vars_os())
}

/// The `.env` file's variables into the process environment, before it is
/// read: the working directory's file, else the nearest above it; none is
/// no fault. The file is read whole before any variable of it is set, and a
/// variable the environment already holds keeps its value. Answers the
/// directory above the working directory that could not be searched, when
/// the search ended there with nothing found: the caller says it at warn
/// once its log is up ([`NotLookedAbove::warn`]).
///
/// # Errors
///
/// The file exists and cannot be read whole, or the working directory cannot
/// be searched, so that whether one exists is not known: nothing is set.
pub fn load_env_file() -> Result<Option<NotLookedAbove>, EnvFileRefused> {
    match EnvFile::given(std::env::current_dir())? {
        Found::File(file) => {
            for (name, value) in file.variables() {
                if std::env::var_os(&name).is_none() {
                    std::env::set_var(name, value);
                }
            }
            // A fleet's seat that is this file is judged by this reading.
            file.keep();
            Ok(None)
        }
        Found::None => Ok(None),
        Found::NotLookedAbove(not_looked) => Ok(Some(not_looked)),
    }
}

/// Where a setting's effective value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The process environment (the variable is set, even to empty).
    Env,
    /// The command line.
    Flag,
    /// Neither: the built-in default.
    Default,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Env => "env",
            Self::Flag => "flag",
            Self::Default => "default",
        })
    }
}

/// Every setting refused at start, together: one line each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigErrors(pub Vec<ConfigError>);

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigErrors {}

/// [`Config::load`]'s refusal: every setting refused (and the `.env` file,
/// when it could not be read whole: [`Config::env_file_refused`]), and the
/// configuration read with each of them at its default, for the commands that run without
/// them (`config` prints it with the refused rows marked; `init` asks no
/// setting of it).
#[derive(Debug, Clone)]
pub struct Refused {
    /// The settings refused, in the knob list's order of reading.
    pub errors: ConfigErrors,
    /// The configuration, each refused setting at its default.
    pub config: Box<Config>,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = self.config.env_file_refused() {
            write!(f, "{file}")?;
            if !self.errors.0.is_empty() {
                f.write_str("\n")?;
            }
        }
        self.errors.fmt(f)
    }
}

impl std::error::Error for Refused {}

/// The command line's part: the global flags and which were given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flags {
    /// `--db`, the wallet's database.
    pub db: String,
    /// `--testnet`.
    pub testnet: bool,
    /// `--port`, the served port.
    pub port: u16,
    /// `-v, --verbose`: the log filter is `debug`, whatever `RUST_LOG` says.
    pub verbose: bool,
    /// The flags given on the command line (`--db`, `--testnet`, `--port`);
    /// any other was its default.
    pub given: Vec<&'static str>,
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            db: "wallet.db".to_string(),
            testnet: false,
            port: 3322,
            verbose: false,
            given: Vec::new(),
        }
    }
}

/// `1`, `true` or `yes`, any case, trimmed.
fn yes(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
}

/// Anything but `0` or `false` (any case), untrimmed.
fn not_zero_or_false(v: &str) -> bool {
    v != "0" && !v.eq_ignore_ascii_case("false")
}

/// The harness seed is refused unless the complete loopback proxy wall is set.
fn hermetic_seed(raw: &Reader) -> Option<[u8; 32]> {
    let value = raw.given("E2E_RNG_SEED")?;
    let proxy = raw.get("HTTPS_PROXY");
    let loopback = proxy
        .and_then(|p| url::Url::parse(p).ok())
        .is_some_and(|p| {
            p.scheme() == "http" && p.host_str() == Some("127.0.0.1") && p.port().is_some()
        });
    let wall = raw.get("E2E_HERMETIC") == Some("1")
        && loopback
        && [
            "https_proxy",
            "HTTP_PROXY",
            "http_proxy",
            "ALL_PROXY",
            "all_proxy",
        ]
        .iter()
        .all(|k| raw.get(k) == proxy)
        && ["NO_PROXY", "no_proxy"]
            .iter()
            .all(|k| raw.get(k) == Some("127.0.0.1,localhost"));
    raw.kept(if wall {
        hex::decode(value)
            .ok()
            .and_then(|b| b.try_into().ok())
            .map(Some)
            .ok_or(ConfigError {
                variable: "E2E_RNG_SEED",
                value: "<set>".into(),
                expected: "a 32-byte hexadecimal seed behind the hermetic wall".into(),
                remedy: SET_OR_DEFAULT,
            })
    } else {
        Err(ConfigError {
            variable: "E2E_RNG_SEED",
            value: "<set>".into(),
            expected: "a seed used only with E2E_HERMETIC=1 and its loopback proxy wall".into(),
            remedy: SET_OR_DEFAULT,
        })
    })
}

/// The wallet's own settings: the global flags and the root key.
#[derive(Debug, Clone)]
pub struct WalletSettings {
    /// `--db`, default `wallet.db`.
    pub db: String,
    /// `--testnet`: the test chain, else the main chain.
    pub chain: Chain,
    /// `--port`, default 3322.
    pub port: u16,
    /// `ROOT_KEY`, as set (its hex is parsed where a wallet opens, so `init
    /// --force` can replace a damaged one).
    pub root_key: Option<Secret>,
    /// `E2E_RNG_SEED`: deterministic draws only behind the hermetic wall.
    pub rng_seed: Option<[u8; 32]>,
    /// `RUST_LOG`, as set: the log filter (`tracing`'s directives), else
    /// [`DEFAULT_LOG_FILTER`]; one that does not parse is the default too,
    /// as `tracing_subscriber` always read it. `--verbose` overrides it
    /// ([`WalletSettings::log_filter`]).
    pub rust_log: Option<String>,
    /// `-v, --verbose`.
    pub verbose: bool,
    /// `TRUST_SETTINGS`: discovery's trusted certifiers and threshold
    /// (#331), else the chain's default certifiers (the toolbox's).
    pub trust: Option<Trust>,
    /// `RECEIVED_TAKE`: from which word a received payment is counted and
    /// spent ([`received_take`]), handed to the wallet library as it is;
    /// `None` (unset or blank) hands it nothing, and the store's value stands.
    pub received_take: Option<received_take::ReceivedTake>,
}

impl WalletSettings {
    fn read(flags: &Flags, raw: &Reader) -> Self {
        Self {
            db: flags.db.clone(),
            chain: if flags.testnet {
                Chain::Test
            } else {
                Chain::Main
            },
            port: flags.port,
            root_key: raw.get("ROOT_KEY").map(Secret::new),
            rng_seed: hermetic_seed(raw),
            rust_log: raw.get("RUST_LOG").map(str::to_string),
            verbose: flags.verbose,
            trust: raw.kept(raw.given(Trust::VARIABLE).map(Trust::read).transpose()),
            received_take: received_take::read(raw),
        }
    }

    /// The storage stream; production has no seed. The store's `chain` is
    /// the wallet's (toolbox #435, the owner's 19.11): a fresh store's
    /// settings row carries it and the live script word judges at that
    /// chain's activation heights (toolbox #440). No host script verifier:
    /// bsv-rs's interpreter judges (toolbox #450).
    pub fn storage_options(&self) -> bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions {
        bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions {
            rng_seed: self.rng_seed,
            chain: self.chain,
            script_verifier: None,
        }
    }

    /// The separate wallet stream, seeded alike by the hermetic harness,
    /// discovery's trust settings (toolbox #388, #331): `TRUST_SETTINGS`'s
    /// manager, else none, the chain's default certifiers; and
    /// `RECEIVED_TAKE` where it is set.
    pub fn options(&self) -> bsv_wallet_toolbox::WalletOptions {
        bsv_wallet_toolbox::WalletOptions {
            rng_seed: self.rng_seed,
            settings_manager: self.trust.as_ref().map(|t| t.manager.clone()),
            received_take: self.received_take,
            ..Default::default()
        }
    }

    /// The log filter in effect and where it came from: `debug` under
    /// `--verbose`, else `RUST_LOG` when it parses as `tracing`'s
    /// directives, else [`DEFAULT_LOG_FILTER`]. `main` builds its filter
    /// from this, and the knob list's `RUST_LOG` row shows it.
    #[must_use]
    pub fn log_filter(&self) -> (String, Source) {
        if self.verbose {
            return ("debug".to_string(), Source::Flag);
        }
        match self.rust_log.as_deref() {
            Some(directives) if tracing_subscriber::EnvFilter::try_new(directives).is_ok() => {
                (directives.to_string(), Source::Env)
            }
            _ => (DEFAULT_LOG_FILTER.to_string(), Source::Default),
        }
    }

    /// The root key's hex, or the refusal every wallet command gives
    /// without one.
    ///
    /// # Errors
    ///
    /// `ROOT_KEY` is not set.
    pub fn root_key(&self) -> anyhow::Result<&str> {
        self.root_key
            .as_ref()
            .map(Secret::expose)
            .ok_or(std::env::VarError::NotPresent)
            .context("ROOT_KEY not set. Run `bsv-wallet init` first.")
    }
}

/// `CHAINTRACKS_URL` when it is set: the header service, or none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderService {
    /// `off` (any case): no header service, so every proof is refused and
    /// nothing is marked proven; the wallet's own spends of its proven coins
    /// still reach allocation (judged at the latest era), an incoming or
    /// caller-supplied BEEF with proofs is refused for want of headers, and
    /// discovery answers no overlay certificate (toolbox 0.14.0-beta.5, #372).
    Off,
    /// The header service's URL, trimmed.
    Url(String),
}

/// The services: the header service, the broadcasters and the explorers
/// (see `services_env`, which builds the toolbox's options from them).
#[derive(Debug, Clone)]
pub struct ServicesSettings {
    /// `CHAINTRACKS_URL`: a URL, or `off` (any case); unset or blank is
    /// `None`, refused where services are built.
    pub chaintracks_url: Option<HeaderService>,
    /// `BREAK_GLASS_EXPLORER_HEADERS`: `1`, `true` or `yes` (any case,
    /// trimmed); else off.
    pub break_glass_explorer_headers: bool,
    /// `ARC_URL`: the broadcaster (the Arcade endpoint in Arcade mode).
    pub arc_url: Option<String>,
    /// `ARC_MODE` (or `ARCADE`): Arcade unless `classic` (#300).
    pub arc_mode: ArcMode,
    /// `CALLBACK_TOKEN`, trimmed, when not blank (the token the webhook
    /// checks and Arcade is given; blank is none, so the persisted or a
    /// generated token stands in Arcade mode). One no relay would register
    /// is said at start ([`Config::warn_of_callback_token`]).
    pub callback_token: Option<Secret>,
    /// `PUBLIC_CALLBACK_URL`: the webhook Arcade posts to.
    pub public_callback_url: Option<String>,
    /// `TAAL_API_KEY`, when not empty (Bearer); deprecated, classic only (#300).
    pub taal_api_key: Option<Secret>,
    /// `MAIN_TAAL_API_KEY`, when not empty (raw); deprecated, classic only.
    pub main_taal_api_key: Option<Secret>,
    /// The explorers' keys and bases ([`crate::services_env::ExplorerSettings`]),
    /// `GorillaPool`'s among them: `ARC_GORILLAPOOL_URL`, read here once,
    /// is its base (`explorers.bases.gorillapool`), the one the knob shows
    /// and the broadcast verifier asks; never a broadcaster (#300).
    pub explorers: crate::services_env::ExplorerSettings,
}

impl ServicesSettings {
    fn read(raw: &Reader, chain: Chain) -> Self {
        let chaintracks_url = match raw.given("CHAINTRACKS_URL") {
            Some(v) if v.eq_ignore_ascii_case("off") => Some(HeaderService::Off),
            _ => raw.url("CHAINTRACKS_URL").map(HeaderService::Url),
        };
        // Unset is the chain's default, set and blank leaves it out.
        let gorillapool = raw.present_base("ARC_GORILLAPOOL_URL");
        Self {
            chaintracks_url,
            break_glass_explorer_headers: raw.switch("BREAK_GLASS_EXPLORER_HEADERS", false, yes),
            arc_url: raw.url("ARC_URL"),
            arc_mode: ArcMode::read(raw),
            callback_token: raw.key("CALLBACK_TOKEN"),
            public_callback_url: raw.url("PUBLIC_CALLBACK_URL"),
            taal_api_key: raw.secret("TAAL_API_KEY"),
            main_taal_api_key: raw.secret("MAIN_TAAL_API_KEY"),
            explorers: crate::services_env::ExplorerSettings::read(
                raw,
                chain,
                gorillapool.as_deref(),
            ),
        }
    }

    /// Arcade V2 mode, the default ([`ArcMode`]).
    #[must_use]
    pub fn arcade(&self) -> bool {
        self.arc_mode == ArcMode::Arcade
    }

    /// The header service: `Some(url)`, or `None` for `off`.
    ///
    /// # Errors
    ///
    /// `CHAINTRACKS_URL` is unset or blank: there is no default.
    pub fn header_service(&self) -> anyhow::Result<Option<String>> {
        crate::services_env::chaintracks_url_for(self.chaintracks_url.as_ref())
    }
}

/// The host's parameters of the spend gate and the tracker (the stack's
/// wallet charter, section 6: named once).
#[derive(Debug, Clone)]
pub struct HostSettings {
    /// `SPEND_DEPTH`, default 1; below 1 reads as 1 (R3 (b)). The wallet
    /// library does not read it yet: the depth at which a competitor's proof
    /// ends a payment is one block on this line (bsv-wallet-toolbox-rs #1083).
    pub spend_depth: Height,
    /// `SPEND_OWN_CHANGE`: `0`, `false`, `no` or `off` (any case) turn it
    /// off; anything else, or unset, leaves it on (R1 (b)).
    pub spend_own_change: bool,
    /// `TRACKER_AGE_SECS`, default 600, at least 1.
    pub tracker_age_secs: Timestamp,
    /// `TRACKER_MAX_ASKS`, default 20.
    pub tracker_max_asks: usize,
    /// `REFUSED_PAYMENT_COINS`: `hold` (the default,
    /// [`DEFAULT_REFUSED_PAYMENT_COINS`]) or `release`; any other value is
    /// refused at start by name ([`RefusedPaymentCoins`]).
    pub refused_payment_coins: RefusedPaymentCoins,
}

impl HostSettings {
    fn read(raw: &Reader) -> Self {
        use crate::tracker_host::{DEFAULT_AGE_SECS, DEFAULT_MAX_ASKS, DEFAULT_SPEND_DEPTH};
        let off = |v: &str| {
            !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            )
        };
        Self {
            spend_depth: raw
                .number("SPEND_DEPTH", "a block depth (a whole number)")
                .unwrap_or(DEFAULT_SPEND_DEPTH)
                .max(DEFAULT_SPEND_DEPTH),
            spend_own_change: raw.switch(
                "SPEND_OWN_CHANGE",
                crate::spend_gate::DEFAULT_SPEND_OWN_CHANGE,
                off,
            ),
            tracker_age_secs: raw
                .number("TRACKER_AGE_SECS", "a number of seconds")
                .unwrap_or(DEFAULT_AGE_SECS)
                .max(1),
            tracker_max_asks: raw
                .number("TRACKER_MAX_ASKS", "a whole number")
                .unwrap_or(DEFAULT_MAX_ASKS),
            refused_payment_coins: RefusedPaymentCoins::read(raw),
        }
    }
}

/// The served reconcile loop's settings.
#[derive(Debug, Clone)]
pub struct ReconcileSettings {
    /// `BROADCAST_RECONCILE`: `0` or `false` (any case) turn the served
    /// loop off; on otherwise. The loop ends no payment and frees no coin
    /// ([`crate::monitor_host`]).
    pub enabled: bool,
    /// `BROADCAST_RECONCILE_INTERVAL_SECS`, default 60, at least 5.
    pub interval_secs: u64,
    /// `BROADCAST_ABSENCE_MINUTES`, default 30: the by-hand commands' alone.
    pub absence_minutes: i64,
}

impl ReconcileSettings {
    fn read(raw: &Reader) -> Self {
        use crate::broadcast_reconcile::{DEFAULT_ABSENCE_MINUTES, DEFAULT_INTERVAL_SECS};
        Self {
            enabled: raw.switch("BROADCAST_RECONCILE", true, not_zero_or_false),
            interval_secs: raw
                .number("BROADCAST_RECONCILE_INTERVAL_SECS", "a number of seconds")
                .unwrap_or(DEFAULT_INTERVAL_SECS)
                .max(5),
            absence_minutes: raw
                .number("BROADCAST_ABSENCE_MINUTES", "a number of minutes")
                .unwrap_or(DEFAULT_ABSENCE_MINUTES),
        }
    }
}

/// The post-broadcast verifier's settings.
#[derive(Debug, Clone)]
pub struct VerifySettings {
    /// `BSV_WALLET_SKIP_BROADCAST_VERIFY`: `1`, `true`, `yes` or `on`.
    pub skip: bool,
    /// `BSV_WALLET_BROADCAST_VERIFY_ATTEMPTS`, default 14; 0 is the default.
    pub attempts: u32,
    /// `BSV_WALLET_BROADCAST_VERIFY_DELAY_MS`, default 2500.
    pub delay_ms: u64,
}

impl VerifySettings {
    fn read(raw: &Reader) -> Self {
        use crate::broadcast_verify::{DEFAULT_ATTEMPTS, DEFAULT_DELAY_MS};
        let truthy = |v: &str| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        };
        Self {
            skip: raw.switch("BSV_WALLET_SKIP_BROADCAST_VERIFY", false, truthy),
            attempts: raw
                .number("BSV_WALLET_BROADCAST_VERIFY_ATTEMPTS", "a whole number")
                .filter(|n| *n > 0)
                .unwrap_or(DEFAULT_ATTEMPTS),
            delay_ms: raw
                .number(
                    "BSV_WALLET_BROADCAST_VERIFY_DELAY_MS",
                    "a number of milliseconds",
                )
                .unwrap_or(DEFAULT_DELAY_MS),
        }
    }
}

/// The HTTP server's settings.
#[derive(Debug, Clone)]
pub struct ServerSettings {
    /// `BIND_ADDR`, default `127.0.0.1`.
    pub bind_addr: IpAddr,
    /// `AUTH_TOKEN`: the bearer the served doors ask, as set; unset is no
    /// token. One no caller could ever send is refused at start by name
    /// (#800).
    pub auth_token: Option<Secret>,
    /// `ALLOWED_ORIGINS`: the originators the served doors admit (#411), as
    /// the reference names one (`host[:port]`, lowercased, no scheme);
    /// unset or blank admits none.
    pub allowed_origins: Vec<String>,
    /// `TLS_CERT_PATH`.
    pub tls_cert_path: Option<String>,
    /// `TLS_KEY_PATH`.
    pub tls_key_path: Option<String>,
}

impl ServerSettings {
    fn read(raw: &Reader) -> Self {
        Self {
            bind_addr: raw
                .number("BIND_ADDR", "an IP address")
                .unwrap_or(IpAddr::from([127, 0, 0, 1])),
            auth_token: raw.bearer("AUTH_TOKEN"),
            allowed_origins: raw.origins("ALLOWED_ORIGINS"),
            tls_cert_path: raw.get("TLS_CERT_PATH").map(str::to_string),
            tls_key_path: raw.get("TLS_KEY_PATH").map(str::to_string),
        }
    }
}

/// The daemon's own settings (`daemon`, `serve-fleet --daemon`).
#[derive(Debug, Clone)]
pub struct DaemonSettings {
    /// `MONITOR_CHECK_PROOFS_INTERVAL_SECS`: the monitor's proof check
    /// period; unset or 0 keeps the toolbox's.
    pub check_proofs_interval_secs: Option<u64>,
    /// `MIN_UTXOS`, default 3: below it the daemon warns.
    pub min_utxos: usize,
    /// `RECONCILE_ABANDONED`: `0` or `false` (any case) turn the abandoned
    /// reconcile off; on otherwise. No effect in this version: no timer runs
    /// it ([`crate::monitor_host`]).
    pub reconcile_abandoned: bool,
    /// `RECONCILE_ABANDONED_MIN_AGE_SECS`, default 3600. No effect either.
    pub reconcile_abandoned_min_age_secs: i64,
    /// `RELAY_URL`, when not empty: a `bsv-wallet-relay` to drain.
    pub relay_url: Option<String>,
    /// `RELAY_POLL_SECS`, default 10, at least 1: 0 is refused at start
    /// (the relay loop's `tokio::time::interval` panics on a zero period).
    pub relay_poll_secs: u64,
}

impl DaemonSettings {
    fn read(raw: &Reader) -> Self {
        let seconds = "a number of seconds";
        Self {
            check_proofs_interval_secs: raw
                .number("MONITOR_CHECK_PROOFS_INTERVAL_SECS", seconds)
                .filter(|s| *s > 0),
            min_utxos: raw.number("MIN_UTXOS", "a whole number").unwrap_or(3),
            reconcile_abandoned: raw.switch("RECONCILE_ABANDONED", true, not_zero_or_false),
            reconcile_abandoned_min_age_secs: raw
                .number("RECONCILE_ABANDONED_MIN_AGE_SECS", seconds)
                .unwrap_or(3600),
            relay_url: raw.url("RELAY_URL"),
            relay_poll_secs: raw
                .number_from("RELAY_POLL_SECS", "a number of seconds, at least 1", 1)
                .unwrap_or(10),
        }
    }
}

/// The configuration of `bsv-wallet`, read once at start.
#[derive(Debug, Clone)]
pub struct Config {
    /// The flags and the root key.
    pub wallet: WalletSettings,
    /// The header service, the broadcasters and the explorers.
    pub services: ServicesSettings,
    /// The spend gate's and the tracker's parameters.
    pub host: HostSettings,
    /// The served reconcile loop.
    pub reconcile: ReconcileSettings,
    /// The post-broadcast verifier.
    pub verify: VerifySettings,
    /// The HTTP server.
    pub server: ServerSettings,
    /// The daemon.
    pub daemon: DaemonSettings,
    /// No setting: the headers this process remembers for the spend gate
    /// (#788). One a configuration read, so one a process, and its clones
    /// share it.
    pub headers: crate::tracker_host::HeaderMemory,
    given: Vec<&'static str>,
    raw: Raw,
    refused: Vec<ConfigError>,
    env_file: Result<Option<NotLookedAbove>, EnvFileRefused>,
}

impl Config {
    /// The configuration from the `.env` file, the environment and `flags`.
    ///
    /// # Errors
    ///
    /// A `.env` that exists and cannot be read whole (nothing of it is in
    /// the configuration), and every variable whose value does not have its
    /// shape, together ([`Refused`]).
    pub fn load(flags: &Flags) -> Result<Self, Refused> {
        Self {
            env_file: load_env_file(),
            ..Self::read(flags, environment())
        }
        .checked()
    }

    /// The configuration from the environment and `flags` alone, no `.env`
    /// looked for or opened: `init`'s, which writes the working directory's
    /// file and takes no setting from one.
    ///
    /// # Errors
    ///
    /// Every variable whose value does not have its shape, together
    /// ([`Refused`]).
    pub fn load_without_env_file(flags: &Flags) -> Result<Self, Refused> {
        Self::read(flags, environment()).checked()
    }

    /// The configuration from `vars` (the variables, by name and value) and
    /// `flags`: [`Config::load`] without the process environment.
    ///
    /// # Errors
    ///
    /// As [`Config::load`].
    pub fn from_vars(
        flags: &Flags,
        vars: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, Refused> {
        Self::read(flags, Raw::read(vars)).checked()
    }

    /// The configuration from the snapshot, each refused setting at its
    /// default and kept in `refused`.
    fn read(flags: &Flags, raw: Raw) -> Self {
        let r = Reader::new(&raw);
        let wallet = WalletSettings::read(flags, &r);
        let services = ServicesSettings::read(&r, wallet.chain);
        let host = HostSettings::read(&r);
        let reconcile = ReconcileSettings::read(&r);
        let verify = VerifySettings::read(&r);
        let server = ServerSettings::read(&r);
        let daemon = DaemonSettings::read(&r);
        let refused = r.into_refused();
        Self {
            wallet,
            services,
            host,
            reconcile,
            verify,
            server,
            daemon,
            headers: crate::tracker_host::HeaderMemory::default(),
            given: flags.given.clone(),
            raw,
            refused,
            env_file: Ok(None),
        }
    }

    /// The configuration, when nothing of it was refused.
    ///
    /// # Errors
    ///
    /// The `.env` file or a setting was refused: all of it ([`Refused`]).
    pub fn checked(self) -> Result<Self, Refused> {
        if self.refused.is_empty() && self.env_file.is_ok() {
            Ok(self)
        } else {
            Err(Refused {
                errors: ConfigErrors(self.refused.clone()),
                config: Box::new(self),
            })
        }
    }

    /// Say at warn, once, at start, that the configured `CALLBACK_TOKEN` is
    /// not of the shape a relay registers (`relay`'s one rule: 16 to 128
    /// printable characters), naming the variable and never its value. Said
    /// only by a wallet whose callbacks come from outside: `RELAY_URL` (the
    /// relay its daemon pulls) or `PUBLIC_CALLBACK_URL` (where a broadcaster
    /// posts them) is set. Nothing is refused for it: a relay that already
    /// holds the token keeps serving it.
    pub fn warn_of_callback_token(&self) {
        if self.daemon.relay_url.is_none() && self.services.public_callback_url.is_none() {
            return;
        }
        let token = self.services.callback_token.as_ref().map(Secret::expose);
        if let Some(Err(why)) = token.map(crate::relay::token_shape) {
            tracing::warn!(
                marker = "callback_token_shape",
                "CALLBACK_TOKEN: {why}: a relay (RELAY_URL) that does not hold it already \
                 will not register it by the wallet's first pull"
            );
        }
    }

    /// The `.env` file that could not be read whole, when there was one:
    /// nothing of it is in the configuration.
    #[must_use]
    pub fn env_file_refused(&self) -> Option<&EnvFileRefused> {
        self.env_file.as_ref().err()
    }

    /// Say at warn, once, at start, that no `.env` was looked for above the
    /// working directory, when a directory there could not be searched:
    /// this start's settings are the environment's alone.
    pub fn warn_of_env_file(&self) {
        if let Ok(Some(not_looked)) = &self.env_file {
            not_looked.warn();
        }
    }

    /// The settings refused at start (empty for a configuration
    /// [`Config::load`] answered).
    #[must_use]
    pub fn refused(&self) -> &[ConfigError] {
        &self.refused
    }

    /// The configuration with the default flags and these variables set,
    /// every other unset (a test's, or a tool's).
    ///
    /// # Errors
    ///
    /// As [`Config::load`].
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Result<Self, Refused> {
        let vars = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()));
        Self::from_vars(&Flags::default(), vars)
    }

    /// The chain the flags name.
    #[must_use]
    pub fn chain(&self) -> Chain {
        self.wallet.chain
    }

    /// A variable's value as it was read at start, or `None` when it was
    /// unset (`serve-fleet` compares a seat's `.env` against it).
    #[must_use]
    pub fn raw(&self, name: &str) -> Option<&str> {
        self.raw.get(name)
    }

    /// Where the setting `name` (a variable, or `--db`, `--testnet`,
    /// `--port`) came from.
    #[must_use]
    pub fn source(&self, name: &'static str) -> Source {
        if self.raw.refusal(name).is_some() {
            Source::Env
        } else if name == "RUST_LOG" {
            self.wallet.log_filter().1
        } else if name == "ARC_MODE" {
            arc_mode::source(&self.raw)
        } else if self.given.contains(&name) {
            Source::Flag
        } else if FLAG_NAMES.contains(&name) || self.raw.get(name).is_none() {
            Source::Default
        } else {
            Source::Env
        }
    }
}

impl Default for Config {
    /// The configuration of an empty environment and the default flags.
    fn default() -> Self {
        match Self::from_vars(&Flags::default(), []) {
            Ok(config) => config,
            Err(e) => unreachable!("an empty environment is refused: {e}"),
        }
    }
}

/// The settings of `bsv-wallet-relay`, read once at its start.
#[derive(Debug, Clone)]
pub struct RelaySettings {
    /// `RELAY_DB`, default `relay.db`.
    pub db: String,
    /// `RELAY_PORT`, default 3390.
    pub port: u16,
    /// `BIND_ADDR`, default `0.0.0.0` (the relay is the public receiver).
    pub bind_addr: IpAddr,
    /// `RELAY_ADMIN_TOKEN`, when not empty: enables `POST /register`. One
    /// under 16 characters is refused at start by name.
    pub admin_token: Option<Secret>,
    /// `RELAY_REQUIRE_REGISTER`: `1` or `true` (any case) turn
    /// auto-registration off.
    pub require_register: bool,
    /// `RUST_LOG`, as set: the log filter, else `info`.
    pub rust_log: Option<String>,
    /// What a token, a request and a connection may cost
    /// ([`crate::relay::RelayLimits`], the relay's `RELAY_MAX_*`,
    /// `RELAY_TOKEN_*`, `RELAY_ROW_*`, `RELAY_*_TIMEOUT_SECS` and
    /// `RELAY_CONN_MAX_SECS`).
    pub limits: crate::relay::RelayLimits,
}

impl RelaySettings {
    /// The relay's settings from the environment.
    ///
    /// # Errors
    ///
    /// Every variable whose value does not have its shape, together
    /// ([`ConfigErrors`]).
    pub fn load() -> Result<Self, ConfigErrors> {
        Self::read(&environment())
    }

    /// [`RelaySettings::load`] from `vars` (by name and value).
    ///
    /// # Errors
    ///
    /// As [`RelaySettings::load`].
    pub fn from_vars(
        vars: impl IntoIterator<Item = (String, String)>,
    ) -> Result<Self, ConfigErrors> {
        Self::read(&Raw::read(vars))
    }

    fn read(raw: &Raw) -> Result<Self, ConfigErrors> {
        let raw = Reader::new(raw);
        let settings = Self {
            db: raw
                .get("RELAY_DB")
                .map_or_else(|| "relay.db".to_string(), str::to_string),
            port: raw.number("RELAY_PORT", "a port").unwrap_or(3390),
            bind_addr: raw
                .number("BIND_ADDR", "an IP address")
                .unwrap_or(IpAddr::from([0, 0, 0, 0])),
            admin_token: raw.long_secret("RELAY_ADMIN_TOKEN"),
            require_register: raw.switch("RELAY_REQUIRE_REGISTER", false, |v| {
                v == "1" || v.eq_ignore_ascii_case("true")
            }),
            rust_log: raw.get("RUST_LOG").map(str::to_string),
            limits: crate::relay::RelayLimits::read(&raw),
        };
        let refused = raw.into_refused();
        if refused.is_empty() {
            Ok(settings)
        } else {
            Err(ConfigErrors(refused))
        }
    }
}
