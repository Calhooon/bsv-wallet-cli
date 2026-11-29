//! The tracker row's own BEEFs are places the subject's bytes are read
//! (`held_raws`, `proof_length::read_subject`): the hash is the binding,
//! the table is only where to look; the 64-byte rule applies to what is
//! found there as to the store's bytes.

use super::*;
use crate::proof_length::{read_subject, SubjectRefusal};
use crate::test_support::proof_64::{ordinary, sixty_four};
use crate::test_support::{p2pkh, raw_tx};
use serde_json::json;

async fn store() -> StorageSqlx {
    let (storage, _) = tests::wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    storage
}

/// A row of `txid` that keeps `record`'s BEEF as its owed record and
/// `reannounce` as its re-announce BEEF; no transaction row of it.
async fn held(storage: &StorageSqlx, txid: &str, record: Option<&[u8]>, reannounce: Option<&[u8]>) {
    let on_accept = record.map(|tx| {
        json!({"tx": tx, "description": "held record",
               "outputs": [{"outputIndex": 0, "protocol": "basket insertion",
                            "insertionRemittance": {"basket": "held"}}]})
        .to_string()
    });
    sqlx::query("INSERT INTO tracker_states (txid, on_accept, reannounce_beef) VALUES (?, ?, ?)")
        .bind(txid)
        .bind(on_accept)
        .bind(reannounce)
        .execute(storage.writer())
        .await
        .unwrap();
}

fn control() -> crate::test_support::proof_64::Planted {
    ordinary(
        raw_tx(&[(&"12".repeat(32), 0)], &[(1_000, p2pkh([0xdc; 20]))]),
        900,
    )
}

#[tokio::test]
async fn bytes_held_only_in_the_owed_record_are_read() {
    let storage = store().await;
    let planted = control();
    held(&storage, &planted.txid, Some(&planted.atomic_beef()), None).await;
    assert_eq!(read_subject(&storage, &planted.txid).await.unwrap(), Ok(()));
}

#[tokio::test]
async fn bytes_held_only_in_the_reannounce_beef_are_read() {
    let storage = store().await;
    let planted = control();
    held(&storage, &planted.txid, None, Some(&planted.atomic_beef())).await;
    assert_eq!(read_subject(&storage, &planted.txid).await.unwrap(), Ok(()));
}

#[tokio::test]
async fn a_held_subject_of_64_bytes_is_bound_to_no_path() {
    let storage = store().await;
    let planted = sixty_four(900);
    held(&storage, &planted.txid, Some(&planted.atomic_beef()), None).await;
    assert_eq!(
        read_subject(&storage, &planted.txid).await.unwrap(),
        Err(SubjectRefusal::SixtyFour)
    );
}

/// A held BEEF that carries no entry hashing to the row's txid is no
/// bytes of it: could not look, as with no row at all.
#[tokio::test]
async fn a_held_beef_of_another_transaction_is_no_bytes_of_this_one() {
    let storage = store().await;
    let other = control();
    let txid = "7e".repeat(32);
    held(
        &storage,
        &txid,
        Some(&other.atomic_beef()),
        Some(&other.atomic_beef()),
    )
    .await;
    assert_eq!(
        read_subject(&storage, &txid).await.unwrap(),
        Err(SubjectRefusal::NotRead)
    );
    assert_eq!(
        read_subject(&storage, &"7f".repeat(32)).await.unwrap(),
        Err(SubjectRefusal::NotRead)
    );
}
