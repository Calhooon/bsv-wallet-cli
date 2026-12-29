//! A received coin R1 the tracker reads as mined while the wallet library has
//! not completed its transaction yet: a plain spend reaches nothing its caller
//! did not ask for, and the caller's word reaches it at once (#746). Real
//! SQLite and the toolbox's mock services; nothing reaches the network.

use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::MonitorStorage;

use super::library_received::Mocked;
use super::received_rule::{
    no_word, pay_signed, spender_of, the_library_completes, tracker_proves_received,
    wallet_with_received, word, TIP,
};
use super::{create_action, create_action_from, pay, AllowPending, GateError, GateOptions};

/// The two roads to a coin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Road {
    /// The library picks among the coins offered.
    Pick,
    /// `send --from` names the coin.
    From,
}

/// A signed payment of `satoshis` by `road`, `coin` named where the road names
/// one.
async fn paid(
    wallet: &Mocked,
    satoshis: u64,
    road: Road,
    coin: &(String, u32),
    gate: &GateOptions,
) -> Result<(), GateError> {
    let args = pay_signed(satoshis, None);
    let made = match road {
        Road::Pick => create_action(wallet, args, "gate.local", gate).await,
        Road::From => {
            let named = std::slice::from_ref(coin);
            create_action_from(wallet, args, "gate.local", gate, named).await
        }
    };
    made.map(|made| assert!(made.tx.is_some(), "signed"))
}

/// The actions this wallet made.
async fn made(wallet: &Mocked) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM transactions WHERE is_outgoing = 1")
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap()
}

/// The refusal of a plain spend: short of funds by the pick, by name (`why`)
/// from `--from`.
fn assert_refused(road: Road, answer: Result<(), GateError>, why: &str) {
    match (road, answer.expect_err("a plain spend is refused")) {
        (Road::Pick, GateError::Refused(refusal)) => {
            assert_eq!(refusal.code(), "INSUFFICIENT_FUNDS");
        }
        (Road::From, GateError::Wallet(err)) => {
            assert!(err.to_string().contains(why), "{err}");
        }
        (_, other) => panic!("{road:?}: {other:?}"),
    }
}

/// R1 (9,000) mined to the tracker alone, beside C1, this wallet's own change
/// built on another received payment (20,000) that a node merely holds:
/// (wallet, R1's txid, the payment's txid, C1).
async fn r1_beside_c1() -> (Mocked, String, String, (String, u32)) {
    let (wallet, mut txids) = wallet_with_received(&PrivateKey::random(), &[9_000, 20_000]).await;
    let (payment, r1) = (txids.remove(1), txids.remove(0));
    tracker_proves_received(&wallet, &r1, TIP - 1).await;
    let scope = AllowPending::ReceivedOnly(vec![(payment.clone(), 0)]);
    let scoped = no_word().with_allow_pending(scope);
    let first = create_action(&wallet, pay(1_000), "gate.local", &scoped).await;
    let first = first.unwrap().txid.expect("signed").to_string();
    let taken = wallet.storage().mark_transaction_seen_on_network(&first);
    assert!(taken.await.unwrap(), "the network has it");
    let vout: u32 = sqlx::query_scalar(
        "SELECT vout FROM outputs WHERE txid = ? AND change = 1 ORDER BY satoshis DESC",
    )
    .bind(&first)
    .fetch_one(wallet.storage().pool())
    .await
    .unwrap();
    assert_eq!(spender_of(&wallet, &r1).await, None);
    (wallet, r1, payment, (first, vout))
}

/// Beside R1, a spend only C1 can cover: refused plain with nothing signed,
/// taken at once under the caller's word, and taken plain once the library has
/// completed the payment C1 stands on, R1 still waiting.
async fn change_on_an_unmined_payment(road: Road) {
    // More than R1 holds, so the pick needs C1; by name any amount does.
    let satoshis = if road == Road::Pick { 12_000 } else { 500 };

    let (wallet, _, _, c1) = r1_beside_c1().await;
    let asked = paid(&wallet, satoshis, road, &c1, &word()).await;
    asked.expect("under the caller's word");

    let (wallet, r1, payment, c1) = r1_beside_c1().await;
    let before = made(&wallet).await;
    let plain = paid(&wallet, satoshis, road, &c1, &no_word()).await;
    assert_refused(road, plain, "stands on a received coin not yet proven");
    assert_eq!(made(&wallet).await, before, "nothing signed");

    the_library_completes(&wallet, &payment).await;
    let plain = paid(&wallet, satoshis, road, &c1, &no_word()).await;
    plain.expect("its payment is completed");
    assert_eq!(spender_of(&wallet, &r1).await, None, "R1 still waits");
}

#[tokio::test]
async fn beside_r1_change_on_an_unmined_payment_is_not_picked_with_no_word() {
    change_on_an_unmined_payment(Road::Pick).await;
}

#[tokio::test]
async fn beside_r1_change_on_an_unmined_payment_is_not_taken_by_name_with_no_word() {
    change_on_an_unmined_payment(Road::From).await;
}

/// R1 itself: refused plain until the library completes its payment, then
/// taken; under the caller's word taken at once.
async fn r1_itself(road: Road) {
    for asked in [true, false] {
        let (wallet, txids) = wallet_with_received(&PrivateKey::random(), &[9_000]).await;
        let r1 = (txids[0].clone(), 0);
        tracker_proves_received(&wallet, &r1.0, TIP - 1).await;
        let gate = if asked { word() } else { no_word() };
        if !asked {
            let plain = paid(&wallet, 1_000, road, &r1, &gate).await;
            assert_refused(road, plain, "the action does not name underReceivedRule");
            assert_eq!(made(&wallet).await, 0, "nothing signed");
            assert_eq!(spender_of(&wallet, &r1.0).await, None);
            the_library_completes(&wallet, &r1.0).await;
        }
        let taken = paid(&wallet, 1_000, road, &r1, &gate).await;
        taken.unwrap_or_else(|err| panic!("{road:?}, asked {asked}: {err}"));
        assert!(spender_of(&wallet, &r1.0).await.is_some());
    }
}

#[tokio::test]
async fn r1_is_picked_with_no_word_only_once_the_library_completes_it() {
    r1_itself(Road::Pick).await;
}

#[tokio::test]
async fn r1_is_taken_by_name_with_no_word_only_once_the_library_completes_it() {
    r1_itself(Road::From).await;
}
