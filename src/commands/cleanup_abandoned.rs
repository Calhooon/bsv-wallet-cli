use anyhow::{Context, Result};
use bsv_wallet_toolbox::services::{BoundSpender, UtxoVerdict};
use bsv_wallet_toolbox::{Chain, StorageSqlx, WalletServices};
use sqlx::Row;
use std::future::Future;

use crate::broadcast_verify::{
    BroadcastVerification, BroadcastVerifier, ChainIndexAnswer, PresenceReport,
};
use crate::commands::balance::{
    balance_line, basket_beside_holds, tally, tally_lines, BasketTally, BASKET_NAME_SQL,
};
use crate::competitor_depth::{Beaten, Judge, Taker};
use crate::context::WalletContext;

/// What the chain says about ONE input outpoint of a candidate transaction
/// (THE RELEASE RULE's per-input primitive, 2026-08-29).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputSpend {
    /// The outpoint is in an explorer's unspent set: safe to release.
    Unspent,
    /// The outpoint is spent by `txid`, whose own bytes name the outpoint
    /// as an input; `confirmed` = we hold a merkle proof of that spend
    /// whose root the header service checked.
    SpentBy { txid: String, confirmed: bool },
    /// Cannot say: could not look, no spender named while the explorers
    /// do not list the outpoint as unspent (a phantom parent reads this
    /// way), or one explorer's answer (unspent or not listed) no second
    /// explorer confirmed. Never released.
    Unknown,
}

/// One input of a candidate as this pass judges it: the chain's answer, or a
/// spend that frees nothing yet. A mined spender the probe names is always the
/// second: this pass never says itself how deep it is. The one judge does
/// ([`bsv_wallet_cli::competitor_depth::Judge`]), which keeps its checked
/// proof on the payment's row, and the coins that proof takes are the first
/// from then on. `reconcile-outputs` and `sync`, which act on a competitor's
/// first block, read the probe's answer as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputWord {
    /// The probe's answer; a confirmed spender is one the judge found at the
    /// spend depth.
    Chain(InputSpend),
    /// Lost to a mined transaction not judged to be at this wallet's spend
    /// depth: its block can still be replaced, so nothing is freed and
    /// nothing retired on it.
    BelowDepth {
        /// The spender.
        txid: String,
    },
}

impl From<InputSpend> for InputWord {
    fn from(answer: InputSpend) -> Self {
        match answer {
            InputSpend::SpentBy {
                txid,
                confirmed: true,
            } => Self::BelowDepth { txid },
            answer => Self::Chain(answer),
        }
    }
}

/// `proven_tx_reqs` statuses the monitor's proof pass (and the send/no-send
/// tasks) keep polling. A req a retire leaves in one of these keeps the
/// wallet asking every provider about a transaction it already gave up on,
/// every minute, forever (the soak wallet, 2026-06-29..09-04: three reqs).
const POLLED_REQ_STATUSES: &str =
    "'unmined', 'unknown', 'callback', 'sending', 'unconfirmed', 'unsent', 'nosend'";

/// Summary of one reconcile pass over abandoned transactions.
#[derive(Default, Debug, Clone)]
pub struct ReconcileReport {
    /// The absence threshold (minutes) this pass ran with.
    pub absence_minutes: i64,
    /// `unproven` txs inspected (after the min-age filter).
    pub checked: usize,
    /// txids some source still holds (kept spendable).
    pub kept: Vec<String>,
    /// txids whose absence was NOT definitive (a lone index miss, a source
    /// fault, probing disabled) — kept, because an unknown never releases
    /// money. Surfaced so an operator sees what the sweep could not decide.
    pub inconclusive: Vec<String>,
    /// txids absent from the chain index while the broadcaster holds or has
    /// seen them, YOUNGER than the threshold: `(txid, age in minutes)`. Kept:
    /// the absence clock is running.
    pub absent_on_clock: Vec<(String, i64)>,
    /// txids DEFINITIVELY absent (broadcaster + chain index both 404, no
    /// source holding them) that no broadcaster ever took (the tracker's
    /// `built`): abandoned.
    pub abandoned: Vec<String>,
    /// txids DEFINITIVELY absent that no broadcaster took, under `hold`: a
    /// hold opened (on a dry run, one would be), never abandoned. Its
    /// inputs stay locked until its proof or a competitor's checked proof.
    pub held: Vec<String>,
    /// txids whose hold is open (under either value): the presence probe is
    /// not asked, the input-spend question is; never abandoned on an
    /// absence, retired only by a competitor's confirmed spend of an input.
    pub held_open: Vec<String>,
    /// txids DEFINITIVELY absent that a broadcaster took (an accepting word
    /// in the wallet's records, [`crate::retire_guard::broadcaster_took`]):
    /// kept, never abandoned (bsv-stack-lean #66; #24). They stay, re-asked,
    /// until a proof, a node verdict or a competitor's checked proof.
    pub absent_announced: Vec<String>,
    /// txids DEFINITIVELY absent, each with a payment built on it that may
    /// still be mined by a broadcaster's doing
    /// ([`crate::retire_guard::may_be_mined`]): kept, never abandoned.
    pub kept_below: Vec<(String, String)>,
    /// txids a broadcaster keeps beside another transaction that spends the
    /// same coin, by its status now or its last word on record: they may still
    /// be mined, so they are never abandoned, under either value.
    pub contended: Vec<String>,
    /// txids absent from the chain index PAST the threshold while the
    /// broadcaster still holds or has seen them: `(txid, age in minutes)`.
    /// A broadcaster's SEEN is not chain evidence, and the broadcaster
    /// holding it is its acceptance: named and kept (until 0.7.2 abandoned).
    pub absent_past_threshold: Vec<(String, i64)>,
    /// txids DEFINITIVELY DEAD BY CONFLICT: an input of theirs is chain-spent
    /// by a DIFFERENT, CONFIRMED txid, so the bytes can never mine however
    /// many sources still hold them (the run-B heal's sharp edge: 11
    /// phantom-parent outputs counted as balance behind one "held" tx).
    /// Abandoned like the absent set.
    pub conflicted: Vec<String>,
    /// txids an input of which is spent by a mined transaction that is not
    /// at `SPEND_DEPTH` yet, and those built on one: kept, nothing freed,
    /// asked again next pass.
    pub conflict_below_depth: Vec<String>,
    /// Proof requests still polled for transactions this wallet already
    /// failed (after the min-age filter): inspected.
    pub stale_reqs_checked: usize,
    /// Those retired (or, on a dry run, to retire): the transaction is
    /// definitively absent, or absent from the chain index past the
    /// threshold. txids.
    pub stale_reqs_retired: Vec<String>,
    /// Those the chain index KNOWS: the wallet's `failed` verdict is the
    /// suspect one, so the req is left to the proof pass and the unfail
    /// path. txids.
    pub stale_reqs_known: Vec<String>,
    /// Those kept: a broadcaster took the transaction or may still have it by
    /// the wallet's own records, so no provider is asked; or nothing decided
    /// it, and it is asked again ([`StaleAsks`]). txids.
    pub stale_reqs_kept: Vec<String>,
    /// Whether `execute` actually applied the cleanup.
    pub applied: bool,
    /// Whether the pass ran with `--execute` (a dry run says "would").
    pub executed: bool,
    /// Transactions transitioned `unproven`/`sending` -> `failed`.
    pub failed: u64,
    /// `proven_tx_reqs` rows moved to `invalid` (the failed transactions'
    /// own reqs plus the stale ones).
    pub reqs_retired: u64,
    /// Inputs of abandoned txs VERIFIED unspent and restored to spendable.
    pub restored_count: u64,
    pub restored_sats: u64,
    /// Inputs of abandoned txs chain-spent by another confirmed tx —
    /// RELINQUISHED (unspendable, unlocked): they are gone, never balance.
    pub relinquished_count: u64,
    pub relinquished_sats: u64,
    /// Inputs of abandoned txs the chain could not vouch for, or that another
    /// standing payment of this store spends: kept LOCKED (an unknown never
    /// releases money; an operator can revisit).
    pub kept_locked_count: u64,
    /// Phantom outputs of abandoned txs invalidated (spendable=0).
    pub phantom_count: u64,
    pub phantom_sats: u64,
    /// The default basket's spendable sum (what `balance` reads) before the
    /// pass (#53).
    pub balance_before: u64,
    /// The same read after the pass; `None` on a dry run. The CLI reads it
    /// again after the descendants' retirement, so its line covers that too.
    pub balance_after: Option<u64>,
    /// Rows this pass turned off (`spendable` 1 -> 0: a relinquished input
    /// that was on, a phantom output), per basket; on a dry run, the rows it
    /// would.
    pub turned_off: Vec<BasketTally>,
    /// Rows this pass turned on (a restored input that was off), per basket;
    /// on a dry run, the rows it would.
    pub turned_on: Vec<BasketTally>,
}

impl ReconcileReport {
    /// Every transaction this pass abandons (or would): absent and never
    /// taken by a broadcaster, dead by conflict.
    pub fn dead_txids(&self) -> Vec<String> {
        self.abandoned
            .iter()
            .cloned()
            .chain(self.conflicted.iter().cloned())
            .collect()
    }

    /// Whether an `--execute` run would write anything.
    pub fn has_work(&self) -> bool {
        !self.abandoned.is_empty()
            || !self.held.is_empty()
            || !self.conflicted.is_empty()
            || !self.stale_reqs_retired.is_empty()
    }
}

/// Core reconcile, shared by the CLI `cleanup-abandoned` command and the daemon's
/// periodic ticker.
///
/// Scans `status='unproven'` (and ≥10-min-old `status='sending'`) transactions
/// that are at least `min_age_secs` old and decides each on TWO chain
/// questions (THE RELEASE RULE, 2026-08-29):
///
/// 1. **Is any input chain-spent by a DIFFERENT, CONFIRMED tx?** Then the tx is
///    DEFINITIVELY DEAD whatever the presence probe says — a peer's orphan pool
///    "holding" it is holding bytes that can never mine (run B's heal: one
///    kept tx froze 11 phantom-parent outputs as balance). Abandoned.
/// 2. Otherwise, **is the tx present anywhere?** `BroadcastVerifier::single_pass`
///    (the broadcaster it was submitted to, GorillaPool ARC, TAAL ARC and
///    WhatsOnChain), read as a [`PresenceReport`]: the chain index holding it
///    ⇒ kept; DEFINITIVE absence (broadcaster JSON-404 AND index 404) ⇒
///    abandoned when no broadcaster ever took it (the tracker's `built`),
///    kept when one did, or when what is built on it may still be mined; the
///    chain index answering 404 while the broadcaster
///    merely holds or has seen it ⇒ the absence clock, named and kept on
///    both sides of `BROADCAST_ABSENCE_MINUTES` (default 30): the
///    broadcaster holding it is its acceptance, and the tracker refuses the
///    host's abandon once a broadcaster took a transaction (bsv-stack-lean
///    #66; #24). Until 0.7.2 it was abandoned past the threshold. A lone
///    index miss with the broadcaster silent, a source fault, probing
///    disabled ⇒ `Inconclusive`, kept.
///
/// Abandoning is per-input verified, never blind: an input the chain says is
/// UNSPENT is restored; one spent by another confirmed tx is RELINQUISHED
/// (unspendable, unlocked — it is gone); one the chain cannot vouch for stays
/// LOCKED. The tx's own outputs go unspendable, the tx `failed`, and its
/// `proven_tx_reqs` row `invalid` so the proof pass stops asking about it.
///
/// A second scan covers the proof requests an earlier verdict left behind:
/// reqs still in a polled status for transactions already `failed`. Each is
/// probed the same way, never retired blind: definitive absence (or absence
/// past the threshold) retires the req; a transaction the chain index knows
/// is left alone (the `failed` verdict is the suspect one there).
///
/// The hold (`REFUSED_PAYMENT_COINS`, [`crate::refusal_hold`]): under
/// `hold` a definitive absence of a transaction no broadcaster took opens a
/// hold by `road` and abandons nothing: its inputs stay locked until its
/// proof or a competitor's checked proof. A row whose hold is open is not
/// asked the presence probe under either value; its inputs are still asked
/// the spend question. A payment found beaten there, held before or not, is
/// held as beaten and judged as every beaten payment is
/// ([`crate::competitor_depth`]): only once the competitor's checked proof,
/// kept on the payment's row, is at the spend depth is it retired by the
/// conflict path and its hold ended `competitor`, so a block replaced later
/// opens the hold again.
///
/// Operates on the caller's store: its reads on the reader, its writes in
/// `write_tx` transactions on the store's one writer (bsv-wallet-cli #44),
/// so the daemon's pass queues behind its own `createAction` instead of
/// racing it on a second connection.
pub async fn reconcile<V: WalletServices>(
    storage: &StorageSqlx,
    services: &V,
    chain: Chain,
    config: &crate::config::Config,
    road: crate::refusal_hold::Road,
    (min_age_secs, execute): (i64, bool),
    asks: &StaleAsks,
) -> Result<ReconcileReport> {
    let verifier = BroadcastVerifier::single_pass(chain, config);
    let pool = storage.pool();
    let tick = &crate::tracker_host::TickOptions::from_config(config);
    reconcile_asking(
        storage,
        crate::refusal_hold::HoldingAt(
            crate::refusal_hold::Holding::new(config.host.refused_payment_coins, road),
            Some((services, tick)),
        ),
        (min_age_secs, config.reconcile.absence_minutes),
        execute,
        asks,
        (
            |txid: String| {
                let v = verifier.clone();
                async move { v.verify_report(&txid).await }
            },
            |src: String, vout: u32| async move {
                let script = stored_locking_script(pool, &src, vout).await;
                probe_input_spend(services, &src, vout, script.as_deref()).await
            },
        ),
    )
    .await
}

/// The coins of `payment` that `answers` name mined spends of, and the
/// spenders' names.
fn taken_and_names(
    payment: &str,
    answers: &[(TrackedInput, InputWord)],
) -> (Vec<(String, i64)>, Vec<String>) {
    answers
        .iter()
        .filter_map(|(input, answer)| match answer {
            InputWord::BelowDepth { txid } if !txid.eq_ignore_ascii_case(payment) => {
                Some((input.outpoint(), txid.to_ascii_lowercase()))
            }
            _ => None,
        })
        .unzip()
}

