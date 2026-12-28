//! What the next pass would hold, for the dry runs of `cleanup-abandoned` and
//! `reconcile-broadcasts`: read without a write, so an operator can read it on a
//! copy of a store before an upgrade. A hold opens where a road is about to free
//! or end something that may still be mined
//! ([`crate::retire_guard::hold_the_keeper`]), and nowhere else.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;

use super::Opened;
use crate::config::RefusedPaymentCoins;

/// The failed payments that the next pass would hold.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HoldPreview {
    /// Each with the coins its hold would list and their satoshis.
    pub would_hold: Vec<(String, Opened)>,
}

impl HoldPreview {
    /// The satoshis it would hold.
    #[must_use]
    pub fn satoshis(&self) -> i64 {
        self.would_hold.iter().map(|(_, o)| o.held_satoshis).sum()
    }

    /// The dry run's lines: the count and sum, then each payment.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "  Holds (dry run, nothing written): the next pass would hold {} payment(s) that \
             failed, {} sats, each where a chain index calls a coin it locks unspent",
            self.would_hold.len(),
            self.satoshis()
        )];
        for (txid, o) in &self.would_hold {
            out.push(format!(
                "    would hold: {txid} ({} sats in {} input(s))",
                o.held_satoshis, o.held_inputs
            ));
        }
        out
    }

    /// `--json`'s `wouldHold` key.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        let payments: Vec<serde_json::Value> = self
            .would_hold
            .iter()
            .map(|(txid, o)| {
                serde_json::json!({"txid": txid, "heldInputs": o.held_inputs,
                    "heldSatoshis": o.held_satoshis})
            })
            .collect();
        serde_json::json!({"payments": payments, "satoshis": self.satoshis()})
    }
}

/// Each failed payment that the next re-check of locked coins, or the next sweep,
/// would hold for keeping something ([`crate::retire_guard::would_hold_next`]).
/// Under `hold` it says so of none too; under `release`, `None` where nothing
/// would be held.
///
/// # Errors
///
/// A failed read.
pub async fn hold_preview(
    storage: &StorageSqlx,
    coins: RefusedPaymentCoins,
) -> Result<Option<HoldPreview>> {
    let mut preview = HoldPreview::default();
    for txid in crate::retire_guard::would_hold_next(storage, coins).await? {
        let opened = crate::store::refusal_hold::would_open_by_bytes(storage.pool(), &txid).await?;
        preview.would_hold.push((txid, opened));
    }
    let says = coins == RefusedPaymentCoins::Hold || !preview.would_hold.is_empty();
    Ok(says.then_some(preview))
}

/// [`hold_preview`] for a command's dry run (`execute` false), under the
/// configuration's `REFUSED_PAYMENT_COINS`; a fault is logged at warn and
/// answers none.
pub async fn preview_when(
    execute: bool,
    storage: &StorageSqlx,
    config: &crate::config::Config,
) -> Option<HoldPreview> {
    if execute {
        return None;
    }
    match hold_preview(storage, config.host.refused_payment_coins).await {
        Ok(preview) => preview,
        Err(e) => {
            tracing::warn!(error = %e, "refusal holds: the next pass's holds were not read");
            None
        }
    }
}
