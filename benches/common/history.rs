//! A store with a past (#757): `transactions` transactions of a wallet that
//! has been used, in a file. Of them
//!
//! - as many as the caller asks created a coin that is still unspent, as
//!   [`super::Kind`] mixes them (seven in ten mined, two our own unmined
//!   change, one a received payment not yet mined);
//! - [`HOLDS`] are refused payments whose hold is open, each keeping one coin;
//! - as many again as it asks are open payments, out and not yet mined;
//! - the rest are history: one in a hundred of it `failed`, the others
//!   completed with a proof, their change spent by a later one.
//!
//! Every transaction has its request; every mined one its proof and the
//! tracker's row. The history's bytes are random and of a common size (400
//! bytes a transaction, 1,500 its stored BEEF, 420 a proof): the gate reads
//! none of them, but a scan reads past them. The coins' are real, each proof
//! checked against the mock header service.

use super::{
    insert_coin, percentile, services_for, storage_at, Duration, KeyDeriver, MockWalletServices,
    Owner, PathBuf, PrivateKey, StorageSqlx, Utc, WalletStorageWriter,
};
use bsv_tracker::{Clock, Timestamp};
use bsv_wallet_cli::spend_gate::UserCoins;
use bsv_wallet_cli::store::refusal_hold;
use bsv_wallet_cli::tracker_host;

/// The sizes of issue #757, in transactions.
pub const TRANSACTIONS: [usize; 3] = [1_000, 10_000, 100_000];

/// The refused payments whose hold is open.
pub const HOLDS: usize = 3;

/// A clock that stands still, at the store's making.
pub struct Still(pub Timestamp);

impl Clock for Still {
    fn now(&self) -> Timestamp {
        self.0
    }
}

pub struct History {
    pub storage: StorageSqlx,
    pub services: MockWalletServices,
    pub user_id: i64,
    pub transactions: usize,
    /// The unspent coins, and how many of them are mined.
    pub coins: usize,
    pub mined: usize,
    /// The mined coins' heights, the ones a gate read asks headers of.
    pub heights: Vec<u32>,
    pub path: PathBuf,
    _dir: tempfile::TempDir,
}

/// The history's rows: `?1` the user, `?2` how many, `?3` the time.
const PAST: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2) \
     INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, \
       lock_time, description, txid, input_beef, raw_tx, created_at, updated_at) \
     SELECT ?1, CASE WHEN i % 100 = 0 THEN 'failed' ELSE 'completed' END, 'past-' || i, \
       i % 10 <> 0, 0, 1, 0, 'bench', lower(hex(randomblob(32))), randomblob(1500), \
       randomblob(400), ?3, ?3 FROM n";

/// Their proofs, at heights of their own under the coins'.
const PAST_PROOFS: &str = "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, \
       merkle_path, raw_tx, created_at, updated_at) \
     SELECT txid, 600000 + transaction_id, 1, lower(hex(randomblob(32))), \
       lower(hex(randomblob(32))), randomblob(420), raw_tx, created_at, updated_at \
     FROM transactions WHERE status = 'completed' AND reference LIKE 'past-%'";

/// Their change: spent by the next one that did not fail (the last two's by the
/// first); a failed one's is not spendable and spent by none.
const PAST_CHANGE: &str = "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, \
       satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, \
       output_description, derivation_prefix, derivation_suffix, spent_by, created_at, updated_at) \
     SELECT user_id, transaction_id, ?1, 0, 1000 + transaction_id % 5000, randomblob(25), txid, \
       'P2PKH', 0, 1, 'storage', 'change', 'c', 'SfKxPIJNgdI=', 'AAAAAAAAAAA=', \
       CASE WHEN status = 'failed' THEN NULL WHEN transaction_id + 2 > ?2 THEN 1 \
         WHEN (transaction_id + 1) % 100 = 0 THEN transaction_id + 2 \
         ELSE transaction_id + 1 END, \
       created_at, updated_at \
     FROM transactions WHERE reference LIKE 'past-%'";

/// Each payment of the history that is still out: `?1` how many, from the
/// history's end; it is unproven, with no proof and no request yet.
const OPEN: &str = "UPDATE transactions SET status = 'unproven', is_outgoing = 1 \
     WHERE status = 'completed' AND reference LIKE 'past-%' \
       AND transaction_id > ?1 AND transaction_id <= ?2";

/// One request a transaction, its word the transaction's.
const REQUESTS: &str = "INSERT INTO proven_tx_reqs (proven_tx_id, txid, status, attempts, \
       history, notified, notify, raw_tx, input_beef, created_at, updated_at) \
     SELECT p.proven_tx_id, t.txid, CASE t.status WHEN 'failed' THEN 'invalid' \
         WHEN 'unproven' THEN 'unmined' ELSE t.status END, \
       1, '{\"notes\":[]}', 1, '{}', t.raw_tx, t.input_beef, t.created_at, t.updated_at \
     FROM transactions t LEFT JOIN proven_txs p ON p.txid = t.txid";

