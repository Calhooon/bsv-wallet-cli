//! A received coin R1 the tracker reads as mined while the wallet library has
//! not completed its transaction yet, beside a coin that waits: no plain spend
//! gets from R1 what its caller did not ask for (#746). Real SQLite and the
//! toolbox's mock services; nothing reaches the network.

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::CreateActionResult;
use bsv_wallet_toolbox::storage::ReceivedWord;
use bsv_wallet_toolbox::{MonitorStorage, WriteOne};

use super::library_received::{assert_payment_held, input, Mocked};
use super::received_rule::{
    no_word, pay_signed, spender_of, the_library_completes, tracker_proves_received,
    wallet_with_received, word, TIP,
};
use super::{
    create_action, create_action_from, pay, take_at, AllowPending, GateError, GateOptions,
    ReceivedTake,
};

/// A wallet of R1 (9,000), mined to the tracker alone, and another received
/// payment of `beside` that a node holds; their txids.
async fn r1_beside(beside: u64) -> (Mocked, String, String) {
    let (wallet, mut txids) = wallet_with_received(&PrivateKey::random(), &[9_000, beside]).await;
    tracker_proves_received(&wallet, &txids[0], TIP - 1).await;
    let other = txids.remove(1);
    (wallet, txids.remove(0), other)
}

/// [`r1_beside`], the other payment R2 on record as one that arrived over a
/// parent with no proof.
async fn r1_and_r2() -> (Mocked, String) {
    let (wallet, _, r2) = r1_beside(5_000).await;
    let over = "UPDATE action_records SET over_unproven = 1 WHERE txid = ?";
    let over = sqlx::query(over).bind(&r2).write_on(wallet.storage()).await;
    assert_eq!(over.unwrap().rows_affected(), 1);
    (wallet, r2)
}

/// A payment of 1,000 naming `txid`.0 in `inputs`.
async fn naming(
    wallet: &Mocked,
    txid: &str,
    gate: &GateOptions,
) -> Result<CreateActionResult, GateError> {
    let mut args = pay_signed(1_000, None);
    args.inputs = Some(vec![input(txid)]);
    create_action(wallet, args, "gate.local", gate).await
}

/// A signed payment of `satoshis`, by the pick or by `--from` `named`.
async fn paid(
    wallet: &Mocked,
    satoshis: u64,
    named: &[(String, u32)],
) -> Result<CreateActionResult, GateError> {
    let args = pay_signed(satoshis, None);
    create_action_from(wallet, args, "gate.local", &no_word(), named).await
}

/// The actions this wallet made.
async fn made(wallet: &Mocked) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM transactions WHERE is_outgoing = 1")
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap()
}

/// At the default, R2 as the wallet's change, named in `inputs`: a plain spend
/// is refused by the owner's ruling. The word passes that rule and meets the
/// library's next one: change is never named in `inputs`.
#[tokio::test]
async fn beside_r1_a_plain_spend_naming_a_payment_over_an_unproven_parent_is_held() {
    let (wallet, r2) = r1_and_r2().await;
    let plain = naming(&wallet, &r2, &no_word()).await;
    let Err(GateError::Wallet(err)) = plain else {
        panic!("not the library's answer: {plain:?}");
    };
    assert_payment_held(&err, &r2, ReceivedWord::Node);
    let asked = naming(&wallet, &r2, &word()).await.unwrap_err();
    assert!(asked.to_string().contains("unmanaged input"), "{asked}");
    assert_eq!(
        (made(&wallet).await, spender_of(&wallet, &r2).await),
        (0, None)
    );
}

/// The two halves of the ruling at that door, R2 a coin a caller may name in
/// `inputs` (no change of the wallet's): refused plain, taken under the word.
#[tokio::test]
async fn beside_r1_an_unmanaged_payment_over_an_unproven_parent_asks_for_the_word() {
    let (wallet, r2) = r1_and_r2().await;
    let unmanaged = sqlx::query("UPDATE outputs SET change = 0 WHERE txid = ?").bind(&r2);
    unmanaged.write_on(wallet.storage()).await.unwrap();
    let plain = naming(&wallet, &r2, &no_word()).await;
    assert!(matches!(plain, Err(GateError::Refused(_))), "{plain:?}");
    assert_eq!(
        (made(&wallet).await, spender_of(&wallet, &r2).await),
        (0, None)
    );
    naming(&wallet, &r2, &word()).await.expect("under the word");
    assert!(spender_of(&wallet, &r2).await.is_some());
}

