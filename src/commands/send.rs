use anyhow::{anyhow, bail, Context, Result};
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::script::templates::P2PKH;
use bsv_sdk::transaction::Beef;
use bsv_sdk::wallet::{
    CreateActionArgs, CreateActionOptions, CreateActionOutput, InternalizeActionArgs,
    InternalizeOutput, WalletPayment,
};
use bsv_sdk::Txid;
use bsv_wallet_cli::receive_door::{take_in, TakenIn};
use bsv_wallet_toolbox::WalletServices;

use crate::brc29;
use crate::context::WalletContext;

/// Where a `send` pays (#38). `to` is a P2PKH address (either chain's
/// prefix), or a 33-byte public key in hex when it is this wallet's own
/// identity key or deposit key. The destination is the wallet's own when its
/// locking script is the deposit script (`brc29::deposit_script`): the
/// BRC-29 derivation `address` prints, which `fund` and `receive` take in.
/// Any other key is refused: a payment to a stranger's key needs a
/// remittance this command does not hand over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Destination {
    pub locking_script: Vec<u8>,
    /// The output is this wallet's own BRC-29 coin: kept, not relinquished.
    pub own: bool,
}

pub(crate) fn destination(root_key: &PrivateKey, to: &str) -> Result<Destination> {
    let deposit = brc29::deposit_script(root_key)?;
    if to.len() == 66 && to.chars().all(|c| c.is_ascii_hexdigit()) {
        let key = to.to_ascii_lowercase();
        let identity = hex::encode(root_key.public_key().to_compressed());
        let (_, deposit_pub) = brc29::deposit_keypair(root_key)?;
        if key == identity || key == hex::encode(deposit_pub.to_compressed()) {
            return Ok(Destination {
                locking_script: deposit,
                own: true,
            });
        }
        bail!(
            "send pays a P2PKH address; a public key is taken only when it is this \
             wallet's own identity or deposit key, and {to} is neither"
        );
    }
    let locking_script = P2PKH::lock_from_address(to)?.to_binary();
    let own = locking_script == deposit;
    Ok(Destination {
        locking_script,
        own,
    })
}

/// The payment output. A payment to another address leaves the wallet:
/// `relinquish`. A payment to itself carries no tag and no basket; the
/// internalize after the broadcast makes it a coin of the default basket.
pub(crate) fn payment_output(to: &Destination, satoshis: u64) -> CreateActionOutput {
    CreateActionOutput {
        locking_script: to.locking_script.clone(),
        satoshis,
        output_description: "P2PKH send".to_string(),
        basket: None,
        custom_instructions: None,
        tags: (!to.own).then(|| vec!["relinquish".to_string()]),
    }
}

/// The destination and the address printed for it. A self-payment's second
/// step is an internalize, which the toolbox's door refuses with no chain
/// tracker (#509): with none, the send is refused by name
/// ([`crate::services_env::NoChainTracker`]) before anything is selected,
/// built or broadcast, so no output is broadcast that the wallet could not
/// keep.
async fn resolve<S: WalletServices + Send + Sync + 'static>(
    ctx: &WalletContext<S>,
    address: &str,
) -> Result<(Destination, String)> {
    let to = destination(&ctx.root_key, address)?;
    if !to.own {
        return Ok((to, address.to_string()));
    }
    ctx.require_chain_tracker_to_receive("send").await?;
    let own = brc29::deposit_address(&ctx.root_key, ctx.chain)?;
    Ok((to, own))
}

