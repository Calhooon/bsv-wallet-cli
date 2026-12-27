//! The hold of a beaten payment (road `beaten`): one row per payment another
//! transaction beat, listing every coin of ours that the payment and all that
//! is built on it (its family) spend, whatever those coins' columns read.
//!
//! A payment is beaten when its request reads `doubleSpend` and names a
//! competitor. The first open of a store by a writer of this version
//! ([`mark_first_open`]) gives every payment beaten until then a row already
//! ended, in the write that records the open: such a payment is left as it is,
//! and a payment beaten one second later has no such row, so no clock is
//! compared. One a refused payment's hold already kept has its name written
//! down instead, and that hold stays what it was.

use std::collections::HashSet;

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::{SqliteConnection, SqlitePool};

use super::beside::Beside;
use super::{ensure_schema, readable, TABLES};
use crate::store::competitors::{inputs_of, queued};

mod replaced;

pub(super) use replaced::lock_the_failed;
pub use replaced::{
    open_again_on, open_replaced, open_replaced_on, open_unproven_on, watched, watched_lists,
    HeldAgain, HeldUnproven, Replaced,
};

/// The road's word.
pub const BEATEN: &str = "beaten";

/// The key in `refusal_hold_meta` of the first open's record.
const FIRST_OPEN: &str = "beaten_from";

/// The key in `refusal_hold_meta`, before a txid, of a payment beaten before
/// the first open whose hold of another road was open then.
const BEATEN_BEFORE_KEY: &str = "beaten_before:";

/// Why a hold of the road stands.
pub const BEATEN_REASON: &str =
    "another transaction took one of its inputs, and that one can still be replaced";

/// Why the hold of a payment stands that was left with none when it was beaten,
/// and that keeps something: it lists no coin that was on offer when it opened.
const LEFT_BEATEN: &str = "another transaction took one of its inputs, and a broadcaster may \
     still have it: it keeps a coin or a payment from its end";

/// The reason of a payment beaten before this version first opened the store.
const BEATEN_BEFORE: &str = "beaten under an earlier version: left as it was";

/// The reason of a beaten payment whose family neither spends a coin of ours
/// nor has an unspent output of our making.
const NOTHING_TO_KEEP: &str = "beaten, and neither it nor what is built on it spent a coin of \
     this wallet or left it unspent change";

/// The reasons of the rows that read `competitor` and that no proof ended: a
/// broadcaster that took such a payment may still get it mined.
pub(super) const UNPROVEN: [&str; 2] = [BEATEN_BEFORE, NOTHING_TO_KEEP];

/// The reason of a hold that ended under `REFUSED_PAYMENT_COINS=release`
/// because no proof of the competitor was found.
pub const LET_GO_BY_SETTING: &str =
    "the proof of the transaction that beat it was not found again (REFUSED_PAYMENT_COINS=release)";

/// The SQL condition that the hold row `hold` (its table's alias) ended on a
/// competitor's checked proof at the depth: neither its payment nor anything
/// built on it can be mined. A row written with no proof ([`UNPROVEN`]) is none.
#[must_use]
pub fn proven_end(hold: &str) -> String {
    let [before, nothing] = UNPROVEN;
    format!(
        "{hold}.ended_by IS 'competitor' AND {hold}.reason IS NOT '{before}' \
         AND {hold}.reason IS NOT '{nothing}'"
    )
}

/// The payments that need a hold of the road and have none: `doubleSpend`,
/// a competitor named (or a hold of another road open), and no row of the
/// road that is open, that a competitor ended or that the operator released.
/// A payment written down as beaten before the first open needs none. The
/// first column is 1, on a row of its own, when the store's first open is not
/// on record.
const NEED_A_HOLD: &str = "SELECT 1, '' WHERE NOT EXISTS \
       (SELECT 1 FROM refusal_hold_meta WHERE key = 'beaten_from') \
     UNION ALL \
     SELECT 0, r.txid FROM proven_tx_reqs r \
       LEFT JOIN refusal_holds h ON h.txid = r.txid \
     WHERE r.status = 'doubleSpend' \
       AND NOT EXISTS (SELECT 1 FROM refusal_hold_meta m \
                       WHERE m.key = 'beaten_before:' || r.txid) \
       AND (h.txid IS NULL OR (h.road <> 'beaten' AND h.ended_at IS NULL) \
            OR h.ended_by = 'proof' OR (h.road <> 'beaten' AND h.ended_by = 'operator')) \
       AND ((h.txid IS NOT NULL AND h.ended_at IS NULL) \
            OR CASE WHEN json_valid(r.history) \
                    THEN COALESCE(json_array_length(r.history, '$.competitorsQueued'), 0) > 0 \
                    ELSE 0 END)";

