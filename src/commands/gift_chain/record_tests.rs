//! The post of a gift's claim on the wallet library's record (#746). The
//! claim is no row of the store when it is posted; what the post carries of
//! the wallet's is: the deposit of a gift this wallet made to itself.

use super::tests::{mined, opts, storage, At, Claim};
use super::*;
use crate::test_support::posts::{after_fail_abandoned, record, waits_with_a_coin};
use crate::test_support::txid_of;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::GetMerklePathResult;
use bsv_wallet_toolbox::{Wallet, WalletStorageWriter, WriteOne};

fn unmined() -> GetMerklePathResult {
    GetMerklePathResult {
        name: Some("Services".to_string()),
        merkle_path: None,
        header: None,
        error: None,
        notes: vec![],
    }
}

/// Broadcasters that take the claim, and the deposit's proof or none.
fn services(gift: &Claim, proof: GetMerklePathResult) -> MockWalletServices {
    let taken = success_post_beef_result("Arcade", &[&gift.plan.claim_txid]);
    MockWalletServices::builder()
        .get_merkle_path_response(MockResponse::Success(proof))
        .post_beef_response(MockResponse::Success(vec![taken]))
        .build()
}

async fn announce(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    gift: &Claim,
) -> Result<ClaimOutcome> {
    let (at, opts) = (At(gift.lock + 7200), opts());
    let (deposit, claim, pay) = (&gift.deposit, &gift.claim, &gift.pay);
    announce_claim(
        storage, services, &at, &opts, deposit, claim, pay, gift.lock, false,
    )
    .await
}

/// The gift's deposit as an action of this wallet's own, its coin reserved.
async fn made_by_this_wallet(storage: &StorageSqlx, gift: &Claim) -> String {
    let identity = "02".to_string() + &"ab".repeat(32);
    let (user, _) = storage.find_or_insert_user(&identity).await.unwrap();
    let txid = txid_of(&gift.deposit);
    sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, \
            lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'unprocessed', 'gift', 1, 0, 1, 0, 'd', ?, ?, ?, ?)",
    )
    .bind(user.user_id)
    .bind(&txid)
    .bind(&gift.deposit)
    .bind(chrono::Utc::now())
    .bind(chrono::Utc::now())
    .write_on(storage)
    .await
    .unwrap();
    waits_with_a_coin(storage, &txid).await;
    txid
}

/// The claim's post carries the deposit whole: the library holds the deposit
/// from that start on, and age does not end it. One that has ended is not
/// posted in the claim's bundle.
#[tokio::test]
async fn a_claim_carries_this_wallets_own_deposit_on_the_librarys_record() {
    let gift = Claim::new();
    let storage = storage().await;
    let deposit = made_by_this_wallet(&storage, &gift).await;
    let services = services(&gift, unmined());
    announce(&storage, &services, &gift).await.unwrap();
    let held = record(&storage, &deposit).await;
    assert!(held.written_as_leaving && held.may_have_left(), "{held:?}");
    assert_eq!(held.answers[0].broadcaster, "Arcade", "{held:?}");
    let after = after_fail_abandoned(&storage, &deposit).await;
    assert_eq!(after, ("unprocessed".to_string(), true));

    sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
        .bind(&deposit)
        .write_on(&storage)
        .await
        .unwrap();
    let refused = announce(&storage, &services, &gift).await.unwrap_err();
    let said = format!("broadcast failed: nothing posted: {deposit} has ended");
    assert_eq!(refused.to_string(), said);
    assert_eq!(services.call_count("post_beef"), 1);
}

/// The claim itself, once the wallet has recorded it.
#[tokio::test]
async fn a_recorded_claim_stands_on_the_librarys_record() {
    use bsv_sdk::wallet::WalletInterface;
    let gift = Claim::new();
    let services = services(&gift, mined(&gift.deposit));
    let wallet = Wallet::new(Some(gift.root.clone()), storage().await, services)
        .await
        .unwrap();
    let outcome = announce(wallet.storage(), wallet.services(), &gift).await;
    let claim = outcome.unwrap().record.expect("a taken claim's record");
    let recorded = wallet.internalize_action(claim, Some("bsv-wallet-cli"));
    assert!(recorded.await.unwrap().accepted);
    let txid = &gift.plan.claim_txid;
    let held = record(wallet.storage(), txid).await;
    assert!(held.written_as_leaving && !held.unreported, "{held:?}");
    assert_eq!(held.answers[0].broadcaster, "Arcade", "{held:?}");
    let (status, _) = after_fail_abandoned(wallet.storage(), txid).await;
    assert_eq!(status, "unprocessed", "it stands");
}