pub async fn run<S: WalletServices + Send + Sync + 'static>(
    ctx: &WalletContext<S>,
    address: &str,
    satoshis: u64,
    allow_pending: crate::spend_gate::AllowPending,
    from: &[(String, u32)],
) -> Result<()> {
    let (to, address) = resolve(ctx, address).await?;
    let address = address.as_str();

    let description = format!("Send {} sats to {}", satoshis, &address[..8]);
    let args = CreateActionArgs {
        description: description.clone(),
        input_beef: None,
        inputs: Some(vec![]),
        outputs: Some(vec![payment_output(&to, satoshis)]),
        lock_time: None,
        version: None,
        labels: Some(vec!["send".to_string()]),
        options: Some(CreateActionOptions {
            randomize_outputs: Some(false),
            accept_delayed_broadcast: Some(false),
            no_send: Some(false),
            sign_and_process: Some(true),
            known_txids: Some(vec![]),
            return_txid_only: Some(false),
            no_send_change: Some(vec![]),
            send_with: Some(vec![]),
            ..Default::default()
        }),
    };

    // The holds a 0.15 process left are healed first, when there are any, and
    // a beaten payment's hold is looked at once more.
    ctx.heal_before_spend().await;
    // A coin whose transaction drew no accepting word is not selected.
    crate::spend_gate::busy_as_json(
        crate::spend_guard::run(ctx.wallet.storage()).await,
        ctx.json_output,
    )?;
    // A payment to the wallet's own address is recorded through the door
    // after the post, so it holds what split holds (#634): a coin whose
    // creator the wallet's own records place below the Genesis height of
    // the chain the door judges by (its store's own setting,
    // `genesis::door_network`), or the unmined change of a spend of one.
    // The other coins are spent when they cover the send; when they do not,
    // the gate refuses by name, nothing signed or posted. A send to another
    // party's address holds nothing for this reason.
    let mut gate = ctx.gate().with_allow_pending(allow_pending);
    if to.own {
        gate = gate.with_genesis_hold(self_send_hold(ctx).await?);
    }
    // The spend gate (R1 (b), R3 (b)): only offerable coins are allocated; a
    // refusal lists every coin held back.
    let result = crate::spend_gate::refused_as_json(
        crate::spend_gate::create_action_from(&ctx.wallet, args, "bsv-wallet-cli", &gate, from)
            .await,
        ctx.json_output,
    )?;

    let txid = result
        .txid
        .context("create_action returned no txid for a signed, sent spend")?;
    let txid_hex = txid.to_string();

    // Fail loudly if the broadcast was silently dropped. `create_action` returns
    // Ok with a txid even when ARC rejected the tx with error 465 ("fee too low"
    // on a deep unconfirmed BEEF), because the toolbox misclassifies a 465 as a
    // transient service error. Confirm the tx actually reached the network before
    // reporting success, so a phantom (never-mined) txid is never printed + exit 0.
    let settled = ctx.settled(&txid_hex).await;
    // One that is not settled may still be mined: its output to this wallet
    // is recorded below, then it is told.
    let not_settled = match settled {
        Err(told) if told.is::<bsv_wallet_cli::not_settled::NotSettled>() => Some(told),
        settled => {
            settled?;
            None
        }
    };

    // Build AtomicBEEF hex from result for direct wallet-to-wallet transfers
    let beef_hex = result.beef.as_ref().and_then(|beef_bytes| {
        Beef::from_binary(beef_bytes)
            .ok()
            .and_then(|mut beef| beef.to_binary_atomic(txid).ok().map(hex::encode))
    });

    // The reference's second step (#38): the wallet internalizes its own
    // payment with the deposit address's remittance (the prefix, the suffix
    // and the anyone key as sender, as `fund` does), so the output joins the
    // default basket as a spendable coin. The toolbox merges into the action
    // it already holds: nothing is broadcast again.
    let kept = if to.own {
        let vout = keep_own_payment(
            ctx,
            beef_hex.as_deref(),
            &txid_hex,
            &to,
            satoshis,
            &description,
        );
        let vout = vout.await;
        if let (Some(_), Err(fault)) = (&not_settled, &vout) {
            tracing::warn!(marker = "own_payment_not_kept", txid = %txid_hex, "{fault:#}");
        }
        let (vout, taken) = match (not_settled, vout) {
            (Some(told), _) => return Err(told),
            (None, vout) => vout?,
        };
        if let Some(words) = taken.held_words() {
            tracing::warn!(marker = "own_payment_held", txid = %txid_hex, "{words}");
        }
        Some((vout, taken.held_words()))
    } else if let Some(told) = not_settled {
        return Err(told);
    } else {
        None
    };

    if ctx.json_output {
        let mut obj = serde_json::json!({ "txid": txid_hex });
        if let Some((vout, held)) = kept {
            obj["kept"] = serde_json::json!({ "vout": vout });
            if let Some(words) = held {
                obj["kept"]["held"] = serde_json::Value::from(words);
            }
        }
        if let Some(ref bh) = beef_hex {
            obj["beef"] = serde_json::Value::String(bh.clone());
        }
        println!("{}", obj);
    } else {
        println!("Sent {} satoshis to {}", satoshis, address);
        println!("TxID: {}", txid_hex);
        match kept {
            Some((vout, None)) => println!(
                "Kept: output {vout} is this wallet's own address, back in its balance (fee only)"
            ),
            Some((vout, Some(words))) => {
                println!("Kept: output {vout} is this wallet's own address; {words}");
            }
            None => {}
        }
        if let Some(ref bh) = beef_hex {
            println!("BEEF: {}", bh);
        }
        println!("View: https://whatsonchain.com/tx/{}", txid_hex);
    }

    Ok(())
}

