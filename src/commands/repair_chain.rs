//! `repair-chain` (#682): set a store's chain word to the context's chain,
//! once, by the operator's explicit act, with the store's own evidence.
//!
//! Every release pinning the toolbox at 0.14.0-beta.3 or below wrote the
//! settings' `chain` as `mainnet` (read as `main`) whatever `--testnet`
//! said; since #639 such a testnet store is refused when opened with
//! `--testnet`. The target is the context's chain, the one the flag names
//! (one chain word per wallet): `bsv-wallet --testnet repair-chain` says
//! "this store is a testnet wallet".
//!
//! The store is opened WITHOUT `require_chain`'s refusal; no wallet is built
//! and no service is reached but the header service (`CHAINTRACKS_URL`,
//! through the toolbox's `ChaintracksServiceClient` alone: never an
//! explorer, never a broadcaster).
//!
//! THE EVIDENCE, from what each observation can prove. Before any proof is
//! compared, the service's header at height 0 is hashed against the two
//! genesis hashes this wallet knows ([`GENESIS_HASHES`]): the service is
//! the target's, the other chain's, or unknown (neither hash, a fault, or
//! no service configured). Then the sample: the newest [`PROOFS_READ`]
//! stored proofs, and, only when none of those is on the service, the
//! oldest as well (a deep proof does not go stale in an ordinary reorg).
//! A proof whose root EQUALS the header's at its height (`matches`) is
//! positive: the store holds a transaction mined on the service's chain. A
//! root that differs proves nothing (a stale proof after a reorg, or
//! another chain's: one service cannot tell them apart), nor does a header
//! not read ("could not look"). So `agrees` is a positive on the target's
//! service; `disagrees` is a positive on the other chain's (the store is
//! that chain's: refused under every flag); `none` is nothing positive
//! either way, always with its reason. The command never compares on a
//! chain whose service is not the one configured.
//!
//! A dry run by default: it writes nothing and says what `--execute` would
//! write. `--execute` writes the word in one statement on `agrees`; on
//! `none` only with `--unchecked` too (the owner's own word over `none` and
//! over nothing else), and the report says the word was written with no
//! evidence and repeats the reason. A word that already is the target is
//! said and nothing is written or asked. As `reconcile-outputs` and
//! `cleanup-abandoned` record an act, the report (its lines, or `--json`'s
//! fields) is the record: `applied` says what was written. Every command
//! line it prints carries the store's `--db` when it is not the default
//! ([`crate::store::chain::command_line`]).

use std::future::Future;

use anyhow::{bail, Result};
use bsv_wallet_toolbox::monitor::reorg_ops::merkle_root_of_header;
use bsv_wallet_toolbox::services::ChaintracksServiceClient;
use bsv_wallet_toolbox::{Chain, StorageSqlx, WalletStorageReader, WalletStorageWriter};
use serde::Serialize;

use crate::config::Config;
use crate::store::chain::command_line;
use crate::store::shared::not_opened;

/// How many stored proofs each sample reads: the newest, then (only when
/// none of those is on the service) the oldest.
pub const PROOFS_READ: u32 = 3;

/// The genesis block hashes this wallet knows, in display order: the one
/// place they are written (`service_tests.rs` pins each against the hash
/// of its chain's published 80-byte genesis header).
pub const GENESIS_HASHES: [(Chain, &str); 2] = [
    (
        Chain::Main,
        "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f",
    ),
    (
        Chain::Test,
        "000000000933ea01ad0ee984209779baaec3ced90fa3f408719526f8d77f4943",
    ),
];

/// A proof whose root is the header's at its height: positive.
pub const MATCHES: &str = "matches";
/// A header read whose root is another: proves nothing.
pub const DIFFERS: &str = "differs";
/// No header read: proves nothing.
pub const COULD_NOT_LOOK: &str = "could not look";

/// The reason when no header service is configured.
const NO_SERVICE: &str = "no header service is configured (CHAINTRACKS_URL=off)";

/// The one line of a running daemon, on every dry run and write.
pub const DAEMON_LINE: &str = "A daemon running on this store keeps the chain word it read at \
     its start: stop it before --execute and start it after.";

