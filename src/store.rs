//! The store's two doors, as this crate uses them (#44, toolbox 0.11.0).
//!
//! `StorageSqlx` opens two pools over the one file: `pool()` is the READER
//! (several connections, each `PRAGMA query_only = ON`, so a write sent
//! there fails loudly), and the writer is exactly one connection, which
//! this crate never names (#767, `tests/arch_raw_writer.rs`). Every
//! transaction here opens on `write_tx()` (`BEGIN IMMEDIATE` on the writer:
//! the write lock before the first read, so the loser waits instead of
//! answering 517), and every single-statement write is the library's
//! `WriteOne::write_on`, a `write_tx` of its own. Both read, as they begin,
//! whether the store still holds one wallet: a write of this crate's is
//! refused with nothing written once another program has added a second.
//! A read of what is committed is on `pool()`; a read a write depends on is
//! inside that write's `write_tx`.
//! Both pools carry the store's pragmas (`busy_timeout` 5000 among them).
//! No write transaction is held across a service or header await.
//!
//! A store fault that is transient, the store busy, is told apart by its
//! type ([`is_store_busy`]), never by its words.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use sqlx::SqlitePool;

pub mod back_on;
pub mod chain;
pub use chain::{require_chain, ChainMismatch};
pub mod competitors;
pub mod origin_grants;
pub mod refusal_hold;
pub mod respend;
pub mod send_with;
pub mod shared;
pub mod subject;

/// The table `table` has the column `column`, read on the reader. The
/// schema helpers ask this first and send their DDL to the writer only
/// when something is missing, so a read path never queues for the writer.
pub async fn has_column(reader: &SqlitePool, table: &str, column: &str) -> Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pragma_table_info(?) WHERE name = ?")
        .bind(table)
        .bind(column)
        .fetch_one(reader)
        .await?;
    Ok(n > 0)
}

/// The Merkle root and height stored for a proven transaction, if present.
/// The host's transaction view reads this evidence without changing it.
///
/// # Errors
///
/// The reader's `sqlx::Error`, preserving its type for busy classification.
pub async fn stored_proof(reader: &SqlitePool, txid: &str) -> Result<Option<(String, i64)>> {
    sqlx::query_as("SELECT merkle_root, height FROM proven_txs WHERE lower(txid) = ?")
        .bind(txid)
        .fetch_optional(reader)
        .await
        .map_err(anyhow::Error::from)
}

/// Is `txid` out and unproven (`unproven`, `sending`), or an action of ours
/// signed and not handed over (`nosend`, `unprocessed`)? The door's test (#645, #659).
///
/// # Errors
///
/// Propagates a failed read.
pub async fn held_unproven(reader: &SqlitePool, txid: &str) -> Result<bool> {
    let held: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM transactions WHERE txid = ? AND (status IN ('unproven', 'sending') \
         OR (is_outgoing = 1 AND status IN ('nosend', 'unprocessed'))) LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?;
    Ok(held.is_some())
}