/// Record the first open of the store by a writer of this version, once a
/// store: every request reading `doubleSpend` now gets a row of the road
/// already ended, so nothing of it is ever withheld by the road. A hold
/// already open on such a payment stays open as it stands, its road and the
/// inputs it lists the ones it had, and the payment is written down so that
/// the road never takes it over. Answers whether this call made the record.
///
/// Only a writer runs this (`init`, the servers, and each command that spends,
/// receives or settles: [`crate::store::first_open`]), never a read. That
/// loses nothing: a payment is recorded beaten only by a process that writes,
/// and that process ran this at its own open, before it could. So whatever
/// already reads `doubleSpend` when the first writer opens the store was
/// beaten under an earlier version, however many reads came between.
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
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    let made = sqlx::query("INSERT OR IGNORE INTO refusal_hold_meta (key, value) VALUES (?, ?)")
        .bind(FIRST_OPEN)
        .bind(now.to_string())
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    if made {
        sqlx::query(
            "INSERT OR IGNORE INTO refusal_hold_meta (key, value) \
             SELECT ?1 || h.txid, ?2 FROM refusal_holds h \
               JOIN proven_tx_reqs r ON r.txid = h.txid \
             WHERE h.ended_at IS NULL AND h.road <> 'beaten' AND r.status = 'doubleSpend'",
        )
        .bind(BEATEN_BEFORE_KEY)
        .bind(now.to_string())
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE refusal_holds SET road = 'beaten', \
               reason = CASE ended_by WHEN 'proof' THEN ?2 ELSE ?1 END, \
               ended_by = CASE ended_by WHEN 'proof' THEN 'competitor' ELSE ended_by END \
             WHERE ended_at IS NOT NULL AND ended_by <> 'competitor' \
               AND txid IN (SELECT txid FROM proven_tx_reqs WHERE status = 'doubleSpend')",
        )
        .bind(BEATEN_REASON)
        .bind(BEATEN_BEFORE)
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

