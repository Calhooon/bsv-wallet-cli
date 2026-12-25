//! The hold of a beaten payment (road `beaten`): one row per payment another
//! transaction beat, listing every coin of ours that the payment and all that
//! is built on it (its family) spend, whatever those coins' columns read.
//!
//! A payment is beaten when its request reads `doubleSpend` and names a
//! competitor. The first open of a store by this version ([`mark_first_open`])
//! gives every payment beaten until then a row already ended, in the write
//! that records the open: such a payment is left as it is, and a payment
//! beaten one second later has no such row, so no clock is compared.

use std::collections::HashSet;

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::{SqliteConnection, SqlitePool};

use super::{ensure_schema, readable, SCHEMA, TABLES};
use crate::store::competitors::{inputs_of, queued};

/// The road's word.
pub const BEATEN: &str = "beaten";

/// The key in `refusal_hold_meta` of the first open's record.
const FIRST_OPEN: &str = "beaten_from";

/// Why a hold of the road stands.
pub const BEATEN_REASON: &str =
    "another transaction took one of its inputs, and that one can still be replaced";

/// The reason of a payment beaten before this version first opened the store.
const BEATEN_BEFORE: &str = "beaten under an earlier version: left as it was";

/// The reason of a beaten payment whose family spends no coin of ours.
const NO_COIN: &str =
    "beaten, and no coin of this wallet was spent by it or by what is built on it";

/// The payments that need a hold of the road and have none: `doubleSpend`,
/// a competitor named (or a hold of another road open), and no row of the
/// road that is open, that a competitor ended or that the operator released.
/// The first column is 1, on a row of its own, when the store's first open is
/// not on record.
const NEED_A_HOLD: &str = "SELECT 1, '' WHERE NOT EXISTS \
       (SELECT 1 FROM refusal_hold_meta WHERE key = 'beaten_from') \
     UNION ALL \
     SELECT 0, r.txid FROM proven_tx_reqs r \
       LEFT JOIN refusal_holds h ON h.txid = r.txid \
     WHERE r.status = 'doubleSpend' \
       AND (h.txid IS NULL OR (h.road <> 'beaten' AND h.ended_at IS NULL) \
            OR h.ended_by = 'proof' OR (h.road <> 'beaten' AND h.ended_by = 'operator')) \
       AND ((h.txid IS NOT NULL AND h.ended_at IS NULL) \
            OR CASE WHEN json_valid(r.history) \
                    THEN COALESCE(json_array_length(r.history, '$.competitorsQueued'), 0) > 0 \
                    ELSE 0 END)";

/// Record this version's first open of the store, once a store: every request
/// reading `doubleSpend` now gets a row of the road already ended, so nothing
/// of it is ever withheld by the road. A hold already open on such a payment
/// stays open as it stands, its inputs the ones it lists. Answers whether
/// this call made the record.
///
/// # Errors
///
/// A failed read or write.
pub async fn mark_first_open(storage: &StorageSqlx, now: i64) -> Result<bool> {
    if super::tables_present(storage.pool(), &TABLES).await? == TABLES.len()
        && marked(storage.pool()).await?
    {
        return Ok(false);
    }
    let mut tx = storage.write_tx().await?;
    for statement in SCHEMA {
        sqlx::query(statement).execute(&mut *tx).await?;
    }
    let made = sqlx::query("INSERT OR IGNORE INTO refusal_hold_meta (key, value) VALUES (?, ?)")
        .bind(FIRST_OPEN)
        .bind(now.to_string())
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    if made {
        sqlx::query(
            "UPDATE refusal_holds SET road = 'beaten', reason = ?1, \
               ended_by = CASE ended_by WHEN 'proof' THEN 'competitor' ELSE ended_by END \
             WHERE ended_by IS NOT 'competitor' \
               AND txid IN (SELECT txid FROM proven_tx_reqs WHERE status = 'doubleSpend')",
        )
        .bind(BEATEN_REASON)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT OR IGNORE INTO refusal_holds \
               (txid, opened_at, road, reason, held_inputs, held_satoshis, ended_at, ended_by) \
             SELECT txid, ?1, 'beaten', ?2, 0, 0, ?1, 'competitor' \
             FROM proven_tx_reqs WHERE status = 'doubleSpend' AND txid IS NOT NULL",
        )
        .bind(now)
        .bind(BEATEN_BEFORE)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(made)
}