/// The coins a `send` to the wallet's own address does not spend (#634):
/// [`crate::spend_gate::pre_genesis_coins_for`] under the Genesis height of
/// the door's own store, none when the door's policy reads no height for
/// its chain word.
async fn self_send_hold<S: WalletServices + Send + Sync + 'static>(
    ctx: &WalletContext<S>,
) -> Result<Vec<crate::spend_gate::PreGenesisCoin>> {
    let Some(genesis) = bsv_wallet_cli::genesis::door_genesis_height(ctx.wallet.storage()) else {
        return Ok(Vec::new());
    };
    let coins = crate::spend_gate::UserCoins::from_wallet(&ctx.wallet).await?;
    crate::spend_gate::pre_genesis_coins_for(
        coins,
        genesis,
        crate::spend_gate::GenesisHolder::SelfSend,
    )
    .await
}

/// Internalize `txid`'s output paying `script` as a wallet payment to the
/// deposit key; returns its vout. A failure names the transaction (it is on
/// the network) and the `fund` command that keeps it later.
async fn keep_own_payment<S: WalletServices + Send + Sync + 'static>(
    ctx: &WalletContext<S>,
    beef_hex: Option<&str>,
    txid_hex: &str,
    to: &Destination,
    satoshis: u64,
    description: &str,
) -> Result<(u32, TakenIn)> {
    let beef_hex =
        beef_hex.ok_or_else(|| anyhow!("send {txid_hex}: no BEEF to keep the payment with"))?;
    let atomic = hex::decode(beef_hex)?;
    let tx = Beef::from_binary(&atomic)
        .ok()
        .and_then(|beef| {
            let id = Txid::from_hex(txid_hex).ok()?;
            beef.find_atomic_transaction(id).ok().flatten()
        })
        .ok_or_else(|| anyhow!("send {txid_hex}: the BEEF does not hold the transaction"))?;
    let vout = tx
        .outputs()
        .iter()
        .position(|o| {
            o.locking_script.to_binary() == to.locking_script && o.satoshis == Some(satoshis)
        })
        .and_then(|i| u32::try_from(i).ok())
        .ok_or_else(|| anyhow!("send {txid_hex}: no output pays this wallet's address"))?;
    let (_, anyone_pubkey) = bsv_sdk::wallet::KeyDeriver::anyone_key();
    let args = InternalizeActionArgs {
        tx: atomic,
        outputs: vec![InternalizeOutput {
            output_index: vout,
            protocol: "wallet payment".to_string(),
            payment_remittance: Some(WalletPayment {
                derivation_prefix: brc29::DEFAULT_DERIVATION_PREFIX.to_string(),
                derivation_suffix: brc29::DEFAULT_DERIVATION_SUFFIX.to_string(),
                sender_identity_key: anyone_pubkey.to_hex(),
            }),
            insertion_remittance: None,
        }],
        // The same words as the action's: the merge rewrites its description.
        description: description.to_string(),
        labels: None,
        seek_permission: None,
    };
    // Not screened (proof_length::screen_beef): a bundle this wallet built after its own post.
    match take_in(&ctx.wallet, ctx.wallet.storage(), args, "bsv-wallet-cli").await {
        Ok(TakenIn::Declined) => Err(anyhow!("the wallet did not accept its own payment")),
        Ok(taken) => Ok((vout, taken)),
        Err(e) => Err(anyhow!(e.to_string())),
    }
    .with_context(|| {
        format!(
            "send {txid_hex} is broadcast (do not send again), but its output to this \
             wallet was not kept; keep it with `bsv-wallet fund <BEEF> --vout {vout}`, \
             the BEEF being {beef_hex}"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bsv_wallet_toolbox::Chain;

    // Obviously-synthetic keys (0x01 x32, 0x02 x32), never anyone's wallet.
    fn root() -> PrivateKey {
        PrivateKey::from_hex(&"01".repeat(32)).unwrap()
    }
    fn stranger() -> PrivateKey {
        PrivateKey::from_hex(&"02".repeat(32)).unwrap()
    }

    /// The wallet's own BRC-29 address, on either chain's prefix, its
    /// identity key and its deposit key are each its own: the payment is
    /// kept, untagged, to the deposit script.
    #[test]
    fn own_address_and_own_keys_are_recognized_and_kept() {
        let root = root();
        let deposit = brc29::deposit_script(&root).unwrap();
        let (_, deposit_pub) = brc29::deposit_keypair(&root).unwrap();
        for to in [
            brc29::deposit_address(&root, Chain::Main).unwrap(),
            brc29::deposit_address(&root, Chain::Test).unwrap(),
            hex::encode(root.public_key().to_compressed()),
            hex::encode(root.public_key().to_compressed()).to_ascii_uppercase(),
            hex::encode(deposit_pub.to_compressed()),
        ] {
            let d = destination(&root, &to).unwrap();
            assert!(d.own, "{to} is this wallet's own");
            assert_eq!(d.locking_script, deposit, "{to} pays the deposit script");
            let out = payment_output(&d, 1_000);
            assert_eq!(out.tags, None, "{to}: a self-payment is never relinquished");
            assert_eq!(out.basket, None);
            assert_eq!(out.locking_script, deposit);
        }
    }

    /// Another wallet's BRC-29 address, and this wallet's identity key's own
    /// P2PKH address (not a BRC-29 derivation the wallet can sign for), are
    /// foreign: still tagged `relinquish`, as before #38.
    #[test]
    fn a_foreign_address_is_relinquished() {
        let root = root();
        for to in [
            brc29::deposit_address(&stranger(), Chain::Main).unwrap(),
            root.public_key().to_address(),
        ] {
            let d = destination(&root, &to).unwrap();
            assert!(!d.own, "{to} is not this wallet's deposit address");
            assert_eq!(
                payment_output(&d, 1_000).tags,
                Some(vec!["relinquish".to_string()])
            );
        }
    }

    /// A stranger's public key is refused by name: no output is built.
    #[test]
    fn a_foreign_key_is_refused() {
        let key = hex::encode(stranger().public_key().to_compressed());
        let e = destination(&root(), &key).unwrap_err().to_string();
        assert!(e.contains("neither") && e.contains(&key), "{e}");
    }
}

#[cfg(test)]
#[path = "send/genesis_tests.rs"]
pub(crate) mod genesis_tests;
