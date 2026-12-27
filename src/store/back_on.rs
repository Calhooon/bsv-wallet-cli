//! The coins that read off with nothing keeping them off, and the write
//! that offers one again (#755).
//!
//! `reconcile-outputs` and `cleanup-abandoned` turn a coin off
//! (`spendable = 0`, no spender) when a mined transaction that is not ours
//! spends it, at that transaction's first block. When the block is replaced
//! and the spend is gone, the row still reads off: the spend gate's `lost`.
//! Nothing on record says which spend turned it off, so the candidates are
//! read the other way round: every coin of a basket that reads off with no
//! spender, on a transaction that stands, less every coin some record keeps
//! off ([`kept_off_by`]) or a transaction of ours still spends
//! ([`spent_here`]). What is left is off for no reason the store
//! holds, and the chain's word decides it (the caller's probe: two
//! providers' clean answers that it is unspent).
//!
//! One record keeps a coin though its hold has ended ([`WATCHED`]): a
//! beaten payment's hold that a competitor's proof ended, while that
//! competitor's block can still be replaced. In the moment after such a
//! block is replaced the chain lists the coin the competitor took as
//! unspent, and the hold is opened again only when a round of the holds'
//! close step reads the headers. The read here needs no such round.
//!
//! The command's other chain phase asks about the coins that read on, and
//! its read is here too ([`on_coins`]): a count and the rows its bound
//! allows, never every row.
//!
//! Each of the two phases keeps its place between passes (#771): the
//! output row the next pass goes on after ([`place`], [`keep_place`]), a
//! named value of `tracker_meta`, this wallet's own table of them. Only a
//! pass that writes keeps it; a store with no such table has none yet.
//!
//! The reads create no table: a record whose table the store does not hold
//! keeps nothing. The write is one counted transaction (`write_tx`), and it
//! reads every condition again inside it, so a coin a writer took, held or
//! spent while the chain was asked is left as that writer has it; a payment
//! recorded beaten meanwhile, whose hold no writer has opened yet, keeps its
//! coins there too.

// A sum, a height or an output number that does not fit is refused or read as nothing, never
// wrapped (#751).
#![deny(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use std::collections::HashSet;

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::{SqliteConnection, SqlitePool};

use super::refusal_hold::beaten;

/// The basket's name as the repair passes' reports print it.
const BASKET_NAME_SQL: &str = "COALESCE(\
     (SELECT b.name FROM output_baskets b WHERE b.basket_id = o.basket_id), '(no basket)')";

/// A coin as the command's chain phases read it: one that reads off with no
/// spender ([`off_coins`]), or one that reads on ([`on_coins`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coin {
    /// Its row.
    pub output_id: i64,
    /// Its value.
    pub satoshis: i64,
    /// Its basket's name.
    pub basket: String,
    /// The transaction that made it (lowercased where it reads off).
    pub source_txid: String,
    /// Its place in that transaction.
    pub vout: u32,
}

impl Coin {
    /// `txid.vout`.
    #[must_use]
    pub fn outpoint(&self) -> String {
        format!("{}.{}", self.source_txid, self.vout)
    }
}

/// A coin's row: its id, satoshis, basket, transaction and vout.
type CoinRow = (i64, i64, String, String, i64);

/// The rows as coins.
fn coins(rows: Vec<CoinRow>) -> Vec<Coin> {
    rows.into_iter()
        .map(|(output_id, satoshis, basket, source_txid, vout)| Coin {
            output_id,
            satoshis,
            basket,
            source_txid,
            vout: u32::try_from(vout).unwrap_or(u32::MAX),
        })
        .collect()
}

/// What makes a row a candidate, over `outputs o` and its transaction `p`:
/// off, no action of ours its spender, in a basket (an output the wallet
/// let go, or one it made for somebody else, has none), on a transaction
/// that stands.
const READS_OFF: &str = "o.spendable = 0 AND o.spent_by IS NULL AND o.basket_id IS NOT NULL \
     AND p.status IN ('completed', 'unproven')";