/// A received payment's two words, `(transaction, request)`, `None` when no
/// received row holds `txid`.
///
/// # Errors
///
/// Propagates a failed read.
pub async fn received_words(
    reader: &SqlitePool,
    txid: &str,
) -> Result<Option<(String, Option<String>)>> {
    Ok(sqlx::query_as(
        "SELECT t.status, r.status FROM transactions t \
         LEFT JOIN proven_tx_reqs r ON r.txid = t.txid \
         WHERE t.txid = ? AND t.is_outgoing = 0 ORDER BY t.transaction_id DESC LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}

/// The request history of a payment on the store, and the user whose it is.
///
/// # Errors
///
/// Propagates a failed read.
pub async fn request_history(reader: &SqlitePool, txid: &str) -> Result<Option<(String, i64)>> {
    Ok(sqlx::query_as(
        "SELECT r.history, t.user_id FROM proven_tx_reqs r \
         JOIN transactions t ON t.txid = r.txid WHERE r.txid = ? LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}

/// A transaction's stored bytes and BEEF, `(raw_tx, input_beef)`, if the
/// store holds it: what the toolbox builds a spend's BEEF from
/// (`split`'s hold of a coin mined before Genesis, #634). Reads only.
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn stored_tx(reader: &SqlitePool, txid: &str) -> Result<Option<StoredTx>> {
    sqlx::query_as(
        "SELECT raw_tx, input_beef FROM transactions WHERE lower(txid) = ? \
         ORDER BY transaction_id LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await
    .map_err(anyhow::Error::from)
}

/// A transaction's stored `(raw_tx, input_beef)` ([`stored_tx`]).
pub type StoredTx = (Option<Vec<u8>>, Option<Vec<u8>>);

/// Whether `offer` (output ids) holds a coin the toolbox's selection passes
/// over without the label `underReceivedRule`: a received coin (purpose
/// `receive`) whose transaction the toolbox does not hold as `completed`
/// (bsv-wallet-toolbox-rs 0.14.0-beta.9 `RECEIVED_COIN_CLAUSE`,
/// `src/storage/sqlx/create_action/allocation.rs:30`, read on its own
/// columns; the spend gate's offer, #627). Reads only.
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn offer_holds_received_unproven(reader: &SqlitePool, offer: &[i64]) -> Result<bool> {
    // 500 ids a query, well under SQLite's bound on bound parameters.
    for ids in offer.chunks(500) {
        let mut query = sqlx::QueryBuilder::<sqlx::Sqlite>::new(
            "SELECT EXISTS (SELECT 1 FROM outputs o \
             JOIN transactions t ON o.transaction_id = t.transaction_id \
             WHERE COALESCE(o.purpose, '') = 'receive' AND t.status <> 'completed' \
             AND o.output_id IN (",
        );
        let mut list = query.separated(", ");
        for id in ids {
            list.push_bind(*id);
        }
        query.push("))");
        if query.build_query_scalar::<bool>().fetch_one(reader).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// One (heir, dead ancestor) pair of the lineage walk
/// ([`dead_lineage_rows`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageRow {
    /// The heir's txid, as the toolbox stores it.
    pub heir: String,
    /// The heir is an action this wallet made (`is_outgoing`), not one it
    /// received: only a made heir's lineage is read by a rule.
    pub made: bool,
    /// The dead ancestor's txid, or its reference when it was never signed.
    pub ancestor: String,
    /// The ancestor's stored dead word: `conflicted`, `rejected`,
    /// `abandoned` (the tracker's) or `failed` (the toolbox's status).
    pub word: String,
    /// When the ancestor holds a proof (its tracker row's bump, or the
    /// toolbox's `proven_txs` row): the pair the door hands
    /// [`crate::tracker_host::read_creators`] for it, its lowercase txid
    /// and the stored merkle path's bytes. `None`: no proof held, and the
    /// stored word is the only word there is to read.
    pub proof: Option<(String, Option<Vec<u8>>)>,
}

/// The lineage walk of the spend gate
/// ([`crate::spend_gate::lineage_candidates`], #163), one statement on the
/// reader, the user's own (#221): each action of `user_id` a dead candidate's
/// output reaches through `outputs.spent_by`, directly or through other
/// such actions, with that candidate, by the heir's row, then the
/// latest-created ancestor, then a tracker word before a `failed` status.
/// A candidate: the tracker's stored word `conflicted`, `rejected` or
/// `abandoned`, or the toolbox's `failed`, made or received; the gate reads
/// a candidate that holds a proof before it counts it dead. The tracker's
/// rows are keyed by the lowercase txid (the tick's adoption writes
/// `lower(txid)`), so from a transaction the tracker's row is `lower(t.txid)`,
/// and from a tracker's dead word, few in any store, the transaction is found
/// by its txid's index in either case, never by a scan (#757); the proof's
/// row is joined as the door's own reads join it (`p.txid = t.txid`), so
/// the walk and the door find the same proof. `UNION` keeps each (heir,
/// ancestor) pair once, so a cycle in `spent_by` ends the walk; the rows
/// are every such pair, not the nearest per heir, since which candidates
/// stay dead is known only once the gate has read their proofs. A store
/// the tracker never touched has no words: its candidates are the `failed`
/// alone. The walk is the user's (#221): a candidate is a transaction of
/// `user_id` (both selects of `dead`), each step follows an output of
/// `user_id` (`outputs.user_id`), and an heir is a transaction of
/// `user_id`, so another user's dead transaction never marks this user's
/// actions, whatever `spent_by` links the store holds. Each row says
/// whether its heir is made (`is_outgoing`): the gate reads a candidate's
/// proof only for a made heir, the only kind whose lineage a rule reads.
/// The two seed, two step and final-heir user conditions overlap (any one
/// suffices on toolbox-written rows), since toolbox 0.13.0 writes `spent_by`
/// only to the output owner's own transaction and only clears another
/// user's `spendable`, so a same-user heir reached through another user's
/// transaction cannot occur in one store.
///
/// # Errors
///
/// The store's error when the read fails.
pub async fn dead_lineage_rows(reader: &SqlitePool, user_id: i64) -> Result<Vec<LineageRow>> {
    // The tracker's words, and its bump beside a `failed` status, when the
    // tracker's table holds words at all.
    let (words, failed_bump, failed_join) = if has_column(reader, "tracker_states", "word").await? {
        (
            "SELECT t.transaction_id, COALESCE(t.txid, t.reference), s.word, 0, lower(t.txid), \
                    s.bump IS NOT NULL OR p.txid IS NOT NULL, p.merkle_path \
             FROM tracker_states s CROSS JOIN transactions t ON t.txid IN (s.txid, upper(s.txid)) \
             LEFT JOIN proven_txs p ON p.txid = t.txid \
             WHERE s.word IN ('conflicted', 'rejected', 'abandoned') AND t.user_id = ?1 UNION ",
            "s.bump IS NOT NULL",
            "LEFT JOIN tracker_states s ON s.txid = lower(t.txid)",
        )
    } else {
        ("", "0", "")
    };
    let sql = format!(
        "WITH RECURSIVE \
           dead(transaction_id, name, word, rank, txid, held, merkle_path) AS ( \
             {words} \
             SELECT t.transaction_id, COALESCE(t.txid, t.reference), 'failed', 1, lower(t.txid), \
                    {failed_bump} OR p.txid IS NOT NULL, p.merkle_path \
             FROM transactions t \
             LEFT JOIN proven_txs p ON p.txid = t.txid {failed_join} \
             WHERE t.status = 'failed' AND t.user_id = ?1), \
           heir(transaction_id, ancestor) AS ( \
             SELECT o.spent_by, d.transaction_id FROM dead d \
             JOIN outputs o ON o.transaction_id = d.transaction_id \
             WHERE o.spent_by IS NOT NULL AND o.user_id = ?1 \
             UNION \
             SELECT o.spent_by, h.ancestor FROM heir h \
             JOIN outputs o ON o.transaction_id = h.transaction_id \
             WHERE o.spent_by IS NOT NULL AND o.user_id = ?1) \
         SELECT t.txid, t.is_outgoing != 0, d.name, d.word, d.txid, d.held, d.merkle_path \
         FROM heir h \
         JOIN transactions t ON t.transaction_id = h.transaction_id \
         JOIN dead d ON d.transaction_id = h.ancestor \
         WHERE t.txid IS NOT NULL AND t.user_id = ?1 \
         ORDER BY h.transaction_id, d.transaction_id DESC, d.rank"
    );
    let rows: Vec<LineageTuple> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .fetch_all(reader)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |(heir, made, ancestor, word, txid, held, path)| LineageRow {
                heir,
                made,
                ancestor,
                word,
                proof: txid.filter(|_| held).map(|txid| (txid, path)),
            },
        )
        .collect())
}

/// A row of [`dead_lineage_rows`]' statement: the heir's txid, whether it
/// is made, the ancestor's name and word, its lowercase txid, whether it
/// holds a proof, and the stored merkle path.
type LineageTuple = (
    String,
    bool,
    String,
    String,
    Option<String>,
    bool,
    Option<Vec<u8>>,
);

/// One store per file per process (F9 (b) of the #44 CLI review): the file
/// opened once, made available, and answered as two handles of the one
/// store, the first for the `Wallet` (which takes its store by value), the
/// second for the `Monitor` and the chain feed (which take an `Arc`). A
/// `StorageSqlx` clone shares the reader, the one-connection writer, the
/// in-flight reservations and every other piece of state (toolbox 0.11.0),
/// so every writer in the process queues on the one fair writer pool, never
/// on SQLite's busy handler between two pools. A store that holds another
/// wallet than `identity_key`'s is refused as soon as it is open
/// ([`shared::require_wallet_of`]): before it is made available, before
/// this version's first-open marker, and before anything its caller starts
/// on it (the holds' upgrade pass, the monitor, the feed).
pub async fn open_shared(
    db: &str,
    identity_key: &str,
    options: bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions,
) -> Result<(
    bsv_wallet_toolbox::StorageSqlx,
    std::sync::Arc<bsv_wallet_toolbox::StorageSqlx>,
)> {
    use bsv_wallet_toolbox::WalletStorageWriter;
    let chain = options.chain;
    let store = bsv_wallet_toolbox::StorageSqlx::open_with_options(db, options)
        .await
        .map_err(shared::not_opened(db))?;
    shared::require_wallet_of(&store, db, identity_key).await?;
    store.make_available().await?;
    require_chain(&store, db, chain)?;
    first_open(&store).await?;
    let monitors = std::sync::Arc::new(store.clone());
    Ok((store, monitors))
}

/// Record this version's first open of `store`, once a store
/// ([`refusal_hold::beaten::mark_first_open`]): run by the writers alone, at
/// their open and before they act: `init`, `serve`, `daemon`, each tenant of
/// `serve-fleet`, `tick`, `tracker-tick`, and every command that spends,
/// receives or settles (`main`'s `open_to_write`). A command that reads, or
/// a dry run, never does. One read once it is on record.
///
/// # Errors
///
/// A failed read or write: the store is then not opened.
pub async fn first_open(store: &bsv_wallet_toolbox::StorageSqlx) -> Result<()> {
    let now = chrono::Utc::now().timestamp();
    refusal_hold::beaten::mark_first_open(store, now).await?;
    Ok(())
}

/// Is `e` the store busy: SQLite's `SQLITE_BUSY` (primary code 5, 517
/// included) or the writer not acquired within its ceiling? Read by type:
/// a `sqlx::Error` in the chain with SQLite's busy code, or the toolbox's
/// typed `StoreBusy` (from `write_tx`, or from `write_on`, which is a
/// `write_tx` of its own). A pool's
/// `PoolTimedOut` alone is not: it does not say which pool timed out, and
/// the reader's is a plain storage fault. Never by the error's words.
pub fn is_store_busy(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        if let Some(sqlx_error) = cause.downcast_ref::<sqlx::Error>() {
            return sqlx_is_busy(sqlx_error);
        }
        matches!(
            cause.downcast_ref::<bsv_wallet_toolbox::Error>(),
            Some(bsv_wallet_toolbox::Error::StoreBusy { .. })
        )
    })
}

/// A `sqlx::Error` that is the store busy: SQLite code 5 by its primary
/// code. The writer's acquire timeout is typed at the acquire (`write_tx`,
/// `write_on`); a bare `PoolTimedOut` is not busy.
pub fn sqlx_is_busy(e: &sqlx::Error) -> bool {
    match e {
        sqlx::Error::Database(db) => db
            .code()
            .and_then(|code| code.parse::<i64>().ok())
            .is_some_and(|code| code & 0xff == 5),
        _ => false,
    }
}

/// End the dead-row pauses at a tip of the daemon's feed (#328 (1)): each
/// tracked creator the tracker's adoption pass marked (a row with no
/// `bump` whose transaction the toolbox holds `completed` with a stored
/// proof, its pause running) is due at `now`, so the next pass checks it
/// again, as the served pass's header move does through `moved_from`. Its
/// `asks` stand, so a check that fails again pauses one doubling longer.
/// A row of the tick's own (an unproven transaction under its re-ask
/// pause) is not one of them; `handed` stands beside `built`. The rows changed.
///
/// # Errors
///
/// The executor's `sqlx::Error`.
pub async fn end_dead_row_pauses<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    executor: E,
    now: i64,
) -> Result<u64> {
    let ended = sqlx::query(
        "UPDATE tracker_states SET next_ask_at = ? \
         WHERE bump IS NULL AND next_ask_at > ? \
           AND word IN ('rejected', 'conflicted', 'abandoned', 'unknown', 'built', 'handed') \
           AND txid IN (SELECT lower(t.txid) FROM transactions t \
                        JOIN proven_txs p ON p.proven_tx_id = t.proven_tx_id \
                        WHERE t.txid IS NOT NULL AND t.status = 'completed')",
    )
    .bind(now)
    .bind(now)
    .execute(executor)
    .await?;
    Ok(ended.rows_affected())
}

/// The condition that a row of `tracker_states` is `mined` at one of the
/// heights bound as a JSON array.
pub const MINED_AT_ONE_OF: &str = "(word = 'mined' AND height IN (SELECT value FROM json_each(?)))";

/// The heights of the mined rows the tracker's ring of tips does not vouch for
/// (#799): this key of `tracker_meta`, a JSON array of heights, each once. A
/// row's word and its height's record are one write, and so are the ring and
/// what it vouches for. It holds what was proven since the ring was last
/// written: a pass without the chain-event feed empties it but for what it
/// proved itself (`crate::tracker_host`'s `reread`).
const UNVOUCHED_KEY: &str = "tips_unvouched";

/// A height the tracker's `mined` rows are at, with the hash of the header
/// they keep; none where two of them keep different ones, or one keeps none.
pub type MinedBlock = (u32, Option<String>);

/// The row of `txid` is being written `mined` in the block `hash` at `height`:
/// unless it reads so already, the ring does not vouch for that height. In the
/// caller's write, ahead of the row's.
///
/// # Errors
///
/// A failed write.
pub async fn record_unvouched_on(
    conn: &mut sqlx::SqliteConnection,
    txid: &str,
    height: i64,
    hash: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO tracker_meta (key, value) SELECT ?1, json_array(?2) \
         WHERE NOT EXISTS (SELECT 1 FROM tracker_states \
                           WHERE txid = ?3 AND word = 'mined' AND height = ?2 AND header_hash = ?4) \
         ON CONFLICT(key) DO UPDATE SET value = json_insert(value, '$[#]', ?2) \
         WHERE ?2 NOT IN (SELECT j.value FROM json_each(tracker_meta.value) j)",
    )
    .bind(UNVOUCHED_KEY)
    .bind(height)
    .bind(txid)
    .bind(hash)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The heights recorded; none on a store that never recorded one.
///
/// # Errors
///
/// A failed read, or a value that is no array of heights.
pub async fn unvouched_heights<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    executor: E,
) -> Result<BTreeSet<u32>> {
    let stored: Option<String> = sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = ?")
        .bind(UNVOUCHED_KEY)
        .fetch_optional(executor)
        .await?;
    Ok(match stored {
        Some(stored) => serde_json::from_str(&stored)?,
        None => BTreeSet::new(),
    })
}

/// In the write of the ring: forget each recorded height no `mined` row is at
/// any more, and each whose rows all keep the hash `stand` found there. What
/// another writer turned `mined` since that look stays recorded, by its hash or
/// its height. A height of `replaced` a row still reads `mined` at (one held as
/// stored) is recorded.
///
/// # Errors
///
/// A failed read or write.
pub async fn vouch_on(
    conn: &mut sqlx::SqliteConnection,
    stand: &[(u32, String)],
    replaced: &[u32],
) -> Result<()> {
    let recorded = unvouched_heights(&mut *conn).await?;
    let mut looked_at = recorded.clone();
    looked_at.extend(replaced);
    if looked_at.is_empty() {
        return Ok(());
    }
    let stand: BTreeMap<u32, &String> = stand.iter().map(|(at, hash)| (*at, hash)).collect();
    let left: BTreeSet<u32> = mined_blocks_at(&mut *conn, &looked_at)
        .await?
        .into_iter()
        .filter(|(height, kept)| kept.is_none() || kept.as_ref() != stand.get(height).copied())
        .map(|(height, _)| height)
        .collect();
    if left != recorded {
        sqlx::query(
            "INSERT INTO tracker_meta (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(UNVOUCHED_KEY)
        .bind(serde_json::to_string(&left)?)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The blocks of the `mined` rows above `floor` when one is given, the highest
/// first.
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn mined_blocks_above<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    executor: E,
    floor: Option<u32>,
) -> Result<Vec<MinedBlock>> {
    let floor = floor.map_or(-1, i64::from).to_string();
    mined_blocks(
        executor,
        "word = 'mined' AND height > CAST(? AS INTEGER)",
        floor,
    )
    .await
}

/// The blocks of the `mined` rows at `heights`, the highest first.
///
/// # Errors
///
/// The executor's `sqlx::Error`.
pub async fn mined_blocks_at<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    executor: E,
    heights: &BTreeSet<u32>,
) -> Result<Vec<MinedBlock>> {
    mined_blocks(executor, MINED_AT_ONE_OF, serde_json::to_string(heights)?).await
}

async fn mined_blocks<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    executor: E,
    which: &str,
    bound: String,
) -> Result<Vec<MinedBlock>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT height, CASE WHEN COUNT(DISTINCT header_hash) = 1 \
                              AND COUNT(header_hash) = COUNT(*) THEN MIN(header_hash) END \
         FROM tracker_states WHERE {which} GROUP BY height ORDER BY height DESC"
    )))
    .bind(bound)
    .fetch_all(executor)
    .await?)
}