/// Whether the store's first open is on record.
async fn marked(reader: &SqlitePool) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM refusal_hold_meta WHERE key = ?")
        .bind(FIRST_OPEN)
        .fetch_optional(reader)
        .await?;
    Ok(found.is_some())
}

/// A hold of the road just opened: the payment, how many coins it lists and
/// their satoshis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beaten {
    /// The beaten payment.
    pub txid: String,
    /// How many coins of ours its family spends.
    pub coins: i64,
    /// Their satoshis that would come back.
    pub satoshis: i64,
}

/// Open the hold of every beaten payment that needs one, all in one write.
/// One read when none does. A store without the record's tables has recorded
/// no first open, and gets no hold here.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_beaten(storage: &StorageSqlx, now: i64) -> Result<Vec<Beaten>> {
    if !readable(storage.pool()).await? {
        return Ok(Vec::new());
    }
    open_needed(storage, now).await
}

/// [`open_beaten`] on a store known to hold the record's tables.
pub(super) async fn open_needed(storage: &StorageSqlx, now: i64) -> Result<Vec<Beaten>> {
    let needed: Vec<(i64, String)> = sqlx::query_as(NEED_A_HOLD)
        .fetch_all(storage.pool())
        .await?;
    if needed.is_empty() {
        return Ok(Vec::new());
    }
    if needed.iter().any(|(unmarked, _)| *unmarked == 1) {
        // Beaten before any open on record: before this version, then.
        mark_first_open(storage, now).await?;
        return Ok(Vec::new());
    }
    let mut tx = storage.write_tx().await?;
    // Read again in the write: another process may have opened them.
    let needed: Vec<(i64, String)> = sqlx::query_as(NEED_A_HOLD).fetch_all(&mut *tx).await?;
    let txids: Vec<String> = needed.into_iter().map(|(_, txid)| txid).collect();
    let opened = open_in(&mut tx, &txids, now).await?;
    tx.commit().await?;
    Ok(opened)
}

/// Open the hold of `payment`, whose coins `spent` a competitor took while
/// the payment was still live: a chain index named it, mined short of the
/// spend depth. A payment the operator released, or whose competitor was
/// judged, is opened again: this is a new sighting. Nothing when its hold of
/// the road was open.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_seen(
    storage: &StorageSqlx,
    payment: &str,
    spent: &[(String, i64)],
    now: i64,
) -> Result<Vec<Beaten>> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    let open: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM refusal_holds WHERE txid = ? AND road = 'beaten' AND ended_at IS NULL",
    )
    .bind(payment)
    .fetch_optional(&mut *tx)
    .await?;
    if open.is_some() {
        return Ok(Vec::new());
    }
    let opened = open_in(&mut tx, &[payment.to_string()], now).await?;
    taken_in(&mut tx, payment, spent).await?;
    tx.commit().await?;
    Ok(opened)
}

/// Write the rows of `txids` (opened, or turned to the road when a row is
/// there) and list their families' coins. One whose family spends no coin of
/// ours is written already ended, so it is never looked at again.
async fn open_in(conn: &mut SqliteConnection, txids: &[String], now: i64) -> Result<Vec<Beaten>> {
    let asked = serde_json::to_string(txids)?;
    sqlx::query(
        "INSERT INTO refusal_holds (txid, opened_at, road, reason, held_inputs, held_satoshis) \
         SELECT value, ?2, 'beaten', ?3, 0, 0 FROM json_each(?1) WHERE true \
         ON CONFLICT(txid) DO UPDATE SET road = 'beaten', reason = excluded.reason, \
           opened_at = CASE WHEN ended_at IS NULL THEN opened_at ELSE excluded.opened_at END, \
           ended_at = NULL, ended_by = NULL",
    )
    .bind(&asked)
    .bind(now)
    .bind(BEATEN_REASON)
    .execute(&mut *conn)
    .await?;
    list_coins(conn, txids).await?;
    sqlx::query(
        "UPDATE refusal_holds SET ended_at = ?2, ended_by = 'competitor', reason = ?3 \
         WHERE held_inputs = 0 AND txid IN (SELECT value FROM json_each(?1))",
    )
    .bind(&asked)
    .bind(now)
    .bind(NO_COIN)
    .execute(&mut *conn)
    .await?;
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT txid, held_inputs, held_satoshis FROM refusal_holds \
         WHERE ended_at IS NULL AND txid IN (SELECT value FROM json_each(?1)) ORDER BY txid",
    )
    .bind(&asked)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(txid, coins, satoshis)| Beaten {
            txid,
            coins,
            satoshis,
        })
        .collect())
}

