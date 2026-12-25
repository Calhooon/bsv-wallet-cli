//! A competitor's proof frees coins only at this wallet's spend depth.
//!
//! A payment of ours is beaten when another transaction spends one of its
//! inputs and is mined. One block is not the end of it: that block can still
//! be replaced, and our payment can still be mined in the next. So whatever
//! frees a coin because a competitor won (the hold's close step,
//! `cleanup-abandoned`, the spend gate's offer of a coin the wallet library
//! opened again) first asks here whether the competitor's own proof, checked
//! against the headers of the moment, is `SPEND_DEPTH` deep. A tip or a
//! header that could not be read is not a yes.

use std::collections::HashMap;

use anyhow::Result;
use bsv_sdk::transaction::MerklePath;
use bsv_tracker::Headers;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use crate::store::competitors::Contested;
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
    let Some(contested) = crate::store::competitors::of(storage.pool(), txid).await? else {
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

/// The coins of payments beaten by a competitor that is not at the spend
/// depth yet, by outpoint, with the payment's txid. The wallet library opens
/// such a payment's other inputs again as soon as the chain indexes list
/// them unspent; the spend gate does not offer them before the depth.
///
/// # Errors
///
/// A failed read of the store.
pub async fn withheld<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
) -> Result<HashMap<(String, i64), String>> {
    let contested: Vec<Contested> =
        crate::store::competitors::near_the_tip(storage.pool(), opts.spend_depth).await?;
    let mut asked: Vec<(String, Option<Vec<u8>>)> = Vec::new();
    for (txid, path) in contested.iter().flat_map(|c| &c.competitors) {
        if !asked.iter().any(|(t, _)| t == txid) {
            asked.push((txid.clone(), path.clone()));
        }
    }
    let readings = deep(storage, services, opts, &asked).await?;
    let mut held = HashMap::new();
    for payment in contested {
        let beaten = payment
            .competitors
            .iter()
            .any(|(t, _)| readings.get(t) == Some(&true));
        if payment.competitors.is_empty() || beaten {
            continue;
        }
        for at in payment.inputs {
            held.insert(at, payment.txid.clone());
        }
    }
    Ok(held)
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
