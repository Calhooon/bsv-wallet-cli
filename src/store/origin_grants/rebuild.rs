//! The rebuilds of `origin_pending` in place (the design's section (1)):
//! L5a's table gains ids never reused (`AUTOINCREMENT`), and L5b's gains
//! `abandoned_at` with its table `CHECK` (#534); and `origin_spends`
//! gains the marks of its month in place (#692, [`mark_spends`]). SQLite alters neither a key
//! nor a `CHECK`, so each renames the table aside, runs the block, carries
//! every row and the sequence, and drops the old table, inside the
//! transaction `super::ensure` decided it in. Behind the store's boundary,
//! as the parent's statements.

use anyhow::Result;
use sqlx::SqliteConnection;

use super::{create, CARRIED_COLUMNS};

/// Rebuild L5a's `origin_pending` as the block writes it, its ids never
/// reused (`AUTOINCREMENT`), inside the caller's transaction
/// ([`rebuild_pending`]). From the switch (L5b) a row whose caller left is
/// deleted; without the sequence SQLite would give its id to the next
/// request, and an owner answering `#N` from a listing read before the
/// deletion would answer another page's request.
pub(super) async fn sequence_pending(conn: &mut SqliteConnection) -> Result<()> {
    let carried = rebuild_pending(conn, "origin_pending_unsequenced").await?;
    tracing::info!(
        marker = "origin_grants_sequenced",
        carried,
        "origin grants: the pending requests' ids are never reused from now on ({carried} rows \
         carried)"
    );
    Ok(())
}

/// Rebuild L5b's `origin_pending` with the column `abandoned_at` and its
/// table `CHECK` (#534, the design's L8), inside the caller's transaction
/// ([`rebuild_pending`]): SQLite's `ADD COLUMN` cannot add a table
/// `CHECK`, so a moved store and a fresh one hold the same constraint in
/// the same place. Every row is carried with `abandoned_at` NULL, and the
/// table's sequence with it, so no deleted id is given again.
pub(super) async fn window_pending(conn: &mut SqliteConnection) -> Result<()> {
    let carried = rebuild_pending(conn, "origin_pending_l5b").await?;
    tracing::info!(
        marker = "origin_grants_windowed",
        carried,
        "origin grants: a pending request waits for its page's brief reconnect from now on \
         ({carried} rows carried)"
    );
    Ok(())
}

/// Rename `origin_pending` to `aside`, drop its index, run the block, carry
/// every row with its id (`abandoned_at` NULL), carry `aside`'s sequence
/// when it had one, and drop `aside`. Answers the rows carried.
async fn rebuild_pending(conn: &mut SqliteConnection, aside: &str) -> Result<u64> {
    for sql in [
        format!("ALTER TABLE origin_pending RENAME TO {aside}"),
        "DROP INDEX IF EXISTS origin_pending_open".to_string(),
    ] {
        sqlx::query(&sql).execute(&mut *conn).await?;
    }
    create(conn).await?;
    let carried = sqlx::query(&format!(
        "INSERT INTO origin_pending ({CARRIED_COLUMNS}) \
         SELECT {CARRIED_COLUMNS} FROM {aside} ORDER BY pending_id"
    ))
    .execute(&mut *conn)
    .await?
    .rows_affected();
    // The old table's sequence passes the ids it deleted at the top; the
    // carried rows alone would set the new one to the highest kept.
    let seq: Option<i64> = sqlx::query_scalar("SELECT seq FROM sqlite_sequence WHERE name = ?")
        .bind(aside)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some(seq) = seq {
        let raised = sqlx::query(
            "UPDATE sqlite_sequence SET seq = MAX(seq, ?) WHERE name = 'origin_pending'",
        )
        .bind(seq)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if raised == 0 {
            sqlx::query("INSERT INTO sqlite_sequence (name, seq) VALUES ('origin_pending', ?)")
                .bind(seq)
                .execute(&mut *conn)
                .await?;
        }
    }
    sqlx::query(&format!("DROP TABLE {aside}"))
        .execute(&mut *conn)
        .await?;
    Ok(carried)
}

/// The columns a spend row gained for its month (#692): when its signed
/// bytes left (`left_at`, unix seconds; NULL while they never left) and
/// the user whose transaction it is (`user_id`).
pub(super) const SPEND_MARKS: [&str; 2] = ["left_at", "user_id"];

/// How many of [`SPEND_MARKS`] `origin_spends` holds.
pub(super) async fn spend_marks(conn: &mut SqliteConnection) -> Result<usize> {
    let held: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('origin_spends') \
         WHERE name IN ('left_at', 'user_id')",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(usize::try_from(held).unwrap_or(0))
}

/// A store an earlier build made gains [`SPEND_MARKS`] inside the
/// caller's transaction, once: each column added only when it is missing,
/// so a second run writes nothing. The rows it finds are marked as the
/// doors would have marked them: a row holding a txid had its signed bytes
/// answered (the signed path's answer, or `signAction`'s), so it left at
/// its own time; its user is its transaction's, else the store's one user.
pub(super) async fn mark_spends(conn: &mut SqliteConnection) -> Result<()> {
    if spend_marks(conn).await? == SPEND_MARKS.len() {
        return Ok(());
    }
    for (column, add, fill) in [
        (
            "left_at",
            "ALTER TABLE origin_spends ADD COLUMN left_at INTEGER",
            "UPDATE origin_spends SET left_at = at WHERE txid IS NOT NULL",
        ),
        (
            "user_id",
            "ALTER TABLE origin_spends ADD COLUMN user_id INTEGER",
            "UPDATE origin_spends SET user_id = COALESCE(\
                (SELECT MIN(t.user_id) FROM transactions t WHERE t.txid = origin_spends.txid), \
                (SELECT MIN(u.user_id) FROM users u HAVING COUNT(*) = 1))",
        ),
    ] {
        let held: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('origin_spends') WHERE name = ?",
        )
        .bind(column)
        .fetch_one(&mut *conn)
        .await?;
        if held == 0 {
            sqlx::query(add).execute(&mut *conn).await?;
            sqlx::query(fill).execute(&mut *conn).await?;
        }
    }
    tracing::info!(
        marker = "origin_spends_marked",
        "origin grants: a spend row records when its signed bytes left and its user from now on"
    );
    Ok(())
}
