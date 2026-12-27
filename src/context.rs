//! CLI wallet calls retain their existing originator names at the beta.2
//! pin: `Some("bsv-wallet-cli")`, or the existing command/engine-specific
//! name. A request's required header supplies the served door's `Some`.
//! No local caller changes an empty name into `None` (#329, #318, #323).

use std::sync::Arc;

use anyhow::Result;
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::{
    Chain, Services, StorageSqlx, Wallet, WalletServices, WalletStorageWriter,
};

use crate::config::Config;
use crate::services_env;
use crate::store::shared::{another_wallets, not_opened, require_wallet_of};

/// `S` is the services: the toolbox's `Services` in every command (the
/// default); a test hands a mock.
pub struct WalletContext<S: WalletServices + Send + Sync = Services> {
    pub wallet: Wallet<StorageSqlx, S>,
    pub identity_key: String,
    pub root_key: PrivateKey,
    pub chain: Chain,
    pub json_output: bool,
    /// Wallet database path (also anchors the persisted callback token).
    pub db_path: String,
    /// The configuration read at start (`crate::config`).
    pub config: Arc<Config>,
}

impl WalletContext {
    /// [`Self::load`] for a command that spends, receives or settles: the
    /// store's first open by a writer of this version is put on record before
    /// the command acts ([`crate::store::first_open`]).
    pub async fn load_to_write(config: &Arc<Config>, json: bool) -> Result<Self> {
        let ctx = Self::load(config, json).await?;
        crate::store::first_open(ctx.wallet.storage()).await?;
        Ok(ctx)
    }

    /// The wallet the configuration names: `--db`, `--testnet`, `ROOT_KEY`.
    /// Of the holds' record it writes nothing and creates no table: a command
    /// that reads opens the wallet here.
    pub async fn load(config: &Arc<Config>, json: bool) -> Result<Self> {
        let root_key_hex = config.wallet.root_key()?;
        let testnet = config.chain() == Chain::Test;
        Self::load_with(&config.wallet.db, root_key_hex, testnet, json, config).await
    }

    /// Load a context with an EXPLICIT db + root key — the multi-tenant path
    /// (`serve-fleet`): one process holds many wallets, so per-wallet secrets
    /// cannot ride process env. `load()` above stays the single-wallet door.
    pub async fn load_with(
        db: &str,
        root_key_hex: &str,
        testnet: bool,
        json: bool,
        config: &Arc<Config>,
    ) -> Result<Self> {
        let root_key = PrivateKey::from_hex(root_key_hex)?;
        let chain = if testnet { Chain::Test } else { Chain::Main };
        let identity_key = root_key.public_key().to_hex();
        let (storage, services) = open_store(config, chain, db, &identity_key).await?;
        WalletContext::on_store(root_key, storage, services, chain, json, db, config).await
    }
}