/// A record the wallet owes itself for one of its own transactions, as
/// the tracker's row keeps it (`tracker_states.on_accept`, #638): the row's
/// txid, the word it last stored, its stored merkle path, the
/// `internalizeAction` arguments, whether an announce is still pending for
/// it, and the tally of the tries a pass has made (`tracker_meta`, key
/// `owed:<txid>`), if any.
pub type OwedRecord = (String, String, Option<String>, String, bool, Option<String>);

/// Every record the wallet owes itself, by txid. Reads only.
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn owed_records(reader: &SqlitePool) -> Result<Vec<OwedRecord>> {
    sqlx::query_as(
        "SELECT s.txid, s.word, s.bump, s.on_accept, s.reannounce_at IS NOT NULL, m.value \
         FROM tracker_states s LEFT JOIN tracker_meta m ON m.key = 'owed:' || s.txid \
         WHERE s.on_accept IS NOT NULL ORDER BY s.txid",
    )
    .fetch_all(reader)
    .await
    .map_err(anyhow::Error::from)
}

/// Keep the tally of the tries a pass has made at `txid`'s owed record.
///
/// # Errors
///
/// The connection's `sqlx::Error`.
pub async fn set_owed_tries(
    conn: &mut sqlx::SqliteConnection,
    txid: &str,
    tally: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO tracker_meta (key, value) VALUES ('owed:' || ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(txid)
    .bind(tally)
    .execute(conn)
    .await?;
    Ok(())
}

/// The wallet has made the record it owed itself for `txid`: the record
/// leaves the row, with any announce still pending for it and its tally.
///
/// # Errors
///
/// The connection's `sqlx::Error`.
pub async fn drop_owed_record(conn: &mut sqlx::SqliteConnection, txid: &str) -> Result<()> {
    sqlx::query(
        "UPDATE tracker_states SET on_accept = NULL, reannounce_beef = NULL, \
            reannounce_at = NULL WHERE txid = ?",
    )
    .bind(txid)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM tracker_meta WHERE key = 'owed:' || ?")
        .bind(txid)
        .execute(conn)
        .await?;
    Ok(())
}

/// The tracker's record of the adoption pass's failing checks (#328): per
/// creator whose check of the toolbox's proof fails, the state last
/// reported (`reported`: the fault's class and the stored path's digest),
/// and a could-not-look fault's backoff (`asks`, `next_at`: the creator is
/// not selected again before it). A creator holds a row only while its
/// check fails; the adoption pass reads it through its own selection.
///
/// # Errors
///
/// The executor's `sqlx::Error`.
pub async fn ensure_adopt_checks(conn: &mut sqlx::SqliteConnection) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS tracker_adopt_checks (\
            txid TEXT PRIMARY KEY, \
            reported TEXT NOT NULL, \
            asks INTEGER NOT NULL DEFAULT 0, \
            next_at INTEGER)",
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Record that `txid`'s failing check reported the state `reported`, with
/// its backoff (none after a fault that marks the row).
///
/// # Errors
///
/// The connection's `sqlx::Error`.
pub async fn set_adopt_check(
    conn: &mut sqlx::SqliteConnection,
    txid: &str,
    reported: &str,
    asks: u32,
    next_at: Option<i64>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO tracker_adopt_checks (txid, reported, asks, next_at) VALUES (?, ?, ?, ?) \
         ON CONFLICT(txid) DO UPDATE SET reported = excluded.reported, asks = excluded.asks, \
            next_at = excluded.next_at",
    )
    .bind(txid)
    .bind(reported)
    .bind(i64::from(asks))
    .bind(next_at)
    .execute(conn)
    .await?;
    Ok(())
}

