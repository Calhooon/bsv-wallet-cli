use anyhow::{bail, Result};
use bsv_sdk::wallet::{InternalizeActionArgs, InternalizeOutput, WalletPayment};
use bsv_wallet_cli::receive_door::{take_in, TakenIn, HELD};

use crate::atomic_beef;
use crate::brc29;
use crate::context::WalletContext;

pub async fn run<S: bsv_wallet_toolbox::WalletServices + Send + Sync + 'static>(
    ctx: &WalletContext<S>,
    beef_hex: &str,
    vout: u32,
) -> Result<()> {
    // With no chain tracker every internalizeAction is refused at the
    // toolbox's door (#509): say so by name before anything is read.
    ctx.require_chain_tracker_to_receive("fund").await?;
    let beef_bytes = hex::decode(beef_hex)?;
    let taken = internalize_beef(ctx, &beef_bytes, vout).await?;

    if ctx.json_output {
        println!("{}", taken_json(&taken));
    } else {
        println!("{}", taken_line(&taken));
    }
    held_exit("fund", &taken)
}

/// A held payment is recorded and not yet one to act on: the command says
/// so on stdout and exits non-zero, so a script that ships on success waits.
///
/// # Errors
///
/// A held payment.
pub(crate) fn held_exit(command: &str, taken: &TakenIn) -> Result<()> {
    if taken.held_words().is_some() {
        bail!("{command}: the payment is recorded and held; it is not in the balance yet");
    }
    Ok(())
}

/// The door's answer in one line for a person.
pub(crate) fn taken_line(taken: &TakenIn) -> &'static str {
    match taken {
        TakenIn::Accepted => "Transaction internalized successfully",
        TakenIn::Declined => "Transaction was not accepted",
        TakenIn::Held(_) => HELD,
    }
}

/// The door's answer under `--json`: `accepted`, and for a held payment
/// `held` and what to tell the payer.
pub(crate) fn taken_json(taken: &TakenIn) -> serde_json::Value {
    let mut answer = serde_json::json!({ "accepted": taken.accepted() });
    if let Some(words) = taken.held_words() {
        answer["held"] = serde_json::Value::Bool(true);
        answer["message"] = serde_json::Value::from(words);
    }
    answer
}

pub(crate) async fn internalize_beef<
    S: bsv_wallet_toolbox::WalletServices + Send + Sync + 'static,
>(
    ctx: &WalletContext<S>,
    beef_bytes: &[u8],
    vout: u32,
) -> Result<TakenIn> {
    let atomic_bytes = atomic_beef::ensure_atomic(beef_bytes)?;
    // BRC-237, ahead of the door (`fund`, `receive`'s couriers, `sync`): a
    // proven entry of exactly 64 bytes is refused by name, nothing stored.
    bsv_wallet_cli::proof_length::screen_beef(&atomic_bytes)?;

    let (_, anyone_pubkey) = bsv_sdk::wallet::KeyDeriver::anyone_key();
    let sender_identity_key = anyone_pubkey.to_hex();

    let args = InternalizeActionArgs {
        tx: atomic_bytes,
        outputs: vec![InternalizeOutput {
            output_index: vout,
            protocol: "wallet payment".to_string(),
            payment_remittance: Some(WalletPayment {
                derivation_prefix: brc29::DEFAULT_DERIVATION_PREFIX.to_string(),
                derivation_suffix: brc29::DEFAULT_DERIVATION_SUFFIX.to_string(),
                sender_identity_key,
            }),
            insertion_remittance: None,
        }],
        description: "Internalize external funding".to_string(),
        labels: Some(vec!["funding".to_string()]),
        seek_permission: None,
    };

    Ok(take_in(&ctx.wallet, ctx.wallet.storage(), args, "bsv-wallet-cli").await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::chaintracks_off_tests::{context, storage};
    use crate::test_support::{raw_tx, txid_of, TestChainTracker};
    use bsv_sdk::transaction::{Beef, MerklePath};
    use bsv_wallet_toolbox::services::mock::MockWalletServices;
    use bsv_wallet_toolbox::MonitorStorage;
    use std::sync::Arc;

    /// The coin at `11..11`.0 paid to the wallet's deposit script, mined at
    /// `height`: a hex BEEF.
    fn mined(root: &bsv_sdk::primitives::PrivateKey, sats: u64, height: u32) -> String {
        let script = brc29::deposit_script(root).unwrap();
        let raw = raw_tx(&[(&"11".repeat(32), 0)], &[(sats, script)]);
        let txid = txid_of(&raw).parse().unwrap();
        let mut beef = Beef::new();
        let bump = beef.merge_bump(MerklePath::from_coinbase_txid(txid, height));
        beef.merge_raw_tx(raw, Some(bump)).unwrap();
        beef.to_hex().unwrap()
    }

    /// `fund` of a payment whose own checked proof is above the height the
    /// store takes one at, beside a transaction whose proof spends the same
    /// coin (#746): held, a non-zero exit, and nothing in the balance; the
    /// same `fund` once the store takes the proof is a success.
    #[tokio::test]
    async fn fund_says_held_of_a_payment_the_store_does_not_count() {
        let root = bsv_sdk::primitives::PrivateKey::random();
        let ctx = context(&root, storage(&root).await, MockWalletServices::new()).await;
        let storage = ctx.wallet.storage();
        let headers = Arc::new(TestChainTracker::always_valid(900_010));
        storage.set_chain_tracker(headers).await;
        let gate = |height| storage.set_max_acceptable_proof_height(height);

        let balance = || async { ctx.wallet.balance().await.unwrap().total };
        gate(900_000).await.unwrap();
        let other = mined(&root, 900, 900_000);
        run(&ctx, &other, 0).await.expect("taken");

        let paid = mined(&root, 1_000, 900_001);
        let before = balance().await;
        let held = run(&ctx, &paid, 0).await;
        let words = held.unwrap_err().to_string();
        assert!(words.contains("recorded and held"), "{words}");
        assert_eq!(balance().await, before);

        gate(900_001).await.unwrap();
        run(&ctx, &paid, 0).await.expect("taken");
        assert_eq!(balance().await, before + 1_000);
    }
}