/// List again the coins of the open holds `txids`, so that what was built on
/// a beaten payment after its hold opened is held with it. Reads alone unless
/// a coin is new.
///
/// # Errors
///
/// A failed read or write.
pub async fn list_again(storage: &StorageSqlx, txids: &[String]) -> Result<()> {
    if txids.is_empty() {
        return Ok(());
    }
    let mut reader = storage.pool().acquire().await?;
    let coins = coins_of(&mut reader, txids).await?;
    let listed: HashSet<(String, String, i64)> = sqlx::query_as(
        "SELECT txid, source_txid, vout FROM refusal_hold_inputs \
         WHERE txid IN (SELECT value FROM json_each(?))",
    )
    .bind(serde_json::to_string(txids)?)
    .fetch_all(&mut *reader)
    .await?
    .into_iter()
    .collect();
    drop(reader);
    if coins
        .iter()
        .all(|(root, source, vout, _)| listed.contains(&(root.clone(), source.clone(), *vout)))
    {
        return Ok(());
    }
    let mut tx = storage.write_tx().await?;
    list_coins(&mut tx, txids).await?;
    tx.commit().await?;
    Ok(())
}

/// A member of a beaten payment's family: the payment, the member's row, its
/// bytes and the competitors named on its request.
type Member = (String, i64, Option<Vec<u8>>, Option<String>);

/// The families of the payments `?1`: each payment and every transaction of
/// this store built on it, by the outputs that name it their spender and by
/// the inputs the wallet library recorded.
const FAMILIES: &str = "WITH RECURSIVE fam(root, id) AS ( \
       SELECT j.value, t.transaction_id FROM json_each(?1) j \
         CROSS JOIN transactions t ON t.txid = j.value \
       UNION \
       SELECT f.root, o.spent_by FROM fam f \
         CROSS JOIN outputs o ON o.transaction_id = f.id WHERE o.spent_by IS NOT NULL \
       UNION \
       SELECT f.root, c.transaction_id FROM fam f \
         CROSS JOIN transactions p ON p.transaction_id = f.id \
         CROSS JOIN tx_inputs i ON i.source_txid = p.txid \
         CROSS JOIN transactions c ON c.txid = i.txid) \
     SELECT f.root, f.id, COALESCE(r.raw_tx, t.raw_tx), \
       CASE WHEN t.txid = f.root THEN r.history END \
     FROM fam f JOIN transactions t ON t.transaction_id = f.id \
     LEFT JOIN proven_tx_reqs r ON r.txid = t.txid";

/// A coin a hold lists: the beaten payment, the coin's transaction and
/// output, and the satoshis it would bring back.
type Coin = (String, String, i64, i64);

/// List for each of `txids` the coins of [`coins_of`], beside the ones its
/// hold lists already. A coin once listed at 0 satoshis stays at 0.
async fn list_coins(conn: &mut SqliteConnection, txids: &[String]) -> Result<()> {
    let coins = coins_of(conn, txids).await?;
    sqlx::query(
        "INSERT INTO refusal_hold_inputs (txid, source_txid, vout, satoshis) \
         SELECT value ->> 0, value ->> 1, value ->> 2, value ->> 3 FROM json_each(?) WHERE true \
         ON CONFLICT(txid, source_txid, vout) DO UPDATE SET satoshis = MIN(satoshis, excluded.satoshis)",
    )
    .bind(serde_json::to_string(&coins)?)
    .execute(&mut *conn)
    .await?;
    sum_again(conn, txids).await
}

