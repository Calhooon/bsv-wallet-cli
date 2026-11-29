//! The hold record's reads and write for a release that meets a post: the
//! close step's one read of the open holds and of the holds the operator
//! ended ([`holds_to_close`]), the end of such a hold undone when its
//! payment was posted after the release ([`reopen_released`]), and the
//! payment's two words read again after the retire ([`payment_words`]);
//! with the test builds' seam in the retire.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::SqlitePool;

use super::{hold_of, hold_rows, readable, OpenHold};

/// The close step's one read: every open hold, and beside them every hold
/// ended `operator` whose payment is alive again, whenever it ended (the
/// hold's whole life), with its end's time (its words the payment's now),
/// so a payment posted after its release is seen however late the post
/// lands; a released hold whose payment stays failed is not fetched. A store without the
/// tables answers none and creates none; the read is the one
/// [`open_holds`] makes, its scan of the hold table the same.
///
/// [`open_holds`]: super::open_holds
///
/// # Errors
///
/// A failed read.
pub async fn holds_to_close(reader: &SqlitePool) -> Result<(Vec<OpenHold>, Vec<(OpenHold, i64)>)> {
    if !readable(reader).await? {
        return Ok((Vec::new(), Vec::new()));
    }
    let (mut open, mut released) = (Vec::new(), Vec::new());
    for row in hold_rows(reader, true).await? {
        match hold_of(row) {
            (hold, Some(ended_at)) => released.push((hold, ended_at)),
            (hold, None) => open.push(hold),
        }
    }
    Ok((open, released))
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
pub async fn reopen_released(storage: &StorageSqlx, txid: &str, now: i64) -> Result<bool> {
    let reopened = sqlx::query(
        "UPDATE refusal_holds SET ended_at = NULL, ended_by = NULL, opened_at = ? \
         WHERE txid = ? AND ended_by = 'operator'",
    )
    .bind(now)
    .bind(txid)
    .execute(&mut *crate::store::writer(storage).await?)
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