/// Every coin that reads off with no spender, the most recently changed
/// first, and whether it changed in the last day: a block is replaced soon
/// after it is found or not at all, so the coins turned off last are the
/// ones worth asking about first.
///
/// # Errors
///
/// A failed read.
pub async fn off_coins(reader: &SqlitePool) -> Result<Vec<(Coin, bool)>> {
    type Row = (i64, i64, String, String, i64, bool);
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT o.output_id, o.satoshis, {BASKET_NAME_SQL}, lower(COALESCE(p.txid, '')), o.vout, \
         COALESCE(julianday(datetime(o.updated_at)) >= julianday('now', '-1 day'), 0) \
         FROM outputs o JOIN transactions p ON p.transaction_id = o.transaction_id \
         WHERE {READS_OFF} \
         ORDER BY julianday(datetime(o.updated_at)) DESC, o.output_id DESC"
    )))
    .fetch_all(reader)
    .await?;
    let (rows, recent): (Vec<CoinRow>, Vec<bool>) = rows
        .into_iter()
        .map(|(id, sats, basket, txid, vout, recent)| ((id, sats, basket, txid, vout), recent))
        .unzip();
    Ok(coins(rows).into_iter().zip(recent).collect())
}

/// What the command's other chain phase asks about, over `outputs o` and its
/// transaction `p`: a coin that reads on with no spender, on a transaction
/// that stands, and is not one of the rows `?1` (a JSON array of ids).
const READS_ON: &str = "FROM outputs o JOIN transactions p ON p.transaction_id = o.transaction_id \
     WHERE o.spendable = 1 AND o.spent_by IS NULL AND p.status IN ('completed', 'unproven') \
       AND o.output_id NOT IN (SELECT value FROM json_each(?1))";

/// The coins that read on with no spender, less the rows `skip`, by row from
/// the first after `place` and, past the last, on from the first: `bound` of
/// them at most, how many of all stand after `place`, and how many there are
/// in all. A count and a bounded read, so a store of many coins costs the
/// pass no more memory than its bound (every row read at once is 37 MB of
/// heap at 100,000 coins).
///
/// # Errors
///
/// A failed read.
pub async fn on_coins(
    reader: &SqlitePool,
    skip: &HashSet<i64>,
    place: i64,
    bound: usize,
) -> Result<(Vec<Coin>, usize, usize)> {
    let skip = serde_json::to_string(skip)?;
    let (all, ahead): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*), COALESCE(SUM(o.output_id > ?2), 0) {READS_ON}"
    )))
    .bind(&skip)
    .bind(place)
    .fetch_one(reader)
    .await?;
    let rows: Vec<CoinRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT o.output_id, o.satoshis, {BASKET_NAME_SQL}, COALESCE(p.txid, ''), o.vout \
         {READS_ON} ORDER BY o.output_id <= ?2, o.output_id LIMIT ?3"
    )))
    .bind(&skip)
    .bind(place)
    .bind(i64::try_from(bound).unwrap_or(i64::MAX))
    .fetch_all(reader)
    .await?;
    let count = |n| usize::try_from(n).unwrap_or(0);
    Ok((coins(rows), count(ahead), count(all)))
}

/// A chain phase of `reconcile-outputs`, by the name its place is kept
/// under in `tracker_meta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The coins that read on ([`on_coins`]).
    On,
    /// The coins that read off ([`off_coins`]).
    Off,
}

impl Phase {
    /// The place's key.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::On => "reconcile_outputs_on",
            Self::Off => "reconcile_outputs_off",
        }
    }
}

/// The output row `phase` goes on after; 0, before the first, when no pass
/// has kept a place or what is kept does not read as a row. Creates nothing.
///
/// # Errors
///
/// A failed read.
pub async fn place(reader: &SqlitePool, phase: Phase) -> Result<i64> {
    if !super::has_column(reader, "tracker_meta", "value").await? {
        return Ok(0);
    }
    let kept: Option<String> = sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = ?")
        .bind(phase.key())
        .fetch_optional(reader)
        .await?;
    Ok(kept.and_then(|row| row.parse().ok()).unwrap_or(0))
}

