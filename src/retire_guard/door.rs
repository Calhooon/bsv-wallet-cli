//! THE ONE DOOR to the wallet library's calls that end a payment of ours or
//! give a coin of one back (#746). No other file names one of them (rule A12,
//! `tests/arch_end_sites.rs`), so no road ends a payment without this
//! question: does an EARLIER FAILED payment, one that may still be mined, spend
//! a coin that this call would put on offer? The library asks that of the
//! payments that stand, and of no failed one.
//!
//! Each call is an argument of [`through`], and runs only where the answer is
//! no. The judgment of the payment itself ([`super::abort_refused`],
//! `guarded_retire`'s) comes before the question, so that no hold is opened for
//! a payment that its own road keeps. What the library did is looked at once more
//! after it ([`on_offer`]).

use std::future::Future;

use anyhow::Result;
use bsv_sdk::wallet::{AbortActionArgs, AbortActionResult, WalletInterface};
use bsv_wallet_toolbox::{
    AuthId, LockedInputReport, PoisonOutcome, PoisonReport, RetireOutcome, StorageSqlx, Wallet,
    WalletServices, WalletStorageWriter,
};

use super::{abort_refused, coins_kept_by, hold_the_keeper, post_record, AbortRefusal, MayBeMined};
use crate::store::{beside_failed, refusal_hold};

pub mod on_offer;

/// The payment that keeps a coin from a road, and why: an earlier failed one
/// that spends it too, or one built on that.
pub type Beside = (String, MayBeMined);

/// Run `call`, which gives back coins of the rows `ends`, where no earlier failed
/// payment keeps one of those.
async fn through<T>(
    storage: &StorageSqlx,
    ends: &[i64],
    call: impl Future<Output = T>,
) -> Result<std::result::Result<T, Beside>> {
    match beside(storage, ends).await? {
        Some(kept) => Ok(Err(kept)),
        None => Ok(Ok(call.await)),
    }
}

/// The earlier failed payment that keeps a coin which the rows `ends` lock.
///
/// What waits for a hold is held first: a coin that an open hold lists is offered
/// to nobody, whatever its column reads, so it keeps nothing from its end.
async fn beside(storage: &StorageSqlx, ends: &[i64]) -> Result<Option<Beside>> {
    for row in ends {
        for one in beside_failed::unlisted(storage.pool(), *row).await? {
            let Some((keeper, why)) = kept_by(storage, &one.failed).await? else {
                continue;
            };
            let now = chrono::Utc::now().timestamp();
            hold_the_keeper(storage, &keeper, now).await?;
            if !beside_failed::list(storage, &one).await? {
                tracing::warn!(
                    txid = %one.failed,
                    kept = %keeper,
                    "nothing is ended: the earlier failed payment {} spends the coin {}.{} too, \
                     and {}",
                    one.failed,
                    one.source_txid,
                    one.vout,
                    why.why()
                );
                return Ok(Some((keeper, why)));
            }
        }
    }
    Ok(None)
}

/// Before the hold of the failed payment `held` ends on a word that is no proof of
/// its own, a competitor's among them, which says nothing of an earlier payment: each
/// coin that this hold alone keeps, its column reading on, and that an
/// earlier failed payment spends too, is locked under that one. It is offered to
/// nobody at any moment, and it is that payment's to give back from then on
/// ([`super::locked_coins_kept_by`]); the hold ends as it would.
///
/// # Errors
///
/// A failed read or write.
pub async fn before_its_hold_ends(storage: &StorageSqlx, held: &str) -> Result<()> {
    for one in beside_failed::unlisted_under(storage.pool(), held).await? {
        if kept_by(storage, &one.failed).await?.is_some() {
            beside_failed::lock_under(storage, &one).await?;
        }
    }
    Ok(())
}