impl<S: WalletServices + Send + Sync + 'static> WalletContext<S> {
    /// The context of a wallet on `storage` (opened and made available)
    /// and `services`, on `chain`: the store refused when its settings'
    /// chain is another's ([`crate::store::require_chain`]), the `Wallet`
    /// built on `chain` (`Wallet::with_chain`), so the chain `getNetwork`
    /// answers is the word the door judges by (#639). `load_with` builds
    /// every command's context here; a test hands its mock services.
    pub async fn on_store(
        root_key: PrivateKey,
        storage: StorageSqlx,
        services: S,
        chain: Chain,
        json: bool,
        db: &str,
        config: &Arc<Config>,
    ) -> Result<Self> {
        crate::store::require_chain(&storage, db, chain)?;
        let identity_key = root_key.public_key().to_hex();
        let wallet = Wallet::with_chain(
            Some(root_key.clone()),
            storage,
            services,
            config.wallet.options(),
            chain,
        )
        .await
        .map_err(another_wallets(db))?;
        Ok(Self {
            wallet,
            identity_key,
            root_key,
            chain,
            json_output: json,
            db_path: db.to_string(),
            config: config.clone(),
        })
    }

    /// Refuse `command`, which ends in `internalizeAction`, when the wallet
    /// has no chain tracker, before it fetches, builds, signs or
    /// broadcasts anything: the toolbox's door holds every
    /// `internalizeAction` of such a wallet (#509)
    /// ([`services_env::NoChainTracker`]). The services' tracker is the one
    /// read (`get_chain_tracker` reads configuration and asks nothing):
    /// `open_store` sets the storage's tracker only from it, so with
    /// `CHAINTRACKS_URL=off` the wallet has neither, and with a header
    /// service it has both.
    pub async fn require_chain_tracker_to_receive(
        &self,
        command: &str,
    ) -> std::result::Result<(), services_env::NoChainTracker> {
        let has_tracker = self.wallet.services().get_chain_tracker().await.is_ok();
        services_env::require_chain_tracker_to_receive(command, has_tracker)
    }

    /// What a spending command does before its gate reads
    /// ([`crate::spend_gate::heal_before_spend`]).
    pub async fn heal_before_spend(&self) {
        let tick = crate::tracker_host::TickOptions::from_config(&self.config);
        let (storage, services) = (self.wallet.storage(), self.wallet.services());
        crate::spend_gate::heal_before_spend(storage, services, &tick).await;
    }

    /// The spend gate's settings, from the configuration.
    pub fn gate(&self) -> crate::spend_gate::GateOptions {
        crate::spend_gate::GateOptions::from_config(&self.config)
    }

    /// The post-broadcast verifier, from the configuration.
    pub fn verifier(&self) -> crate::broadcast_verify::BroadcastVerifier {
        crate::broadcast_verify::BroadcastVerifier::new(self.chain, &self.config)
    }

    /// What became of the payment `txid` a command just posted, the network
    /// asked by the verifier ([`bsv_wallet_cli::not_settled::after_post`]):
    /// an error where it was not sent, and where it is not settled.
    pub async fn settled(&self, txid: &str) -> Result<()> {
        use bsv_wallet_cli::not_settled::{after_post, Outcome};
        let report = self.verifier().verify_report(txid).await;
        let opts = crate::tracker_host::TickOptions::from_config(&self.config);
        let (storage, services) = (self.wallet.storage(), self.wallet.services());
        match after_post(storage, services, &opts, txid, &report).await {
            Outcome::Taken => Ok(()),
            Outcome::NotSent(told) => Err(told.into()),
            Outcome::NotSettled(told) => {
                self.hide_unsettled().await;
                Err(told.into())
            }
        }
    }

    /// Hide what a payment that is not settled made for this wallet
    /// ([`crate::spend_guard::run`]), so that `balance` is right as soon as
    /// the payment is told. A fault is logged alone: the next spend or pass
    /// hides it, and what is told of the payment must be told.
    pub async fn hide_unsettled(&self) {
        if let Err(fault) = crate::spend_guard::run(self.wallet.storage()).await {
            tracing::warn!(marker = "unsettled_outputs_not_hidden", "{fault:#}");
        }
    }
}

/// The store at `db`, migrated, and the configured services for `chain`,
/// the services' chain tracker wired into the store for merkle proof
/// validation (Layer 1). Its chain word is asked in
/// [`WalletContext::on_store`]. A store that holds another wallet than
/// `identity_key`'s is refused as soon as it is open, before it is made
/// available ([`require_wallet_of`]).
pub async fn open_store(
    config: &Config,
    chain: Chain,
    db: &str,
    identity_key: &str,
) -> Result<(StorageSqlx, Services)> {
    let storage = StorageSqlx::open_with_options(db, config.wallet.storage_options())
        .await
        .map_err(not_opened(db))?;
    require_wallet_of(&storage, db, identity_key).await?;
    storage.make_available().await?;

    // Shared services config (CHAINTRACKS_URL, ARC_URL, ARC_MODE,
    // callback token) — see services_env.rs.
    let opts = services_env::services_options(&config.services, chain, db)?;
    let services = Services::with_options(chain, opts)?;
    if let Some(ref ct) = services.chaintracks {
        storage.set_chain_tracker(ct.clone()).await;
    }
    Ok((storage, services))
}

#[cfg(test)]
mod tests;