/// `payment` was found beaten: a chain index named mined spends of its coins.
/// On `--execute` it is held with all that is built on it, the names are kept
/// on its row, and the judge asks for the proof, checks and keeps it. Answers
/// the competitor and what it takes once it is at the spend depth, `None`
/// while it is not: the hold stands, and the close step ends it. A dry run
/// asks the judge the same and writes nothing. With no judge (the injected
/// seam) nothing is at the depth.
async fn judge_the_beaten(
    storage: &StorageSqlx,
    judge: Option<&mut Judge<'_, dyn WalletServices + '_>>,
    payment: &str,
    answers: &[(TrackedInput, InputWord)],
    (execute, now): (bool, i64),
) -> Result<Option<Taker>> {
    let (coins, names) = taken_and_names(payment, answers);
    if !execute {
        return match judge {
            Some(judge) => judge.would_take_at_depth(payment, &names).await,
            None => Ok(None),
        };
    }
    let opened =
        crate::store::refusal_hold::beaten::open_seen(storage, payment, &coins, now).await?;
    crate::refusal_hold::beaten::log(&opened);
    let Some(judge) = judge else {
        return Ok(None);
    };
    judge.name(payment, (&names, &coins)).await?;
    Ok(judge.takes_at_depth(payment).await)
}

/// The locking script of one of our own outpoints, from our own rows: the
/// output's stored script, else the script at `vout` of the stored parent.
/// `None` when the store holds neither (the unspent question then cannot be
/// asked, and the probe answers `Unknown`).
pub(crate) async fn stored_locking_script(
    pool: &sqlx::SqlitePool,
    src: &str,
    vout: u32,
) -> Option<Vec<u8>> {
    let row = sqlx::query(
        "SELECT o.locking_script AS script, t.raw_tx AS raw \
         FROM outputs o JOIN transactions t ON t.transaction_id = o.transaction_id \
         WHERE lower(t.txid) = ? AND o.vout = ? LIMIT 1",
    )
    .bind(src.to_ascii_lowercase())
    .bind(vout as i64)
    .fetch_optional(pool)
    .await
    .ok()??;
    if let Ok(Some(script)) = row.try_get::<Option<Vec<u8>>, _>("script") {
        if !script.is_empty() {
            return Some(script);
        }
    }
    let raw = row.try_get::<Option<Vec<u8>>, _>("raw").ok()??;
    let tx = bsv_sdk::transaction::Transaction::from_binary(&raw).ok()?;
    tx.outputs()
        .get(vout as usize)
        .map(|o| o.locking_script.to_binary())
}

/// The one spend probe (Rule 28, C5 and C7): `cleanup-abandoned`,
/// `reconcile-outputs`, the daemon's sweep and `sync --reconcile-spent`.
/// Headers and proofs establish inclusion, never that an output is unspent;
/// our outputs table knows only our own spends. Ask the toolbox's
/// `is_utxo_with_spender` once for the verdict and the bound spender together.
///
/// The ladder asks WhatsOnChain, BananaBlocks and Bitails until two agree on
/// the unspent set, and binds a spender named by `/spent` or `/txo` using its
/// own bytes. A bound spender outranks unspent hints; `confirmed` requires
/// its merkle path checked against the header service. With no header
/// service, bytes still bind it as `SpentHint` with `confirmed: false`.
/// A named spender whose bytes cannot bear it out yields `(Unknown, None)`,
/// never the unspent hint (toolbox 0.13.1, #96).
///
/// The 0.18.2 move (#196) removes the CLI's preceding spender lookup:
/// one ladder pass per outpoint, four explorer requests in the toolbox's
/// bound-spender witness with or without the header service. Without a
/// header service this is four rather than 0.13.0's two; no proof is fetched.
/// A proof and its header, when needed, are separate from that explorer count.
///
/// Without our stored `locking_script`, ask under the empty script so a
/// bound spender can still answer, but never release on an unspent hint.
pub(crate) async fn probe_input_spend<V: WalletServices>(
    services: &V,
    src: &str,
    vout: u32,
    locking_script: Option<&[u8]>,
) -> InputSpend {
    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    // Break-glass (Rule 28, C5 and C7): the unspent set and the spender,
    // one pass of the toolbox's ladder. No header or proof says an output
    // is unspent or spent by someone else, and our outputs table knows
    // only our own spends; the ladder names a spender only by its own
    // bytes, and `confirmed` only by its proof against the header service.
    let script = locking_script.unwrap_or(&[]);
    match services.is_utxo_with_spender(src, vout, script).await {
        (_, Some(BoundSpender { txid, confirmed })) => InputSpend::SpentBy { txid, confirmed },
        // The outpoint in two unspent sets under our own stored script: no
        // stranger's spend is known, and its parent exists.
        (UtxoVerdict::UnspentHint, None) if locking_script.is_some() => InputSpend::Unspent,
        // No spender bound: a `Spent` or `SpentHint` names nobody to
        // relinquish on; `Unknown` could not look; an unspent hint for a
        // script we do not hold was asked for no output of ours.
        (
            UtxoVerdict::UnspentHint
            | UtxoVerdict::Spent
            | UtxoVerdict::SpentHint
            | UtxoVerdict::Unknown,
            None,
        ) => InputSpend::Unknown,
    }
}

/// The probe of one of R9's cases (#660, `test_support::lost_bound`): the
/// case's services asked under a stored script of ours.
#[cfg(test)]
pub(crate) async fn probe_case(
    case: &crate::test_support::lost_bound::Case,
    src: String,
    vout: u32,
) -> InputSpend {
    let script = crate::test_support::p2pkh([0xdb; 20]);
    probe_input_spend(&case.services(), &src, vout, Some(&script)).await
}

/// A candidate to abandon: `(transaction_id, txid, per-input chain answers)`.
type DeadCandidate = (i64, String, Vec<(TrackedInput, InputWord)>);

/// One tracked input of a candidate tx: the coin it locks and where it came from.
struct TrackedInput {
    output_id: i64,
    satoshis: i64,
    /// `spendable = 1` when read (a locked input is normally off).
    spendable: bool,
    basket: String,
    source_txid: String,
    vout: u32,
}

impl TrackedInput {
    /// The outpoint as the holds and the competitors' bytes name it.
    fn outpoint(&self) -> (String, i64) {
        (self.source_txid.to_ascii_lowercase(), i64::from(self.vout))
    }
}

async fn tracked_inputs(pool: &sqlx::SqlitePool, tx_id: i64) -> Result<Vec<TrackedInput>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT o.output_id, o.satoshis, o.spendable, o.vout, t.txid AS src, \
         {BASKET_NAME_SQL} AS basket \
         FROM outputs o JOIN transactions t ON t.transaction_id = o.transaction_id \
         WHERE o.spent_by = ?"
    )))
    .bind(tx_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| TrackedInput {
            output_id: r.get("output_id"),
            satoshis: r.get::<i64, _>("satoshis"),
            spendable: r.get::<i64, _>("spendable") == 1,
            basket: r.get::<String, _>("basket"),
            source_txid: r.get::<String, _>("src"),
            vout: r.get::<i64, _>("vout") as u32,
        })
        .collect())
}

/// The pure decision for one candidate given its chain answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The chain index holds it, or a source holds it and the chain index
    /// gave no answer.
    Kept,
    /// Nothing decisive (a probe fault, probing disabled).
    Inconclusive,
    /// Absent from the chain index while the broadcaster holds or has seen
    /// it, younger than the threshold: kept, the clock is running.
    AbsentOnClock,
    /// Definitive absence: the broadcaster answered JSON-404 (or a fatal
    /// verdict) AND the chain index answered 404.
    DeadAbsent,
    /// Absent from the chain index past the threshold while the broadcaster
    /// still holds or has seen it: a broadcaster took it, so it is named and
    /// kept (until 0.7.2 abandoned).
    AbsentPastThreshold,
    /// A broadcaster keeps it beside another transaction that spends the same
    /// coin: it may still be mined, so it is kept whatever the indexes say.
    Contended,
    /// An input is chain-spent by a DIFFERENT tx whose checked proof is at the
    /// spend depth.
    DeadConflict,
    /// An input is spent by a different mined tx short of the spend depth:
    /// kept until the depth, whatever its presence reads.
    ConflictBelowDepth,
}

impl Verdict {
    /// Whether this verdict abandons the transaction.
    pub fn is_dead(self) -> bool {
        matches!(self, Verdict::DeadAbsent | Verdict::DeadConflict)
    }
}

/// The presence half of the rule, for a transaction `age_minutes` old.
///
/// The chain index's own answer settles it when it has one. Otherwise the
/// verifier's `Rejected` (broadcaster JSON-404 or fatal AND chain index 404)
/// is definitive absence, and `network_absent` (chain index 404 while the
/// broadcaster holds or has seen it, no peer node vouching) is the absence
/// clock: past `absence_minutes` it is a verdict, before that a wait. A
/// held transaction with no chain-index answer at all (the index was
/// unreachable) is kept; nothing else decides anything.
pub fn presence_verdict(
    presence: &PresenceReport,
    age_minutes: i64,
    absence_minutes: i64,
) -> Verdict {
    if matches!(presence.chain_index, ChainIndexAnswer::Present(_)) {
        return Verdict::Kept;
    }
    match presence.verification {
        BroadcastVerification::Rejected => Verdict::DeadAbsent,
        BroadcastVerification::Contended => Verdict::Contended,
        _ if presence.network_absent => {
            if age_minutes >= absence_minutes {
                Verdict::AbsentPastThreshold
            } else {
                Verdict::AbsentOnClock
            }
        }
        BroadcastVerification::Confirmed => Verdict::Kept,
        BroadcastVerification::Inconclusive => Verdict::Inconclusive,
    }
}

/// THE two-question rule, as a value: a confirmed spend of any input by a
/// DIFFERENT txid is dead however held; otherwise [`presence_verdict`]
/// decides.
pub fn verdict_for(
    our_txid: &str,
    inputs: &[InputWord],
    presence: &PresenceReport,
    age_minutes: i64,
    absence_minutes: i64,
) -> Verdict {
    if has_conflict(our_txid, inputs) {
        return Verdict::DeadConflict;
    }
    if has_shallow_conflict(our_txid, inputs) {
        return Verdict::ConflictBelowDepth;
    }
    presence_verdict(presence, age_minutes, absence_minutes)
}

fn has_conflict(our_txid: &str, inputs: &[InputWord]) -> bool {
    inputs.iter().any(|i| {
        matches!(i, InputWord::Chain(InputSpend::SpentBy { txid, confirmed: true })
                     if !txid.eq_ignore_ascii_case(our_txid))
    })
}

fn has_shallow_conflict(our_txid: &str, inputs: &[InputWord]) -> bool {
    inputs.iter().any(
        |i| matches!(i, InputWord::BelowDepth { txid } if !txid.eq_ignore_ascii_case(our_txid)),
    )
}

/// When each stale proof request that no record keeps and no answer decided is
/// asked about again: five minutes after the first ask, then twice as long each
/// time, up to once a day. One for the life of a process that runs the pass on a
/// timer; a command has a new one, and asks at once.
#[derive(Default)]
pub struct StaleAsks(std::sync::Mutex<std::collections::HashMap<String, (i64, i64)>>);

impl StaleAsks {
    const FIRST: i64 = 300;
    const LONGEST: i64 = 86_400;

    fn asks(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, (i64, i64)>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether `txid` is asked about at `now`; the next ask is counted from it.
    fn due(&self, txid: &str, now: i64) -> bool {
        let mut asks = self.asks();
        let wait = match asks.get(txid) {
            Some((at, _)) if now < *at => return false,
            Some((_, wait)) => (wait * 2).min(Self::LONGEST),
            None => Self::FIRST,
        };
        asks.insert(txid.to_string(), (now + wait, wait));
        true
    }

    /// Forget every request but `stale`, the ones the pass still finds.
    fn keep(&self, stale: &[String]) {
        self.asks().retain(|txid, _| stale.contains(txid));
    }
}

/// [`reconcile`] with both chain probes injected and nothing asked before — the seam the cells drive
/// (the real probes hit four networks; the RULE is what is under test). A
/// bare [`crate::refusal_hold::Holding`] asks no tracker reading: a hold
/// that ended on a proof is opened again on the definitive absence unless
/// the store's transaction is `completed`
/// ([`crate::refusal_hold::hold_on_absence`]).
#[cfg(test)]
pub async fn reconcile_with<'a, P, PF, I, IF>(
    storage: &StorageSqlx,
    holding: impl Into<crate::refusal_hold::HoldingAt<'a>>,
    min_age_secs: i64,
    absence_minutes: i64,
    execute: bool,
    probe: P,
    input_spend: I,
) -> Result<ReconcileReport>
where
    P: Fn(String) -> PF,
    PF: Future<Output = PresenceReport>,
    I: Fn(String, u32) -> IF,
    IF: Future,
    IF::Output: Into<InputWord>,
{
    let asks = StaleAsks::default();
    let ages = (min_age_secs, absence_minutes);
    reconcile_asking(storage, holding, ages, execute, &asks, (probe, input_spend)).await
}

