//! `bsv-wallet reconcile-outputs` — the LAST poison class of the LOW fleet's
//! 2026-08-29 run A: inputs of LIVE transactions the DB shows unspent.
//!
//! How it arose: a blind sweep marked a fresh tx `failed` and restored its
//! inputs (`spent_by = NULL, spendable = 1`); the copy a peer's orphan pool
//! held then mined, `sync` brought the row back `completed` — but nothing
//! re-marked its inputs spent, so coin selection re-spent them and every
//! child was Arcade-REJECTED `UTXO_SPENT by <our own mined tx>` (p23's
//! `2ecafa9e…` spent six inputs, five of them already consumed on chain by
//! its own `3b56f161…`, 13 confirmations). Outside `sync --reconcile-spent`
//! (deposit-address scope) and `cleanup-abandoned` (failed/unproven
//! candidates only).
//!
//! Three phases, THE RELEASE RULE's primitives (2026-08-29):
//! (a) **DB consistency, no network:** every live tx (`completed` /
//!     `unproven` / `sending`) with raw bytes names its inputs; any tracked
//!     output it spends that still reads unspent is re-linked
//!     (`spent_by` = that tx, `spendable = 0`).
//! (b) **Chain check, per outpoint:** the remaining `spendable = 1` outputs
//!     are probed with [`InputSpend`]: spent by a CONFIRMED tx ⇒
//!     RELINQUISHED (re-linked instead when that spender is a live tx of
//!     ours the DB simply lacked bytes for); unspent ⇒ kept spendable;
//!     unknown / unconfirmed competitor ⇒ untouched and REPORTED (an unknown
//!     never moves money either way). Bounded per pass (`--max-chain-checks`),
//!     by output row from where the last pass stopped ([`Standing`]).
//! (c) **Back on (#755), between the two:** phase (b) acts at the spender's
//!     first block, on purpose, and that block can be replaced. Every coin
//!     of a basket that reads off with no spender (`spendable = 0`,
//!     `spent_by` NULL, on a `completed` or `unproven` transaction: what
//!     phase (b) and `cleanup-abandoned` write, the spend gate's `lost`) and
//!     that no record keeps off ([`crate::store::back_on`]: the spend
//!     guard's hold, an open hold of a refused or beaten payment, a beaten
//!     payment's hold that a competitor's proof ended while that competitor's
//!     block is still watched, the frozen record, the wallet library's
//!     locked-input re-check, its withheld note and its mark, a transaction
//!     of ours whose bytes spend it) is probed with the same
//!     [`InputSpend`]: unspent, which is two providers' clean answers,
//!     ⇒ offered again; a spender, an unknown, one provider's answer ⇒ left
//!     off and NAMED with why. Never a coin without a basket (one the wallet
//!     let go, or made for somebody else). `--max-chain-checks` bounds each
//!     phase by itself: phase (c) asks about that many coins at most, the
//!     ones changed in the last day first ([`first_share`]), then by output
//!     row from where the last pass stopped, and takes nothing from phase
//!     (b), which asks about that many spendable ones; each says how many it
//!     left unasked. With `--execute` the command first runs one round of the
//!     holds' close step, the one a spending command runs before its gate
//!     ([`crate::refusal_hold::beaten::close_before_spend`]): a hold a
//!     competitor's proof ended, whose block has since been replaced, is
//!     open again before any coin of it is asked about. That round is
//!     bounded and may be cut short or read no header, so nothing rests on
//!     it: a coin such a hold lists stays off, by the record, until the
//!     watch of that block has ended. A dry run runs no round (it writes
//!     nothing) and says so ([`DRY_RUN`]).
//!
//! **Run again, and it goes on (#771).** Each chain phase goes through the
//! output rows from where its last pass stopped and, past the last, on from
//! the first, so repeated passes reach every output whatever the bound. The
//! place is kept in the store ([`back_on::keep_place`]) by a pass with
//! `--execute`; a dry run reads it and leaves it. The report says where each
//! phase went and stands.
//!
//! The report MEASURES (#53): the default basket's spendable sum (what
//! `balance` reads) before the pass and after it, and the rows the pass
//! turned off and the rows it turned on, per basket, from the UPDATEs that
//! actually changed a row. A protocol output in another basket turns off
//! without the balance moving; a row phase (a) finds already off is linked
//! and named apart.

use anyhow::Result;
use sqlx::Row;
use std::future::Future;

use crate::commands::balance::{
    balance_line, basket_beside_holds, tally, tally_lines, BasketTally, BASKET_NAME_SQL,
};
use crate::commands::cleanup_abandoned::{probe_input_spend, stored_locking_script, InputSpend};
use crate::context::WalletContext;
use crate::store::back_on::{self, Phase, TurnedOn};
use bsv_wallet_cli::respend::own_transaction;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use std::collections::HashSet;

/// Where a chain phase stands after a pass (#771). It goes through the
/// output rows from the one after its place and, past the last, on from the
/// first.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    /// The first and the last row the pass went through, in that order (the
    /// last is the lower one when the pass went past the end and on from the
    /// first); `None` when it went through none.
    pub rows: Option<(i64, i64)>,
    /// Rows left before the phase starts again from the first.
    pub left: usize,
    /// The row the next pass goes on after; 0, from the first.
    pub next: i64,
}

impl Standing {
    /// A pass that began at `place` with `ahead` of the `all` rows after it
    /// and went through `rows`.
    fn after(place: i64, rows: &[i64], ahead: usize, all: usize) -> Self {
        let went = rows.len();
        // What stands after the last row gone through: nothing after a pass
        // over every row, and every row but the ones taken from the first
        // after one that went past the end.
        let left = if went >= all {
            0
        } else if went > ahead {
            all - (went - ahead)
        } else {
            ahead - went
        };
        let ends = rows.first().copied().zip(rows.last().copied());
        let next = match ends {
            _ if left == 0 => 0,
            Some((_, last)) => last,
            None => place,
        };
        Self {
            rows: ends,
            left,
            next,
        }
    }

