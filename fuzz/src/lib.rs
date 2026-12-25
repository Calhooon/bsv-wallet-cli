//! What the fuzz targets share: the transaction builders of the tree's
//! tests (`src/test_support/tx.rs`, by `#[path]`), the BEEF builders over
//! them, and the one step of a door that is written inline in the
//! toolbox's async `Wallet::internalize_action`, so a target cannot call it
//! without a wallet and a store; and each target's property (`props`),
//! which the package's `tests/fuzz_replay.rs` compiles from this file by
//! `#[path]` and replays on stable over the committed seeds (#396).
//!
//! The mirror names the lines it copies. It drifts when its source changes;
//! `docs/NIGHTLY.md` names it, and the cure is a function in the toolbox
//! the target calls. The CLI's own door mappings are functions the targets
//! call (`server::handlers::create_action_args`, `internalize_args`).
//!
//! The crate is its own workspace with its own `Cargo.lock`. Its bsv-rs and
//! toolbox pins are the root `Cargo.toml`'s, moved with them in every pin
//! PR and the lock regenerated; CI's `build` job checks every target
//! against the lock and its `locks` job holds the stack at the root lock's
//! versions (#301, `docs/NIGHTLY.md`).

use bsv_sdk::primitives::{PrivateKey, PublicKey};
use bsv_sdk::transaction::{Beef, MerklePath, Transaction};
use bsv_sdk::wallet::{Counterparty, InternalizeActionArgs, KeyDeriver, Protocol, SecurityLevel};

/// The tests' synthetic root key (0x01 x32), never anyone's wallet.
pub fn synthetic_root() -> PrivateKey {
    PrivateKey::from_bytes(&[1u8; 32]).expect("a key")
}

/// The tests' transaction builders (`p2pkh`, `raw_tx`, `txid_of`),
/// compiled here unchanged from the tree's own file.
#[path = "../../src/test_support/tx.rs"]
mod tx;
pub use tx::{p2pkh, raw_tx, txid_of};

/// Each target's property, the body its `fuzz_target!` calls.
pub mod props;

/// `raw` under a one-transaction block's path at `height`, as BEEF bytes.
pub fn proven_beef(raw: Vec<u8>, height: u32) -> Vec<u8> {
    let txid = txid_of(&raw);
    let mut beef = Beef::new();
    let bump = beef.merge_bump(MerklePath::from_coinbase_txid(
        txid.parse().unwrap(),
        height,
    ));
    beef.merge_raw_tx(raw, Some(bump))
        .expect("one transaction under its own path merges");
    beef.to_binary().expect("a one-entry BEEF writes")
}

/// `child` spending a proven `parent`, as `AtomicBEEF` bytes on `child`.
pub fn atomic_payment(parent: Vec<u8>, child: Vec<u8>) -> Vec<u8> {
    let parent_id = txid_of(&parent);
    let child_id = txid_of(&child);
    let mut beef = Beef::new();
    let bump = beef.merge_bump(MerklePath::from_coinbase_txid(
        parent_id.parse().unwrap(),
        900_000,
    ));
    beef.merge_raw_tx(parent, Some(bump))
        .expect("the parent under its own path merges");
    beef.merge_raw_tx(child, None).expect("the child merges");
    beef.to_binary_atomic(child_id.parse().unwrap())
        .expect("the child is in the BEEF")
}

/// The BRC-29 public key the wallet at `root` derives for a payment
/// (`prefix`, `suffix`) from `sender` (none: self).
pub fn brc29_key(
    root: &PrivateKey,
    prefix: &str,
    suffix: &str,
    sender: Option<&PublicKey>,
) -> Option<PublicKey> {
    let counterparty = match sender {
        Some(key) => Counterparty::Other(key.clone()),
        None => Counterparty::Self_,
    };
    KeyDeriver::new(Some(root.clone()))
        .derive_public_key(
            &Protocol::new(SecurityLevel::Counterparty, "3241645161d8"),
            &format!("{prefix} {suffix}"),
            &counterparty,
            true,
        )
        .ok()
}

/// The toolbox wallet's checks of an internalize before its store is
/// touched. Mirror of bsv-wallet-toolbox-rs 0.14.0-beta.1
/// `src/wallet/wallet.rs` `internalize_action` (the derivation checks, the
/// "death spiral prevention"; the lines unchanged from 0.13.0), with the
/// deriver at `root`. The copy's branch order and one binding's name
/// (`expected`) are clippy's pedantic lints', which the package's ratchet
/// counts here since `tests/fuzz_replay.rs` compiles this file (#396).
pub fn internalize_precheck(args: &InternalizeActionArgs, root: &PrivateKey) -> Result<(), String> {
    for output in &args.outputs {
        if let Some(ref payment) = output.payment_remittance {
            if payment.derivation_prefix.is_empty() || payment.derivation_suffix.is_empty() {
                return Err("empty derivation".to_string());
            }
        }
    }
    let deriver = KeyDeriver::new(Some(root.clone()));
    if let Ok(tx) = Transaction::from_beef(&args.tx, None) {
        for output in &args.outputs {
            if let Some(ref payment) = output.payment_remittance {
                let vout = output.output_index as usize;
                if vout >= tx.outputs().len() {
                    return Err("output_index past the outputs".to_string());
                }
                let script = tx.outputs()[vout].locking_script.as_script().to_binary();
                if script.len() == 25
                    && script[0] == 0x76
                    && script[1] == 0xa9
                    && script[2] == 0x14
                    && script[23] == 0x88
                    && script[24] == 0xac
                {
                    let counterparty = if payment.sender_identity_key.is_empty() {
                        Counterparty::Self_
                    } else {
                        Counterparty::Other(
                            PublicKey::from_hex(&payment.sender_identity_key)
                                .map_err(|e| format!("Invalid sender_identity_key: {e}"))?,
                        )
                    };
                    let protocol = Protocol::new(SecurityLevel::Counterparty, "3241645161d8");
                    let key_id = format!(
                        "{} {}",
                        payment.derivation_prefix, payment.derivation_suffix
                    );
                    let expected = deriver
                        .derive_public_key(&protocol, &key_id, &counterparty, true)
                        .map_err(|e| format!("BRC-29 key derivation failed: {e}"))?;
                    if expected.hash160()[..] != script[3..23] {
                        return Err(format!("Derivation mismatch for output {vout}"));
                    }
                }
            }
        }
    }
    Ok(())
}