/// [`reconcile`] over the two probes it is handed; a stale request is asked
/// about when `asks` says.
async fn reconcile_asking<'a, P, PF, I, IF>(
    storage: &StorageSqlx,
    holding: impl Into<crate::refusal_hold::HoldingAt<'a>>,
    (min_age_secs, absence_minutes): (i64, i64),
    execute: bool,
    asks: &StaleAsks,
    (probe, input_spend): (P, I),
) -> Result<ReconcileReport>
where
    P: Fn(String) -> PF,
    PF: Future<Output = PresenceReport>,
    I: Fn(String, u32) -> IF,
    IF: Future,
    IF::Output: Into<InputWord>,
{
    let crate::refusal_hold::HoldingAt(holding, proof) = holding.into();
    let pool = storage.pool();
    if execute {
        crate::refusal_hold::beaten::open(storage, chrono::Utc::now().timestamp()).await?;
        crate::retire_guard::judge_by_the_setting(storage, holding.coins).await?;
    }
    let mut report = ReconcileReport {
        absence_minutes,
        executed: execute,
        balance_before: basket_beside_holds(pool).await?,
        ..ReconcileReport::default()
    };
    let rows = select_stale_unproven(pool, min_age_secs).await?;
    report.checked = rows.len();

    // (tx_id, txid, per-input answers) for every tx to abandon.
    let mut dead: Vec<DeadCandidate> = Vec::new();
    // Payments the judge found beaten at the depth, the competitor's proof
    // kept on their rows: their holds end once they are retired.
    let mut judged: Vec<(String, Beaten)> = Vec::new();
    let now = chrono::Utc::now().timestamp();
    // The headers are read when the first beaten payment is met, not before.
    let mut judge: Option<Judge<'_, dyn WalletServices + '_>> = None;
    for row in &rows {
        let tx_id: i64 = row.get("transaction_id");
        let txid: String = row.get("txid");
        let age_minutes: i64 = row.get("age_minutes");
        let inputs = tracked_inputs(pool, tx_id).await?;
        let mut answers: Vec<(TrackedInput, InputWord)> = Vec::with_capacity(inputs.len());
        for i in inputs {
            let a = input_spend(i.source_txid.clone(), i.vout).await;
            answers.push((i, a.into()));
        }
        let spends: Vec<InputWord> = answers.iter().map(|(_, a)| a.clone()).collect();
        // A row whose hold is open is never asked its presence: only a
        // competitor's confirmed spend of an input ends it here.
        let held = crate::refusal_hold::is_held(pool, &txid).await?;
        // The conflict question is decided from the inputs alone; the
        // presence probe is only asked when no input says "dead".
        let decided = has_conflict(&txid, &spends) || has_shallow_conflict(&txid, &spends);
        let presence = if held || decided {
            PresenceReport::from_verification(BroadcastVerification::Inconclusive)
        } else {
            probe(txid.clone()).await
        };
        let mut verdict = verdict_for(&txid, &spends, &presence, age_minutes, absence_minutes);
        if verdict == Verdict::ConflictBelowDepth {
            // Ahead of anything this pass frees: what is built on this
            // payment may be among the rows it retires.
            if let (None, Some((services, tick))) = (&judge, proof) {
                let at = u64::try_from(now).unwrap_or(0);
                judge = Some(Judge::begin(storage, services, tick, at).await?);
            }
            let found =
                judge_the_beaten(storage, judge.as_mut(), &txid, &answers, (execute, now)).await?;
            if let Some(competitor) = found {
                // What the competitor's bytes spend is gone, whatever a
                // chain index said of it: one can lag behind the block.
                for (input, answer) in &mut answers {
                    if competitor.takes.contains(&input.outpoint()) {
                        let (txid, confirmed) = (competitor.txid.clone(), true);
                        *answer = InputWord::Chain(InputSpend::SpentBy { txid, confirmed });
                    }
                }
                verdict = Verdict::DeadConflict;
                judged.push((txid.clone(), competitor.judged));
            }
        }
        if held && verdict != Verdict::DeadConflict {
            report.held_open.push(txid.clone());
            continue;
        }
        // The host abandons only a transaction no broadcaster took.
        if verdict == Verdict::DeadAbsent
            && crate::retire_guard::broadcaster_took(pool, &txid).await?
        {
            report.absent_announced.push(txid.clone());
            continue;
        }
        // Nothing is said of it while a post of it is in flight.
        if verdict == Verdict::DeadAbsent
            && crate::retire_guard::post_in_flight(storage, &txid).await?
        {
            report.inconclusive.push(txid);
            continue;
        }
        let contends = verdict == Verdict::Contended;
        // A contended payment a broadcaster took is kept with no hold, as one
        // found absent is above.
        if contends && crate::retire_guard::broadcaster_took(pool, &txid).await? {
            report.contended.push(txid);
            continue;
        }
        if contends || verdict == Verdict::DeadAbsent {
            use crate::refusal_hold::{hold_contended, hold_on_absence};
            let at = if contends {
                hold_contended(storage, &txid, holding, execute, now, proof).await
            } else {
                hold_on_absence(storage, &txid, holding, execute, now, proof).await
            };
            match at? {
                crate::refusal_hold::AtAbsence::Kept => {
                    report.contended.push(txid.clone());
                    continue;
                }
                crate::refusal_hold::AtAbsence::Held => {
                    report.held.push(txid.clone());
                    continue;
                }
                crate::refusal_hold::AtAbsence::Open => {
                    report.held_open.push(txid.clone());
                    continue;
                }
                crate::refusal_hold::AtAbsence::Retire => {}
            }
        }
        // It went to a broadcaster inside the bytes of what is built on it, so
        // it stands for as long as that may be mined. A competitor's proof
        // (`DeadConflict`) says that neither can be.
        if verdict == Verdict::DeadAbsent {
            if let Some((above, _)) = crate::retire_guard::kept_above(storage, &txid).await? {
                if execute {
                    crate::retire_guard::hold_the_keeper(storage, &above, now).await?;
                }
                report.kept_below.push((txid, above));
                continue;
            }
        }
        match verdict {
            Verdict::Kept => report.kept.push(txid.clone()),
            Verdict::Inconclusive => report.inconclusive.push(txid.clone()),
            Verdict::Contended => report.contended.push(txid.clone()),
            Verdict::AbsentOnClock => report.absent_on_clock.push((txid.clone(), age_minutes)),
            Verdict::DeadAbsent => report.abandoned.push(txid.clone()),
            Verdict::AbsentPastThreshold => report
                .absent_past_threshold
                .push((txid.clone(), age_minutes)),
            Verdict::DeadConflict => report.conflicted.push(txid.clone()),
            Verdict::ConflictBelowDepth => report.conflict_below_depth.push(txid.clone()),
        }
        if verdict.is_dead() {
            dead.push((tx_id, txid, answers));
        }
    }

    // Proof requests an earlier verdict left polled: (req id, txid, status).
    let stale = select_stale_reqs(pool, min_age_secs).await?;
    report.stale_reqs_checked = stale.len();
    let still: Vec<String> = stale.iter().map(|row| row.get("txid")).collect();
    asks.keep(&still);
    let mut retire_reqs: Vec<(i64, String, String)> = Vec::new();
    for row in &stale {
        let req_id: i64 = row.get("proven_tx_req_id");
        let txid: String = row.get("txid");
        let req_status: String = row.get("req_status");
        let age_minutes: i64 = row.get("age_minutes");
        // One a broadcaster took or keeps may still be mined: its proof is asked,
        // and the request may be all that says so. A post in flight is waited
        // for. No answer about its presence changes that, so none is asked for.
        if stale_req_kept(storage, &txid).await? || !asks.due(&txid, now) {
            report.stale_reqs_kept.push(txid);
            continue;
        }
        let presence = probe(txid.clone()).await;
        match presence_verdict(&presence, age_minutes, absence_minutes) {
            Verdict::DeadAbsent | Verdict::AbsentPastThreshold => {
                report.stale_reqs_retired.push(txid.clone());
                retire_reqs.push((req_id, req_status, txid));
            }
            Verdict::Kept if matches!(presence.chain_index, ChainIndexAnswer::Present(_)) => {
                report.stale_reqs_known.push(txid);
            }
            _ => report.stale_reqs_kept.push(txid),
        }
    }

    if !execute {
        // The rows the pass would move, read as they stand.
        for (tx_id, our_txid, answers) in &dead {
            for (input, answer) in answers {
                match release_of(our_txid, answer) {
                    Release::Restore if standing_spend(pool, *tx_id, input).await? => {}
                    Release::Restore
                        if failed_spend(
                            storage,
                            &mut *pool.acquire().await?,
                            input,
                            &mut Vec::new(),
                        )
                        .await? => {}
                    Release::Restore if !input.spendable => {
                        tally(&mut report.turned_on, &input.basket, input.satoshis)
                    }
                    Release::Relinquish if input.spendable => {
                        tally(&mut report.turned_off, &input.basket, input.satoshis)
                    }
                    _ => {}
                }
            }
            for (_, sats, basket) in phantom_rows(pool, *tx_id).await? {
                tally(&mut report.turned_off, &basket, sats);
            }
        }
        return Ok(report);
    }
    if dead.is_empty() && retire_reqs.is_empty() {
        // A hold this pass opened may keep coins the sum counted before it.
        report.balance_after = Some(basket_beside_holds(pool).await?);
        return Ok(report);
    }

    // Asked again right before the write: the pass has asked the network of
    // every other payment since.
    for txid in std::mem::take(&mut report.abandoned) {
        if crate::retire_guard::broadcaster_took(pool, &txid).await? {
            report.absent_announced.push(txid);
        } else if crate::retire_guard::root_stands(storage, &txid)
            .await?
            .is_some()
            || crate::retire_guard::root_kept(storage, &txid, !holding.holds())
                .await?
                .is_some()
        {
            report.inconclusive.push(txid);
        } else if let Some((above, _)) = crate::retire_guard::kept_above(storage, &txid).await? {
            crate::retire_guard::hold_the_keeper(storage, &above, now).await?;
            report.kept_below.push((txid, above));
        } else {
            report.abandoned.push(txid);
        }
    }
    dead.retain(|(_, txid, _)| report.abandoned.contains(txid) || report.conflicted.contains(txid));

    if !dead.is_empty() {
        let mut keepers: Vec<String> = Vec::new();
        let mut tx = storage.write_tx().await?;
        for (tx_id, our_txid, answers) in &dead {
            for (input, answer) in answers {
                match release_of(our_txid, answer) {
                    // Asked in the write that would free it: a coin another
                    // payment of this store spends stays locked, whatever a
                    // chain index lists.
                    Release::Restore if standing_spend(&mut *tx, *tx_id, input).await? => {
                        report.kept_locked_count += 1;
                    }
                    Release::Restore
                        if failed_spend(storage, &mut tx, input, &mut keepers).await? =>
                    {
                        report.kept_locked_count += 1;
                    }
                    Release::Restore => {
                        // Turned on only if it was off: the guarded UPDATE says.
                        let on = sqlx::query(
                            "UPDATE outputs SET spendable = 1, spent_by = NULL, \
                             updated_at = CURRENT_TIMESTAMP \
                             WHERE output_id = ? AND spent_by = ? AND spendable = 0",
                        )
                        .bind(input.output_id)
                        .bind(tx_id)
                        .execute(&mut *tx)
                        .await?
                        .rows_affected()
                            == 1;
                        if on {
                            tally(&mut report.turned_on, &input.basket, input.satoshis);
                        } else {
                            sqlx::query(
                                "UPDATE outputs SET spendable = 1, spent_by = NULL, \
                                 updated_at = CURRENT_TIMESTAMP WHERE output_id = ? AND spent_by = ?",
                            )
                            .bind(input.output_id)
                            .bind(tx_id)
                            .execute(&mut *tx)
                            .await?;
                        }
                        report.restored_count += 1;
                        report.restored_sats += input.satoshis.max(0) as u64;
                    }
                    Release::Relinquish => {
                        // Turned off only if it was on (a locked input
                        // normally reads `spendable = 0` already).
                        let off = sqlx::query(
                            "UPDATE outputs SET spendable = 0, spent_by = NULL, \
                             updated_at = CURRENT_TIMESTAMP \
                             WHERE output_id = ? AND spent_by = ? AND spendable = 1",
                        )
                        .bind(input.output_id)
                        .bind(tx_id)
                        .execute(&mut *tx)
                        .await?
                        .rows_affected()
                            == 1;
                        if off {
                            tally(&mut report.turned_off, &input.basket, input.satoshis);
                        } else {
                            sqlx::query(
                                "UPDATE outputs SET spendable = 0, spent_by = NULL, \
                                 updated_at = CURRENT_TIMESTAMP WHERE output_id = ? AND spent_by = ?",
                            )
                            .bind(input.output_id)
                            .bind(tx_id)
                            .execute(&mut *tx)
                            .await?;
                        }
                        report.relinquished_count += 1;
                        report.relinquished_sats += input.satoshis.max(0) as u64;
                    }
                    Release::KeepLocked => {
                        // Unknown, or a spend the chain would not vouch for as
                        // confirmed: stays LOCKED by the failed tx.
                        report.kept_locked_count += 1;
                    }
                }
            }
        }
        tx.commit().await.context("commit per-input release")?;
        for keeper in &keepers {
            crate::retire_guard::hold_the_keeper(storage, keeper, now).await?;
        }
        let ids: Vec<i64> = dead.iter().map(|(id, _, _)| *id).collect();
        let phantoms = remove_phantom_outputs(storage, &ids, &mut report.turned_off).await?;
        let targets: Vec<(i64, String)> = dead
            .iter()
            .map(|(id, txid, _)| (*id, txid.clone()))
            .collect();
        let (failed, reqs) = mark_failed(storage, &targets).await?;
        let abandoned: Vec<&str> = report.abandoned.iter().map(String::as_str).collect();
        crate::store::refusal_hold::mark_judged(storage, &abandoned).await?;
        report.failed = failed;
        report.reqs_retired += reqs;
        report.phantom_count = phantoms.0;
        report.phantom_sats = phantoms.1;
        // Each on the proof it was judged by: where that is gone by now the
        // hold stands, and keeps the coins whatever their columns read.
        for (txid, row) in &judged {
            crate::refusal_hold::end_under_root(storage, txid, (txid, row), now).await?;
        }
    }
    // Asked again right before the write, as the payments are above.
    let mut over = Vec::new();
    for (req_id, req_status, txid) in retire_reqs {
        if stale_req_kept(storage, &txid).await? {
            report.stale_reqs_retired.retain(|one| *one != txid);
            report.stale_reqs_kept.push(txid);
        } else {
            over.push((req_id, req_status));
        }
    }
    report.reqs_retired += retire_stale_reqs(storage, &over).await?;
    crate::retire_guard::door::on_offer::after_a_road(storage).await;
    report.applied = true;
    report.balance_after = Some(basket_beside_holds(pool).await?);
    Ok(report)
}

/// The lines `cleanup-abandoned` prints for the refused payments it holds
/// and the holds it found open; none when there are neither.
pub(crate) fn held_lines(report: &ReconcileReport) -> Vec<String> {
    if report.held.is_empty() && report.held_open.is_empty() {
        return Vec::new();
    }
    // A dry run says what --execute would do; --execute says what it did.
    let (head, row) = if report.executed {
        ("Held", "hold")
    } else {
        ("Would hold", "would hold")
    };
    let mut lines = vec![format!(
        "  {head}, a refused payment's inputs locked until its proof, a competitor's checked proof or bsv-wallet release-held: {}    Hold already open (not probed): {}",
        report.held.len(),
        report.held_open.len()
    )];
    for txid in &report.held {
        lines.push(format!(
            "    {row} (absent everywhere, and no broadcaster ever took it): {txid}"
        ));
    }
    for txid in &report.held_open {
        lines.push(format!("    keep (its hold is open): {txid}"));
    }
    if !report.held_open.is_empty() {
        lines.push(OPEN_HOLD_NOTE.to_string());
    }
    lines
}

/// Said of each payment a broadcaster contends.
pub(crate) const CONTENDED_NOTE: &str = "keep (a broadcaster holds it beside another transaction \
     that spends the same coin, and one of the two will be mined: do not pay again)";

/// Said once a run beside an open hold, under either value of
/// `REFUSED_PAYMENT_COINS`.
pub(crate) const OPEN_HOLD_NOTE: &str = "  An open hold is never retired here, under either value \
     of REFUSED_PAYMENT_COINS: `release` governs new absences alone; an open hold ends by its \
     proof, a competitor's checked proof or bsv-wallet release-held (bsv-wallet actions --held \
     lists them).";

