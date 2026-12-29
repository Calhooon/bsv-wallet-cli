//! CLI #313: named managed coins travel through the offering call, never inputs.
use bsv_sdk::wallet::{CreateActionArgs, CreateActionResult};
use bsv_wallet_toolbox::{StorageSqlx, Wallet, WalletServices};
use sqlx::Row;
use std::collections::HashSet;

use super::{
    action_rule_labels, assess_inner, assess_named, check_action_scope, create_action,
    for_the_library, is_shortfall, named_refusal, refusal, service_error, Assessment, GateError,
    GateOptions, HeldCoin, NamedInput, Refusal, UserCoins, NAMED_INPUT_REFUSED, NOT_HELD,
    OFFER_CAP,
};

/// The value of the named coins, used to size a CLI split: a coin named twice
/// counts twice, and a coin that cannot be spent counts too. The library
/// refuses both when the split is made.
///
/// # Errors
/// An outpoint that is not a coin of this wallet, or a storage fault.
pub async fn from_satoshis<V: WalletServices + Send + Sync + 'static>(
    wallet: &Wallet<StorageSqlx, V>,
    from: &[(String, u32)],
) -> std::result::Result<u64, GateError> {
    let coins = UserCoins::from_wallet(wallet)
        .await
        .map_err(GateError::Gate)?;
    resolve(coins, from)
        .await?
        .iter()
        .try_fold(0u64, |total, coin| {
            total
                .checked_add(coin.satoshis)
                .ok_or_else(|| GateError::Scope("--from total overflows satoshis".into()))
        })
}

/// Create an action spending every named managed coin, subject to the gate.
/// Empty `from` keeps the ordinary door, including its lazy assessment.
///
/// # Errors
/// Returns a named coin's refusal, a gate fault or the toolbox's action error.
pub async fn create_action_from<V: WalletServices + Send + Sync + 'static>(
    wallet: &Wallet<StorageSqlx, V>,
    mut args: CreateActionArgs,
    originator: &str,
    opts: &GateOptions,
    from: &[(String, u32)],
) -> std::result::Result<CreateActionResult, GateError> {
    if from.is_empty() {
        return create_action(wallet, args, originator, opts).await;
    }
    if args
        .inputs
        .as_ref()
        .is_some_and(|inputs| !inputs.is_empty())
    {
        return Err(GateError::Scope(
            "--from cannot be combined with caller inputs".into(),
        ));
    }
    let coins = UserCoins::from_wallet(wallet)
        .await
        .map_err(GateError::Gate)?;
    let (assessment, ids, mined) = assessment_from(coins, wallet.services(), opts, from).await?;
    action_rule_labels(&mut args, &opts.allow_pending);
    let outputs = args.outputs.iter().flatten().map(|o| o.satoshis).sum();
    // As on the ordinary door. With no word, a named coin the gate did not
    // read as mined keeps the library's label off the action: the library
    // answers for it by name.
    let offer = assessment.offer();
    let (args, offer) =
        for_the_library(wallet.storage(), args, offer, &mined, &assessment.unproven).await?;
    match wallet
        .create_action_offering(args, Some(originator), &offer, &ids)
        .await
    {
        Ok(result) => {
            super::signed(wallet.storage(), &result).await;
            Ok(result)
        }
        Err(e) if is_shortfall(&e) => Err(refusal(coins, &assessment, &e, outputs).await),
        Err(e) => Err(GateError::Wallet(e)),
    }
}