/// Whether [`beside`] would keep a coin of `ends` or open a hold for one, read
/// alone.
async fn would_keep(storage: &StorageSqlx, ends: &[i64]) -> Result<bool> {
    for row in ends {
        for one in beside_failed::unlisted(storage.pool(), *row).await? {
            if kept_by(storage, &one.failed).await?.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// What keeps the coins of the failed payment `txid`: its own open hold too,
/// which lists none of a coin that it was opened before.
async fn kept_by(storage: &StorageSqlx, txid: &str) -> Result<Option<Beside>> {
    if let Some(kept) = Box::pin(coins_kept_by(storage, txid)).await? {
        return Ok(Some(kept));
    }
    let held = refusal_hold::is_held(storage.pool(), txid).await?;
    Ok(held.then(|| (txid.to_string(), MayBeMined::Held)))
}

/// `txid` and what is built on it, whose takes the library's call erases from its
/// broadcast memory, written down first ([`crate::store::takes`]): the rows of them
/// all.
async fn takes_saved(storage: &StorageSqlx, txid: &str) -> Result<Vec<i64>> {
    let mut rows = beside_failed::rows_of(storage.pool(), txid).await?;
    let above = storage.poisoned_descendants(txid).await?;
    rows.extend(above.iter().map(|tx| tx.transaction_id));
    let mut txids: Vec<String> = above.into_iter().map(|tx| tx.txid).collect();
    txids.push(txid.to_string());
    crate::store::takes::save(storage, &txids).await?;
    Ok(rows)
}

/// The judgment of an abort of `reference`: [`abort_refused`], and the rows that
/// the abort may end, for [`through`].
async fn abort_judged(
    storage: &StorageSqlx,
    reference: &str,
) -> Result<std::result::Result<Vec<i64>, AbortRefusal>> {
    if let Some(refused) = abort_refused(storage, reference).await? {
        return Ok(Err(refused));
    }
    let (rows, txid) = beside_failed::rows_named(storage.pool(), reference).await?;
    if let Some(txid) = txid {
        // The library refuses it by its own record, in words of its own. Where that
        // record moves meanwhile, its coin is an earlier payment's all the same;
        // no hold is opened for one that is not ended.
        let record = post_record(storage, &txid).await?;
        if record.is_some_and(|record| record.may_have_left()) {
            return Ok(match would_keep(storage, &rows).await? {
                true => Err(AbortRefusal::MayBeHeld(txid)),
                false => Ok(Vec::new()),
            });
        }
        takes_saved(storage, &txid).await?;
    }
    Ok(Ok(rows))
}

/// `abortAction` of the wallet itself, behind the guard. The library's own
/// refusal is typed, for the served door's answer.
///
/// # Errors
///
/// A failed read, or a hold that could not be written.
pub async fn abort_by_wallet<V: WalletServices + Send + Sync + 'static>(
    wallet: &Wallet<StorageSqlx, V>,
    args: AbortActionArgs,
    originator: &str,
) -> Result<std::result::Result<bsv_sdk::Result<AbortActionResult>, AbortRefusal>> {
    let storage = wallet.storage();
    let ends = match abort_judged(storage, &args.reference).await? {
        Ok(ends) => ends,
        Err(refused) => return Ok(Err(refused)),
    };
    let done = through(storage, &ends, wallet.abort_action(args, Some(originator))).await?;
    on_offer::after_a_road(storage).await;
    Ok(done.map_err(AbortRefusal::beside))
}

/// The same on the store itself, for a pass that has no wallet at hand.
///
/// # Errors
///
/// A failed read or write, or the library's own refusal.
pub async fn abort_on_store(
    storage: &StorageSqlx,
    auth: &AuthId,
    reference: String,
) -> Result<std::result::Result<(), AbortRefusal>> {
    let ends = match abort_judged(storage, &reference).await? {
        Ok(ends) => ends,
        Err(refused) => return Ok(Err(refused)),
    };
    let args = AbortActionArgs { reference };
    let done = through(storage, &ends, storage.abort_action(auth, args)).await?;
    on_offer::after_a_road(storage).await;
    Ok(match done {
        Ok(done) => {
            done?;
            Ok(())
        }
        Err(kept) => Err(AbortRefusal::beside(kept)),
    })
}

/// The retire of the one payment `txid`, found absent, its road's judgment written
/// on it where that went. It releases no coin: every input, and every one of what is
/// built on it, stays locked until its re-check, which asks the same question
/// ([`super::locked_coins_kept_by`]).
///
/// # Errors
///
/// A failed read or write, or a fault of the services.
pub async fn retire_absent(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    txid: &str,
) -> Result<Option<RetireOutcome>> {
    takes_saved(storage, txid).await?;
    let call = storage.retire_undeliverable_txid(services, txid, "invalid");
    let done = match through(storage, &[], call).await? {
        Ok(done) => done?,
        Err(_) => None,
    };
    if matches!(done, Some(RetireOutcome::Retired { .. })) {
        let word = refusal_hold::tx_status(storage.pool(), txid).await?;
        if word.as_deref() == Some("failed") {
            // Its silence, if any, was judged: this road runs under `release`
            // alone, or where nobody may hold it.
            if let Err(e) = refusal_hold::mark_judged(storage, &[txid]).await {
                tracing::warn!(txid = %txid, error = %e, "retired, and not marked so on its post record: what it is built on is kept for it");
            }
        }
    }
    on_offer::after_a_road(storage).await;
    Ok(done)
}

/// What the retire from `origin` would take in: the climb, the root it finds and
/// what is built on that. It writes nothing.
///
/// # Errors
///
/// A failed read, or a fault of the services.
pub async fn set_from(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    origin: &str,
    absence_minutes: i64,
) -> Result<PoisonReport> {
    let dry =
        storage.retire_poisoned_chain_from(services, origin, "invalid", false, absence_minutes);
    Ok(dry.await?)
}

/// The same from `root`, with no climb.
///
/// # Errors
///
/// A failed read, or a fault of the services.
pub async fn set_of(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    root: &str,
) -> Result<PoisonReport> {
    let dry = storage.retire_poisoned_chain(services, root, "invalid", false);
    Ok(dry.await?)
}

/// The retire of `root` and of what is built on it, the request of `root` left
/// reading `word`: the coins of the whole set are asked about first. `judged` is the
/// payment whose silence the road judged, marked so before anything asks again.
///
/// # Errors
///
/// A failed read or write, or a fault of the services.
pub async fn retire_set(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    root: &str,
    word: &str,
    judged: Option<&str>,
) -> Result<std::result::Result<PoisonReport, Beside>> {
    let ends = takes_saved(storage, root).await?;
    let call = storage.retire_poisoned_chain(services, root, word, true);
    let done = match through(storage, &ends, call).await? {
        Ok(done) => done?,
        Err(kept) => return Ok(Err(kept)),
    };
    if let Some(judged) = judged.filter(|_| done.outcome == PoisonOutcome::Retired) {
        refusal_hold::mark_judged(storage, &[judged]).await?;
    }
    on_offer::after_a_road(storage).await;
    Ok(Ok(done))
}

/// The library's re-check of the coins that failed payments keep locked: the
/// caller has put off each that this question keeps
/// ([`super::locked_coins_kept_by`]), for the library picks its coins itself.
///
/// # Errors
///
/// A failed read or write, or a fault of the services.
pub async fn recheck_coins(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    limit: usize,
    execute: bool,
) -> Result<LockedInputReport> {
    let call = storage.recheck_locked_inputs(services, limit, execute);
    let done = match through(storage, &[], call).await? {
        Ok(done) => done?,
        Err((keeper, _)) => anyhow::bail!("{keeper} keeps a coin of a call that names none"),
    };
    if execute {
        on_offer::after_a_road(storage).await;
    }
    Ok(done)
}