/// Where the evidence's headers come from: `CHAINTRACKS_URL`'s header
/// service, through the toolbox's client alone; a test hands the toolbox's
/// mock.
pub trait HeaderSource {
    /// The 80-byte header at `height`, or the fault that kept it unread.
    fn header_at(&self, height: u32) -> impl Future<Output = Result<Vec<u8>>> + Send;
}

impl HeaderSource for ChaintracksServiceClient {
    async fn header_at(&self, height: u32) -> Result<Vec<u8>> {
        Ok(self.find_header_for_height(height).await?.to_binary())
    }
}

/// The chain's name in an operator's words.
fn network(chain: Chain) -> &'static str {
    match chain {
        Chain::Main => "mainnet",
        Chain::Test => "testnet",
        Chain::Regtest => "regtest",
    }
}

/// The chain a header service serves, by its block 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceChain {
    /// Block 0's hash is this chain's genesis.
    Known(Chain),
    /// Neither genesis, a fault, or no service: why.
    Unknown(String),
}

/// Which chain `headers` serves: its header at height 0 hashed against
/// [`GENESIS_HASHES`]; one request.
pub async fn service_chain<H: HeaderSource>(headers: Option<&H>) -> ServiceChain {
    let Some(headers) = headers else {
        return ServiceChain::Unknown(NO_SERVICE.to_string());
    };
    let bytes = match headers.header_at(0).await {
        Ok(bytes) if bytes.len() == 80 => bytes,
        Ok(bytes) => {
            return ServiceChain::Unknown(format!(
                "its block 0 is a header of {} bytes, not 80",
                bytes.len()
            ))
        }
        Err(e) => return ServiceChain::Unknown(format!("its block 0 could not be read: {e:#}")),
    };
    let mut digest = bsv_sdk::primitives::hash::sha256d(&bytes).to_vec();
    digest.reverse();
    let hash = hex::encode(digest);
    GENESIS_HASHES
        .iter()
        .find(|(_, genesis)| *genesis == hash)
        .map_or_else(
            || {
                ServiceChain::Unknown(format!(
                    "its block 0 is neither mainnet's nor testnet's genesis (hash {hash})"
                ))
            },
            |(chain, _)| ServiceChain::Known(*chain),
        )
}

/// The evidence's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// A proof is on the target's header service: positive for the target.
    Agrees,
    /// A proof is on the other chain's header service: positive for it.
    Disagrees,
    /// Nothing positive either way (its reason says why).
    None,
}

impl Verdict {
    fn word(self) -> &'static str {
        match self {
            Verdict::Agrees => "agrees",
            Verdict::Disagrees => "disagrees",
            Verdict::None => "none",
        }
    }
}

/// One stored proof against the header service's header at its height.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProofCheck {
    pub txid: String,
    pub height: u32,
    pub stored_root: String,
    /// The header's root, when the header was read.
    pub header_root: Option<String>,
    /// [`MATCHES`], [`DIFFERS`] or [`COULD_NOT_LOOK`].
    pub answer: &'static str,
    /// Why the header could not be read.
    pub fault: Option<String>,
}

/// The store's evidence of its chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Evidence {
    pub verdict: Verdict,
    /// Why the verdict is `none`, in words.
    pub reason: Option<String>,
    /// The chain the header service serves (`main`, `test`) or `unknown`.
    pub header_service_chain: &'static str,
    /// Why the service's chain is unknown.
    pub header_service_reason: Option<String>,
    /// Which stored proofs were read.
    pub sample: String,
    pub proofs: Vec<ProofCheck>,
}

impl Evidence {
    /// The heights whose proof answered `answer`.
    #[must_use]
    pub fn heights(&self, answer: &str) -> Vec<u32> {
        self.proofs
            .iter()
            .filter(|p| p.answer == answer)
            .map(|p| p.height)
            .collect()
    }
}