/// `txid`'s check no longer fails: its record goes.
///
/// # Errors
///
/// The connection's `sqlx::Error`.
pub async fn drop_adopt_check(conn: &mut sqlx::SqliteConnection, txid: &str) -> Result<()> {
    sqlx::query("DELETE FROM tracker_adopt_checks WHERE txid = ?")
        .bind(txid)
        .execute(conn)
        .await?;
    Ok(())
}

/// An action of this wallet as the command line shows what it holds
/// (#673): its txid (empty for a template not yet signed), its reference,
/// its status, its description, its net satoshis, when it was made (unix
/// seconds), and the inputs it holds, the outputs whose `spent_by` names
/// it: how many and their satoshis. An abort gives exactly those back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldBy {
    /// The txid, lowercase hex; empty for a template not yet signed.
    pub txid: String,
    /// The reference the toolbox gave it.
    pub reference: String,
    /// The transaction's status (`nosend` for a prepared action).
    pub status: String,
    /// The action's description.
    pub description: String,
    /// The action's net satoshis, as the listing shows them.
    pub satoshis: i64,
    /// When it was made, in unix seconds.
    pub created_at: i64,
    /// How many outputs it holds as inputs.
    pub held_inputs: i64,
    /// The satoshis of the outputs it holds.
    pub held_satoshis: i64,
}