/// Whether `txid` was written down as beaten at the first open, its hold of
/// another road open then: that hold stays on its road, and ends on it.
///
/// # Errors
///
/// A failed read.
pub async fn written_down_before(reader: &SqlitePool, txid: &str) -> Result<bool> {
    if super::tables_present(reader, &TABLES).await? < TABLES.len() {
        return Ok(false);
    }
    replaced::beaten_before(&mut *reader.acquire().await?, txid).await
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

/// The holds no writer has opened yet: what [`open_needed`] would leave open.
#[derive(Default)]
pub(super) struct Due {
    /// The beaten payments, one that lists no coin among them.
    pub(super) payments: Vec<String>,
    /// The coins their holds would list.
    pub(super) coins: Vec<Coin>,
}

/// The beaten payments whose hold no writer has opened yet and their coins, by
/// the select and the rule the open itself uses: what a reader leaves out with
/// the open holds' coins, writing nothing. None on a store whose first open is
/// not on record: what is beaten there was beaten before it.
pub(super) async fn due_on(conn: &mut SqliteConnection) -> Result<Due> {
    if super::tables_present_on(conn, &TABLES).await? < TABLES.len() {
        return Ok(Due::default());
    }
    let needed: Vec<(i64, String)> = sqlx::query_as(NEED_A_HOLD).fetch_all(&mut *conn).await?;
    if needed.is_empty() || needed.iter().any(|(unmarked, _)| *unmarked == 1) {
        return Ok(Due::default());
    }
    let mut payments: Vec<String> = needed.into_iter().map(|(_, txid)| txid).collect();
    let coins = coins_of(conn, &payments).await?;
    let lists: HashSet<&str> = coins.iter().map(|(root, ..)| root.as_str()).collect();
    let mut bare = payments.clone();
    bare.retain(|txid| !lists.contains(txid.as_str()));
    let nothing = nothing_to_keep(conn, bare).await?;
    payments.retain(|txid| !nothing.contains(txid));
    Ok(Due { payments, coins })
}

/// Those of `bare`, beaten payments whose hold lists no coin, with nothing else
/// for a hold to keep: neither the payment nor anything built on it has an
/// output a payment of ours made that a door could offer
/// ([`COULD_BE_OFFERED`]).
async fn nothing_to_keep(
    conn: &mut SqliteConnection,
    mut bare: Vec<String>,
) -> Result<Vec<String>> {
    let made = produced_on(conn, &bare).await?;
    let made: HashSet<String> = made
        .into_iter()
        .filter(|made| made.unspent)
        .map(|made| made.root)
        .collect();
    bare.retain(|txid| !made.contains(txid));
    Ok(bare)
}

/// Whether a beaten payment whose hold no writer has opened yet lists the
/// coin at `txid`.`vout`, read on `conn`: a write that would offer the coin
/// asks inside its own transaction, so a payment recorded beaten since the
/// caller's read keeps it.
///
/// # Errors
///
/// A failed read.
pub async fn due_lists(conn: &mut SqliteConnection, txid: &str, vout: u32) -> Result<bool> {
    let due = due_on(conn).await?;
    Ok(due
        .coins
        .iter()
        .any(|(_, source, at, _)| source.eq_ignore_ascii_case(txid) && *at == i64::from(vout)))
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

/// Whether the payment `txid` was beaten and left with no hold, and nobody looks
/// for what beat it: its row ended with no proof ([`UNPROVEN`]), or there is
/// none, its request reading `doubleSpend` with no competitor named or on a store
/// whose first open is not on record.
///
/// # Errors
///
/// A failed read.
pub async fn left_beaten(reader: &SqlitePool, txid: &str) -> Result<bool> {
    if let Some(end) = super::end_of(reader, txid).await? {
        return Ok(end.by == "competitor" && !end.proven());
    }
    Ok(!super::is_held(reader, txid).await?
        && super::request_word(reader, txid).await?.as_deref() == Some("doubleSpend"))
}

/// Open the hold of a payment that is [`left_beaten`], whatever it has to keep,
/// so that its competitor is asked for and `release-held` ends it. Answers what it
/// lists; `None` where a hold of it is open by now.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_left(storage: &StorageSqlx, txid: &str, now: i64) -> Result<Option<Beaten>> {
    ensure_schema(storage).await?;
    let mut tx = storage.write_tx().await?;
    let opened = sqlx::query(
        "INSERT INTO refusal_holds (txid, opened_at, road, reason, held_inputs, held_satoshis) \
         VALUES (?1, ?2, 'beaten', ?3, 0, 0) \
         ON CONFLICT(txid) DO UPDATE SET road = 'beaten', reason = excluded.reason, \
           opened_at = excluded.opened_at, ended_at = NULL, ended_by = NULL \
         WHERE ended_by = 'competitor'",
    )
    .bind(txid)
    .bind(now)
    .bind(LEFT_BEATEN)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if opened == 0 {
        return Ok(None);
    }
    list_coins(&mut tx, &[txid.to_string()]).await?;
    let (coins, satoshis) =
        sqlx::query_as("SELECT held_inputs, held_satoshis FROM refusal_holds WHERE txid = ?")
            .bind(txid)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(Some(Beaten {
        txid: txid.to_string(),
        coins,
        satoshis,
    }))
}

/// Write the rows of `txids` (opened, or turned to the road when a row is
/// there) and list their families' coins. One that lists no coin stays open
/// while its family has an unspent output of our making, which the open hold
/// keeps from the offer; one with [`nothing_to_keep`] is written already ended,
/// so it is never looked at again.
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
    let bare: Vec<String> = sqlx::query_scalar(
        "SELECT txid FROM refusal_holds \
         WHERE held_inputs = 0 AND txid IN (SELECT value FROM json_each(?))",
    )
    .bind(&asked)
    .fetch_all(&mut *conn)
    .await?;
    let ended = nothing_to_keep(conn, bare).await?;
    if !ended.is_empty() {
        sqlx::query(
            "UPDATE refusal_holds SET ended_at = ?2, ended_by = 'competitor', reason = ?3 \
             WHERE txid IN (SELECT value FROM json_each(?1))",
        )
        .bind(serde_json::to_string(&ended)?)
        .bind(now)
        .bind(NOTHING_TO_KEEP)
        .execute(&mut *conn)
        .await?;
    }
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
/// a beaten payment after its hold opened is held with it, and each coin's
/// satoshis are what would come back now. Reads alone unless something moved.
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
    let listed: HashSet<Coin> = sqlx::query_as(
        "SELECT txid, source_txid, vout, satoshis FROM refusal_hold_inputs \
         WHERE txid IN (SELECT value FROM json_each(?))",
    )
    .bind(serde_json::to_string(txids)?)
    .fetch_all(&mut *reader)
    .await?
    .into_iter()
    .collect();
    drop(reader);
    if coins.iter().all(|coin| listed.contains(coin)) {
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

/// The families of the payments `?1`, as `fam(root, id)`: each payment and
/// every transaction of this store built on it, by the outputs that name it
/// their spender and by the inputs the wallet library recorded. What a family
/// spends ([`coins_of`]) and what it makes ([`produced_on`]) read this one walk.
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
         CROSS JOIN transactions c ON c.txid = i.txid)";

/// The members of the families of `txids` ([`FAMILIES`]).
async fn members_of(conn: &mut SqliteConnection, txids: &[String]) -> Result<Vec<Member>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{FAMILIES} SELECT f.root, f.id, COALESCE(r.raw_tx, t.raw_tx), \
           CASE WHEN t.txid = f.root THEN r.history END \
         FROM fam f JOIN transactions t ON t.transaction_id = f.id \
         LEFT JOIN proven_tx_reqs r ON r.txid = t.txid"
    )))
    .bind(serde_json::to_string(txids)?)
    .fetch_all(conn)
    .await?)
}

