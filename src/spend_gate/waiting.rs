//! The received coins that wait, told in a refusal for funds (#746): one read
//! of the wallet library's own answer, made for the text once the library has
//! said that funds are short. It decides nothing: the offer, the pick and the
//! refusal are made before it.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use bsv_wallet_toolbox::storage::ReceivedPayment;
use bsv_wallet_toolbox::{AuthId, WalletStorageReader};
use sqlx::Row;

use super::{told, AllowPending, HeldCoin, UserCoins, ALLOW_PENDING_HINT};

/// Add to `held` the wallet's change in each received payment the library's
/// pick passes over for an action under `word`, the reason the library's own
/// sentence. A coin listed already is not listed twice: one of `beyond`, whose
/// reason is this wallet's guess at the library's answer, is told the library's
/// instead; any other keeps the hold it is listed with.
pub(super) async fn list(
    (coins, identity_key): (UserCoins<'_>, &str),
    word: &AllowPending,
    beyond: &HashSet<i64>,
    held: &mut Vec<HeldCoin>,
) -> Result<()> {
    #[cfg(test)]
    reads::count();
    let auth = AuthId::with_user_id(identity_key, coins.user_id);
    let payments = coins.storage.received_payments(&auth).await?;
    let waits: HashMap<String, String> = payments
        .iter()
        .filter_map(|p| Some((p.txid.to_ascii_lowercase(), reason(p, word.is_on())?)))
        .collect();
    if waits.is_empty() {
        return Ok(());
    }
    let rows = coins
        .query()
        .push(
            " AND b.name = 'default' AND o.change = 1 AND +o.spendable = 1 \
              AND o.spent_by IS NULL AND t.is_outgoing = 0 \
              AND +t.status IN ('unproven', 'sending') ORDER BY o.satoshis DESC",
        )
        .build()
        .fetch_all(coins.storage.pool())
        .await?;
    for row in &rows {
        let txid = row.get::<String, _>("txid").to_ascii_lowercase();
        let Some(reason) = waits.get(&txid) else {
            continue;
        };
        let id: i64 = row.get("output_id");
        match held.iter_mut().find(|c| c.output_id == id) {
            Some(listed) if beyond.contains(&id) => listed.reason.clone_from(reason),
            Some(_) => {}
            None => held.push(told(row.get("status"), reason.clone(), row)),
        }
    }
    Ok(())
}

/// Why the library's pick passes over `payment` for an action that gives the
/// word, or for one that does not: its sentence, and the word where the word
/// alone would reach the coin. `None`: the pick may take it.
fn reason(payment: &ReceivedPayment, named: bool) -> Option<String> {
    let said = payment.standing.pick_waits(named)?.said();
    if !named && payment.standing.pick_waits(true).is_none() {
        return Some(format!("{said}; {ALLOW_PENDING_HINT}"));
    }
    Some(said.to_string())
}

/// How many times [`list`] read on this thread, a test's own.
#[cfg(test)]
pub(super) mod reads {
    use std::cell::Cell;

    thread_local!(static READS: Cell<usize> = const { Cell::new(0) });

    pub(super) fn count() {
        READS.with(|n| n.set(n.get() + 1));
    }

    /// The count since the last call, which starts it again.
    pub(in crate::spend_gate) fn taken() -> usize {
        READS.with(|n| n.replace(0))
    }
}
