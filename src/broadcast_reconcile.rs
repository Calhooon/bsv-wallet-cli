//! The broadcast reconciler: what a served wallet does about transactions
//! its broadcaster accepted but the network never got.
//!
//! # The incident (2026-09-02, beta, real sats)
//!
//! Toolbox 0.3.56 let a provider's acceptance stand in for network presence:
//! four CLI wallets (served with `ARC_MODE=arcade`, no monitor) sent EF
//! children alone after Arcade had 202'd their parents. The parents never
//! propagated, the children were orphans forever, the overlay admitted and
//! later evicted them, one wallet internalized 10,000 sats of a phantom
//! upvote, and three wallets built later transactions on phantom change.
//! `abortAction` refused (`unproven`), `cleanup-abandoned` found nothing (the
//! broadcaster still HELD the bytes), `tick` re-relays nothing.
//!
//! The first cure (0.3.58) trusted a broadcaster's `SEEN_*` as network
//! evidence. Live, Arcade kept reporting `SEEN_MULTIPLE_NODES` for the
//! phantom roots two hours later while WhatsOnChain answered 404, and the
//! SSE drain refreshed that `seen` every pass, so the roots were never
//! probed and the real coin they had spent (224,575 sats, kept locked by one
//! rate-limited lookup) was never retried. Hence the rules below.
//!
//! # The rules (0.3.59)
//!
//! 1. **A broadcaster's SEEN is not chain evidence.** For an unproven
//!    transaction older than `BROADCAST_ABSENCE_MINUTES` (default 30) only a
//!    fresh CHAIN-INDEX row (`chain|seen` within 10 minutes, or `chain|mined`)
//!    exempts it from a probe, whatever the broadcaster said. A younger
//!    transaction is provisionally trusted on any fresh network-evidence row.
//! 2. **The chain index decides.** Every probe asks the broadcaster we
//!    submitted through AND WhatsOnChain. A chain-index hit records `chain`
//!    evidence for the transaction and its unproven parents (presence of the
//!    child implies the parents connected). A chain-index 404 with the
//!    broadcaster merely holding or having seen the transaction is
//!    `network_absent`. Until 0.7.3 it retired past the threshold; since
//!    0.7.3 it is named and kept (rule 5).
//! 3. **The poison runs both ways.** A retire climbs UP first (a phantom's
//!    parent that is unproven and unknown to the chain is part of the same
//!    poison; the climb stops at the first transaction the chain knows) and
//!    then retires the root with every unproven descendant through the
//!    toolbox's RELEASE-RULE path: outside inputs restored only on chain
//!    verification, the set's outputs unspendable, internalized payments that
//!    trace to a phantom marked unspendable and logged. The climb never
//!    passes through a parent younger than the absence threshold (toolbox
//!    0.3.60): a transaction the chain index has not seen yet is not absent,
//!    and the verdict was about the child. On 2026-09-03 (beta, fleet w2)
//!    the live bytes transaction of a lost head race was retired on a 404
//!    48 s after broadcast and the five coins it had spent were released;
//!    the next two actions double-spent them and were rejected in turn.
//!    A "not in the unspent set" answer for a coin whose source the index
//!    does not know is likewise `unknown` (re-checked), not `spent`.
//! 4. **Kept-locked inputs are retried.** An outside input the chain could
//!    not vouch for is re-checked every pass with exponential backoff until
//!    it is verifiably unspent (restored) or spent (left); nothing stays
//!    locked forever unattended.
//! 5. **Only a transaction no broadcaster took is retired (0.7.3).** The
//!    tracker allows the host's retire on `built` alone (bsv-stack-lean #66,
//!    the tracker charter sections 1 and 5; #24, never abort a template
//!    already broadcast). Every retire here first asks
//!    [`crate::retire_guard::broadcaster_took`] of each transaction it would
//!    write `failed` (the origin, the climb and the descendants); one that a
//!    broadcaster accepted keeps the whole set, named in the report, until
//!    a proof, a node verdict or a competitor's checked proof. A chain-index
//!    absence of a transaction a broadcaster holds is therefore never a
//!    retire: the broadcaster holding it is its acceptance.
//!
//! # The served loop (0.6.0)
//!
//! `serve` runs a pass every 60 s in the background: the Arcade SSE drain
//! (verdicts go through the same mapping as the monitor's SSE task and the
//! webhook), the tracker's pass (`tracker_host::tick`: each of the wallet's
//! unproven transactions holds a word, a broadcaster's word is a hint, and
//! a proof is asked for one named transaction when a hint disagrees or its
//! age is due), then the sweep of rule 3 over the failed transactions in
//! storage that still have unproven spenders, and the re-checks of rule 4.
//! It asks no chain index, so it holds no absence: a broadcaster's
//! `rejected` memory row is a hint, kept on record, and never a retire
//! root. A transaction is retired only on the definitive absence (the
//! broadcaster's own negative and every voting chain index's clean 404),
//! which the served follow-up after a broadcast and the by-hand pass read.
//! Rules 1
//! and 2 are the by-hand pass: `bsv-wallet reconcile-broadcasts` (dry run
//! by default). The daemon's ticker runs the sweep and the locked-input
//! re-checks.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::Result;
use bsv_wallet_toolbox::monitor::ArcadeEventsTask;
use bsv_wallet_toolbox::services::providers::arcade::statuses;
use bsv_wallet_toolbox::{
    ArcadeSseClient, ArcadeStatusEvent, BroadcastMemory, BroadcastSeenRecord, BroadcastStatus,
    Chain, LockedInputReport, LockedInputVerdict, MonitorStorage, PoisonOutcome, PoisonReport,
    Services, StorageSqlx, Wallet, WalletServices, BROADCAST_PROVIDER_CHAIN,
    BROADCAST_PROVIDER_NETWORK, BROADCAST_SEEN_STALE_SECS, BROADCAST_STATUS_MINED,
    BROADCAST_STATUS_SEEN, BROADCAST_STATUS_UNKNOWN, PROVIDER_ARCADE_V2,
};
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use sqlx::Row;

use crate::broadcast_verify::{
    BroadcastVerification, BroadcastVerifier, ChainIndexAnswer, NetworkEvidence, PresenceReport,
};
use crate::config::RefusedPaymentCoins;
use crate::retire_guard::{door, ended_kept_above, root_kept, MayBeMined};
use crate::tracker_host::{SystemClock, TickOptions, TickReport};

/// Default minutes an unproven transaction must be old before a chain-index
/// absence is named past the threshold, and below which no retire climbs
/// through a parent (`BROADCAST_ABSENCE_MINUTES`). Since 0.7.3 an absence
/// retires nothing by itself (rule 5).
#[allow(dead_code)] // the binary's copy of this module: read by the library's `config`
pub const DEFAULT_ABSENCE_MINUTES: i64 = 30;
/// Default seconds between two passes of the served loop
/// (`BROADCAST_RECONCILE_INTERVAL_SECS`).
#[allow(dead_code)] // the binary's copy of this module: read by the library's `config`
pub const DEFAULT_INTERVAL_SECS: u64 = 60;
/// Default locked-input re-checks per pass
/// (`BROADCAST_RECONCILE_MAX_LOCKED_CHECKS`).
pub const DEFAULT_MAX_LOCKED_CHECKS: usize = 20;
/// Pause between two probes of one pass (WhatsOnChain's public rate).
const PROBE_PACE: Duration = Duration::from_millis(350);
/// Wall-clock budget of one SSE drain.
const SSE_BUDGET: Duration = Duration::from_secs(8);
/// An SSE stream idle for this long has replayed everything it had.
const SSE_IDLE: Duration = Duration::from_secs(2);

/// The wallet this module works on.
pub type ServedWallet = Wallet<StorageSqlx, Services>;

/// Where the Arcade SSE stream of this wallet is.
#[derive(Debug, Clone)]
pub struct ArcadeSse {
    /// Arcade base URL.
    pub url: String,
    /// The wallet's callback token (scopes the stream). Never logged.
    pub token: String,
}

/// Knobs of one pass.
#[derive(Debug, Clone)]
pub struct ReconcileOptions {
    /// Apply changes (`false` = report only; probes still run, they are
    /// read-only).
    pub execute: bool,
    /// Probes per pass.
    pub max_probes: usize,
    /// Only transactions created within this many hours are probed (`None`
    /// = every unproven transaction).
    pub max_age_hours: Option<i64>,
    /// Minutes an unproven transaction must be old before a chain-index
    /// absence is named past the threshold (it retires nothing, rule 5).
    pub absence_minutes: i64,
    /// Locked-input re-checks per pass.
    pub max_locked_checks: usize,
    /// The Arcade SSE stream to drain first, when the wallet has one.
    pub sse: Option<ArcadeSse>,
    /// `REFUSED_PAYMENT_COINS`: under `hold` the definitive absence of a
    /// payment no broadcaster took opens a hold and retires nothing.
    pub refused_coins: RefusedPaymentCoins,
    /// The tracker's reading's options (`SPEND_DEPTH`), which place 1 asks
    /// a hold that ended on a proof by.
    pub tick: TickOptions,
}

impl ReconcileOptions {
    /// The command's options: every unproven transaction, `max_probes` of
    /// them probed, applied only with `execute`, a chain-index absence
    /// named after `absence_minutes` (`BROADCAST_ABSENCE_MINUTES`), a
    /// refused payment's coins under `refused_coins`
    /// (`REFUSED_PAYMENT_COINS`).
    pub fn for_command(
        execute: bool,
        max_probes: usize,
        absence_minutes: i64,
        sse: Option<ArcadeSse>,
        refused_coins: RefusedPaymentCoins,
    ) -> Self {
        Self {
            execute,
            max_probes,
            max_age_hours: None,
            absence_minutes,
            max_locked_checks: max_probes.max(DEFAULT_MAX_LOCKED_CHECKS),
            sse,
            refused_coins,
            tick: TickOptions::default(),
        }
    }

    /// These options with the tracker's reading `tick`
    /// ([`TickOptions::from_config`] at the command).
    #[must_use]
    pub fn with_tick(mut self, tick: TickOptions) -> Self {
        self.tick = tick;
        self
    }
}

/// The Arcade SSE location for a wallet at `db_path`, when it runs in Arcade
/// mode (mirrors `services_env::arcade_runtime`).
pub fn arcade_sse_for(
    settings: &crate::config::ServicesSettings,
    chain: Chain,
    db_path: &str,
) -> Option<ArcadeSse> {
    crate::services_env::arcade_runtime(settings, chain, db_path)
        .ok()
        .flatten()
        .map(|rt| ArcadeSse {
            url: rt.url,
            token: rt.callback_token,
        })
}

/// An unproven (or stale `sending`) transaction of the wallet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Transaction id.
    pub txid: String,
    /// When the wallet created it.
    pub created_at: DateTime<Utc>,
}

impl Candidate {
    /// Minutes since creation (never negative).
    pub fn age_minutes(&self, now: DateTime<Utc>) -> i64 {
        (now - self.created_at).num_minutes().max(0)
    }
}

/// What one pass found and did.
#[derive(Debug, Default, Clone)]
pub struct ReconcileBroadcastsReport {
    /// SSE status events applied.
    pub sse_events: u64,
    /// SSE fatal verdicts (txids).
    pub sse_fatal: Vec<String>,
    /// Unproven (or stale `sending`) transactions in the window.
    pub candidates: usize,
    /// Candidates skipped for fresh evidence (see [`needs_probe`]).
    pub fresh: usize,
    /// Candidates probed this pass.
    pub probed: usize,
    /// Seen by the chain index (txids).
    pub seen: Vec<String>,
    /// Mined per the chain index (txids).
    pub mined: Vec<String>,
    /// Held or seen by a store, no chain-index answer (txids).
    pub held: Vec<String>,
    /// Nothing decisive (txids).
    pub inconclusive: Vec<String>,
    /// Absent from the chain index while the broadcaster holds it:
    /// `(txid, age in minutes)`.
    pub absent: Vec<(String, i64)>,
    /// The broadcaster's refusal with the clean absence of every voting
    /// chain index: the definitive absence, a retire root (txids).
    pub fatal: Vec<String>,
    /// The broadcaster's refusal with no clean absence at the chain indexes
    /// (one could not look, or none is configured): a hint, kept (txids).
    pub refusal_hints: Vec<String>,
    /// A broadcaster keeps it beside another transaction that spends the same
    /// coin, by its status now or its last word on record: never a root,
    /// under either value (txids).
    pub contended: Vec<String>,
    /// The definitive absence under `hold` of a payment no broadcaster
    /// took: a hold opened (on a dry run, one would be), no root (txids).
    pub refusal_held: Vec<String>,
    /// The definitive absence of a payment whose hold is open, under either
    /// value: skipped, no root (txids).
    pub held_open: Vec<String>,
    /// The poison retirements run (or, on a dry run, simulated), in order.
    pub retired: Vec<PoisonReport>,
    /// Retires refused because a transaction of the set may still be mined by
    /// a broadcaster's doing: `(origin, that transaction)` (rule 5).
    pub kept_announced: Vec<(String, String)>,
    /// The locked-input re-checks of this pass.
    pub locked: LockedInputReport,
}