/// Every coin of ours the family of each of `txids` spends, by the bytes and
/// by the outputs that name a member their spender. A coin that will not come
/// back when the competitor stands has 0 satoshis, withheld and never promised
/// in a sum: the one the competitor took, one a member of the family made, and
/// one a standing payment outside the family spends.
async fn coins_of(conn: &mut SqliteConnection, txids: &[String]) -> Result<Vec<Coin>> {
    let members: Vec<Member> = sqlx::query_as(FAMILIES)
        .bind(serde_json::to_string(txids)?)
        .fetch_all(&mut *conn)
        .await?;
    let taken = taken_by_the_proven(conn, &members).await?;
    let gone = serde_json::to_string(&spent_proven(conn).await?)?;
    let mut spends: HashSet<(&str, String, i64)> = HashSet::new();
    let mut family: Vec<(&str, i64)> = Vec::new();
    for (root, id, raw, _) in &members {
        family.push((root, *id));
        let bytes = raw.as_deref().and_then(inputs_of).unwrap_or_default();
        spends.extend(
            bytes
                .into_iter()
                .map(|(source, vout)| (root.as_str(), source, vout)),
        );
    }
    let family = serde_json::to_string(&family)?;
    let spends = serde_json::to_string(&spends)?;
    let taken = serde_json::to_string(&taken)?;
    Ok(sqlx::query_as(
        "WITH fam(root, id) AS MATERIALIZED \
           (SELECT value ->> 0, value ->> 1 FROM json_each(?1)), \
         taken(source, vout) AS MATERIALIZED \
           (SELECT value ->> 0, value ->> 1 FROM json_each(?3)), \
         coin(root, output_id) AS ( \
           SELECT j.value ->> 0, o.output_id FROM json_each(?2) j \
             CROSS JOIN transactions s ON s.txid = j.value ->> 1 \
             CROSS JOIN outputs o ON o.transaction_id = s.transaction_id \
               AND o.vout = j.value ->> 2 \
           UNION \
           SELECT f.root, o.output_id FROM fam f CROSS JOIN outputs o ON o.spent_by = f.id) \
         SELECT c.root, lower(s.txid), o.vout, MAX(CASE \
             WHEN EXISTS (SELECT 1 FROM taken k WHERE k.source = s.txid AND k.vout = o.vout) \
               OR o.output_id IN (SELECT value FROM json_each(?4)) \
               OR EXISTS (SELECT 1 FROM fam m WHERE m.root = c.root AND m.id = o.transaction_id) \
               OR (p.status <> 'failed' AND NOT EXISTS \
                   (SELECT 1 FROM fam m WHERE m.root = c.root AND m.id = o.spent_by)) \
             THEN 0 ELSE o.satoshis END) \
         FROM coin c JOIN outputs o ON o.output_id = c.output_id \
           JOIN transactions s ON s.transaction_id = o.transaction_id \
           LEFT JOIN transactions p ON p.transaction_id = o.spent_by \
         WHERE s.txid IS NOT NULL GROUP BY c.root, lower(s.txid), o.vout",
    )
    .bind(&family)
    .bind(&spends)
    .bind(&taken)
    .bind(&gone)
    .fetch_all(&mut *conn)
    .await?)
}

/// The outputs the wallet library's re-check found spent by a proven
/// transaction. Its table is made by the first re-check: none before it.
async fn spent_proven(conn: &mut SqliteConnection) -> Result<Vec<i64>> {
    let made: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'locked_input_checks'",
    )
    .fetch_optional(&mut *conn)
    .await?;
    if made.is_none() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(
        "SELECT output_id FROM locked_input_checks WHERE last_verdict = 'spent-proven'",
    )
    .fetch_all(&mut *conn)
    .await?)
}

/// The outpoints the competitors named on `members`' requests take, by the
/// bytes the store holds of those proven.
async fn taken_by_the_proven(
    conn: &mut SqliteConnection,
    members: &[Member],
) -> Result<HashSet<(String, i64)>> {
    let names: Vec<String> = members
        .iter()
        .filter_map(|(_, _, _, history)| history.as_deref())
        .flat_map(queued)
        .collect();
    if names.is_empty() {
        return Ok(HashSet::new());
    }
    let raws: Vec<(Vec<u8>,)> = sqlx::query_as(
        "SELECT p.raw_tx FROM json_each(?) j CROSS JOIN proven_txs p ON p.txid = j.value",
    )
    .bind(serde_json::to_string(&names)?)
    .fetch_all(&mut *conn)
    .await?;
    Ok(raws
        .iter()
        .filter_map(|(raw,)| inputs_of(raw))
        .flatten()
        .collect())
}

