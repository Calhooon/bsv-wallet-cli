//! The toolbox's received-coin rule over coins its own `internalizeAction`
//! took in (purpose `receive`, the transaction `unproven`): the gate's
//! offer and the label `underReceivedRule` (#627, the port of the stable
//! line's 0.18.8).

use super::waiting::SETTING;
use super::{
    action_rules, assess, create_action, create_action_from, reference_string, AllowPending,
    CreateActionArgs, GateError, StorageSqlx, UserCoins, Wallet, RECEIVED_COIN_LABEL,
    RECEIVED_PENDING_LABEL, TOOLBOX_RECEIVED_LABEL,
};
use super::{labels_of, list_args, opts, pay, take_at, ReceivedTake, STORED_RECEIVED_LABEL};
use crate::tracker_host::tests::{header, header_with_hash};
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::transaction::MerklePath;
use bsv_sdk::wallet::{CreateActionOptions, WalletInterface};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use chrono::Utc;

/// The derivation of the received payments below.
const RECEIVED_PREFIX: &str = "cmVjZWl2ZWQtcHJlZml4";
const RECEIVED_SUFFIX: &str = "cmVjZWl2ZWQtc3VmZml4";
/// The header service's tip, and the storage's tracker's height.
pub(super) const TIP: u32 = 900_000;
/// The payments' parents' proof: after Genesis, at least 100 below the tip
/// (bsv-rs #734).
const PARENT_HEIGHT: u32 = 620_639;

/// A wallet payment to `root` of `satoshis` from a random sender, as an
/// `AtomicBEEF`: the parent whole beside its BUMP at [`PARENT_HEIGHT`] or, by
/// `seed`, a block or more after it (two parents share no block), its
/// output locked by `OP_1` so the toolbox's spend verifier passes the
/// payment's input (an empty unlocking script), and the payment itself
/// unproven. (BEEF, txid, the sender's key.)
pub(super) fn received_payment(
    root: &PrivateKey,
    seed: u8,
    satoshis: u64,
) -> (Vec<u8>, String, String) {
    use crate::test_support::{p2pkh, raw_tx, txid_of};
    use bsv_sdk::wallet::{Counterparty, KeyDeriver, Protocol, SecurityLevel};
    let sender = PrivateKey::random().public_key();
    let derived = KeyDeriver::new(Some(root.clone()))
        .derive_public_key(
            &Protocol::new(SecurityLevel::Counterparty, "3241645161d8"),
            &format!("{RECEIVED_PREFIX} {RECEIVED_SUFFIX}"),
            &Counterparty::Other(sender.clone()),
            true,
        )
        .unwrap();
    let parent = raw_tx(
        &[(&hex::encode([seed; 32]), 0)],
        &[(satoshis + 1_000, vec![0x51])],
    );
    let parent_txid = txid_of(&parent);
    let child = raw_tx(
        &[(&parent_txid, 0)],
        &[(satoshis, p2pkh(derived.hash160()))],
    );
    let txid = txid_of(&child);
    let mut beef = bsv_sdk::transaction::Beef::new();
    let bump = beef.merge_bump(MerklePath::from_coinbase_txid(
        parent_txid.parse().unwrap(),
        PARENT_HEIGHT + u32::from(seed - 0xe0),
    ));
    beef.merge_raw_tx(parent, Some(bump)).unwrap();
    beef.merge_raw_tx(child, None).unwrap();
    (
        beef.to_binary_atomic(txid.parse().unwrap()).unwrap(),
        txid,
        sender.to_hex(),
    )
}

/// `internalizeAction`'s arguments for the wallet payment `beef` from
/// `sender`, output 0 under the received payments' derivation.
pub(super) fn paid_to_us(beef: Vec<u8>, sender: String) -> bsv_sdk::wallet::InternalizeActionArgs {
    use bsv_sdk::wallet::{InternalizeActionArgs, InternalizeOutput, WalletPayment};
    InternalizeActionArgs {
        tx: beef,
        outputs: vec![InternalizeOutput {
            output_index: 0,
            protocol: "wallet payment".to_string(),
            payment_remittance: Some(WalletPayment {
                derivation_prefix: RECEIVED_PREFIX.to_string(),
                derivation_suffix: RECEIVED_SUFFIX.to_string(),
                sender_identity_key: sender,
            }),
            insertion_remittance: None,
        }],
        description: "a payment received".to_string(),
        labels: None,
        seek_permission: None,
    }
}