#[allow(dead_code)] // the by-hand pass's report; the served loop prints its own
impl ReconcileBroadcastsReport {
    /// Transactions the retirements touched (retirable statuses).
    pub fn retired_txids(&self) -> Vec<String> {
        self.retired
            .iter()
            .filter(|r| r.outcome == PoisonOutcome::Retired)
            .flat_map(|r| r.retirable_txids())
            .collect()
    }

    /// Whether the pass did or found anything worth an info line.
    pub fn is_quiet(&self) -> bool {
        self.probed == 0
            && self.sse_events == 0
            && self.retired.is_empty()
            && self.locked.due == 0
            && self.candidates == 0
    }

    /// One line for the log.
    pub fn summary(&self, execute: bool) -> String {
        let retired: Vec<&PoisonReport> = self
            .retired
            .iter()
            .filter(|r| r.outcome == PoisonOutcome::Retired)
            .collect();
        let txs = self.retired_txids().len();
        let restored: u32 = retired.iter().map(|r| r.restored).sum();
        let restored_sats: i64 = retired.iter().map(|r| r.restored_sats).sum();
        let kept: u32 = retired.iter().map(|r| r.kept).sum();
        let invalidated: u32 = retired.iter().map(|r| r.invalidated).sum();
        let invalidated_sats: i64 = retired.iter().map(|r| r.invalidated_sats).sum();
        let internalized: usize = retired.iter().map(|r| r.internalized.len()).sum();
        let climbed: usize = retired.iter().map(|r| r.climbed.len()).sum();
        let alive = self
            .retired
            .iter()
            .filter(|r| r.outcome == PoisonOutcome::Alive)
            .count();
        let refused = self
            .retired
            .iter()
            .filter(|r| matches!(r.outcome, PoisonOutcome::Refused { .. }))
            .count();
        format!(
            "reconcile-broadcasts{}: sse_events={} candidates={} fresh={} probed={} chain_seen={} chain_mined={} held={} inconclusive={} absent={} fatal={} refusal_hints={} retired_roots={} retired_txs={} climbed={} restored={} ({} sats) kept_locked={} invalidated={} ({} sats) internalized={} alive={} refused={} kept_announced={} locked_due={} locked_restored={} ({} sats) locked_spent={} locked_unknown={}{}",
            if execute { "" } else { " (dry run)" },
            self.sse_events,
            self.candidates,
            self.fresh,
            self.probed,
            self.seen.len(),
            self.mined.len(),
            self.held.len(),
            self.inconclusive.len(),
            self.absent.len(),
            self.fatal.len(),
            self.refusal_hints.len(),
            retired.len(),
            txs,
            climbed,
            restored,
            restored_sats,
            kept,
            invalidated,
            invalidated_sats,
            internalized,
            alive,
            refused,
            self.kept_announced.len(),
            self.locked.due,
            self.locked.restored,
            self.locked.restored_sats,
            self.locked.spent,
            self.locked.unknown,
            self.holds_counts(),
        )
    }

    /// The holds' counts for [`Self::summary`], only when a hold was opened
    /// or found open: ` refusal_held=N held_open=M`.
    fn holds_counts(&self) -> String {
        if self.refusal_held.is_empty() && self.held_open.is_empty() {
            return String::new();
        }
        format!(
            " refusal_held={} held_open={}",
            self.refusal_held.len(),
            self.held_open.len()
        )
    }
}

/// Whether a candidate of `age_minutes` needs a probe this pass, given its
/// memory rows. Rule 1 of the module docs: past `absence_minutes` only fresh
/// chain-index evidence (`chain|seen` within [`BROADCAST_SEEN_STALE_SECS`])
/// or `chain|mined` exempts it; before that any fresh network-evidence row
/// does. A `chain|mined` row exempts forever.
pub fn needs_probe(
    age_minutes: i64,
    absence_minutes: i64,
    records: &[BroadcastSeenRecord],
    now: DateTime<Utc>,
) -> bool {
    let fresh =
        |r: &BroadcastSeenRecord| (now - r.seen_at).num_seconds() <= BROADCAST_SEEN_STALE_SECS;
    let chain_mined = records.iter().any(|r| {
        r.provider == BROADCAST_PROVIDER_CHAIN && r.ladder_status() == Some(BroadcastStatus::Mined)
    });
    if chain_mined {
        return false;
    }
    if age_minutes >= absence_minutes {
        !records.iter().any(|r| {
            r.provider == BROADCAST_PROVIDER_CHAIN
                && r.ladder_status() == Some(BroadcastStatus::Seen)
                && fresh(r)
        })
    } else {
        !records
            .iter()
            .any(|r| r.ladder_status().is_some_and(|s| s.is_network_evidence()) && fresh(r))
    }
}

/// One pass by hand (`reconcile-broadcasts`): SSE drain, probes, poison
/// retirements, locked-input re-checks. See the module docs.
///
/// Break-glass (Rule 28, C1): this is the one caller left that asks the
/// chain indexes whether the network has a transaction, and it runs when an
/// operator runs it. The served loop does not ([`run_served_pass`]).
pub async fn run_pass(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    verifier: &BroadcastVerifier,
    opts: &ReconcileOptions,
) -> Result<ReconcileBroadcastsReport> {
    let mut report = ReconcileBroadcastsReport::default();
    if opts.execute {
        crate::refusal_hold::beaten::open(storage, Utc::now().timestamp()).await?;
        crate::retire_guard::judge_by_the_setting(storage, opts.refused_coins).await?;
    }

    // 1. Verdicts pushed by Arcade.
    if let Some(sse) = &opts.sse {
        let (events, fatal) = drain_sse(storage, sse).await;
        report.sse_events = events;
        report.sse_fatal = fatal;
    }

    // 2. Probes.
    let candidates = select_candidates(storage, opts.max_age_hours).await?;
    report.candidates = candidates.len();
    let txids: Vec<String> = candidates.iter().map(|c| c.txid.clone()).collect();
    let records = storage.broadcast_records(None, &txids).await?;
    let now = Utc::now();
    let mut to_probe: Vec<(String, i64)> = Vec::new();
    let mut roots: Vec<(String, &'static str)> = Vec::new();
    for candidate in &candidates {
        // A broadcaster's `rejected` row is a hint, never a retire root:
        // the probe below decides, as for every candidate.
        let mine: Vec<BroadcastSeenRecord> = records
            .iter()
            .filter(|r| r.txid == candidate.txid)
            .cloned()
            .collect();
        let age = candidate.age_minutes(now);
        if !needs_probe(age, opts.absence_minutes, &mine, now) {
            report.fresh += 1;
            continue;
        }
        to_probe.push((candidate.txid.clone(), age));
    }
    for (index, (txid, age)) in to_probe.iter().take(opts.max_probes).enumerate() {
        if index > 0 {
            tokio::time::sleep(PROBE_PACE).await;
        }
        report.probed += 1;
        let presence = verifier.verify_report(txid).await;
        // The broadcaster's (or a peer node's) word is that provider's
        // evidence: good for its reduced sends, recorded under its name.
        if let Some(evidence) = presence.evidence {
            if !matches!(presence.chain_index, ChainIndexAnswer::Present(_)) {
                credit_provider(storage, txid, evidence, presence.evidence_provider).await;
            }
        }
        match classify(&presence) {
            Probe::Chain(evidence) => {
                credit_chain(storage, txid, evidence, presence.chain_index_by).await;
                match evidence {
                    NetworkEvidence::Seen => report.seen.push(txid.clone()),
                    NetworkEvidence::Mined => report.mined.push(txid.clone()),
                }
            }
            Probe::Fatal => {
                report.fatal.push(txid.clone());
                match at_the_absence(storage, services, txid, opts, false).await? {
                    Absence::Open => report.held_open.push(txid.clone()),
                    Absence::Held => report.refusal_held.push(txid.clone()),
                    Absence::Kept => report.contended.push(txid.clone()),
                    Absence::Retire => {
                        roots.push((txid.clone(), crate::refusal_hold::ABSENCE_REASON));
                    }
                }
            }
            Probe::Contended => {
                report.contended.push(txid.clone());
                match at_the_absence(storage, services, txid, opts, true).await? {
                    Absence::Open => report.held_open.push(txid.clone()),
                    Absence::Held => report.refusal_held.push(txid.clone()),
                    // A broadcaster took it, or no hold is opened: kept.
                    Absence::Kept | Absence::Retire => {}
                }
            }
            Probe::Refused => report.refusal_hints.push(txid.clone()),
            Probe::Absent => {
                // The broadcaster holds or has seen it: a broadcaster took
                // it, so the absence is named and never a retire (rule 5).
                note_absence(storage, txid, *age, opts.absence_minutes).await;
                report.absent.push((txid.clone(), *age));
            }
            Probe::Held => report.held.push(txid.clone()),
            Probe::Inconclusive => report.inconclusive.push(txid.clone()),
        }
    }

    // 3. Poisoned chains: this pass's verdicts plus whatever earlier
    // verdicts (SSE, webhook, cleanup) left half done.
    for root in crate::store::locked::sweep_roots(storage.pool()).await? {
        if !roots.iter().any(|(t, _)| t == &root) {
            roots.push((root, "failed transaction with unproven descendants"));
        }
    }
    // The pass's own setting is what its retires are judged by.
    let tick = TickOptions {
        refused_coins: opts.refused_coins,
        ..opts.tick.clone()
    };
    let act = RetireAct {
        execute: opts.execute,
        absence_minutes: opts.absence_minutes,
        tick: &tick,
    };
    let mut covered: HashSet<String> = HashSet::new();
    for (root, reason) in roots {
        if covered.contains(&root) {
            continue;
        }
        let guarded = retire_never_announced(storage, services, &root, &act).await?;
        for part in guarded.parts() {
            match part {
                Guarded::Ran(poison) => {
                    log_poison(&poison, reason, opts.execute);
                    cover(&mut covered, &poison);
                    report.retired.push(poison);
                }
                Guarded::Kept { members, taken, .. } => {
                    covered.extend(members);
                    report.kept_announced.push((root.clone(), taken));
                }
                Guarded::Unanswered(why) => log_unanswered(&root, &why),
                Guarded::Parted { .. } => {}
            }
        }
    }

    // 4. Kept-locked inputs.
    let (most, coins) = (opts.max_locked_checks, opts.refused_coins);
    report.locked = recheck_locked(storage, services, most, (opts.execute, coins)).await?;

    Ok(report)
}

/// What place 1 does on the definitive absence of a candidate.
enum Absence {
    /// Its hold is open (either value): skipped, never a root.
    Open,
    /// Held now (`hold`): never a root.
    Held,
    /// A retire root, as before the hold (`release`, or a payment a
    /// broadcaster took, whose retire the guard refuses).
    Retire,
    /// A broadcaster keeps it beside another: never a root.
    Kept,
}

/// Place 1's read before a root is pushed: an open hold is never retired,
/// under either value; under `hold` a payment no broadcaster took is held;
/// one the broadcaster asked `contends` is never a root.
async fn at_the_absence(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    txid: &str,
    opts: &ReconcileOptions,
    contends: bool,
) -> Result<Absence> {
    if crate::refusal_hold::is_held(storage.pool(), txid).await? {
        return Ok(Absence::Open);
    }
    let holding = crate::refusal_hold::Holding::new(
        opts.refused_coins,
        crate::refusal_hold::Road::ReconcileBroadcasts,
    );
    if crate::retire_guard::broadcaster_took(storage.pool(), txid).await? {
        return Ok(Absence::Retire);
    }
    let now = Utc::now().timestamp();
    let proof = Some((services, &opts.tick));
    let at = if contends {
        crate::refusal_hold::hold_contended(storage, txid, holding, opts.execute, now, proof).await
    } else {
        crate::refusal_hold::hold_on_absence(storage, txid, holding, opts.execute, now, proof).await
    };
    Ok(match at? {
        crate::refusal_hold::AtAbsence::Kept => Absence::Kept,
        crate::refusal_hold::AtAbsence::Held => Absence::Held,
        crate::refusal_hold::AtAbsence::Open => Absence::Open,
        crate::refusal_hold::AtAbsence::Retire => Absence::Retire,
    })
}

/// The poisoned-chain sweep and the locked-input re-checks alone (no SSE,
/// no probes): the daemon's ticker and `cleanup-abandoned` call it after
/// their own verdicts.
pub struct SweepReport {
    /// The poison retirements run.
    pub poison: Vec<PoisonReport>,
    /// Retires refused because a transaction of the set may still be mined by
    /// a broadcaster's doing: `(origin, that transaction)` (rule 5).
    pub kept_announced: Vec<(String, String)>,
    /// The locked-input re-checks.
    pub locked: LockedInputReport,
}

/// See [`SweepReport`]. `absence_minutes` is `BROADCAST_ABSENCE_MINUTES`
/// (default [`DEFAULT_ABSENCE_MINUTES`]) and `tick` the tracker's options,
/// whose spend depth says when a competitor's proof ends a set. A payment found beaten is held
/// before anything is retired or re-checked
/// ([`crate::refusal_hold::beaten::open`]).
pub async fn run_sweep(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    execute: bool,
    (absence_minutes, tick): (i64, &TickOptions),
) -> Result<SweepReport> {
    let act = RetireAct {
        execute,
        absence_minutes,
        tick,
    };
    if execute {
        crate::refusal_hold::beaten::open(storage, Utc::now().timestamp()).await?;
        crate::retire_guard::judge_by_the_setting(storage, tick.refused_coins).await?;
        crate::respend::settle_proven(storage).await?;
    }
    let mut poison = Vec::new();
    let mut kept_announced = Vec::new();
    let mut covered: HashSet<String> = HashSet::new();
    // A broadcaster's `rejected` memory row chooses no root here: the sweep
    // reads no chain index, so it holds no definitive absence, and one
    // broadcaster's refusal is a hint, kept on record.
    for root in crate::store::locked::sweep_roots(storage.pool()).await? {
        if covered.contains(&root) {
            continue;
        }
        let guarded = retire_never_announced(storage, services, &root, &act).await?;
        for part in guarded.parts() {
            match part {
                Guarded::Ran(report) => {
                    log_poison(&report, "sweep", execute);
                    cover(&mut covered, &report);
                    poison.push(report);
                }
                Guarded::Kept { members, taken, .. } => {
                    covered.extend(members);
                    kept_announced.push((root.clone(), taken));
                }
                Guarded::Unanswered(why) => log_unanswered(&root, &why),
                Guarded::Parted { .. } => {}
            }
        }
    }
    let act = (execute, tick.refused_coins);
    let locked = recheck_locked(storage, services, DEFAULT_MAX_LOCKED_CHECKS, act).await?;
    Ok(SweepReport {
        poison,
        kept_announced,
        locked,
    })
}

/// The library's re-check of the coins failed payments keep locked, the one
/// place it is run. It frees a coin a chain index calls unspent, and asks
/// nothing of the payment that spends it nor of what is built on it: where one
/// of those may still be mined ([`locked_coins_kept_by`](crate::retire_guard::locked_coins_kept_by)),
/// its coins are not due yet, and one that nothing else would end is held where
/// an index calls such a coin unspent, for there it keeps it from its owner.
/// Put off for longer than passes are apart, so the library's own re-check,
/// which its un-fail pass ends with, finds none of them due either. A dry run
/// puts nothing off: what is due is reported, and freed by no one.
async fn recheck_locked(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    limit: usize,
    (execute, coins): (bool, crate::config::RefusedPaymentCoins),
) -> Result<LockedInputReport> {
    if execute {
        storage.adopt_locked_inputs().await?;
        crate::retire_guard::judge_by_the_setting(storage, coins).await?;
        let (now, mut unheld) = (Utc::now().timestamp(), Vec::new());
        for payment in crate::store::locked::due_soon(storage.pool()).await? {
            let kept = crate::retire_guard::locked_coins_kept_by(storage, &payment).await?;
            if let Some((by, why)) = kept {
                tracing::info!(txid = %payment, kept = %by, "its coins stay locked: {}", why.why());
                if crate::retire_guard::needs_a_hold(storage, &by).await? {
                    unheld.push((payment, by));
                } else {
                    crate::store::locked::put_off(storage, &payment).await?;
                }
            }
        }
        if !unheld.is_empty() {
            // Held where a coin would be freed now, and nowhere else: the
            // library says which, and writes nothing.
            let asked = door::recheck_coins(storage, services, limit, false).await?;
            for (payment, by) in unheld {
                let mut coins = asked.checks.iter().filter(|one| one.locked_by == payment);
                if coins
                    .clone()
                    .any(|one| one.verdict == LockedInputVerdict::Restored)
                {
                    crate::retire_guard::hold_the_keeper(storage, &by, now).await?;
                }
                match coins.next() {
                    Some(_) => crate::store::locked::put_off_again(storage, &payment).await?,
                    None => crate::store::locked::put_off(storage, &payment).await?,
                }
            }
        }
    }
    Box::pin(door::recheck_coins(storage, services, limit, execute)).await
}

/// What [`retire_never_announced`] did.
pub(crate) enum Guarded {
    /// The toolbox's retire ran (a dry run when not executing); its report.
    Ran(PoisonReport),
    /// Nothing written: `taken`, of the set, may still be mined by a
    /// broadcaster's doing, and `why`. `members` are no roots of this pass any
    /// more: the set, where only the network's word ends `taken`; the origin
    /// alone, where `taken` ends on its own and each is asked for itself.
    Kept {
        members: Vec<String>,
        taken: String,
        why: MayBeMined,
    },
    /// Nothing written: a status source did not answer for a transaction of
    /// the set, or holds one as an orphan. Which, in words. Asked again at
    /// the next pass.
    Unanswered(String),
    /// What is built on a payment beaten at the depth went (one report for
    /// each such payment), and the rest of the set was judged without it.
    Parted {
        ended: Vec<PoisonReport>,
        rest: Box<Guarded>,
    },
}

impl Guarded {
    /// Each thing that was done, in order: never [`Guarded::Parted`].
    pub(crate) fn parts(self) -> Vec<Guarded> {
        match self {
            Self::Parted { ended, rest } => {
                let ended = ended.into_iter().map(Self::Ran);
                ended.chain(rest.parts()).collect()
            }
            one => vec![one],
        }
    }
}

/// The transactions `report` speaks of are not roots of this pass any more.
fn cover(covered: &mut HashSet<String>, report: &PoisonReport) {
    covered.insert(report.origin.clone());
    covered.extend(report.climbed.iter().cloned());
    covered.extend(report.chain.iter().map(|tx| tx.txid.clone()));
}

/// How a retire is run.
pub(crate) struct RetireAct<'a> {
    /// Written, or only reported.
    pub(crate) execute: bool,
    /// `BROADCAST_ABSENCE_MINUTES`.
    pub(crate) absence_minutes: i64,
    /// The tracker's options: how deep a competitor's proof ends a set.
    pub(crate) tick: &'a TickOptions,
}