/// Write each hold's count and sum from the coins it lists.
async fn sum_again(conn: &mut SqliteConnection, txids: &[String]) -> Result<()> {
    sqlx::query(
        "UPDATE refusal_holds SET \
           held_inputs = (SELECT COUNT(*) FROM refusal_hold_inputs i WHERE i.txid = refusal_holds.txid), \
           held_satoshis = (SELECT COALESCE(SUM(i.satoshis), 0) FROM refusal_hold_inputs i \
                            WHERE i.txid = refusal_holds.txid) \
         WHERE txid IN (SELECT value FROM json_each(?))",
    )
    .bind(serde_json::to_string(txids)?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The coins `spent` are the competitor's: no sum of `payment`'s hold
/// promises them back.
///
/// # Errors
///
/// A failed write.
pub async fn taken(storage: &StorageSqlx, payment: &str, spent: &[(String, i64)]) -> Result<()> {
    let mut tx = storage.write_tx().await?;
    taken_in(&mut tx, payment, spent).await?;
    tx.commit().await?;
    Ok(())
}

/// [`taken`], in the caller's write.
async fn taken_in(
    conn: &mut SqliteConnection,
    payment: &str,
    spent: &[(String, i64)],
) -> Result<()> {
    let gone = sqlx::query(
        "UPDATE refusal_hold_inputs SET satoshis = 0 WHERE txid = ?1 AND satoshis <> 0 \
         AND EXISTS (SELECT 1 FROM json_each(?2) j \
                     WHERE j.value ->> 0 = source_txid AND j.value ->> 1 = vout)",
    )
    .bind(payment)
    .bind(serde_json::to_string(spent)?)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if gone > 0 {
        sum_again(conn, &[payment.to_string()]).await?;
    }
    Ok(())
}

/// What the chain replaced: every block from a height, or the block of a hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replaced {
    /// Every block at or above this height.
    From(u32),
    /// The block of this hash.
    Block(String),
}

/// Open again, in the caller's write, every hold of the road a competitor
/// ended whose competitor's block is `replaced`, and look at each payment so
/// concerned again no sooner than `look_at`: a header service behind the
/// others must not end the hold on the old block. Answers the payments held
/// again.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_again_on(
    conn: &mut SqliteConnection,
    replaced: &Replaced,
    now: i64,
    look_at: i64,
) -> Result<Vec<String>> {
    let (from, hash) = match replaced {
        Replaced::From(height) => (Some(i64::from(*height)), None),
        Replaced::Block(hash) => (None, Some(hash.as_str())),
    };
    let concerned: Vec<(String, bool)> = sqlx::query_as(
        "SELECT h.txid, h.ended_at IS NOT NULL FROM refusal_holds h \
           JOIN tracker_states s ON s.txid = h.txid \
         WHERE h.road = 'beaten' AND h.held_inputs > 0 AND (h.ended_at IS NULL OR h.ended_by = 'competitor') \
           AND json_valid(s.verdict) AND s.verdict ->> '$.kind' = 'beaten' \
           AND (s.verdict ->> '$.proof.height' >= ?1 OR s.verdict ->> '$.proof.headerHash' = ?2)",
    )
    .bind(from)
    .bind(hash)
    .fetch_all(&mut *conn)
    .await?;
    if concerned.is_empty() {
        return Ok(Vec::new());
    }
    let all: Vec<&String> = concerned.iter().map(|(txid, _)| txid).collect();
    sqlx::query(
        "UPDATE tracker_states SET verdict = json_set(verdict, '$.nextAt', ?2) \
         WHERE txid IN (SELECT value FROM json_each(?1))",
    )
    .bind(serde_json::to_string(&all)?)
    .bind(look_at)
    .execute(&mut *conn)
    .await?;
    let ended: Vec<String> = concerned
        .into_iter()
        .filter_map(|(txid, ended)| ended.then_some(txid))
        .collect();
    if !ended.is_empty() {
        open_in(conn, &ended, now).await?;
    }
    Ok(ended)
}

