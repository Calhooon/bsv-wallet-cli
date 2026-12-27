//! The upgrade pass of the hold record ([`super`]): once a store, under
//! `hold` alone, the payments retired before the hold setting whose inputs
//! wait for the locked-input re-check are held by the road `upgrade`; and
//! its preview, the dry runs' read of what it would hold.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;

use super::Opened;
use crate::config::RefusedPaymentCoins;

/// The upgrade pass's reason for a row it holds.
pub const UPGRADE_REASON: &str =
    "retired before the hold setting; its inputs were waiting for the re-check";

/// What one run of the upgrade pass did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpgradeReport {
    /// The rows it held.
    pub held: Vec<String>,
    /// Skipped: a parent of ours they spend is `failed`.
    pub below_a_failed_parent: Vec<String>,
    /// Skipped: their request's history carries no refusal note.
    pub no_refusal_hint: Vec<String>,
    /// Not held: no input left once the terminal spent ones are out.
    pub no_input_left: Vec<String>,
}

impl UpgradeReport {
    /// The pass's line, `refusal_hold_upgrade`: at warn when it held a row,
    /// else at info.
    fn log(&self) {
        let (held, parent, hint, empty) = (
            self.held.len(),
            self.below_a_failed_parent.len(),
            self.no_refusal_hint.len(),
            self.no_input_left.len(),
        );
        let words = "refusal holds: the upgrade pass over the payments retired before the hold \
                     setting whose inputs were waiting for the re-check";
        if held > 0 {
            tracing::warn!(
                marker = "refusal_hold_upgrade",
                held,
                below_a_failed_parent = parent,
                no_refusal_hint = hint,
                no_input_left = empty,
                "{words}"
            );
        } else {
            tracing::info!(
                marker = "refusal_hold_upgrade",
                held,
                below_a_failed_parent = parent,
                no_refusal_hint = hint,
                no_input_left = empty,
                "{words}"
            );
        }
    }
}

/// Whether the pass is due: under `hold`, and its marker not on record.
async fn due(pool: &sqlx::SqlitePool, coins: RefusedPaymentCoins) -> Result<bool> {
    Ok(matches!(coins, RefusedPaymentCoins::Hold)
        && !crate::store::refusal_hold::upgrade_marked(pool).await?)
}

/// The upgrade pass's candidates: every row retired before the hold
/// setting with no proof on record, less the rows below a failed parent of
/// ours and those whose request carries no refusal note (named in
/// `skipped`).
async fn candidates(pool: &sqlx::SqlitePool, skipped: &mut UpgradeReport) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for row in crate::store::refusal_hold::retired_awaiting_recheck(pool).await? {
        if crate::retire_guard::proof_present(pool, &row.txid).await? {
            continue;
        }
        if row.failed_parent {
            skipped.below_a_failed_parent.push(row.txid);
        } else if !row.refusal_hint {
            skipped.no_refusal_hint.push(row.txid);
        } else {
            out.push(row.txid);
        }
    }
    Ok(out)
}

/// The upgrade pass, once a store and under `hold` alone: every payment of
/// ours retired before the hold setting (`failed`, its request `invalid`,
/// no proof on record, an input spent by it and not spendable) is held by
/// the road `upgrade` with [`UPGRADE_REASON`], skipping a row below a failed
/// parent of ours and a row whose request carries no refusal note, and
/// leaving out each input the locked-input re-check found spent for good.
/// The marker `refusal_hold_meta('upgrade_pass')` is then written, which
/// creates the record's tables on a store with nothing to hold. `None`
/// (nothing read, nothing written) under `release` or once marked.
///
/// # Errors
///
/// A failed read or write.
pub async fn upgrade_pass(
    storage: &StorageSqlx,
    coins: RefusedPaymentCoins,
    now: i64,
) -> Result<Option<UpgradeReport>> {
    let pool = storage.pool();
    if !due(pool, coins).await? {
        return Ok(None);
    }
    let mut report = UpgradeReport::default();
    let candidates = candidates(pool, &mut report).await?;
    let (held, empty) =
        crate::store::refusal_hold::hold_upgraded(storage, &candidates, UPGRADE_REASON, now)
            .await?;
    report.held = held.into_iter().map(|(txid, _)| txid).collect();
    report.no_input_left = empty;
    report.log();
    Ok(Some(report))
}

