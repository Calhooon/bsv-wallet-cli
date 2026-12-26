//! The chain under a beaten payment's hold moved: a competitor's block was
//! replaced, so each hold it ended is open again; our own payment's was, while
//! its row keeps a competitor's proof, so the hold is too; or our own payment
//! is proven after all, so what a failed payment built on it spends is locked again.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::{SqliteConnection, SqlitePool};

use super::{open_in, verdicts_kept, Member, BEATEN, BEATEN_BEFORE_KEY, BEATEN_REASON, FAMILIES};
use crate::store::competitors::inputs_of;
use crate::store::refusal_hold::{tables_present, tables_present_on, TABLES};

/// What the chain replaced: every block from a height, or the block of a hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replaced {
    /// Every block at or above this height.
    From(u32),
    /// The block of this hash.
    Block(String),
}

/// A hold [`open_again_on`] or [`open_replaced_on`] opened again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldAgain {
    /// The payment.
    pub payment: String,
    /// The road its hold is on, the one it was on when it ended.
    pub road: String,
}

/// Open again, in the caller's write, every hold a competitor ended whose
/// competitor's block is `replaced`, whatever its road ([`open_ended`]): the
/// beaten payment's own, and each that ended with it, of a payment built on it
/// ([`ended_under`]), whether its own is open, ended or released. Each payment
/// so concerned is looked at again no sooner than `look_at`: a header service
/// behind the others must not end the hold on the old block. A hold that is
/// open on another road, with none under it to open, is not concerned: the
/// close step judges its kept proof at once. Answers the payments held again.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_again_on(
    conn: &mut SqliteConnection,
    replaced: &Replaced,
    now: i64,
    look_at: i64,
) -> Result<Vec<HeldAgain>> {
    let (from, hash) = match replaced {
        Replaced::From(height) => (Some(i64::from(*height)), None),
        Replaced::Block(hash) => (None, Some(hash.as_str())),
    };
    let replaced: Vec<(String, bool)> = sqlx::query_as(
        "SELECT h.txid, h.held_inputs > 0 AND h.ended_at IS NULL AND h.road = 'beaten' \
         FROM refusal_holds h JOIN tracker_states s ON s.txid = h.txid \
         WHERE json_valid(s.verdict) AND s.verdict ->> '$.kind' = 'beaten' \
           AND (s.verdict ->> '$.proof.height' >= ?1 OR s.verdict ->> '$.proof.headerHash' = ?2)",
    )
    .bind(from)
    .bind(hash)
    .fetch_all(&mut *conn)
    .await?;
    let payments: Vec<&String> = replaced.iter().map(|(txid, _)| txid).collect();
    let under = ended_because_of(conn, &payments, false).await?;
    let open = replaced.iter().filter(|(_, open)| *open);
    let mut all: Vec<String> = open.map(|(txid, _)| txid.clone()).collect();
    all.extend(under.iter().map(|(payment, _)| payment.clone()));
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let ended: Vec<String> = under.into_iter().map(|(_, hold)| hold).collect();
    look_no_sooner(conn, &all, &ended, look_at).await?;
    open_ended(conn, &ended, now).await
}