    /// Keep the place, when it moved from `place` and the pass writes.
    async fn keep(&self, store: &StorageSqlx, execute: bool, on: Phase, place: i64) -> Result<()> {
        if execute && self.next != place {
            back_on::keep_place(store, on, self.next).await?;
        }
        Ok(())
    }

    /// The report's words.
    fn line(&self, execute: bool) -> String {
        let went = match self.rows {
            None => "none".to_string(),
            Some((from, to)) if to < from => {
                format!("{from} to the last, then from the first to {to}")
            }
            Some((from, to)) => format!("{from} to {to}"),
        };
        let next = match self.next {
            _ if !execute => {
                "a dry run keeps no place, so the next pass starts where this one did".to_string()
            }
            0 => "the next pass starts from the first".to_string(),
            row => format!("the next pass goes on after {row}"),
        };
        format!(
            "  by output row: {went}; {} left before it starts again from the first; {next}",
            self.left
        )
    }
}

/// Of phase (c)'s bound, how many the coins changed in the last day may take
/// ahead of the place: at most three quarters, rounded down, so at least one
/// check of every pass goes on from the place. A store that turned off more
/// coins in a day than the bound still goes through every other one, those of
/// the day that did not fit among them.
const fn first_share(bound: usize) -> usize {
    bound - bound.div_ceil(4)
}

#[derive(Default, Debug, Clone)]
pub struct OutputsReport {
    /// Live txs whose raw bytes were parsed in phase (a).
    pub live_txs: usize,
    /// Phase (a): outputs re-linked to a live tx of ours that spends them
    /// and turned off (they read `spendable = 1`).
    pub relinked_count: u64,
    pub relinked_sats: u64,
    /// Phase (a): outputs a live tx of ours spends that read `spent_by` NULL
    /// but were already `spendable = 0`: linked, never in the sats above.
    pub already_off_count: u64,
    pub already_off_sats: u64,
    /// Phase (b): spendable outputs chain-checked this pass.
    pub chain_checked: usize,
    /// Phase (b): outputs spent on chain by a confirmed tx not in the DB — gone.
    pub relinquished_count: u64,
    pub relinquished_sats: u64,
    /// Phase (b): confirmed spender turned out to be a live tx of ours — re-linked.
    pub relinked_from_chain_count: u64,
    pub relinked_from_chain_sats: u64,
    /// Phase (b): verified unspent — kept spendable.
    pub unspent_count: u64,
    /// Phase (b): unknown / unconfirmed competitor — untouched, reported.
    pub unknown_count: u64,
    /// Outpoints (`txid.vout`) the chain could not vouch for.
    pub unknown: Vec<String>,
    /// Phase (b): spendable outputs the bound left unasked this pass.
    pub more_to_check: usize,
    /// Phase (b): where it stands.
    pub on_standing: Standing,
    pub applied: bool,
    /// The default basket's spendable sum (what `balance` reads) before the pass.
    pub balance_before: u64,
    /// The same read after the pass; `None` on a dry run.
    pub balance_after: Option<u64>,
    /// Rows the pass turned off (`spendable` 1 -> 0), per basket; on a dry
    /// run, the rows it would.
    pub turned_off: Vec<BasketTally>,
    /// Phase (c): coins that read off with no spender and no record
    /// keeping them off, probed this pass.
    pub back_on_checked: usize,
    /// Phase (c): rows the pass turned on (`spendable` 0 -> 1), per basket;
    /// on a dry run, the rows it would.
    pub turned_on: Vec<BasketTally>,
    /// Phase (c): every coin left off, `(txid.vout, why)`: a record keeps it
    /// (not probed), or the chain did not say unspent.
    pub left_off: Vec<(String, String)>,
    /// Phase (c): coins the bound left unasked this pass.
    pub more_off: usize,
    /// Phase (c): coins changed in the last day it took first, ahead of its
    /// place.
    pub recent_first: usize,
    /// Phase (c): where it stands, those apart.
    pub off_standing: Standing,
}

impl OutputsReport {
    /// A pass's report at its start: the balance read before anything moves.
    async fn begun(pool: &sqlx::SqlitePool) -> Result<Self> {
        Ok(Self {
            balance_before: basket_beside_holds(pool).await?,
            ..Self::default()
        })
    }

    /// The report at the pass's end: the balance read again when it wrote.
    async fn finished(mut self, pool: &sqlx::SqlitePool, execute: bool) -> Result<Self> {
        self.applied = execute;
        if execute {
            self.balance_after = Some(basket_beside_holds(pool).await?);
        }
        Ok(self)
    }
}

/// Why phase (c) leaves a coin off on the probe's answer; `None` for the one
/// answer that offers it again.
fn left_off_because(answer: &InputSpend) -> Option<String> {
    match answer {
        InputSpend::Unspent => None,
        InputSpend::SpentBy { txid, confirmed } => Some(format!(
            "spent by {txid} ({})",
            if *confirmed { "mined" } else { "not mined" }
        )),
        InputSpend::Unknown => {
            Some("the chain did not say: two providers' clean answers are needed".to_string())
        }
    }
}

/// A live transaction of ours that is `txid`: its row's id.
async fn our_live<'e, E: sqlx::Executor<'e, Database = sqlx::Sqlite>>(
    on: E,
    txid: &str,
) -> Result<Option<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT transaction_id FROM transactions WHERE lower(txid) = ? \
         AND status IN ('completed', 'unproven', 'sending')",
    )
    .bind(txid.to_ascii_lowercase())
    .fetch_optional(on)
    .await?)
}