/// The open holds' sums: of refused payments, and of beaten ones. How many
/// payments, and the satoshis they keep, each coin once: one that a beaten
/// payment's hold lists is counted there alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sums {
    /// Refused payments held, and their satoshis.
    pub refused: (usize, u64),
    /// Beaten payments held, and their satoshis.
    pub beaten: (usize, u64),
}

impl Sums {
    /// Every open hold: how many, and the satoshis.
    #[must_use]
    pub const fn all(self) -> (usize, u64) {
        (
            self.refused.0 + self.beaten.0,
            self.refused.1 + self.beaten.1,
        )
    }
}

/// [`Sums`] of the store's open holds; none on a store without the tables.
///
/// # Errors
///
/// A failed read.
pub async fn sums(reader: &SqlitePool) -> Result<Sums> {
    if !readable(reader).await? {
        return Ok(Sums::default());
    }
    let (refused, beaten, refused_sats, beaten_sats): (i64, i64, i64, i64) = sqlx::query_as(
        "WITH coin AS ( \
           SELECT MAX(h.road = 'beaten') AS beaten, MIN(i.satoshis) AS sats \
           FROM refusal_holds h JOIN refusal_hold_inputs i ON i.txid = h.txid \
           WHERE h.ended_at IS NULL GROUP BY i.source_txid, i.vout) \
         SELECT (SELECT COUNT(*) FROM refusal_holds WHERE ended_at IS NULL AND road <> 'beaten'), \
           (SELECT COUNT(*) FROM refusal_holds WHERE ended_at IS NULL AND road = 'beaten'), \
           (SELECT COALESCE(SUM(sats), 0) FROM coin WHERE NOT beaten), \
           (SELECT COALESCE(SUM(sats), 0) FROM coin WHERE beaten)",
    )
    .fetch_one(reader)
    .await?;
    let pair = |n: i64, s: i64| {
        (
            usize::try_from(n).unwrap_or(0),
            u64::try_from(s).unwrap_or(0),
        )
    };
    Ok(Sums {
        refused: pair(refused, refused_sats),
        beaten: pair(beaten, beaten_sats),
    })
}

/// The beaten payment whose open hold keeps a coin that the hold of `txid`
/// lists too, if there is one.
///
/// # Errors
///
/// A failed read.
pub async fn holds_a_coin_of(reader: &SqlitePool, txid: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT h.txid FROM refusal_hold_inputs mine \
           JOIN refusal_hold_inputs i ON i.source_txid = mine.source_txid AND i.vout = mine.vout \
           JOIN refusal_holds h ON h.txid = i.txid \
         WHERE mine.txid = ?1 AND h.txid <> ?1 AND h.road = 'beaten' AND h.ended_at IS NULL \
         ORDER BY h.txid LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}

/// What the store holds to judge the payment `txid` by: the outpoints it
/// spends by its bytes, and the competitors named on its request.
///
/// # Errors
///
/// A failed read.
pub async fn subject(reader: &SqlitePool, txid: &str) -> Result<(Vec<(String, i64)>, Vec<String>)> {
    let row: Option<(Option<Vec<u8>>, Option<String>)> = sqlx::query_as(
        "SELECT COALESCE(r.raw_tx, t.raw_tx), r.history FROM transactions t \
         LEFT JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = ? LIMIT 1",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?;
    let (raw, history) = row.unwrap_or_default();
    Ok((
        raw.as_deref().and_then(inputs_of).unwrap_or_default(),
        history.as_deref().map(queued).unwrap_or_default(),
    ))
}

/// The bytes and the merkle path of `txid`, when the wallet library holds its
/// checked proof.
///
/// # Errors
///
/// A failed read.
pub async fn proven(reader: &SqlitePool, txid: &str) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
    Ok(
        sqlx::query_as("SELECT raw_tx, merkle_path FROM proven_txs WHERE txid = ? LIMIT 1")
            .bind(txid)
            .fetch_optional(reader)
            .await?,
    )
}