/// The assessment with the named coins ahead of its offer, their output ids,
/// and the ids the gate offers itself.
async fn assessment_from<V: WalletServices + ?Sized>(
    coins: UserCoins<'_>,
    services: &V,
    opts: &GateOptions,
    from: &[(String, u32)],
) -> std::result::Result<(Assessment, Vec<i64>, HashSet<i64>), GateError> {
    // A command's own door: its caller is the owner.
    check_action_scope(coins, opts, true).await?;
    let named = resolve(coins, from).await?;
    let inputs: Vec<_> = from.iter().cloned().map(NamedInput::from).collect();
    let held = assess_named(coins, services, opts, &inputs, &[], true).await?;
    reject_held(held)?;
    let mut assessment = assess_inner(coins, services, opts, None, false)
        .await
        .map_err(GateError::Gate)?;
    // Named coins already passed the same gate. Reserve their slots within
    // the offer cap so a small named coin cannot be dropped by value ranking.
    let ids: Vec<_> = named.iter().map(|coin| coin.id).collect();
    reject_held(held_of(&assessment, &ids))?;
    assessment.unproven.retain(|c| !ids.contains(&c.output_id));
    let mined = assessment.offer().into_iter().collect();
    let rest = assessment
        .offered
        .iter()
        .copied()
        .filter(|(id, _)| !ids.contains(id))
        .take(OFFER_CAP - named.len())
        .collect::<Vec<_>>();
    assessment.offered = named.iter().map(|coin| (coin.id, coin.satoshis)).collect();
    assessment.offered.extend(rest);
    Ok((assessment, ids, mined))
}

/// Every named coin must be offerable: one held by a rule is the refusal;
/// held on the header service's fault alone, it is "could not verify now".
pub(super) fn reject_held(held: Vec<HeldCoin>) -> std::result::Result<(), GateError> {
    if !held.is_empty() {
        let headers_fault = held
            .iter()
            .all(|coin| coin.headers_fault.is_some())
            .then(|| held.iter().find_map(service_error))
            .flatten();
        return Err(GateError::Refused(Refusal {
            toolbox: NAMED_INPUT_REFUSED.into(),
            offered_satoshis: 0,
            held,
            capped: None,
            headers_fault,
            refusal_holds: None,
        }));
    }
    Ok(())
}

/// The named coins the final assessment holds.
fn held_of(assessment: &Assessment, ids: &[i64]) -> Vec<HeldCoin> {
    let held = assessment.held.iter();
    held.filter(|coin| ids.contains(&coin.output_id))
        .cloned()
        .collect()
}

/// A named coin of this wallet.
struct Named {
    id: i64,
    satoshis: u64,
}

/// The named coins by their outpoints. Whether each can be spent is the
/// library's answer (`mustSpend`, #746).
async fn resolve(
    coins: UserCoins<'_>,
    from: &[(String, u32)],
) -> std::result::Result<Vec<Named>, GateError> {
    if from.len() > OFFER_CAP {
        return Err(GateError::Scope(format!(
            "--from names more than {OFFER_CAP} coins"
        )));
    }
    let mut resolved = Vec::with_capacity(from.len());
    for (txid, vout) in from {
        let row = coins
            .outpoint(txid, *vout)
            .await
            .map_err(GateError::Gate)?
            .ok_or_else(|| invalid(&format!("{txid}:{vout}"), NOT_HELD))?;
        resolved.push(Named {
            id: row.get("output_id"),
            satoshis: u64::try_from(row.get::<i64, _>("satoshis")).unwrap_or_default(),
        });
    }
    Ok(resolved)
}

fn invalid(outpoint: &str, why: &str) -> GateError {
    GateError::Scope(named_refusal(
        "--from",
        outpoint,
        "a managed coin this wallet could spend",
        why,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spend_gate::Origin;
    #[test]
    fn a_named_coin_held_by_the_final_assessment_is_refused() {
        let mut assessment = Assessment {
            offered: vec![(1, 20)],
            ..Default::default()
        };
        assert!(reject_held(held_of(&assessment, &[2])).is_ok());
        assessment.held.push(HeldCoin {
            outpoint: format!("{}.0", "aa".repeat(32)),
            satoshis: 5,
            word: "unknown".into(),
            origin: Origin::Received,
            age_minutes: 1,
            reason: "headers unavailable".into(),
            headers_fault: Some("offline".into()),
            before_genesis: None,
            output_id: 2,
        });
        assert!(reject_held(held_of(&assessment, &[1])).is_ok());
        assert!(matches!(
            reject_held(held_of(&assessment, &[2])),
            Err(GateError::Refused(_))
        ));
    }
}
