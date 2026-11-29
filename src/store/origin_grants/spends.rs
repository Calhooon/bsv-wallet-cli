//! The month's tally in `origin_spends` (#414, the design's section (1),
//! W7): the satoshis an originator's admitted spends hold in a UTC month,
//! one row per spend keyed per flow, and the writers the served doors
//! call (`createAction`'s open row, settled or dropped, `signAction`'s
//! txid, `abortAction`'s delete of a row whose bytes never left). The
//! month counts a payment from the answer that carried its signed bytes,
//! or their hand-over to a broadcaster (#692).

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;

use super::{ensure, key_of, month_of, Refused};

/// An originator's month as the tally reads it (#692): what it counts and,
/// of that, what is signed and unsettled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Month {
    /// Every satoshi the month counts, the sum the ceiling is judged on
    /// ([`month_tally`]).
    pub spent: i64,
    /// Of `spent`, the payments whose signed bytes left and that are
    /// neither proven (`completed`) nor shown impossible.
    pub unsettled: i64,
}

/// The month's tally: the satoshis `origin_spends` holds for the
/// originator (any name of its host) in the UTC month of `now` (#692). A
/// row counts from its opening; once its payment's signed bytes left
/// (`left_at`: the answer that carried them, or their hand-over to a
/// broadcaster) neither an abort nor a retire takes it out, and it leaves
/// the month only when its payment can never be mined: its transaction, of
/// the row's user, `failed` with its request `doubleSpend`, the word the
/// wallet library writes when another transaction spending an input of it
/// holds a proof the wallet checked. A row whose bytes never left is
/// deleted by its own road (the toolbox's refusal, a clean refusal
/// answered 502, an abort).
///
/// # Errors
///
/// As [`month`].
pub async fn month_tally(storage: &StorageSqlx, originator: &str, now: i64) -> Result<i64> {
    Ok(month(storage, originator, now).await?.spent)
}

/// The month of `now` for the originator (any name of its host): its
/// tally ([`month_tally`]) and, of it, the signed and unsettled sum.
///
/// # Errors
///
/// [`Refused::NotAnOriginator`], a time outside chrono's range, or the
/// store's error.
pub async fn month(storage: &StorageSqlx, originator: &str, now: i64) -> Result<Month> {
    ensure(storage).await?;
    let (key, _) = key_of(originator)?;
    let (spent, unsettled): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(satoshis), 0), \
                COALESCE(SUM(CASE WHEN left_at IS NOT NULL AND status IS NOT 'completed' \
                             THEN satoshis ELSE 0 END), 0) \
         FROM (SELECT s.satoshis, s.left_at, \
                      (SELECT t.status FROM transactions t \
                       WHERE t.txid = s.txid AND t.user_id = s.user_id \
                       ORDER BY t.transaction_id LIMIT 1) AS status, \
                      EXISTS (SELECT 1 FROM proven_tx_reqs r \
                              WHERE r.txid = s.txid AND r.status = 'doubleSpend') AS lost \
               FROM origin_spends s WHERE s.originator = ? AND s.month = ?) \
         WHERE NOT (status IS 'failed' AND lost)",
    )
    .bind(key)
    .bind(month_of(now)?)
    .fetch_one(storage.pool())
    .await?;
    Ok(Month { spent, unsettled })
}

