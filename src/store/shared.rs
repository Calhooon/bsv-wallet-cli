//! A store holds one wallet: what a person reads where the wallet library
//! refuses a shared store (`bsv_wallet_toolbox::Error::SharedStore`).
//!
//! The library answers that one error at two moments, and each has its own
//! plain words here: at the open of a file that holds several wallets
//! ([`not_opened`]: `serve`, `daemon`, each tenant of `serve-fleet`, and
//! every command that opens a store), and where a wallet is built on a
//! store that holds another's ([`another_wallets`]: the root key given is
//! not the store's). This wallet counts nothing itself: the refusal is the
//! library's, read by its type, and its own words follow as the cause.
//!
//! Two more places meet it. A command that names a root key asks the store
//! whose wallet it holds as soon as it is open and before anything is
//! written to it ([`require_wallet_of`]): `init`, `daemon`, each tenant of
//! `serve-fleet --daemon`, `tick` and every command that opens a context.
//! And where another program adds a wallet to a store this one has open,
//! the library ends the store at its next write; a read of this crate's own
//! after that meets the refusal typed, or as the raw error of the ended
//! readers, which the library's own conversion reads ([`refusal_in`]).

use bsv_wallet_toolbox::{Error, StorageSqlx};

/// What was found at the open, that this version will not open it, and what
/// to do.
#[must_use]
pub fn several(db: &str) -> String {
    format!(
        "the wallet database at {db} holds more than one wallet, and this version opens only \
         a database that holds one: it was not opened and nothing in it was changed. Keep \
         running the version that made it until each of its wallets has a database of its \
         own, then open each of those with this version"
    )
}

/// What was found where the wallet is built on its store, and what to do.
#[must_use]
pub fn another(db: &str) -> String {
    format!(
        "the wallet database at {db} holds another wallet than the one the root key given \
         for it names, and a database holds one wallet: nothing was written. Check that the \
         root key (ROOT_KEY) and the database (--db) are the same wallet's"
    )
}

/// For the error of an open of the store at `db`: the library's refusal
/// of a store of several wallets in [`several`]'s words, the library's own
/// as its cause; any other error as it is.
pub fn not_opened(db: &str) -> impl FnOnce(Error) -> anyhow::Error + '_ {
    move |e| worded(e, || several(db))
}

/// For the error of a wallet built on the store at `db`: the library's
/// refusal of another identity in [`another`]'s words, the library's own as
/// its cause; any other error as it is.
pub fn another_wallets(db: &str) -> impl FnOnce(Error) -> anyhow::Error + '_ {
    move |e| worded(e, || another(db))
}

/// Asks the store at `db`, just opened and with nothing yet written to it
/// by this command, whether the wallet it holds is `identity_key`'s: a
/// store with no wallet yet answers none and the command goes on; one that
/// holds another's is refused in [`another`]'s words. One read (the
/// library's `find_user`), no write.
///
/// # Errors
///
/// The library's refusal, worded; or the store's fault.
pub async fn require_wallet_of(
    storage: &StorageSqlx,
    db: &str,
    identity_key: &str,
) -> anyhow::Result<()> {
    storage
        .find_user(identity_key)
        .await
        .map(drop)
        .map_err(another_wallets(db))
}

/// [`require_wallet_of`] for a command that needs no root key and builds no
/// wallet (`ui`, `repair-chain`): asked when the configuration holds one
/// (`root_key`, its hex), ahead of the store being made available, so
/// neither runs the library's passes on, nor later writes to, a store that
/// holds another wallet than the configured key's. With no key configured
/// (or a blank one) nothing is asked.
///
/// # Errors
///
/// A configured key that does not read as one; [`require_wallet_of`]'s.
pub async fn require_wallet_of_configured(
    storage: &StorageSqlx,
    db: &str,
    root_key: Option<&str>,
) -> anyhow::Result<()> {
    let Some(hex) = root_key.filter(|key| !key.trim().is_empty()) else {
        return Ok(());
    };
    let key = bsv_sdk::primitives::PrivateKey::from_hex(hex)
        .map_err(|e| anyhow::anyhow!("ROOT_KEY is set and is not a root key: {e}"))?;
    require_wallet_of(storage, db, &key.public_key().to_hex()).await
}

/// Opens the store at `db`, asks [`require_wallet_of`] and closes it again,
/// with nothing made available and nothing started: `serve-fleet` judges
/// every tenant this way before it opens any tenant's store to serve, so
/// one tenant's wrong key (or store of several wallets) leaves every
/// other tenant's store as it was. A tenant whose file is not there yet is
/// not opened: it holds no wallet to judge, and the open would make the
/// file before a later tenant is refused.
///
/// # Errors
///
/// The open's refusal ([`not_opened`]) or [`require_wallet_of`]'s.
pub async fn judge(
    db: &str,
    identity_key: &str,
    options: bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions,
) -> anyhow::Result<()> {
    if !std::path::Path::new(db).is_file() {
        return Ok(());
    }
    let store = StorageSqlx::open_with_options(db, options)
        .await
        .map_err(not_opened(db))?;
    let judged = require_wallet_of(&store, db, identity_key).await;
    // Nothing of this store is in flight: its one read has returned.
    store.close().await;
    judged
}

/// The library's refusal of a shared store that `e` carries: typed, or the
/// raw `sqlx` error of a store the library has ended. The library ends the
/// readers of a store another program added a wallet to by naming a file
/// system that does not exist, the refusal as its name, and reads that
/// error back as the refusal where it converts a `sqlx` error
/// (`From<sqlx::Error>`, its `one_wallet` module). That conversion is the
/// only one it offers and it takes the error by value, where a chain lends
/// it: the library is handed the error's own words in a `sqlx` error made
/// for it, and the reading of them is the library's. Nothing here tests a
/// text.
#[must_use]
pub fn refusal_in(e: &anyhow::Error) -> Option<Error> {
    e.chain().find_map(|cause| {
        if let Some(Error::SharedStore { store }) = cause.downcast_ref::<Error>() {
            return Some(Error::SharedStore {
                store: store.clone(),
            });
        }
        let raw = cause.downcast_ref::<sqlx::Error>()?;
        let read = Error::from(sqlx::Error::Protocol(raw.to_string()));
        matches!(read, Error::SharedStore { .. }).then_some(read)
    })
}

fn worded(e: Error, words: impl FnOnce() -> String) -> anyhow::Error {
    let shared = matches!(e, Error::SharedStore { .. });
    let e = anyhow::Error::new(e);
    if shared {
        e.context(words())
    } else {
        e
    }
}