/// Phase (b)'s link of the candidate `output_id`, which a confirmed
/// transaction `txid` spends: that spender's row when it is a live
/// transaction of ours, and whether this pass turned the coin off. Every
/// candidate read `spendable = 1`; the UPDATE is guarded on it, so a row
/// counts only if this pass turned it off. An execute run reads the
/// spender's row and writes the link from it in one write; a dry run reads.
async fn link_spent(
    store: &StorageSqlx,
    execute: bool,
    output_id: i64,
    txid: &str,
) -> Result<(Option<i64>, bool)> {
    if !execute {
        return Ok((our_live(store.pool(), txid).await?, true));
    }
    let mut tx = store.write_tx().await?;
    let ours = our_live(&mut *tx, txid).await?;
    let linked = sqlx::query(
        "UPDATE outputs SET spendable = 0, spent_by = ?, \
         updated_at = CURRENT_TIMESTAMP \
         WHERE output_id = ? AND spendable = 1 AND spent_by IS NULL",
    )
    .bind(ours)
    .bind(output_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((ours, linked.rows_affected() == 1))
}

/// [`reconcile`] as the command runs it: with `execute`, one round of the
/// holds' close step first, the bounded one a spending command runs before
/// its gate. A hold a competitor's proof ended is opened again there when
/// that block has been replaced; until then the chain lists the coin the
/// competitor took unspent, and phase (c) would offer it. A dry run writes
/// nothing, so it runs no round.
///
/// # Errors
///
/// A failed read or write of the pass. The round's own fault is logged and
/// never the command's error.
pub async fn reconcile_after_close<V, I, IF>(
    storage: &StorageSqlx,
    services: &V,
    tick: &crate::tracker_host::TickOptions,
    execute: bool,
    max_chain_checks: usize,
    input_spend: I,
) -> Result<OutputsReport>
where
    V: bsv_wallet_toolbox::WalletServices + ?Sized,
    I: Fn(String, u32) -> IF,
    IF: Future<Output = InputSpend>,
{
    if execute {
        crate::refusal_hold::beaten::close_before_spend(storage, services, tick).await;
    }
    reconcile(storage, execute, max_chain_checks, input_spend).await
}

/// The whole pass on the wallet's store: (a), then (c), then (b), each of
/// the two chain phases bounded by `max_chain_checks`. A coin phase (c) offered again is
/// not asked about a second time by phase (b), nor is one phase (a) linked
/// (or, on a dry run, would link) a candidate of phase (c).
///
/// Every read is on the store's reader, and each write is one write of the
/// store that reads, as it begins, whether the store still holds one wallet
/// (#767). Phase (a)'s updates carry their own guard (each asks again, in
/// its `WHERE`, what the read before it found), so each is one statement
/// (`write_on`); phase (b)'s link is written from the read of its spender's
/// row, so the two are one `write_tx`; phase (c) writes each coin in one
/// `write_tx` that reads every condition again. No transaction is held
/// across a probe's network await.
///
/// # Errors
///
/// A failed read or write.
pub async fn reconcile<I, IF>(
    storage: &StorageSqlx,
    execute: bool,
    max_chain_checks: usize,
    input_spend: I,
) -> Result<OutputsReport>
where
    I: Fn(String, u32) -> IF,
    IF: Future<Output = InputSpend>,
{
    let mut report = OutputsReport::begun(storage.pool()).await?;
    let linked = phase_a(storage, execute, &mut report).await?;
    let bound = max_chain_checks;
    let on = phase_c(storage, execute, bound, &linked, &input_spend, &mut report).await?;
    phase_b(storage, execute, bound, &on, &input_spend, &mut report).await?;
    if execute {
        crate::retire_guard::door::on_offer::after_a_road(storage).await;
    }
    report.finished(storage.pool(), execute).await
}

/// Phase (c): offer again each coin that reads off with nothing on record
/// keeping it off, when the chain says it is unspent. The coins changed in
/// the last day come first, the newest of them first ([`first_share`]), then
/// every other one by output row from the phase's place. The rows it turned
/// on (on a dry run, would).
async fn phase_c<I, IF>(
    storage: &StorageSqlx,
    execute: bool,
    bound: usize,
    linked: &HashSet<i64>,
    input_spend: &I,
    report: &mut OutputsReport,
) -> Result<HashSet<i64>>
where
    I: Fn(String, u32) -> IF,
    IF: Future<Output = InputSpend>,
{
    let mut on = HashSet::new();
    if execute {
        // The gate's own step: a payment found beaten gets its hold before
        // any coin it spent is judged here.
        let now = chrono::Utc::now().timestamp();
        crate::store::refusal_hold::beaten::open_beaten(storage, now).await?;
    }
    // A beaten payment's hold no writer has opened yet keeps its coins too.
    let holds = crate::store::refusal_hold::beside::Beside::read(storage.pool()).await?;
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for (coin, recent) in back_on::off_coins(storage.pool()).await? {
        if linked.contains(&coin.output_id) {
            continue;
        }
        let record = if holds.keeps(&coin.source_txid, coin.vout) {
            Some(back_on::HELD.to_string())
        } else {
            back_on::kept_off(storage.pool(), &coin).await?
        };
        if let Some(record) = record {
            report.left_off.push((coin.outpoint(), record));
        } else if recent && first.len() < first_share(bound) {
            first.push(coin);
        } else {
            rest.push(coin);
        }
    }
    report.recent_first = first.len();
    let place = back_on::place(storage.pool(), Phase::Off).await?;
    rest.sort_by_key(|coin| (coin.output_id <= place, coin.output_id));
    let ahead = rest.iter().filter(|coin| coin.output_id > place).count();
    let (all, mut went) = (rest.len(), Vec::new());
    for (nth, coin) in first.into_iter().chain(rest).enumerate() {
        if report.back_on_checked == bound {
            report.more_off += 1;
            continue;
        }
        if nth >= report.recent_first {
            went.push(coin.output_id);
        }
        if let Some((spender, keeper)) = back_on::spent_by_ours(storage, &coin).await? {
            if let Some(keeper) = keeper.filter(|_| execute) {
                hold_what_keeps(storage, &coin, &keeper, input_spend, report).await?;
            }
            report.left_off.push((coin.outpoint(), spender));
            continue;
        }
        report.back_on_checked += 1;
        let answer = input_spend(coin.source_txid.clone(), coin.vout).await;
        if let Some(why) = left_off_because(&answer) {
            report.left_off.push((coin.outpoint(), why));
            continue;
        }
        if execute {
            match back_on::turn_on(storage, &coin).await? {
                TurnedOn::Yes => {}
                TurnedOn::Kept(record) => {
                    report.left_off.push((coin.outpoint(), record));
                    continue;
                }
                TurnedOn::Moved => {
                    let why = "another writer moved it while the chain was asked";
                    report.left_off.push((coin.outpoint(), why.to_string()));
                    continue;
                }
            }
        }
        on.insert(coin.output_id);
        tally(&mut report.turned_on, &coin.basket, coin.satoshis);
    }
    let standing = Standing::after(place, &went, ahead, all);
    standing.keep(storage, execute, Phase::Off, place).await?;
    report.off_standing = standing;
    Ok(on)
}

/// `keeper`, a failed payment, keeps `coin` off for nobody's answer: held where
/// the chain calls the coin unspent, for it would have been offered again, and
/// `release-held` ends that. The chain is asked where a hold would be opened alone.
async fn hold_what_keeps<I, IF>(
    storage: &StorageSqlx,
    coin: &back_on::Coin,
    keeper: &str,
    input_spend: &I,
    report: &mut OutputsReport,
) -> Result<()>
where
    I: Fn(String, u32) -> IF,
    IF: Future<Output = InputSpend>,
{
    if !crate::retire_guard::needs_a_hold(storage, keeper).await? {
        return Ok(());
    }
    report.back_on_checked += 1;
    let answer = input_spend(coin.source_txid.clone(), coin.vout).await;
    if left_off_because(&answer).is_none() {
        let now = chrono::Utc::now().timestamp();
        crate::retire_guard::hold_the_keeper(storage, keeper, now).await?;
    }
    Ok(())
}

/// Phase (a). The rows it linked to their live spender, or on a dry run
/// would: no candidate of phase (c).
async fn phase_a(
    store: &StorageSqlx,
    execute: bool,
    report: &mut OutputsReport,
) -> Result<HashSet<i64>> {
    let pool = store.pool();
    let mut linked_rows = HashSet::new();
    // ── (a) DB consistency: a live tx's inputs are spent, whatever a sweep did ──
    let live = sqlx::query(
        "SELECT transaction_id, txid, raw_tx FROM transactions \
         WHERE status IN ('completed', 'unproven', 'sending') AND raw_tx IS NOT NULL",
    )
    .fetch_all(pool)
    .await?;
    report.live_txs = live.len();
    for row in &live {
        let tx_id: i64 = row.get("transaction_id");
        // R9 (#660): only the row's own transaction names its inputs; bytes
        // that do not hash to its txid (or do not parse) name none.
        let Some(tx) = own_transaction(&row.get::<Vec<u8>, _>("raw_tx"), row.get("txid")) else {
            continue;
        };
        for input in tx.inputs() {
            let Ok(src) = input.get_source_txid() else {
                continue;
            };
            if src.is_null() {
                continue;
            }
            let hit = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT o.output_id, o.satoshis, o.spendable, {BASKET_NAME_SQL} AS basket \
                 FROM outputs o JOIN transactions p ON p.transaction_id = o.transaction_id \
                 WHERE lower(p.txid) = ? AND o.vout = ? AND o.spent_by IS NULL"
            )))
            .bind(src.to_string())
            .bind(i64::from(input.source_output_index))
            .fetch_optional(pool)
            .await?;
            let Some(o) = hit else {
                continue;
            };
            let output_id: i64 = o.get("output_id");
            let sats: i64 = o.get("satoshis");
            let basket: String = o.get("basket");
            // Was it on? The dry run reads it; the execute run asks the
            // UPDATE that turns it off, so a row another writer moved
            // meanwhile is counted as it actually went.
            let turned_off = if execute {
                sqlx::query(
                    "UPDATE outputs SET spendable = 0, spent_by = ?, \
                     updated_at = CURRENT_TIMESTAMP \
                     WHERE output_id = ? AND spent_by IS NULL AND spendable = 1",
                )
                .bind(tx_id)
                .bind(output_id)
                .write_on(store)
                .await?
                .rows_affected()
                    == 1
            } else {
                o.get::<i64, _>("spendable") == 1
            };
            linked_rows.insert(output_id);
            if turned_off {
                report.relinked_count += 1;
                report.relinked_sats += sats.max(0) as u64;
                tally(&mut report.turned_off, &basket, sats);
                continue;
            }
            // Already off: it still gets its spent_by link.
            let linked = !execute
                || sqlx::query(
                    "UPDATE outputs SET spendable = 0, spent_by = ?, \
                     updated_at = CURRENT_TIMESTAMP WHERE output_id = ? AND spent_by IS NULL",
                )
                .bind(tx_id)
                .bind(output_id)
                .write_on(store)
                .await?
                .rows_affected()
                    == 1;
            if linked {
                report.already_off_count += 1;
                report.already_off_sats += sats.max(0) as u64;
            }
        }
    }
    Ok(linked_rows)
}