/// A wallet of `root` holding one received unproven payment per entry of
/// `amounts`, each taken in through the toolbox's own `internalizeAction`
/// (purpose `receive`, its transaction `unproven`), the mock's broadcasters
/// accepting each. The header service's tip is [`TIP`] and carries none of
/// them; the storage's proof gate is never raised (no monitor runs, as
/// under `serve`). The payments' txids, in order.
pub(super) async fn wallet_with_received(
    root: &PrivateKey,
    amounts: &[u64],
) -> (Wallet<StorageSqlx, MockWalletServices>, Vec<String>) {
    use crate::test_support::TestChainTracker;
    use bsv_wallet_toolbox::services::mock::{success_post_beef_result, MockResponse};
    let (storage, _, _) =
        crate::test_support::coins::storage_for(&root.public_key().to_hex()).await;
    let payments: Vec<_> = (0xe0..)
        .zip(amounts)
        .map(|(seed, s)| received_payment(root, seed, *s))
        .collect();
    let txids: Vec<String> = payments.iter().map(|p| p.1.clone()).collect();
    let refs: Vec<&str> = txids.iter().map(String::as_str).collect();
    storage
        .set_chain_tracker(std::sync::Arc::new(TestChainTracker::always_valid(TIP)))
        .await;
    let services = MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![success_post_beef_result(
            "arc", &refs,
        )]))
        .build();
    services.set_tip_header(header_with_hash(TIP, &"0e".repeat(32), 0));
    let wallet = Wallet::new(Some(root.clone()), storage, services)
        .await
        .unwrap();
    for (beef, _, sender) in payments {
        wallet
            .internalize_action(paid_to_us(beef, sender), Some("gate.local"))
            .await
            .unwrap();
    }
    for txid in &txids {
        let (purpose, status): (String, String) = sqlx::query_as(
            "SELECT o.purpose, t.status FROM outputs o JOIN transactions t \
             ON o.transaction_id = t.transaction_id WHERE o.txid = ? AND o.vout = 0",
        )
        .bind(txid)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap();
        assert_eq!((purpose.as_str(), status.as_str()), ("receive", "unproven"));
    }
    (wallet, txids)
}

/// A payment of `satoshis`, signed and not sent.
pub(super) fn pay_signed(satoshis: u64, labels: Option<Vec<String>>) -> CreateActionArgs {
    let mut args = pay(satoshis);
    args.labels = labels;
    args.options = Some(CreateActionOptions {
        sign_and_process: Some(true),
        no_send: Some(true),
        ..Default::default()
    });
    args
}

/// The action holding the received coin `txid:0`, if any.
pub(super) async fn spender_of(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    txid: &str,
) -> Option<i64> {
    sqlx::query_scalar("SELECT spent_by FROM outputs WHERE txid = ? AND vout = 0")
        .bind(txid)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap()
}