/// A spend's handle in `origin_spends`, per flow (section (1)): the txid
/// on the signed path, the reference as the door serves it on the deferred
/// one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow<'a> {
    /// `signAndProcess` true (`noSend` or not): the action's txid, hex.
    Signed(&'a str),
    /// `signAndProcess` false: the template's reference.
    Deferred(&'a str),
}

/// The reference an open spend row holds until the toolbox answers (a
/// base64 reference never holds a parenthesis): the row counts in the
/// tally from the moment it is written.
pub const OPEN: &str = "(open)";

/// Tally an admitted spend: one `origin_spends` row of `satoshis` for the
/// originator (any name of its host) in the UTC month of `now`, its flow's
/// key already known, for the store's lowest user (the tests' one wallet).
///
/// # Errors
///
/// As [`open_spend`] and [`settle_spend`].
#[cfg(test)]
pub async fn spent(
    storage: &StorageSqlx,
    originator: &str,
    flow: Flow<'_>,
    satoshis: i64,
    now: i64,
) -> Result<()> {
    let user_id: i64 = sqlx::query_scalar("SELECT COALESCE(MIN(user_id), 0) FROM users")
        .fetch_one(storage.pool())
        .await?;
    let spend_id = open_spend(storage, originator, user_id, satoshis, now).await?;
    settle_spend(storage, spend_id, flow, now).await
}

/// The spend's row written before the toolbox's call (section (1)): open,
/// holding [`OPEN`] for its reference, counted in the month's tally at
/// once, its bytes not yet left, for the user `user_id` whose wallet makes
/// it. Answers its `spend_id`.
///
/// # Errors
///
/// [`Refused::NotAnOriginator`], [`Refused::Negative`], a time outside
/// chrono's range, or the store's error.
pub async fn open_spend(
    storage: &StorageSqlx,
    originator: &str,
    user_id: i64,
    satoshis: i64,
    now: i64,
) -> Result<i64> {
    ensure(storage).await?;
    if satoshis < 0 {
        return Err(Refused::Negative.into());
    }
    let (key, _) = key_of(originator)?;
    let month = month_of(now)?;
    let mut tx = storage.write_tx().await?;
    let spend_id = sqlx::query(
        "INSERT INTO origin_spends \
            (originator, month, txid, reference, satoshis, at, left_at, user_id) \
         VALUES (?, ?, NULL, ?, ?, ?, NULL, ?)",
    )
    .bind(&key)
    .bind(month)
    .bind(OPEN)
    .bind(satoshis)
    .bind(now)
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .last_insert_rowid();
    tx.commit().await?;
    Ok(spend_id)
}

/// The open row `spend_id` given its flow's key once the toolbox returned
/// the action: the txid on the signed path, the reference on the deferred.
/// On the signed path the bytes left at `now`: the toolbox handed them to
/// the broadcasters (unless `noSend` or delayed), and the door's answer
/// carries them; the one answer that does not, the served follow-up's 502
/// after a broadcaster's clean refusal, deletes the row.
///
/// # Errors
///
/// The store's error.
pub async fn settle_spend(
    storage: &StorageSqlx,
    spend_id: i64,
    flow: Flow<'_>,
    now: i64,
) -> Result<()> {
    ensure(storage).await?;
    let (txid, reference, left_at) = match flow {
        Flow::Signed(txid) => (Some(txid), None, Some(now)),
        Flow::Deferred(reference) => (None, Some(reference), None),
    };
    let mut tx = storage.write_tx().await?;
    sqlx::query("UPDATE origin_spends SET txid = ?, reference = ?, left_at = ? WHERE spend_id = ?")
        .bind(txid)
        .bind(reference)
        .bind(left_at)
        .bind(spend_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// The row `spend_id` deleted: the toolbox's call it opened for failed
/// (section (1): a failed call writes none). Answers the rows deleted.
///
/// # Errors
///
/// The store's error.
pub async fn drop_spend(storage: &StorageSqlx, spend_id: i64) -> Result<u64> {
    ensure(storage).await?;
    let mut tx = storage.write_tx().await?;
    let deleted = sqlx::query("DELETE FROM origin_spends WHERE spend_id = ?")
        .bind(spend_id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok(deleted)
}

/// `signAction`'s answer on the deferred path: the txid filled on the
/// spend rows of `reference` that hold none, their bytes left at `now`
/// (the answer carries them). Answers the rows filled.
///
/// # Errors
///
/// The store's error.
pub async fn signed(storage: &StorageSqlx, reference: &str, txid: &str, now: i64) -> Result<u64> {
    ensure(storage).await?;
    let mut tx = storage.write_tx().await?;
    let filled = sqlx::query(
        "UPDATE origin_spends SET txid = ?, left_at = ? WHERE reference = ? AND txid IS NULL",
    )
    .bind(txid)
    .bind(now)
    .bind(reference)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(filled)
}

/// `abortAction`'s success: the originator's spend rows `name` names, as
/// the toolbox resolves it (a reference, else a txid), whose signed bytes
/// never left, deleted, so an aborted template leaves the tally; a row
/// whose bytes left (a `noSend` action answered, a template `signAction`
/// signed) stays counted through the abort (#692). Answers the rows
/// deleted.
///
/// # Errors
///
/// [`Refused::NotAnOriginator`], or the store's error.
pub async fn unspent(storage: &StorageSqlx, originator: &str, name: &str) -> Result<u64> {
    ensure(storage).await?;
    let (key, _) = key_of(originator)?;
    let mut tx = storage.write_tx().await?;
    let deleted = sqlx::query(
        "DELETE FROM origin_spends WHERE originator = ?2 AND (reference = ?1 OR txid = ?1) \
         AND left_at IS NULL",
    )
    .bind(name)
    .bind(&key)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(deleted)
}