/// Each proof of `proofs` against `headers`' header at its height.
async fn compare<H: HeaderSource>(
    proofs: &[(String, i64, String)],
    headers: &H,
) -> Vec<ProofCheck> {
    let mut checks = Vec::with_capacity(proofs.len());
    for (txid, height, stored_root) in proofs {
        let check = |height, header_root: Option<String>, fault| {
            let answer = match &header_root {
                Some(root) if root.eq_ignore_ascii_case(stored_root) => MATCHES,
                Some(_) => DIFFERS,
                None => COULD_NOT_LOOK,
            };
            ProofCheck {
                txid: txid.clone(),
                height,
                stored_root: stored_root.clone(),
                header_root,
                answer,
                fault,
            }
        };
        let Ok(h) = u32::try_from(*height) else {
            let fault = format!("a stored height out of range: {height}");
            checks.push(check(0, None, Some(fault)));
            continue;
        };
        checks.push(match headers.header_at(h).await {
            Ok(bytes) => match merkle_root_of_header(&bytes) {
                Some(root) => check(h, Some(root), None),
                None => check(
                    h,
                    None,
                    Some(format!("a header of {} bytes, not 80", bytes.len())),
                ),
            },
            Err(e) => check(h, None, Some(format!("{e:#}"))),
        });
    }
    checks
}

fn positive(checks: &[ProofCheck]) -> bool {
    checks.iter().any(|c| c.answer == MATCHES)
}

/// `none`'s reason when the service is the target's and no proof is on it.
fn none_on_target(target: Chain, checks: &[ProofCheck]) -> String {
    let net = network(target);
    let compared = checks.iter().filter(|c| c.answer == DIFFERS).count();
    let unread = checks.len() - compared;
    if compared == 0 {
        let fault = checks
            .iter()
            .find_map(|c| c.fault.as_deref())
            .unwrap_or("-");
        return format!("none could be compared on {net}: could not look ({fault})");
    }
    let unread = if unread > 0 {
        format!("; {unread} could not be read")
    } else {
        String::new()
    };
    format!(
        "{compared} compared, none is on {net}: stale proofs after a reorg, or this is not a \
         {net} store{unread}"
    )
}

/// The evidence before any proof is compared: the service's chain read,
/// with `headers` when it is known, or the `none` that ends the evidence.
async fn service_evidence<H: HeaderSource>(
    headers: Option<&H>,
    no_proof: bool,
) -> (Evidence, Option<(Chain, &H)>) {
    let mut ev = Evidence {
        verdict: Verdict::None,
        reason: None,
        header_service_chain: "unknown",
        header_service_reason: None,
        sample: "no proof read".to_string(),
        proofs: Vec::new(),
    };
    let served = match (service_chain(headers).await, headers) {
        (ServiceChain::Known(chain), Some(headers)) => {
            ev.header_service_chain = chain.as_str();
            Some((chain, headers))
        }
        (ServiceChain::Unknown(why), _) => {
            ev.reason = Some(if headers.is_none() {
                why.clone()
            } else {
                format!("the header service's chain is unknown ({why}): nothing could be compared")
            });
            ev.header_service_reason = Some(why);
            None
        }
        (ServiceChain::Known(_), None) => None,
    };
    if no_proof {
        ev.reason = Some("the store holds no proof".to_string());
        return (ev, None);
    }
    (ev, served)
}

/// The evidence on `target` of the `newest` stored proofs and, when none
/// of those is on the service, the `oldest` not among them, against
/// `headers` (absent: no header service is configured).
pub async fn evidence<H: HeaderSource>(
    target: Chain,
    newest: &[(String, i64, String)],
    oldest: &[(String, i64, String)],
    headers: Option<&H>,
) -> Evidence {
    let (mut ev, served) = service_evidence(headers, newest.is_empty()).await;
    let Some((chain, headers)) = served else {
        return ev;
    };
    ev.proofs = compare(newest, headers).await;
    let mut deep = 0;
    if !positive(&ev.proofs) {
        let rest: Vec<_> = oldest
            .iter()
            .filter(|p| !newest.contains(p))
            .cloned()
            .collect();
        deep = rest.len();
        ev.proofs.extend(compare(&rest, headers).await);
    }
    ev.sample = if deep == 0 {
        format!("the newest {} stored proofs", newest.len())
    } else {
        format!(
            "the newest {} stored proofs and the oldest {deep}",
            newest.len()
        )
    };
    let (on, served) = (positive(&ev.proofs), network(chain));
    (ev.verdict, ev.reason) = match (chain == target, on) {
        (true, true) => (Verdict::Agrees, None),
        (false, true) => (Verdict::Disagrees, None),
        (true, false) => (Verdict::None, Some(none_on_target(target, &ev.proofs))),
        (false, false) => {
            let t = network(target);
            let why = format!(
                "the header service at CHAINTRACKS_URL serves {served}, not {t}: nothing could \
                 be compared on {t}; point CHAINTRACKS_URL at a {t} header service, or state it \
                 yourself with --unchecked"
            );
            (Verdict::None, Some(why))
        }
    };
    ev
}