/// Phase (b), over every spendable output but `skip` (the rows phase (c)
/// offered again in this pass: the chain was just asked about them), by
/// output row from the phase's place.
async fn phase_b<I, IF>(
    store: &StorageSqlx,
    execute: bool,
    max_chain_checks: usize,
    skip: &HashSet<i64>,
    input_spend: &I,
    report: &mut OutputsReport,
) -> Result<()>
where
    I: Fn(String, u32) -> IF,
    IF: Future<Output = InputSpend>,
{
    // ── (b) chain check of what still reads spendable ──
    // A count and the rows the bound allows: the report says how many the
    // bound leaves unasked without the pass holding every row.
    let place = back_on::place(store.pool(), Phase::On).await?;
    let (candidates, ahead, all) =
        back_on::on_coins(store.pool(), skip, place, max_chain_checks).await?;
    report.more_to_check = all.saturating_sub(candidates.len());
    for c in &candidates {
        report.chain_checked += 1;
        match input_spend(c.source_txid.clone(), c.vout).await {
            InputSpend::Unspent => report.unspent_count += 1,
            InputSpend::SpentBy {
                txid,
                confirmed: true,
            } => {
                // A live tx of ours the DB lacked bytes for? Re-link, don't discard.
                let (ours, turned_off) = link_spent(store, execute, c.output_id, &txid).await?;
                if !turned_off {
                    continue;
                }
                tally(&mut report.turned_off, &c.basket, c.satoshis);
                if ours.is_some() {
                    report.relinked_from_chain_count += 1;
                    report.relinked_from_chain_sats += c.satoshis.max(0) as u64;
                } else {
                    report.relinquished_count += 1;
                    report.relinquished_sats += c.satoshis.max(0) as u64;
                }
            }
            InputSpend::SpentBy {
                confirmed: false, ..
            }
            | InputSpend::Unknown => {
                report.unknown_count += 1;
                report.unknown.push(c.outpoint());
            }
        }
    }
    let went: Vec<i64> = candidates.iter().map(|c| c.output_id).collect();
    let standing = Standing::after(place, &went, ahead, all);
    standing.keep(store, execute, Phase::On, place).await?;
    report.on_standing = standing;
    Ok(())
}