/// What abandoning does to one tracked input, from its chain answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Release {
    /// Verified unspent: back to spendable, unlocked.
    Restore,
    /// Chain-spent by a DIFFERENT, CONFIRMED tx: unspendable, unlocked.
    Relinquish,
    /// Anything else: stays locked by the failed tx.
    KeepLocked,
}

fn release_of(our_txid: &str, answer: &InputWord) -> Release {
    match answer {
        InputWord::Chain(InputSpend::Unspent) => Release::Restore,
        InputWord::Chain(InputSpend::SpentBy {
            txid,
            confirmed: true,
        }) if !txid.eq_ignore_ascii_case(our_txid) => Release::Relinquish,
        _ => Release::KeepLocked,
    }
}

/// Whether another standing payment of this store spends `input`
/// ([`crate::store::competitors::standing_spend`]).
async fn standing_spend<'e, E>(executor: E, tx_id: i64, input: &TrackedInput) -> Result<bool>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    crate::store::competitors::standing_spend(executor, tx_id, &input.source_txid, input.vout).await
}

/// An abandoned tx's own outputs that still read spendable (its phantoms):
/// `(output_id, satoshis, basket)`.
async fn phantom_rows<'e, E>(executor: E, tx_id: i64) -> Result<Vec<(i64, i64, String)>>
where
    E: sqlx::Executor<'e, Database = sqlx::Sqlite>,
{
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT o.output_id, o.satoshis, {BASKET_NAME_SQL} AS basket FROM outputs o \
         WHERE o.transaction_id = ? AND o.spendable = 1"
    )))
    .bind(tx_id)
    .fetch_all(executor)
    .await?)
}

/// SQL for a row's age in whole minutes, tolerant of both timestamp forms
/// the wallet writes (see [`select_stale_unproven`]).
const AGE_MINUTES_SQL: &str =
    "CAST((julianday('now') - julianday(datetime(created_at))) * 1440 AS INTEGER)";

/// `unproven` transactions of ours at least `min_age_secs` old, with their
/// age. A received payment is never abandoned here: it spends no coin of
/// ours, one no broadcaster has taken is held and still being sent, and the
/// wallet library ends it itself, days later or on a competitor's proof.
///
/// `created_at` is written by the toolbox as ISO-8601 (`…T…+00:00`) but by
/// this module's own UPDATEs as `CURRENT_TIMESTAMP` (space-separated), and a
/// bare string comparison against `datetime('now')` never matches the ISO form
/// (`'T' > ' '`), which silently disabled this sweep for every toolbox-written
/// row. `datetime(created_at)` normalizes BOTH forms (and applies the +00:00
/// offset) before comparing.
///
/// `min_age_secs == 0` -> `'-0 seconds'` == now, i.e. no effective age guard
/// (the CLI command's historical behavior); the guard exists so a freshly-
/// broadcast tx that hasn't propagated to WoC yet is never mis-classified.
async fn select_stale_unproven(
    pool: &sqlx::SqlitePool,
    min_age_secs: i64,
) -> Result<Vec<sqlx::sqlite::SqliteRow>> {
    let age_modifier = format!("-{} seconds", min_age_secs.max(0));
    // 'sending' rows too (2026-08-27, the p3 float-recovery find): a broadcast
    // that never resolved sits at status='sending' FOREVER — same phantom
    // outputs, same frozen coin selection, invisible to the 'unproven' filter
    // (12,101 sats of a fleet wallet were stranded behind exactly one). A
    // genuinely in-flight tx must never be failed, so 'sending' rows carry
    // their OWN floor — at least 10 minutes old — regardless of the caller's
    // min_age (the CLI passes 0). WoC-404 remains the only abandonment
    // verdict either way.
    Ok(sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT transaction_id, txid, {AGE_MINUTES_SQL} AS age_minutes FROM transactions \
         WHERE is_outgoing <> 0 \
           AND ((status='unproven' AND datetime(created_at) <= datetime('now', ?)) \
            OR (status='sending' AND datetime(created_at) <= datetime('now', ?) \
                AND datetime(created_at) <= datetime('now', '-600 seconds')))"
    )))
    .bind(&age_modifier)
    .bind(&age_modifier)
    .fetch_all(pool)
    .await?)
}

/// Proof requests still in a polled status for transactions this wallet
/// already `failed`, at least `min_age_secs` old (the transaction's age):
/// `(proven_tx_req_id, txid, req_status, age_minutes)`.
///
/// The soak wallet's shape (2026-09-04): three transactions this sweep failed
/// on 2026-06-29 kept their reqs at `unmined`, because `mark_failed` never
/// touched `proven_tx_reqs`, and the monitor asked Arcade, WhatsOnChain and
/// Bitails about all three every minute for 67 days. The sweep itself never
/// saw them again: its candidates are `unproven`/`sending` rows.
async fn select_stale_reqs(
    pool: &sqlx::SqlitePool,
    min_age_secs: i64,
) -> Result<Vec<sqlx::sqlite::SqliteRow>> {
    let age_modifier = format!("-{} seconds", min_age_secs.max(0));
    let age = AGE_MINUTES_SQL.replace("created_at", "t.created_at");
    let standing = crate::store::competitors::standing_row("r");
    Ok(sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT r.proven_tx_req_id, r.txid, r.status AS req_status, {age} AS age_minutes \
         FROM proven_tx_reqs r JOIN transactions t ON t.txid = r.txid \
         WHERE t.status = 'failed' AND r.status IN ({POLLED_REQ_STATUSES}) \
           AND NOT {standing} \
           AND datetime(t.created_at) <= datetime('now', ?) \
         ORDER BY r.proven_tx_req_id ASC"
    )))
    .bind(&age_modifier)
    .fetch_all(pool)
    .await?)
}

/// Say what `poison` retired of what is built on its origin, or would; how
/// many it retired.
fn print_descendants(poison: &bsv_wallet_toolbox::PoisonReport, execute: bool) -> usize {
    let descendants: Vec<_> = poison.chain.iter().filter(|t| t.depth > 0).collect();
    if descendants.is_empty() {
        return 0;
    }
    println!(
        "    {} unproven descendant(s) of {} {}:",
        descendants.len(),
        poison.origin,
        if execute {
            "retired"
        } else {
            "would be retired"
        }
    );
    for tx in &descendants {
        println!(
            "        depth {} {} ({}{})",
            tx.depth,
            tx.txid,
            tx.status,
            if tx.is_outgoing { "" } else { ", received" }
        );
    }
    if !poison.executed {
        return 0;
    }
    for p in &poison.internalized {
        println!(
            "        internalized payment {}:{} ({} sats) traces to a phantom source: unspendable",
            p.txid, p.vout, p.satoshis
        );
    }
    poison.retirable_txids().len()
}

pub async fn run(ctx: &WalletContext, execute: bool) -> Result<()> {
    let preview =
        crate::refusal_hold::preview_when(execute, ctx.wallet.storage(), &ctx.config).await;
    for line in preview
        .iter()
        .flat_map(crate::refusal_hold::HoldPreview::lines)
    {
        println!("{line}");
    }
    // Operator-initiated: no age guard (inspect every unproven tx).
    let mut report = reconcile(
        ctx.wallet.storage(),
        ctx.wallet.services(),
        ctx.chain,
        &ctx.config,
        crate::refusal_hold::Road::CleanupAbandoned,
        (0, execute),
        &StaleAsks::default(),
    )
    .await?;

    if report.checked == 0 && report.stale_reqs_checked == 0 {
        println!("No unproven (or stale sending) transactions found, and no stale proof requests.");
        return Ok(());
    }
    println!(
        "Found {} unproven/stale-sending transaction(s); probed every broadcast source (absence threshold {} min).",
        report.checked, report.absence_minutes
    );
    println!(
        "  Definitively absent: {}    Absent, a broadcaster took it (kept): {}    Absent past the threshold (kept): {}    Dead by conflict: {}    Held by a source: {}    On the clock: {}    Undecidable (kept): {}",
        report.abandoned.len(),
        report.absent_announced.len(),
        report.absent_past_threshold.len(),
        report.conflicted.len(),
        report.kept.len(),
        report.absent_on_clock.len(),
        report.inconclusive.len()
    );
    for txid in &report.kept {
        println!("    keep: {}", txid);
    }
    for (txid, age) in &report.absent_on_clock {
        println!(
            "    keep (absent from the chain index for {} min while the broadcaster holds it; threshold {} min): {}",
            age, report.absence_minutes, txid
        );
    }
    for txid in &report.inconclusive {
        println!(
            "    keep (inconclusive — an unknown never releases money): {}",
            txid
        );
    }
    for txid in &report.abandoned {
        println!(
            "    fail (absent everywhere, and no broadcaster ever took it): {}",
            txid
        );
    }
    for txid in &report.absent_announced {
        println!(
            "    keep (absent everywhere, but a broadcaster took it: re-asked until a proof, a node verdict or a competitor's checked proof): {}",
            txid
        );
    }
    for (txid, above) in &report.kept_below {
        println!(
            "    keep (absent everywhere, but {above} is built on it and may still be mined): {txid}"
        );
    }
    for txid in &report.contended {
        println!("    {CONTENDED_NOTE}: {txid}");
    }
    for (txid, age) in &report.absent_past_threshold {
        println!(
            "    keep (absent from the chain index for {} min, past the {}-min threshold, while the broadcaster holds it: a broadcaster took it): {}",
            age, report.absence_minutes, txid
        );
    }
    for txid in &report.conflicted {
        println!(
            "    fail (an input is chain-spent by another confirmed tx — dead however held): {}",
            txid
        );
    }
    for txid in &report.conflict_below_depth {
        println!(
            "    keep (an input of it is spent by another mined tx that is not at SPEND_DEPTH yet: its coins, and those of what is built on it, are held until it is): {}",
            txid
        );
    }
    for line in held_lines(&report) {
        println!("{line}");
    }

    if report.stale_reqs_checked > 0 {
        println!(
            "Proof requests still polled for {} failed transaction(s): retire {}, chain index knows {}, kept {}.",
            report.stale_reqs_checked,
            report.stale_reqs_retired.len(),
            report.stale_reqs_known.len(),
            report.stale_reqs_kept.len()
        );
        for txid in &report.stale_reqs_retired {
            println!("    retire proof request (absent everywhere): {}", txid);
        }
        for txid in &report.stale_reqs_known {
            println!(
                "    keep proof request (the chain index KNOWS this failed transaction; left to the proof pass and the unfail path): {}",
                txid
            );
        }
        for txid in &report.stale_reqs_kept {
            println!(
                "    keep proof request (a broadcaster may still have the transaction, or nothing decided it): {}",
                txid
            );
        }
    }

    if !report.has_work() {
        println!("Nothing to clean up.");
        return Ok(());
    }

    // Everything this wallet built on an abandoned transaction is a phantom
    // too (the poisoned chain, 2026-09-02): the toolbox walks the unproven
    // descendants under THE RELEASE RULE. On a dry run it only lists them.
    // A set holding a transaction a broadcaster took is kept whole.
    let mut descendants_retired = 0usize;
    let tick = crate::tracker_host::TickOptions::from_config(&ctx.config);
    for txid in report.dead_txids() {
        let act = crate::broadcast_reconcile::RetireAct {
            execute,
            absence_minutes: report.absence_minutes,
            tick: &tick,
        };
        let guarded = crate::broadcast_reconcile::retire_never_announced(
            ctx.wallet.storage(),
            ctx.wallet.services(),
            &txid,
            &act,
        )
        .await?;
        for part in guarded.parts() {
            match part {
                crate::broadcast_reconcile::Guarded::Ran(poison) => {
                    descendants_retired += print_descendants(&poison, execute);
                }
                crate::broadcast_reconcile::Guarded::Kept { taken, why, .. } => println!(
                    "    the unproven descendants of {txid} are kept for {taken}: {}",
                    why.why()
                ),
                crate::broadcast_reconcile::Guarded::Unanswered(why) => println!(
                    "    the unproven descendants of {} are kept, asked again next time: {}",
                    txid, why
                ),
                crate::broadcast_reconcile::Guarded::Parted { .. } => {}
            }
        }
    }

    if !execute {
        println!();
        println!("{}", balance_line(report.balance_before, None));
        for line in tally_lines("Would turn off", &report.turned_off) {
            println!("{}", line);
        }
        for line in tally_lines("Would turn on", &report.turned_on) {
            println!("{}", line);
        }
        println!();
        println!("Dry run. Re-run with --execute to apply.");
        return Ok(());
    }
    // The descendants' retirement wrote too: read the balance after it.
    report.balance_after = Some(basket_beside_holds(ctx.wallet.storage().pool()).await?);

    println!();
    println!("Applied:");
    if descendants_retired > 0 {
        println!("  Descendant transactions retired: {}", descendants_retired);
    }
    println!("  Transactions marked failed: {}", report.failed);
    println!(
        "  Proof requests retired (invalid): {} ({} of them for transactions failed earlier)",
        report.reqs_retired,
        report.stale_reqs_retired.len()
    );
    println!(
        "  Inputs restored to spendable (verified unspent): {} ({} sats)",
        report.restored_count, report.restored_sats
    );
    println!(
        "  Inputs relinquished (chain-spent by another tx): {} ({} sats)    Inputs kept locked (unknown, or spent by a standing payment): {}",
        report.relinquished_count, report.relinquished_sats, report.kept_locked_count
    );
    println!(
        "  Phantom outputs unspendable: {} ({} sats)",
        report.phantom_count, report.phantom_sats
    );
    println!();
    println!(
        "{}",
        balance_line(report.balance_before, report.balance_after)
    );
    for line in tally_lines("Turned off", &report.turned_off) {
        println!("{}", line);
    }
    for line in tally_lines("Turned on", &report.turned_on) {
        println!("{}", line);
    }
    println!("Restart the daemon to refresh its in-memory view.");

    Ok(())
}

