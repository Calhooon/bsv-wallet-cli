//! Received payments beside the refusal holds: one is never a hold's
//! competitor, and one no broadcaster has taken is in neither sum. Real
//! SQLite and the toolbox's `MockWalletServices`; nothing reaches the network.

use super::{coin, held_member, opts, set_req, set_tx, silent, user_of, NOW};
use crate::refusal_hold::{close_ended, is_held};
use crate::test_support::fixture_txid;
use crate::tracker_host::tests::{insert_tx, wallet_storage};
use bsv_wallet_toolbox::WriteOne;

/// R12: the walk's root must be a transaction of ours. A held payment whose
/// listed input came from a received transaction that reads `failed` with
/// its request `doubleSpend` is not ended `competitor` by that row: the
/// payment `failed` by another road stays a breach, its hold open.
#[tokio::test]
async fn a_held_payment_below_a_received_root_is_a_breach_not_a_competitor() {
    let (storage, _) = wallet_storage().await;
    let user = user_of(&storage).await;
    let received = fixture_txid(0xb5);
    insert_tx(&storage, user, &received, "failed").await;
    set_req(&storage, &received, "doubleSpend").await;
    sqlx::query("UPDATE transactions SET is_outgoing = 0 WHERE txid = ?")
        .bind(&received)
        .write_on(&storage)
        .await
        .unwrap();
    let member = held_member(&storage, user, &received, 0xb6).await;
    let report = close_ended(&storage, &silent(), &opts(), NOW + 1)
        .await
        .unwrap();
    assert!(report.ended.is_empty(), "{report:?}");
    assert_eq!(report.breaches, std::slice::from_ref(&member));
    assert!(is_held(storage.pool(), &member).await.unwrap());
}

/// A received payment no broadcaster has taken (`sending`, not ours) is
/// held: neither the balance's sum nor the share's counts its coin, as
/// `listOutputs` and `balance` do not. Taken (`unproven`), it counts in both.
#[tokio::test]
async fn a_held_received_payment_is_in_neither_sum() {
    let (storage, _) = wallet_storage().await;
    let received = fixture_txid(0xc1);
    insert_tx(&storage, user_of(&storage).await, &received, "sending").await;
    coin(&storage, &received, 0, 7_000, None).await;
    coin(&storage, &fixture_txid(0xc2), 0, 500, None).await;
    crate::store::refusal_hold::ensure_schema(&storage)
        .await
        .unwrap();
    let sums = || async {
        let beside = crate::store::refusal_hold::beside::Beside::default();
        (
            beside.basket_sats(storage.pool()).await.unwrap(),
            crate::store::refusal_hold::basket_beside_holds(storage.pool())
                .await
                .unwrap(),
        )
    };
    assert_eq!(sums().await, (7_500, 7_500), "our own send's change counts");
    sqlx::query("UPDATE transactions SET is_outgoing = 0 WHERE txid = ?")
        .bind(&received)
        .write_on(&storage)
        .await
        .unwrap();
    assert_eq!(sums().await, (500, 500), "held: in neither sum");
    set_tx(&storage, &received, "unproven").await;
    assert_eq!(sums().await, (7_500, 7_500), "taken: in both");
}