/// Keep `row` as the output row `phase` goes on after.
///
/// # Errors
///
/// A failed write, the store busy among them; the place is as it was.
pub async fn keep_place(storage: &StorageSqlx, phase: Phase, row: i64) -> Result<()> {
    crate::tracker_host::ensure_tables(storage).await?;
    let mut tx = storage.write_tx().await?;
    sqlx::query(
        "INSERT INTO tracker_meta (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(phase.key())
    .bind(row.to_string())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The sentence for a coin a hold of a refused or beaten payment lists: an
/// open hold, or a beaten payment's that no writer has opened yet.
pub const HELD: &str = "an open hold of a refused or beaten payment keeps it";

/// Each record that keeps a coin off on purpose: its table, the sentence
/// the report names it by, and the condition that it holds the coin (`?1`
/// the output's row, `?2` its transaction lowercased, `?3` its vout).
const RECORDS: [(&str, &str, &str); 7] = [
    (
        "spend_guard_holds",
        "the spend guard holds it: no status source holds its transaction yet",
        "SELECT 1 FROM spend_guard_holds WHERE output_id = ?1",
    ),
    (
        "locked_input_checks",
        "the wallet library's own re-check of locked inputs has it",
        "SELECT 1 FROM locked_input_checks WHERE output_id = ?1",
    ),
    (
        "refusal_hold_inputs",
        HELD,
        "SELECT 1 FROM refusal_hold_inputs i JOIN refusal_holds h ON h.txid = i.txid \
         WHERE h.ended_at IS NULL AND lower(i.source_txid) = ?2 AND i.vout = ?3",
    ),
    (
        "frozen_outpoints",
        "frozen: never offered",
        "SELECT 1 FROM frozen_outpoints WHERE lower(txid) = ?2 AND vout = ?3",
    ),
    (
        "output_marks",
        "the wallet library's mark holds it out of offer",
        "SELECT 1 FROM output_marks WHERE output_id = ?1 AND held = 1",
    ),
    (
        "monitor_events",
        "the wallet library's unfail task withholds it and has still to answer for it",
        "SELECT 1 FROM monitor_events WHERE event = 'outputWithheld' \
         AND details LIKE 'outputId=' || ?1 || ' %'",
    ),
    (
        "tx_inputs",
        "a transaction of ours that has not failed is named as its spender",
        "SELECT 1 FROM tx_inputs i JOIN transactions t ON lower(t.txid) = i.txid \
         WHERE i.source_txid = ?2 AND i.source_vout = ?3 AND t.status <> 'failed'",
    ),
];

/// The sentence for a coin listed by a beaten payment's hold that a
/// competitor's proof ended and whose block is still watched
/// ([`beaten::watched_lists`]).
pub const WATCHED: &str = "a hold that a competitor's proof ended lists it, and that \
     competitor's block can still be replaced: it stays off while the block is watched";

/// The sentence for a coin a transaction of this store spends by its bytes.
pub const SPENT_HERE: &str = "a transaction of ours that has not failed spends it by its bytes";

/// Whether a transaction this store holds that is not `failed` spends `coin`
/// by its bytes ([`crate::store::competitors::standing_spend`]: the search
/// that keeps a coin locked and never frees one), in the report's words. A
/// scan of the stored transactions, so it is asked only of a coin about to
/// be probed, and again inside the write.
///
/// # Errors
///
/// A failed read; a coin whose transaction has no readable txid is kept.
pub async fn spent_here(db: &mut SqliteConnection, coin: &Coin) -> Result<Option<String>> {
    if hex::decode(&coin.source_txid).map_or(true, |bytes| bytes.len() != 32) {
        return Ok(Some("its transaction has no txid on record".to_string()));
    }
    let spent =
        super::competitors::standing_spend(&mut *db, -1, &coin.source_txid, coin.vout).await?;
    Ok(spent.then(|| SPENT_HERE.to_string()))
}

/// The sentence for a coin a failed transaction of this store spends by its
/// bytes that may still be mined, or that such a one is built on.
pub const MAY_BE_MINED: &str = "a failed transaction of ours spends it by its bytes, and it or \
     one built on it may still be mined";

/// Whether a `failed` transaction of this store that spends `coin` by its bytes
/// may still be mined, or has one built on it that may, and which: the question
/// every road asks of a payment whose coin it frees. No row need name that
/// spender. The spenders are read on `db`; what is known of each is the store's
/// last committed word.
///
/// # Errors
///
/// A failed read.
pub async fn failed_but_not_over(
    storage: &StorageSqlx,
    db: &mut SqliteConnection,
    coin: &Coin,
) -> Result<Option<String>> {
    for txid in super::competitors::failed_spends(db, &coin.source_txid, coin.vout).await? {
        if let Some((keeper, _)) = crate::retire_guard::coins_kept_by(storage, &txid).await? {
            return Ok(Some(keeper));
        }
    }
    Ok(None)
}

/// The record that keeps `coin` off, in the report's words; `None` when the
/// store holds none: each of [`RECORDS`], then a hold that has ended and is
/// still watched ([`WATCHED`]). Read on `db`, so the write reads it inside
/// its own transaction. A table the store does not hold keeps nothing, and
/// is not created.
///
/// # Errors
///
/// A failed read.
pub async fn kept_off_by(db: &mut SqliteConnection, coin: &Coin) -> Result<Option<String>> {
    for (table, sentence, held) in RECORDS {
        let there: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .bind(table)
        .fetch_one(&mut *db)
        .await?;
        if there == 0 {
            continue;
        }
        let found: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{held} LIMIT 1")))
            .bind(coin.output_id)
            .bind(&coin.source_txid)
            .bind(i64::from(coin.vout))
            .fetch_optional(&mut *db)
            .await?;
        if found.is_some() {
            return Ok(Some(sentence.to_string()));
        }
    }
    let watched = beaten::watched_lists(db, &coin.source_txid, coin.vout).await?;
    Ok(watched.then(|| WATCHED.to_string()))
}

/// [`kept_off_by`] on the reader, before the chain is asked.
///
/// # Errors
///
/// A failed read.
pub async fn kept_off(reader: &SqlitePool, coin: &Coin) -> Result<Option<String>> {
    kept_off_by(&mut *reader.acquire().await?, coin).await
}

/// [`spent_here`] and [`failed_but_not_over`] on the reader, before the chain
/// is asked: the report's words, and the failed payment that keeps it off, if one
/// does.
///
/// # Errors
///
/// A failed read.
pub async fn spent_by_ours(
    storage: &StorageSqlx,
    coin: &Coin,
) -> Result<Option<(String, Option<String>)>> {
    let reader = &mut *storage.pool().acquire().await?;
    Ok(match spent_here(reader, coin).await? {
        None => failed_but_not_over(storage, reader, coin)
            .await?
            .map(|keeper| (MAY_BE_MINED.to_string(), Some(keeper))),
        Some(spent) => Some((spent, None)),
    })
}

/// What the write found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnedOn {
    /// The coin is offered again.
    Yes,
    /// A record keeps it off: the record's sentence.
    Kept(String),
    /// It no longer reads off with no spender on a transaction that stands:
    /// another writer moved it while the chain was asked.
    Moved,
}

/// Offer `coin` again: one counted transaction that reads the records and
/// the row again and turns the flag on only where both still say what the
/// caller read before it asked the chain.
///
/// # Errors
///
/// A failed read or write, the store busy among them; nothing is written.
pub async fn turn_on(storage: &StorageSqlx, coin: &Coin) -> Result<TurnedOn> {
    let mut tx = storage.write_tx().await?;
    let kept = match kept_off_by(&mut tx, coin).await? {
        Some(record) => Some(record),
        // A payment recorded beaten since the caller read the holds: its
        // hold is due and not yet a row, and it lists the coin all the same.
        None if beaten::due_lists(&mut tx, &coin.source_txid, coin.vout).await? => {
            Some(HELD.to_string())
        }
        None => match spent_here(&mut tx, coin).await? {
            None => failed_but_not_over(storage, &mut tx, coin)
                .await?
                .map(|_| MAY_BE_MINED.to_string()),
            spent => spent,
        },
    };
    if let Some(record) = kept {
        tx.rollback().await?;
        return Ok(TurnedOn::Kept(record));
    }
    let on = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE outputs SET spendable = 1, updated_at = CURRENT_TIMESTAMP \
         WHERE output_id = ? AND output_id IN \
           (SELECT o.output_id FROM outputs o \
            JOIN transactions p ON p.transaction_id = o.transaction_id WHERE {READS_OFF})"
    )))
    .bind(coin.output_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !on {
        tx.rollback().await?;
        return Ok(TurnedOn::Moved);
    }
    tx.commit().await?;
    Ok(TurnedOn::Yes)
}
