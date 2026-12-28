//! `respend`, refused, and what the replacements an older version made
//! still need.
//!
//! An older version cancelled a payment by signing a second spend of its
//! coins (bsv-stack-lean #67, #660). The wallet library takes no second
//! spend of a coin a standing action holds, so the command is refused by
//! name before the store is opened ([`refusal`]).
//!
//! A store may still hold such a replacement (`respend_links`,
//! [`crate::store::respend`]). One that was posted stays as it was: its
//! payment's inputs stay with that payment ([`reserve_inputs`]) until a
//! checked proof decides, and the replacement's own proof moves them to it
//! ([`settle_proven`]). One that was signed and never handed over is ended
//! by the pass ([`settle_proven`]). A row that cannot be read or settled is
//! logged and left; it never ends the pass.

// A sum, a height or an output number that does not fit is refused or read as nothing, never
// wrapped (#751).
#![deny(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use anyhow::{Context, Result};
use bsv_sdk::transaction::Transaction;
use bsv_wallet_toolbox::{AuthId, ProofIngestOutcome, StorageSqlx};

use crate::store::respend as links;

/// The refusal of `bsv-wallet respend <txid>`: that nothing was done, and
/// what a person does instead for a payment that is stuck.
#[must_use]
pub fn refusal(txid: &str) -> String {
    format!(
        "respend refused: this version does not cancel a payment by spending its coins again. The \
         wallet was not opened and nothing was changed. What to do for {txid} instead: if no \
         broadcaster took it, `bsv-wallet abort-action {txid}` ends it and frees its coins (it \
         refuses when a broadcaster took the payment). If `bsv-wallet actions --held` lists it, \
         abort-action refuses it too: `bsv-wallet release-held {txid}` says what ending the hold \
         means and, with --execute, ends it. A post that ended in a fault may still have arrived: \
         if you end the payment and pay again, the payee may be paid twice. If a broadcaster took \
         it, no command ends it in this version: keep `bsv-wallet daemon` running, which offers \
         the payment again until it is mined or a competing spend is proven; its coins stay held \
         until then"
    )
}

/// The outpoints `tx` spends.
pub(crate) fn outpoints(tx: &Transaction) -> Result<Vec<(String, u32)>> {
    tx.inputs()
        .iter()
        .map(|i| Ok((i.get_source_txid()?.to_string(), i.source_output_index)))
        .collect()
}

/// Keep the inputs of every unsettled replacement with the payment it
/// replaces, before selection. The toolbox's rollback can restore an input
/// on an unspent hint; two tracked competitors spend this one, so that hint
/// must not let a third spend select it. A replacement spends exactly its
/// payment's inputs, so where its own bytes do not read the payment's name
/// the same coins.
///
/// # Errors
///
/// A store fault.
pub async fn reserve_inputs(storage: &StorageSqlx) -> Result<()> {
    for link in links::unsettled(storage.pool()).await? {
        let of = |raw: &Option<Vec<u8>>, txid: &str| {
            let tx = own_transaction(raw.as_deref()?, txid)?;
            outpoints(&tx).ok()
        };
        let inputs =
            of(&link.raw_tx, &link.txid).or_else(|| of(&link.payment_raw_tx, &link.payment_txid));
        match inputs {
            Some(inputs) => {
                links::reserve(storage, link.phantom_id, link.user_id, &inputs).await?;
            }
            None => tracing::warn!(
                marker = "respend_replacement_unreadable",
                txid = %link.txid,
                payment = %link.payment_txid,
                "neither an old respend's replacement nor the payment it replaces can be read; their inputs are not reserved"
            ),
        }
    }
    Ok(())
}

/// The transaction `raw` holds, when it is the transaction of `txid`: its
/// bytes parse and hash to that txid (R9, #660). Bytes stored under a txid
/// they do not hash to are not that transaction and spend nothing of ours.
#[must_use]
pub fn own_transaction(raw: &[u8], txid: &str) -> Option<Transaction> {
    Transaction::from_binary(raw)
        .ok()
        .filter(|tx| tx.id().eq_ignore_ascii_case(txid))
}

/// The pass's step over the replacements an older version left: end each
/// one that was never handed over, then settle each one whose proof the
/// toolbox checked.
///
/// # Errors
///
/// A fault reading the links; a single row's fault is logged.
pub async fn settle_proven(storage: &StorageSqlx) -> Result<()> {
    end_unsent(storage).await?;
    for row in links::proven(storage.pool()).await? {
        if let Err(e) = settle(storage, &row).await {
            tracing::warn!(
                marker = "respend_settle_failed",
                txid = %row.txid,
                error = %e,
                "an old respend's replacement was not settled; the next pass asks again"
            );
        }
    }
    Ok(())
}

/// End every replacement still `unsigned`: an older version wrote it and
/// stopped before its hand-over, so no broadcaster was sent it. The wallet
/// library aborts it behind this wallet's own guard
/// ([`crate::retire_guard::door::abort_on_store`]: one a broadcaster took is
/// kept), which frees no input: the payment it would have replaced holds
/// them. Its link is then closed, so it reserves nothing.
async fn end_unsent(storage: &StorageSqlx) -> Result<()> {
    for row in links::unsent(storage.pool()).await? {
        let auth = AuthId::with_user_id(row.identity_key, row.user_id);
        let ended = crate::retire_guard::door::abort_on_store(storage, &auth, row.reference).await;
        let kept = match ended {
            Ok(Ok(())) => None,
            Ok(Err(refused)) => Some(format!("{refused:?}")),
            Err(e) => Some(format!("{e:#}")),
        };
        match kept {
            None => tracing::warn!(
                marker = "respend_unsent_replacement_ended",
                txid = %row.txid,
                "an older version's respend was signed and never sent; it is ended (failed), and the payment it would have replaced stands as it was"
            ),
            Some(why) => tracing::warn!(
                marker = "respend_unsent_replacement_kept",
                txid = %row.txid,
                error = %why,
                "an older version's respend was signed and never sent; it could not be ended and stays as it is"
            ),
        }
    }
    links::close_unsent(storage).await
}

/// Reassign the locked inputs of `row`'s payment to its replacement, only
/// after the proof funnel checked the replacement and wrote `doubleSpend`
/// on the payment, and only on the replacement's own bytes (R9, #660).
async fn settle(storage: &StorageSqlx, row: &links::Proven) -> Result<()> {
    let own = row
        .raw_tx
        .as_deref()
        .and_then(|raw| own_transaction(raw, &row.txid))
        .context("the stored bytes do not hash to its txid")?;
    let height = u32::try_from(row.height)?;
    let checked = storage
        .ingest_merkle_proof(&row.txid, &row.merkle_path, height, &row.block_hash, None)
        .await?;
    if matches!(checked, ProofIngestOutcome::Ingested(_)) {
        links::settle(storage, row, &outpoints(&own)?).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The refusal names the payment, each way out (`abort-action`, which a
    /// held payment answers 409, and `release-held` for that one) and what
    /// each does not do.
    #[test]
    fn the_refusal_says_what_to_do_instead() {
        let text = super::refusal("ab");
        for says in [
            "respend refused",
            "nothing was changed",
            "bsv-wallet abort-action ab",
            "If `bsv-wallet actions --held` lists it, abort-action refuses it too",
            "bsv-wallet release-held ab",
            "may be paid twice",
            "no command ends it in this version",
            "bsv-wallet daemon",
        ] {
            assert!(text.contains(says), "{says}: {text}");
        }
    }
}