/// One root whose sources did not all answer: the pass goes on to the next.
fn log_unanswered(root: &str, why: &str) {
    tracing::warn!(
        marker = "retire_status_source_unanswered",
        root = %root,
        "not retired, asked again next pass: {why}"
    );
}

/// The status sources whose latest answer since `since` was no answer, by
/// name; empty where the services keep no call history.
fn silent_sources(services: &dyn WalletServices, since: DateTime<Utc>) -> Vec<String> {
    let history = services.get_services_call_history(false);
    let mut silent: Vec<String> = history
        .get_status_for_txids
        .into_iter()
        .flat_map(|asked| asked.history_by_provider)
        .filter(|(_, provider)| {
            provider
                .calls
                .first()
                .is_some_and(|call| call.when >= since && !call.success)
        })
        .map(|(name, _)| name)
        .collect();
    silent.sort();
    silent
}

/// The toolbox's poisoned-chain retire from `origin`, refused when a
/// broadcaster took any transaction it would write `failed` (rule 5).
///
/// The set is learned from a dry run first (the climb, the root and every
/// unproven descendant; the root's alive check runs and writes nothing but
/// the chain-evidence row it always writes); each of its retirable members
/// is then asked of [`crate::retire_guard::broadcaster_took`]. Only a set
/// no broadcaster took or contends is retired whole, from the root the dry run
/// found; when the dry run says that the set does not go, its report is the
/// answer and the next pass judges again. What is built on a payment
/// beaten at the depth goes all the same ([`Guarded::Parted`]): it can never
/// be mined.
///
/// The library retires nothing while a status source has not answered: its
/// service fault is [`Guarded::Unanswered`] here, naming the source, so it
/// never ends a pass over other roots. Any other fault is returned.
pub(crate) async fn retire_never_announced(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    origin: &str,
    act: &RetireAct<'_>,
) -> Result<Guarded> {
    let since = Utc::now();
    match Box::pin(guarded_retire(storage, services, origin, act)).await {
        Ok(done) => Ok(done),
        Err(e) => match unanswered(services, since, &e) {
            Some(why) => Ok(Guarded::Unanswered(why)),
            None => Err(e),
        },
    }
}

/// The words of a retire's service fault: the sources that did not answer
/// since `since`, then the library's own. `None` for any other fault.
pub(crate) fn unanswered(
    services: &dyn WalletServices,
    since: DateTime<Utc>,
    e: &anyhow::Error,
) -> Option<String> {
    let Some(bsv_wallet_toolbox::Error::ServiceError(words)) = e.downcast_ref() else {
        return None;
    };
    let silent = silent_sources(services, since);
    Some(if silent.is_empty() {
        words.clone()
    } else {
        format!("{} did not answer; {words}", silent.join(", "))
    })
}

