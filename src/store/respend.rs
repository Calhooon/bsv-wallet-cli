//! The respend's record, the host's own table beside the toolbox's:
//! `respend_links`, one row per cancel, the phantom it cancels, its
//! replacement, whether the replacement's proof settled it, and (#660,
//! R8) what the cancel was and under which word: `kind` (`cancel`, the
//! only kind this host builds), `word_at` (the payment's tracker word when
//! the operator said the word) and `said_at` (when, unix seconds). The
//! logic over it is [`crate::respend`]. Beside it, the one read of the
//! broadcast memory the cancel asks ([`seen_in_memory`]).
//!
//! The schema is the writer's alone: the respend runs [`ensure_schema`]
//! before it writes, the place the table has been made since the respend
//! landed. A table an earlier release made gains the three columns once,
//! in one write transaction, so two processes widening one store never
//! add a column twice. A row an earlier release wrote reads `kind =
//! 'cancel'` with no word and no second: it was a cancel, said before the
//! word was asked.
//!
//! An earlier release reads and writes the widened table unchanged: every
//! statement it sends names its columns (`INSERT INTO respend_links
//! (phantom_id,replacement_id)`, its reads of `phantom_id`,
//! `replacement_id` and `settled`, its `UPDATE ... SET settled=1` and its
//! `DELETE`), and its `CREATE TABLE IF NOT EXISTS` finds the table made.
//! A row it writes takes the columns' defaults: `cancel`, no word, no
//! second. `tests` below runs its statements, verbatim, on the widened
//! table.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::SqlitePool;

/// The table as this release makes it.
const TABLE: &str = "CREATE TABLE IF NOT EXISTS respend_links (\
     phantom_id INTEGER PRIMARY KEY REFERENCES transactions(transaction_id), \
     replacement_id INTEGER NOT NULL UNIQUE REFERENCES transactions(transaction_id), \
     settled INTEGER NOT NULL DEFAULT 0, \
     kind TEXT NOT NULL DEFAULT 'cancel', \
     word_at TEXT, \
     said_at INTEGER)";

/// The columns a table an earlier release made gains, each once.
const ADDED: [(&str, &str); 3] = [
    (
        "kind",
        "ALTER TABLE respend_links ADD COLUMN kind TEXT NOT NULL DEFAULT 'cancel'",
    ),
    (
        "word_at",
        "ALTER TABLE respend_links ADD COLUMN word_at TEXT",
    ),
    (
        "said_at",
        "ALTER TABLE respend_links ADD COLUMN said_at INTEGER",
    ),
];