/// The tracker's row of each mined transaction.
const TRACKED: &str = "INSERT INTO tracker_states (txid, bump, word, height) \
     SELECT txid, lower(hex(merkle_path)), 'mined', height FROM proven_txs";

/// A store of `transactions` transactions: `coins` of them each a coin still
/// unspent, and `open` more out and unmined.
pub async fn history_of(transactions: usize, coins: usize, open: usize) -> History {
    let root = PrivateKey::random();
    let identity = root.public_key().to_hex();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wallet.db");
    let storage = storage_at(&path, Some(&identity)).await;
    let user = storage.find_or_insert_user(&identity).await.unwrap().0;
    let basket = storage.find_or_create_default_basket(user.user_id).await;
    let owner = Owner {
        user_id: user.user_id,
        basket_id: basket.unwrap().basket_id,
        when: Utc::now() - chrono::Duration::minutes(9),
    };
    // The tracker's tables, made by its first use.
    tracker_host::feed_cursor(&storage).await.unwrap();

    let past = i64::try_from(transactions - coins).unwrap();
    let deriver = KeyDeriver::new(Some(root));
    let mut blocks = Vec::new();
    let mut db = storage.write_tx().await.unwrap();
    sqlx::query(PAST)
        .bind(owner.user_id)
        .bind(past)
        .bind(owner.when)
        .execute(&mut *db)
        .await
        .unwrap();
    // The newest of the history are the held payments and, before them, the
    // open ones. One in a hundred of a span is failed, so the span is wide
    // enough to hold `open` that are not.
    let held_from = past - i64::try_from(HOLDS).unwrap() - 2;
    let spread = i64::try_from(open + open.div_ceil(99)).unwrap();
    for (from, to) in [(held_from - spread, held_from), (past - 4, past - 1)] {
        sqlx::query(OPEN)
            .bind(from)
            .bind(to)
            .execute(&mut *db)
            .await
            .unwrap();
    }
    sqlx::query(PAST_PROOFS).execute(&mut *db).await.unwrap();
    sqlx::query(PAST_CHANGE)
        .bind(owner.basket_id)
        .bind(past)
        .execute(&mut *db)
        .await
        .unwrap();
    for i in 0..coins {
        blocks.extend(insert_coin(&mut db, &owner, &deriver, i).await);
    }
    for sql in [REQUESTS, TRACKED] {
        sqlx::query(sql).execute(&mut *db).await.unwrap();
    }
    db.commit().await.unwrap();

    // The refused payments' holds, by the door the wallet opens them with.
    let refused: Vec<(String,)> = sqlx::query_as(
        "SELECT txid FROM transactions WHERE transaction_id > ? AND transaction_id < ?",
    )
    .bind(past - 4)
    .bind(past)
    .fetch_all(storage.pool())
    .await
    .unwrap();
    for (txid,) in &refused {
        let now = owner.when.timestamp();
        refusal_hold::open(&storage, txid, "daemon", "bench", now)
            .await
            .unwrap();
    }
    let holds = refusal_hold::open_holds(storage.pool()).await.unwrap();
    assert_eq!(holds.len(), HOLDS, "the refused payments' holds are open");

    History {
        services: services_for(&blocks),
        user_id: owner.user_id,
        transactions,
        coins,
        mined: blocks.len(),
        heights: blocks.iter().map(|(height, _)| *height).collect(),
        storage,
        path,
        _dir: dir,
    }
}

impl History {
    pub fn coins(&self) -> UserCoins<'_> {
        UserCoins::new(&self.storage, self.user_id)
    }
}

/// Whether to measure: `cargo bench` says so with `--bench`. Anything else
/// (`cargo test --benches`) runs each routine once, on the smallest store.
pub fn measuring() -> bool {
    let args: Vec<String> = std::env::args().collect();
    args.iter().any(|a| a == "--bench") && !args.iter().any(|a| a == "--test")
}

/// The stores to run on.
pub fn sizes() -> &'static [usize] {
    if measuring() {
        &TRANSACTIONS
    } else {
        &TRANSACTIONS[..1]
    }
}

/// `n` when measuring, else one.
pub fn runs(n: usize) -> usize {
    if measuring() {
        n
    } else {
        1
    }
}

/// `took`'s median and spread, on one line under `name`.
pub fn line(name: &str, mut took: Vec<Duration>) -> Duration {
    took.sort();
    let us = |p| percentile(&took, p).as_secs_f64() * 1e6;
    println!(
        "{name}: median {:.1} us (p5 {:.1}, p95 {:.1}, slowest {:.1}) over {} runs",
        us(50),
        us(5),
        us(95),
        us(100),
        took.len()
    );
    percentile(&took, 50)
}