/// Open again the holds of `ended`, whatever ended each, on the road it is on. One of the road `beaten` lists its family's coins afresh. One of
/// another road (a payment beaten before the first open keeps the one it had)
/// is the row it was before the end, its reason and its time among it, and
/// lists the coins it listed and no others.
async fn open_ended(
    conn: &mut SqliteConnection,
    ended: &[String],
    now: i64,
) -> Result<Vec<HeldAgain>> {
    if ended.is_empty() {
        return Ok(Vec::new());
    }
    let held: Vec<(String, String)> = sqlx::query_as(
        "SELECT txid, road FROM refusal_holds \
         WHERE txid IN (SELECT value FROM json_each(?)) ORDER BY txid",
    )
    .bind(serde_json::to_string(ended)?)
    .fetch_all(&mut *conn)
    .await?;
    let of = |on_the_road: bool| -> Vec<String> {
        let some = held
            .iter()
            .filter(|(_, road)| (road == BEATEN) == on_the_road);
        some.map(|(txid, _)| txid.clone()).collect()
    };
    let (beaten, others) = (of(true), of(false));
    if !beaten.is_empty() {
        open_in(conn, &beaten, now).await?;
    }
    if !others.is_empty() {
        sqlx::query(
            "UPDATE refusal_holds SET ended_at = NULL, ended_by = NULL \
             WHERE txid IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(&others)?)
        .execute(&mut *conn)
        .await?;
    }
    let again = |(payment, road)| HeldAgain { payment, road };
    Ok(held.into_iter().map(again).collect())
}

/// Look at each of `all` no sooner than `look_at`; the block its competitor
/// is in is watched from the start again. The holds of `ended`, some of them,
/// are opened again in the same write.
///
/// A hold that is open (of `all`, not of `ended`) starts a wait only where
/// its verdict stores none. One that is running keeps its end, or a chain
/// event or a pass every minute would put its look off without end; one that
/// has passed stays too, since the judge has not looked yet and is next: its
/// look is what clears a wait ([`crate::competitor_depth::Judge`]), so between
/// any two waits the proof is looked at. A hold opened again here waits until
/// `look_at` whatever its verdict kept. `nextAt` is a JSON number in the
/// verdict, or null, or absent: `->>` reads the last two as NULL, no wait.
async fn look_no_sooner(
    conn: &mut SqliteConnection,
    all: &[String],
    ended: &[String],
    look_at: i64,
) -> Result<()> {
    sqlx::query(
        "UPDATE tracker_states SET verdict = json_set(verdict, \
           '$.nextAt', CASE WHEN verdict ->> '$.nextAt' IS NOT NULL \
                             AND txid NOT IN (SELECT value FROM json_each(?3)) \
                        THEN verdict ->> '$.nextAt' ELSE ?2 END, \
           '$.settled', json('false')) \
         WHERE txid IN (SELECT value FROM json_each(?1))",
    )
    .bind(serde_json::to_string(all)?)
    .bind(look_at)
    .bind(serde_json::to_string(ended)?)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The proof a beaten payment's tracker row `s` keeps, not yet found standing
/// past the reach of a reorganisation ([`crate::competitor_depth::watch`]).
const UNSETTLED: &str = "CASE WHEN json_valid(s.verdict) THEN s.verdict ->> '$.kind' = 'beaten' \
       AND s.verdict -> '$.proof' <> 'null' \
       AND COALESCE(s.verdict ->> '$.settled', 0) = 0 ELSE 0 END";

/// The row of [`ended_under`] a replaced block opens again, or a look at that
/// block is still made for: the payment's own hold, and one of what is built on
/// it while the payment's row stores no wait. A hold ends by a proof only when
/// the look at it has cleared the wait ([`look_no_sooner`]), so one found ended
/// beside a stored wait ended by another competitor since that wait began:
/// opened once for a replaced block, it is not opened by the same one again.
const STANDS_ON_IT: &str = "(own OR NOT waits)";

/// The holds that ended because of the competitor of each beaten payment `p`
/// that `of` selects (`s` its tracker row; every payment whose row was written
/// beside a kept proof has a row of the record), as the rows `ended(root, hold,
/// own, waits)`: the payment, a hold a competitor ended that lists a coin,
/// whether it is the payment's own, and whether the payment's row stores a
/// wait.
///
/// The record does not keep which competitor ended a hold; the payments' own
/// inputs say it. A payment's own hold ends by the proof its row keeps. One
/// whose row keeps none ended with a payment it is built on
/// ([`super::super::dead_roots_of`]), so it is one of that payment's
/// descendants: by the outputs that name it their spender, by the inputs the
/// wallet library recorded, or by the coins its hold lists. Built on two beaten
/// payments, it is one of each: it may have ended by the other, and is opened
/// all the same, since the other's proof ends it again at the next look. One
/// whose own row keeps a proof is that proof's alone.
fn ended_under(of: &str) -> String {
    format!(
        "WITH RECURSIVE root(txid, waits) AS ( \
           SELECT p.txid, s.verdict ->> '$.nextAt' IS NOT NULL FROM refusal_holds p \
             JOIN tracker_states s ON s.txid = p.txid WHERE {of}), \
         fam(root, txid) AS ( \
           SELECT txid, txid FROM root \
           UNION \
           SELECT f.root, c.txid FROM fam f \
             CROSS JOIN transactions p ON p.txid = f.txid \
             CROSS JOIN outputs o ON o.transaction_id = p.transaction_id \
             CROSS JOIN transactions c ON c.transaction_id = o.spent_by \
           UNION \
           SELECT f.root, i.txid FROM fam f CROSS JOIN tx_inputs i ON i.source_txid = f.txid \
           UNION \
           SELECT f.root, i.txid FROM fam f \
             CROSS JOIN refusal_hold_inputs i ON i.source_txid = f.txid \
             CROSS JOIN refusal_holds h ON h.txid = i.txid AND h.road <> 'beaten'), \
         ended(root, hold, own, waits) AS ( \
           SELECT r.txid, h.txid, h.txid = r.txid, r.waits FROM fam f \
             CROSS JOIN root r ON r.txid = f.root \
             CROSS JOIN refusal_holds h ON h.txid = f.txid \
           WHERE h.held_inputs > 0 AND h.ended_by = 'competitor' \
             AND (h.txid = r.txid OR NOT EXISTS (SELECT 1 FROM tracker_states k \
                 WHERE k.txid = h.txid AND CASE WHEN json_valid(k.verdict) \
                   THEN k.verdict ->> '$.kind' = 'beaten' AND k.verdict -> '$.proof' <> 'null' \
                   ELSE 0 END)))"
    )
}

/// The holds that ended because of the competitors of `payments`
/// ([`ended_under`]), each with its payment: those a replaced block opens
/// ([`STANDS_ON_IT`]), or `every` one, where the proof itself is let go.
async fn ended_because_of(
    conn: &mut SqliteConnection,
    payments: &[impl serde::Serialize],
    every: bool,
) -> Result<Vec<(String, String)>> {
    if payments.is_empty() {
        return Ok(Vec::new());
    }
    let ended = ended_under("p.txid IN (SELECT value FROM json_each(?1))");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{ended} SELECT root, hold FROM ended WHERE ?2 OR {STANDS_ON_IT}"
    )))
    .bind(serde_json::to_string(payments)?)
    .bind(every)
    .fetch_all(&mut *conn)
    .await?)
}

