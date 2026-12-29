//! CLI #313: named managed coins travel through the offering call, never inputs.
use bsv_sdk::wallet::{CreateActionArgs, CreateActionResult};
use bsv_wallet_toolbox::{StorageSqlx, Wallet, WalletServices};
use sqlx::Row;
use std::collections::HashSet;

use super::{
    action_rule_labels, assess_inner, assess_named, check_action_scope, create_action,
    for_the_library, is_shortfall, named_refusal, offered_status, refusal, service_error,
    Assessment, GateError, GateOptions, HeldCoin, NamedInput, Refusal, UserCoins,
    NAMED_INPUT_REFUSED, NOT_HELD, OFFER_CAP,
};

/// The value of named managed coins, used to size a CLI split.
///
/// # Errors
/// Returns the named coin's refusal or a storage fault when it cannot be read.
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
    // The library answers for a named payment it holds, and for one not
    // proven yet.
    let held = named.iter().filter(|coin| coin.held).map(|coin| coin.id);
    let mut librarys: Vec<_> = held.collect();
    librarys.extend(assessment.unproven.iter().map(|c| c.output_id));
    verify_final(&assessment, &ids, &librarys, from)?;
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

fn verify_final(
    assessment: &Assessment,
    ids: &[i64],
    librarys: &[i64],
    from: &[(String, u32)],
) -> std::result::Result<(), GateError> {
    reject_held(
        assessment
            .held
            .iter()
            .filter(|coin| ids.contains(&coin.output_id))
            .cloned()
            .collect(),
    )?;
    for (i, id) in ids.iter().enumerate() {
        if !assessment.offered.iter().any(|(offered, _)| offered == id)
            && !assessment.unread.contains(id)
            && !librarys.contains(id)
        {
            return Err(invalid(
                &format!("{}:{}", from[i].0, from[i].1),
                "no longer offered by the final assessment",
            ));
        }
    }
    Ok(())
}

/// A named managed coin.
struct Named {
    id: i64,
    satoshis: u64,
    /// Of a received payment the library holds (`sending`): its answer, not
    /// this door's.
    held: bool,
}

async fn resolve(
    coins: UserCoins<'_>,
    from: &[(String, u32)],
) -> std::result::Result<Vec<Named>, GateError> {
    if from.len() > OFFER_CAP {
        return Err(GateError::Scope(format!(
            "--from names more than {OFFER_CAP} coins"
        )));
    }
    let mut resolved: Vec<Named> = Vec::with_capacity(from.len());
    for (txid, vout) in from {
        let outpoint = format!("{txid}:{vout}");
        let row = coins
            .outpoint(txid, *vout)
            .await
            .map_err(GateError::Gate)?
            .ok_or_else(|| invalid(&outpoint, NOT_HELD))?;
        let id: i64 = row.get("output_id");
        let status: String = row.get("status");
        let held = status == "sending" && row.get::<i64, _>("is_outgoing") == 0;
        let why = if resolved.iter().any(|known| known.id == id) {
            Some("named twice")
        } else if row.get::<Option<i64>, _>("spent_by").is_some() {
            Some("spent or reserved")
        } else if row.get::<i64, _>("change") != 1
            || row.get::<Option<String>, _>("provided_by").as_deref() != Some("storage")
            || row.get::<Option<String>, _>("basket").as_deref() != Some("default")
        {
            Some("not wallet-managed change in the default basket")
        } else if !offered_status(&status) && !held {
            Some("its transaction is not completed or unproven")
        } else {
            None
        };
        if let Some(why) = why {
            return Err(invalid(&outpoint, why));
        }
        resolved.push(Named {
            id,
            satoshis: u64::try_from(row.get::<i64, _>("satoshis")).unwrap_or_default(),
            held,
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
    fn a_named_coin_lost_between_assessments_is_not_added_back() {
        let mut assessment = Assessment {
            offered: vec![(1, 20)],
            ..Default::default()
        };
        let from = vec![("aa".repeat(32), 0)];
        assert!(matches!(
            verify_final(&assessment, &[2], &[], &from),
            Err(GateError::Scope(_))
        ));
        assessment.unread.push(2);
        assert!(
            verify_final(&assessment, &[2], &[], &from).is_ok(),
            "the cap may omit an otherwise offered coin"
        );
        assessment.held.push(HeldCoin {
            outpoint: format!("{}.0", from[0].0),
            satoshis: 5,
            word: "unknown".into(),
            origin: Origin::Received,
            age_minutes: 1,
            reason: "headers unavailable".into(),
            headers_fault: Some("offline".into()),
            before_genesis: None,
            output_id: 2,
        });
        assert!(matches!(
            verify_final(&assessment, &[2], &[], &from),
            Err(GateError::Refused(_))
        ));
    }
}
