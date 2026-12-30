//! The wallet library's purge over a test's store, once its records are older
//! than the purge's own age. The tests under `tests/` mount this file by
//! `#[path]`.

#![allow(dead_code)]

use bsv_wallet_toolbox::monitor::tasks::PurgeConfig;
use bsv_wallet_toolbox::storage::PurgeParams;
use bsv_wallet_toolbox::{MonitorStorage, StorageSqlx, WriteOne};

/// Every payment, request and proof last written 400 days ago.
pub async fn long_ago(storage: &StorageSqlx) {
    let when = chrono::Utc::now() - chrono::Duration::days(400);
    for sql in [
        "UPDATE transactions SET updated_at = ?",
        "UPDATE proven_tx_reqs SET updated_at = ?",
        "UPDATE proven_txs SET updated_at = ?",
    ] {
        let aged = sqlx::query(sql).bind(when);
        aged.write_on(storage).await.unwrap();
    }
}

/// The purge of what is more than `days` old, as the monitor's task calls it:
/// how many rows it cleared or deleted.
pub async fn purge(storage: &StorageSqlx, days: u32) -> u32 {
    // Over 0 days old is not what was written this moment.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let library = PurgeConfig::default();
    let params = PurgeParams {
        max_age_days: days,
        purge_completed: library.purge_completed_data,
        purge_failed: library.purge_failed,
    };
    let purged = MonitorStorage::purge_data(storage, params).await;
    purged.unwrap().count
}

/// [`long_ago`], then [`purge`] at the library's own age.
pub async fn purged(storage: &StorageSqlx) -> u32 {
    long_ago(storage).await;
    purge(storage, PurgeConfig::default().max_age_days).await
}
