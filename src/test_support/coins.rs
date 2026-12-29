//! The shared store and mined-coin planters for served and gate tests.

use bsv_sdk::transaction::MerklePath;
use bsv_wallet_toolbox::{StorageSqlx, WalletStorageWriter, WriteOne};
use chrono::Utc;

const LOCK: &str = "76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac";

/// One statement a planter writes.
pub(crate) type Statement<'q> = sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>;

/// Who writes a row a test plants. This wallet: each row one write of its
/// store, which reads, as it begins, whether the store still holds one
/// wallet. Or another program on a connection of its own to the store's
/// file: the one write that does not ask, being what adds the second.
pub(crate) trait Hand {
    /// Run `statement`.
    async fn write(&self, statement: Statement<'_>) -> sqlx::sqlite::SqliteQueryResult;
}

impl Hand for StorageSqlx {
    async fn write(&self, statement: Statement<'_>) -> sqlx::sqlite::SqliteQueryResult {
        statement.write_on(self).await.unwrap()
    }
}

/// A migrated storage for `identity`: (storage, user, basket).
pub(crate) async fn storage_for(identity: &str) -> (StorageSqlx, i64, i64) {
    storage_for_named(identity, "spend-gate").await
}

/// The same planter with the calling suite's storage name preserved.
pub(crate) async fn storage_for_named(identity: &str, name: &str) -> (StorageSqlx, i64, i64) {
    owned_by(crate::test_support::file_store().await, identity, name).await
}

/// The same on the named file `file`, which another program can open too.
pub(crate) async fn storage_at(file: &std::path::Path, identity: &str) -> (StorageSqlx, i64, i64) {
    let storage = StorageSqlx::open(file.to_str().unwrap()).await.unwrap();
    owned_by(storage, identity, "spend-gate").await
}

async fn owned_by(storage: StorageSqlx, identity: &str, name: &str) -> (StorageSqlx, i64, i64) {
    storage.migrate(name, identity).await.unwrap();
    storage.make_available().await.unwrap();
    let (user, _) = storage.find_or_insert_user(identity).await.unwrap();
    let basket = storage
        .find_or_create_default_basket(user.user_id)
        .await
        .unwrap()
        .basket_id;
    (storage, user.user_id, basket)
}

/// One coin: a change output of transaction `txid` in the default basket.
/// `made` is an action of ours (`is_outgoing`); `mined_at` gives the
/// toolbox a stored proof at that height (its root is the txid). It is
/// `minutes_old` and a half: the gate reads an age as a floor of whole
/// minutes on the store's own clock, so an exact five minutes reads 4 or 5
/// (#578, #805), and five and a half reads 5 for the next thirty seconds.
pub(crate) async fn coin(
    storage: &impl Hand,
    (user, basket): (i64, i64),
    txid: &str,
    made: bool,
    mined_at: Option<u32>,
    satoshis: i64,
    minutes_old: i64,
) -> i64 {
    let when = Utc::now() - chrono::Duration::seconds(minutes_old * 60 + 30);
    let status = if mined_at.is_some() {
        "completed"
    } else {
        "unproven"
    };
    let transaction = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, ?, ?, ?, 0, 1, 0, 'gate', ?, ?, ?, ?)",
    )
    .bind(user)
    .bind(status)
    .bind(format!("ref-{}", &txid[..8]))
    .bind(made as i64)
    .bind(txid)
    .bind(crate::test_support::fixture_raw(txid))
    .bind(when)
    .bind(when);
    let tx_row = storage.write(transaction).await.last_insert_rowid();
    if let Some(height) = mined_at {
        let proof = sqlx::query(
            "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, raw_tx, created_at, updated_at) \
             VALUES (?, ?, 0, ?, ?, ?, X'01000000', ?, ?)",
        )
        .bind(txid)
        .bind(height as i64)
        .bind(crate::test_support::fixture_txid(0xbb))
        .bind(txid)
        .bind(MerklePath::from_coinbase_txid(txid.parse().unwrap(), height).to_binary().unwrap())
        .bind(when)
        .bind(when);
        storage.write(proof).await;
    }
    let output = sqlx::query(
        "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, derivation_prefix, derivation_suffix, output_description, created_at, updated_at) \
         VALUES (?, ?, ?, 0, ?, ?, ?, 'P2PKH', 1, 1, 'storage', 'change', 'dGVzdA==', 'Y29pbg==', 'c', ?, ?)",
    )
    .bind(user)
    .bind(tx_row)
    .bind(basket)
    .bind(satoshis)
    .bind(hex::decode(LOCK).unwrap())
    .bind(txid)
    .bind(when)
    .bind(when);
    storage.write(output).await.last_insert_rowid()
}

/// A mined coin the toolbox can carry in a BEEF: a parseable transaction
/// whose stored proof's root is its txid at `height`. (txid, output id).
pub(crate) async fn mined_coin(
    storage: &StorageSqlx,
    (user, basket): (i64, i64),
    seed: u8,
    satoshis: u64,
    height: u32,
) -> (String, i64) {
    mined_coin_with_lock(storage, (user, basket), seed, satoshis, height, LOCK).await
}

pub(crate) async fn mined_coin_with_lock(
    storage: &StorageSqlx,
    (user, basket): (i64, i64),
    seed: u8,
    satoshis: u64,
    height: u32,
    locking_script: &str,
) -> (String, i64) {
    let lock = bsv_sdk::script::LockingScript::from_hex(locking_script).unwrap();
    let mut parent = bsv_sdk::transaction::Transaction::new();
    parent
        .add_input(bsv_sdk::transaction::TransactionInput::new(
            hex::encode([seed; 32]).parse().unwrap(),
            0,
        ))
        .unwrap();
    parent
        .add_output(bsv_sdk::transaction::TransactionOutput::new(satoshis, lock))
        .unwrap();
    let txid = parent.id();
    let id = coin(
        storage,
        (user, basket),
        &txid,
        false,
        Some(height),
        satoshis as i64,
        9,
    )
    .await;
    sqlx::query("UPDATE outputs SET locking_script = ? WHERE output_id = ?")
        .bind(hex::decode(locking_script).unwrap())
        .bind(id)
        .write_on(storage)
        .await
        .unwrap();
    for table in ["transactions", "proven_txs"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET raw_tx = ? WHERE txid = ?"
        )))
        .bind(parent.to_binary())
        .bind(&txid)
        .write_on(storage)
        .await
        .unwrap();
    }
    (txid, id)
}

/// The library's record that the planted payment `txid` arrived over proven
/// parents alone: without one its arrival is not known, and a plain spend
/// waits for its own proof.
pub(crate) async fn arrived_over_proven(storage: &StorageSqlx, txid: &str) {
    let record = sqlx::query(
        "INSERT INTO action_records (transaction_id, txid, over_unproven) \
         SELECT transaction_id, txid, 0 FROM transactions WHERE txid = ? \
         ON CONFLICT(transaction_id) DO UPDATE SET over_unproven = 0",
    );
    record.bind(txid).write_on(storage).await.unwrap();
}
