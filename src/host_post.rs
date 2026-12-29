//! The one place this wallet hands a transaction to the broadcasters itself
//! (#746, the rule `tests/arch_host_posts.rs` holds the tree to).
//!
//! The wallet library decides what ends a payment, and when a coin of it is
//! free, from its own record of who was given the bytes. So a post this
//! wallet makes by the chain services is written there, in three steps: the
//! start ahead of the bytes (`host_post`, which refuses a post that carries a
//! payment of the wallet's that has ended), the post, and what the
//! broadcasters answered (`HostPost::report`). A post cut off after its start
//! has no report, and the library holds the payment.
//!
//! A `gift-claim`'s claim is no row of the store when it is first posted, so
//! its own start marks nothing. What the post carries whole and the store
//! holds (the unproven deposit of a gift this wallet made to itself) is
//! marked all the same, and a broadcaster's take of the claim is kept in the
//! broadcast memory the store's services carry, where the library reads it
//! once the claim is recorded.

use std::fmt;

use bsv_wallet_toolbox::services::PostBeefResult;
use bsv_wallet_toolbox::{Error, StorageSqlx, WalletServices, WalletStorageProvider};

/// A post that was made and answered.
#[derive(Debug)]
pub struct Posted {
    /// What each broadcaster answered.
    pub words: Vec<PostBeefResult>,
    /// The library could not write the answer: it holds the payment until a
    /// later post of it reports.
    pub unrecorded: Option<Error>,
}

/// Why there is no answer.
#[derive(Debug)]
pub enum NotPosted {
    /// A payment of the wallet's that the post carries has ended: nothing was
    /// sent.
    Ended {
        /// That payment.
        txid: String,
    },
    /// The start was not written: nothing was sent.
    NotStarted(Error),
    /// The post erred: the bytes may have left.
    NoAnswer(Error),
}

impl fmt::Display for NotPosted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended { txid } => write!(f, "nothing posted: {txid} has ended"),
            Self::NotStarted(e) => write!(f, "nothing posted: its start was not written: {e}"),
            Self::NoAnswer(e) => write!(f, "could not post: {e}"),
        }
    }
}

/// Post `txid`, carried in `beef`, to the broadcasters of `services`, on the
/// record of `storage`.
///
/// # Errors
///
/// [`NotPosted`]: nothing was sent, or the post itself erred.
pub async fn post<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    beef: &[u8],
    txid: &str,
) -> Result<Posted, NotPosted> {
    let txids = [txid.to_string()];
    let started = storage.host_post(beef, &txids).await.map_err(|e| match e {
        Error::FailedAncestor { txid } => NotPosted::Ended { txid },
        e => NotPosted::NotStarted(e),
    })?;
    let words = services
        .post_beef(beef, &txids)
        .await
        .map_err(NotPosted::NoAnswer)?;
    let unrecorded = started.report(&words).await.err();
    if let Some(error) = &unrecorded {
        tracing::warn!(marker = "host_post_unrecorded", txid, %error, "posted, and the answer was not recorded: the payment is held");
    }
    Ok(Posted { words, unrecorded })
}