async fn guarded_retire(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    origin: &str,
    act: &RetireAct<'_>,
) -> Result<Guarded> {
    let &RetireAct {
        execute,
        absence_minutes,
        ..
    } = act;
    if execute {
        // One recorded beaten since a road last looked is held before it is judged.
        crate::refusal_hold::beaten::open(storage, Utc::now().timestamp()).await?;
    }
    let word = crate::store::refusal_hold::tx_status(storage.pool(), origin).await?;
    let live = word.as_deref() != Some("failed");
    // `release-held` makes a trial run of a held one, and refuses a post in
    // flight in words of its own.
    let stands = match execute {
        true => crate::retire_guard::root_stands(storage, origin).await?,
        false => None,
    };
    if let Some(why) = stands {
        tracing::warn!(origin = %origin, "retire refused: {}", why.why());
        return Ok(Guarded::Kept {
            members: vec![origin.to_string()],
            taken: origin.to_string(),
            why,
        });
    }
    let mut dry = door::set_from(storage, services, origin, absence_minutes).await?;
    // The root, the climb (each a descendant of the root) and the
    // descendants: every transaction of the set that is still retirable.
    let mut members = dry.retirable_txids();
    // Failed already and may still be mined: nothing to retire, and it keeps
    // what it is built on.
    let mut held = ended_kept_above(storage, &dry.root).await?;
    let retired = dry.outcome == PoisonOutcome::Retired;
    let mut ended = Vec::new();
    // Each root is asked for itself: the origin, whose silence a road under
    // `release` judged (`release-held`, on a trial run, has asked all of it),
    // and the one that the climb found, which nothing has judged.
    let named = |root: &str| {
        let root = root.to_string();
        move |why| (root, why)
    };
    let own_word = match execute {
        true => root_kept(storage, origin, live && under_release(act.tick)).await?,
        false => None,
    };
    let own_word = own_word.map(named(origin));
    let climbed_to = match dry.root == origin {
        true => None,
        false => root_kept(storage, &dry.root, false).await?,
    };
    let mut climbed_to = climbed_to.map(named(&dry.root));
    if execute && climbed_to.is_none() && dry.root != origin {
        // The origin, held as beaten, is retired under its hold and may be
        // mined all the same: what it is built on is not ended for it.
        let held = crate::refusal_hold::is_held(storage.pool(), origin).await?;
        let why = match held {
            true => crate::retire_guard::may_be_mined(storage, origin).await?,
            false => None,
        };
        climbed_to = why.map(named(origin));
    }
    if !retired
        || own_word.is_some()
        || climbed_to.is_some()
        || crate::retire_guard::objection(storage, origin, &[&members[..], &held].concat())
            .await?
            .is_some()
    {
        // The whole set does not go. What is built on a payment beaten at the
        // depth can never be mined, whatever a broadcaster says of it: it goes
        // alone, and the guard is asked of the others.
        let mut roots: Vec<String> = Vec::new();
        for (member, root) in built_on_beaten(storage, services, &members, act.tick).await? {
            members.retain(|one| *one != member);
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
        for (member, _) in built_on_beaten(storage, services, &held, act.tick).await? {
            held.retain(|one| *one != member);
        }
        members.extend(held);
        let mut kept = match retired {
            true => {
                let above = crate::retire_guard::objection(storage, origin, &members).await?;
                above.or_else(|| own_word.clone()).or(climbed_to)
            }
            false => None,
        };
        if kept.is_some() || !retired {
            for root in &roots {
                if !execute {
                    ended.push(door::set_of(storage, services, root).await?);
                } else if let Ok(went) =
                    door::retire_set(storage, services, root, "invalid", None).await?
                {
                    ended.push(went);
                }
            }
        }
        let waits = match &kept {
            Some((_, why)) if why.ends_on_its_own() => true,
            // One that failed already, which the climb came to, is ended by nothing
            // here, and would wait for the newest as that one for it.
            Some((taken, _)) if *taken != origin => {
                let word = crate::store::refusal_hold::tx_status(storage.pool(), taken).await?;
                word.as_deref() == Some("failed")
                    && (*taken == dry.root || dry.climbed.contains(taken))
            }
            _ => false,
        };
        if waits && !dry.climbed.is_empty() {
            // The climb brought in payments that wait for their own end: the
            // newest goes first, by what is built on it alone.
            let own = door::set_of(storage, services, origin).await?;
            kept = match own.outcome {
                PoisonOutcome::Retired => {
                    let mut asked = own.retirable_txids();
                    asked.extend(ended_kept_above(storage, &own.root).await?);
                    let above = crate::retire_guard::objection(storage, origin, &asked).await?;
                    own_word.or(above)
                }
                _ => None,
            };
            if kept.is_none() {
                dry = own;
            }
        }
        if let Some((taken, why)) = kept {
            tracing::warn!(
                origin = %origin,
                root = %dry.root,
                taken = %taken,
                "retire refused: {}",
                why.why()
            );
            if execute {
                let now = Utc::now().timestamp();
                crate::retire_guard::hold_the_keeper(storage, &taken, now).await?;
            }
            if why.ends_on_its_own() {
                members.clear();
            }
            members.push(origin.to_string());
            return Ok(parted(
                ended,
                Guarded::Kept {
                    members,
                    taken,
                    why,
                },
            ));
        }
    }
    if !execute || dry.outcome != PoisonOutcome::Retired {
        // Anything but "the set goes" ends this pass here: the real run asks
        // again, and a changed answer would retire a set nobody judged.
        if execute && dry.outcome == PoisonOutcome::Alive {
            raise_seen_root(storage, &dry.root).await?;
        }
        return Ok(parted(ended, Guarded::Ran(dry)));
    }
    let judged = (live && under_release(act.tick)).then_some(origin);
    let ran = match retire_judged(storage, services, dry, judged).await? {
        Ok(ran) => ran,
        // An earlier failed payment keeps a coin of the set: nothing of it ends.
        Err((taken, why)) => {
            if why.ends_on_its_own() {
                members.clear();
            }
            members.push(origin.to_string());
            let kept = Guarded::Kept {
                members,
                taken,
                why,
            };
            return Ok(parted(ended, kept));
        }
    };
    Ok(parted(ended, Guarded::Ran(ran)))
}

/// Whether the setting lets a road end a payment found absent that nobody
/// answered of: that road judged its silence.
fn under_release(tick: &TickOptions) -> bool {
    tick.refused_coins == crate::config::RefusedPaymentCoins::Release
}

/// The library's real retire of the set the dry run `dry` named and the guard
/// judged in this pass, the one place it is made: only when `dry` says that
/// the set goes (else `dry` is the answer), and from the root that was judged,
/// with no second climb: a parent gone absent since would bring in a set
/// nobody judged. `judged` is the one whose silence the road judged. `Err` where an earlier failed payment keeps a coin of the set
/// ([`door::beside`]): nothing is written.
pub(crate) async fn retire_judged(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    dry: PoisonReport,
    judged: Option<&str>,
) -> Result<std::result::Result<PoisonReport, door::Beside>> {
    if dry.outcome != PoisonOutcome::Retired {
        return Ok(Ok(dry));
    }
    // A root that failed before: what goes is built on it, and what its request says
    // of who has it is no less so. The retire writes that word itself, so no moment
    // reads without it.
    let word = crate::store::refusal_hold::tx_status(storage.pool(), &dry.root).await?;
    let said = match word.as_deref() {
        Some("failed") => crate::retire_guard::who_has_it(storage.pool(), &dry.root).await?,
        _ => None,
    };
    let left = said.as_deref().unwrap_or("invalid");
    let mut ran = match door::retire_set(storage, services, &dry.root, left, judged).await? {
        Ok(ran) => ran,
        Err(kept) => return Ok(Err(kept)),
    };
    log_unjudged(&dry, &ran);
    ran.origin = dry.origin;
    ran.climbed = dry.climbed;
    Ok(Ok(ran))
}

/// The real run derives its set again, so a payment built on a member since the
/// dry run goes with it unjudged: each is an error in the log, by name.
fn log_unjudged(dry: &PoisonReport, ran: &PoisonReport) {
    if !ran.executed {
        return;
    }
    let judged: HashSet<(i64, &str)> = dry
        .chain
        .iter()
        .map(|tx| (tx.transaction_id, tx.txid.as_str()))
        .collect();
    let retired = ran.chain.iter().filter(|tx| tx.is_retirable());
    for tx in retired.filter(|tx| !judged.contains(&(tx.transaction_id, tx.txid.as_str()))) {
        tracing::error!(
            marker = "retired_without_judgment",
            txid = %tx.txid,
            transaction_id = tx.transaction_id,
            root = %ran.root,
            "retired with a set it joined after the guard had judged it: a broadcaster may have taken it"
        );
    }
}

/// What the library's real run writes of a root the status source holds, and
/// its dry run does not: the request asks for its proof from now on, and a
/// standing transaction reads as taken. It is written here because the real
/// run could retire instead. The history's counts go as the library's own
/// `history_when_taken!` takes them: the two statements are those of the
/// alive branch of its `retire_poisoned_chain` (`poisoned_chain.rs`), and a
/// test holds them to it word by word.
///
/// The tracker's tick does not write this (it keeps its word on its own rows),
/// nor do the monitor's status, review and un-fail passes for a failed root (the
/// last looks at one again an hour after its last write): a test runs each.
async fn raise_seen_root(storage: &StorageSqlx, root: &str) -> Result<()> {
    let now = Utc::now();
    let mut write = storage.write_tx().await?;
    sqlx::query(
        "UPDATE proven_tx_reqs SET status = 'unmined', updated_at = ?, history = \
           CASE WHEN status NOT IN ('unmined', 'unknown', 'callback', 'unconfirmed') \
                     AND json_valid(history) \
                THEN json_remove(history, '$.offers', '$.reasks', '$.lastTake') \
                ELSE history END \
         WHERE txid = ? AND status IN \
           ('unsent', 'sending', 'unknown', 'callback', 'unconfirmed', 'invalid')",
    )
    .bind(now)
    .bind(root)
    .execute(&mut *write)
    .await?;
    sqlx::query(
        "UPDATE transactions SET status = 'unproven', updated_at = ? \
         WHERE txid = ? AND status IN ('sending', 'unproven')",
    )
    .bind(now)
    .bind(root)
    .execute(&mut *write)
    .await?;
    write.commit().await?;
    Ok(())
}

/// `rest`, with what went apart from it when anything did.
fn parted(ended: Vec<PoisonReport>, rest: Guarded) -> Guarded {
    if ended.is_empty() {
        return rest;
    }
    Guarded::Parted {
        ended,
        rest: Box::new(rest),
    }
}

/// Those of `members` built, at any distance, on a failed payment of ours
/// whose competitor stands at the spend depth now, each with that payment (its
/// nearest): by the checked proof the payment's row keeps
/// ([`crate::competitor_depth`]). One whose row could not be read is not known
/// to be beaten.
async fn built_on_beaten(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    members: &[String],
    tick: &TickOptions,
) -> Result<Vec<(String, String)>> {
    let mut above = Vec::new();
    for member in members {
        let failed = crate::store::competitors::failed_ancestors(storage.pool(), member).await?;
        above.extend((!failed.is_empty()).then(|| (member.clone(), failed)));
    }
    if above.is_empty() {
        return Ok(Vec::new());
    }
    let now = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
    let mut judge = crate::competitor_depth::Judge::begin(storage, services, tick, now).await?;
    let mut judged: HashMap<String, bool> = HashMap::new();
    let mut built = Vec::new();
    for (member, failed) in above {
        for payment in failed {
            let beaten = match judged.get(&payment) {
                Some(beaten) => *beaten,
                None => {
                    let read = judge.kept_at_depth(&payment).await;
                    let beaten = read.unwrap_or_else(|e| {
                        tracing::warn!(
                            marker = "beaten_not_judged",
                            txid = %payment,
                            error = %e,
                            "whether another transaction beat this payment could not be read: what is built on it is kept"
                        );
                        false
                    });
                    judged.insert(payment.clone(), beaten);
                    beaten
                }
            };
            if beaten {
                built.push((member, payment));
                break;
            }
        }
    }
    Ok(built)
}

/// What one pass of the served loop did.
pub struct ServedPassReport {
    /// Arcade SSE status frames applied.
    pub sse_events: u64,
    /// The pull of the header service's feed before the tick, when this
    /// process reads the feed (`daemon`); `None` under `serve`.
    pub feed: Option<crate::chain_feed::PullReport>,
    /// The tracker's pass.
    pub tracker: TickReport,
    /// The poisoned-chain sweep and the locked-input re-checks.
    pub sweep: SweepReport,
    /// The spend guard's holds and releases (`spend_guard`).
    pub guard: crate::spend_guard::GuardReport,
    /// The refusal holds' close step ([`crate::refusal_hold::close_ended`]).
    pub holds: crate::refusal_hold::CloseReport,
    /// Holds opened since the loop's previous pass (the served loop counts
    /// them; a pass run alone counts none).
    pub holds_opened: usize,
}

impl ServedPassReport {
    /// Nothing happened this pass (a refusal hold the close step ended is
    /// something).
    pub fn is_quiet(&self) -> bool {
        self.sse_events == 0
            && self.holds.ended.is_empty()
            && self.holds_opened == 0
            && self.feed.as_ref().is_none_or(|f| f.delivered == 0)
            && self.tracker.is_quiet()
            && self.sweep.poison.is_empty()
            && self.sweep.kept_announced.is_empty()
            && self.sweep.locked.due == 0
            && self.guard.is_quiet()
    }

    /// One line.
    pub fn summary(&self) -> String {
        let feed = match &self.feed {
            Some(f) => format!(
                "feed: {} page(s) read, {} event(s) delivered; ",
                f.pages, f.delivered
            ),
            None => String::new(),
        };
        format!(
            "served pass: {} sse event(s); {feed}{}; {} poison retirement(s), {} kept (may still be mined); locked inputs: {} due, {} restored, {} spent, {} unknown; spend guard: {} held, {} released{}",
            self.sse_events,
            self.tracker.summary(),
            self.sweep.poison.len(),
            self.sweep.kept_announced.len(),
            self.sweep.locked.due,
            self.sweep.locked.restored,
            self.sweep.locked.spent,
            self.sweep.locked.unknown,
            self.guard.held.len(),
            self.guard.released.len(),
            self.holds.clause(self.holds_opened),
        )
    }
}

/// One pass of the served loop (E3, the rulings of 2026-10-09): the SSE
/// drain, the pull of the header service's feed, the tracker's pass, the
/// refusal holds' close step, the sweep.
///
/// The close step ([`crate::refusal_hold::close_ended`]) ends an open hold
/// on its payment's proof (the store's `completed`, or the tracker's checked
/// `mined` word: `mined(h)`, our header at `h` carrying the stored path's
/// root, not suspect, at the spend depth) or a competitor's checked proof,
/// and logs a held payment failed by another road; a store with no hold
/// record reads none and creates none. When the holds still open hold a
/// quarter or more of the default basket the pass logs
/// `refusal_holds_share` at error ([`crate::refusal_hold::alarm_at_share`]).
///
/// The pull (#618): with a puller (`daemon`), one page read of the feed
/// from the stored cursor before the tick, more only while the page says
/// `hasMore` (at most [`crate::chain_feed::PAGE_CAP`], within
/// [`crate::chain_feed::pull_bound`] of the interval), so an event the
/// header service wrote since the last pass has moved its rows before the
/// tick reads them. A pull that fails is that pass's alone: the tick runs
/// and the next pass reads again from the stored cursor. Without one
/// (`serve`) no feed is read.
///
/// The ring (the stack's keeper, H5 as amended by #809): the tick keeps its
/// ring of tips at every pass, and rereads by it the mined rows whose block
/// was replaced. The events were delivered before it, so it finds none that a
/// live feed told; what it finds is a replacement whose event has not come.
///
/// No chain index is asked here. The pass used to ask WhatsOnChain and
/// Bitails about every unproven transaction each minute; the answer it
/// waited for was "mined", and that is a proof. The proof arrives pushed
/// (the Arcade webhook, the SSE drain below) or is asked for by the
/// tracker, one named transaction at a time, when a hint disagrees or its
/// age is due (`tracker_host::tick`). A failed transaction with unproven
/// descendants is still swept, and kept-locked inputs are still
/// re-checked; a broadcaster's `rejected` memory row is a hint and retires
/// nothing here.
///
/// What is no longer routine: retiring a transaction because the chain
/// indexes do not know it. That reading is `reconcile-broadcasts`, by hand
/// ([`run_pass`]); the tracker's pass names every transaction that has
/// been asked for a proof and has none.
pub async fn run_served_pass<C: bsv_tracker::Clock>(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    clock: &C,
    tracker: &TickOptions,
    sse: Option<&ArcadeSse>,
    feed: Option<&mut crate::chain_feed::FeedPuller>,
    absence_minutes: i64,
) -> Result<ServedPassReport> {
    let sse_events = match sse {
        Some(sse) => drain_sse(storage, sse).await.0,
        None => 0,
    };
    let feed = match feed {
        Some(feed) => Some(feed.pull(storage, services, clock, tracker).await),
        None => None,
    };
    let tick = crate::tracker_host::tick(storage, services, clock, tracker).await?;
    let holds = close_holds(storage, services, clock, tracker).await;
    let sweep = Box::pin(run_sweep(
        storage,
        services,
        true,
        (absence_minutes, tracker),
    ))
    .await?;
    let guard = crate::spend_guard::run(storage).await?;
    door::on_offer::after_a_road(storage).await;
    Ok(ServedPassReport {
        sse_events,
        feed,
        tracker: tick,
        sweep,
        guard,
        holds,
        holds_opened: 0,
    })
}

/// The refusal holds' close step on a served pass, after the tracker's
/// tick, then the error line at the share: a step that fails is that
/// pass's alone, logged at warn, and the sweep runs; the report keeps the
/// ends the step made before its fault, and the next pass reads every open
/// hold again.
async fn close_holds<C: bsv_tracker::Clock>(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    clock: &C,
    tracker: &TickOptions,
) -> crate::refusal_hold::CloseReport {
    let now = i64::try_from(clock.now()).unwrap_or(i64::MAX);
    let mut report = crate::refusal_hold::CloseReport::default();
    if let Err(e) =
        crate::refusal_hold::close_into(storage, services, tracker, now, &mut report).await
    {
        tracing::warn!(error = %e, "refusal holds: the close step failed this pass");
        return report;
    }
    if let Err(e) = crate::refusal_hold::alarm_at_share(storage, &report, now).await {
        tracing::warn!(error = %e, "refusal holds: the default basket's sum was not read this pass");
    }
    report
}

/// Spawn the served loop: one pass every `BROADCAST_RECONCILE_INTERVAL_SECS`
/// (default 60), one summary line per pass; with `BROADCAST_RECONCILE=0`
/// the refusal holds' close step alone at that interval
/// ([`close_step_alone`]). Under `serve` the pass drains the wallet's
/// Arcade SSE stream when it has one.
pub fn spawn_serve_loop(
    wallet: std::sync::Arc<ServedWallet>,
    config: &crate::config::Config,
    db_path: &str,
) -> tokio::task::JoinHandle<()> {
    let sse = arcade_sse_for(&config.services, config.chain(), db_path);
    spawn_served_loop(wallet, config, sse, None, false)
}

/// The served loop with the SSE stream named by the caller: `daemon` passes
/// none, its monitor holds Arcade's stream. `feed`: the caller reads the
/// header service's chain-event feed, and each pass pulls it before its
/// tick ([`run_served_pass`]). With the pass off the caller pulls the
/// feed at use instead ([`crate::chain_feed::FeedAtUse`]). `monitor_runs`: the caller runs the
/// toolbox's monitor, whose reorg and review tasks follow a `stale` episode
/// up at the broadcasters, so the pass does not ([`TickOptions::monitor_runs`]).
/// With the pass off (`BROADCAST_RECONCILE=0`) the same task runs the
/// refusal holds' close step alone at the same interval
/// ([`close_step_alone`]), so a hold whose payment is posted after the
/// operator's release is opened again in that mode too.
pub fn spawn_served_loop(
    wallet: std::sync::Arc<ServedWallet>,
    config: &crate::config::Config,
    sse: Option<ArcadeSse>,
    feed: Option<crate::chain_feed::FeedPuller>,
    monitor_runs: bool,
) -> tokio::task::JoinHandle<()> {
    let tracker = TickOptions {
        monitor_runs,
        ..TickOptions::from_config(config)
    };
    let interval_secs = config.reconcile.interval_secs;
    let mode = if config.reconcile.enabled {
        tracing::info!(
            interval_secs,
            tracker_age_secs = tracker.age_threshold,
            tracker_max_asks = tracker.max_asks,
            sse = sse.is_some(),
            feed_pulled = feed.is_some(),
            monitor_runs,
            "broadcast reconcile loop started"
        );
        LoopMode::Pass(Box::new(PassParts {
            sse,
            feed,
            absence_minutes: config.reconcile.absence_minutes,
        }))
    } else {
        tracing::info!("broadcast reconcile loop disabled (BROADCAST_RECONCILE=0)");
        LoopMode::HoldsAlone
    };
    tokio::spawn(async move {
        let (storage, services) = (wallet.storage(), wallet.services());
        let mut ticks = LoopTicks::new(storage, interval_secs).await;
        match mode {
            LoopMode::HoldsAlone => {
                close_step_alone(storage, services, &SystemClock, &tracker, &mut ticks).await;
            }
            LoopMode::Pass(parts) => pass_loop(&wallet, *parts, &tracker, &mut ticks).await,
        }
    })
}

/// The whole served pass at each of `ticks`' intervals, one summary line
/// a pass. Never returns.
async fn pass_loop(
    wallet: &ServedWallet,
    parts: PassParts,
    tracker: &TickOptions,
    ticks: &mut LoopTicks,
) {
    let (storage, services) = (wallet.storage(), wallet.services());
    let PassParts {
        sse,
        mut feed,
        absence_minutes,
    } = parts;
    loop {
        ticks.next().await;
        let pass = run_served_pass(
            storage,
            services,
            &SystemClock,
            tracker,
            sse.as_ref(),
            feed.as_mut(),
            absence_minutes,
        );
        match pass.await {
            Ok(mut report) => {
                report.holds_opened = ticks.opened(&report.holds);
                crate::tracker_host::record_accepted(storage, wallet, &mut report.tracker).await;
                log_pass(&report);
            }
            Err(e) => tracing::warn!(error = %e, "served pass failed"),
        }
    }
}

/// What the served loop runs at each interval: the whole pass, or, with
/// the pass off (`BROADCAST_RECONCILE=0`), the refusal holds' close step
/// alone.
enum LoopMode {
    /// The served pass ([`run_served_pass`]).
    Pass(Box<PassParts>),
    /// The close step alone ([`close_step_alone`]): no probe, no sweep, no
    /// feed page, no tracker tick.
    HoldsAlone,
}

/// What the whole pass reads beside the store and the services.
struct PassParts {
    /// The Arcade SSE stream the pass drains, under `serve`.
    sse: Option<ArcadeSse>,
    /// The chain-event feed the pass pulls before its tick.
    feed: Option<crate::chain_feed::FeedPuller>,
    /// `BROADCAST_ABSENCE_MINUTES`.
    absence_minutes: i64,
}

/// The served loop's interval and the holds the previous step read open.
pub(crate) struct LoopTicks {
    /// One tick every `BROADCAST_RECONCILE_INTERVAL_SECS`.
    interval: tokio::time::Interval,
    /// The holds a step counts opened: the record's open holds the
    /// previous step did not read (at the start, those open when the loop
    /// started).
    seen: HashSet<String>,
}

impl LoopTicks {
    /// The interval, its immediate tick taken (the server settles before
    /// the loop's work), and the holds open at the start.
    pub(crate) async fn new(storage: &StorageSqlx, interval_secs: u64) -> Self {
        let seen = open_hold_txids(storage).await;
        let mut interval = tokio::time::interval(Duration::from_secs(interval_secs));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await;
        Self { interval, seen }
    }

    /// Wait for the next interval.
    async fn next(&mut self) {
        self.interval.tick().await;
    }

    /// The holds `holds` read open that the previous step did not, and
    /// remember them for the next.
    fn opened(&mut self, holds: &crate::refusal_hold::CloseReport) -> usize {
        let opened = holds.opened_since(&self.seen);
        self.seen = holds.read_open.iter().cloned().collect();
        opened
    }
}

/// One summary line for a pass: at debug when quiet, else at info.
fn log_pass(report: &ServedPassReport) {
    if report.is_quiet() {
        tracing::debug!("{}", report.summary());
    } else {
        tracing::info!("{}", report.summary());
    }
}

/// With the served pass off (`BROADCAST_RECONCILE=0`): the refusal holds'
/// close step at each of `ticks`' intervals, and nothing else of the pass
/// (no tracker tick, no presence probe, no sweep, no spend guard, no feed
/// page). A hold the operator ended whose payment was posted after the
/// release is opened again here as on a pass. A step that changes nothing
/// and holds nothing logs nothing; a store without the record's tables
/// costs each step the tables' existence check alone. Never returns.
pub(crate) async fn close_step_alone<C: bsv_tracker::Clock>(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    clock: &C,
    tracker: &TickOptions,
    ticks: &mut LoopTicks,
) {
    loop {
        ticks.next().await;
        let holds = close_holds(storage, services, clock, tracker).await;
        let clause = holds.clause(ticks.opened(&holds));
        if !clause.is_empty() {
            tracing::info!("served pass off (BROADCAST_RECONCILE=0): the close step alone{clause}");
        }
    }
}

/// The txids of the record's open holds; none on a fault (the next pass
/// then counts every open hold opened).
async fn open_hold_txids(storage: &StorageSqlx) -> HashSet<String> {
    match crate::refusal_hold::open_holds(storage.pool()).await {
        Ok(holds) => holds.into_iter().map(|h| h.txid).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "refusal holds: the open holds were not read at the loop's start");
            HashSet::new()
        }
    }
}