/// What the upgrade pass would hold on a store it has not run on, read
/// without a write (the dry runs of `cleanup-abandoned` and
/// `reconcile-broadcasts`), so an operator can read it on a copy of a store
/// before an upgrade.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UpgradePreview {
    /// The rows it would hold, with their held inputs and satoshis.
    pub would_hold: Vec<(String, Opened)>,
    /// What it would skip or leave out, as [`UpgradeReport`] names them.
    pub skipped: UpgradeReport,
}

impl UpgradePreview {
    /// The satoshis it would hold.
    #[must_use]
    pub fn satoshis(&self) -> i64 {
        self.would_hold.iter().map(|(_, o)| o.held_satoshis).sum()
    }

    /// The dry run's lines: the count and sum, then each row.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "  Upgrade pass (dry run, nothing written): it would hold {} payment(s) that failed \
             before it, {} sats",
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

    /// `--json`'s `upgradePass` key.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = self
            .would_hold
            .iter()
            .map(|(txid, o)| {
                serde_json::json!({"txid": txid, "heldInputs": o.held_inputs,
                    "heldSatoshis": o.held_satoshis})
            })
            .collect();
        serde_json::json!({
            "dryRun": true,
            "wouldHold": rows,
            "satoshis": self.satoshis(),
            "belowAFailedParent": self.skipped.below_a_failed_parent,
            "noRefusalHint": self.skipped.no_refusal_hint,
            "noInputLeft": self.skipped.no_input_left,
        })
    }
}

/// The upgrade pass read without a write: what [`upgrade_pass`] would hold
/// under `coins` now, and each failed payment that the first re-check of locked
/// coins would hold for keeping one ([`crate::retire_guard::would_hold_next`]).
/// Under `hold` it says so of none too, until the pass's marker is on record;
/// under `release`, which runs no such pass, `None` where nothing would be held.
///
/// # Errors
///
/// A failed read.
pub async fn upgrade_preview(
    storage: &StorageSqlx,
    coins: RefusedPaymentCoins,
) -> Result<Option<UpgradePreview>> {
    let pool = storage.pool();
    if crate::store::refusal_hold::upgrade_marked(pool).await? {
        return Ok(None);
    }
    let mut preview = UpgradePreview::default();
    let runs = due(pool, coins).await?;
    if runs {
        let candidates = candidates(pool, &mut preview.skipped).await?;
        let (held, empty) =
            crate::store::refusal_hold::would_hold_upgraded(pool, &candidates).await?;
        preview.would_hold = held;
        preview.skipped.no_input_left = empty;
    }
    for txid in crate::retire_guard::would_hold_next(storage, coins).await? {
        if !preview.would_hold.iter().any(|(held, _)| *held == txid) {
            let opened = crate::store::refusal_hold::would_open_by_bytes(pool, &txid).await?;
            preview.would_hold.push((txid, opened));
        }
    }
    Ok((runs || !preview.would_hold.is_empty()).then_some(preview))
}

/// [`upgrade_preview`] for a command's dry run (`run` false), under the
/// configuration's `REFUSED_PAYMENT_COINS`; a fault is logged at warn and
/// answers none.
pub async fn preview_when(
    run: bool,
    storage: &StorageSqlx,
    config: &crate::config::Config,
) -> Option<UpgradePreview> {
    if run {
        return None;
    }
    match upgrade_preview(storage, config.host.refused_payment_coins).await {
        Ok(preview) => preview,
        Err(e) => {
            tracing::warn!(error = %e, "refusal holds: the upgrade pass's preview was not read");
            None
        }
    }
}

/// A command's start, under the configuration's `REFUSED_PAYMENT_COINS`:
/// [`upgrade_at_start`] when `run` (its `--execute`), else the dry run's
/// [`preview_when`], which it answers.
pub async fn upgrade_when(
    run: bool,
    storage: &StorageSqlx,
    config: &crate::config::Config,
) -> Option<UpgradePreview> {
    if run {
        upgrade_at_start(storage, config.host.refused_payment_coins).await;
        return None;
    }
    preview_when(run, storage, config).await
}

/// [`upgrade_pass`] at a command's start: a fault is logged at warn and the
/// command goes on (the next start runs the pass again, as nothing marked it).
pub async fn upgrade_at_start(storage: &StorageSqlx, coins: RefusedPaymentCoins) {
    let now = chrono::Utc::now().timestamp();
    if let Err(e) = upgrade_pass(storage, coins, now).await {
        tracing::warn!(error = %e, "refusal holds: the upgrade pass failed; it runs again at the next start");
    }
}