/// The same two halves by `--from`.
#[tokio::test]
async fn beside_r1_from_a_payment_over_an_unproven_parent_asks_for_the_word() {
    let (wallet, r2) = r1_and_r2().await;
    let named = [(r2.clone(), 0)];
    paid(&wallet, 1_000, &named).await.expect_err("held");
    assert_eq!(
        (made(&wallet).await, spender_of(&wallet, &r2).await),
        (0, None)
    );
    let args = pay_signed(1_000, None);
    let asked = create_action_from(&wallet, args, "gate.local", &word(), &named).await;
    asked.expect("under the word");
    assert!(spender_of(&wallet, &r2).await.is_some());
}

/// Where a received coin waits for its proof (`take`), so does C1, this
/// wallet's own change built on one: beside R1 neither the pick nor `--from`
/// (`by_name`) takes it, and both do once the payment is proven.
async fn change_on_an_unmined_payment_waits(take: ReceivedTake, by_name: bool) {
    let (wallet, r1, payment) = r1_beside(20_000).await;
    let scope = AllowPending::ReceivedOnly(vec![(payment.clone(), 0)]);
    let scoped = no_word().with_allow_pending(scope);
    let first = create_action(&wallet, pay(1_000), "gate.local", &scoped).await;
    let first = first.unwrap().txid.expect("signed").to_string();
    let taken = wallet.storage().mark_transaction_seen_on_network(&first);
    assert!(taken.await.unwrap(), "the network has it");
    let c1: u32 = sqlx::query_scalar(
        "SELECT vout FROM outputs WHERE txid = ? AND change = 1 ORDER BY satoshis DESC",
    )
    .bind(&first)
    .fetch_one(wallet.storage().pool())
    .await
    .unwrap();
    take_at(wallet.storage(), take).await;

    let c1 = [(first, c1)];
    // More than R1 holds: the pick needs C1.
    let (named, satoshis): (&[_], _) = if by_name { (&c1, 500) } else { (&[], 12_000) };
    let before = made(&wallet).await;
    let answer = paid(&wallet, satoshis, named).await.map(|m| m.txid);
    let refused = answer.expect_err("C1 waits");
    if by_name {
        let why = "stands on a received coin not yet proven";
        assert!(refused.to_string().contains(why), "{refused}");
    } else {
        let GateError::Refused(refusal) = refused else {
            panic!("not a shortfall: {refused:?}");
        };
        assert_eq!(refusal.code(), "INSUFFICIENT_FUNDS");
    }
    assert_eq!(made(&wallet).await, before, "nothing signed");

    the_library_completes(&wallet, &payment).await;
    paid(&wallet, satoshis, named).await.expect("proven");
    assert_eq!(spender_of(&wallet, &r1).await, None, "R1 still waits");
}

#[tokio::test]
async fn beside_r1_change_on_an_unmined_payment_is_not_picked_at_node_counted() {
    change_on_an_unmined_payment_waits(ReceivedTake::NodeCounted, false).await;
}

#[tokio::test]
async fn beside_r1_change_on_an_unmined_payment_is_not_named_at_node_counted() {
    change_on_an_unmined_payment_waits(ReceivedTake::NodeCounted, true).await;
}

#[tokio::test]
async fn beside_r1_change_on_an_unmined_payment_is_not_picked_at_checked_proof() {
    change_on_an_unmined_payment_waits(ReceivedTake::CheckedProof, false).await;
}

#[tokio::test]
async fn beside_r1_change_on_an_unmined_payment_is_not_named_at_checked_proof() {
    change_on_an_unmined_payment_waits(ReceivedTake::CheckedProof, true).await;
}

/// At the default a spend of R1 and of a coin a node merely holds, together.
#[tokio::test]
async fn at_the_default_r1_and_a_coin_a_node_holds_are_spent_together() {
    let (wallet, r1, held) = r1_beside(5_000).await;
    paid(&wallet, 11_000, &[]).await.expect("both cover it");
    assert!(spender_of(&wallet, &r1).await.is_some());
    assert!(spender_of(&wallet, &held).await.is_some());
}
