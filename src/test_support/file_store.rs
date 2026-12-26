//! The tests' store: a file in a temp directory of its own, as a served
//! wallet's is (#776). An in-memory store's two pools share one cache,
//! where a read is refused at once ("database schema is locked") while a
//! write beside it makes a table; a file has no such refusal.

use std::cell::RefCell;

use bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions;
use bsv_wallet_toolbox::{Chain, StorageSqlx};

thread_local! {
    /// The directories of this thread's stores: removed when the thread
    /// ends, which is when its test does.
    static KEPT: RefCell<Vec<tempfile::TempDir>> = const { RefCell::new(Vec::new()) };
}

/// A new store on a file of its own, not migrated.
pub async fn file_store() -> StorageSqlx {
    file_store_on(Chain::Main).await
}

/// The same on `chain`, as `init` makes one from `--testnet`.
pub async fn file_store_on(chain: Chain) -> StorageSqlx {
    let options = StorageSqlxOptions {
        chain,
        ..StorageSqlxOptions::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("wallet.db");
    KEPT.with_borrow_mut(|kept| kept.push(dir));
    StorageSqlx::open_with_options(file.to_str().unwrap(), options)
        .await
        .unwrap()
}