/// What a probe report means to the reconciler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probe {
    /// The chain index holds it.
    Chain(NetworkEvidence),
    /// The broadcaster refuses it, or has no such transaction, and every
    /// voting chain index answered a clean 404: the verifier's definitive
    /// absence (`Rejected`).
    Fatal,
    /// The broadcaster refuses it, and no clean absence completes the
    /// refusal: a chain index could not look (a fault, a 429, a timeout) or
    /// none is configured. A hint, never a retire root.
    Refused,
    /// A broadcaster keeps it beside another transaction that spends the
    /// same coin: neither refused nor absent, never a retire root.
    Contended,
    /// The chain index answered 404 while the broadcaster holds or has seen
    /// it, and no peer node vouches for it.
    Absent,
    /// A store holds or has seen it and the chain index gave no answer.
    Held,
    /// Nothing decisive.
    Inconclusive,
}

pub(crate) fn classify(report: &PresenceReport) -> Probe {
    if let ChainIndexAnswer::Present(evidence) = report.chain_index {
        return Probe::Chain(evidence);
    }
    if report.verification == BroadcastVerification::Contended {
        return Probe::Contended;
    }
    // The verdict every road retires on: a negative of the broadcaster's own,
    // its refusal or its "no such transaction", with the clean absence of
    // every voting index.
    if report.verification == BroadcastVerification::Rejected {
        return Probe::Fatal;
    }
    // A chain index that could not be read is not an answer.
    if report.broadcaster_fatal {
        return Probe::Refused;
    }
    if report.network_absent {
        return Probe::Absent;
    }
    match report.verification {
        BroadcastVerification::Confirmed => Probe::Held,
        _ => Probe::Inconclusive,
    }
}

fn log_poison(poison: &PoisonReport, reason: &str, execute: bool) {
    match &poison.outcome {
        PoisonOutcome::Retired => {
            tracing::warn!(
                root = %poison.root,
                origin = %poison.origin,
                climbed = poison.climbed.len(),
                reason,
                txs = poison.chain.len(),
                restored = poison.restored,
                kept_locked = poison.kept,
                executed = poison.executed,
                "reconcile-broadcasts: poisoned chain {}",
                if execute { "retired" } else { "would be retired" }
            );
        }
        PoisonOutcome::Alive => {
            tracing::info!(root = %poison.root, origin = %poison.origin, reason, "reconcile-broadcasts: root is alive per the status service, kept");
        }
        PoisonOutcome::Refused { proven_txid } => {
            tracing::error!(root = %poison.root, proven = %proven_txid, reason, "reconcile-broadcasts: retire refused, a descendant is proven");
        }
        PoisonOutcome::NotFound => {}
    }
}

/// Record provider-level evidence for `txid` (a broadcaster's or a peer
/// node's word): the ladder row under that provider, and the same status
/// lift a push `SEEN_ON_NETWORK` performs.
async fn credit_provider(
    storage: &StorageSqlx,
    txid: &str,
    evidence: NetworkEvidence,
    provider: &'static str,
) {
    if let Err(e) = storage
        .mark_transaction_seen_on_network_by(txid, provider)
        .await
    {
        tracing::warn!(txid = %txid, error = %e, "could not record the provider's evidence");
    }
    if evidence == NetworkEvidence::Mined {
        if let Err(e) = storage
            .record_broadcast_status(txid, provider, BROADCAST_STATUS_MINED)
            .await
        {
            tracing::warn!(txid = %txid, error = %e, "could not record the provider's mined verdict");
        }
    }
    tracing::debug!(txid = %txid, ?evidence, provider, "provider evidence recorded");
}

/// Record chain evidence for `txid` and `chain|seen` for its unproven
/// parents (presence of the child on the chain index implies the parents
/// connected).
async fn credit_chain(
    storage: &StorageSqlx,
    txid: &str,
    evidence: NetworkEvidence,
    by: Option<&'static str>,
) {
    if let Err(e) = storage
        .mark_transaction_seen_on_network_by(txid, BROADCAST_PROVIDER_CHAIN)
        .await
    {
        tracing::warn!(txid = %txid, error = %e, "could not record the chain presence");
    }
    if evidence == NetworkEvidence::Mined {
        if let Err(e) = storage
            .record_broadcast_status(txid, BROADCAST_PROVIDER_CHAIN, BROADCAST_STATUS_MINED)
            .await
        {
            tracing::warn!(txid = %txid, error = %e, "could not record the mined evidence");
        }
    }
    match unproven_parents(storage, txid).await {
        Ok(parents) if !parents.is_empty() => {
            if let Err(e) = storage
                .sqlx_broadcast_memory()
                .record_broadcast_status_many(
                    BROADCAST_PROVIDER_CHAIN,
                    BROADCAST_STATUS_SEEN,
                    &parents,
                )
                .await
            {
                tracing::warn!(txid = %txid, error = %e, "could not credit the parents");
            }
            tracing::info!(
                txid = %txid,
                ?evidence,
                parents = parents.len(),
                chain_index = by.unwrap_or("unnamed"),
                "chain index has it: the transaction and its unproven parents connected"
            );
        }
        Ok(_) => {
            tracing::info!(
                txid = %txid,
                ?evidence,
                chain_index = by.unwrap_or("unnamed"),
                "chain index has it"
            );
        }
        Err(e) => tracing::warn!(txid = %txid, error = %e, "could not list the parents"),
    }
}