pub async fn run(ctx: &WalletContext, execute: bool, max_chain_checks: usize) -> Result<()> {
    // The context's store, never a second open of the file (D2 of the #44
    // delta review): its reads on its reader, its writes the store's own
    // (`reconcile`).
    let (pool, services) = (ctx.wallet.storage().pool(), ctx.wallet.services());
    let tick = crate::tracker_host::TickOptions::from_config(&ctx.config);
    let probe = |src: String, vout| async move {
        let script = stored_locking_script(pool, &src, vout).await;
        probe_input_spend(services, &src, vout, script.as_deref()).await
    };
    let report = reconcile_after_close(
        ctx.wallet.storage(),
        services,
        &tick,
        execute,
        max_chain_checks,
        probe,
    )
    .await?;

    println!(
        "Phase (a) DB consistency: {} live tx(s) parsed; {} output(s) ({} sats) spent by a live tx of ours but shown unspent{}",
        report.live_txs,
        report.relinked_count,
        report.relinked_sats,
        if execute { " — re-linked" } else { " — would re-link" }
    );
    println!(
        "  already off: {} rows, {} sats{}",
        report.already_off_count,
        report.already_off_sats,
        if execute {
            " — linked to their spender"
        } else {
            " — would link to their spender"
        }
    );
    for line in back_on_lines(&report, execute) {
        println!("{line}");
    }
    for line in chain_check_lines(&report, execute) {
        println!("{line}");
    }
    println!("  verified unspent (kept): {}", report.unspent_count);
    println!(
        "  spent on chain by a confirmed tx not ours{}: {} ({} sats)",
        if execute {
            " — relinquished"
        } else {
            " — would relinquish"
        },
        report.relinquished_count,
        report.relinquished_sats
    );
    println!(
        "  spent by a live tx of ours the DB lacked bytes for{}: {} ({} sats)",
        if execute {
            " — re-linked"
        } else {
            " — would re-link"
        },
        report.relinked_from_chain_count,
        report.relinked_from_chain_sats
    );
    println!(
        "  unknown / unconfirmed competitor (untouched — an unknown never moves money): {}",
        report.unknown_count
    );
    for op in &report.unknown {
        println!("    unknown: {}", op);
    }
    println!();
    println!(
        "{}",
        balance_line(report.balance_before, report.balance_after)
    );
    let verb = if execute {
        "Turned off"
    } else {
        "Would turn off"
    };
    for line in tally_lines(verb, &report.turned_off) {
        println!("{}", line);
    }
    let verb = if execute {
        "Turned on"
    } else {
        "Would turn on"
    };
    for line in tally_lines(verb, &report.turned_on) {
        println!("{line}");
    }
    if !execute {
        println!();
        println!("Dry run. Re-run with --execute to apply.");
        return Ok(());
    }
    println!("Restart the daemon to refresh its in-memory view.");
    Ok(())
}

/// What a dry run says under what it would offer again: the holds are as the
/// last writer left them.
const DRY_RUN: &str = "  a dry run runs no round of the holds' close step (it writes nothing): \
     a run with --execute first brings the holds up to date, and may keep off a coin named here";

/// What a chain phase says of the `more` coins its bound left unasked;
/// nothing when it reached them all.
fn unasked(more: usize) -> String {
    if more == 0 {
        return String::new();
    }
    format!(
        " ({more} more not asked about: --max-chain-checks bounds each phase by itself; \
         run again with --execute to go on)"
    )
}

/// Phase (b)'s first lines: how many spendable outputs it asked about, how
/// many the bound left unasked, and where the phase stands.
fn chain_check_lines(report: &OutputsReport, execute: bool) -> [String; 2] {
    [
        format!(
            "Phase (b) chain check: {} spendable output(s) probed{}",
            report.chain_checked,
            unasked(report.more_to_check)
        ),
        report.on_standing.line(execute),
    ]
}