/// The beaten payments whose competitor's checked proof ended a hold, of any
/// road, their own or one of what is built on them ([`ended_under`]), and whose
/// competitor's block is still watched: a reorganisation can reach it
/// ([`crate::competitor_depth::watch`]). None on a store without the tables.
///
/// # Errors
///
/// A failed read.
pub async fn watched(reader: &SqlitePool) -> Result<Vec<String>> {
    if tables_present(reader, &["refusal_holds", "tracker_states"]).await? < 2 {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "{} SELECT DISTINCT root FROM ended WHERE {STANDS_ON_IT} ORDER BY root",
        ended_under(UNSETTLED)
    )))
    .fetch_all(reader)
    .await?)
}

/// Whether a hold whose end is still watched ([`watched`]) lists the coin at
/// `txid`.`vout`, read on `conn`. Such a hold is ended, so no open hold keeps
/// the coin; but the block that ended it can still be replaced, and until the
/// watch says it stands the chain's word that the coin is unspent may be the
/// word of the moment between that block and the competitor's next one. A
/// write that would offer the coin asks inside its own transaction. None on a
/// store without the tables, or whose tracker rows keep no verdict.
///
/// # Errors
///
/// A failed read.
pub async fn watched_lists(conn: &mut SqliteConnection, txid: &str, vout: u32) -> Result<bool> {
    if tables_present_on(conn, &TABLES[..2]).await? < 2 || !verdicts_kept(conn).await? {
        return Ok(false);
    }
    let listed: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "{} SELECT 1 FROM ended JOIN refusal_hold_inputs i ON i.txid = hold \
         WHERE lower(i.source_txid) = lower(?1) AND i.vout = ?2 AND {STANDS_ON_IT} LIMIT 1",
        ended_under(UNSETTLED)
    )))
    .bind(txid)
    .bind(i64::from(vout))
    .fetch_optional(&mut *conn)
    .await?;
    Ok(listed.is_some())
}