/// A [`HeldBy`]'s row, in [`HELD_BY_COLUMNS`]' order.
type HeldByRow = (String, String, String, String, i64, i64, i64, i64);

impl From<HeldByRow> for HeldBy {
    fn from(r: HeldByRow) -> Self {
        Self {
            txid: r.0,
            reference: r.1,
            status: r.2,
            description: r.3,
            satoshis: r.4,
            created_at: r.5,
            held_inputs: r.6,
            held_satoshis: r.7,
        }
    }
}

/// The columns of a [`HeldBy`], over `transactions t`.
const HELD_BY_COLUMNS: &str = "SELECT COALESCE(lower(t.txid), '') AS txid, t.reference, \
     t.status, t.description, t.satoshis, \
     CAST(COALESCE(strftime('%s', t.created_at), 0) AS INTEGER) AS created_at, \
     (SELECT COUNT(*) FROM outputs o \
      WHERE o.spent_by = t.transaction_id AND o.user_id = t.user_id) AS held_inputs, \
     (SELECT COALESCE(SUM(o.satoshis), 0) FROM outputs o \
      WHERE o.spent_by = t.transaction_id AND o.user_id = t.user_id) AS held_satoshis \
     FROM transactions t WHERE t.user_id = ";

/// Every prepared, unsent action of the user `user_id` (#673): a `noSend`
/// transaction, signed and never sent (status `nosend`), from the oldest,
/// with the inputs it holds. A prepared action keeps its inputs reserved
/// until it is sent or aborted; nothing ages it out. Reads only, every
/// row of the store (no page).
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn prepared_actions(reader: &SqlitePool, user_id: i64) -> Result<Vec<HeldBy>> {
    let mut query = sqlx::QueryBuilder::new(HELD_BY_COLUMNS);
    query.push_bind(user_id);
    query.push(" AND t.status = 'nosend' ORDER BY t.transaction_id");
    let rows: Vec<HeldByRow> = query.build_query_as().fetch_all(reader).await?;
    Ok(rows.into_iter().map(HeldBy::from).collect())
}

