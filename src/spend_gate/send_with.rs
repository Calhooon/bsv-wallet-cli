//! The payments a `sendWith` names (#147). A payment prepared with `noSend`
//! passed the gate when it was made; it is handed to a broadcaster only by a
//! later call that names it, and what the gate knew may have changed since
//! (a coin frozen, its creator's block replaced, its lineage dead). So the
//! coins of each named payment are judged again before the send, as inputs a
//! caller names are ([`super::assess_named`]), at both doors that send:
//! `createAction` ([`super::create_action`]) and `signAction`
//! ([`admit_named`]). One coin held refuses the whole call: nothing is
//! built, signed or sent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bsv_sdk::wallet::{CreateActionArgs, CreateActionResult, SendWithResult, SendWithResultStatus};
use bsv_sdk::Txid;
use bsv_wallet_toolbox::{StorageSqlx, Wallet, WalletServices};

use crate::store::send_with::{unsent, Unsent};

use super::from::reject_held;
use super::{
    assess_named, named_refusal, AllowPending, GateError, GateOptions, NamedInput, UserCoins,
};

/// The action that already spends a coin, when the coin is judged for that
/// action's own send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Spender {
    pub(super) id: i64,
    pub(super) txid: String,
}

/// The txids `args` names in `sendWith`.
#[must_use]
pub fn named_in(args: &CreateActionArgs) -> &[Txid] {
    args.options
        .as_ref()
        .and_then(|o| o.send_with.as_deref())
        .unwrap_or_default()
}

/// Whether `args` only sends: a `sendWith` with no input and no output. The
/// library builds no transaction for it.
#[must_use]
pub fn only_sends(args: &CreateActionArgs) -> bool {
    !named_in(args).is_empty()
        && args.inputs.iter().flatten().next().is_none()
        && args.outputs.iter().flatten().next().is_none()
}

/// Judge every coin the payments `named` spend, before they are sent. A coin
/// is not held for being spent by its own payment; every other hold stands.
/// A received coin of a payment made under `allowPending: received` is
/// judged under that word, which the payment carries.
///
/// # Errors
///
/// [`GateError::Refused`] listing the coins held; [`GateError::Scope`] for a
/// payment whose stored bytes are not its transaction's; a store fault.
pub async fn admit_named<V: WalletServices + ?Sized>(
    coins: UserCoins<'_>,
    services: &V,
    opts: &GateOptions,
    named: &[Txid],
) -> Result<(), GateError> {
    if named.is_empty() {
        return Ok(());
    }
    // The coins judged under the call's own word, and under the payments'.
    let (mut plain, mut received) = (Vec::new(), Vec::new());
    let named: Vec<String> = named.iter().map(Txid::to_string).collect();
    let payments = unsent(coins.storage.pool(), coins.user_id, &named)
        .await
        .map_err(|e| GateError::Gate(e.into()))?;
    for payment in payments {
        let Unsent {
            id,
            txid,
            raw_tx,
            received: under_received,
        } = payment;
        let own = raw_tx
            .as_deref()
            .and_then(|raw| crate::respend::own_transaction(raw, &txid))
            .and_then(|tx| crate::respend::outpoints(&tx).ok())
            .ok_or_else(|| {
                GateError::Scope(named_refusal(
                    "sendWith",
                    &txid,
                    "a payment this wallet can send",
                    "its stored bytes are not that transaction",
                ))
            })?;
        let spender = Spender { id, txid };
        let inputs = own
            .into_iter()
            .map(|outpoint| NamedInput::of_payment(outpoint, spender.clone()));
        if under_received {
            received.extend(inputs);
        } else {
            plain.extend(inputs);
        }
    }
    let under_the_word = opts.clone().with_allow_pending(AllowPending::Received);
    let mut held = Vec::new();
    for (inputs, opts) in [(plain, opts), (received, &under_the_word)] {
        if !inputs.is_empty() {
            held.extend(assess_named(coins, services, opts, &inputs, &[], true).await?);
        }
    }
    reject_held(held)
}

/// A call that only sends, its payments already admitted. The offer is
/// empty, so it can never build a transaction from this wallet's coins.
pub(super) async fn send<V: WalletServices + Send + Sync + 'static>(
    wallet: &Wallet<StorageSqlx, V>,
    args: CreateActionArgs,
    originator: &str,
) -> Result<CreateActionResult, GateError> {
    wallet
        .create_action_offering(args, Some(originator), &[], &[])
        .await
        .map_err(GateError::Wallet)
}

/// The tracker's word of each payment a broadcaster took: heard at once, as
/// a new action's is. Any other result writes nothing: a txid answered
/// `failed` may be no payment of this wallet.
pub async fn taken(storage: &StorageSqlx, results: Option<&[SendWithResult]>) {
    for sent in results.unwrap_or_default() {
        if matches!(sent.status, SendWithResultStatus::Unproven) {
            crate::tracker_host::signed_word(storage, &sent.txid.to_string()).await;
        }
    }
}

/// How long an unsigned action keeps its `sendWith`: the library's own
/// lifetime of a pending action.
const DEFERRED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// What an unsigned action's `createAction` named in `sendWith`, by the
/// action's reference. The library keeps the list and sends it when
/// `signAction` names none of its own, so the gate must know it there. Held
/// in memory, as the library holds the pending action itself.
#[derive(Clone, Default)]
pub struct Deferred(Arc<Mutex<DeferredNames>>);

/// When an action was built, and what it named, by its reference.
type DeferredNames = HashMap<String, (Instant, Vec<Txid>)>;

impl Deferred {
    /// Keep `named` for `reference`, and drop what has expired.
    pub fn keep(&self, reference: String, named: Vec<Txid>) {
        if named.is_empty() {
            return;
        }
        let mut kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|_, (since, _)| since.elapsed() < DEFERRED_FOR);
        kept.insert(reference, (Instant::now(), named));
    }

    /// What `reference`'s `createAction` named.
    #[must_use]
    pub fn of(&self, reference: &str) -> Vec<Txid> {
        let kept = self.0.lock().unwrap_or_else(|e| e.into_inner());
        kept.get(reference)
            .map(|(_, named)| named.clone())
            .unwrap_or_default()
    }

    /// The action is signed.
    pub fn forget(&self, reference: &str) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(reference);
    }
}