/// The block of the competitor of `payment` is replaced: open again the holds
/// it ended, the payment's own and those of what is built on it, and look at
/// the payment no sooner than `look_at`. Answers what was opened: none when
/// another process already did, when none lists a coin, or when the block was
/// said to be replaced before and nothing has looked at it since.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_replaced(
    storage: &StorageSqlx,
    payment: &str,
    now: i64,
    look_at: i64,
) -> Result<Vec<HeldAgain>> {
    let mut tx = storage.write_tx().await?;
    let opened = open_under(&mut tx, payment, false, (now, look_at)).await?;
    tx.commit().await?;
    Ok(opened)
}

/// [`open_replaced`], in the caller's write, for every hold the proof ended,
/// whatever wait the row stores: the write that lets a proof go opens them
/// ([`crate::tracker_host::beaten::keep`]). None on a store without the tables.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_replaced_on(
    conn: &mut SqliteConnection,
    payment: &str,
    now: i64,
    look_at: i64,
) -> Result<Vec<HeldAgain>> {
    if tables_present_on(conn, &TABLES[..2]).await? < 2 {
        return Ok(Vec::new());
    }
    open_under(conn, payment, true, (now, look_at)).await
}

/// Open again the holds [`ended_because_of`] the competitor of `payment`.
async fn open_under(
    conn: &mut SqliteConnection,
    payment: &str,
    every: bool,
    (now, look_at): (i64, i64),
) -> Result<Vec<HeldAgain>> {
    let payment = [payment.to_string()];
    let under = ended_because_of(conn, &payment, every).await?;
    if under.is_empty() {
        return Ok(Vec::new());
    }
    let ended: Vec<String> = under.into_iter().map(|(_, hold)| hold).collect();
    look_no_sooner(conn, &payment, &payment, look_at).await?;
    open_ended(conn, &ended, now).await
}

/// The row of our payment `payment` keeps a competitor's proof and does not
/// read `mined`, so the payment's hold is open: in the caller's write one that
/// is absent, or that our own proof ended, is opened. One a competitor or the
/// operator ended stays ended, unless the write is the one by which the row
/// `left_mined`: whatever ended it is overtaken then. Where our payment had
/// been proven, the competitor is looked at no sooner than `look_at`.
///
/// It is held as beaten whatever road opened it first: one open on another road
/// is moved to this one, every coin it lists still held. Only the hold of a
/// payment written down as beaten before the first open ([`beaten_before`])
/// stays what it was, its road and its coins, whatever the wallet library says
/// of the payment since: an open one is left alone and an ended one is opened
/// again as it was ([`open_ended`], #819), and the close step judges a kept
/// proof on that road too (`refusal_hold::settle`). And it is open though it
/// lists no coin, or though the payment was beaten before the first open and
/// had none, so that no kept proof is left with nothing to look at it.
///
/// Answers what was opened or moved, for the caller to log; `None` when
/// nothing was, as on a store without the tables.
///
/// # Errors
///
/// A failed read or write.
pub async fn open_unproven_on(
    conn: &mut SqliteConnection,
    payment: &str,
    left_mined: bool,
    (now, look_at): (i64, i64),
) -> Result<Option<HeldUnproven>> {
    if tables_present_on(conn, &TABLES).await? < TABLES.len() {
        return Ok(None);
    }
    let was: Option<WasHeld> =
        sqlx::query_as("SELECT road, reason, ended_by FROM refusal_holds WHERE txid = ?")
            .bind(payment)
            .fetch_optional(&mut *conn)
            .await?;
    let as_it_was = match &was {
        Some((road, ..)) => road != BEATEN && beaten_before(conn, payment).await?,
        None => false,
    };
    let ended_by_proof = match &was {
        Some((road, _, None)) if road == BEATEN || as_it_was => return Ok(None),
        None | Some((_, _, None)) => false,
        Some((_, _, Some(by))) if by == "proof" => true,
        Some(_) if left_mined => false,
        Some(_) => return Ok(None),
    };
    let asked = [payment.to_string()];
    let proven = left_mined || ended_by_proof;
    let waits = if proven { &asked[..] } else { &[] };
    look_no_sooner(conn, waits, &asked, look_at).await?;
    if as_it_was {
        open_ended(conn, &asked, now).await?;
    } else {
        open_in(conn, &asked, now).await?;
        // The opening ends at once a hold that lists no coin.
        sqlx::query(
            "UPDATE refusal_holds SET ended_at = NULL, ended_by = NULL, reason = ? WHERE txid = ?",
        )
        .bind(BEATEN_REASON)
        .bind(payment)
        .execute(&mut *conn)
        .await?;
    }
    Ok(Some(HeldUnproven {
        payment: payment.to_string(),
        as_it_was,
        was,
    }))
}