/// The action of the user `user_id` that `name` names, as the toolbox's
/// abort resolves it: its reference, else, when `name` is a txid, its
/// txid; with the inputs it holds. Reads only.
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn held_by(reader: &SqlitePool, user_id: i64, name: &str) -> Result<Option<HeldBy>> {
    let mut query = sqlx::QueryBuilder::new(HELD_BY_COLUMNS);
    query.push_bind(user_id);
    query.push(" AND t.reference = ");
    query.push_bind(name);
    let found: Option<HeldByRow> = query.build_query_as().fetch_optional(reader).await?;
    if let Some(found) = found {
        return Ok(Some(found.into()));
    }
    if name.len() != 64 || !name.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(None);
    }
    let mut query = sqlx::QueryBuilder::new(HELD_BY_COLUMNS);
    query.push_bind(user_id);
    query.push(" AND lower(t.txid) = ");
    query.push_bind(name.to_ascii_lowercase());
    let found: Option<HeldByRow> = query.build_query_as().fetch_optional(reader).await?;
    Ok(found.map(HeldBy::from))
}

#[cfg(test)]
mod chain_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_typed_busy_is_busy() {
        // A bare pool timeout does not say which pool: not busy.
        assert!(!is_store_busy(&anyhow::Error::new(
            sqlx::Error::PoolTimedOut
        )));
        assert!(is_store_busy(&anyhow::Error::new(
            bsv_wallet_toolbox::Error::StoreBusy {
                reason: bsv_wallet_toolbox::StoreBusyReason::WriterNotAcquired,
            }
        )));
        assert!(is_store_busy(
            &anyhow::Error::new(bsv_wallet_toolbox::Error::StoreBusy {
                reason: bsv_wallet_toolbox::StoreBusyReason::WriterNotAcquired,
            })
            .context("spend gate: hold")
        ));
        // The words alone are no signal.
        assert!(!is_store_busy(&anyhow::anyhow!(
            "Store busy: database is locked (code: 517)"
        )));
        assert!(!is_store_busy(&anyhow::Error::new(
            sqlx::Error::RowNotFound
        )));
    }

    /// F9 (a) of the #44 CLI review: the writer not acquired within the
    /// store's ceiling is busy, typed by the library at both of this
    /// crate's write roads (`write_on`, one statement; `write_tx`, several):
    /// the mapping this crate's own acquire carried until #767. A reader's
    /// acquire timeout is a plain storage fault.
    #[tokio::test]
    async fn only_the_writers_acquire_timeout_is_busy() {
        use bsv_wallet_toolbox::WriteOne;
        let storage = crate::test_support::file_store().await;
        let held = storage.write_tx().await.unwrap();
        let (one, several) = tokio::join!(
            sqlx::query("CREATE TABLE t (x INTEGER)").write_on(&storage),
            storage.write_tx(),
        );
        let faults = [
            one.map(drop).expect_err("write_on: the one writer is held"),
            several.map(drop).expect_err("write_tx: the same"),
        ];
        for err in faults.map(anyhow::Error::new) {
            assert!(is_store_busy(&err), "{err}");
            assert!(matches!(
                err.downcast_ref::<bsv_wallet_toolbox::Error>(),
                Some(bsv_wallet_toolbox::Error::StoreBusy {
                    reason: bsv_wallet_toolbox::StoreBusyReason::WriterNotAcquired
                })
            ));
        }
        held.rollback().await.unwrap();
        sqlx::query("CREATE TABLE t (x INTEGER)")
            .write_on(&storage)
            .await
            .expect("released, acquired");

        // A reader-shaped pool whose acquire times out.
        let reader = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_millis(50))
            // In memory: a pool of its own, one task, no wallet's store.
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let _held = reader.acquire().await.unwrap();
        let Err(read) = sqlx::query("SELECT 1").fetch_one(&reader).await else {
            panic!("the reader is held");
        };
        assert!(matches!(read, sqlx::Error::PoolTimedOut), "{read}");
        assert!(!is_store_busy(&anyhow::Error::new(read)));
    }

    /// The production half of a source file: everything before its first
    /// `#[cfg(test)]` (a test module opens its own stores).
    fn production(src: &str) -> &str {
        src.split("#[cfg(test)]").next().unwrap_or(src)
    }

    /// The ways a source file can open the wallet file itself.
    fn direct_opens(src: &str) -> usize {
        let src = production(src);
        [
            "StorageSqlx::open(",
            "StorageSqlx::open_with_options(",
            "SqlitePool::connect(",
            ".connect_with(",
        ]
        .iter()
        .map(|door| src.matches(door).count())
        .sum()
    }

    /// D1 of the #44 delta review: each command that runs a Monitor or a
    /// server beside a Wallet opens its file once. The daemon (and
    /// `serve-fleet --daemon`, per seat) opens it only through
    /// `store::open_shared`; `serve` and `serve-fleet` take it from
    /// `WalletContext::load_with`, the one open in `context.rs`. A second
    /// open for the Wallet beside the Monitor's store passes every
    /// behavioural test, so the sources are read here.
    #[test]
    fn the_daemon_tenant_opens_its_file_only_through_open_shared() {
        let tenant = production(include_str!("commands/daemon_tenant.rs"));
        assert_eq!(tenant.matches("StorageSqlx::open(").count(), 0);
        assert_eq!(tenant.matches("store::open_shared(").count(), 1);
        assert_eq!(direct_opens(tenant), 0);
        assert_eq!(tenant.matches("WalletContext").count(), 0);

        let daemon = production(include_str!("commands/daemon.rs"));
        assert_eq!(direct_opens(daemon), 0);
        assert_eq!(daemon.matches("WalletContext").count(), 0);
        assert_eq!(daemon.matches("daemon_tenant::start(").count(), 1);

        let serve = production(include_str!("commands/serve.rs"));
        assert_eq!(direct_opens(serve), 0);
        assert_eq!(serve.matches("open_shared(").count(), 0);

        // Per seat: the daemon's composition or a context, never both.
        let fleet = production(include_str!("commands/serve_fleet.rs"));
        assert_eq!(direct_opens(fleet), 0);
        assert_eq!(fleet.matches("open_shared(").count(), 0);
        assert_eq!(fleet.matches("daemon_tenant::start(").count(), 1);
        assert_eq!(fleet.matches("WalletContext::load_with(").count(), 1);

        let context = production(include_str!("context.rs"));
        assert_eq!(
            context.matches("StorageSqlx::open_with_options(").count(),
            1
        );
        assert_eq!(direct_opens(context), 1);

        let shared = production(include_str!("store.rs"));
        assert_eq!(shared.matches("StorageSqlx::open_with_options(").count(), 1);
    }

    /// D2 of the #44 delta review: no command opens the wallet file beside
    /// its context's store (`reconcile-outputs` once kept its own pool). A
    /// command opens the file itself only when it carries no Wallet at all:
    /// `init` (it creates the file) and `tick` (a Monitor alone), each
    /// exactly once (`repair-chain` too, #682), and `ui` twice: its store, the one
    /// writer its origins view writes through (#414), and its reads' pool,
    /// opened read-only so no SQL writes through it (#440). Every file in
    /// `src/commands/` is read, so a new command is held to the rule too.
    #[test]
    fn no_command_opens_the_wallet_file_beside_its_store() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
        let alone = ["init.rs", "tick.rs", "ui.rs", "repair_chain.rs"];
        let opens = |name: &str| if name == "ui.rs" { 2 } else { 1 };
        let mut read = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            let src = std::fs::read_to_string(&path).unwrap();
            read += 1;
            if alone.contains(&name.as_str()) {
                assert_eq!(direct_opens(&src), opens(&name), "{name} opens its file");
                let prod = production(&src);
                if name == "ui.rs" {
                    assert_eq!(prod.matches("StorageSqlx::open(").count(), 1);
                    assert_eq!(prod.matches(".read_only(true)").count(), 1);
                    assert_eq!(prod.matches(".connect_with(").count(), 1);
                }
                for wallet in ["WalletContext", "Wallet::new(", "open_shared("] {
                    assert!(!prod.contains(wallet), "{name} carries no Wallet");
                }
            } else {
                assert_eq!(direct_opens(&src), 0, "{name} opens the wallet file itself");
            }
        }
        assert!(
            read > 20,
            "read {read} command files from {}",
            dir.display()
        );
        let reconcile = production(include_str!("commands/reconcile_outputs.rs"));
        assert_eq!(direct_opens(reconcile), 0);
        // The pass's one call in the command is handed the context's store.
        let handed: Vec<&str> = reconcile.split("reconcile_after_close(").skip(1).collect();
        assert_eq!(handed.len(), 1);
        assert!(handed[0].trim_start().starts_with("ctx.wallet.storage(),"));
    }

    /// A real SQLITE_BUSY: two connections on one file, the second asking
    /// for the write lock the first holds, with no busy timeout.
    #[tokio::test]
    async fn sqlites_own_busy_is_busy() {
        use sqlx::{ConnectOptions, Connection};
        let dir = tempfile::TempDir::new().unwrap();
        let options = crate::test_support::no_wait_file(&dir.path().join("busy.db"));
        let mut holder =
            crate::test_support::busy_holder(&options, "CREATE TABLE t (x INTEGER)").await;
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut holder)
            .await
            .unwrap();
        let mut other = options.connect().await.unwrap();
        let err = sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut other)
            .await
            .expect_err("the write lock is held");
        println!("{err}");
        assert!(sqlx_is_busy(&err));
        assert!(is_store_busy(
            &anyhow::Error::new(err).context("spend gate")
        ));
        let write = sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&mut other)
            .await
            .expect_err("still locked");
        assert!(
            sqlx_is_busy(&write),
            "a write under the held lock is busy too"
        );
        sqlx::query("ROLLBACK").execute(&mut holder).await.unwrap();
        // A constraint (2067) is not busy.
        sqlx::query("CREATE UNIQUE INDEX tx ON t (x)")
            .execute(&mut holder)
            .await
            .unwrap();
        sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&mut holder)
            .await
            .unwrap();
        let unique = sqlx::query("INSERT INTO t VALUES (1)")
            .execute(&mut holder)
            .await
            .expect_err("a duplicate");
        assert!(!sqlx_is_busy(&unique), "{unique}");
        holder.close().await.unwrap();
    }
}
