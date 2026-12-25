//! The upgrade pass and its preview (T19 to T21 of the hold default's
//! plan, and the dry runs' read of what it would hold). Real SQLite and no
//! services: the pass reads the store alone.

use bsv_wallet_toolbox::StorageSqlx;
use bsv_wallet_toolbox::WriteOne;

use super::held_outpoints;
use super::{insert_tx, locked_input, payment, schema, set_req, user_of, NOW};
use crate::refusal_hold::{is_held, open_holds};
use crate::test_support::fixture_txid;
use crate::tracker_host::tests::wallet_storage;

/// A payment retired before the hold setting: `failed`, its request
/// `invalid` carrying the library's refusal note when `hinted`, one input
/// of `sats` spent by it and not spendable.
async fn retired(storage: &StorageSqlx, seed: u8, sats: i64, hinted: bool) -> String {
    let txid = payment(storage, seed, "failed", "invalid", sats).await;
    let history = if hinted {
        r#"{"notes":[{"what":"sendWaitingHint","attempts":1}]}"#
    } else {
        "{}"
    };
    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
        .bind(history)
        .bind(&txid)
        .write_on(storage)
        .await
        .unwrap();
    txid
}

/// The upgrade pass under `hold` at [`NOW`].
async fn upgrade(storage: &StorageSqlx, at: i64) -> Option<crate::refusal_hold::UpgradeReport> {
    crate::refusal_hold::upgrade_pass(storage, crate::config::RefusedPaymentCoins::Hold, at)
        .await
        .unwrap()
}

/// The upgrade pass's marker, as the record holds it.
async fn marker(storage: &StorageSqlx) -> bool {
    crate::store::refusal_hold::upgrade_marked(storage.pool())
        .await
        .unwrap()
}

/// T19: the upgrade pass holds a row retired before the hold setting whose
/// input waits for the re-check: road `upgrade`, section 8's label, the
/// marker written; a second start holds nothing more.
#[tokio::test]
async fn the_upgrade_pass_holds_a_retired_row_awaiting_the_recheck() {
    let (storage, _) = wallet_storage().await;
    let txid = retired(&storage, 0xc1, 1_800, true).await;
    let report = upgrade(&storage, NOW).await.expect("the pass ran");
    assert_eq!(report.held, std::slice::from_ref(&txid));
    let holds = open_holds(storage.pool()).await.unwrap();
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].road, "upgrade");
    assert_eq!(holds[0].reason, crate::refusal_hold::UPGRADE_REASON);
    assert_eq!((holds[0].held_inputs, holds[0].held_satoshis), (1, 1_800));
    assert!(marker(&storage).await);
    let later = retired(&storage, 0xc2, 900, true).await;
    assert!(upgrade(&storage, NOW + 60).await.is_none(), "once a store");
    assert!(!is_held(storage.pool(), &later).await.unwrap());
}