/// The tracker's own pass over the received payment `txid`: its proof at
/// `height` is asked for once its age is due and checks against the
/// header service's header; the wallet's storage is handed the proof and,
/// its proof gate never raised (no monitor ran, as under `serve`), defers
/// it. The tracker's row then holds a checked proof while the toolbox's
/// transaction stays `unproven`: the state the gate reads as mined.
pub(super) async fn tracker_proves_received(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    txid: &str,
    height: u32,
) {
    use crate::tracker_host::tests::{opts as tick_opts, path_of, proof_answer, FixedClock};
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(Some(path_of(txid, height))))
        .build();
    services.set_header_for_height(header(height, txid, 0));
    services.set_tip_header(header_with_hash(TIP, &"0e".repeat(32), 0));
    wallet
        .services()
        .set_header_for_height(header(height, txid, 0));
    // The broadcaster's acceptance of the payment, as the toolbox's
    // broadcast memory records it when `internalizeAction` posts it.
    wallet
        .storage()
        .record_broadcast_status(
            txid,
            "arcade",
            bsv_wallet_toolbox::BROADCAST_STATUS_ACCEPTED,
        )
        .await
        .unwrap();
    let now = Utc::now().timestamp().cast_unsigned();
    let mut mined = Vec::new();
    let mut stored = Vec::new();
    for at in [now, now + 601, now + 1_300] {
        let report =
            crate::tracker_host::tick(wallet.storage(), &services, &FixedClock(at), &tick_opts())
                .await
                .unwrap();
        mined.extend(report.mined);
        stored.extend(report.stored);
    }
    assert_eq!(
        mined,
        vec![txid.to_string()],
        "the tracker checked the proof"
    );
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert!(
        stored[0].contains("DeferredAboveProcessedHeight"),
        "{stored:?}"
    );
    let (status, proven): (String, Option<i64>) =
        sqlx::query_as("SELECT status, proven_tx_id FROM transactions WHERE txid = ?")
            .bind(txid)
            .fetch_one(wallet.storage().pool())
            .await
            .unwrap();
    assert_eq!((status.as_str(), proven), ("unproven", None));
}

/// The wallet library completes the transaction of the received payment
/// `txid`: its proof gate raised to the block one under the tip and the proof
/// stored, as its own tasks do under `serve` and `daemon`.
pub(super) async fn the_library_completes(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    txid: &str,
) {
    use bsv_wallet_toolbox::MonitorStorage;
    let mut tracker = crate::test_support::TestChainTracker::new(TIP);
    tracker.add_root(TIP - 1, txid.to_string());
    let storage = wallet.storage();
    storage
        .set_chain_tracker(std::sync::Arc::new(tracker))
        .await;
    storage
        .set_max_acceptable_proof_height(TIP - 1)
        .await
        .unwrap();
    let path = MerklePath::from_coinbase_txid(txid.parse().unwrap(), TIP - 1);
    let outcome = storage
        .ingest_merkle_proof(
            txid,
            &path.to_binary().unwrap(),
            TIP - 1,
            &crate::test_support::fixture_txid(0xbb),
            Some(txid),
        )
        .await
        .unwrap();
    assert!(
        format!("{outcome:?}").starts_with("Ingested"),
        "{outcome:?}"
    );
    let status: String = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(status, "completed");
}

