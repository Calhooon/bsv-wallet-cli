//! The hold record's reads and write for a release that meets a post: the
//! holds the operator ended whose payment is alive again ([`alive_again`]),
//! the end of such a hold undone ([`reopen_alive`]), and the
//! payment's two words read again after the retire ([`payment_words`]);
//! with the test builds' seam in the retire.

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use sqlx::SqlitePool;

use super::{hold_of, hold_rows, readable, OpenHold};

/// Every hold ended `operator` whose payment is alive again ([`HOLD_ROWS`],
/// the one reading of that), whenever it ended (the hold's whole life), with
/// its end's time and its payment's words now: a payment posted after its
/// release is seen however late the post lands. One read, of the hold table
/// alone, on a store with no hold the operator ended. The caller knows the
/// record's tables are there ([`readable`]).
///
/// [`HOLD_ROWS`]: super::HOLD_ROWS
/// [`readable`]: super::readable
///
/// # Errors
///
/// A failed read.
pub(super) async fn alive_again(reader: &SqlitePool) -> Result<Vec<(OpenHold, i64)>> {
    let released: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM refusal_holds h WHERE h.ended_by = 'operator')",
    )
    .fetch_one(reader)
    .await?;
    if !released {
        return Ok(Vec::new());
    }
    let rows = hold_rows(reader, true).await?.into_iter().map(hold_of);
    Ok(rows
        .filter_map(|(hold, ended_at)| Some((hold, ended_at?)))
        .collect())
}

/// Open again every hold of [`alive_again`], `opened_at` now. Answers those
/// this call opened, each with the time of its earlier end; a write only when
/// there is one. A store without the tables has none.
///
/// # Errors
///
/// A failed read or write.
pub async fn reopen_alive(storage: &StorageSqlx, now: i64) -> Result<Vec<(OpenHold, i64)>> {
    if !readable(storage.pool()).await? {
        return Ok(Vec::new());
    }
    reopen_needed(storage, now).await
}

/// [`reopen_alive`] on a store known to hold the record's tables.
pub(super) async fn reopen_needed(storage: &StorageSqlx, now: i64) -> Result<Vec<(OpenHold, i64)>> {
    let mut reopened = Vec::new();
    for (hold, earlier_end) in alive_again(storage.pool()).await? {
        if reopen_released(storage, &hold.txid, now).await? {
            let opened_at = now;
            reopened.push((OpenHold { opened_at, ..hold }, earlier_end));
        }
    }
    Ok(reopened)
}

/// Open again the hold of `txid` that the operator ended, its payment
/// posted after the release: its end cleared, `opened_at` now, the inputs
/// it listed kept as its list (the library's retire may have given their
/// columns back, so the store's marks are not read). Answers whether the
/// row was one ended `operator` and is open now.
///
/// # Errors
///
/// A failed write.
async fn reopen_released(storage: &StorageSqlx, txid: &str, now: i64) -> Result<bool> {
    let reopened = sqlx::query(
        "UPDATE refusal_holds SET ended_at = NULL, ended_by = NULL, opened_at = ? \
         WHERE txid = ? AND ended_by = 'operator'",
    )
    .bind(now)
    .bind(txid)
    .write_on(storage)
    .await?
    .rows_affected();
    Ok(reopened > 0)
}

/// The words of `txid`'s transaction and request, read in one read:
/// `(transaction, request)`, each `None` with no row.
///
/// # Errors
///
/// A failed read.
pub async fn payment_words(
    reader: &SqlitePool,
    txid: &str,
) -> Result<(Option<String>, Option<String>)> {
    Ok(sqlx::query_as(
        "SELECT (SELECT status FROM transactions WHERE txid = ?1 LIMIT 1), \
         (SELECT status FROM proven_tx_reqs WHERE txid = ?1 LIMIT 1)",
    )
    .bind(txid)
    .fetch_one(reader)
    .await?)
}

/// The test builds' seam in `release-held`'s retire: a fault in place of
/// the library's retire, or the writes a post the daemon's send loop had
/// taken up makes after it (the request `sending`, the transaction live),
/// landing between the retire's own writes and the command's re-read.
#[cfg(test)]
pub mod seam {
    use std::sync::Mutex;

    use anyhow::Result;
    use bsv_wallet_toolbox::StorageSqlx;

    /// What the seam does at one payment's retire.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum At {
        /// The retire faults: no library write.
        RetireFaults,
        /// After the retire's writes: the request and the transaction
        /// written with these words, `(request, transaction)`.
        AfterTheRetire(&'static str, &'static str),
    }

    /// The seams set, by txid.
    static SEAMS: Mutex<Vec<(String, At)>> = Mutex::new(Vec::new());

    /// Set `at` for `txid`'s next retire.
    ///
    /// # Panics
    ///
    /// When another test panicked holding the seams.
    pub fn set(txid: &str, at: At) {
        SEAMS.lock().unwrap().push((txid.to_ascii_lowercase(), at));
    }

    /// Take the seam set for `txid`, when it is `wanted`.
    ///
    /// # Panics
    ///
    /// When another test panicked holding the seams.
    pub fn take(txid: &str, wanted: fn(At) -> bool) -> Option<At> {
        let mut seams = SEAMS.lock().unwrap();
        let key = txid.to_ascii_lowercase();
        let i = seams.iter().position(|(t, at)| *t == key && wanted(*at))?;
        Some(seams.remove(i).1)
    }

    /// The writes [`At::AfterTheRetire`] makes, when one is set for `txid`.
    ///
    /// # Errors
    ///
    /// A failed write.
    pub async fn after_the_retire(storage: &StorageSqlx, txid: &str) -> Result<()> {
        let Some(At::AfterTheRetire(req, tx)) =
            take(txid, |at| matches!(at, At::AfterTheRetire(..)))
        else {
            return Ok(());
        };
        let mut w = storage.write_tx().await?;
        sqlx::query("UPDATE proven_tx_reqs SET status = ? WHERE txid = ?")
            .bind(req)
            .bind(txid)
            .execute(&mut *w)
            .await?;
        sqlx::query("UPDATE transactions SET status = ? WHERE txid = ?")
            .bind(tx)
            .bind(txid)
            .execute(&mut *w)
            .await?;
        w.commit().await?;
        Ok(())
    }
}
