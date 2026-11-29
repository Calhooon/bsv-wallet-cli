//! The month counts a payment from the answer that carried its signed
//! bytes, or from their hand-over to a broadcaster (#692): a payment
//! retired after its bytes left stays in its originator's month; one an
//! input of which another transaction spent under a checked proof (the
//! payment `failed`, its request `doubleSpend`) leaves it; the read is the
//! user's; the owner's view names the signed and unsettled sum apart.

use super::tests::{wallet_db, NOW};
use super::*;
use bsv_wallet_toolbox::WalletStorageWriter;

/// A transaction of the user `user` under `txid` at `status`.
async fn transaction(storage: &StorageSqlx, user: i64, txid: &str, status: &str) {
    sqlx::query(
        "INSERT INTO transactions (user_id, txid, status, reference, description, satoshis, \
         version, lock_time, is_outgoing, created_at, updated_at) \
         VALUES (?3, ?1, ?2, ?1 || ?3, 'a spend', -1, 1, 0, 1, \
         CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(txid)
    .bind(status)
    .bind(user)
    .execute(storage.writer())
    .await
    .unwrap();
}

/// The proof request of `txid` at `status`.
async fn request(storage: &StorageSqlx, txid: &str, status: &str) {
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, \
         created_at, updated_at) \
         VALUES (?, ?, 1, '{}', 0, '{}', X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(txid)
    .bind(status)
    .execute(storage.writer())
    .await
    .unwrap();
}

/// The wallet's user, the one `wallet_db` writes.
async fn user(storage: &StorageSqlx) -> i64 {
    sqlx::query_scalar("SELECT MIN(user_id) FROM users")
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

async fn tally(storage: &StorageSqlx) -> i64 {
    month_tally(storage, "app.example", NOW).await.unwrap()
}

/// A payment whose signed bytes the answer carried, then `failed` with its
/// request `invalid` (a retire's word), stays counted; one `failed` with
/// its request `doubleSpend` (a competitor's checked proof) leaves the
/// month.
#[tokio::test]
#[ignore = "red at the base: the tally leaves out every failed payment, its bytes answered or not"]
async fn a_payment_failed_by_a_proven_competitor_leaves_the_month_and_a_retired_one_stays() {
    let (_dir, storage) = wallet_db().await;
    let me = user(&storage).await;
    let (retired, lost) = ("aa".repeat(32), "bb".repeat(32));
    for (txid, req) in [(&retired, "invalid"), (&lost, "doubleSpend")] {
        transaction(&storage, me, txid, "unproven").await;
        request(&storage, txid, req).await;
        spent(&storage, "app.example", Flow::Signed(txid), 1_000, NOW)
            .await
            .unwrap();
    }
    assert_eq!(tally(&storage).await, 2_000);
    sqlx::query("UPDATE transactions SET status = 'failed'")
        .execute(storage.writer())
        .await
        .unwrap();
    assert_eq!(
        tally(&storage).await,
        1_000,
        "the retired payment's bytes left: it stays; the lost one leaves"
    );
}

/// The read is the user's: another user's transaction under the same txid,
/// `failed` with its request `doubleSpend`, takes nothing out of this
/// user's month.
#[tokio::test]
#[ignore = "red at the base: the read joins any user's transaction of the txid"]
async fn another_users_transaction_of_the_same_txid_moves_nothing_in_the_month() {
    let (_dir, storage) = wallet_db().await;
    let me = user(&storage).await;
    storage.find_or_insert_user(&"03".repeat(33)).await.unwrap();
    let txid = "cc".repeat(32);
    transaction(&storage, me, &txid, "unproven").await;
    let stranger: i64 = sqlx::query_scalar("SELECT MAX(user_id) FROM users")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_ne!(stranger, me);
    transaction(&storage, stranger, &txid, "failed").await;
    request(&storage, &txid, "doubleSpend").await;
    spent(&storage, "app.example", Flow::Signed(&txid), 700, NOW)
        .await
        .unwrap();
    assert_eq!(tally(&storage).await, 700);
}

/// The owner's view: a spending row's JSON carries `unsettledThisMonth`
/// only while a payment whose bytes left is not yet proven; with none it
/// is the keys it was.
#[tokio::test]
#[ignore = "red at the base: the owner's view names no signed and unsettled sum"]
async fn the_owners_view_names_the_unsettled_sum_only_above_zero() {
    let (_dir, storage) = wallet_db().await;
    let me = user(&storage).await;
    let granting = Granting {
        originator: "app.example",
        power: &Power::Spending,
        amount: Some(10_000),
        expiry: 0,
    };
    grant(&storage, &granting, NOW).await.unwrap();
    let grant_json = |storage: StorageSqlx| async move {
        let rows = listing(&storage, true, NOW).await.unwrap();
        let shown = Shown::listed(&storage, rows, NOW).await.unwrap();
        serde_json::to_value(shown.json()).unwrap()["grants"][0].clone()
    };
    let none = grant_json(storage.clone()).await;
    let keys: Vec<&str> = none
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut base = [
        "originator",
        "rawOriginator",
        "kind",
        "key",
        "state",
        "amount",
        "spentThisMonth",
        "ceilingReached",
        "grantedAt",
        "expiry",
        "revokedAt",
    ];
    base.sort_unstable();
    assert_eq!(keys, base, "no unsettled sum: the base's keys");

    let (proven, open) = ("dd".repeat(32), "ee".repeat(32));
    transaction(&storage, me, &proven, "completed").await;
    transaction(&storage, me, &open, "nosend").await;
    for (txid, sats) in [(&proven, 4_000), (&open, 2_500)] {
        spent(&storage, "app.example", Flow::Signed(txid), sats, NOW)
            .await
            .unwrap();
    }
    spent(&storage, "app.example", Flow::Deferred("cmVm"), 100, NOW)
        .await
        .unwrap();
    let some = grant_json(storage.clone()).await;
    assert_eq!(some["spentThisMonth"], 6_600);
    assert_eq!(
        some["unsettledThisMonth"], 2_500,
        "the proven payment is settled; the unsigned template's bytes never left"
    );

    sqlx::query("UPDATE transactions SET status = 'completed'")
        .execute(storage.writer())
        .await
        .unwrap();
    let settled = grant_json(storage).await;
    assert!(settled.get("unsettledThisMonth").is_none(), "{settled}");
}

/// A store an earlier beta build made holds `origin_spends` without the
/// month's marks: the next open adds `left_at` and `user_id` once, marks a
/// row holding a txid as left at its own time and gives every row the
/// store's one user; a second open writes nothing.
#[tokio::test]
async fn an_earlier_builds_spends_gain_their_marks_once() {
    let (_dir, storage) = wallet_db().await;
    ensure(&storage).await.unwrap();
    for sql in [
        "DROP TABLE origin_spends",
        "CREATE TABLE origin_spends (spend_id INTEGER PRIMARY KEY, originator TEXT NOT NULL, \
         month TEXT NOT NULL, txid TEXT, reference TEXT, satoshis INTEGER NOT NULL, \
         at INTEGER NOT NULL, CHECK (txid IS NOT NULL OR reference IS NOT NULL))",
        "CREATE INDEX origin_spends_month ON origin_spends (originator, month)",
        "INSERT INTO origin_spends (originator, month, txid, reference, satoshis, at) VALUES \
         ('app.example', '2026-11', 'aa', NULL, 1000, 11), \
         ('app.example', '2026-11', NULL, 'cmVm', 20, 12)",
    ] {
        sqlx::query(sql).execute(storage.writer()).await.unwrap();
    }
    assert!(ensure(&storage).await.unwrap(), "the marks were added");
    let me = user(&storage).await;
    let marks: Vec<(Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT left_at, user_id FROM origin_spends ORDER BY spend_id")
            .fetch_all(storage.pool())
            .await
            .unwrap();
    assert_eq!(marks, vec![(Some(11), Some(me)), (None, Some(me))]);
    assert!(
        !ensure(&storage).await.unwrap(),
        "a second open writes nothing"
    );
    assert_eq!(tally(&storage).await, 1020, "both rows still count");
}
