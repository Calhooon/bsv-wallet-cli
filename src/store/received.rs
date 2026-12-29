//! The least word the store takes a received payment on (`RECEIVED_TAKE`), as
//! the wallet library keeps it: read to be shown, never to decide.

use bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions;
use bsv_wallet_toolbox::{ReceivedTake, StorageSqlx, WalletStorageProvider};

/// The value the store at `db` keeps, by the library's own read
/// ([`WalletStorageProvider::received_take`]); `None` where there is no file
/// yet, which is not made. Nothing is made available and nothing written.
///
/// # Errors
///
/// The open's refusal ([`super::shared::not_opened`]) or the read's fault.
pub async fn kept_take(
    db: &str,
    options: StorageSqlxOptions,
) -> anyhow::Result<Option<ReceivedTake>> {
    if !std::path::Path::new(db).is_file() {
        return Ok(None);
    }
    let store = StorageSqlx::open_with_options(db, options)
        .await
        .map_err(super::shared::not_opened(db))?;
    let kept = store.received_take().await;
    store.close().await;
    Ok(Some(kept?))
}