/// An output that a payment of our own making in a beaten payment's family made.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Produced {
    /// The beaten payment.
    pub root: String,
    /// The transaction that made the output, in lower case.
    pub txid: String,
    /// Its place in that transaction.
    pub vout: i64,
    /// Its column reads spendable and its transaction is live, so a sum of
    /// spendable coins would count it.
    pub live: bool,
    /// A door could offer it were no hold there ([`COULD_BE_OFFERED`]): what
    /// keeps a hold that lists no coin open.
    pub unspent: bool,
    /// What the default basket's sum would count of it: 0 in another basket.
    pub satoshis: i64,
}

/// An unspent output of this wallet that the plain offer or the named door
/// could offer were no hold there, whatever its transaction's word reads now:
/// one in a basket (offered again once its payment is live, whatever its
/// column reads), or one in no basket whose column reads spendable, which the
/// named door offers (a change the caller relinquished is one). An outsider's
/// output, in no basket and not spendable, is refused `lost` by the record
/// alone and is not one. The one place that says so: a hold that lists no coin
/// stays open for exactly these ([`nothing_to_keep`]), and the gate, which
/// reads the same rows of [`produced_on`] and keeps every one of them, holds
/// each of these and beside them only rows no door offers (a spent output,
/// the outsider's).
const COULD_BE_OFFERED: &str =
    "o.spent_by IS NULL AND (o.basket_id IS NOT NULL OR o.spendable = 1)";

/// What the families of `roots`, the payments with an open hold of the road,
/// made (#790): the outputs of every payment of our own making (`is_outgoing`,
/// the gate's own word for `made`) that is one of `roots` or built on one,
/// whoever made the root: ours may never confirm either way. Nothing a received
/// payment made: its coin is judged as every received one is. No statement runs
/// with no root.
///
/// # Errors
///
/// A failed read.
pub(super) async fn produced_on(
    conn: &mut SqliteConnection,
    roots: &[String],
) -> Result<Vec<Produced>> {
    if roots.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{FAMILIES} \
         SELECT f.root, lower(t.txid) AS txid, o.vout, \
           o.spendable = 1 AND t.status IN ('completed', 'unproven', 'nosend', 'sending') AS live, \
           {COULD_BE_OFFERED} AS unspent, \
           CASE WHEN b.name = 'default' AND b.is_deleted = 0 THEN o.satoshis ELSE 0 END AS satoshis \
         FROM fam f \
           CROSS JOIN transactions t ON t.transaction_id = f.id AND t.is_outgoing = 1 \
           CROSS JOIN outputs o ON o.transaction_id = t.transaction_id \
           LEFT JOIN output_baskets b ON b.basket_id = o.basket_id \
         WHERE t.txid IS NOT NULL ORDER BY f.root, t.txid, o.vout"
    )))
    .bind(serde_json::to_string(roots)?)
    .fetch_all(conn)
    .await?)
}