/// What the command did, or on a dry run what `--execute` would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The stored word already is the target: nothing written or asked.
    Already,
    /// A dry run: `--execute` would write the word.
    WouldWrite,
    /// A dry run: `--execute` would write the word only with `--unchecked`.
    WouldWriteOnlyUnchecked,
    /// A dry run: `--execute` would be refused (the evidence disagrees).
    WouldRefuse,
    /// Written, with the evidence agreeing.
    Written,
    /// Written with no evidence (`--unchecked`).
    WrittenUnchecked,
    /// Refused: the evidence disagrees, or it is `none` without
    /// `--unchecked`.
    Refused,
}

/// The decision, from the words, the verdict and the flags alone.
#[must_use]
pub fn decide(
    stored: &str,
    target: &str,
    verdict: Option<Verdict>,
    execute: bool,
    unchecked: bool,
) -> Outcome {
    if stored == target {
        return Outcome::Already;
    }
    match (verdict.unwrap_or(Verdict::None), execute, unchecked) {
        (Verdict::Disagrees, false, _) => Outcome::WouldRefuse,
        (Verdict::Agrees, false, _) | (Verdict::None, false, true) => Outcome::WouldWrite,
        (Verdict::None, false, false) => Outcome::WouldWriteOnlyUnchecked,
        (Verdict::Agrees, true, _) => Outcome::Written,
        (Verdict::None, true, true) => Outcome::WrittenUnchecked,
        (Verdict::Disagrees | Verdict::None, true, _) => Outcome::Refused,
    }
}

/// The command's report: its lines, or `--json`'s fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub db: String,
    /// The store's chain word as read (a legacy `mainnet` reads `main`).
    pub stored: String,
    /// The context's chain: the word `--execute` writes.
    pub target: &'static str,
    /// `None` when the word already is the target (nothing was asked).
    pub evidence: Option<Evidence>,
    pub execute: bool,
    pub unchecked: bool,
    pub outcome: Outcome,
    /// The word was written.
    pub applied: bool,
    /// Why `--execute` was, or would be, refused.
    pub refusal: Option<String>,
    /// What the operator does next: `reproof` for the proofs that differ
    /// on the target's service, and [`DAEMON_LINE`].
    pub notes: Vec<String>,
}

/// A heights list, newest as read.
fn heights(hs: &[u32]) -> String {
    hs.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")
}

fn refusal(
    outcome: Outcome,
    target: Chain,
    db: &str,
    evidence: Option<&Evidence>,
) -> Option<String> {
    let evidence = evidence?;
    match (outcome, evidence.verdict) {
        (Outcome::Refused | Outcome::WouldRefuse, Verdict::Disagrees) => {
            let other = if target == Chain::Main {
                Chain::Test
            } else {
                Chain::Main
            };
            let (o, how) = (
                network(other),
                if other == Chain::Test {
                    "with"
                } else {
                    "without"
                },
            );
            Some(format!(
                "repair-chain refused: the stored proofs at height {} carry the roots of {o}'s \
                 headers at those heights (the header service at CHAINTRACKS_URL serves {o}): \
                 this store holds a transaction mined on {o}: it is a {o} wallet's store; run it \
                 {how} --testnet. No flag writes the word against this evidence",
                heights(&evidence.heights(MATCHES))
            ))
        }
        (Outcome::Refused | Outcome::WouldWriteOnlyUnchecked, Verdict::None) => Some(format!(
            "repair-chain refused: no evidence ({}); `{}` writes the word {} with no evidence",
            evidence.reason.as_deref().unwrap_or("none"),
            command_line(
                target == Chain::Test,
                db,
                "repair-chain --execute --unchecked"
            ),
            target.as_str()
        )),
        _ => None,
    }
}

