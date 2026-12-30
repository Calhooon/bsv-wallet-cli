//! The stale follow-up's announce, judged by the host's rules that the
//! mutation oracle found unjudged (the owner's word of 2026-11-01, 23.5
//! (c); the second batch of `src/tracker_host.rs`'s survivors of night
//! 41340299977): the BEEF announced once is the wallet's own stored
//! transaction with its inputs, and a refused announce is the node's
//! hint, never a node's verdict, and a refusal only when the broadcaster
//! refused the transaction itself (a service fault is "could not look").

use super::tests::wallet_storage;
use super::*;
use crate::test_support::{p2pkh, raw_tx, txid_of};
use bsv_wallet_toolbox::services::mock::success_post_beef_result;
use bsv_wallet_toolbox::services::{Holding, PostTxResultForTxid, TakenBy};
use chrono::Utc;

/// One broadcaster's answer on `txid` that did not take it: its status
/// `error`, the node's text `data`, and the flags the broadcaster set.
fn refused(txid: &str, data: &str, service_error: bool, orphan_mempool: bool) -> PostBeefResult {
    PostBeefResult {
        answers: Default::default(),
        name: "Arcade".to_string(),
        status: "error".to_string(),
        txid_results: vec![PostTxResultForTxid {
            txid: txid.to_string(),
            status: "error".to_string(),
            double_spend: false,
            competing_txs: None,
            data: Some(data.to_string()),
            orphan_mempool,
            service_error,
            holding: Holding::NotKnown,
            taken_by: TakenBy::default(),
            block_hash: None,
            block_height: None,
            notes: vec![],
        }],
        error: None,
        notes: vec![],
    }
}

/// A broadcaster's refusal of the transaction itself is the `rejected`
/// hint under that broadcaster's name, its reason the words it relayed;
/// never a node's verdict.
#[test]
fn a_broadcasters_refusal_of_the_transaction_is_its_rejected_hint() {
    let txid = "c1".repeat(32);
    let hint = refusal_hint(
        &[refused(
            &txid,
            "bad-txns-inputs-missingorspent",
            false,
            false,
        )],
        &txid,
    );
    assert_eq!(
        hint,
        Some((
            "Arcade".to_string(),
            HintStatus::Rejected {
                reason: "bad-txns-inputs-missingorspent".to_string(),
            }
        ))
    );
}

/// "Could not look" is never a refusal (the explorer ladder's fault): a
/// broadcaster's service fault, a missing parent (orphan mempool) and "not
/// final" each leave the row as it was, as does any broadcaster that took
/// the transaction.
#[test]
fn a_service_fault_a_missing_parent_or_not_final_is_no_refusal() {
    let txid = "c2".repeat(32);
    let cases = [
        (
            "a service fault",
            refused(&txid, "503 unavailable", true, false),
        ),
        (
            "a missing parent",
            refused(&txid, "missing inputs", false, true),
        ),
        ("not final", refused(&txid, "476 non-final", false, false)),
    ];
    for (what, answer) in cases {
        assert_eq!(refusal_hint(&[answer], &txid), None, "{what}");
    }
    let taken = [
        refused(&txid, "bad-txns-inputs-missingorspent", false, false),
        success_post_beef_result("Taal", &[&txid]),
    ];
    assert_eq!(refusal_hint(&taken, &txid), None, "one broadcaster took it");
}

/// A transaction row of the wallet's own, `raw` with its stored input BEEF.
async fn own_tx(storage: &StorageSqlx, user_id: i64, raw: &[u8], input_beef: &[u8]) {
    sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, input_beef, created_at, updated_at) \
         VALUES (?, 'unproven', ?, 1, 0, 1, 0, 'd', ?, ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(&txid_of(raw)[..8])
    .bind(txid_of(raw))
    .bind(raw)
    .bind(input_beef)
    .bind(Utc::now())
    .bind(Utc::now())
    .write_on(storage)
    .await
    .unwrap();
}