/// Note a chain-index absence: the `network|unknown` row (its `seen_at` is
/// the first observed absence, for diagnostics) and a log line with the
/// transaction's age against the threshold.
async fn note_absence(storage: &StorageSqlx, txid: &str, age_minutes: i64, threshold: i64) {
    if let Err(e) = storage
        .record_broadcast_status(txid, BROADCAST_PROVIDER_NETWORK, BROADCAST_STATUS_UNKNOWN)
        .await
    {
        tracing::warn!(txid = %txid, error = %e, "could not record the absence");
    }
    if age_minutes >= threshold {
        tracing::warn!(
            txid = %txid,
            age_minutes,
            threshold,
            "absent from the chain index past the threshold while the broadcaster holds it: a broadcaster took it, kept and re-asked"
        );
    } else {
        tracing::info!(
            txid = %txid,
            age_minutes,
            threshold,
            "absent from the chain index (the broadcaster holds it); kept, a broadcaster took it"
        );
    }
}

/// Parse a timestamp the way the wallet database writes them: RFC 3339
/// (the toolbox binds `DateTime<Utc>`) or SQLite's `CURRENT_TIMESTAMP`.
fn parse_db_timestamp(text: &str) -> DateTime<Utc> {
    let text = text.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
        return dt.with_timezone(&Utc);
    }
    for format in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(text, format) {
            return Utc.from_utc_datetime(&naive);
        }
    }
    Utc.timestamp_opt(0, 0).single().unwrap_or_default()
}

/// `unproven` transactions (and `sending` ones of ours older than ten
/// minutes), oldest first, optionally limited to the last `max_age_hours`. A
/// received payment that reads `sending` is held: the wallet library goes on
/// sending it and ends it itself, days later, so no absence ends it here.
async fn select_candidates(
    storage: &StorageSqlx,
    max_age_hours: Option<i64>,
) -> Result<Vec<Candidate>> {
    let modifier = max_age_hours.map(|h| format!("-{} hours", h.max(0)));
    let rows = sqlx::query(
        "SELECT txid, CAST(created_at AS TEXT) AS created_at FROM transactions \
         WHERE txid IS NOT NULL \
           AND (status = 'unproven' \
                OR (status = 'sending' AND is_outgoing <> 0 \
                    AND datetime(created_at) <= datetime('now', '-600 seconds'))) \
           AND (? IS NULL OR datetime(created_at) >= datetime('now', ?)) \
         ORDER BY datetime(created_at) ASC, transaction_id ASC",
    )
    .bind(&modifier)
    .bind(&modifier)
    .fetch_all(storage.pool())
    .await?;
    let mut seen = HashSet::new();
    Ok(rows
        .iter()
        .filter_map(|r| {
            let txid: String = r.get("txid");
            let created_at: String = r.get("created_at");
            seen.insert(txid.clone()).then(|| Candidate {
                txid,
                created_at: parse_db_timestamp(&created_at),
            })
        })
        .collect())
}

/// Unproven parents of `txid` in this wallet: the transactions whose
/// outputs it spends.
async fn unproven_parents(storage: &StorageSqlx, txid: &str) -> Result<Vec<String>> {
    let rows = sqlx::query(
        "SELECT DISTINCT t.txid FROM outputs o \
         JOIN transactions t ON o.transaction_id = t.transaction_id \
         WHERE o.spent_by = (SELECT transaction_id FROM transactions WHERE txid = ? LIMIT 1) \
           AND t.status IN ('unproven', 'sending') AND t.txid IS NOT NULL",
    )
    .bind(txid)
    .fetch_all(storage.pool())
    .await?;
    Ok(rows.iter().map(|r| r.get::<String, _>("txid")).collect())
}

/// Drain the wallet's Arcade SSE stream once: connect, apply every status
/// frame the replay delivers, stop when the stream idles or the budget is
/// spent. Returns `(events applied, fatal txids)`.
async fn drain_sse(storage: &StorageSqlx, sse: &ArcadeSse) -> (u64, Vec<String>) {
    let mut client = match ArcadeSseClient::new(&sse.url, &sse.token) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "arcade SSE client could not be built");
            return (0, Vec::new());
        }
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel::<ArcadeStatusEvent>(256);
    let stream = tokio::spawn(async move { client.stream_once(tx).await });
    let deadline = tokio::time::Instant::now() + SSE_BUDGET;
    let trigger = AtomicBool::new(false);
    let mut applied = 0u64;
    let mut fatal = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(SSE_IDLE.min(remaining), rx.recv()).await {
            Ok(Some(ev)) => {
                match ArcadeEventsTask::<StorageSqlx>::apply_event(storage, &ev, &trigger).await {
                    Ok(updated) => {
                        applied += 1;
                        tracing::debug!(txid = %ev.txid, status = %ev.tx_status, updated, "arcade SSE status");
                    }
                    Err(e) => {
                        tracing::warn!(txid = %ev.txid, status = %ev.tx_status, error = %e, "arcade SSE status not applied");
                    }
                }
                if ev.tx_status == statuses::MINED {
                    if let Err(e) = storage
                        .record_broadcast_status(
                            &ev.txid,
                            PROVIDER_ARCADE_V2,
                            BROADCAST_STATUS_MINED,
                        )
                        .await
                    {
                        tracing::warn!(txid = %ev.txid, error = %e, "could not record the mined verdict");
                    }
                }
                if bsv_wallet_toolbox::is_fatal_status(&ev.tx_status) {
                    fatal.push(ev.txid.clone());
                }
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }
    stream.abort();
    (applied, fatal)
}

