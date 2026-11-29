//! Plantings for the tests of the hold record's doors: a refused payment of
//! ours and its open hold, and another connection's write lock. Real SQLite;
//! nothing reaches the network.

use bsv_wallet_toolbox::StorageSqlx;

/// Our refused payment `txid` under `reference`: `sending`, its request
/// `unsent` with one attempt (no broadcaster's accepting word), as the
/// library leaves a post that drew none. Its transaction row.
pub(crate) async fn refused_payment(
    storage: &StorageSqlx,
    user: i64,
    txid: &str,
    reference: &str,
) -> i64 {
    let row = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'sending', ?, 1, 0, 1, 0, 'refused', ?, X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(user)
    .bind(reference)
    .bind(txid)
    .execute(storage.writer())
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unsent', 1, '{}', 0, '{}', X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(txid)
    .execute(storage.writer())
    .await
    .unwrap();
    row
}

/// Open the hold of `txid` now, by the daemon's road on the definitive
/// absence; a panic when nothing was opened.
pub(crate) async fn hold_open(storage: &StorageSqlx, txid: &str) {
    let now = chrono::Utc::now().timestamp();
    let road = crate::refusal_hold::Road::Daemon;
    let reason = crate::refusal_hold::ABSENCE_REASON;
    let opened = crate::refusal_hold::open(storage, txid, road, reason, now).await;
    assert!(opened.unwrap().is_some(), "the hold of {txid} opened");
}

/// Another connection holding the write lock of the file `db` (`BEGIN
/// IMMEDIATE`), and `storage`'s reader set to answer busy at once.
pub(crate) async fn write_locked(db: &str, storage: &StorageSqlx) -> sqlx::SqliteConnection {
    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(db);
    let holder = super::busy_holder(&options, "BEGIN IMMEDIATE").await;
    super::no_busy_wait(storage.pool()).await;
    holder
}
