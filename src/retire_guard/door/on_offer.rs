//! NO COIN IS ON OFFER WHILE A PAYMENT THAT MAY STILL BE MINED SPENDS IT (#746): a
//! fact of the store, whatever each road asked for itself. It is asked in two places:
//!
//! - BY THE SPEND GATE, after it has read the coins and before it offers one
//!   ([`take_off`]): the caller holds the one `SpendingLock` there, and the wallet
//!   library allocates from the coins that the gate names and no other, in one
//!   write that reads each again. So whatever another pass, or another process,
//!   which holds no such lock, turned on until then is seen, and whatever it turns
//!   on after that is not among the coins named.
//! - AFTER EVERY ROAD that can turn a coin on ([`after_a_road`]), so that what the
//!   store shows is so too.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;

use super::super::{hold_the_keeper, never_mined};
use super::{kept_by, Beside};
use crate::store::beside_failed::{self, Shared};
use crate::store::on_offer;

/// THE FACT, read alone: each coin on offer that a payment spends by its bytes which
/// may still be mined, itself or by what is built on it, and what keeps it. None,
/// wherever the fact holds.
///
/// # Errors
///
/// A failed read.
pub async fn wrongly(storage: &StorageSqlx) -> Result<Vec<(Shared, Beside)>> {
    let mut found = Vec::new();
    let mut asked: Option<(String, Option<Beside>)> = None;
    // By payment: each is asked once.
    for coin in on_offer::contested(storage.pool()).await? {
        let kept = match asked {
            Some((txid, kept)) if txid == coin.failed => kept,
            _ if never_mined(storage, &coin.failed).await? => None,
            _ => kept_by(storage, &coin.failed).await?,
        };
        asked = Some((coin.failed.clone(), kept.clone()));
        found.extend(kept.map(|kept| (coin, kept)));
    }
    Ok(found)
}

/// Take each coin of [`wrongly`] off offer: listed by the open hold of the payment
/// that spends it, or locked under that payment, whose end gives it back as it does
/// any other. What keeps it is held where nothing else would end it.
///
/// # Errors
///
/// A failed read or write: nothing is to be offered then.
pub async fn take_off(storage: &StorageSqlx) -> Result<Vec<(Shared, Beside)>> {
    on_offer::forget_the_given_back(storage).await?;
    let found = wrongly(storage).await?;
    let now = chrono::Utc::now().timestamp();
    for (coin, (keeper, why)) in &found {
        hold_the_keeper(storage, keeper, now).await?;
        if !beside_failed::list(storage, coin).await? {
            beside_failed::lock_under(storage, coin).await?;
        }
        tracing::warn!(
            marker = "coin_taken_off_offer",
            txid = %coin.failed,
            kept = %keeper,
            "the coin {}.{} was on offer while the payment {} spends it: {}",
            coin.source_txid,
            coin.vout,
            coin.failed,
            why.why()
        );
    }
    Ok(found)
}

/// [`take_off`] once a road is done. Never that road's error: what it ended is ended,
/// and the spend gate asks again before it offers a coin.
pub async fn after_a_road(storage: &StorageSqlx) {
    if let Err(e) = Box::pin(take_off(storage)).await {
        tracing::error!(
            marker = "coins_on_offer_not_read",
            error = %e,
            "whether a coin is on offer that a payment still spends could not be read; the \
             next spend asks again before it offers one"
        );
    }
}
