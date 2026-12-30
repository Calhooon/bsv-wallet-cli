//! The repair commands over a mined payment whose own bytes the wallet
//! library's purge cleared: they read its proof's copy (#877).

use bsv_wallet_toolbox::{StorageSqlx, WriteOne};

use super::reconcile_outputs_with;
use crate::commands::cleanup_abandoned::{stored_locking_script, InputSpend};
use crate::test_support::coins::{coin, storage_for};
use crate::test_support::{fixture_txid, p2pkh, purge::purged, raw_tx, txid_of};
use crate::tracker_words_witnesses::output_state;

/// `raw`, a payment mined at 900 with one output of ours, its proof's copy
/// `proof`: its txid and that output.
async fn mined(storage: &StorageSqlx, at: (i64, i64), raw: &[u8], proof: &[u8]) -> (String, i64) {
    let txid = txid_of(raw);
    let id = coin(storage, at, &txid, true, Some(900), 4_000, 9).await;
    for (sql, bytes) in [
        ("UPDATE transactions SET raw_tx = ?1, proven_tx_id = (SELECT proven_tx_id FROM proven_txs WHERE txid = ?2) WHERE txid = ?2", raw),
        ("UPDATE proven_txs SET raw_tx = ?1 WHERE txid = ?2", proof),
    ] {
        let write = sqlx::query(sql).bind(bytes.to_vec()).bind(txid.clone());
        write.write_on(storage).await.unwrap();
    }
    (txid, id)
}

async fn own_bytes(storage: &StorageSqlx, txid: &str) -> Option<Vec<u8>> {
    sqlx::query_scalar("SELECT raw_tx FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// A coin a mined payment of ours spent and the store shows unspent is linked
/// to it again after the purge, as it was before.
#[tokio::test]
async fn reconcile_outputs_links_what_a_purged_payment_spent() {
    let (storage, user, basket) = storage_for(&"02".repeat(33)).await;
    let source = fixture_txid(0xc1);
    let spent = coin(
        &storage,
        (user, basket),
        &source,
        false,
        Some(900),
        5_000,
        9,
    )
    .await;
    let raw = raw_tx(&[(&source, 0)], &[(4_000, p2pkh([2; 20]))]);
    let (txid, _) = mined(&storage, (user, basket), &raw, &raw).await;
    assert!(purged(&storage).await > 0);
    assert_eq!(own_bytes(&storage, &txid).await, None, "purged");

    let report = reconcile_outputs_with(&storage, true, 0, |_, _| async { InputSpend::Unknown });
    let report = report.await.unwrap();
    assert_eq!((report.relinked_count, report.relinked_sats), (1, 5_000));
    let row: i64 = sqlx::query_scalar("SELECT transaction_id FROM transactions WHERE txid = ?")
        .bind(&txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(output_state(&storage, spent).await, (0, Some(row)));
}

/// A locking script the output's row does not hold is read from the payment
/// after the purge, as it was before. A proof's copy that is not the
/// payment's names no script.
#[tokio::test]
async fn cleanup_abandoned_reads_a_long_script_of_a_purged_payment() {
    let long = [vec![0x6a, 0x4c, 200], vec![7; 200]].concat();
    let raw = raw_tx(&[(&fixture_txid(0xc2), 0)], &[(4_000, long.clone())]);
    let other = raw_tx(&[(&fixture_txid(0xc3), 0)], &[(4_000, p2pkh([9; 20]))]);
    for (proof, read) in [(&raw, Some(long.clone())), (&other, None)] {
        let (storage, user, basket) = storage_for(&"02".repeat(33)).await;
        let (txid, id) = mined(&storage, (user, basket), &raw, proof).await;
        let bare = sqlx::query("UPDATE outputs SET locking_script = NULL WHERE output_id = ?");
        bare.bind(id).write_on(&storage).await.unwrap();
        let script = || stored_locking_script(storage.pool(), &txid, 0);
        assert_eq!(script().await, Some(long.clone()), "before");
        if read.is_some() {
            assert!(purged(&storage).await > 0);
        } else {
            // The purge keeps the payment's own; another program cleared it.
            assert_eq!(purged(&storage).await, 0);
            let clear = sqlx::query("UPDATE transactions SET raw_tx = NULL WHERE txid = ?");
            clear.bind(&txid).write_on(&storage).await.unwrap();
        }
        assert_eq!(own_bytes(&storage, &txid).await, None);
        assert_eq!(script().await, read);
    }
}
