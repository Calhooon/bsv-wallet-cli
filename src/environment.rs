//! The process environment as a program starts with it: the `.env` file's
//! variables put in it, all of them or none, and each variable the program
//! reads held to be text before anything reads it.

use crate::env_file::{EnvFile, EnvFileRefused, Found, NotLookedAbove};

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

/// Every variable `bsv-wallet` reads.
pub const WALLET_VARIABLES: &[&str] = &[
    "ROOT_KEY",
    "RUST_LOG",
    "AUTH_TOKEN",
    "ALLOWED_ORIGINS",
    "BIND_ADDR",
    "TLS_CERT_PATH",
    "TLS_KEY_PATH",
    "CALLBACK_TOKEN",
    "PUBLIC_CALLBACK_URL",
    "RELAY_URL",
    "RELAY_POLL_SECS",
    "CHAINTRACKS_URL",
    "BREAK_GLASS_EXPLORER_HEADERS",
    "ARC_MODE",
    "ARCADE",
    "ARC_URL",
    "TAAL_API_KEY",
    "MAIN_TAAL_API_KEY",
    "WOC_API_KEY",
    "BITAILS_API_KEY",
    "BANANABLOCKS_BASE",
    "SPEND_DEPTH",
    "SPEND_OWN_CHANGE",
    "TRACKER_AGE_SECS",
    "TRACKER_MAX_ASKS",
    "BROADCAST_RECONCILE",
    "BROADCAST_RECONCILE_INTERVAL_SECS",
    "BROADCAST_ABSENCE_MINUTES",
    "BSV_WALLET_SKIP_BROADCAST_VERIFY",
    "BSV_WALLET_BROADCAST_VERIFY_ATTEMPTS",
    "BSV_WALLET_BROADCAST_VERIFY_DELAY_MS",
    "MONITOR_CHECK_PROOFS_INTERVAL_SECS",
    "MIN_UTXOS",
    "RECONCILE_ABANDONED",
    "RECONCILE_ABANDONED_MIN_AGE_SECS",
];

/// Every variable `bsv-wallet-relay` reads.
pub const RELAY_VARIABLES: &[&str] = &[
    "RUST_LOG",
    "RELAY_DB",
    "RELAY_PORT",
    "BIND_ADDR",
    "RELAY_ADMIN_TOKEN",
    "RELAY_REQUIRE_REGISTER",
    "RELAY_MAX_TOKENS",
    "RELAY_TOKEN_MAX_ROWS",
    "RELAY_TOKEN_MAX_BYTES",
    "RELAY_ROW_MAX_AGE_SECS",
    "RELAY_MAX_CONNECTIONS",
    "RELAY_MAX_IN_FLIGHT",
    "RELAY_HEAD_TIMEOUT_SECS",
    "RELAY_REQUEST_TIMEOUT_SECS",
    "RELAY_CONN_MAX_SECS",
];

/// Refuse a value that is not valid UTF-8, by its variable's name and never
/// by its bytes: each reader below reads such a value as unset.
///
/// # Errors
///
/// Every variable of `names` set to such a value, one line each.
pub fn require_text(names: &[&str]) -> anyhow::Result<()> {
    let no_text = |name: &&&str| std::env::var_os(name).is_some_and(|v| v.to_str().is_none());
    let refused: Vec<String> = names
        .iter()
        .filter(no_text)
        .map(|name| {
            format!(
                "{name} is \"<set>\", which is not valid UTF-8 text: set it so, or unset it for \
                 the default"
            )
        })
        .collect();
    anyhow::ensure!(refused.is_empty(), refused.join("\n"));
    Ok(())
}