/// The txids a BEEF carries, in its order.
fn txids_of(beef: &[u8]) -> Vec<String> {
    Beef::from_binary(beef)
        .unwrap()
        .txs()
        .iter()
        .map(|tx| tx.txid().to_string())
        .collect()
}

/// The one announce of a stale transaction (the charter's section 4, the
/// follow-up) sends the wallet's own stored transaction with the inputs
/// its stored BEEF holds, so a node can validate it; an empty stored input
/// BEEF reads as none, the transaction alone.
#[tokio::test]
async fn the_announced_beef_is_the_stored_transaction_with_its_inputs() {
    let (storage, user) = wallet_storage().await;
    let parent = raw_tx(&[(&"11".repeat(32), 0)], &[(2_000, p2pkh([1; 20]))]);
    let child = raw_tx(&[(&txid_of(&parent), 0)], &[(1_500, p2pkh([2; 20]))]);
    let mut inputs = Beef::new();
    inputs.merge_raw_tx(parent.clone(), None).unwrap();
    own_tx(&storage, user, &child, &inputs.to_binary().unwrap()).await;

    let beef = stored_beef(&storage, &txid_of(&child))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(txids_of(&beef), vec![txid_of(&parent), txid_of(&child)]);

    let lone = raw_tx(&[(&"22".repeat(32), 1)], &[(900, p2pkh([3; 20]))]);
    own_tx(&storage, user, &lone, &[]).await;
    let beef = stored_beef(&storage, &txid_of(&lone))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(txids_of(&beef), vec![txid_of(&lone)]);

    assert_eq!(stored_beef(&storage, &"33".repeat(32)).await.unwrap(), None);
}

/// Mined and purged, a payment has no bytes and no bundle of its own left:
/// what is announced is its proof's copy with the parents the store holds
/// proven. A proof's copy that is not its own is never announced.
#[tokio::test]
async fn a_purged_payment_is_announced_from_its_proof_with_its_proven_parents() {
    let parent = raw_tx(&[(&"11".repeat(32), 0)], &[(2_000, p2pkh([1; 20]))]);
    let child = raw_tx(&[(&txid_of(&parent), 0)], &[(1_500, p2pkh([2; 20]))]);
    let other = raw_tx(&[(&"22".repeat(32), 0)], &[(1_500, p2pkh([3; 20]))]);
    let mut inputs = Beef::new();
    inputs.merge_raw_tx(parent.clone(), None).unwrap();
    let whole = vec![txid_of(&parent), txid_of(&child)];
    for (proof, announced) in [(&child, Some(whole.clone())), (&other, None)] {
        let (storage, user) = wallet_storage().await;
        own_tx(&storage, user, &child, &inputs.to_binary().unwrap()).await;
        for (raw, bytes) in [(&parent, &parent), (&child, proof)] {
            let txid = txid_of(raw);
            let path = MerklePath::from_coinbase_txid(txid.parse().unwrap(), 900);
            sqlx::query(
                "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, raw_tx, created_at, updated_at) \
                 VALUES (?1, 900, 0, ?2, ?1, ?3, ?4, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            )
            .bind(txid)
            .bind("bb".repeat(32))
            .bind(path.to_binary().unwrap())
            .bind(bytes)
            .write_on(&storage)
            .await
            .unwrap();
        }
        sqlx::query(
            "UPDATE transactions SET status = 'completed', \
             proven_tx_id = (SELECT proven_tx_id FROM proven_txs p WHERE p.txid = transactions.txid)",
        )
        .write_on(&storage)
        .await
        .unwrap();
        let cleared = crate::test_support::purge::purged(&storage).await;
        assert_eq!(cleared, u32::from(announced.is_some()));
        if announced.is_none() {
            // The purge keeps the payment's own; another program cleared it.
            let clear = "UPDATE transactions SET raw_tx = NULL, input_beef = NULL";
            sqlx::query(clear).write_on(&storage).await.unwrap();
        }
        let beef = stored_beef(&storage, &txid_of(&child)).await.unwrap();
        assert_eq!(beef.as_deref().map(txids_of), announced);
    }
}