/// The report's notes: `reproof` for the proofs that differ on the
/// target's own service, and the daemon's line on a dry run or a write.
fn notes(outcome: Outcome, target: Chain, db: &str, evidence: Option<&Evidence>) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(e) = evidence.filter(|e| e.header_service_chain == target.as_str()) {
        let differ = e.heights(DIFFERS);
        if let Some(lowest) = differ.iter().min() {
            let reproof = format!("reproof --since-height {lowest}");
            notes.push(format!(
                "The proofs at height {} are not on this chain as its header service sees it \
                 (stale after a reorg, or not this chain's): run `{}` after the repair.",
                heights(&differ),
                command_line(target == Chain::Test, db, &reproof)
            ));
        }
    }
    if matches!(
        outcome,
        Outcome::WouldWrite
            | Outcome::WouldWriteOnlyUnchecked
            | Outcome::Written
            | Outcome::WrittenUnchecked
    ) {
        notes.push(DAEMON_LINE.to_string());
    }
    notes
}

/// The repair over an opened `storage` (made available, its word NOT
/// asked) on `target`, the evidence's headers from `headers`. Writes only
/// on `Written` or `WrittenUnchecked`, in one statement.
///
/// # Errors
///
/// A store read or the write's fault. A refusal is a report, not an error
/// ([`Report::refusal`]); [`run`] exits non-zero on it.
pub async fn repair<H: HeaderSource>(
    storage: &StorageSqlx,
    db: &str,
    target: Chain,
    headers: Option<&H>,
    execute: bool,
    unchecked: bool,
) -> Result<Report> {
    let stored = storage.get_settings().chain;
    let evidence = if stored == target.as_str() {
        None
    } else {
        let pool = storage.pool();
        let newest = crate::store::chain::proofs_at_end(pool, PROOFS_READ, true).await?;
        let oldest = crate::store::chain::proofs_at_end(pool, PROOFS_READ, false).await?;
        Some(evidence(target, &newest, &oldest, headers).await)
    };
    let outcome = decide(
        &stored,
        target.as_str(),
        evidence.as_ref().map(|e| e.verdict),
        execute,
        unchecked,
    );
    let applied = matches!(outcome, Outcome::Written | Outcome::WrittenUnchecked);
    if applied {
        crate::store::chain::write_chain_word(storage, target).await?;
    }
    Ok(Report {
        db: db.to_string(),
        refusal: refusal(outcome, target, db, evidence.as_ref()),
        notes: notes(outcome, target, db, evidence.as_ref()),
        stored,
        target: target.as_str(),
        evidence,
        execute,
        unchecked,
        outcome,
        applied,
    })
}

/// The store at `db`, opened and made available WITHOUT the chain word's
/// refusal; a missing file is refused, never created, and under a
/// configured root key that is not the store's it is refused before it is
/// made available.
///
/// # Errors
///
/// A missing file, or a file with no wallet's settings.
pub async fn open_unasked(config: &Config, db: &str) -> Result<StorageSqlx> {
    if !std::path::Path::new(db).is_file() {
        bail!("no wallet database at {db}: repair-chain repairs an existing one");
    }
    let storage = StorageSqlx::open_with_options(db, config.wallet.storage_options())
        .await
        .map_err(not_opened(db))?;
    // No root key is needed here, so none would be judged: when one is
    // configured, a store that holds another wallet is refused before it is
    // made available and before `--execute` writes its chain word.
    let root_key = config.wallet.root_key.as_ref().map(|key| key.expose());
    crate::store::shared::require_wallet_of_configured(&storage, db, root_key).await?;
    storage.make_available().await?;
    Ok(storage)
}