/// A hold's road, its reason and what ended it.
type WasHeld = (String, String, Option<String>);

/// A hold [`open_unproven_on`] opened, on the road or as it was, or moved to
/// the road.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldUnproven {
    /// The payment.
    pub payment: String,
    /// Its hold is open again on the road it had, with the coins it listed.
    pub as_it_was: bool,
    /// The hold it had: on the road now, the record keeps its road and reason
    /// no more.
    pub was: Option<WasHeld>,
}

/// Whether the hold of `payment`, open or ended, stays on the road it has: the
/// payment was written down as beaten before the first open, which is done
/// only for one whose hold of another road was open then ([`mark_first_open`]).
///
/// [`mark_first_open`]: super::mark_first_open
async fn beaten_before(conn: &mut SqliteConnection, payment: &str) -> Result<bool> {
    let read: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM refusal_hold_meta WHERE key = ?1 || ?2")
            .bind(BEATEN_BEFORE_KEY)
            .bind(payment)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(read.is_some())
}

/// Our payment `payment` is proven, and its hold of the road ends in the
/// caller's write. Its own inputs are the wallet library's to mark. What was
/// built on it and stays `failed` can be mined again now, so each coin such a
/// member spends that a road has opened since is locked by it again, due for
/// the wallet library's re-check of a failed payment's inputs. Answers how
/// many were locked.
pub(in crate::store::refusal_hold) async fn lock_the_failed(
    conn: &mut SqliteConnection,
    payment: &str,
) -> Result<usize> {
    let road: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM refusal_holds WHERE txid = ? AND road = 'beaten'")
            .bind(payment)
            .fetch_optional(&mut *conn)
            .await?;
    if road.is_none() {
        return Ok(0);
    }
    let members: Vec<Member> = sqlx::query_as(FAMILIES)
        .bind(serde_json::to_string(&[payment])?)
        .fetch_all(&mut *conn)
        .await?;
    let spends: Vec<(i64, String, i64)> = members
        .iter()
        .filter_map(|(_, id, raw, _)| Some((*id, inputs_of(raw.as_deref()?)?)))
        .flat_map(|(id, spent)| spent.into_iter().map(move |(txid, vout)| (id, txid, vout)))
        .collect();
    let opened: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT o.output_id, MIN(m.transaction_id) FROM json_each(?1) j \
           CROSS JOIN transactions m ON m.transaction_id = j.value ->> 0 AND m.status = 'failed' \
           CROSS JOIN transactions s ON s.txid = j.value ->> 1 AND s.status <> 'failed' \
           CROSS JOIN outputs o ON o.transaction_id = s.transaction_id AND o.vout = j.value ->> 2 \
           LEFT JOIN transactions p ON p.transaction_id = o.spent_by \
         WHERE o.spendable = 1 AND (p.status IS NULL OR p.status = 'failed') \
         GROUP BY o.output_id",
    )
    .bind(serde_json::to_string(&spends)?)
    .fetch_all(&mut *conn)
    .await?;
    let checks: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'locked_input_checks'",
    )
    .fetch_optional(&mut *conn)
    .await?;
    for (output, member) in &opened {
        sqlx::query(
            "UPDATE outputs SET spendable = 0, spent_by = ?2, updated_at = CURRENT_TIMESTAMP \
             WHERE output_id = ?1",
        )
        .bind(output)
        .bind(member)
        .execute(&mut *conn)
        .await?;
        if checks.is_some() {
            sqlx::query(
                "INSERT INTO locked_input_checks (output_id, attempts, next_check_at) \
                 VALUES (?, 0, CURRENT_TIMESTAMP) \
                 ON CONFLICT(output_id) DO UPDATE SET attempts = 0, last_verdict = NULL, \
                   next_check_at = excluded.next_check_at",
            )
            .bind(output)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(opened.len())
}
