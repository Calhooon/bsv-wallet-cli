//! The tracker row's own BEEFs are places the subject's bytes are read
//! (`held_raws`, `proof_length::read_subject`): the hash is the binding,
//! the table is only where to look; the 64-byte rule applies to what is
//! found there as to the store's bytes.

use super::*;
use crate::proof_length::{read_subject, SubjectRefusal};
use crate::test_support::proof_64::{control_raw, ordinary, sixty_four};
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

/// Each place of the tracker row is read alone (no transaction row of the
/// txid), and the rule applies to what it holds: an ordinary transaction in
/// the owed record or in the re-announce BEEF is read; one of exactly 64
/// bytes binds no path.
#[tokio::test]
async fn the_rows_own_beefs_are_read_and_the_rule_applies_to_them() {
    let ordinary = ordinary(control_raw(), 900);
    let planted = sixty_four(900);
    let cases = [
        (&ordinary, true, Ok(ordinary.raw.clone())),
        (&ordinary, false, Ok(ordinary.raw.clone())),
        (&planted, true, Err(SubjectRefusal::SixtyFour)),
        (&planted, false, Err(SubjectRefusal::SixtyFour)),
    ];
    for (subject, in_the_record, answer) in cases {
        let storage = store().await;
        let beef = subject.atomic_beef();
        let (record, reannounce) = if in_the_record {
            (Some(beef.as_slice()), None)
        } else {
            (None, Some(beef.as_slice()))
        };
        held(&storage, &subject.txid, record, reannounce).await;
        assert_eq!(
            read_subject(&storage, &subject.txid).await.unwrap(),
            answer,
            "in the record: {in_the_record}"
        );
    }
}

/// A held BEEF that carries no entry hashing to the row's txid is no
/// bytes of it: could not look, as with no row at all.
#[tokio::test]
async fn a_held_beef_of_another_transaction_is_no_bytes_of_this_one() {
    let storage = store().await;
    let other = ordinary(control_raw(), 900).atomic_beef();
    let txid = "7e".repeat(32);
    held(&storage, &txid, Some(&other), Some(&other)).await;
    for txid in [txid, "7f".repeat(32)] {
        assert_eq!(
            read_subject(&storage, &txid).await.unwrap(),
            Err(SubjectRefusal::NotRead)
        );
    }
}