#[cfg(test)]
mod judged_set_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::Router;
    use bsv_wallet_toolbox::services::mock::MockWalletServices;
    use bsv_wallet_toolbox::WalletStorageWriter;
    use bsv_wallet_toolbox::WriteOne;
    use std::net::SocketAddr;

    /// A refusal on the broadcaster's own stream is a hint for the pass that
    /// follows: it ends no payment.
    #[tokio::test]
    async fn a_refusal_on_the_stream_ends_no_payment() {
        crate::test_support::seal_network();
        let store = storage_with_chain().await;
        let txid = crate::test_support::fixture_txid(0x5e);
        crate::test_support::seed_arc_requests(&store, std::slice::from_ref(&txid)).await;
        let raw = crate::test_support::fixture_raw(&txid);
        crate::test_support::seed_arc_transaction(&store, &txid, &raw).await;
        let word = format!(
            "id: 1\nevent: status\ndata: {{\"txid\":\"{txid}\",\"txStatus\":\"REJECTED\"}}\n\n"
        );
        let app = Router::new().route("/events", get(move || async move { word }));
        let (url, server) = crate::test_support::serve_router(app).await;
        let sse = ArcadeSse {
            url,
            token: "t".to_string(),
        };

        let (applied, fatal) = drain_sse(&store, &sse).await;

        server.abort();
        assert_eq!((applied, fatal), (1, vec![txid.clone()]));
        let word: String = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
            .bind(&txid)
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_ne!(word, "failed");
    }

    fn rec(txid: &str, provider: &str, status: &str, age_secs: i64) -> BroadcastSeenRecord {
        BroadcastSeenRecord {
            txid: txid.to_string(),
            provider: provider.to_string(),
            status: status.to_string(),
            seen_at: Utc::now() - chrono::Duration::seconds(age_secs),
        }
    }

    #[test]
    fn a_probe_report_classifies_in_evidence_order() {
        let mut r = PresenceReport::from_verification(BroadcastVerification::Confirmed);
        assert_eq!(classify(&r), Probe::Held);
        r.evidence = Some(NetworkEvidence::Seen);
        r.evidence_provider = PROVIDER_ARCADE_V2;
        assert_eq!(
            classify(&r),
            Probe::Held,
            "a broadcaster's seen without a chain answer is held"
        );
        r.network_absent = true;
        r.chain_index = ChainIndexAnswer::Absent;
        assert_eq!(
            classify(&r),
            Probe::Absent,
            "seen by the broadcaster, absent from the chain index"
        );
        r.broadcaster_fatal = true;
        assert_eq!(
            classify(&r),
            Probe::Refused,
            "a refusal beside a holding store is no definitive absence"
        );
        r.verification = BroadcastVerification::Rejected;
        assert_eq!(classify(&r), Probe::Fatal);
        r.chain_index = ChainIndexAnswer::Present(NetworkEvidence::Seen);
        assert_eq!(classify(&r), Probe::Chain(NetworkEvidence::Seen));
        let i = PresenceReport::from_verification(BroadcastVerification::Inconclusive);
        assert_eq!(classify(&i), Probe::Inconclusive);
        let mut rejected = PresenceReport::from_verification(BroadcastVerification::Rejected);
        rejected.broadcaster_absent = true;
        rejected.chain_index = ChainIndexAnswer::Absent;
        rejected.network_absent = true;
        assert_eq!(
            classify(&rejected),
            Probe::Fatal,
            "a broadcaster that has no such transaction holds nothing of it"
        );
    }

    /// The broadcaster's refusal is a retire root only with the clean
    /// absence of every voting chain index (the verifier's `Rejected`): a
    /// chain index that could not look leaves the refusal a hint.
    #[test]
    fn a_broadcasters_refusal_without_a_clean_absence_is_not_fatal() {
        let mut faulted = PresenceReport::from_verification(BroadcastVerification::Inconclusive);
        faulted.broadcaster_fatal = true;
        assert_eq!(faulted.chain_index, ChainIndexAnswer::Unknown);
        assert_ne!(classify(&faulted), Probe::Fatal);
        let mut absent = PresenceReport::from_verification(BroadcastVerification::Rejected);
        absent.broadcaster_fatal = true;
        absent.chain_index = ChainIndexAnswer::Absent;
        absent.network_absent = true;
        assert_eq!(classify(&absent), Probe::Fatal);
    }

    #[test]
    fn only_chain_evidence_exempts_an_old_transaction_from_a_probe() {
        let t = crate::test_support::fixture_txid(0xaa);
        let now = Utc::now();
        let arcade_seen = vec![rec(&t, PROVIDER_ARCADE_V2, BROADCAST_STATUS_SEEN, 5)];
        let chain_seen = vec![rec(&t, BROADCAST_PROVIDER_CHAIN, BROADCAST_STATUS_SEEN, 5)];
        let chain_stale = vec![rec(
            &t,
            BROADCAST_PROVIDER_CHAIN,
            BROADCAST_STATUS_SEEN,
            1_000,
        )];
        let chain_mined = vec![rec(
            &t,
            BROADCAST_PROVIDER_CHAIN,
            BROADCAST_STATUS_MINED,
            90_000,
        )];
        let network_seen = vec![rec(
            &t,
            BROADCAST_PROVIDER_NETWORK,
            BROADCAST_STATUS_SEEN,
            5,
        )];
        // Old (past the threshold): the broadcaster's word does not count.
        assert!(needs_probe(31, 30, &arcade_seen, now));
        assert!(needs_probe(31, 30, &network_seen, now));
        assert!(!needs_probe(31, 30, &chain_seen, now));
        assert!(needs_probe(31, 30, &chain_stale, now));
        assert!(
            !needs_probe(31, 30, &chain_mined, now),
            "mined exempts forever"
        );
        assert!(needs_probe(31, 30, &[], now));
        // Young: any fresh network evidence is provisionally trusted.
        assert!(!needs_probe(5, 30, &arcade_seen, now));
        assert!(!needs_probe(5, 30, &network_seen, now));
        assert!(needs_probe(5, 30, &[], now));
        assert!(needs_probe(5, 30, &chain_stale, now));
    }

    #[tokio::test]
    async fn a_broadcaster_status_refreshed_every_pass_never_becomes_chain_evidence() {
        // The serve loop drains Arcade's SSE stream every minute, and every
        // SEEN frame refreshes the broadcaster's row (`seen_at` = now). For
        // a transaction past the absence threshold that refresh must never
        // exempt it from the chain-index probe, however many passes repeat
        // it (2026-09-03, fleet w2).
        let (storage, _user_id, _basket) = wallet_storage().await;
        let t = crate::test_support::fixture_txid(0xab);
        for pass in 0..5 {
            storage
                .mark_transaction_seen_on_network_by(&t, PROVIDER_ARCADE_V2)
                .await
                .unwrap();
            storage.mark_transaction_seen_on_network(&t).await.unwrap();
            let records = storage
                .broadcast_records(None, std::slice::from_ref(&t))
                .await
                .unwrap();
            assert_eq!(records.len(), 2, "arcade and network rows, pass {}", pass);
            assert!(
                records
                    .iter()
                    .all(|r| (Utc::now() - r.seen_at).num_seconds() < 5),
                "every row refreshed to now on pass {}",
                pass
            );
            assert!(
                needs_probe(31, 30, &records, Utc::now()),
                "past the threshold the refreshed rows still do not exempt it (pass {})",
                pass
            );
            assert!(
                !needs_probe(5, 30, &records, Utc::now()),
                "a young transaction is provisionally trusted on them"
            );
        }
        // Only the chain index's own row exempts it.
        credit_chain(&storage, &t, NetworkEvidence::Seen, Some("whatsonchain")).await;
        let records = storage
            .broadcast_records(None, std::slice::from_ref(&t))
            .await
            .unwrap();
        assert!(!needs_probe(31, 30, &records, Utc::now()));
    }

    #[test]
    fn options_read_the_env_knobs_with_defaults() {
        let command = ReconcileOptions::for_command(
            false,
            7,
            DEFAULT_ABSENCE_MINUTES,
            None,
            RefusedPaymentCoins::Hold,
        );
        assert!(!command.execute);
        assert_eq!(command.max_probes, 7);
        assert_eq!(command.max_age_hours, None);
        assert!(command.absence_minutes >= 1);
        assert!(command.max_locked_checks >= 7);
    }

    #[test]
    fn the_summary_is_one_line() {
        let report = ReconcileBroadcastsReport::default();
        let line = report.summary(false);
        assert!(line.starts_with("reconcile-broadcasts (dry run):"));
        assert!(!line.contains('\n'));
        assert!(report.retired_txids().is_empty());
        assert!(report.is_quiet());
    }

    #[test]
    fn db_timestamps_parse_in_both_forms() {
        let iso = parse_db_timestamp("2026-09-02T23:12:00.123456+00:00");
        let sqlite = parse_db_timestamp("2026-09-02 23:12:00");
        assert_eq!(iso.timestamp(), sqlite.timestamp());
        assert_eq!(parse_db_timestamp("nonsense").timestamp(), 0);
    }

    /// A migrated wallet's store with one user and its default basket.
    pub(super) async fn wallet_storage() -> (StorageSqlx, i64, i64) {
        let storage = crate::test_support::file_store().await;
        storage
            .migrate("reconcile-tests", &("02".to_string() + &"ab".repeat(32)))
            .await
            .unwrap();
        storage.make_available().await.unwrap();
        let (user, _) = storage
            .find_or_insert_user(&("02".to_string() + &"cd".repeat(32)))
            .await
            .unwrap();
        let basket = storage
            .find_or_create_default_basket(user.user_id)
            .await
            .unwrap()
            .basket_id;
        (storage, user.user_id, basket)
    }

    pub(super) async fn insert_tx(
        storage: &StorageSqlx,
        user_id: i64,
        txid: &str,
        status: &str,
        created_at: &str,
    ) -> i64 {
        sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
             VALUES (?, ?, ?, 1, 0, 1, 0, 'd', ?, ?, ?, ?)",
        )
        .bind(user_id)
        .bind(status)
        .bind(&txid[..6])
        .bind(txid)
        .bind(crate::test_support::fixture_raw(txid))
        .bind(created_at)
        .bind(Utc::now())
        .write_on(storage)
        .await
        .unwrap()
        .last_insert_rowid()
    }

    pub(super) async fn insert_output(
        storage: &StorageSqlx,
        user_id: i64,
        basket: i64,
        tx_row: i64,
        txid: &str,
        spendable: bool,
        spent_by: Option<i64>,
    ) -> i64 {
        let lock = hex::decode("76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac").unwrap();
        let now = Utc::now();
        sqlx::query(
            "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, spent_by, provided_by, purpose, output_description, created_at, updated_at) \
             VALUES (?, ?, ?, 0, 1000, ?, ?, 'P2PKH', ?, 1, ?, 'storage', 'change', 'c', ?, ?)",
        )
        .bind(user_id)
        .bind(tx_row)
        .bind(basket)
        .bind(&lock)
        .bind(txid)
        .bind(spendable as i64)
        .bind(spent_by)
        .bind(now)
        .bind(now)
        .write_on(storage)
        .await
        .unwrap()
        .last_insert_rowid()
    }

    async fn storage_with_chain() -> StorageSqlx {
        let (storage, user_id, basket) = wallet_storage().await;
        let now = Utc::now();
        let mut ids = Vec::new();
        for (txid, status, created) in [
            (
                crate::test_support::fixture_txid(0xaa),
                "failed",
                "2020-01-01T00:00:00+00:00".to_string(),
            ),
            (
                crate::test_support::fixture_txid(0xbb),
                "unproven",
                "2020-01-02T00:00:00+00:00".to_string(),
            ),
            (
                crate::test_support::fixture_txid(0xcc),
                "sending",
                "2020-01-03 00:00:00".to_string(),
            ),
            (
                crate::test_support::fixture_txid(0xdd),
                "unproven",
                now.to_rfc3339(),
            ),
        ] {
            ids.push(insert_tx(&storage, user_id, &txid, status, &created).await);
        }
        // aa (failed) -> bb (unproven) -> dd (unproven); cc alone.
        for (tx_row, txid, spent_by) in [
            (
                ids[0],
                crate::test_support::fixture_txid(0xaa),
                Some(ids[1]),
            ),
            (
                ids[1],
                crate::test_support::fixture_txid(0xbb),
                Some(ids[3]),
            ),
            (ids[3], crate::test_support::fixture_txid(0xdd), None),
        ] {
            insert_output(
                &storage,
                user_id,
                basket,
                tx_row,
                &txid,
                spent_by.is_none(),
                spent_by,
            )
            .await;
        }
        storage
    }

    /// A held payment someone paid us is no candidate for the absence probe,
    /// however old: the wallet library is still sending it. Taken, it is one.
    #[tokio::test]
    async fn a_held_received_payment_is_no_candidate() {
        let (storage, user, _) = wallet_storage().await;
        let old = "2020-01-01T00:00:00+00:00";
        let (theirs, ours) = (
            crate::test_support::fixture_txid(0xe1),
            crate::test_support::fixture_txid(0xe2),
        );
        for (txid, status, made) in [(&theirs, "sending", 0), (&ours, "sending", 1)] {
            let row = insert_tx(&storage, user, txid, status, old).await;
            sqlx::query("UPDATE transactions SET is_outgoing = ? WHERE transaction_id = ?")
                .bind(made)
                .bind(row)
                .write_on(&storage)
                .await
                .unwrap();
        }
        let listed = |all: Vec<Candidate>| all.into_iter().map(|c| c.txid).collect::<Vec<_>>();
        let held = select_candidates(&storage, None).await.unwrap();
        assert_eq!(listed(held), vec![ours.clone()]);
        sqlx::query("UPDATE transactions SET status = 'unproven' WHERE is_outgoing = 0")
            .write_on(&storage)
            .await
            .unwrap();
        let taken = select_candidates(&storage, None).await.unwrap();
        assert_eq!(listed(taken), vec![theirs, ours]);
    }

    #[tokio::test]
    async fn candidates_parents_and_sweep_roots_come_from_the_wallet_graph() {
        let storage = storage_with_chain().await;
        let all = select_candidates(&storage, None).await.unwrap();
        let txids: Vec<String> = all.iter().map(|c| c.txid.clone()).collect();
        assert_eq!(
            txids,
            vec![
                crate::test_support::fixture_txid(0xbb),
                crate::test_support::fixture_txid(0xcc),
                crate::test_support::fixture_txid(0xdd)
            ],
            "unproven and stale sending, oldest first"
        );
        assert!(all[0].age_minutes(Utc::now()) > 60 * 24 * 365);
        assert_eq!(all[2].age_minutes(Utc::now()), 0);
        let recent = select_candidates(&storage, Some(24)).await.unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].txid, crate::test_support::fixture_txid(0xdd));

        let parents = unproven_parents(&storage, &crate::test_support::fixture_txid(0xdd))
            .await
            .unwrap();
        assert_eq!(parents, vec![crate::test_support::fixture_txid(0xbb)]);
        assert!(
            unproven_parents(&storage, &crate::test_support::fixture_txid(0xbb))
                .await
                .unwrap()
                .is_empty(),
            "a failed parent is not credited"
        );

        let roots = crate::store::locked::sweep_roots(storage.pool())
            .await
            .unwrap();
        assert_eq!(
            roots,
            vec![crate::test_support::fixture_txid(0xaa)],
            "failed with unproven children"
        );

        storage
            .record_broadcast_status(
                &crate::test_support::fixture_txid(0xcc),
                "ArcadeV2",
                "rejected",
            )
            .await
            .unwrap();
        assert_eq!(
            crate::store::locked::sweep_roots(storage.pool())
                .await
                .unwrap(),
            vec![crate::test_support::fixture_txid(0xaa)],
            "a broadcaster's rejected row chooses no root"
        );
    }

    #[tokio::test]
    async fn an_absence_note_keeps_its_first_observation() {
        let storage = storage_with_chain().await;
        let txid = crate::test_support::fixture_txid(0xbb);
        note_absence(&storage, &txid, 5, 30).await;
        let first = storage
            .broadcast_status_of(&txid, BROADCAST_PROVIDER_NETWORK)
            .await
            .unwrap()
            .expect("row")
            .seen_at;
        sqlx::query(
            "UPDATE broadcast_seen SET seen_at = datetime('now', '-31 minutes') WHERE txid = ?",
        )
        .bind(&txid)
        .write_on(&storage)
        .await
        .unwrap();
        note_absence(&storage, &txid, 40, 30).await;
        let again = storage
            .broadcast_status_of(&txid, BROADCAST_PROVIDER_NETWORK)
            .await
            .unwrap()
            .expect("row");
        assert_eq!(again.status, BROADCAST_STATUS_UNKNOWN);
        assert!(
            again.seen_at < first,
            "the backdated first observation stands"
        );
    }

    /// A local mock answering every status path with `code` and `body`.
    async fn mock_server(code: StatusCode, body: &'static str) -> String {
        let handler = move |uri: axum::http::Uri| async move {
            let body = crate::test_support::named(body, uri.path());
            let mut resp = axum::response::Response::new(axum::body::Body::from(body));
            *resp.status_mut() = code;
            resp.headers_mut().insert(
                reqwest::header::CONTENT_TYPE.as_str(),
                "application/json".parse().unwrap(),
            );
            resp
        };
        let app = Router::new()
            .route("/tx/{txid}", get(handler))
            .route("/v1/tx/{txid}", get(handler))
            .route("/tx/hash/{txid}", get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.ok();
        });
        format!("http://{}", addr)
    }

    pub(super) async fn tx_status(storage: &StorageSqlx, txid: &str) -> String {
        sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
            .bind(txid)
            .fetch_one(storage.pool())
            .await
            .unwrap()
    }

    pub(super) async fn output_state(storage: &StorageSqlx, id: i64) -> (i64, Option<i64>) {
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
            .bind(id)
            .fetch_one(storage.pool())
            .await
            .unwrap()
    }

    /// E3 (the rulings of 2026-10-09): the served pass asks no chain index.
    /// What it waits for is "mined", and that is a proof. An unproven
    /// transaction 31 minutes old, the broadcaster saying SEEN. Red at the
    /// base: the pass asked the chain index about it (`/tx/hash/{txid}`).
    #[tokio::test]
    async fn the_served_pass_asks_for_a_proof_and_never_a_chain_index() {
        use bsv_sdk::transaction::MerklePath;
        use bsv_wallet_toolbox::services::mock::MockResponse;
        use bsv_wallet_toolbox::services::{BlockHeader, GetMerklePathResult};
        let (storage, user_id, _basket) = wallet_storage().await;
        let txid = crate::test_support::fixture_txid(0xa1);
        let old = (Utc::now() - chrono::Duration::minutes(31)).to_rfc3339();
        insert_tx(&storage, user_id, &txid, "unproven", &old).await;
        storage
            .record_broadcast_status(&txid, PROVIDER_ARCADE_V2, BROADCAST_STATUS_SEEN)
            .await
            .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(MockResponse::Success(GetMerklePathResult {
                name: Some("Services".to_string()),
                merkle_path: Some(
                    MerklePath::from_coinbase_txid(txid.parse().unwrap(), 900)
                        .to_hex()
                        .unwrap(),
                ),
                header: None,
                error: None,
                notes: vec![],
            }))
            .build();
        services.set_header_for_height(BlockHeader {
            version: 1,
            previous_hash: crate::test_support::fixture_txid(0x00),
            merkle_root: txid.clone(),
            time: 1_700_000_000,
            bits: 0x1d00_ffff,
            nonce: 0,
            hash: String::new(),
            height: 900,
        });

        struct At(u64);
        impl bsv_tracker::Clock for At {
            fn now(&self) -> u64 {
                self.0
            }
        }
        let opts = TickOptions::default();
        let now = Utc::now().timestamp() as u64;
        let report = run_served_pass(
            &storage,
            &services,
            &At(now),
            &opts,
            None,
            None,
            DEFAULT_ABSENCE_MINUTES,
        )
        .await
        .unwrap();
        // The broadcaster's SEEN is 31 minutes of silence old at most by
        // the next pass: the age asks for the proof, once, by name.
        assert!(report.tracker.mined.is_empty(), "{:?}", report.tracker);
        let report = run_served_pass(
            &storage,
            &services,
            &At(now + 601),
            &opts,
            None,
            None,
            DEFAULT_ABSENCE_MINUTES,
        )
        .await
        .unwrap();
        assert_eq!(report.tracker.mined, vec![txid.clone()]);
        assert_eq!(services.call_count("get_merkle_path"), 1);
        assert_eq!(
            crate::tracker_host::stored_word(&storage, &txid)
                .await
                .unwrap()
                .map(|w| (w.0, w.1)),
            Some(("mined".to_string(), Some(900)))
        );

        // And the loop holds no chain index to ask: no verifier, no probe.
        let source = include_str!("broadcast_reconcile.rs");
        let from = source.find("pub async fn run_served_pass").unwrap();
        let to = source.find("/// What a probe report means").unwrap();
        let served = &source[from..to];
        for word in ["BroadcastVerifier", "verify_report", "run_pass("] {
            assert!(!served.contains(word), "the served loop names `{word}`");
        }
    }

    /// THE live shape (2026-09-02, w0): the broadcaster still says
    /// SEEN_MULTIPLE_NODES, the chain index says 404. G (on chain) -> X
    /// (unproven, 31 min old) -> C (unproven, 31 min old); Y (unproven, just
    /// created) on its own. Until 0.7.2 X and C retired as phantoms and G's
    /// coin came back. The broadcaster holding them is their acceptance, so
    /// (rule 5) every absence is named and nothing is retired: they stay,
    /// re-asked, until a proof, a node verdict or a competitor's checked
    /// proof.
    #[tokio::test]
    async fn a_seen_but_absent_transaction_past_the_threshold_is_named_and_kept() {
        let (storage, user_id, basket) = wallet_storage().await;
        let old = (Utc::now() - chrono::Duration::minutes(31)).to_rfc3339();
        let g = insert_tx(
            &storage,
            user_id,
            &crate::test_support::fixture_txid(0x11),
            "completed",
            &old,
        )
        .await;
        let x = insert_tx(
            &storage,
            user_id,
            &crate::test_support::fixture_txid(0x22),
            "unproven",
            &old,
        )
        .await;
        let c = insert_tx(
            &storage,
            user_id,
            &crate::test_support::fixture_txid(0x33),
            "unproven",
            &old,
        )
        .await;
        let _y = insert_tx(
            &storage,
            user_id,
            &crate::test_support::fixture_txid(0x44),
            "unproven",
            &Utc::now().to_rfc3339(),
        )
        .await;
        let g0 = insert_output(
            &storage,
            user_id,
            basket,
            g,
            &crate::test_support::fixture_txid(0x11),
            false,
            Some(x),
        )
        .await;
        let x0 = insert_output(
            &storage,
            user_id,
            basket,
            x,
            &crate::test_support::fixture_txid(0x22),
            false,
            Some(c),
        )
        .await;
        let c0 = insert_output(
            &storage,
            user_id,
            basket,
            c,
            &crate::test_support::fixture_txid(0x33),
            true,
            None,
        )
        .await;
        // The SSE drain of an earlier pass left the broadcaster's word.
        storage
            .record_broadcast_status(
                &crate::test_support::fixture_txid(0x22),
                PROVIDER_ARCADE_V2,
                BROADCAST_STATUS_SEEN,
            )
            .await
            .unwrap();

        let broadcaster = mock_server(
            StatusCode::OK,
            r#"{"txid":"x","txStatus":"SEEN_MULTIPLE_NODES"}"#,
        )
        .await;
        let chain = mock_server(
            StatusCode::NOT_FOUND,
            r#"{"error":"transaction not found"}"#,
        )
        .await;
        let verifier = BroadcastVerifier::explicit(true, &broadcaster, Some(&chain));
        // The status service knows nothing (not alive); the UTXO lookup
        // vouches for G's coin.
        let services = MockWalletServices::new();
        let opts = ReconcileOptions {
            execute: true,
            max_probes: 20,
            max_age_hours: None,
            absence_minutes: 30,
            max_locked_checks: 20,
            sse: None,
            refused_coins: RefusedPaymentCoins::Release,
            tick: TickOptions::default(),
        };

        let report = run_pass(&storage, &services, &verifier, &opts)
            .await
            .unwrap();
        assert_eq!(report.candidates, 3);
        assert_eq!(
            report.fresh, 0,
            "a broadcaster's seen exempts nothing past the threshold"
        );
        assert_eq!(report.probed, 3);
        assert_eq!(report.absent.len(), 3, "every absence is named");
        assert!(report.seen.is_empty() && report.fatal.is_empty());
        assert!(
            report
                .retired
                .iter()
                .all(|r| r.outcome != PoisonOutcome::Retired),
            "{:?}",
            report.retired
        );
        assert_eq!(
            tx_status(&storage, &crate::test_support::fixture_txid(0x22)).await,
            "unproven"
        );
        assert_eq!(
            tx_status(&storage, &crate::test_support::fixture_txid(0x33)).await,
            "unproven"
        );
        assert_eq!(
            tx_status(&storage, &crate::test_support::fixture_txid(0x44)).await,
            "unproven"
        );
        assert_eq!(
            output_state(&storage, g0).await,
            (0, Some(x)),
            "G's coin stays locked by X"
        );
        assert_eq!(output_state(&storage, x0).await, (0, Some(c)));
        assert_eq!(output_state(&storage, c0).await.0, 1);
        // Y's absence is noted, nothing more.
        let y_row = storage
            .broadcast_status_of(
                &crate::test_support::fixture_txid(0x44),
                BROADCAST_PROVIDER_NETWORK,
            )
            .await
            .unwrap()
            .expect("absence row");
        assert_eq!(y_row.status, BROADCAST_STATUS_UNKNOWN);
        assert!(!report.summary(true).contains('\n'));

        // The next pass: the same three, named again, nothing retired.
        let again = run_pass(&storage, &services, &verifier, &opts)
            .await
            .unwrap();
        assert_eq!(again.candidates, 3);
        assert!(again
            .retired
            .iter()
            .all(|r| r.outcome != PoisonOutcome::Retired));
    }

    /// The climb through the reconciler: the verdict lands on the child,
    /// the retire starts at its unproven parent. Neither was taken by a
    /// broadcaster (both `sending`, no accepting word recorded): the
    /// broadcaster calls the child REJECTED and the chain index has neither,
    /// so the host may retire the set (rule 5).
    #[tokio::test]
    async fn a_refused_child_no_broadcaster_took_retires_from_its_parent() {
        let (storage, user_id, basket) = wallet_storage().await;
        let older = (Utc::now() - chrono::Duration::minutes(50)).to_rfc3339();
        let old = (Utc::now() - chrono::Duration::minutes(45)).to_rfc3339();
        let g = insert_tx(
            &storage,
            user_id,
            &crate::test_support::fixture_txid(0x11),
            "completed",
            &older,
        )
        .await;
        // C is the older row, so the one probe of this pass is C's.
        let c = insert_tx(
            &storage,
            user_id,
            &crate::test_support::fixture_txid(0x33),
            "sending",
            &older,
        )
        .await;
        let p = insert_tx(
            &storage,
            user_id,
            &crate::test_support::fixture_txid(0x22),
            "sending",
            &old,
        )
        .await;
        let g0 = insert_output(
            &storage,
            user_id,
            basket,
            g,
            &crate::test_support::fixture_txid(0x11),
            false,
            Some(p),
        )
        .await;
        let _p0 = insert_output(
            &storage,
            user_id,
            basket,
            p,
            &crate::test_support::fixture_txid(0x22),
            false,
            Some(c),
        )
        .await;
        let _c0 = insert_output(
            &storage,
            user_id,
            basket,
            c,
            &crate::test_support::fixture_txid(0x33),
            true,
            None,
        )
        .await;
        let broadcaster =
            mock_server(StatusCode::OK, r#"{"txid":"x","txStatus":"REJECTED"}"#).await;
        let chain = mock_server(
            StatusCode::NOT_FOUND,
            r#"{"error":"transaction not found"}"#,
        )
        .await;
        let verifier = BroadcastVerifier::explicit(true, &broadcaster, Some(&chain));
        let services = MockWalletServices::new();
        let opts = ReconcileOptions {
            execute: true,
            max_probes: 1,
            max_age_hours: None,
            absence_minutes: 30,
            max_locked_checks: 20,
            sse: None,
            refused_coins: RefusedPaymentCoins::Release,
            tick: TickOptions::default(),
        };
        let report = run_pass(&storage, &services, &verifier, &opts)
            .await
            .unwrap();
        assert_eq!(report.probed, 1, "C");
        assert_eq!(report.fatal, vec![crate::test_support::fixture_txid(0x33)]);
        let retired: Vec<&PoisonReport> = report
            .retired
            .iter()
            .filter(|r| r.outcome == PoisonOutcome::Retired)
            .collect();
        assert_eq!(retired.len(), 1, "{:?}", report.retired);
        assert_eq!(retired[0].origin, crate::test_support::fixture_txid(0x33));
        assert_eq!(
            retired[0].root,
            crate::test_support::fixture_txid(0x22),
            "climbed to the absent parent"
        );
        assert_eq!(
            retired[0].climbed,
            vec![crate::test_support::fixture_txid(0x33)]
        );
        assert_eq!(
            tx_status(&storage, &crate::test_support::fixture_txid(0x22)).await,
            "failed"
        );
        assert_eq!(
            tx_status(&storage, &crate::test_support::fixture_txid(0x33)).await,
            "failed"
        );
        assert_eq!(output_state(&storage, g0).await, (1, None));
    }

    /// B7: a status source that does not answer for one root stops nothing:
    /// that root's payment is kept with a line in the log, the sweep goes on to
    /// the next root, and the pass after, the source back, retires the first.
    #[tokio::test]
    async fn a_silent_status_source_keeps_its_payment_and_the_sweep_goes_on() {
        use bsv_wallet_toolbox::services::mock::{MockErrorKind, MockResponse};
        let (storage, user_id, basket) = wallet_storage().await;
        let old = "2020-01-01T00:00:00+00:00";
        let txid = crate::test_support::fixture_txid;
        for (root, child) in [(0xa1, 0xa2), (0xa3, 0xa4)] {
            let r = insert_tx(&storage, user_id, &txid(root), "failed", old).await;
            let c = insert_tx(&storage, user_id, &txid(child), "sending", old).await;
            insert_output(&storage, user_id, basket, r, &txid(root), false, Some(c)).await;
            // Each root's request stands: a month old with none, it may still be mined.
            sqlx::query(
                "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notify, raw_tx, \
                   created_at, updated_at) VALUES (?1, 'invalid', 0, '{}', '{}', x'00', ?2, ?2)",
            )
            .bind(txid(root))
            .bind(old)
            .write_on(&storage)
            .await
            .unwrap();
        }
        let services = MockWalletServices::builder()
            .get_status_for_txids_response(MockResponse::Sequence(vec![
                MockResponse::Error(MockErrorKind::NetworkError, "no answer".to_string()),
                MockResponse::Success(bsv_wallet_toolbox::services::GetStatusForTxidsResult {
                    name: "MockProvider".to_string(),
                    status: "success".to_string(),
                    error: None,
                    results: vec![],
                }),
            ]))
            .build();
        let (markers, _guard) = crate::test_support::Markers::capture();
        let report = run_sweep(&storage, &services, true, (30, &TickOptions::default()))
            .await
            .unwrap();
        assert_eq!(report.poison.len(), 1, "the second root was still read");
        assert_eq!(tx_status(&storage, &txid(0xa2)).await, "sending", "kept");
        assert_eq!(tx_status(&storage, &txid(0xa4)).await, "failed", "retired");
        let lines = markers.named("retire_status_source_unanswered");
        assert_eq!(lines.len(), 1, "{lines:?}");
        run_sweep(&storage, &services, true, (30, &TickOptions::default()))
            .await
            .unwrap();
        assert_eq!(
            tx_status(&storage, &txid(0xa2)).await,
            "failed",
            "asked again"
        );
    }

    /// #50: the hand-run pass asks the chain indexes through the verifier,
    /// so BananaBlocks is a rung there too: WhatsOnChain rate limited, the
    /// broadcaster not holding it, BananaBlocks placing it in a block. The
    /// pass records it mined, in one probe, with no sleep.
    #[tokio::test]
    async fn the_pass_hears_bananablocks_when_whatsonchain_is_rate_limited() {
        let (storage, user_id, _basket) = wallet_storage().await;
        let old = (Utc::now() - chrono::Duration::minutes(31)).to_rfc3339();
        let txid = crate::test_support::fixture_txid(0x22);
        insert_tx(&storage, user_id, &txid, "unproven", &old).await;
        let broadcaster = mock_server(
            StatusCode::NOT_FOUND,
            r#"{"error":"transaction not found"}"#,
        )
        .await;
        let limited = mock_server(StatusCode::TOO_MANY_REQUESTS, "").await;
        let block = crate::test_support::fixture_txid(0xcc);
        let bb = crate::test_support::Fixture::start(
            &[(
                &format!("/tx/{txid}"),
                200,
                &format!(r#"{{"txid":"{txid}","block_hash":"{block}","block_height":972169}}"#),
            )],
            404,
        )
        .await;
        let verifier = BroadcastVerifier::explicit(true, &broadcaster, Some(&limited))
            .with_bananablocks(&bb.base);
        let services = MockWalletServices::new();
        let opts = ReconcileOptions {
            execute: true,
            max_probes: 20,
            max_age_hours: None,
            absence_minutes: 30,
            max_locked_checks: 20,
            sse: None,
            refused_coins: RefusedPaymentCoins::Release,
            tick: TickOptions::default(),
        };

        let started = std::time::Instant::now();
        let report = run_pass(&storage, &services, &verifier, &opts)
            .await
            .unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "slept"
        );
        assert_eq!(report.probed, 1);
        assert_eq!(report.mined, vec![txid.clone()]);
        assert!(report.absent.is_empty() && report.inconclusive.is_empty());
        assert_eq!(bb.total(), 1);
    }
}
