//! What a `sendWith` moves (#147), at the gate's own `create_action`: a coin
//! two open holds list, a scoped `allowPending` kept from the prepare to the
//! send, and the names the library is handed. Real SQLite and the toolbox's
//! mock services; nothing reaches the network.

use super::received_rule::{pay_signed, tracker_proves_received, wallet_with_received};
use super::{create_action, opts, AllowPending, CreateActionArgs, GateError, GateOptions, Wallet};
use crate::spend_gate::send_with::Named;
use crate::tracker_host::tests::header;
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::{
    CreateActionOptions, CreateActionResult, ReviewActionsRefusal, SendWithResult,
    SendWithResultStatus,
};
use bsv_sdk::Txid;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;
use bsv_wallet_toolbox::WriteOne;

type Mocked = Wallet<StorageSqlx, MockWalletServices>;

/// The payer's second call: `sendWith` `txid` and nothing else.
fn send_only(txid: &Txid) -> CreateActionArgs {
    let mut args = pay_signed(0, None);
    args.outputs = None;
    args.options = Some(CreateActionOptions {
        send_with: Some(vec![*txid]),
        accept_delayed_broadcast: Some(true),
        ..Default::default()
    });
    args
}

/// `args` under `gate`.
async fn act(
    wallet: &Mocked,
    args: CreateActionArgs,
    gate: &GateOptions,
) -> Result<CreateActionResult, GateError> {
    create_action(wallet, args, "gate.local", gate).await
}

/// A payment of `satoshis` prepared with `noSend` under `gate`.
async fn prepared(wallet: &Mocked, satoshis: u64, gate: &GateOptions) -> Txid {
    let made = act(wallet, pay_signed(satoshis, None), gate).await;
    made.expect("prepared").txid.expect("signed")
}

/// The word of the one payment a send names.
async fn sent(wallet: &Mocked, txid: &Txid, gate: &GateOptions) -> SendWithResultStatus {
    let made = act(wallet, send_only(txid), gate).await.expect("answered");
    let results = made.send_with_results.expect("results");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].txid, *txid);
    results[0].status
}

/// The coins a send of `txid` is refused for: (outpoint, reason).
async fn refused(wallet: &Mocked, txid: &Txid, gate: &GateOptions) -> Vec<(String, String)> {
    let GateError::Refused(refusal) = act(wallet, send_only(txid), gate)
        .await
        .expect_err("a held coin refuses the send")
    else {
        panic!("not the gate's refusal");
    };
    let coins = refusal.held.iter();
    coins
        .map(|c| (c.outpoint.clone(), c.reason.clone()))
        .collect()
}

/// An open hold of `holder` by `road` on the coin `coin`.0, opened at `at`.
async fn hold(wallet: &Mocked, holder: &str, road: &str, coin: &str, at: i64) {
    let storage = wallet.storage();
    crate::store::refusal_hold::ensure_schema(storage)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO refusal_holds (txid, opened_at, road, reason, held_inputs, held_satoshis) \
         VALUES (?1, ?2, ?3, 'a test', 1, 9000)",
        "INSERT INTO refusal_hold_inputs (txid, source_txid, vout, satoshis) \
         SELECT ?1, ?4, 0, 9000 WHERE ?2 > 0 AND ?3 <> ''",
    ] {
        sqlx::query(sql)
            .bind(holder)
            .bind(at)
            .bind(road)
            .bind(coin)
            .write_on(storage)
            .await
            .unwrap();
    }
}

/// A payment's own hold does not keep its coin from it, but another payment's
/// hold opened later on the same coin does: here the beaten hold of a payment
/// whose rival took the coin.
#[tokio::test]
async fn a_second_hold_on_the_coin_of_a_refused_payment_stops_its_send() {
    let (wallet, coins) = wallet_with_received(&PrivateKey::random(), &[9_000]).await;
    let word = opts(1, true).with_allow_received(true);
    let payment = prepared(&wallet, 1_000, &word).await;
    hold(&wallet, &payment.to_string(), "daemon", &coins[0], 100).await;
    let beaten = "7b".repeat(32);
    hold(&wallet, &beaten, "beaten", &coins[0], 200).await;

    let held = refused(&wallet, &payment, &word).await;
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].0, format!("{}.0", coins[0]));
    assert!(
        held[0].1.starts_with(&format!(
            "held: an input of payment {beaten}, or of one built on it;"
        )),
        "{held:?}"
    );

    sqlx::query("UPDATE refusal_holds SET ended_at = 300, ended_by = 'competitor' WHERE txid = ?")
        .bind(&beaten)
        .write_on(wallet.storage())
        .await
        .unwrap();
    let word = sent(&wallet, &payment, &word).await;
    assert_eq!(word, SendWithResultStatus::Sending, "its own hold alone");
}