/// Make the table, or widen one an earlier release made, in one write
/// transaction on the store's writer. Idempotent: a table that has every
/// column is left as it is.
///
/// # Errors
///
/// The writer's or a statement's fault (the toolbox's typed busy among
/// them); nothing is changed then.
pub async fn ensure_schema(storage: &StorageSqlx) -> Result<()> {
    let mut tx = storage.write_tx().await?;
    sqlx::query(TABLE).execute(&mut *tx).await?;
    for (column, sql) in ADDED {
        let has: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('respend_links') WHERE name = ?",
        )
        .bind(column)
        .fetch_one(&mut *tx)
        .await?;
        if has == 0 {
            sqlx::query(sql).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Record the cancel of `phantom_id` by `replacement_id`, under the word
/// said at `said_at` while the payment's word was `word_at`, in the
/// caller's write transaction (the one that writes the replacement).
///
/// # Errors
///
/// The statement's fault.
pub async fn record_cancel(
    conn: &mut sqlx::SqliteConnection,
    phantom_id: i64,
    replacement_id: i64,
    word_at: &str,
    said_at: i64,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO respend_links (phantom_id,replacement_id,kind,word_at,said_at) \
         VALUES (?,?,'cancel',?,?)",
    )
    .bind(phantom_id)
    .bind(replacement_id)
    .bind(word_at)
    .bind(said_at)
    .execute(conn)
    .await?;
    Ok(())
}

/// The provider of a broadcast-memory row of `txid` that says the network
/// saw it (`seen`, or a `mined` claim), read on the reader; none when the
/// memory holds no such row or the store has no memory table.
///
/// # Errors
///
/// The reader's fault.
pub async fn seen_in_memory(reader: &SqlitePool, txid: &str) -> Result<Option<String>> {
    if !super::has_column(reader, "broadcast_seen", "status").await? {
        return Ok(None);
    }
    Ok(sqlx::query_scalar(
        "SELECT provider FROM broadcast_seen WHERE txid = ? AND status IN ('seen','mined') \
         ORDER BY provider LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bsv_wallet_toolbox::WalletStorageWriter;

    /// The base's statements over the table (beta `11ff2e75`,
    /// `src/respend.rs`), verbatim: its make, its write, its reads, its
    /// settle and its delete.
    const BASE_TABLE: &str = "CREATE TABLE IF NOT EXISTS respend_links (phantom_id INTEGER PRIMARY KEY REFERENCES transactions(transaction_id), replacement_id INTEGER NOT NULL UNIQUE REFERENCES transactions(transaction_id), settled INTEGER NOT NULL DEFAULT 0)";
    const BASE_INSERT: &str = "INSERT INTO respend_links (phantom_id,replacement_id) VALUES (?,?)";
    const BASE_SETTLE: &str = "UPDATE respend_links SET settled=1 WHERE phantom_id=?";
    const BASE_READ: &str =
        "SELECT phantom_id,replacement_id,settled FROM respend_links WHERE settled=0";

    async fn store() -> StorageSqlx {
        let storage = StorageSqlx::in_memory().await.unwrap();
        storage
            .migrate("respend-record", &"02".repeat(33))
            .await
            .unwrap();
        storage.make_available().await.unwrap();
        // The links' foreign keys name transactions: two rows to name.
        let (user, _) = storage.find_or_insert_user(&"02".repeat(33)).await.unwrap();
        for txid in ["aa", "bb", "cc", "dd"] {
            sqlx::query("INSERT INTO transactions (user_id,status,reference,is_outgoing,satoshis,description,txid,created_at,updated_at) VALUES (?,'sending',?,1,0,'fixture',?,0,0)")
                .bind(user.user_id).bind(txid).bind(txid.repeat(32))
                .execute(storage.writer()).await.unwrap();
        }
        storage
    }

    /// A link as these tests read it: phantom, settled, kind, word, second.
    type Link = (i64, i64, String, Option<String>, Option<i64>);

    async fn columns(storage: &StorageSqlx) -> Vec<String> {
        sqlx::query_scalar("SELECT name FROM pragma_table_info('respend_links') ORDER BY cid")
            .fetch_all(storage.pool())
            .await
            .unwrap()
    }

    /// A table the base made gains the three columns once; its row reads
    /// `cancel` with no word; a second ensure changes nothing.
    #[tokio::test]
    async fn a_base_table_gains_the_columns_once_and_its_row_reads_cancel() {
        let storage = store().await;
        sqlx::query(BASE_TABLE)
            .execute(storage.writer())
            .await
            .unwrap();
        sqlx::query(BASE_INSERT)
            .bind(1)
            .bind(2)
            .execute(storage.writer())
            .await
            .unwrap();
        ensure_schema(&storage).await.unwrap();
        let widened = columns(&storage).await;
        ensure_schema(&storage).await.unwrap();
        assert_eq!(columns(&storage).await, widened);
        assert_eq!(
            widened,
            [
                "phantom_id",
                "replacement_id",
                "settled",
                "kind",
                "word_at",
                "said_at"
            ]
        );
        let row: (String, Option<String>, Option<i64>) =
            sqlx::query_as("SELECT kind,word_at,said_at FROM respend_links WHERE phantom_id=1")
                .fetch_one(storage.pool())
                .await
                .unwrap();
        assert_eq!(row, ("cancel".into(), None, None));
    }

    /// An earlier release on the widened table: its make finds the table,
    /// its write takes the defaults, its read and its settle run, and the
    /// row this release wrote keeps its word.
    #[tokio::test]
    async fn the_base_statements_run_on_the_widened_table() {
        let storage = store().await;
        ensure_schema(&storage).await.unwrap();
        let mut writer = storage.writer().acquire().await.unwrap();
        record_cancel(&mut writer, 3, 4, "announced", 1_764_000_000)
            .await
            .unwrap();
        drop(writer);
        sqlx::query(BASE_TABLE)
            .execute(storage.writer())
            .await
            .unwrap();
        sqlx::query(BASE_INSERT)
            .bind(1)
            .bind(2)
            .execute(storage.writer())
            .await
            .unwrap();
        let unsettled: Vec<(i64, i64, i64)> = sqlx::query_as(BASE_READ)
            .fetch_all(storage.pool())
            .await
            .unwrap();
        assert_eq!(unsettled, [(1, 2, 0), (3, 4, 0)]);
        sqlx::query(BASE_SETTLE)
            .bind(1)
            .execute(storage.writer())
            .await
            .unwrap();
        let rows: Vec<Link> = sqlx::query_as(
            "SELECT phantom_id,settled,kind,word_at,said_at FROM respend_links ORDER BY phantom_id",
        )
        .fetch_all(storage.pool())
        .await
        .unwrap();
        assert_eq!(
            rows,
            [
                (1, 1, "cancel".into(), None, None),
                (
                    3,
                    0,
                    "cancel".into(),
                    Some("announced".into()),
                    Some(1_764_000_000)
                ),
            ]
        );
    }
}
