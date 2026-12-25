//! A competitor's proof frees coins only at this wallet's spend depth.
//!
//! A payment of ours is beaten when another transaction spends one of its
//! inputs and is mined. One block is not the end of it: that block can still
//! be replaced, and our payment can still be mined in the next. So whatever
//! frees a coin because a competitor won (the hold's close step,
//! `cleanup-abandoned`, the sweep's retire and its re-check of locked inputs,
//! the spend gate's offer of a coin the wallet library opened again) first
//! asks here whether the competitor's own proof, checked
//! against the headers of the moment, is `SPEND_DEPTH` deep. A tip or a
//! header that could not be read is not a yes.

use std::collections::HashMap;

use anyhow::Result;
use bsv_sdk::transaction::MerklePath;
use bsv_tracker::Headers;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use crate::store::competitors::{self, Contested, Family};
use crate::tracker_host::{
    open_split_floor, read_creators, HeaderSnapshot, TickOptions, DEFAULT_SPEND_DEPTH,
};

/// Which of `competitors` (a txid, its merkle path) stand mined at the
/// spend depth, by one read of the headers.
async fn deep<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    competitors: &[(String, Option<Vec<u8>>)],
) -> Result<HashMap<String, bool>> {
    if competitors.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(read_creators(storage, services, opts, competitors)
        .await?
        .into_iter()
        .map(|(txid, r)| {
            let at_depth = r.word == "mined" && r.fault.is_none() && r.offered();
            (txid, at_depth)
        })
        .collect())
}

/// Whether a recorded competitor of the payment `txid` stands at the spend
/// depth. A payment with none on record answers `false`.
///
/// # Errors
///
/// A failed read of the store.
pub async fn beaten_at_depth<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    txid: &str,
) -> Result<bool> {
    let Some(contested) = competitors::of(storage.pool(), txid).await? else {
        return Ok(false);
    };
    let readings = deep(storage, services, opts, &contested.competitors).await?;
    Ok(readings.values().any(|at_depth| *at_depth))
}

/// Whether `spender`, which a chain index named and the wallet library bound
/// by its bytes and proved, stands at the spend depth: its merkle path asked
/// of the services again, its root checked against our header at its height,
/// and that block deep enough under the tip, below no open split. The
/// spender is a stranger, whose bytes this store does not hold, so it has no
/// tracker reading.
///
/// # Errors
///
/// A failed read of the store.
pub async fn spender_at_depth<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    spender: &str,
) -> Result<bool> {
    let hex = match services.get_merkle_path(spender, false).await {
        Ok(found) => found.merkle_path,
        Err(e) => {
            tracing::warn!(spender, error = %e, "a competitor's proof could not be read: it frees nothing");
            None
        }
    };
    let Some(path) = hex.and_then(|hex| MerklePath::from_hex(&hex).ok()) else {
        return Ok(false);
    };
    let Some(root) = spender
        .parse()
        .ok()
        .and_then(|txid| path.compute_root(Some(txid)).ok())
    else {
        return Ok(false);
    };
    let height = path.block_height;
    if open_split_floor(storage)
        .await?
        .is_some_and(|floor| floor <= height)
    {
        return Ok(false);
    }
    let headers = HeaderSnapshot::take(services, [height]).await;
    let stands = matches!(
        headers.header_at(height),
        Ok(Some(header)) if header.merkle_root.eq_ignore_ascii_case(&root.to_string())
    );
    let depth = headers.tip().map_or(0, |(tip, _)| {
        (u64::from(tip) + 1).saturating_sub(u64::from(height))
    });
    Ok(stands && depth >= u64::from(opts.spend_depth.max(DEFAULT_SPEND_DEPTH)))
}

/// The payments beaten by a competitor that is not at the spend depth, with
/// everything built on them. Until it is, that competitor's block can be
/// replaced and all of them mined, so none of their coins is offered, opened
/// or freed, and none of them is retired.
#[derive(Debug, Clone, Default)]
pub struct Shallow {
    /// Each outpoint such a payment or a descendant of it spends, with the
    /// beaten payment's txid.
    pub coins: HashMap<(String, i64), String>,
    /// Each such payment and descendant, with the beaten payment's txid.
    pub members: HashMap<String, String>,
}

impl Shallow {
    /// The beaten payment that `origin` or one of `members` is, or is built
    /// on, if any.
    #[must_use]
    pub fn beaten_among(&self, origin: &str, members: &[String]) -> Option<String> {
        std::iter::once(origin)
            .chain(members.iter().map(String::as_str))
            .find_map(|txid| self.members.get(txid))
            .cloned()
    }
}

/// Every [`Shallow`] payment of the store, its competitor judged now by its
/// own checked proof against our tip and header, below no open split. A
/// competitor whose proof is gone from the store is not at any depth. The
/// headers are read only where something is left to free.
///
/// # Errors
///
/// A failed read of the store.
pub async fn shallow<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
) -> Result<Shallow> {
    let pool = storage.pool();
    let mut open: Vec<(Contested, Family)> = Vec::new();
    let mut asked: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    for payment in competitors::beaten(pool).await? {
        if payment.competitors.is_empty() && !payment.proof_gone {
            continue;
        }
        let mut family = competitors::family(pool, &payment.txid).await?;
        family.coins.extend(payment.inputs.iter().cloned());
        if !competitors::unsettled(pool, &family).await? {
            continue;
        }
        for (txid, path) in &payment.competitors {
            if !asked.iter().any(|(t, _)| t == txid) {
                asked.push((txid.clone(), path.clone()));
            }
        }
        open.push((payment, family));
    }
    let readings = deep(storage, services, opts, &asked).await?;
    let mut found = Shallow::default();
    for (payment, family) in open {
        let beaten = payment
            .competitors
            .iter()
            .any(|(t, _)| readings.get(t) == Some(&true));
        if beaten {
            continue;
        }
        for at in family.coins {
            found.coins.insert(at, payment.txid.clone());
        }
        for txid in family.members {
            found.members.insert(txid, payment.txid.clone());
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracker_host::tests as host;
    use bsv_wallet_toolbox::services::mock::MockWalletServices;

    /// A stranger's proven spend at 900, under `SPEND_DEPTH` 2: short of the
    /// depth with the tip at 900, at it with the tip at 901, and never on a
    /// header that does not carry its root. The store holds none of the
    /// stranger's bytes. The toolbox's mock; nothing reaches the network.
    #[tokio::test]
    async fn a_strangers_proof_is_read_at_the_spend_depth_alone() {
        let (storage, _) = host::wallet_storage().await;
        let stranger = "98".repeat(32);
        let two = TickOptions {
            spend_depth: 2,
            ..host::opts()
        };
        for (tip, theirs, deep) in [(900, true, false), (901, true, true), (901, false, false)] {
            let services = MockWalletServices::builder()
                .get_merkle_path_response(host::proof_answer(Some(host::path_of(&stranger, 900))))
                .build();
            let root = if theirs {
                stranger.clone()
            } else {
                "0d".repeat(32)
            };
            services.set_header_for_height(host::header(900, &root, 0));
            services.set_tip_header(host::header_with_hash(tip, &root, 0));
            let read = spender_at_depth(&storage, &services, &two, &stranger).await;
            assert_eq!(read.unwrap(), deep, "tip {tip}, their header {theirs}");
        }
    }
}