/// A payment prepared under a word that named one received coin, over that
/// coin and another that was proven then and is not at the send: its own word
/// admits the first alone, so the send is refused for the second. The payment
/// over the named coin alone is sent with no word at the call.
#[tokio::test]
async fn a_send_admits_only_the_coins_the_prepare_named() {
    let (wallet, coins) = wallet_with_received(&PrivateKey::random(), &[9_000, 5_000]).await;
    let height = super::received_rule::TIP - 1;
    tracker_proves_received(&wallet, &coins[1], height).await;
    let scope = AllowPending::ReceivedOnly(vec![(coins[0].clone(), 0)]);
    let scoped = opts(1, true).with_allow_pending(scope);
    let payment = prepared(&wallet, 11_000, &scoped).await;

    // The second coin's block is replaced.
    let other = header(height, &"0d".repeat(32), 0);
    wallet.services().set_header_for_height(other);
    let no_word = opts(1, true);
    let held = refused(&wallet, &payment, &no_word).await;
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0].0, format!("{}.0", coins[1]));
    // The payment carries its word: naming the coin again names a spent one.
    let again = act(&wallet, send_only(&payment), &scoped).await;
    let again = again.expect_err("a spent coin").to_string();
    assert!(again.ends_with(&format!("spent by {payment}")), "{again}");
    // The call's own word for every received coin is the caller's to give.
    let word = opts(1, true).with_allow_received(true);
    let answered = sent(&wallet, &payment, &word).await;
    assert_eq!(answered, SendWithResultStatus::Sending);

    let (wallet, coins) = wallet_with_received(&PrivateKey::random(), &[9_000]).await;
    let scope = AllowPending::ReceivedOnly(vec![(coins[0].clone(), 0)]);
    let payment = prepared(&wallet, 1_000, &opts(1, true).with_allow_pending(scope)).await;
    let answered = sent(&wallet, &payment, &no_word).await;
    assert_eq!(answered, SendWithResultStatus::Sending);
}

/// At the default a payment is prepared over a received coin with no word, and
/// the library writes its own label. An action already prepared is sent as it
/// was built: `sendWith` alone sends it, with no word.
#[tokio::test]
async fn a_payment_prepared_with_no_word_at_the_default_is_sent_with_none() {
    let (wallet, _) = wallet_with_received(&PrivateKey::random(), &[9_000]).await;
    let no_word = opts(1, true);
    let payment = prepared(&wallet, 1_000, &no_word).await;
    let answered = sent(&wallet, &payment, &no_word).await;
    assert_eq!(answered, SendWithResultStatus::Sending);
}

/// The word an action's labels record is the word it was made under; a
/// caller's own copy of such a label is stripped, in any case or padding.
#[test]
fn an_actions_labels_keep_its_word() {
    let coins = vec![("ab".repeat(32), 0), ("cd".repeat(32), 7)];
    for word in [
        AllowPending::Off,
        AllowPending::Received,
        AllowPending::ReceivedOnly(coins),
    ] {
        let mut args = pay_signed(1, Some(vec!["mine".to_string()]));
        super::action_rule_labels(&mut args, &word);
        let labels = args.labels.unwrap();
        let read = AllowPending::of_labels(labels.iter().map(String::as_str));
        assert_eq!(read, word);
        let padded = labels.iter().map(|l| format!(" {}\t", l.to_uppercase()));
        let mut padded = Some(padded.collect());
        super::strip_rule_label(&mut padded);
        assert_eq!(padded.unwrap(), [" MINE\t"]);
    }
}

/// The library's word is the door's, one to one: none, the whole action's, or
/// one for each payment a scoped word names a coin of, and not the plain one.
#[test]
fn the_librarys_word_is_the_doors() {
    let [a, b] = ["ab".repeat(32), "cd".repeat(32)];
    let scoped = vec![(a.clone(), 0), (a.clone(), 3), (b.clone(), 7)];
    for (word, librarys) in [
        (AllowPending::Off, vec![]),
        (AllowPending::Received, vec!["underReceivedRule".into()]),
        (
            AllowPending::ReceivedOnly(scoped),
            vec![
                format!("underReceivedRule:{a}"),
                format!("underReceivedRule:{b}"),
            ],
        ),
    ] {
        let mut args = pay_signed(1, None);
        super::action_rule_labels(&mut args, &word);
        let mut labels = args.labels.unwrap_or_default();
        labels.retain(|label| label.starts_with("underReceivedRule"));
        assert_eq!(labels, librarys);
    }
}

/// The library's review-actions error names each payment as the caller did.
#[tokio::test]
async fn a_review_error_names_the_payments_as_the_caller_did() {
    let (wallet, _) = wallet_with_received(&PrivateKey::random(), &[]).await;
    let unknown: Txid = "5a".repeat(32).parse().unwrap();
    let coins = super::UserCoins::from_wallet(&wallet).await.unwrap();
    let gate = opts(1, true);
    let named = Named::of(coins, wallet.services(), &gate, &[unknown])
        .await
        .unwrap();
    let handed = named.handed();
    assert_ne!(handed, [unknown], "the library is handed another txid");
    let result = |txid| SendWithResult {
        txid,
        status: SendWithResultStatus::Failed,
    };
    let refusal = ReviewActionsRefusal::new(Vec::new());
    let refusal = refusal.with_send_with_results(vec![result(handed[0])]);
    let told = named.error(bsv_sdk::Error::WalletReviewActions(Box::new(refusal)));
    let bsv_sdk::Error::WalletReviewActions(told) = told else {
        panic!("the error's kind moved");
    };
    assert_eq!(told.send_with_results, [result(unknown)]);
}