/// Phase (c)'s lines: what it asked the chain about, where it stands, what
/// it offers again, and every coin it left off with why.
fn back_on_lines(report: &OutputsReport, execute: bool) -> Vec<String> {
    let rows: u64 = report.turned_on.iter().map(|t| t.rows).sum();
    let sats: u64 = report.turned_on.iter().map(|t| t.sats).sum();
    let mut lines = vec![
        format!(
            "Phase (c) back on: {} output(s) that read off with no spender probed{}",
            report.back_on_checked,
            unasked(report.more_off)
        ),
        format!(
            "  changed in the last day, taken first: {}",
            report.recent_first
        ),
        report.off_standing.line(execute),
        format!(
            "  unspent by two providers' clean answers{}: {rows} ({sats} sats)",
            if execute {
                " — offered again"
            } else {
                " — would offer again"
            }
        ),
    ];
    if !execute {
        lines.push(DRY_RUN.to_string());
    }
    lines.push(format!("  left off: {}", report.left_off.len()));
    for (outpoint, why) in &report.left_off {
        lines.push(format!("    left off: {outpoint}: {why}"));
    }
    lines
}

#[cfg(test)]
mod back_on_tests;
#[cfg(test)]
mod place_tests;

/// Phases (a) and (b) alone on a store, as [`reconcile`] runs them: the
/// store's own consistency, then the chain check of what reads spendable.
/// The tests of those two phases call it on a bare schema.
#[cfg(test)]
pub async fn reconcile_outputs_with<IF: Future<Output = InputSpend>>(
    store: &StorageSqlx,
    execute: bool,
    max_chain_checks: usize,
    input_spend: impl Fn(String, u32) -> IF,
) -> Result<OutputsReport> {
    let mut report = OutputsReport::begun(store.pool()).await?;
    phase_a(store, execute, &mut report).await?;
    let none = HashSet::new();
    phase_b(
        store,
        execute,
        max_chain_checks,
        &none,
        &input_spend,
        &mut report,
    )
    .await?;
    report.finished(store.pool(), execute).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bsv_sdk::script::{LockingScript, UnlockingScript};
    use bsv_sdk::transaction::{Transaction, TransactionInput, TransactionOutput};

    /// A store over hand-made tables (no migration), as the pass reads and
    /// writes one: its reader and its own writes.
    async fn fixture() -> (StorageSqlx, String, Vec<u8>) {
        let store = crate::test_support::file_store().await;
        sqlx::query(
            "CREATE TABLE transactions (
                transaction_id INTEGER PRIMARY KEY AUTOINCREMENT,
                txid TEXT NOT NULL, status TEXT NOT NULL, raw_tx BLOB, created_at TEXT,
                is_outgoing INTEGER NOT NULL DEFAULT 1)",
        )
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE outputs (
                output_id INTEGER PRIMARY KEY AUTOINCREMENT,
                transaction_id INTEGER NOT NULL, spendable INTEGER NOT NULL DEFAULT 0,
                spent_by INTEGER, satoshis INTEGER NOT NULL DEFAULT 0, vout INTEGER NOT NULL DEFAULT 0,
                basket_id INTEGER, updated_at TEXT)",
        )
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE output_baskets (
                basket_id INTEGER PRIMARY KEY, name TEXT NOT NULL,
                is_deleted INTEGER NOT NULL DEFAULT 0)",
        )
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO output_baskets (basket_id, name) VALUES (1, 'default'), (2, 'protocol')",
        )
        .write_on(&store)
        .await
        .unwrap();
        // Parent tx 1 (`cd…`, completed) with output vout 0 = output 1, shown
        // UNSPENT, in the default basket.
        let parent_txid = "cd".repeat(32);
        sqlx::query(
            "INSERT INTO transactions (transaction_id, txid, status) VALUES (1, ?, 'completed')",
        )
        .bind(&parent_txid)
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query("INSERT INTO outputs (output_id, transaction_id, spendable, spent_by, satoshis, vout, basket_id) VALUES (1, 1, 1, NULL, 5000, 0, 1)")
            .write_on(&store)
            .await
            .unwrap();
        // A real child tx spending parent:0.
        let mut child = Transaction::new();
        child.set_version(1);
        let mut cin = TransactionInput::new(parent_txid.parse().unwrap(), 0);
        cin.unlocking_script = Some(UnlockingScript::from_hex("00").unwrap());
        child.inputs_mut().push(cin);
        child.outputs_mut().push(TransactionOutput {
            satoshis: Some(4_000),
            locking_script: LockingScript::from_hex(
                "76a914000000000000000000000000000000000000000088ac",
            )
            .unwrap(),
            change: true,
        });
        (store, child.id(), child.to_binary())
    }

    async fn lock(store: &StorageSqlx, output_id: i64) -> (i64, Option<i64>) {
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
            .bind(output_id)
            .fetch_one(store.pool())
            .await
            .unwrap()
    }

    /// THE p23 SHAPE, red→green: the child is LIVE (`completed`, mined) yet
    /// its input still reads spendable — phase (a) re-links it from the
    /// child's own bytes, no network asked.
    #[tokio::test]
    async fn phase_a_relinks_an_input_of_a_live_tx_the_db_shows_unspent() {
        let (store, child_txid, child_raw) = fixture().await;
        sqlx::query("INSERT INTO transactions (transaction_id, txid, status, raw_tx) VALUES (2, ?, 'completed', ?)")
            .bind(&child_txid)
            .bind(&child_raw)
            .write_on(&store)
            .await
            .unwrap();
        let probed = std::cell::Cell::new(0u32);
        let dry = reconcile_outputs_with(&store, false, 100, |_s, _v| {
            probed.set(probed.get() + 1);
            async { InputSpend::Unspent }
        })
        .await
        .unwrap();
        assert_eq!((dry.relinked_count, dry.relinked_sats), (1, 5000));
        assert_eq!(lock(&store, 1).await, (1, None), "dry run touches nothing");
        let wet = reconcile_outputs_with(&store, true, 100, |_s, _v| {
            probed.set(probed.get() + 1);
            async { InputSpend::Unspent }
        })
        .await
        .unwrap();
        assert!(wet.applied);
        assert_eq!(wet.relinked_count, 1);
        assert_eq!(
            lock(&store, 1).await,
            (0, Some(2)),
            "spent by the live child"
        );
        assert_eq!(
            wet.chain_checked, 0,
            "a re-linked coin is not chain-checked"
        );
        assert_eq!(
            probed.get(),
            1,
            "only the dry run's phase (b) probed it, once"
        );
    }

    /// Phase (b): a coin the chain says a CONFIRMED stranger spent is gone.
    #[tokio::test]
    async fn phase_b_relinquishes_a_coin_spent_by_a_confirmed_stranger() {
        let (store, _, _) = fixture().await;
        let r = reconcile_outputs_with(&store, true, 100, |_s, _v| async {
            InputSpend::SpentBy {
                txid: "98".repeat(32),
                confirmed: true,
            }
        })
        .await
        .unwrap();
        assert_eq!((r.relinquished_count, r.relinquished_sats), (1, 5000));
        assert_eq!(
            lock(&store, 1).await,
            (0, None),
            "unspendable, unlocked: gone"
        );
    }

    /// Phase (b): the confirmed spender is a LIVE tx of ours whose bytes the
    /// DB lacks — re-linked, never discarded.
    #[tokio::test]
    async fn phase_b_relinks_when_the_confirmed_spender_is_ours() {
        let (store, child_txid, _) = fixture().await;
        sqlx::query(
            "INSERT INTO transactions (transaction_id, txid, status) VALUES (2, ?, 'completed')",
        )
        .bind(&child_txid)
        .write_on(&store)
        .await
        .unwrap();
        let spender = child_txid.to_ascii_uppercase();
        let r = reconcile_outputs_with(&store, true, 100, move |_s, _v| {
            let t = spender.clone();
            async move {
                InputSpend::SpentBy {
                    txid: t,
                    confirmed: true,
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(r.relinked_from_chain_count, 1);
        assert_eq!(r.relinquished_count, 0);
        assert_eq!(lock(&store, 1).await, (0, Some(2)));
    }

    /// Phase (b): unspent stays spendable; unknown and an unconfirmed
    /// competitor are untouched and reported.
    #[tokio::test]
    async fn phase_b_keeps_unspent_and_never_moves_an_unknown() {
        let (store, _, _) = fixture().await;
        let r = reconcile_outputs_with(&store, true, 100, |_s, _v| async { InputSpend::Unspent })
            .await
            .unwrap();
        assert_eq!(r.unspent_count, 1);
        assert_eq!(lock(&store, 1).await, (1, None));
        let r = reconcile_outputs_with(&store, true, 100, |_s, _v| async { InputSpend::Unknown })
            .await
            .unwrap();
        assert_eq!(r.unknown_count, 1);
        assert_eq!(r.unknown, vec![format!("{}.0", "cd".repeat(32))]);
        assert_eq!(
            lock(&store, 1).await,
            (1, None),
            "an unknown never moves money"
        );
        let r = reconcile_outputs_with(&store, true, 100, |_s, _v| async {
            InputSpend::SpentBy {
                txid: "98".repeat(32),
                confirmed: false,
            }
        })
        .await
        .unwrap();
        assert_eq!(r.unknown_count, 1);
        assert_eq!(lock(&store, 1).await, (1, None));
    }

    /// The chain-check bound: at most `max` probes per pass, and the report
    /// says more remain.
    #[tokio::test]
    async fn phase_b_is_bounded_per_pass() {
        let (store, _, _) = fixture().await;
        for vout in 1..=4 {
            sqlx::query("INSERT INTO outputs (transaction_id, spendable, spent_by, satoshis, vout) VALUES (1, 1, NULL, 10, ?)")
                .bind(vout)
                .write_on(&store)
                .await
                .unwrap();
        }
        let r = reconcile_outputs_with(&store, false, 2, |_s, _v| async { InputSpend::Unspent })
            .await
            .unwrap();
        assert_eq!(r.chain_checked, 2);
        assert_eq!(
            r.more_to_check, 3,
            "the fixture's coin and three of the four"
        );
    }

    /// The measured move of the default basket's balance; `None` on a dry run.
    fn delta(r: &OutputsReport) -> Option<i64> {
        r.balance_after.map(|a| a as i64 - r.balance_before as i64)
    }

    /// A stranger's confirmed spend of every probed coin.
    async fn spent_by_a_stranger(_s: String, _v: u32) -> InputSpend {
        InputSpend::SpentBy {
            txid: "98".repeat(32),
            confirmed: true,
        }
    }

    /// #53 (p3, p7, p35): a protocol output in another basket, spent on chain
    /// by a counterparty's confirmed tx, is relinquished, and the balance
    /// does not move: the measured delta is 0 and the row shows under its
    /// own basket.
    #[tokio::test]
    async fn a_relinquished_output_in_another_basket_leaves_the_balance_where_it_was() {
        let (store, _, _) = fixture().await;
        sqlx::query("UPDATE outputs SET basket_id = 2 WHERE output_id = 1")
            .write_on(&store)
            .await
            .unwrap();
        sqlx::query("INSERT INTO outputs (transaction_id, spendable, spent_by, satoshis, vout, basket_id) VALUES (1, 1, NULL, 700, 1, 1)")
            .write_on(&store)
            .await
            .unwrap();
        let r = reconcile_outputs_with(&store, true, 100, |s, v| async move {
            if v == 0 {
                spent_by_a_stranger(s, v).await
            } else {
                InputSpend::Unspent
            }
        })
        .await
        .unwrap();
        assert_eq!((r.relinquished_count, r.relinquished_sats), (1, 5000));
        assert_eq!((r.balance_before, r.balance_after), (700, Some(700)));
        assert_eq!(delta(&r), Some(0));
        assert_eq!(
            r.turned_off,
            vec![BasketTally {
                basket: "protocol".into(),
                rows: 1,
                sats: 5000
            }]
        );
        assert_eq!(
            tally_lines("Turned off", &r.turned_off),
            vec!["Turned off: 1 rows, 5000 sats in protocol".to_string()]
        );
    }

    /// #53: phase (a) counts only rows that were on. A row its live spender
    /// consumed that already reads `spendable = 0` is "already off", never in
    /// the re-linked sats, and still gets its `spent_by` link.
    #[tokio::test]
    async fn a_phase_a_row_already_off_is_named_apart_and_still_linked() {
        let (store, child_txid, child_raw) = fixture().await;
        sqlx::query("UPDATE outputs SET spendable = 0 WHERE output_id = 1")
            .write_on(&store)
            .await
            .unwrap();
        sqlx::query("INSERT INTO transactions (transaction_id, txid, status, raw_tx) VALUES (2, ?, 'completed', ?)")
            .bind(&child_txid)
            .bind(&child_raw)
            .write_on(&store)
            .await
            .unwrap();
        let dry =
            reconcile_outputs_with(&store, false, 100, |_s, _v| async { InputSpend::Unspent })
                .await
                .unwrap();
        assert_eq!((dry.relinked_count, dry.relinked_sats), (0, 0));
        assert_eq!((dry.already_off_count, dry.already_off_sats), (1, 5000));
        assert!(dry.turned_off.is_empty());
        assert_eq!(dry.balance_after, None, "a dry run reads the balance once");
        let wet = reconcile_outputs_with(&store, true, 100, |_s, _v| async { InputSpend::Unspent })
            .await
            .unwrap();
        assert_eq!((wet.relinked_count, wet.relinked_sats), (0, 0));
        assert_eq!((wet.already_off_count, wet.already_off_sats), (1, 5000));
        assert!(wet.turned_off.is_empty());
        assert_eq!(delta(&wet), Some(0));
        assert_eq!(lock(&store, 1).await, (0, Some(2)), "linked to its spender");
    }

    /// #53: the measured delta is the default-basket rows the pass turned
    /// off, and nothing else (a phase (a) re-link and a phase (b)
    /// relinquish, beside a protocol-basket relinquish).
    #[tokio::test]
    async fn the_measured_delta_equals_the_default_basket_rows_turned_off() {
        let (store, child_txid, child_raw) = fixture().await;
        sqlx::query("INSERT INTO transactions (transaction_id, txid, status, raw_tx) VALUES (2, ?, 'completed', ?)")
            .bind(&child_txid)
            .bind(&child_raw)
            .write_on(&store)
            .await
            .unwrap();
        sqlx::query("INSERT INTO outputs (transaction_id, spendable, spent_by, satoshis, vout, basket_id) VALUES (1, 1, NULL, 1200, 1, 1), (1, 1, NULL, 300, 2, 2), (1, 1, NULL, 50, 3, 1)")
            .write_on(&store)
            .await
            .unwrap();
        let r = reconcile_outputs_with(&store, true, 100, |s, v| async move {
            if v == 3 {
                InputSpend::Unspent
            } else {
                spent_by_a_stranger(s, v).await
            }
        })
        .await
        .unwrap();
        assert_eq!(r.balance_before, 5000 + 1200 + 50);
        let default_off = r.turned_off.iter().find(|t| t.basket == "default").unwrap();
        assert_eq!((default_off.rows, default_off.sats), (2, 6200));
        assert_eq!(delta(&r), Some(-(default_off.sats as i64)));
        assert_eq!(r.balance_after, Some(50));
        assert_eq!(
            balance_line(r.balance_before, r.balance_after),
            "Balance (default basket): 6250 -> 50 (-6200 sats)"
        );
    }

    /// R9 (#660), phase (a): a row whose stored bytes are not the
    /// transaction of its txid names no input. Planted: the child's bytes
    /// under another txid. No coin moves.
    #[tokio::test]
    async fn phase_a_bytes_that_do_not_hash_to_the_rows_txid_move_no_coin() {
        let (store, child_txid, child_raw) = fixture().await;
        let planted = "ab".repeat(32);
        assert_ne!(planted, child_txid);
        sqlx::query("INSERT INTO transactions (transaction_id, txid, status, raw_tx) VALUES (2, ?, 'completed', ?)")
            .bind(&planted)
            .bind(&child_raw)
            .write_on(&store)
            .await
            .unwrap();
        for execute in [false, true] {
            let r = reconcile_outputs_with(&store, execute, 100, |_s, _v| async {
                InputSpend::Unknown
            })
            .await
            .unwrap();
            assert_eq!(r.relinked_count + r.already_off_count, 0);
            assert!(r.turned_off.is_empty(), "nothing counted turned off");
        }
        assert_eq!(lock(&store, 1).await, (1, None), "the coin stays offered");
    }

    /// R9 (#660), phase (b): the relinquish reads the wallet library's
    /// bound spender alone; for each missing binding (the library's answer
    /// for it, `test_support::lost_bound`) no coin moves, and the spender's
    /// own bytes, outpoint and root relinquish.
    #[tokio::test]
    async fn phase_b_moves_a_coin_only_on_a_spender_bound_by_bytes_outpoint_and_root() {
        for case in crate::test_support::lost_bound::cases() {
            let (store, _, _) = fixture().await;
            let r = reconcile_outputs_with(&store, true, 100, |src, vout| {
                crate::commands::cleanup_abandoned::probe_case(&case, src, vout)
            })
            .await
            .unwrap();
            if case.honest {
                assert_eq!(r.relinquished_count, 1, "{}", case.name);
                assert_eq!(lock(&store, 1).await, (0, None), "{}", case.name);
            } else {
                assert_eq!(r.relinquished_count, 0, "{}", case.name);
                assert_eq!(r.unknown_count, 1, "{}", case.name);
                assert_eq!(lock(&store, 1).await, (1, None), "{}", case.name);
            }
        }
    }
}