/// T20 (change 6): three rows: one below a failed parent of ours (skipped),
/// one with no refusal note (skipped), one with two inputs of which the
/// re-check found one spent for good (left out of the sums).
#[tokio::test]
async fn the_upgrade_pass_skips_descendants_unhinted_rows_and_spent_inputs() {
    let (storage, _) = wallet_storage().await;
    let user = user_of(&storage).await;
    let parent = fixture_txid(0xd0);
    insert_tx(&storage, user, &parent, "failed").await;
    let below = fixture_txid(0xd1);
    insert_tx(&storage, user, &below, "failed").await;
    set_req(&storage, &below, "invalid").await;
    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
        .bind(r#"{"notes":[{"what":"immediateBroadcastHint"}]}"#)
        .bind(&below)
        .write_on(&storage)
        .await
        .unwrap();
    locked_input(&storage, &parent, 0, 500, &below).await;
    let unhinted = retired(&storage, 0xd2, 600, false).await;
    let two = retired(&storage, 0xd3, 700, true).await;
    let spent_source = fixture_txid(0xd4);
    locked_input(&storage, &spent_source, 0, 4_000, &two).await;
    let spent: i64 = sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ?")
        .bind(&spent_source)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    sqlx::query("INSERT INTO locked_input_checks (output_id, attempts, last_verdict) VALUES (?, 1, 'spent-proven')")
        .bind(spent)
        .write_on(&storage)
        .await
        .unwrap();
    let report = upgrade(&storage, NOW).await.expect("the pass ran");
    assert_eq!(report.below_a_failed_parent, [below]);
    assert_eq!(report.no_refusal_hint, [unhinted]);
    assert_eq!(report.held, std::slice::from_ref(&two));
    let holds = open_holds(storage.pool()).await.unwrap();
    assert_eq!((holds[0].held_inputs, holds[0].held_satoshis), (1, 700));
    let listed = held_outpoints(storage.pool()).await.unwrap();
    assert!(!listed.contains(&(spent_source, 0)), "{listed:?}");
}

/// T21: under `release` the upgrade pass does not run: nothing read into
/// the record, no marker, no table; a later start under `hold` runs it.
#[tokio::test]
async fn the_upgrade_pass_does_not_run_under_release() {
    let (storage, _) = wallet_storage().await;
    let txid = retired(&storage, 0xe1, 1_100, true).await;
    let before = schema(&storage).await;
    let release = crate::config::RefusedPaymentCoins::Release;
    assert!(crate::refusal_hold::upgrade_pass(&storage, release, NOW)
        .await
        .unwrap()
        .is_none());
    assert_eq!(schema(&storage).await, before, "no table, no marker");
    let report = upgrade(&storage, NOW + 60).await.expect("ran under hold");
    assert_eq!(report.held, [txid]);
    assert!(marker(&storage).await);
}

/// R11: the dry runs' preview of the upgrade pass, on a store it has not
/// run on, lists the rows it would hold and their sum, and writes nothing:
/// no hold, no marker, no table. The pass then holds the same rows.
#[tokio::test]
async fn the_upgrade_preview_lists_what_the_pass_would_hold_and_writes_nothing() {
    let (storage, _) = wallet_storage().await;
    let a = retired(&storage, 0xc5, 1_800, true).await;
    let b = retired(&storage, 0xc6, 700, true).await;
    let unhinted = retired(&storage, 0xc7, 400, false).await;
    let before = schema(&storage).await;
    let hold = crate::config::RefusedPaymentCoins::Hold;
    let preview = crate::refusal_hold::upgrade_preview(&storage, hold)
        .await
        .unwrap()
        .expect("two rows to hold");
    let mut listed: Vec<&str> = preview.would_hold.iter().map(|(t, _)| t.as_str()).collect();
    listed.sort_unstable();
    let mut want = [a.as_str(), b.as_str()];
    want.sort_unstable();
    assert_eq!(listed, want);
    assert_eq!(preview.satoshis(), 2_500);
    assert_eq!(preview.skipped.no_refusal_hint, [unhinted]);
    assert_eq!(preview.json()["satoshis"], 2_500);
    assert!(
        preview.lines()[0].contains("would hold 2 payment(s)"),
        "{:?}",
        preview.lines()
    );
    assert_eq!(
        schema(&storage).await,
        before,
        "the preview created no table"
    );
    assert!(!marker(&storage).await, "the preview wrote no marker");
    assert!(open_holds(storage.pool()).await.unwrap().is_empty());
    let release = crate::config::RefusedPaymentCoins::Release;
    assert!(crate::refusal_hold::upgrade_preview(&storage, release)
        .await
        .unwrap()
        .is_none());
    let report = upgrade(&storage, NOW).await.expect("the pass ran");
    let mut opened = report.held.clone();
    opened.sort_unstable();
    assert_eq!(opened, want);
    assert!(
        crate::refusal_hold::upgrade_preview(&storage, hold)
            .await
            .unwrap()
            .is_none(),
        "once marked, the preview lists nothing"
    );
}
