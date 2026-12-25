//! The payments a `sendWith` names (#147). A payment prepared with `noSend`
//! passed the gate when it was made; it is handed to a broadcaster only by a
//! later call that names it, and what the gate knew may have changed since
//! (a coin frozen, its creator's block replaced, its lineage dead). So the
//! coins of each named payment are judged again before the send, as inputs a
//! caller names are ([`super::assess_named`]), at both doors that send:
//! `createAction` ([`super::create_action`]) and `signAction`
//! ([`Named::admit`]). One coin held refuses the whole call: nothing is
//! built, signed or sent.
//!
//! At the served doors a payment is sent by the origin that prepared it
//! alone ([`Sender`]). To any other caller it is a txid this wallet does not know,
//! in the answer and in what it leaves behind: the wallet library is handed
//! an unknown txid in its place ([`stand_in`]) and the answer names it as the
//! caller did, so there is no second road for the two to differ on.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bsv_sdk::primitives::hash::sha256d;
use bsv_sdk::wallet::{CreateActionArgs, CreateActionResult, SendWithResult, SendWithResultStatus};
use bsv_sdk::Txid;
use bsv_wallet_toolbox::{StorageSqlx, Wallet, WalletServices};

use crate::store::origin_grants::prepared_by;
use crate::store::send_with::{sendable, unsent, Unsent};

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

/// Who asks for a send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Sender {
    /// The owner: a command, never a served call. No command prepares a
    /// payment with `noSend` or names a `sendWith` today.
    #[default]
    Owner,
    /// An origin, by its originator: it sends what it prepared.
    Origin(String),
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

/// The txid the library is handed for `txid`, which it may not send: no
/// transaction hashes to it, so no wallet holds it. The same for the same
/// txid, so one named twice is refused as it would be.
fn stand_in(txid: &Txid) -> Txid {
    let tagged = [b"sendWith: not to be sent".as_slice(), txid.as_wire_bytes()].concat();
    Txid::from_wire_bytes(sha256d(&tagged))
}

/// The payments a call's `sendWith` names, admitted: each as the caller named
/// it, with the txid the library is handed for it.
#[derive(Debug, Default)]
pub struct Named(Vec<(Txid, Txid)>);

impl Named {
    /// [`Self::of`] the payments `args` names.
    ///
    /// # Errors
    ///
    /// As [`Self::of`].
    pub(super) async fn admit<V: WalletServices + ?Sized>(
        coins: UserCoins<'_>,
        services: &V,
        opts: &GateOptions,
        args: &CreateActionArgs,
    ) -> Result<Self, GateError> {
        Self::of(coins, services, opts, named_in(args)).await
    }

    /// The payments `named`: those `opts.sender` may send have their coins
    /// judged; every other is a [`stand_in`].
    ///
    /// # Errors
    ///
    /// [`GateError::Refused`] listing the coins held; [`GateError::Scope`]
    /// for a payment whose stored bytes are not its transaction's; a store
    /// fault.
    pub async fn of<V: WalletServices + ?Sized>(
        coins: UserCoins<'_>,
        services: &V,
        opts: &GateOptions,
        named: &[Txid],
    ) -> Result<Self, GateError> {
        if named.is_empty() {
            return Ok(Self::default());
        }
        let texts: Vec<String> = named.iter().map(Txid::to_string).collect();
        let mut may = sendable(coins.storage.pool(), coins.user_id, &texts)
            .await
            .map_err(|e| GateError::Gate(e.into()))?;
        if let Sender::Origin(originator) = &opts.sender {
            let its = prepared_by(coins.storage, originator, &texts).await;
            let its = its.map_err(GateError::Gate)?;
            may.retain(|txid| its.contains(txid));
        }
        judge(coins, services, opts, &may).await?;
        let handed = |txid: &Txid| {
            if may.contains(&txid.to_string()) {
                *txid
            } else {
                stand_in(txid)
            }
        };
        Ok(Self(
            named.iter().map(|txid| (*txid, handed(txid))).collect(),
        ))
    }

    /// The txids the library is handed, in the caller's order.
    #[must_use]
    pub fn handed(&self) -> Vec<Txid> {
        self.0.iter().map(|(_, handed)| *handed).collect()
    }

    /// `args` naming what the library is handed.
    pub(super) fn give_to(&self, args: &mut CreateActionArgs) {
        if let (false, Some(options)) = (self.0.is_empty(), args.options.as_mut()) {
            options.send_with = Some(self.handed());
        }
    }

    /// `results` naming each payment as the caller did.
    fn name_back(&self, results: &mut [SendWithResult]) {
        for sent in results {
            if let Some((asked, _)) = self.0.iter().find(|(_, handed)| *handed == sent.txid) {
                sent.txid = *asked;
            }
        }
    }

    /// The results of a call that sent these, for its caller, after the
    /// tracker heard them ([`taken`]).
    pub async fn sent(&self, storage: &StorageSqlx, results: Option<&mut Vec<SendWithResult>>) {
        if let (false, Some(results)) = (self.0.is_empty(), results) {
            taken(storage, results).await;
            self.name_back(results);
        }
    }

    /// The library's error, naming each payment as the caller did.
    #[must_use]
    pub fn error(&self, mut e: bsv_sdk::Error) -> bsv_sdk::Error {
        if let bsv_sdk::Error::WalletReviewActions(review) = &mut e {
            self.name_back(&mut review.send_with_results);
        }
        e
    }

    /// The library's answer, as [`Self::sent`] and [`Self::error`] give it.
    pub(super) async fn answer(
        &self,
        storage: &StorageSqlx,
        made: Result<CreateActionResult, GateError>,
    ) -> Result<CreateActionResult, GateError> {
        match made {
            Ok(mut made) => {
                self.sent(storage, made.send_with_results.as_mut()).await;
                Ok(made)
            }
            Err(GateError::Wallet(e)) => Err(GateError::Wallet(self.error(e))),
            Err(e) => Err(e),
        }
    }
}

/// Judge every coin the payments `named` spend, before they are sent. A coin
/// is not held for being spent by its own payment; every other hold stands. A
/// received coin is judged under the call's own `allowPending` and the one
/// its payment was made under, which the payment carries.
async fn judge<V: WalletServices + ?Sized>(
    coins: UserCoins<'_>,
    services: &V,
    opts: &GateOptions,
    named: &HashSet<String>,
) -> Result<(), GateError> {
    // The coins, by the word they are judged under.
    let mut under: Vec<(AllowPending, Vec<NamedInput<'_>>)> = Vec::new();
    let named: Vec<String> = named.iter().cloned().collect();
    let payments = unsent(coins.storage.pool(), coins.user_id, &named)
        .await
        .map_err(|e| GateError::Gate(e.into()))?;
    for payment in payments {
        let Unsent {
            id,
            txid,
            raw_tx,
            allow_pending,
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
        let word = allow_pending.and(&opts.allow_pending);
        match under.iter_mut().find(|(w, _)| *w == word) {
            Some((_, judged)) => judged.extend(inputs),
            None => under.push((word, inputs.collect())),
        }
    }
    let mut held = Vec::new();
    for (word, inputs) in under {
        let opts = opts.clone().with_allow_pending(word);
        held.extend(assess_named(coins, services, &opts, &inputs, &[], true).await?);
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
async fn taken(storage: &StorageSqlx, results: &[SendWithResult]) {
    for sent in results {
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