/// A coin a hold lists: the beaten payment, the coin's transaction and
/// output, and the satoshis it would bring back.
pub(super) type Coin = (String, String, i64, i64);

/// List for each of `txids` the coins of [`coins_of`], beside the ones its
/// hold lists already, each with the satoshis it would bring back now: a coin
/// listed at 0 counts again once what stood in its way is gone.
async fn list_coins(conn: &mut SqliteConnection, txids: &[String]) -> Result<()> {
    let coins = coins_of(conn, txids).await?;
    sqlx::query(
        "INSERT INTO refusal_hold_inputs (txid, source_txid, vout, satoshis) \
         SELECT value ->> 0, value ->> 1, value ->> 2, value ->> 3 FROM json_each(?) WHERE true \
         ON CONFLICT(txid, source_txid, vout) DO UPDATE SET satoshis = excluded.satoshis",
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
/// one a standing payment outside the family spends. A hold opened for one
/// [`left_beaten`] takes no coin that is on offer: what was given back stays so.
async fn coins_of(conn: &mut SqliteConnection, txids: &[String]) -> Result<Vec<Coin>> {
    let members = members_of(conn, txids).await?;
    let mut taken = taken_by_the_proven(conn, &members).await?;
    taken.extend(taken_on_the_rows(conn, txids).await?);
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
         WHERE s.txid IS NOT NULL AND NOT (o.spendable = 1 AND o.spent_by IS NULL \
           AND s.status <> 'failed' \
           AND EXISTS (SELECT 1 FROM refusal_holds h WHERE h.txid = c.root AND h.reason = ?5) \
           AND NOT EXISTS (SELECT 1 FROM refusal_hold_inputs i WHERE i.txid = c.root \
             AND i.source_txid = lower(s.txid) AND i.vout = o.vout)) \
         GROUP BY c.root, lower(s.txid), o.vout",
    )
    .bind(&family)
    .bind(&spends)
    .bind(&taken)
    .bind(&gone)
    .bind(LEFT_BEATEN)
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

/// Whether the tracker's rows keep a verdict: the table is there, with the
/// column a competitor's proof is kept in.
async fn verdicts_kept(conn: &mut SqliteConnection) -> Result<bool> {
    let kept: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM pragma_table_info('tracker_states') WHERE name = 'verdict'",
    )
    .fetch_optional(&mut *conn)
    .await?;
    Ok(kept.is_some())
}

/// The verdict the tracker's row of `txid` keeps, as stored, read on `conn`;
/// `None` with no row, or none kept.
///
/// # Errors
///
/// A failed read.
pub async fn verdict_on(conn: &mut SqliteConnection, txid: &str) -> Result<Option<String>> {
    let kept: Option<Option<String>> =
        sqlx::query_scalar("SELECT verdict FROM tracker_states WHERE txid = ?")
            .bind(txid)
            .fetch_optional(conn)
            .await?;
    Ok(kept.flatten())
}

/// The word of the tracker's row of `txid` where that row keeps a competitor's
/// proof, read on `conn`; `None` where it keeps none, or there is no row.
///
/// # Errors
///
/// A failed read.
pub async fn word_beside_a_proof(
    conn: &mut SqliteConnection,
    txid: &str,
) -> Result<Option<String>> {
    if !verdicts_kept(conn).await? {
        return Ok(None);
    }
    Ok(sqlx::query_scalar(
        "SELECT word FROM tracker_states WHERE txid = ? \
           AND CASE WHEN json_valid(verdict) THEN verdict ->> '$.kind' = 'beaten' \
                 AND verdict -> '$.proof' <> 'null' ELSE 0 END",
    )
    .bind(txid.to_ascii_lowercase())
    .fetch_optional(conn)
    .await?)
}

/// Whether the payment `txid` is to be judged by its competitor before
/// anything else ends its hold, on whatever road that is: its tracker row does
/// not read `mined`, and keeps a competitor's proof, or let one go and has no
/// answer yet to the ask for the next. A read alone: it creates no table.
///
/// # Errors
///
/// A failed read.
pub async fn judged_first(reader: &SqlitePool, txid: &str) -> Result<bool> {
    let first = which_judged_first(reader, &[txid]).await?;
    Ok(!first.is_empty())
}

/// Those of `txids` that are [`judged_first`], in lower case, by two reads
/// however many are asked about.
///
/// # Errors
///
/// A failed read.
pub async fn which_judged_first(reader: &SqlitePool, txids: &[&str]) -> Result<HashSet<String>> {
    let conn = &mut *reader.acquire().await?;
    if !verdicts_kept(conn).await? {
        return Ok(HashSet::new());
    }
    let asked: Vec<String> = txids.iter().map(|txid| txid.to_ascii_lowercase()).collect();
    let found: Vec<String> = sqlx::query_scalar(
        "SELECT s.txid FROM json_each(?) j CROSS JOIN tracker_states s ON s.txid = j.value \
         WHERE word <> 'mined' \
           AND CASE WHEN json_valid(verdict) THEN verdict ->> '$.kind' = 'beaten' \
                 AND (verdict -> '$.proof' <> 'null' \
                      OR (verdict ->> '$.asks' = 0 AND verdict ->> '$.nextAt' IS NOT NULL)) \
               ELSE 0 END",
    )
    .bind(serde_json::to_string(&asked)?)
    .fetch_all(conn)
    .await?;
    Ok(found.into_iter().collect())
}

/// The outpoints the tracker's rows of `txids` say their competitors take: by
/// the bytes of the one whose proof the row keeps, else as a chain index named
/// them. None on a store without the rows.
async fn taken_on_the_rows(
    conn: &mut SqliteConnection,
    txids: &[String],
) -> Result<HashSet<(String, i64)>> {
    if !verdicts_kept(conn).await? {
        return Ok(HashSet::new());
    }
    let rows: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT s.verdict ->> '$.proof.raw', s.verdict -> '$.taken' FROM json_each(?) j \
           CROSS JOIN tracker_states s ON s.txid = j.value \
         WHERE CASE WHEN json_valid(s.verdict) \
                    THEN s.verdict ->> '$.kind' = 'beaten' ELSE 0 END",
    )
    .bind(serde_json::to_string(txids)?)
    .fetch_all(&mut *conn)
    .await?;
    let mut taken = HashSet::new();
    for (raw, named) in rows {
        taken.extend(
            match raw {
                Some(raw) => hex::decode(raw).ok().and_then(|raw| inputs_of(&raw)),
                None => named.and_then(|named| serde_json::from_str(&named).ok()),
            }
            .unwrap_or_default(),
        );
    }
    Ok(taken)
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

/// The coins `spent` are the competitor's: no sum of `payment`'s hold of the
/// road promises them back.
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
         AND EXISTS (SELECT 1 FROM refusal_holds h WHERE h.txid = ?1 AND h.road = 'beaten') \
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

/// The open holds' sums: of refused payments, and of beaten ones. How many
/// payments, and the satoshis they keep, each coin once: one that a beaten
/// payment's hold lists is counted there alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sums {
    /// Refused payments held, and their satoshis.
    pub refused: (usize, u64),
    /// Beaten payments held, and their satoshis.
    pub beaten: (usize, u64),
    /// The default basket's satoshis that the beaten payments and what is
    /// built on them made, not offered while the hold is open. In no other
    /// sum: they come back only if the beaten payment is proven, and the
    /// coins `beaten` counts only if it is not.
    pub change: u64,
}

impl Sums {
    /// Every open hold: how many, and the satoshis of the coins it lists.
    #[must_use]
    pub const fn all(self) -> (usize, u64) {
        (
            self.refused.0 + self.beaten.0,
            self.refused.1 + self.beaten.1,
        )
    }
}

/// [`Sums`] of the store's holds as a reader finds them ([`Beside`]); none on
/// a store without the tables.
///
/// # Errors
///
/// A failed read.
pub async fn sums(reader: &SqlitePool) -> Result<Sums> {
    Ok(Beside::read(reader).await?.sums())
}

/// The beaten payments whose open hold keeps a coin that the hold of `txid`
/// lists too.
///
/// # Errors
///
/// A failed read.
pub async fn holding_a_coin_of(reader: &SqlitePool, txid: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT h.txid FROM refusal_hold_inputs mine \
           JOIN refusal_hold_inputs i ON i.source_txid = mine.source_txid AND i.vout = mine.vout \
           JOIN refusal_holds h ON h.txid = i.txid \
         WHERE mine.txid = ?1 AND h.txid <> ?1 AND h.road = 'beaten' AND h.ended_at IS NULL \
         ORDER BY h.txid",
    )
    .bind(txid)
    .fetch_all(reader)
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