/// The labels stored on the action `txid`, sorted.
async fn labels_of_txid(storage: &StorageSqlx, txid: &str) -> Vec<String> {
    let reference: String = sqlx::query_scalar("SELECT reference FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    labels_of(storage, &reference).await
}

/// The coin `coin:0` is spent, and the action `txid` carries `labels` (as
/// stored, sorted).
async fn assert_spent(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    coin: &str,
    txid: &str,
    labels: &[&str],
) {
    assert!(
        spender_of(wallet, coin).await.is_some(),
        "the coin is spent"
    );
    assert_eq!(labels_of_txid(wallet.storage(), txid).await, labels);
}

/// A wallet holding one received unproven payment of 9,000, and its txid.
async fn one_received() -> (Wallet<StorageSqlx, MockWalletServices>, String) {
    let (wallet, mut txids) = wallet_with_received(&PrivateKey::random(), &[9_000]).await;
    (wallet, txids.remove(0))
}

/// [`one_received`], its coin read as mined by the tracker's own pass while
/// the toolbox holds its transaction `unproven`.
async fn one_read_as_mined() -> (Wallet<StorageSqlx, MockWalletServices>, String) {
    let (wallet, received) = one_received().await;
    tracker_proves_received(&wallet, &received, TIP - 1).await;
    (wallet, received)
}

/// A gated payment of 1,000 with `labels`, signed and not sent, under
/// `gate`: the signed action's txid, or the gate's error.
async fn spend(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    labels: &[&str],
    gate: &super::GateOptions,
) -> Result<String, GateError> {
    let labels = (!labels.is_empty()).then(|| labels.iter().map(ToString::to_string).collect());
    let made = create_action(wallet, pay_signed(1_000, labels), "gate.local", gate).await?;
    assert!(made.tx.is_some(), "the spend signs");
    Ok(made.txid.expect("signed").to_string())
}

/// The gate's options with no word, and under the plain word.
pub(super) fn no_word() -> super::GateOptions {
    opts(1, true)
}
pub(super) fn word() -> super::GateOptions {
    opts(1, true).with_allow_received(true)
}

/// The opening line of the refusal with no word over a wallet whose one
/// coin is a received unproven payment of 9,000 (a line per held coin
/// follows): the gate's own answer, unchanged by #627.
const NO_WORD_REFUSAL: &str = "Insufficient funds: no offerable coin covers the action (Insufficient funds: need 1005, have 0; 0 sats offered, 1 coin(s) held back)";

fn assert_no_word_refusal(err: GateError, txid: &str) {
    let GateError::Refused(refusal) = err else {
        panic!("not the gate's refusal: {err}");
    };
    assert_eq!(refusal.code(), "INSUFFICIENT_FUNDS");
    let message = refusal.to_string();
    assert_eq!(message.lines().next(), Some(NO_WORD_REFUSAL), "{message}");
    assert_eq!(message.lines().count(), 2, "{message}");
    assert_eq!(refusal.offered_satoshis, 0);
    assert_eq!(refusal.held.len(), 1);
    assert!(refusal.held[0].outpoint.starts_with(txid));
    assert_eq!(refusal.held[0].reason, SETTING);
}

/// The listing a caller of the served `/listActions` sees of the actions
/// labelled `underReceivedRule`, with `includeLabels` (`handlers::
/// list_actions`, `with_rules`): one action, `txid`, its `underRule` and
/// its labels sorted.
async fn assert_listed(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    txid: &str,
    under_rule: Option<&str>,
    labels: &[&str],
) {
    let mut args = list_args();
    args.labels = vec![TOOLBOX_RECEIVED_LABEL.to_string()];
    args.include_labels = Some(true);
    let list = wallet.list_actions(args, Some("gate.local")).await.unwrap();
    let coins = UserCoins::from_wallet(wallet).await.unwrap();
    let rules = action_rules(wallet.storage(), coins.user_id())
        .await
        .unwrap();
    let shown = crate::server::handlers::with_rules(serde_json::to_value(&list).unwrap(), &rules);
    let actions = shown["actions"].as_array().unwrap();
    assert_eq!(actions.len(), 1, "{shown}");
    assert_eq!(actions[0]["txid"], txid);
    assert_eq!(
        actions[0].get("underRule").and_then(|r| r.as_str()),
        under_rule,
        "{shown}"
    );
    let mut shown_labels: Vec<String> =
        serde_json::from_value(actions[0]["labels"].clone()).unwrap();
    shown_labels.sort();
    assert_eq!(shown_labels, labels);
}

/// #627, the test that decides: a received coin the gate admits WITHOUT
/// the caller's word, because the tracker's row holds a checked proof at
/// depth (the tracker's own pass, its proof handed to the storage and
/// deferred), while the toolbox's own record of the transaction is not yet
/// `completed`. A plain spend with no `allowPending`. The gate adds no label:
/// at the default the library spends the coin on a node's word, and writes
/// its own label on the action (#746).
#[tokio::test]
async fn a_received_coin_the_gate_reads_as_mined_with_no_word() {
    let (wallet, received) = one_read_as_mined().await;
    let coins = UserCoins::from_wallet(&wallet).await.unwrap();
    let read = assess(coins, wallet.services(), &no_word(), None)
        .await
        .unwrap();
    assert_eq!(read.offered.len(), 1, "the gate offers it with no word");
    assert!(read.held.is_empty());

    let txid = spend(&wallet, &[], &no_word())
        .await
        .expect("the offered coin is selected");
    // The toolbox's label alone: no word was given, so no record of one.
    assert_spent(&wallet, &received, &txid, &[STORED_RECEIVED_LABEL]).await;
}

/// The same road on the `--from` door (`create_action_from`, CLI #313),
/// which hands its offer to the toolbox on its own: the named received
/// coin, read as mined with no word, is spent and its action carries the
/// toolbox's label alone.
#[tokio::test]
async fn the_from_door_carries_the_toolbox_label_alone_for_a_coin_read_as_mined() {
    let (wallet, received) = one_read_as_mined().await;
    let made = create_action_from(
        &wallet,
        pay_signed(1_000, Some(vec!["mine".to_string()])),
        "gate.local",
        &no_word(),
        &[(received.clone(), 0)],
    )
    .await
    .expect("the named coin is spent");
    let txid = made.txid.expect("signed").to_string();
    assert_spent(&wallet, &received, &txid, &["mine", STORED_RECEIVED_LABEL]).await;
}

/// At `nodeCounted`, under the door's word the gate offers a received unproven coin and
/// passes the toolbox's label beside its own, so the coin is selected and
/// the spend signs; with no word the toolbox passes the coin over, the
/// refusal lists it, and it stays spendable and unreserved. The gate's offer alone, without
/// the toolbox's label, is refused by the toolbox.
#[tokio::test]
async fn under_the_word_a_received_coin_is_selected_and_the_spend_signs() {
    let (wallet, received) = one_received().await;
    take_at(wallet.storage(), ReceivedTake::NodeCounted).await;
    let err = spend(&wallet, &[], &no_word())
        .await
        .expect_err("passed over with no word");
    assert_no_word_refusal(err, &received);
    assert_eq!(spender_of(&wallet, &received).await, None);

    // The gate's offer of the coin without the toolbox's label: passed over.
    let coins = UserCoins::from_wallet(&wallet).await.unwrap();
    let offered = assess(coins, wallet.services(), &word(), None)
        .await
        .unwrap();
    assert_eq!(offered.offered.len(), 1);
    let bare = wallet
        .create_action_offering(
            pay_signed(1_000, Some(vec![RECEIVED_PENDING_LABEL.to_string()])),
            Some("gate.local"),
            &offered.offer(),
            &[],
        )
        .await
        .expect_err("the toolbox passes the coin over without its label");
    let bsv_sdk::Error::WalletRefusal { class, message } = &bare else {
        panic!("not the toolbox's typed refusal: {bare:?}");
    };
    assert_eq!(*class, bsv_sdk::WalletRefusalClass::InsufficientFunds);
    assert_eq!(message, "Insufficient funds: need 1005, have 0");
    assert_eq!(spender_of(&wallet, &received).await, None);

    let txid = spend(&wallet, &["mine"], &word())
        .await
        .expect("selected under the word");
    assert_spent(
        &wallet,
        &received,
        &txid,
        &["mine", RECEIVED_PENDING_LABEL, STORED_RECEIVED_LABEL],
    )
    .await;
}

/// The scoped word over two received unproven coins the toolbox took in:
/// only the named coin is offered and selected; the other, held "not
/// named", stays unspent; a payment the named coin cannot cover is the
/// gate's refusal with the other listed as not named. The named coin is
/// the larger (9,000 beside 5,000): the toolbox prefers the amount nearest
/// the target, so were both offered the 1,000 spend would take the other;
/// the other left unspent shows the offer bounds the selection.
#[tokio::test]
async fn under_the_scoped_word_only_the_named_received_coin_is_selected() {
    let (wallet, txids) = wallet_with_received(&PrivateKey::random(), &[9_000, 5_000]).await;
    let (named, other) = (&txids[0], &txids[1]);
    let scoped = no_word().with_allow_pending(AllowPending::ReceivedOnly(vec![(named.clone(), 0)]));

    let err = create_action(&wallet, pay_signed(11_000, None), "gate.local", &scoped)
        .await
        .expect_err("the named coin alone does not cover 11,000");
    let GateError::Refused(refusal) = err else {
        panic!("not the gate's refusal: {err}");
    };
    assert_eq!(refusal.code(), "INSUFFICIENT_FUNDS");
    assert_eq!(refusal.offered_satoshis, 9_000);
    let held = refusal
        .held
        .iter()
        .find(|c| c.outpoint.starts_with(other.as_str()))
        .unwrap();
    assert_eq!(
        held.reason,
        "depth 1: 0 blocks; received, no proof; not named under allowPending: received"
    );

    let txid = spend(&wallet, &[], &scoped)
        .await
        .expect("the named coin funds it");
    assert_eq!(spender_of(&wallet, other).await, None);
    let coin = format!("{RECEIVED_COIN_LABEL}:{named}.0");
    assert_spent(
        &wallet,
        named,
        &txid,
        &[
            RECEIVED_PENDING_LABEL,
            &coin,
            STORED_RECEIVED_LABEL,
            &format!("{STORED_RECEIVED_LABEL}:{named}"),
        ],
    )
    .await;
}

/// A caller's own `underReceivedRule`, in spellings the toolbox reads as
/// the rule, without the door's word, over a received unproven coin: the
/// labels are stripped before the door, the coin is not offered, and the
/// answer is the one with no label. Under the word the label is the
/// gate's, written once.
#[tokio::test]
async fn a_callers_own_received_rule_label_does_not_get_the_coin() {
    let (wallet, received) = one_received().await;
    take_at(wallet.storage(), ReceivedTake::NodeCounted).await;
    let for_this_payment = format!("underReceivedRule:{received}");
    let padded = format!(" UnderReceivedRule:{}\t", received.to_uppercase());
    let forged = [
        &for_this_payment,
        &padded,
        "underReceivedRule:xyz",
        "underReceivedRule:",
        TOOLBOX_RECEIVED_LABEL,
        "underreceivedrule",
        "UNDERRECEIVEDRULE",
        " underReceivedRule\t",
        "\u{feff}underReceivedRule\n",
    ];
    let err = spend(&wallet, &forged, &no_word())
        .await
        .expect_err("a caller's label grants nothing");
    assert_no_word_refusal(err, &received);
    assert_eq!(spender_of(&wallet, &received).await, None);

    let txid = spend(&wallet, &forged, &word())
        .await
        .expect("under the word");
    assert_eq!(
        labels_of_txid(wallet.storage(), &txid).await,
        vec![RECEIVED_PENDING_LABEL, STORED_RECEIVED_LABEL]
    );
}

/// The same spend as the test that decides, once the toolbox has completed
/// the coin's transaction (its proof gate raised and the proof stored, as
/// the monitor does under `daemon`): the toolbox selects the coin without
/// its label, and the action carries the caller's label alone.
#[tokio::test]
async fn a_received_coin_the_toolbox_completed_is_spent_with_no_label() {
    let (wallet, received) = one_read_as_mined().await;
    the_library_completes(&wallet, &received).await;

    let txid = spend(&wallet, &["mine"], &no_word())
        .await
        .expect("a completed received coin is selected as before");
    assert_spent(&wallet, &received, &txid, &["mine"]).await;
}

/// An offer that holds no received coin the toolbox has not completed
/// but one left to its rule carries no label: a mined coin is offered and
/// funds the spend, and the library passes over the received unproven coin
/// beside it.
#[tokio::test]
async fn an_offer_with_no_received_unproven_coin_carries_no_label() {
    let (wallet, received) = one_received().await;
    let coins = UserCoins::from_wallet(&wallet).await.unwrap();
    let storage = wallet.storage();
    let basket = storage
        .find_or_create_default_basket(coins.user_id())
        .await
        .unwrap()
        .basket_id;
    let owner = (coins.user_id(), basket);
    let (mined, mined_id) =
        crate::test_support::coins::mined_coin(storage, owner, 0xa5, 20_000, TIP - 50).await;
    wallet
        .services()
        .set_header_for_height(header(TIP - 50, &mined, 0));

    let read = assess(coins, wallet.services(), &no_word(), None)
        .await
        .unwrap();
    assert_eq!(read.offer(), vec![mined_id]);
    let left: Vec<_> = read.unproven.iter().map(|c| &c.outpoint).collect();
    assert_eq!(left, [&format!("{received}.0")], "left to the library");

    // A template: the mined coin's lock is no key of this wallet's.
    let mut args = pay(1_000);
    args.options = Some(CreateActionOptions {
        sign_and_process: Some(false),
        ..Default::default()
    });
    let made = create_action(&wallet, args, "gate.local", &no_word())
        .await
        .expect("the mined coin funds it");
    let reference = reference_string(&made.signable_transaction.expect("a template").reference);
    assert_eq!(spender_of(&wallet, &received).await, None);
    assert!(labels_of(storage, &reference).await.is_empty());
}

/// Under the word, a received coin the gate reads as mined is spent with
/// the word's two labels, the toolbox's written once.
#[tokio::test]
async fn under_the_word_a_received_coin_read_as_mined_carries_the_label_once() {
    let (wallet, _) = one_read_as_mined().await;
    let txid = spend(&wallet, &[], &word()).await.unwrap();
    assert_eq!(
        labels_of_txid(wallet.storage(), &txid).await,
        vec![RECEIVED_PENDING_LABEL, STORED_RECEIVED_LABEL]
    );
}

/// What a caller of `listActions` sees of an action made under the word:
/// with `includeLabels` both labels the gate passed beside the caller's,
/// and `underRule` `received-pending`.
#[tokio::test]
async fn a_served_listing_shows_the_received_rule_label_under_the_word() {
    let (wallet, _) = one_received().await;
    let txid = spend(&wallet, &["mine"], &word()).await.unwrap();
    let labels = ["mine", RECEIVED_PENDING_LABEL, STORED_RECEIVED_LABEL];
    assert_listed(&wallet, &txid, Some("received-pending"), &labels).await;
}

/// What a caller of `listActions` sees of the decided spend, made with no
/// word: with `includeLabels` the toolbox's label alone beside the
/// caller's, and no `underRule` (the caller asked for no rule).
#[tokio::test]
async fn a_served_listing_shows_the_toolbox_label_alone_with_no_word() {
    let (wallet, _) = one_read_as_mined().await;
    let txid = spend(&wallet, &["mine"], &no_word()).await.unwrap();
    assert_listed(&wallet, &txid, None, &["mine", STORED_RECEIVED_LABEL]).await;
}

/// At `nodeCounted`, beside a coin the tracker reads as mined, an unproven one
/// is neither picked nor taken by name; and the mined one waits too, until the
/// library has completed its transaction (#746).
#[tokio::test]
async fn a_coin_read_as_mined_waits_for_the_library_and_reaches_no_other() {
    let (wallet, txids) = wallet_with_received(&PrivateKey::random(), &[9_000, 5_000]).await;
    take_at(wallet.storage(), ReceivedTake::NodeCounted).await;
    let (mined, unproven) = (&txids[0], &txids[1]);
    tracker_proves_received(&wallet, mined, TIP - 1).await;

    let both = [(mined.clone(), 0), (unproven.clone(), 0)];
    for named in [&both[..1], &both[1..], &both[..]] {
        let args = pay_signed(1_000, None);
        let err = create_action_from(&wallet, args, "gate.local", &no_word(), named).await;
        let err = err.expect_err("the library refuses it").to_string();
        assert!(
            err.contains("the action does not name underReceivedRule"),
            "{err}"
        );
    }
    let err = spend(&wallet, &[], &no_word()).await;
    let Err(GateError::Refused(refusal)) = err else {
        panic!("not a shortfall: {err:?}");
    };
    // The one the gate offered is told too: the library passed it over.
    let told = |word: &str, txid: &str| (word.to_string(), format!("{txid}.0"), SETTING);
    let held = refusal.held.iter();
    let held: Vec<_> = held
        .map(|c| (c.word.clone(), c.outpoint.clone(), c.reason.as_str()))
        .collect();
    assert_eq!(held, [told("seen", unproven), told("unproven", mined)]);

    the_library_completes(&wallet, mined).await;
    let txid = spend(&wallet, &[], &no_word()).await.expect("covered");
    assert_spent(&wallet, mined, &txid, &[]).await;
    assert_eq!(spender_of(&wallet, unproven).await, None);
}