/// `bsv-wallet [--testnet] repair-chain [--execute] [--unchecked] [--json]`.
///
/// # Errors
///
/// [`open_unasked`]'s, `CHAINTRACKS_URL` unset, a store fault, or the
/// refusal of `--execute`.
pub async fn run(config: &Config, execute: bool, unchecked: bool, json: bool) -> Result<()> {
    let db = &config.wallet.db;
    let storage = open_unasked(config, db).await?;
    let headers = config
        .services
        .header_service()?
        .map(|url| ChaintracksServiceClient::from_url(&url));
    let report = repair(
        &storage,
        db,
        config.chain(),
        headers.as_ref(),
        execute,
        unchecked,
    )
    .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for line in lines(&report) {
            println!("{line}");
        }
    }
    if report.outcome == Outcome::Refused {
        bail!(report.refusal.unwrap_or_default());
    }
    Ok(())
}

fn short(h: &str) -> &str {
    h.get(..16).unwrap_or(h)
}

/// The report's printed lines.
#[must_use]
pub fn lines(report: &Report) -> Vec<String> {
    let mut out = vec![
        format!("Wallet database: {}", report.db),
        format!("Stored chain word: {}", report.stored),
        format!("Target chain word: {} (the command's chain)", report.target),
    ];
    let Some(evidence) = &report.evidence else {
        out.push(format!(
            "The stored chain word already is {}: nothing to write.",
            report.target
        ));
        return out;
    };
    evidence_lines(evidence, &mut out);
    out.push(String::new());
    out.extend(report.notes.iter().cloned());
    out.extend(closing_lines(report, evidence));
    out
}

/// The evidence's lines: the service's chain, the sample, the verdict,
/// then one line per proof read.
fn evidence_lines(evidence: &Evidence, out: &mut Vec<String>) {
    out.push(match &evidence.header_service_reason {
        Some(why) => format!("Header service: chain unknown ({why})"),
        None => format!(
            "Header service: chain {c} (its block 0 is chain {c}'s genesis)",
            c = evidence.header_service_chain
        ),
    });
    out.push(format!("Sample: {}", evidence.sample));
    let reason = evidence
        .reason
        .as_deref()
        .map(|r| format!(" ({r})"))
        .unwrap_or_default();
    out.push(format!("Evidence: {}{reason}", evidence.verdict.word()));
    for p in &evidence.proofs {
        let fault = p
            .fault
            .as_deref()
            .map(|f| format!(" ({f})"))
            .unwrap_or_default();
        out.push(format!(
            "  height {}  txid {}  stored root {}  header root {}  {}{fault}",
            p.height,
            short(&p.txid),
            short(&p.stored_root),
            p.header_root.as_deref().map_or("-", short),
            p.answer
        ));
    }
}

/// What was done, or on a dry run what `--execute` would do.
fn closing_lines(report: &Report, evidence: &Evidence) -> Vec<String> {
    let target = report.target;
    let refusal = report.refusal.as_deref().unwrap_or_default();
    let reason = evidence.reason.as_deref().unwrap_or("none");
    let unchecked = report.unchecked && evidence.verdict == Verdict::None;
    let rerun = |flags: &str| command_line(target == "test", &report.db, flags);
    let written = format!("  chain word written: {} -> {target}", report.stored);
    match report.outcome {
        Outcome::Already => Vec::new(),
        Outcome::WouldWrite if unchecked => vec![format!(
            "Dry run (no write). Re-run as `{}` to write the chain word {target} with no \
             evidence ({reason}).",
            rerun("repair-chain --execute --unchecked")
        )],
        Outcome::WouldWrite => vec![format!(
            "Dry run (no write). Re-run as `{}` to write the chain word {target}.",
            rerun("repair-chain --execute")
        )],
        Outcome::WouldWriteOnlyUnchecked | Outcome::WouldRefuse => {
            vec![format!("Dry run (no write). {refusal}")]
        }
        Outcome::Written => vec!["Applied:".to_string(), written],
        Outcome::WrittenUnchecked => vec![
            "Applied:".to_string(),
            format!("{written}, with no evidence (--unchecked): {reason}"),
        ],
        Outcome::Refused => vec!["Nothing written.".to_string()],
    }
}

#[cfg(test)]
mod service_tests;
#[cfg(test)]
pub(crate) mod tests;