async fn remove_phantom_outputs(
    storage: &StorageSqlx,
    ids: &[i64],
    turned_off: &mut Vec<BasketTally>,
) -> Result<(u64, u64)> {
    let mut count = 0u64;
    let mut sats = 0u64;
    let mut tx = storage.write_tx().await?;
    for id in ids {
        for (output_id, satoshis, basket) in phantom_rows(&mut *tx, *id).await? {
            let off = sqlx::query(
                "UPDATE outputs SET spendable = 0, updated_at = CURRENT_TIMESTAMP \
                 WHERE output_id = ? AND spendable = 1",
            )
            .bind(output_id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                == 1;
            if off {
                count += 1;
                sats += satoshis.max(0) as u64;
                tally(turned_off, &basket, satoshis);
            }
        }
        sqlx::query(
            "UPDATE outputs SET spendable = 0, updated_at = CURRENT_TIMESTAMP \
             WHERE transaction_id = ?",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok((count, sats))
}

/// Whether an earlier `failed` payment that spends the coin of `input` by its
/// bytes, or one built on that, may still be mined
/// ([`crate::store::back_on::failed_but_not_over`]): the coin stays locked, and
/// what keeps it joins `keepers`.
async fn failed_spend(
    storage: &StorageSqlx,
    db: &mut sqlx::SqliteConnection,
    input: &TrackedInput,
    keepers: &mut Vec<String>,
) -> Result<bool> {
    let coin = crate::store::back_on::Coin {
        output_id: input.output_id,
        satoshis: input.satoshis,
        basket: input.basket.clone(),
        source_txid: input.source_txid.clone(),
        vout: input.vout,
    };
    let keeper = crate::store::back_on::failed_but_not_over(storage, db, &coin).await?;
    let kept = keeper.is_some();
    keepers.extend(keeper);
    Ok(kept)
}

/// Fail the transactions and retire their proof requests: `(transactions
/// failed, reqs retired)`. The req goes to `invalid` (the toolbox's status
/// for a phantom) so the monitor's proof pass stops asking every provider
/// about it every minute, unless another user's row of the same transaction
/// still stands on it (a payment one user sent and the other received, held);
/// the unfail canary still re-verifies `invalid`
/// reqs of failed transactions against the chain with backoff, so a wrong
/// verdict here is recoverable.
async fn mark_failed(storage: &StorageSqlx, targets: &[(i64, String)]) -> Result<(u64, u64)> {
    let mut tx = storage.write_tx().await?;
    let mut failed = 0u64;
    let mut reqs = 0u64;
    let standing = crate::store::competitors::standing_row("proven_tx_reqs");
    for (id, txid) in targets {
        let res = sqlx::query(
            "UPDATE transactions SET status = 'failed', \
             updated_at = CURRENT_TIMESTAMP WHERE transaction_id = ? \
             AND is_outgoing <> 0 AND status IN ('unproven', 'sending')",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        failed += res.rows_affected();
        let res = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE proven_tx_reqs SET status = 'invalid', attempts = attempts + 1, \
             updated_at = CURRENT_TIMESTAMP WHERE txid = ? AND status IN ({POLLED_REQ_STATUSES}) \
             AND NOT {standing}"
        )))
        .bind(txid)
        .execute(&mut *tx)
        .await?;
        reqs += res.rows_affected();
    }
    tx.commit().await?;
    Ok((failed, reqs))
}

/// Whether the request of the failed payment `txid` stands: a broadcaster took or
/// keeps the payment by some record of ours, its request's own word among them, or
/// a post of it is in flight.
async fn stale_req_kept(storage: &StorageSqlx, txid: &str) -> Result<bool> {
    let kept = crate::refusal_hold::release::kept_on_record(storage, txid).await?;
    Ok(kept.is_some()
        || crate::retire_guard::broadcaster_took(storage.pool(), txid).await?
        || crate::retire_guard::post_in_flight(storage, txid).await?)
}

/// Retire stale proof requests: each `(proven_tx_req_id, status seen)` goes
/// to `invalid` only if it is still at the status the pass saw (a proof
/// that landed meanwhile wins).
async fn retire_stale_reqs(storage: &StorageSqlx, reqs: &[(i64, String)]) -> Result<u64> {
    let mut count = 0u64;
    let mut tx = storage.write_tx().await?;
    for (id, status) in reqs {
        let res = sqlx::query(
            "UPDATE proven_tx_reqs SET status = 'invalid', attempts = attempts + 1, \
             updated_at = CURRENT_TIMESTAMP WHERE proven_tx_req_id = ? AND status = ?",
        )
        .bind(id)
        .bind(status)
        .execute(&mut *tx)
        .await?;
        count += res.rows_affected();
    }
    tx.commit().await?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broadcast_verify::NetworkEvidence;
    use bsv_wallet_toolbox::WriteOne;
    use bsv_wallet_toolbox::{BROADCAST_PROVIDER_CHAIN, PROVIDER_ARCADE_V2};
    use sqlx::Row;

    /// `cleanup-abandoned` under `release`, the value before the hold: a
    /// definitive absence abandons and returns the inputs on their rules.
    const RELEASE: crate::refusal_hold::Holding = crate::refusal_hold::Holding::new(
        crate::config::RefusedPaymentCoins::Release,
        crate::refusal_hold::Road::CleanupAbandoned,
    );

    /// A store over hand-made tables (no migration): the reader and the one
    /// writer of `StorageSqlx`, as the daemon's pass runs on them.
    async fn store_with(rows: &[(&str, &str, &str)]) -> StorageSqlx {
        let store = crate::test_support::file_store().await;
        sqlx::query(
            "CREATE TABLE transactions (
                transaction_id INTEGER PRIMARY KEY AUTOINCREMENT,
                txid TEXT, status TEXT NOT NULL, created_at TEXT NOT NULL,
                updated_at TEXT, is_outgoing INTEGER NOT NULL DEFAULT 1, raw_tx BLOB,
                user_id INTEGER NOT NULL DEFAULT 1)",
        )
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE outputs (
                output_id INTEGER PRIMARY KEY AUTOINCREMENT,
                transaction_id INTEGER NOT NULL, spendable INTEGER NOT NULL DEFAULT 0,
                spent_by INTEGER, satoshis INTEGER NOT NULL DEFAULT 0, vout INTEGER NOT NULL DEFAULT 0,
                txid TEXT, basket_id INTEGER, updated_at TEXT,
                user_id INTEGER NOT NULL DEFAULT 1);
             CREATE TABLE proven_txs (txid TEXT, raw_tx BLOB, height INTEGER,
                merkle_root TEXT, merkle_path BLOB)",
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
        sqlx::query(
            "CREATE TABLE proven_tx_reqs (
                proven_tx_req_id INTEGER PRIMARY KEY AUTOINCREMENT,
                status TEXT NOT NULL DEFAULT 'unknown', attempts INTEGER NOT NULL DEFAULT 0,
                txid TEXT NOT NULL UNIQUE, proven_tx_id INTEGER, updated_at TEXT,
                history TEXT NOT NULL DEFAULT '{}', raw_tx BLOB);
             CREATE TABLE tx_inputs (txid TEXT, source_txid TEXT, source_vout INTEGER,
                vin INTEGER);
             CREATE TABLE proof_root_checks (txid TEXT PRIMARY KEY, height INTEGER,
                merkle_root TEXT, checked_at TEXT);
             CREATE TABLE action_relations (transaction_id INTEGER, other_txid TEXT, kind TEXT,
                holds INTEGER, caller_word TEXT);
             CREATE TABLE users (user_id INTEGER PRIMARY KEY, identity_key TEXT);
             CREATE TABLE monitor_events (event TEXT, details TEXT)",
        )
        .write_on(&store)
        .await
        .unwrap();
        for (txid, status, created_at) in rows {
            sqlx::query("INSERT INTO transactions (txid, status, created_at) VALUES (?,?,?)")
                .bind(txid)
                .bind(status)
                .bind(created_at)
                .write_on(&store)
                .await
                .unwrap();
        }
        store
    }

    async fn insert_req(store: &StorageSqlx, txid: &str, status: &str, attempts: i64) {
        sqlx::query(
            "INSERT INTO proven_tx_reqs (txid, status, attempts, updated_at) VALUES (?,?,?,'2026-06-29T15:43:34.936649+00:00')",
        )
        .bind(txid)
        .bind(status)
        .bind(attempts)
        .write_on(store)
        .await
        .unwrap();
    }

    async fn req_state(pool: &sqlx::SqlitePool, txid: &str) -> (String, i64) {
        sqlx::query_as("SELECT status, attempts FROM proven_tx_reqs WHERE txid = ?")
            .bind(txid)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn tx_state(pool: &sqlx::SqlitePool, id: i64) -> (String, Option<String>) {
        sqlx::query_as("SELECT status, updated_at FROM transactions WHERE transaction_id = ?")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    fn presence(verification: BroadcastVerification) -> PresenceReport {
        PresenceReport::from_verification(verification)
    }

    /// The chain index holds it (mined): the answer for everyone.
    fn chain_mined() -> PresenceReport {
        PresenceReport {
            verification: BroadcastVerification::Confirmed,
            evidence: Some(NetworkEvidence::Mined),
            evidence_provider: BROADCAST_PROVIDER_CHAIN,
            chain_index: ChainIndexAnswer::Present(NetworkEvidence::Mined),
            chain_index_by: None,
            broadcaster_fatal: false,
            broadcaster_absent: false,
            network_absent: false,
        }
    }

    /// The broadcaster says SEEN_MULTIPLE_NODES (or holds it), the chain
    /// index says 404, no peer node vouches: `network_absent`.
    fn seen_by_arcade_absent_from_chain() -> PresenceReport {
        PresenceReport {
            verification: BroadcastVerification::Confirmed,
            evidence: Some(NetworkEvidence::Seen),
            evidence_provider: PROVIDER_ARCADE_V2,
            chain_index: ChainIndexAnswer::Absent,
            chain_index_by: None,
            broadcaster_fatal: false,
            broadcaster_absent: false,
            network_absent: true,
        }
    }

    /// Broadcaster JSON-404 AND chain index 404: definitive absence.
    fn absent_everywhere() -> PresenceReport {
        PresenceReport {
            verification: BroadcastVerification::Rejected,
            evidence: None,
            evidence_provider: bsv_wallet_toolbox::BROADCAST_PROVIDER_NETWORK,
            chain_index: ChainIndexAnswer::Absent,
            chain_index_by: None,
            broadcaster_fatal: false,
            broadcaster_absent: true,
            network_absent: true,
        }
    }

    /// The regression: toolbox-written rows use ISO-8601 `…T…+00:00`, which a
    /// bare string compare against `datetime('now')` NEVER matches ('T' > ' ')
    /// (the sweep silently found nothing, forever). Both formats must match,
    /// and the age comes out of both.
    #[tokio::test]
    async fn selects_iso8601_and_space_format_rows() {
        let store = store_with(&[
            (
                "aa".repeat(32).leak(),
                "unproven",
                "2020-01-01T00:00:00.123456+00:00",
            ),
            ("bb".repeat(32).leak(), "unproven", "2020-01-02 00:00:00"),
            (
                "cc".repeat(32).leak(),
                "failed",
                "2020-01-01T00:00:00+00:00",
            ), // wrong status
        ])
        .await;
        let pool = store.pool().clone();
        let rows = select_stale_unproven(&pool, 0).await.unwrap();
        let txids: Vec<String> = rows.iter().map(|r| r.get("txid")).collect();
        assert_eq!(
            txids.len(),
            2,
            "both timestamp formats must be swept: {txids:?}"
        );
        assert!(txids.contains(&"aa".repeat(32)));
        assert!(txids.contains(&"bb".repeat(32)));
        for row in &rows {
            let age: i64 = row.get("age_minutes");
            assert!(age > 60 * 24 * 365 * 5, "years old in minutes: {age}");
        }
    }

    /// The min-age guard still filters: a just-created row (either format)
    /// must NOT be selected with a 5-minute guard, and a 0-second guard is
    /// the no-guard historical behavior.
    #[tokio::test]
    async fn min_age_guard_respected_across_formats() {
        // "now" in both formats via SQLite itself
        let store = store_with(&[]).await;
        let pool = store.pool().clone();
        sqlx::query(
            "INSERT INTO transactions (txid, status, created_at) VALUES
             ('fresh_iso', 'unproven', strftime('%Y-%m-%dT%H:%M:%f+00:00','now')),
             ('fresh_sp',  'unproven', datetime('now')),
             ('old_iso',   'unproven', '2020-01-01T00:00:00+00:00')",
        )
        .write_on(&store)
        .await
        .unwrap();
        let guarded = select_stale_unproven(&pool, 300).await.unwrap();
        let txids: Vec<String> = guarded.iter().map(|r| r.get("txid")).collect();
        assert_eq!(
            txids,
            vec!["old_iso".to_string()],
            "fresh rows must be age-guarded"
        );
        let unguarded = select_stale_unproven(&pool, 0).await.unwrap();
        assert_eq!(unguarded.len(), 3, "0-second guard selects everything");
        let fresh_age: i64 = unguarded
            .iter()
            .find(|r| r.get::<String, _>("txid") == "fresh_iso")
            .unwrap()
            .get("age_minutes");
        assert_eq!(fresh_age, 0);
    }

    // ── THE RELEASE RULE (2026-08-29) — the verdict is corroborated absence ──

    /// Seed one stale `unproven` tx (id 1, txid `ab…`) whose input is output 1
    /// (coin of parent tx 99 `cd…`:0, locked: spent_by = 1) and whose own
    /// phantom change is output 2, with its `unmined` proof request.
    async fn rule_fixture() -> StorageSqlx {
        rule_fixture_aged("2020-01-01T00:00:00+00:00").await
    }

    async fn rule_fixture_aged(created_at: &str) -> StorageSqlx {
        let store = store_with(&[("ab".repeat(32).leak(), "unproven", created_at)]).await;
        sqlx::query(
            "INSERT INTO transactions (transaction_id, txid, status, created_at) VALUES (99, ?, 'completed', '2019-12-31T00:00:00+00:00')",
        )
        .bind("cd".repeat(32))
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO outputs (transaction_id, spendable, spent_by, satoshis) VALUES
             (99, 0, 1, 5000),
             (1, 1, NULL, 4000)",
        )
        .write_on(&store)
        .await
        .unwrap();
        insert_req(&store, &"ab".repeat(32), "unmined", 1).await;
        store
    }

    /// [`rule_fixture`] for a transaction no broadcaster took: its post drew
    /// no accepting word (`sending`, its request `unsent`, the toolbox 0.7.4's
    /// hint shape). The host may abandon it.
    async fn rule_fixture_built() -> StorageSqlx {
        let store = rule_fixture().await;
        sqlx::query("UPDATE transactions SET status = 'sending' WHERE transaction_id = 1")
            .write_on(&store)
            .await
            .unwrap();
        sqlx::query("UPDATE proven_tx_reqs SET status = 'unsent'")
            .write_on(&store)
            .await
            .unwrap();
        store
    }

    async fn lock(pool: &sqlx::SqlitePool, output_id: i64) -> (i64, Option<i64>) {
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
            .bind(output_id)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// Put rule-fixture outputs in a basket: `(output_id, basket_id, spendable)`.
    async fn place(store: &StorageSqlx, rows: &[(i64, i64, i64)]) {
        for (id, basket, spendable) in rows {
            sqlx::query("UPDATE outputs SET basket_id = ?, spendable = ? WHERE output_id = ?")
                .bind(basket)
                .bind(spendable)
                .bind(id)
                .write_on(store)
                .await
                .unwrap();
        }
    }

    /// The measured move of the default basket's balance; `None` on a dry run.
    fn delta(r: &ReconcileReport) -> Option<i64> {
        r.balance_after.map(|a| a as i64 - r.balance_before as i64)
    }

    /// The conflict verdict's word: a stranger's spend the judge found at the
    /// spend depth. (The probe alone never says it: the last test here.)
    async fn spent_by_a_stranger(_s: String, _v: u32) -> InputWord {
        at_the_depth(InputSpend::SpentBy {
            txid: "98".repeat(32),
            confirmed: true,
        })
    }

    /// `answer` as it reads once the judge has said its spender is at the
    /// spend depth.
    fn at_the_depth(answer: InputSpend) -> InputWord {
        InputWord::Chain(answer)
    }

    /// #53: an input relinquished from a non-default basket (and the dead
    /// tx's phantom there) turns rows off without moving the balance: the
    /// measured delta is 0, the rows show under their basket, and a
    /// default-basket coin the pass never touched is the whole balance.
    #[tokio::test]
    async fn a_relinquished_output_in_another_basket_leaves_the_balance_where_it_was() {
        let store = rule_fixture().await;
        place(&store, &[(1, 2, 1), (2, 2, 1)]).await;
        sqlx::query("INSERT INTO outputs (transaction_id, spendable, satoshis, vout, basket_id) VALUES (99, 1, 700, 1, 1)")
            .write_on(&store)
            .await
            .unwrap();
        let r = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            spent_by_a_stranger,
        )
        .await
        .unwrap();
        assert_eq!(r.conflicted.len(), 1);
        assert_eq!((r.relinquished_count, r.relinquished_sats), (1, 5000));
        assert_eq!((r.balance_before, r.balance_after), (700, Some(700)));
        assert_eq!(delta(&r), Some(0));
        assert_eq!(
            r.turned_off,
            vec![BasketTally {
                basket: "protocol".into(),
                rows: 2,
                sats: 9000
            }]
        );
        assert!(r.turned_on.is_empty());
    }

    /// #53: a relinquished input that already read `spendable = 0` (the
    /// usual locked input) was never in the balance: it is relinquished and
    /// unlocked, and not among the rows turned off. Only the phantom change
    /// turns off, and the balance moves by it alone.
    #[tokio::test]
    async fn a_relinquished_input_already_off_is_not_turned_off() {
        let store = rule_fixture().await;
        let pool = store.pool().clone();
        place(&store, &[(1, 1, 0), (2, 1, 1)]).await;
        let r = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            spent_by_a_stranger,
        )
        .await
        .unwrap();
        assert_eq!((r.relinquished_count, r.relinquished_sats), (1, 5000));
        assert_eq!(lock(&pool, 1).await, (0, None), "relinquished and unlocked");
        assert_eq!(
            r.turned_off,
            vec![BasketTally {
                basket: "default".into(),
                rows: 1,
                sats: 4000
            }],
            "the phantom only"
        );
        assert_eq!(delta(&r), Some(-4000));
    }

    /// #53: the measured delta equals the default-basket rows turned off
    /// (an input that was on, relinquished, and the phantom change), and the
    /// dry run names the same rows with the balance read once.
    #[tokio::test]
    async fn the_measured_delta_equals_the_default_basket_rows_turned_off() {
        let store = rule_fixture().await;
        place(&store, &[(1, 1, 1), (2, 1, 1)]).await;
        let dry = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            false,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            spent_by_a_stranger,
        )
        .await
        .unwrap();
        assert_eq!(dry.balance_after, None, "a dry run reads the balance once");
        let wet = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            spent_by_a_stranger,
        )
        .await
        .unwrap();
        assert_eq!(dry.turned_off, wet.turned_off, "the dry run names the rows");
        assert_eq!(wet.balance_before, 9000);
        let off: u64 = wet
            .turned_off
            .iter()
            .filter(|t| t.basket == "default")
            .map(|t| t.sats)
            .sum();
        assert_eq!(off, 9000);
        assert_eq!(delta(&wet), Some(-(off as i64)));
        assert_eq!(
            balance_line(wet.balance_before, wet.balance_after),
            "Balance (default basket): 9000 -> 0 (-9000 sats)"
        );
    }

    /// #53: a restored input turns on, and the measured delta is what was
    /// turned on less what was turned off in the default basket.
    #[tokio::test]
    async fn a_restored_input_turns_on_and_the_delta_nets_it_against_the_phantom() {
        let store = rule_fixture_built().await;
        place(&store, &[(1, 1, 0), (2, 1, 1)]).await;
        let r = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { absent_everywhere() },
            |_s, _v| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert_eq!(
            r.turned_on,
            vec![BasketTally {
                basket: "default".into(),
                rows: 1,
                sats: 5000
            }]
        );
        assert_eq!(
            r.turned_off,
            vec![BasketTally {
                basket: "default".into(),
                rows: 1,
                sats: 4000
            }]
        );
        assert_eq!((r.balance_before, delta(&r)), (4000, Some(1000)));
    }

    /// RED→GREEN: the old verdict was a single WoC 404 — exactly what a fresh
    /// Arcade/GorillaPool-only tx looks like for minutes. An INCONCLUSIVE
    /// probe must keep the tx and release NOTHING, even under --execute.
    #[tokio::test]
    async fn a_lone_index_miss_is_inconclusive_and_releases_nothing() {
        let store = rule_fixture().await;
        let pool = store.pool().clone();
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Inconclusive) },
            |_src, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert_eq!(report.checked, 1);
        assert_eq!(report.inconclusive.len(), 1);
        assert!(report.abandoned.is_empty());
        assert!(!report.applied, "nothing to apply");
        assert_eq!(lock(&pool, 1).await, (0, Some(1)), "the input stays locked");
        assert_eq!(lock(&pool, 2).await.0, 1, "its change untouched");
        assert_eq!(tx_state(&pool, 1).await.0, "unproven");
        assert_eq!(req_state(&pool, &"ab".repeat(32)).await.0, "unmined");
    }

    /// A tx ANY source still holds, with no chain-index answer, is kept.
    #[tokio::test]
    async fn a_held_tx_is_kept() {
        let store = rule_fixture().await;
        let pool = store.pool().clone();
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            |_src, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert_eq!(report.kept.len(), 1);
        assert!(report.abandoned.is_empty() && report.inconclusive.is_empty());
        assert_eq!(lock(&pool, 1).await, (0, Some(1)));
    }

    /// DEFINITIVE absence (broadcaster JSON-404 + index 404, nothing holding
    /// it) of a transaction no broadcaster took is the ONE absence verdict
    /// that abandons: inputs restored, phantom change invalidated, tx failed,
    /// its proof request retired, and only under --execute. One a broadcaster
    /// took is kept (`tracker_words_witnesses`).
    #[tokio::test]
    async fn a_definitive_absence_abandons_and_restores_under_execute() {
        let store = rule_fixture_built().await;
        let pool = store.pool().clone();
        let dry = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            false,
            |_txid| async { absent_everywhere() },
            |_src, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert_eq!(dry.abandoned.len(), 1);
        assert!(!dry.applied);
        assert_eq!(
            lock(&pool, 1).await,
            (0, Some(1)),
            "dry run touches nothing"
        );
        assert_eq!(
            req_state(&pool, &"ab".repeat(32)).await,
            ("unsent".into(), 1)
        );

        let wet = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { absent_everywhere() },
            |_src, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert!(wet.applied);
        assert_eq!(
            (wet.failed, wet.restored_count, wet.restored_sats),
            (1, 1, 5000)
        );
        assert_eq!((wet.phantom_count, wet.phantom_sats), (1, 4000));
        assert_eq!(lock(&pool, 1).await, (1, None), "the input is released");
        assert_eq!(lock(&pool, 2).await.0, 0, "the phantom change is dead");
        assert_eq!(tx_state(&pool, 1).await.0, "failed");
        assert_eq!(wet.reqs_retired, 1);
        assert_eq!(
            req_state(&pool, &"ab".repeat(32)).await,
            ("invalid".into(), 2),
            "the proof pass stops asking about it"
        );
    }

    // ── the abandonment-side twin (run B's heal, 2026-08-29): dead however held ──

    /// RED→GREEN: a tx some source still HOLDS, one of whose inputs the chain
    /// says is spent by a DIFFERENT, CONFIRMED tx, can never mine. It is
    /// abandoned: the conflicted input is RELINQUISHED (gone), its phantom
    /// change dies, the tx fails — and the presence probe is not even asked.
    #[tokio::test]
    async fn a_held_tx_whose_input_is_chain_spent_by_another_confirmed_tx_is_dead() {
        let store = rule_fixture().await;
        let pool = store.pool().clone();
        let probed = std::cell::Cell::new(false);
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| {
                probed.set(true);
                async { presence(BroadcastVerification::Confirmed) }
            },
            spent_by_a_stranger,
        )
        .await
        .unwrap();
        assert!(!probed.get(), "a chain-dead tx needs no presence probe");
        assert_eq!(report.conflicted.len(), 1);
        assert!(report.kept.is_empty() && report.abandoned.is_empty());
        assert!(report.applied);
        assert_eq!(
            (report.relinquished_count, report.relinquished_sats),
            (1, 5000)
        );
        assert_eq!(
            report.restored_count, 0,
            "a spent-elsewhere coin is never restored"
        );
        assert_eq!(
            lock(&pool, 1).await,
            (0, None),
            "relinquished: unspendable and unlocked"
        );
        assert_eq!(lock(&pool, 2).await.0, 0, "phantom change dead");
        assert_eq!(tx_state(&pool, 1).await.0, "failed");
        assert_eq!(req_state(&pool, &"ab".repeat(32)).await.0, "invalid");
    }

    /// A conflicting spender mined but short of `SPEND_DEPTH`: the payment is
    /// kept, no input is relinquished or freed, nothing dies, and the report
    /// names it. At the depth the test above is the answer.
    #[tokio::test]
    async fn a_competitor_short_of_the_spend_depth_frees_nothing() {
        let store = rule_fixture_built().await;
        let pool = store.pool().clone();
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { absent_everywhere() },
            |_src, _vout| async {
                InputWord::BelowDepth {
                    txid: "98".repeat(32),
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(report.conflict_below_depth, ["ab".repeat(32)]);
        assert!(report.conflicted.is_empty() && report.abandoned.is_empty());
        assert_eq!(lock(&pool, 1).await, (0, Some(1)), "the input stays locked");
        assert_eq!(lock(&pool, 2).await.0, 1, "its own output is untouched");
        assert_eq!(tx_state(&pool, 1).await.0, "sending");
        let holds = crate::refusal_hold::open_holds(store.pool()).await.unwrap();
        assert_eq!(holds.len(), 1, "{holds:?}");
        assert_eq!(
            (holds[0].road.as_str(), holds[0].held_satoshis),
            ("beaten", 0)
        );
    }

    /// B4: a received payment is never this sweep's: held (`sending`) or taken
    /// (`unproven`), old and absent everywhere, it is not selected, keeps its
    /// words, and its request keeps being sent.
    #[tokio::test]
    async fn a_received_payment_is_never_abandoned() {
        for built in [true, false] {
            let store = match built {
                true => rule_fixture_built().await,
                false => rule_fixture().await,
            };
            let pool = store.pool().clone();
            sqlx::query("UPDATE transactions SET is_outgoing = 0 WHERE transaction_id = 1")
                .write_on(&store)
                .await
                .unwrap();
            let before = (
                tx_state(&pool, 1).await.0,
                req_state(&pool, &"ab".repeat(32)).await,
            );
            let report = reconcile_with(
                &store,
                RELEASE,
                0,
                30,
                true,
                |_txid| async { absent_everywhere() },
                |_src, _vout| async { InputSpend::Unspent },
            )
            .await
            .unwrap();
            assert!(report.abandoned.is_empty(), "built {built}");
            assert_eq!(lock(&pool, 2).await.0, 1, "its coin stays on record");
            let after = (
                tx_state(&pool, 1).await.0,
                req_state(&pool, &"ab".repeat(32)).await,
            );
            assert_eq!(after, before);
        }
    }

    /// B11: an abandoned payment's input that another standing payment of this
    /// store spends stays locked, though a chain index lists it unspent; the
    /// same input is freed when that payment is `failed`.
    #[tokio::test]
    async fn an_input_a_standing_payment_spends_is_never_freed() {
        for (word, freed) in [("sending", 0), ("failed", 1)] {
            let store = rule_fixture_built().await;
            let pool = store.pool().clone();
            let other = crate::test_support::raw_tx(
                &[(&"cd".repeat(32), 0)],
                &[(4_500, crate::test_support::p2pkh([0x11; 20]))],
            );
            sqlx::query(
                "INSERT INTO transactions (transaction_id, txid, status, created_at, raw_tx) \
                 VALUES (50, ?, ?, strftime('%Y-%m-%dT%H:%M:%f+00:00','now'), ?)",
            )
            .bind(crate::test_support::txid_of(&other))
            .bind(word)
            .bind(&other)
            .write_on(&store)
            .await
            .unwrap();
            let report = reconcile_with(
                &store,
                RELEASE,
                300,
                30,
                true,
                |_txid| async { absent_everywhere() },
                |_src, _vout| async { InputSpend::Unspent },
            )
            .await
            .unwrap();
            assert_eq!(report.abandoned.len(), 1, "{word}");
            assert_eq!(
                (report.restored_count, report.kept_locked_count),
                (freed, 1 - freed),
                "{word}"
            );
            assert_eq!(lock(&pool, 1).await.0, freed as i64, "{word}");
        }
    }

    /// An UNCONFIRMED competitor is not a verdict (a mempool race can still
    /// go either way); the presence probe decides, and a held tx is kept.
    #[tokio::test]
    async fn an_unconfirmed_competitor_does_not_kill_a_held_tx() {
        let store = rule_fixture().await;
        let pool = store.pool().clone();
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            |_src, _vout| async {
                InputSpend::SpentBy {
                    txid: "98".repeat(32),
                    confirmed: false,
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(report.kept.len(), 1);
        assert!(report.conflicted.is_empty());
        assert_eq!(lock(&pool, 1).await, (0, Some(1)));
    }

    /// The tx's OWN spend of its input (it mined) is never a conflict.
    #[tokio::test]
    async fn our_own_confirmed_spend_is_not_a_conflict() {
        let store = rule_fixture().await;
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            |_src, _vout| async {
                InputSpend::SpentBy {
                    txid: "AB".repeat(32), // ours, other case
                    confirmed: true,
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(report.kept.len(), 1);
        assert!(report.conflicted.is_empty());
    }

    /// Abandonment by absence releases per input: UNKNOWN stays locked.
    #[tokio::test]
    async fn a_definitive_absence_keeps_an_unknown_input_locked() {
        let store = rule_fixture_built().await;
        let pool = store.pool().clone();
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { absent_everywhere() },
            |_src, _vout| async { InputSpend::Unknown },
        )
        .await
        .unwrap();
        assert!(report.applied);
        assert_eq!(report.abandoned.len(), 1);
        assert_eq!(report.restored_count, 0);
        assert_eq!(report.kept_locked_count, 1);
        assert_eq!(
            lock(&pool, 1).await,
            (0, Some(1)),
            "an unknown never releases money"
        );
        assert_eq!(lock(&pool, 2).await.0, 0, "the phantom change still dies");
    }

    // ── the absence clock (2026-09-02): a broadcaster's SEEN is not chain evidence ──

    /// The 2026-09-02 phantom shape under the DAEMON's sweep: Arcade answers
    /// SEEN_MULTIPLE_NODES for hours, WhatsOnChain 404, the transaction (its
    /// request `unmined`) is older than the absence threshold. Until 0.7.2
    /// it was abandoned past the threshold. The broadcaster holding it is
    /// its acceptance, and the tracker refuses the host's abandon once a
    /// broadcaster took a transaction (bsv-stack-lean #66; #24): named past
    /// the threshold, nothing written, re-asked.
    #[tokio::test]
    async fn a_seen_forever_transaction_past_the_threshold_is_named_and_kept() {
        let store = rule_fixture_aged("2026-01-01T00:00:00+00:00").await;
        let pool = store.pool().clone();
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { seen_by_arcade_absent_from_chain() },
            |_src, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert_eq!(report.absent_past_threshold.len(), 1);
        assert_eq!(report.absent_past_threshold[0].0, "ab".repeat(32));
        assert!(report.absent_past_threshold[0].1 >= 30);
        assert!(report.dead_txids().is_empty() && report.kept.is_empty());
        assert!(!report.applied, "nothing written");
        assert_eq!(lock(&pool, 1).await, (0, Some(1)), "the coin stays locked");
        assert_eq!(lock(&pool, 2).await.0, 1, "its change untouched");
        assert_eq!(tx_state(&pool, 1).await.0, "unproven");
        assert_eq!(req_state(&pool, &"ab".repeat(32)).await.0, "unmined");
    }

    /// The same shape younger than the threshold is on the clock: kept,
    /// nothing written, surfaced with its age.
    #[tokio::test]
    async fn a_seen_but_absent_tx_younger_than_the_threshold_is_on_the_clock() {
        let store = store_with(&[]).await;
        let pool = store.pool().clone();
        sqlx::query(
            "INSERT INTO transactions (transaction_id, txid, status, created_at) VALUES
             (1, ?, 'unproven', strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '-5 minutes'))",
        )
        .bind("ab".repeat(32))
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query("INSERT INTO outputs (transaction_id, spendable, spent_by, satoshis) VALUES (1, 1, NULL, 4000)")
            .write_on(&store)
            .await
            .unwrap();
        insert_req(&store, &"ab".repeat(32), "unmined", 0).await;
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { seen_by_arcade_absent_from_chain() },
            |_src, _vout| async { InputSpend::Unspent },
        )
        .await
        .unwrap();
        assert_eq!(report.absent_on_clock.len(), 1);
        assert_eq!(report.absent_on_clock[0].0, "ab".repeat(32));
        assert!(
            (4..=6).contains(&report.absent_on_clock[0].1),
            "{:?}",
            report.absent_on_clock
        );
        assert!(report.absent_past_threshold.is_empty() && report.kept.is_empty());
        assert!(!report.applied);
        assert_eq!(lock(&pool, 1).await.0, 1, "its change untouched");
        assert_eq!(tx_state(&pool, 1).await.0, "unproven");
        assert_eq!(req_state(&pool, &"ab".repeat(32)).await.0, "unmined");
    }

    // ── the soak wallet's six (2026-09-04) ──

    /// The June shape (e951…, ca29…, 28e3…): this sweep failed them on
    /// 2026-06-29 (the space-form `updated_at` is its `CURRENT_TIMESTAMP`),
    /// their outputs are dead, nothing is locked by them, but their reqs
    /// stayed `unmined` and the proof pass asked three providers about them
    /// every minute for 67 days. They are not sweep candidates (`failed`),
    /// so the OLD sweep never saw them again; the stale-req scan does, and
    /// retires the req only on the probe's definitive absence (Arcade
    /// JSON-404, WhatsOnChain 404), and only where it does not say that a
    /// broadcaster has the payment: `unmined`, as June's own did, stays.
    #[tokio::test]
    async fn the_june_shape_a_failed_tx_whose_req_the_proof_pass_still_polls() {
        let store = store_with(&[]).await;
        let pool = store.pool().clone();
        let june: [(&str, i64, i64); 3] = [
            ("e9512972dc4f57b6", 2, 14),
            ("ca29779e41865656", 1, 15),
            ("28e3b96e8f26f5db", 1, 21),
        ];
        let taken = "77".repeat(32);
        sqlx::query(
            "INSERT INTO transactions (transaction_id, txid, status, created_at) \
             VALUES (30, ?, 'failed', '2026-06-29T15:42:52.146700+00:00')",
        )
        .bind(&taken)
        .write_on(&store)
        .await
        .unwrap();
        insert_req(&store, &taken, "unmined", 7).await;
        for (prefix, attempts, id) in june {
            let txid = format!("{prefix}{}", "0".repeat(64 - prefix.len()));
            sqlx::query(
                "INSERT INTO transactions (transaction_id, txid, status, created_at, updated_at) \
                 VALUES (?, ?, 'failed', '2026-06-29T15:42:52.146700+00:00', '2026-06-29 17:34:15')",
            )
            .bind(id)
            .bind(&txid)
            .write_on(&store)
            .await
            .unwrap();
            sqlx::query("INSERT INTO outputs (transaction_id, spendable, spent_by, satoshis) VALUES (?, 0, NULL, 10000)")
                .bind(id)
                .write_on(&store)
                .await
                .unwrap();
            insert_req(&store, &txid, "unknown", attempts).await;
        }
        let probed = std::cell::RefCell::new(Vec::new());

        let dry = reconcile_with(
            &store,
            RELEASE,
            3600,
            30,
            false,
            |txid| {
                probed.borrow_mut().push(txid);
                async { absent_everywhere() }
            },
            |_src, _vout| async { InputSpend::Unknown },
        )
        .await
        .unwrap();
        assert_eq!(
            dry.checked, 0,
            "a failed transaction is not a sweep candidate"
        );
        assert_eq!(dry.stale_reqs_checked, 4);
        assert_eq!(dry.stale_reqs_retired.len(), 3);
        assert!(dry.stale_reqs_known.is_empty());
        assert_eq!(
            dry.stale_reqs_kept,
            vec![taken.clone()],
            "a broadcaster has it"
        );
        assert!(dry.has_work());
        assert!(!dry.applied, "a dry run writes nothing");
        assert_eq!(
            probed.borrow().len(),
            3,
            "each req that no record keeps is probed, never retired blind"
        );
        for (prefix, attempts, _) in june {
            let txid = format!("{prefix}{}", "0".repeat(64 - prefix.len()));
            assert_eq!(req_state(&pool, &txid).await, ("unknown".into(), attempts));
        }

        let wet = reconcile_with(
            &store,
            RELEASE,
            3600,
            30,
            true,
            |_txid| async { absent_everywhere() },
            |_src, _vout| async { InputSpend::Unknown },
        )
        .await
        .unwrap();
        assert!(wet.applied);
        assert_eq!(wet.reqs_retired, 3);
        assert_eq!(
            (wet.failed, wet.restored_count, wet.phantom_count),
            (0, 0, 0)
        );
        for (prefix, attempts, id) in june {
            let txid = format!("{prefix}{}", "0".repeat(64 - prefix.len()));
            assert_eq!(
                req_state(&pool, &txid).await,
                ("invalid".into(), attempts + 1),
                "the proof pass stops asking"
            );
            assert_eq!(
                tx_state(&pool, id).await,
                ("failed".into(), Some("2026-06-29 17:34:15".into())),
                "the transaction row is not touched"
            );
        }

        assert_eq!(req_state(&pool, &taken).await, ("unmined".into(), 7));

        // The next pass finds nothing left to do, and keeps that one again.
        let again = reconcile_with(
            &store,
            RELEASE,
            3600,
            30,
            true,
            |_txid| async { absent_everywhere() },
            |_src, _vout| async { InputSpend::Unknown },
        )
        .await
        .unwrap();
        assert_eq!(again.stale_reqs_checked, 1);
        assert_eq!(again.stale_reqs_kept, vec![taken.clone()]);
        assert_eq!(req_state(&pool, &taken).await, ("unmined".into(), 7));
        assert!(!again.applied);
    }

    /// The September shape (f525…, a053…, ab66…): `unproven` with an
    /// `unmined` req, two days old, spending a completed parent's coin,
    /// mined on chain (WhatsOnChain 290+ confirmations) while Arcade still
    /// answers ACCEPTED_BY_NETWORK. The sweep keeps them (the chain index
    /// holds them) and touches nothing: the proof pass owns the req, and
    /// the toolbox now lets the chain index's `mined` through Arcade's
    /// stale `known` so the proof gets fetched.
    #[tokio::test]
    async fn the_september_shape_a_mined_tx_arcade_still_calls_in_flight_is_kept() {
        let store = store_with(&[]).await;
        let pool = store.pool().clone();
        let ours = format!("f5258b036f7b2694{}", "0".repeat(48));
        sqlx::query(
            "INSERT INTO transactions (transaction_id, txid, status, created_at) VALUES
             (20, ?, 'completed', '2026-06-29T00:00:00+00:00'),
             (22, ?, 'unproven', strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '-2 days'))",
        )
        .bind(format!("ec7373a33c77cf6c{}", "0".repeat(48)))
        .bind(&ours)
        .write_on(&store)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO outputs (output_id, transaction_id, spendable, spent_by, satoshis, vout) VALUES
             (65, 20, 0, 22, 30092, 1),
             (70, 22, 1, NULL, 1, 0),
             (71, 22, 0, 23, 29947, 1)",
        )
        .write_on(&store)
        .await
        .unwrap();
        insert_req(&store, &ours, "unmined", 1).await;
        let spender = ours.clone();
        let report = reconcile_with(
            &store,
            RELEASE,
            3600,
            30,
            true,
            |_txid| async { chain_mined() },
            move |_src, _vout| {
                let spender = spender.clone();
                async move {
                    InputSpend::SpentBy {
                        txid: spender,
                        confirmed: true,
                    }
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(report.checked, 1);
        assert_eq!(report.kept, vec![ours.clone()]);
        assert!(report.dead_txids().is_empty() && report.absent_on_clock.is_empty());
        assert_eq!(report.stale_reqs_checked, 0);
        assert!(!report.applied);
        assert_eq!(
            lock(&pool, 65).await,
            (0, Some(22)),
            "its input stays spent by it"
        );
        assert_eq!(
            lock(&pool, 70).await,
            (1, None),
            "its change stays spendable"
        );
        assert_eq!(tx_state(&pool, 22).await.0, "unproven");
        assert_eq!(req_state(&pool, &ours).await, ("unmined".into(), 1));
    }

    /// A stale req whose transaction the chain index KNOWS is never retired
    /// (the `failed` verdict is the suspect one); an undecidable probe keeps
    /// it for the next pass.
    #[tokio::test]
    async fn a_stale_req_the_chain_index_knows_or_cannot_judge_is_kept() {
        let store = store_with(&[
            (
                "11".repeat(32).leak(),
                "failed",
                "2026-01-01T00:00:00+00:00",
            ),
            (
                "22".repeat(32).leak(),
                "failed",
                "2026-01-01T00:00:00+00:00",
            ),
        ])
        .await;
        let pool = store.pool().clone();
        // A request that says a broadcaster took it is asked about by nobody here.
        insert_req(&store, &"11".repeat(32), "unknown", 3).await;
        insert_req(&store, &"22".repeat(32), "unsent", 0).await;
        let report = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |txid| async move {
                if txid == "11".repeat(32) {
                    chain_mined()
                } else {
                    presence(BroadcastVerification::Inconclusive)
                }
            },
            |_src, _vout| async { InputSpend::Unknown },
        )
        .await
        .unwrap();
        assert_eq!(report.stale_reqs_checked, 2);
        assert_eq!(report.stale_reqs_known, vec!["11".repeat(32)]);
        assert_eq!(report.stale_reqs_kept, vec!["22".repeat(32)]);
        assert!(report.stale_reqs_retired.is_empty());
        assert!(!report.has_work() && !report.applied);
        assert_eq!(
            req_state(&pool, &"11".repeat(32)).await,
            ("unknown".into(), 3)
        );
        assert_eq!(
            req_state(&pool, &"22".repeat(32)).await,
            ("unsent".into(), 0)
        );
    }

    /// HOW OFTEN a provider is asked of the requests of failed payments, with the
    /// pass every five minutes: never of one that the wallet's own records keep,
    /// and of one that no answer decides nine times the first day and once a day
    /// from then on.
    #[tokio::test]
    async fn a_kept_request_is_never_probed_and_an_undecided_one_ever_less() {
        let store = store_with(&[
            (
                "11".repeat(32).leak(),
                "failed",
                "2026-01-01T00:00:00+00:00",
            ),
            (
                "22".repeat(32).leak(),
                "failed",
                "2026-01-01T00:00:00+00:00",
            ),
        ])
        .await;
        insert_req(&store, &"11".repeat(32), "unmined", 0).await;
        insert_req(&store, &"22".repeat(32), "unknown", 0).await;
        let (asks, asked) = (StaleAsks::default(), std::sync::Mutex::new(Vec::new()));
        for _ in 0..3 {
            let probe = |txid: String| {
                asked.lock().unwrap().push(txid);
                async { presence(BroadcastVerification::Inconclusive) }
            };
            let spend = |_src: String, _vout: u32| async { InputSpend::Unknown };
            let report = reconcile_asking(&store, RELEASE, (0, 30), true, &asks, (probe, spend));
            assert_eq!(report.await.unwrap().stale_reqs_kept.len(), 2);
        }
        assert_eq!(*asked.lock().unwrap(), ["22".repeat(32)]);

        let asks = StaleAsks::default();
        let a_day = |day: i64| {
            let passes = (0..288).map(|n| day * 86_400 + n * 300);
            passes.filter(|now| asks.due("a", *now)).count()
        };
        assert_eq!([a_day(0), a_day(1), a_day(2), a_day(3)], [9, 1, 1, 1]);
        asks.keep(&[]);
        assert!(
            asks.due("a", 4 * 86_400),
            "one that is stale again is asked"
        );
    }

    /// A stale req is retired under the SEEN-forever rule too, and a
    /// terminal req (`invalid`, `completed`) or a fresh transaction (inside
    /// the min-age guard) is never a stale-req candidate.
    #[tokio::test]
    async fn stale_req_candidates_are_polled_reqs_of_old_failed_txs_only() {
        let store = store_with(&[
            (
                "11".repeat(32).leak(),
                "failed",
                "2026-01-01T00:00:00+00:00",
            ),
            (
                "22".repeat(32).leak(),
                "failed",
                "2026-01-01T00:00:00+00:00",
            ),
            (
                "33".repeat(32).leak(),
                "failed",
                "2026-01-01T00:00:00+00:00",
            ),
            (
                "55".repeat(32).leak(),
                "completed",
                "2026-01-01T00:00:00+00:00",
            ),
        ])
        .await;
        let pool = store.pool().clone();
        sqlx::query(
            "INSERT INTO transactions (txid, status, created_at) VALUES (?, 'failed', strftime('%Y-%m-%dT%H:%M:%f+00:00','now'))",
        )
        .bind("44".repeat(32))
        .write_on(&store)
        .await
        .unwrap();
        insert_req(&store, &"11".repeat(32), "unknown", 0).await;
        insert_req(&store, &"22".repeat(32), "invalid", 4).await;
        insert_req(&store, &"33".repeat(32), "completed", 0).await;
        insert_req(&store, &"44".repeat(32), "unmined", 0).await;
        insert_req(&store, &"55".repeat(32), "unmined", 0).await;
        let report = reconcile_with(
            &store,
            RELEASE,
            3600,
            30,
            true,
            |_txid| async { seen_by_arcade_absent_from_chain() },
            |_src, _vout| async { InputSpend::Unknown },
        )
        .await
        .unwrap();
        assert_eq!(
            report.stale_reqs_checked, 1,
            "only the old failed tx's polled req"
        );
        assert_eq!(report.stale_reqs_retired, vec!["11".repeat(32)]);
        assert!(report.applied);
        assert_eq!(report.reqs_retired, 1);
        assert_eq!(
            req_state(&pool, &"11".repeat(32)).await,
            ("invalid".into(), 1)
        );
        assert_eq!(
            req_state(&pool, &"22".repeat(32)).await,
            ("invalid".into(), 4)
        );
        assert_eq!(
            req_state(&pool, &"33".repeat(32)).await,
            ("completed".into(), 0)
        );
        assert_eq!(
            req_state(&pool, &"44".repeat(32)).await,
            ("unmined".into(), 0)
        );
        assert_eq!(
            req_state(&pool, &"55".repeat(32)).await,
            ("unmined".into(), 0)
        );
    }

    /// The pure verdict table.
    #[test]
    fn verdict_table() {
        let ours = "ab".repeat(32);
        let other = InputSpend::SpentBy {
            txid: "98".repeat(32),
            confirmed: true,
        };
        let other_unconf = InputSpend::SpentBy {
            txid: "98".repeat(32),
            confirmed: false,
        };
        let mine = InputSpend::SpentBy {
            txid: ours.to_ascii_uppercase(),
            confirmed: true,
        };
        use BroadcastVerification as V;
        // The table in the probe's words, its mined spenders at the depth.
        let verdict_for = |ours: &str, inputs: &[InputSpend], seen: &PresenceReport, age, limit| {
            let words: Vec<InputWord> = inputs.iter().cloned().map(at_the_depth).collect();
            super::verdict_for(ours, &words, seen, age, limit)
        };
        let held = presence(V::Confirmed);
        assert_eq!(
            verdict_for(&ours, std::slice::from_ref(&other), &held, 0, 30),
            Verdict::DeadConflict
        );
        assert_eq!(
            verdict_for(
                &ours,
                &[InputSpend::Unspent, other],
                &absent_everywhere(),
                0,
                30
            ),
            Verdict::DeadConflict
        );
        assert_eq!(
            verdict_for(&ours, &[other_unconf], &held, 0, 30),
            Verdict::Kept
        );
        assert_eq!(
            verdict_for(&ours, &[mine], &presence(V::Inconclusive), 0, 30),
            Verdict::Inconclusive
        );
        assert_eq!(
            verdict_for(&ours, &[], &absent_everywhere(), 0, 30),
            Verdict::DeadAbsent,
            "definitive absence needs no age"
        );
        assert_eq!(
            verdict_for(&ours, &[InputSpend::Unknown], &held, 0, 30),
            Verdict::Kept
        );
        // The absence clock: the broadcaster's SEEN with a chain-index 404.
        let seen = seen_by_arcade_absent_from_chain();
        assert_eq!(
            verdict_for(&ours, &[], &seen, 29, 30),
            Verdict::AbsentOnClock
        );
        assert_eq!(
            verdict_for(&ours, &[], &seen, 30, 30),
            Verdict::AbsentPastThreshold
        );
        assert_eq!(
            verdict_for(&ours, &[], &seen, 100_000, 30),
            Verdict::AbsentPastThreshold
        );
        // The chain index's own answer settles everything, whatever else.
        assert_eq!(
            verdict_for(&ours, &[], &chain_mined(), 100_000, 30),
            Verdict::Kept
        );
        let mut chain_seen = chain_mined();
        chain_seen.chain_index = ChainIndexAnswer::Present(NetworkEvidence::Seen);
        assert_eq!(
            verdict_for(&ours, &[], &chain_seen, 100_000, 30),
            Verdict::Kept
        );
        // The broadcaster holds it: a broadcaster took it, never abandoned.
        assert!(!Verdict::AbsentPastThreshold.is_dead());
        assert!(!Verdict::AbsentOnClock.is_dead());
    }
    /// #196: one call per outpoint, using 0.13.1's mock setter (#84).
    /// The toolbox's request-site witness `the_spender_costs_no_request_beyond_is_utxo`
    /// counts four explorer requests with the header service; the CLI adds none.
    #[tokio::test]
    async fn the_probe_is_one_ladder_pass_with_the_spender_beside_the_verdict() {
        use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
        let src = "aa".repeat(32);
        let spender = "bb".repeat(32);
        let script = crate::test_support::p2pkh([0xdb; 20]);
        for confirmed in [true, false] {
            let verdict = if confirmed {
                UtxoVerdict::Spent
            } else {
                UtxoVerdict::SpentHint
            };
            let services = MockWalletServices::builder()
                .is_utxo_with_spender_response(MockResponse::Success((
                    verdict,
                    Some(BoundSpender {
                        txid: spender.clone(),
                        confirmed,
                    }),
                )))
                .build();
            assert_eq!(
                probe_input_spend(&services, &src, 3, Some(&script)).await,
                InputSpend::SpentBy {
                    txid: spender.clone(),
                    confirmed
                },
            );
            let calls = services.call_history();
            assert_eq!(
                calls.len(),
                1,
                "one ladder pass, no separate bytes or proof read"
            );
            assert_eq!(calls[0].method, "is_utxo_with_spender");
            assert_eq!(
                calls[0].args,
                vec![
                    src.clone(),
                    "3".into(),
                    format!("script_len={}", script.len())
                ]
            );
            assert_eq!(services.call_count("is_utxo"), 0, "no second pass");
            assert_eq!(services.call_count("get_raw_tx"), 0);
            assert_eq!(services.call_count("get_merkle_path"), 0);

            // No stored script: a bytes-bound spender still answers, unconfirmed
            // when no header service supplies its proof (toolbox #96).
            assert_eq!(
                probe_input_spend(&services, &src, 3, None).await,
                InputSpend::SpentBy {
                    txid: spender.clone(),
                    confirmed
                },
            );
            assert_eq!(services.call_history()[1].args[2], "script_len=0");
        }
    }

    /// No spender bound: only two explorers' `UnspentHint` under our stored
    /// script releases. In particular, #96's `(Unknown, None)` is a fault.
    #[tokio::test]
    async fn without_a_bound_spender_only_the_ladders_unspent_under_our_script_releases() {
        use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
        let src = "aa".repeat(32);
        let script = crate::test_support::p2pkh([0xdb; 20]);
        for verdict in [
            UtxoVerdict::UnspentHint,
            UtxoVerdict::SpentHint,
            UtxoVerdict::Spent,
            UtxoVerdict::Unknown,
        ] {
            let services = MockWalletServices::builder()
                .is_utxo_with_spender_response(MockResponse::Success((verdict, None)))
                .build();
            let expected = if verdict == UtxoVerdict::UnspentHint {
                InputSpend::Unspent
            } else {
                InputSpend::Unknown
            };
            assert_eq!(
                probe_input_spend(&services, &src, 0, Some(&script)).await,
                expected,
                "{verdict:?}"
            );
            assert_eq!(
                probe_input_spend(&services, &src, 0, None).await,
                InputSpend::Unknown,
                "no stored script: {verdict:?}"
            );
            assert_eq!(services.call_count("is_utxo_with_spender"), 2);
            assert_eq!(services.call_count("is_utxo"), 0);
        }
    }

    /// A service fault, including an unreadable named spender, never falls
    /// through to the mock's default positive unspent answer.
    #[tokio::test]
    async fn one_negative_and_faults_is_could_not_decide() {
        use bsv_wallet_toolbox::services::mock::{MockErrorKind, MockResponse, MockWalletServices};
        let services = MockWalletServices::builder()
            .is_utxo_with_spender_response(MockResponse::Error(
                MockErrorKind::ServiceError,
                "a named spender could not be read".into(),
            ))
            .build();
        let script = crate::test_support::p2pkh([0xdb; 20]);
        assert_eq!(
            probe_input_spend(&services, &"aa".repeat(32), 0, Some(&script)).await,
            InputSpend::Unknown
        );
        assert_eq!(services.call_count("is_utxo_with_spender"), 1);
        assert_eq!(services.call_count("is_utxo"), 0);
    }

    /// The script the unspent set is asked with comes from our own rows:
    /// the output's stored script, else the stored parent's own bytes.
    #[tokio::test]
    async fn the_locking_script_of_an_outpoint_comes_from_our_own_rows() {
        use crate::test_support::{p2pkh, raw_tx, txid_of};
        // In memory: hand-made tables on one pool, one task, no wallet's store.
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            "CREATE TABLE transactions (transaction_id INTEGER PRIMARY KEY, txid TEXT, raw_tx BLOB)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE outputs (output_id INTEGER PRIMARY KEY AUTOINCREMENT, \
             transaction_id INTEGER NOT NULL, vout INTEGER NOT NULL, locking_script BLOB)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let first = p2pkh([0x01; 20]);
        let second = p2pkh([0x02; 20]);
        let raw = raw_tx(
            &[(&"11".repeat(32), 0)],
            &[(500, first.clone()), (600, second.clone())],
        );
        let txid = txid_of(&raw);
        sqlx::query("INSERT INTO transactions (transaction_id, txid, raw_tx) VALUES (1, ?, ?)")
            .bind(&txid)
            .bind(&raw)
            .execute(&pool)
            .await
            .unwrap();
        // Output 0 has its script stored; output 1 has none (kept in the parent).
        sqlx::query("INSERT INTO outputs (transaction_id, vout, locking_script) VALUES (1, 0, ?), (1, 1, NULL)")
            .bind(&first)
            .execute(&pool)
            .await
            .unwrap();

        assert_eq!(stored_locking_script(&pool, &txid, 0).await, Some(first));
        assert_eq!(stored_locking_script(&pool, &txid, 1).await, Some(second));
        assert_eq!(stored_locking_script(&pool, &txid, 2).await, None);
        assert_eq!(
            stored_locking_script(&pool, &"cd".repeat(32), 0).await,
            None
        );
    }

    /// R9's roads (#660): the relinquish on a "confirmed foreign spend"
    /// reads the wallet library's bound spender alone. For each missing
    /// binding (the library's answer for it, `test_support::lost_bound`)
    /// no coin moves, the transaction is not failed and no word is
    /// written; the spender's own bytes, outpoint and root relinquish.
    #[tokio::test]
    async fn the_relinquish_moves_a_coin_only_on_a_spender_bound_by_bytes_outpoint_and_root() {
        for case in crate::test_support::lost_bound::cases() {
            let store = rule_fixture().await;
            let pool = store.pool().clone();
            let report = reconcile_with(
                &store,
                RELEASE,
                0,
                30,
                true,
                |_txid| async { presence(BroadcastVerification::Confirmed) },
                |src, vout| {
                    let probe = probe_case(&case, src, vout);
                    async move { at_the_depth(probe.await) }
                },
            )
            .await
            .unwrap();
            if case.honest {
                assert_eq!(report.conflicted.len(), 1, "{}", case.name);
                assert_eq!(lock(&pool, 1).await, (0, None), "{}", case.name);
                assert_eq!(tx_state(&pool, 1).await.0, "failed", "{}", case.name);
            } else {
                assert!(report.conflicted.is_empty(), "{}", case.name);
                assert_eq!(report.relinquished_count, 0, "{}", case.name);
                assert_eq!(lock(&pool, 1).await, (0, Some(1)), "{}", case.name);
                assert_eq!(lock(&pool, 2).await, (1, None), "{}", case.name);
                assert_eq!(tx_state(&pool, 1).await.0, "unproven", "{}", case.name);
                assert_eq!(
                    req_state(&pool, &"ab".repeat(32)).await.0,
                    "unmined",
                    "{}",
                    case.name
                );
            }
        }
    }

    /// A mined spender the probe names frees nothing by its own word: with no
    /// judge to keep its proof, the payment is held as beaten and nothing of
    /// it moves.
    #[tokio::test]
    async fn the_probes_word_alone_never_ends_a_payment() {
        let store = rule_fixture().await;
        let pool = store.pool().clone();
        let r = reconcile_with(
            &store,
            RELEASE,
            0,
            30,
            true,
            |_txid| async { presence(BroadcastVerification::Confirmed) },
            |_src, _vout| async {
                InputSpend::SpentBy {
                    txid: "98".repeat(32),
                    confirmed: true,
                }
            },
        )
        .await
        .unwrap();
        assert!(r.conflicted.is_empty());
        assert_eq!(r.conflict_below_depth, ["ab".repeat(32)]);
        assert_eq!(lock(&pool, 1).await, (0, Some(1)));
        assert_eq!(tx_state(&pool, 1).await.0, "unproven");
    }
}
