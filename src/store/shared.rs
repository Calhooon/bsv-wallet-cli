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

use bsv_wallet_toolbox::Error;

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

fn worded(e: Error, words: impl FnOnce() -> String) -> anyhow::Error {
    let shared = matches!(e, Error::SharedStore { .. });
    let e = anyhow::Error::new(e);
    if shared {
        e.context(words())
    } else {
        e
    }
}
