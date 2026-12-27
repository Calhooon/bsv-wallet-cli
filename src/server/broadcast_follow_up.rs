//! What the served `/createAction` does AFTER `Wallet::create_action` returns.
//!
//! # Why this exists
//!
//! The handler used to run `BroadcastVerifier::verify` INLINE after every
//! immediate broadcast, so a clean broadcast still paid for a full presence
//! probe before the client got its txid (measured on beta.zanaadu.com: 5.5 s
//! for a publish whose build+sign took 6 ms). That loop was there because the
//! toolbox once classified a definitive ARC/Arcade rejection (465 fee too low,
//! `REJECTED`) as a *transient* service error and handed back a phantom txid.
//!
//! From bsv-wallet-toolbox-rs 0.7.4 (bsv-stack-lean #66) a broadcaster's
//! refusal on the immediate post is a hint, not an error: `create_action`
//! returns the txid with `sendWithResults[].status == "sending"`, the
//! refusal on the request's history, the inputs locked. An ACCEPTED
//! broadcast is reported `unproven`. So the handler:
//!
//! * answers **immediately** when the broadcaster ACCEPTED the transaction,
//!   and runs the presence verification in the **background**, which records
//!   network evidence and never retires: a transaction a broadcaster took
//!   stays until a proof, a node verdict or a competitor's checked proof
//!   (the tracker's words; [`crate::retire_guard`]);
//! * keeps the **inline** verification for a result with no accepting word
//!   (`sending`: a refusal, a transient word, no broadcaster reached). A
//!   definitive `Rejected` verdict on a transaction no broadcaster took
//!   retires it through the toolbox's RELEASE-RULE path
//!   (`retire_undeliverable_txid`: alive-check, per-input chain
//!   verification, own outputs unspendable, every unproven descendant with
//!   it) only when nobody may hold it, by the rule `release-held` waits by
//!   ([`may_hold_now`]): the caller's own call ending in its own failure,
//!   told at once that nothing is held. A broadcaster that faulted, was
//!   silent, or answered that another transaction spends the same coin may
//!   still hold the payment: under `REFUSED_PAYMENT_COINS=hold` (the
//!   default) the payment is held instead ([`crate::refusal_hold`], road
//!   `createAction`) and the caller is answered that it is held, not failed;
//!   under `release` it is retired as before, unless a broadcaster says that
//!   it keeps it: then it stays as it is ([`absent_untaken`]).
//!
//! # The broadcast memory (0.3.58)
//!
//! The background probe is also the served wallet's only source of NETWORK
//! evidence (a `serve` has no monitor). When it finds the transaction seen on
//! the network, [`apply_presence_report`] records `seen` for the txid AND for
//! every unproven ancestor the package carried: presence of the child implies
//! the parents connected, and only `seen` lets the next broadcast leave an
//! ancestor out of the package. An acceptance alone never does (2026-09-02).
//!
//! The decision (`disposition`) and the follow-up mechanics (`follow_up`) are
//! pure over injected closures so the timing contract is testable without a
//! network or a funded wallet.

use std::future::Future;

use bsv_sdk::wallet::{CreateActionResult, SendWithResultStatus};
use bsv_wallet_toolbox::{
    BroadcastMemory, MonitorStorage, RetireOutcome, StorageSqlx, WalletServices,
};

use crate::broadcast_verify::{BroadcastVerification, NetworkEvidence, PresenceReport};
use crate::not_settled::Asked;
use crate::refusal_hold::release::may_hold_now;
use crate::refusal_hold::{AtAbsence, Holding, Road};
use crate::tracker_host::TickOptions;

/// How the immediate broadcast of a `create_action` went, as far as the wallet
/// could tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BroadcastDisposition {
    /// Nothing was broadcast: `noSend`, `acceptDelayedBroadcast`, or a deferred
    /// signing (`signableTransaction`) flow. Nothing to verify.
    NotBroadcast,
    /// The broadcaster ACCEPTED the transaction (2xx with a non-fatal status):
    /// `sendWithResults` reports it `unproven`.
    Accepted,
    /// The wallet could not tell: a transient service fault left the entry at
    /// `sending`, or the toolbox reported nothing for this txid.
    Ambiguous,
}

/// Classify a `create_action` result. Only immediate broadcasts are ever
/// verified; an accepted one is verified in the background, an ambiguous one
/// inline.
pub fn disposition(
    result: &CreateActionResult,
    no_send: bool,
    accept_delayed: bool,
) -> BroadcastDisposition {
    if no_send || accept_delayed || result.signable_transaction.is_some() {
        return BroadcastDisposition::NotBroadcast;
    }
    let Some(txid) = result.txid else {
        return BroadcastDisposition::NotBroadcast;
    };
    let entry = result
        .send_with_results
        .as_ref()
        .and_then(|rs| rs.iter().find(|r| r.txid == txid));
    match entry {
        Some(r) if matches!(r.status, SendWithResultStatus::Unproven) => {
            BroadcastDisposition::Accepted
        }
        _ => BroadcastDisposition::Ambiguous,
    }
}

/// What the request handler does once the follow-up returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowUp {
    /// Answer the client with the txid: nothing was posted, or a broadcaster
    /// took it.
    Proceed,
    /// The post drew no accepting word: the network was asked and `on_report`
    /// has run. The handler reads what became of it from the store
    /// ([`crate::not_settled::read`]).
    Asked(Asked),
}

/// Run the post-broadcast verification for `txid` according to `disposition`.
///
/// * `NotBroadcast`: nothing happens.
/// * `Accepted`: `verify` is SPAWNED; this function returns at once. The
///   report is handed to `on_report` in that background task.
/// * `Ambiguous`: `verify` is AWAITED and its report handed to `on_report`
///   before returning; the answer is [`FollowUp::Asked`].
///
/// `on_report` is where the wallet acts (see [`apply_presence_report`]): a
/// `Rejected` verdict retires the transaction or holds it, network evidence
/// feeds the broadcast memory, and a `Confirmed`-but-held or `Inconclusive`
/// report touches no money (an absence must be definitive before any money
/// moves, see `broadcast_verify`).
pub async fn follow_up<V, VF, R, RF>(
    disposition: BroadcastDisposition,
    txid: String,
    verify: V,
    on_report: R,
) -> FollowUp
where
    V: FnOnce(String) -> VF + Send + 'static,
    VF: Future<Output = PresenceReport> + Send + 'static,
    R: FnOnce(String, PresenceReport) -> RF + Send + 'static,
    RF: Future<Output = ()> + Send + 'static,
{
    match disposition {
        BroadcastDisposition::NotBroadcast => FollowUp::Proceed,
        BroadcastDisposition::Accepted => {
            tokio::spawn(async move {
                let report = verify(txid.clone()).await;
                match report.verification {
                    BroadcastVerification::Confirmed => {
                        tracing::debug!(
                            txid = %txid,
                            evidence = ?report.evidence,
                            "post-broadcast verification: present"
                        );
                    }
                    BroadcastVerification::Inconclusive => {
                        tracing::info!(
                            txid = %txid,
                            "post-broadcast verification: inconclusive (kept; the reconcile sweeps decide later)"
                        );
                    }
                    BroadcastVerification::Contended => {
                        tracing::warn!(
                            txid = %txid,
                            "post-broadcast verification: the broadcaster keeps it beside another transaction that spends the same coin (kept)"
                        );
                    }
                    BroadcastVerification::Rejected => {
                        tracing::warn!(
                            txid = %txid,
                            "post-broadcast verification: ACCEPTED by the broadcaster but definitively absent afterwards — retiring"
                        );
                    }
                }
                on_report(txid, report).await;
            });
            FollowUp::Proceed
        }
        BroadcastDisposition::Ambiguous => {
            let report = verify(txid.clone()).await;
            let verification = report.verification;
            if verification == BroadcastVerification::Rejected {
                tracing::warn!(
                    txid = %txid,
                    "ambiguous broadcast verified definitively absent: retired and the request failed, or held where a broadcaster did not answer its post"
                );
            }
            on_report(txid, report).await;
            FollowUp::Asked(verification.into())
        }
    }
}

/// Act on a presence report for `txid` whose package carried `ancestors`
/// (its unproven ancestors, from the BEEF the wallet built):
///
/// * network evidence → `seen` (or `mined`) for the txid under the plane
///   that reported it, and `seen` for every ancestor (presence of the child
///   implies the parents connected). The txid's own req is lifted to
///   `unmined` exactly as a push `SEEN_ON_NETWORK` would.
/// * a `Rejected` verdict on a transaction no broadcaster took →
///   [`absent_untaken`] (retired, or held under `opts`' setting where a
///   broadcaster did not answer its post); on one a broadcaster took →
///   nothing (kept, re-asked; [`crate::retire_guard::broadcaster_took`]).
/// * a `Contended` verdict on one no broadcaster took → the same, never
///   retired.
/// * anything else → nothing.
///
/// `opts` are the tracker's parameters the door runs under: its
/// `REFUSED_PAYMENT_COINS` and what a hold that ended on a proof is read by.
pub async fn apply_presence_report(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    opts: &TickOptions,
    txid: &str,
    ancestors: &[String],
    report: &PresenceReport,
) {
    if let Some(evidence) = report.evidence {
        let provider = report.evidence_provider;
        if let Err(e) = storage
            .mark_transaction_seen_on_network_by(txid, provider)
            .await
        {
            tracing::warn!(
                marker = "post_broadcast_follow_up_write_failed",
                txid = %txid,
                error = %e,
                "could not record the network presence"
            );
        }
        if evidence == NetworkEvidence::Mined {
            if let Err(e) = storage
                .record_broadcast_status(txid, provider, evidence.memory_status())
                .await
            {
                tracing::warn!(
                    marker = "post_broadcast_follow_up_write_failed",
                    txid = %txid,
                    error = %e,
                    "could not record the mined evidence"
                );
            }
        }
        if !ancestors.is_empty() {
            if let Err(e) = storage
                .sqlx_broadcast_memory()
                .record_broadcast_status_many(
                    provider,
                    bsv_wallet_toolbox::BROADCAST_STATUS_SEEN,
                    ancestors,
                )
                .await
            {
                tracing::warn!(
                    marker = "post_broadcast_follow_up_write_failed",
                    txid = %txid,
                    error = %e,
                    "could not credit the ancestors"
                );
            }
        }
        tracing::info!(
            txid = %txid,
            evidence = ?evidence,
            provider,
            ancestors = ancestors.len(),
            "network presence recorded: the package's ancestors connected"
        );
    }
    let contends = report.verification == BroadcastVerification::Contended;
    if contends || report.verification == BroadcastVerification::Rejected {
        match crate::retire_guard::broadcaster_took(storage.pool(), txid).await {
            Ok(false) => absent_untaken(storage, services, opts, txid, contends).await,
            Ok(true) => tracing::warn!(
                txid = %txid,
                "absent per the probe, but a broadcaster took it: kept, re-asked until a proof, a node verdict or a competitor's checked proof"
            ),
            Err(e) => tracing::warn!(
                txid = %txid,
                error = %e,
                "absent per the probe; whether a broadcaster took it could not be read: kept"
            ),
        }
    }
}

/// Whether a broadcaster may still hold `txid`, by the one rule `release-held`
/// waits by ([`may_hold_now`]). A record that could not be read says yes:
/// nothing is retired on a guess.
async fn somebody_may_hold(storage: &StorageSqlx, txid: &str) -> bool {
    match may_hold_now(storage, txid, None).await {
        Ok(holding) => !holding.is_empty(),
        Err(e) => {
            tracing::warn!(
                txid = %txid,
                error = %e,
                "the post's answers could not be read: read as a post with no written answer"
            );
            true
        }
    }
}

/// A payment no broadcaster took, found definitively absent right after its
/// post. It is retired at once ([`retire_rejected_broadcast`]) only when
/// nobody may hold it: every broadcaster that received its bytes answered
/// that it keeps nothing, and no post of it is unreported. Otherwise one of
/// them may still get it mined (one that names another transaction of the
/// same coin keeps both): under
/// `hold` its hold is opened by the reconciler's own step
/// ([`crate::refusal_hold::hold_on_absence`]) and nothing is freed; under
/// `release` it is retired as before. Under either value it is never retired
/// where a broadcaster says that it keeps it: the one asked just now
/// (`contends`), or any by its last word on record. A payment that nobody may
/// hold is retired. A hold that could not be written
/// leaves the payment as it is, its inputs locked.
pub async fn absent_untaken(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    opts: &TickOptions,
    txid: &str,
    contends: bool,
) {
    let holding = Holding::new(opts.refused_coins, Road::CreateAction);
    // Of a payment that another road failed while the probe ran, or that does
    // not read as posted, nothing is held, retired or judged here: the road that
    // is asked for its coins asks who may still have it.
    if !posted(storage, txid).await {
        return;
    }
    if let Err(e) = crate::retire_guard::judge_by_the_setting(storage, opts.refused_coins).await {
        tracing::error!(
            marker = "post_broadcast_follow_up_write_failed",
            txid = %txid,
            error = %e,
            "absent broadcast neither held nor retired: what failed before could not be read"
        );
        return;
    }
    if contends || !holding.holds() || somebody_may_hold(storage, txid).await {
        let now = chrono::Utc::now().timestamp();
        let proof = Some((services, opts));
        let at = if contends {
            crate::refusal_hold::hold_contended(storage, txid, holding, true, now, proof).await
        } else {
            crate::refusal_hold::hold_on_absence(storage, txid, holding, true, now, proof).await
        };
        match at {
            Ok(AtAbsence::Kept) => {
                tracing::warn!(
                    txid = %txid,
                    "absent broadcast kept, not retired: a broadcaster says that it keeps it and may still get it mined"
                );
                return;
            }
            Ok(AtAbsence::Held | AtAbsence::Open) => {
                tracing::warn!(
                    txid = %txid,
                    "absent broadcast held, not retired: a broadcaster that received it did not answer that it keeps nothing and may still hold it"
                );
                return;
            }
            Ok(AtAbsence::Retire) => {}
            Err(e) => {
                tracing::error!(
                    marker = "post_broadcast_follow_up_write_failed",
                    txid = %txid,
                    error = %e,
                    "absent broadcast neither held nor retired: its hold could not be written; its inputs stay locked"
                );
                return;
            }
        }
    }
    retire_rejected_broadcast(storage, services, txid).await;
}

/// Whether `txid` stands as a payment that was posted.
async fn posted(storage: &StorageSqlx, txid: &str) -> bool {
    let word = tx_status(storage, txid).await;
    matches!(word.as_deref(), Some("sending" | "unproven"))
}

/// Whether `send_with_results` reports `txid` `sending`: the immediate post
/// drew no accepting word.
pub fn sending(
    send_with_results: Option<&[bsv_sdk::wallet::SendWithResult]>,
    txid: &bsv_sdk::Txid,
) -> bool {
    send_with_results.is_some_and(|rs| {
        rs.iter()
            .any(|r| &r.txid == txid && matches!(r.status, SendWithResultStatus::Sending))
    })
}

/// The wallet's status word for `txid`, if it holds the transaction.
pub async fn tx_status(storage: &StorageSqlx, txid: &str) -> Option<String> {
    sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ? LIMIT 1")
        .bind(txid)
        .fetch_optional(storage.pool())
        .await
        .ok()
        .flatten()
}

/// Fail a definitively-absent broadcast and give its inputs back, through the
/// toolbox's RELEASE-RULE path (`StorageSqlx::retire_undeliverable_txid`): the
/// tx is alive-checked first, each input is released only on its own chain
/// verification, the tx's own outputs go unspendable and the tx is `failed`
/// with its req `invalid` (the unfail canary keeps re-checking it), and every
/// unproven descendant is retired with it, so nothing is retired while one of
/// them may still be mined ([`crate::retire_guard::may_be_mined`]): the
/// reconciler judges the set again. Every outcome is logged; nothing
/// here can fail the request that already answered.
pub async fn retire_rejected_broadcast(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    txid: &str,
) -> Option<RetireOutcome> {
    // The retire writes `invalid` over the word that a payment was beaten:
    // its hold is opened first, or nothing is retired.
    let now = chrono::Utc::now().timestamp();
    if let Err(e) = crate::refusal_hold::beaten::open(storage, now).await {
        tracing::error!(
            marker = "post_broadcast_follow_up_write_failed",
            txid = %txid,
            error = %e,
            "absent broadcast not retired: the holds of beaten payments could not be read"
        );
        return None;
    }
    let stands = match crate::retire_guard::root_stands(storage, txid).await {
        // Its silence was judged by this road's caller.
        Ok(None) => crate::retire_guard::root_kept(storage, txid, true).await,
        stands => stands,
    };
    match stands {
        Ok(None) => {}
        Ok(Some(why)) => {
            tracing::warn!(txid = %txid, "absent broadcast not retired: {}", why.why());
            return None;
        }
        Err(e) => {
            tracing::error!(
                marker = "post_broadcast_follow_up_write_failed",
                txid = %txid,
                error = %e,
                "absent broadcast not retired: whether its hold is open could not be read"
            );
            return None;
        }
    }
    // The library ends what is built on it too, and reads the take of the
    // payment alone.
    match crate::retire_guard::kept_above(storage, txid).await {
        Ok(None) => {}
        Ok(Some((kept, why))) => {
            tracing::warn!(txid = %txid, kept = %kept, "absent broadcast not retired: {}", why.why());
            if let Err(e) = crate::retire_guard::hold_the_keeper(storage, &kept, now).await {
                tracing::error!(
                    marker = "post_broadcast_follow_up_write_failed",
                    txid = %kept,
                    error = %e,
                    "the payment that keeps it could not be held; the reconciler asks again"
                );
            }
            return None;
        }
        Err(e) => {
            tracing::error!(
                marker = "post_broadcast_follow_up_write_failed",
                txid = %txid,
                error = %e,
                "absent broadcast not retired: what is built on it could not be read"
            );
            return None;
        }
    }
    match storage
        .retire_undeliverable_txid(services, txid, "invalid")
        .await
    {
        Ok(Some(outcome @ RetireOutcome::Retired { restored, kept })) => {
            tracing::warn!(
                txid = %txid,
                restored,
                kept,
                "retired absent broadcast: tx failed, {} input(s) released (chain-verified), {} kept locked",
                restored,
                kept
            );
            if tx_status(storage, txid).await.as_deref() != Some("failed") {
                return Some(outcome);
            }
            // Its silence, if any, was judged: this road runs under `release`
            // alone, or where nobody may hold it.
            let marked = crate::store::refusal_hold::mark_judged(storage, &[txid]).await;
            if let Err(e) = marked {
                tracing::warn!(txid = %txid, error = %e, "retired, and not marked so on its post record: what it is built on is kept for it");
            }
            Some(outcome)
        }
        Ok(Some(RetireOutcome::Alive)) => {
            tracing::info!(
                txid = %txid,
                "absent per the probe but known to the status service — kept (promoted), nothing released"
            );
            Some(RetireOutcome::Alive)
        }
        Ok(None) => {
            tracing::warn!(
                txid = %txid,
                "absent broadcast has no proven_tx_req — nothing to retire"
            );
            None
        }
        Err(e) => {
            tracing::error!(
                marker = "post_broadcast_follow_up_write_failed",
                txid = %txid,
                error = %e,
                "failed to retire absent broadcast"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bsv_sdk::wallet::{SendWithResult, SignableTransaction};
    use bsv_wallet_toolbox::WriteOne;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const TXID_HEX: &str = "0000000000000000000000000000000000000000000000000000000000000001";

    fn txid_bytes() -> bsv_sdk::Txid {
        TXID_HEX.parse().unwrap()
    }

    fn result(status: Option<SendWithResultStatus>) -> CreateActionResult {
        let txid = txid_bytes();
        CreateActionResult {
            txid: Some(txid),
            tx: Some(vec![1, 0, 0, 0]),
            no_send_change: None,
            send_with_results: status.map(|s| vec![SendWithResult { txid, status: s }]),
            signable_transaction: None,
            input_type: None,
            inputs: None,
            reference_number: None,
            beef: None,
        }
    }

    fn report(v: BroadcastVerification) -> PresenceReport {
        PresenceReport::from_verification(v)
    }

    /// The door's parameters under the default, `REFUSED_PAYMENT_COINS=hold`.
    fn hold() -> TickOptions {
        TickOptions::default()
    }

    // ---- disposition ------------------------------------------------------

    #[test]
    fn accepted_broadcast_reports_unproven() {
        assert_eq!(
            disposition(&result(Some(SendWithResultStatus::Unproven)), false, false),
            BroadcastDisposition::Accepted
        );
    }

    #[test]
    fn transient_fault_leaves_sending_which_is_ambiguous() {
        assert_eq!(
            disposition(&result(Some(SendWithResultStatus::Sending)), false, false),
            BroadcastDisposition::Ambiguous
        );
    }

    #[test]
    fn no_report_for_our_txid_is_ambiguous() {
        // An older toolbox (or a missing entry) must fall back to the safe path.
        assert_eq!(
            disposition(&result(None), false, false),
            BroadcastDisposition::Ambiguous
        );
        let mut other = result(Some(SendWithResultStatus::Unproven));
        other.send_with_results.as_mut().unwrap()[0].txid =
            bsv_sdk::Txid::from_display_bytes([9u8; 32]);
        assert_eq!(
            disposition(&other, false, false),
            BroadcastDisposition::Ambiguous
        );
    }

    #[test]
    fn nothing_to_verify_when_nothing_was_broadcast() {
        let accepted = result(Some(SendWithResultStatus::Unproven));
        assert_eq!(
            disposition(&accepted, true, false),
            BroadcastDisposition::NotBroadcast
        );
        assert_eq!(
            disposition(&accepted, false, true),
            BroadcastDisposition::NotBroadcast
        );
        let mut deferred = result(Some(SendWithResultStatus::Unproven));
        deferred.signable_transaction = Some(SignableTransaction {
            tx: vec![1],
            reference: b"ref".to_vec(),
        });
        assert_eq!(
            disposition(&deferred, false, false),
            BroadcastDisposition::NotBroadcast
        );
        let mut no_txid = result(Some(SendWithResultStatus::Unproven));
        no_txid.txid = None;
        assert_eq!(
            disposition(&no_txid, false, false),
            BroadcastDisposition::NotBroadcast
        );
    }

    // ---- follow_up timing contract -----------------------------------------

    #[tokio::test]
    async fn accepted_broadcast_answers_before_the_verification_finishes() {
        // The verifier takes 300 ms and comes back Rejected. The handler must
        // return long before that (the probe was SPAWNED, not awaited), and the
        // report hook must still fire afterwards, in the background.
        let (tx, rx) = tokio::sync::oneshot::channel::<(String, PresenceReport)>();
        let started = Instant::now();
        let outcome = follow_up(
            BroadcastDisposition::Accepted,
            TXID_HEX.to_string(),
            |_txid| async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                report(BroadcastVerification::Rejected)
            },
            move |txid, report| async move {
                tx.send((txid, report)).ok();
            },
        )
        .await;
        let elapsed = started.elapsed();
        assert_eq!(outcome, FollowUp::Proceed);
        assert!(
            elapsed < Duration::from_millis(150),
            "an accepted broadcast must not wait for the verifier (took {:?})",
            elapsed
        );
        let (retired, report) = tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .expect("the background verification must run to its verdict")
            .expect("report hook fired");
        assert_eq!(retired, TXID_HEX);
        assert_eq!(report.verification, BroadcastVerification::Rejected);
        assert!(
            started.elapsed() >= Duration::from_millis(300),
            "the verdict arrives only after the probe window"
        );
    }

    #[tokio::test]
    async fn accepted_and_present_hands_the_report_over_without_retiring() {
        // The hook sees every report (it records network evidence); the
        // retire decision is the hook's, keyed on the verdict.
        let (tx, rx) = tokio::sync::oneshot::channel::<PresenceReport>();
        let outcome = follow_up(
            BroadcastDisposition::Accepted,
            TXID_HEX.to_string(),
            |_txid| async {
                let mut r = report(BroadcastVerification::Confirmed);
                r.evidence = Some(NetworkEvidence::Seen);
                r
            },
            move |_txid, report| async move {
                tx.send(report).ok();
            },
        )
        .await;
        assert_eq!(outcome, FollowUp::Proceed);
        let report = tokio::time::timeout(Duration::from_secs(2), rx)
            .await
            .expect("hook runs")
            .expect("report");
        assert_eq!(report.verification, BroadcastVerification::Confirmed);
        assert_eq!(report.evidence, Some(NetworkEvidence::Seen));
    }

    #[tokio::test]
    async fn ambiguous_broadcast_is_verified_inline_and_a_rejection_fails_the_request() {
        // The one case that still blocks: the wallet could not tell whether the
        // tx went out. The verifier is AWAITED, and a definitive absence reaches
        // the hook BEFORE the handler answers with a failure.
        let fired = Arc::new(AtomicBool::new(false));
        let f = fired.clone();
        let started = Instant::now();
        let outcome = follow_up(
            BroadcastDisposition::Ambiguous,
            TXID_HEX.to_string(),
            |_txid| async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                report(BroadcastVerification::Rejected)
            },
            move |txid, report| async move {
                assert_eq!(txid, TXID_HEX);
                assert_eq!(report.verification, BroadcastVerification::Rejected);
                f.store(true, Ordering::SeqCst);
            },
        )
        .await;
        assert_eq!(outcome, FollowUp::Asked(Asked::Absent));
        assert!(
            started.elapsed() >= Duration::from_millis(200),
            "an ambiguous broadcast must wait for the verdict"
        );
        assert!(
            fired.load(Ordering::SeqCst),
            "the hook runs before the failure is returned"
        );
    }

    #[tokio::test]
    async fn ambiguous_broadcast_is_read_from_the_record_on_confirmed_or_inconclusive() {
        for (verdict, asked) in [
            (BroadcastVerification::Confirmed, Asked::Held),
            (BroadcastVerification::Inconclusive, Asked::Nothing),
        ] {
            let outcome = follow_up(
                BroadcastDisposition::Ambiguous,
                TXID_HEX.to_string(),
                move |_txid| async move { report(verdict) },
                move |_txid, _report| async move {},
            )
            .await;
            assert_eq!(outcome, FollowUp::Asked(asked));
        }
    }

    /// The payer is told of a contended payment by its own outcome (#746).
    #[tokio::test]
    async fn an_ambiguous_broadcast_a_broadcaster_contends_is_told_as_contended() {
        let outcome = follow_up(
            BroadcastDisposition::Ambiguous,
            TXID_HEX.to_string(),
            |_txid| async { report(BroadcastVerification::Contended) },
            |_txid, _report| async {},
        )
        .await;
        assert_eq!(outcome, FollowUp::Asked(Asked::Contended));
    }

    #[tokio::test]
    async fn nothing_broadcast_means_nothing_verified() {
        let probed = Arc::new(AtomicBool::new(false));
        let p = probed.clone();
        let outcome = follow_up(
            BroadcastDisposition::NotBroadcast,
            TXID_HEX.to_string(),
            move |_txid| async move {
                p.store(true, Ordering::SeqCst);
                report(BroadcastVerification::Rejected)
            },
            |_txid, _report| async {},
        )
        .await;
        assert_eq!(outcome, FollowUp::Proceed);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!probed.load(Ordering::SeqCst));
    }

    // ---- the report hook against real storage ------------------------------

    /// The exact storage the handler's hook runs against: an `unproven` tx
    /// (broadcast accepted), req `unmined`, one input locked, one change output.
    async fn seeded_storage() -> (StorageSqlx, i64, i64) {
        seeded_storage_with("unproven", "unmined").await
    }

    async fn seeded_storage_with(tx_status: &str, req_status: &str) -> (StorageSqlx, i64, i64) {
        use bsv_wallet_toolbox::WalletStorageWriter;

        let storage = crate::test_support::file_store().await;
        let storage_key = "02".to_string() + &"ab".repeat(32);
        storage
            .migrate("follow-up-tests", &storage_key)
            .await
            .expect("migrate");
        storage.make_available().await.expect("make_available");
        let identity = "02".to_string() + &"cd".repeat(32);
        let (user, _) = storage.find_or_insert_user(&identity).await.expect("user");
        let basket = storage
            .find_or_create_default_basket(user.user_id)
            .await
            .expect("basket");
        let now = chrono::Utc::now();
        let lock = hex::decode("76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac").unwrap();
        let parent_txid = "aa".repeat(32);

        let parent_id = sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
             VALUES (?, 'completed', 'parent', 0, 50000, 1, 0, 'parent', ?, X'01000000', ?, ?)",
        )
        .bind(user.user_id)
        .bind(&parent_txid)
        .bind(now)
        .bind(now)
        .write_on(&storage)
        .await
        .unwrap()
        .last_insert_rowid();
        let tx_id = sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
             VALUES (?, ?, 'ours', 1, -2000, 1, 0, 'ours', ?, X'01000000', ?, ?)",
        )
        .bind(user.user_id)
        .bind(tx_status)
        .bind(TXID_HEX)
        .bind(now)
        .bind(now)
        .write_on(&storage)
        .await
        .unwrap()
        .last_insert_rowid();
        let input_id = sqlx::query(
            "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, spent_by, provided_by, purpose, output_description, created_at, updated_at) \
             VALUES (?, ?, ?, 0, 50000, ?, ?, 'P2PKH', 0, 1, ?, 'storage', 'change', 'input', ?, ?)",
        )
        .bind(user.user_id)
        .bind(parent_id)
        .bind(basket.basket_id)
        .bind(&lock)
        .bind(&parent_txid)
        .bind(tx_id)
        .bind(now)
        .bind(now)
        .write_on(&storage)
        .await
        .unwrap()
        .last_insert_rowid();
        let own_id = sqlx::query(
            "INSERT INTO outputs (user_id, transaction_id, basket_id, vout, satoshis, locking_script, txid, type, spendable, change, provided_by, purpose, output_description, created_at, updated_at) \
             VALUES (?, ?, ?, 0, 48000, ?, ?, 'P2PKH', 1, 1, 'storage', 'change', 'our change', ?, ?)",
        )
        .bind(user.user_id)
        .bind(tx_id)
        .bind(basket.basket_id)
        .bind(&lock)
        .bind(TXID_HEX)
        .bind(now)
        .bind(now)
        .write_on(&storage)
        .await
        .unwrap()
        .last_insert_rowid();
        sqlx::query(
            "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
             VALUES (?, ?, 0, '{}', 0, '{}', X'01000000', ?, ?)",
        )
        .bind(TXID_HEX)
        .bind(req_status)
        .bind(now)
        .bind(now)
        .write_on(&storage)
        .await
        .unwrap();
        (storage, input_id, own_id)
    }

    async fn output_state(storage: &StorageSqlx, id: i64) -> (i64, Option<i64>) {
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
            .bind(id)
            .fetch_one(storage.pool())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn async_rejection_of_an_accepted_broadcast_retires_nothing() {
        use bsv_wallet_toolbox::services::mock::MockWalletServices;

        // The broadcaster accepted it (req `unmined`): a broadcaster took it.
        let (storage, input_id, own_id) = seeded_storage().await;
        let services = MockWalletServices::new();

        // Drive the exact handler wiring: an ACCEPTED broadcast whose
        // background verification comes back Rejected runs the report hook.
        // Until 0.7.2 the hook retired it (failed, input released); a
        // transaction a broadcaster took stays until a proof, a node verdict
        // or a competitor's checked proof (bsv-stack-lean #66; #24).
        let storage = Arc::new(storage);
        let services = Arc::new(services);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let (s, v) = (storage.clone(), services.clone());
        follow_up(
            BroadcastDisposition::Accepted,
            TXID_HEX.to_string(),
            |_txid| async { report(BroadcastVerification::Rejected) },
            move |txid, report| async move {
                apply_presence_report(&s, &*v, &hold(), &txid, &[], &report).await;
                done_tx.send(()).ok();
            },
        )
        .await;
        tokio::time::timeout(Duration::from_secs(5), done_rx)
            .await
            .expect("background hook runs")
            .expect("hook fired");

        let status: String = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
            .bind(TXID_HEX)
            .fetch_one(storage.pool())
            .await
            .unwrap();
        assert_eq!(status, "unproven");
        let req: String = sqlx::query_scalar("SELECT status FROM proven_tx_reqs WHERE txid = ?")
            .bind(TXID_HEX)
            .fetch_one(storage.pool())
            .await
            .unwrap();
        assert_eq!(req, "unmined");
        assert_eq!(
            output_state(&storage, input_id).await.0,
            0,
            "the input stays locked"
        );
        assert_eq!(
            output_state(&storage, own_id).await,
            (1, None),
            "change kept"
        );
    }

    #[tokio::test]
    async fn network_presence_credits_the_txid_and_its_ancestors_as_seen() {
        use bsv_wallet_toolbox::services::mock::MockWalletServices;
        use bsv_wallet_toolbox::PROVIDER_ARCADE_V2;

        let (storage, input_id, own_id) = seeded_storage().await;
        let ancestors = vec!["11".repeat(32), "22".repeat(32)];
        let mut r = report(BroadcastVerification::Confirmed);
        r.evidence = Some(NetworkEvidence::Seen);
        r.evidence_provider = PROVIDER_ARCADE_V2;
        apply_presence_report(
            &storage,
            &MockWalletServices::new(),
            &hold(),
            TXID_HEX,
            &ancestors,
            &r,
        )
        .await;

        let mut wanted = ancestors.clone();
        wanted.push(TXID_HEX.to_string());
        let seen = storage
            .broadcast_seen_for(PROVIDER_ARCADE_V2, &wanted)
            .await
            .unwrap();
        assert_eq!(
            seen.len(),
            3,
            "the txid and both ancestors qualify: {:?}",
            seen
        );
        // Another provider is not credited by an Arcade report.
        assert!(storage
            .broadcast_seen_for("TaalArcBeef", &wanted)
            .await
            .unwrap()
            .is_empty());
        // Nothing about the money changed.
        assert_eq!(output_state(&storage, input_id).await.0, 0);
        assert_eq!(output_state(&storage, own_id).await.0, 1);
        let status: String = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
            .bind(TXID_HEX)
            .fetch_one(storage.pool())
            .await
            .unwrap();
        assert_eq!(status, "unproven");

        // A mined verdict from the chain index credits everyone.
        let mut mined = report(BroadcastVerification::Confirmed);
        mined.evidence = Some(NetworkEvidence::Mined);
        apply_presence_report(
            &storage,
            &MockWalletServices::new(),
            &hold(),
            TXID_HEX,
            &[],
            &mined,
        )
        .await;
        let memory: String = sqlx::query_scalar(
            "SELECT status FROM broadcast_seen WHERE txid = ? AND provider = 'network'",
        )
        .bind(TXID_HEX)
        .fetch_one(storage.pool())
        .await
        .unwrap();
        assert_eq!(memory, "mined");
    }

    /// F5 of the #44 CLI review: every write of the follow-up after the
    /// door that fails is logged with the marker
    /// `post_broadcast_follow_up_write_failed`, the txid and the error,
    /// and never becomes the call's error (it has none to return).
    #[tokio::test]
    async fn a_failed_follow_up_write_is_logged_with_its_marker() {
        use bsv_wallet_toolbox::services::mock::MockWalletServices;
        let (markers, _guard) = crate::test_support::Markers::capture();
        let (storage, _, _) = seeded_storage().await;
        // A req the presence report would lift, so its write is attempted.
        sqlx::query("UPDATE proven_tx_reqs SET status = 'sending' WHERE txid = ?")
            .bind(TXID_HEX)
            .write_on(&storage)
            .await
            .unwrap();
        for table in [
            "broadcast_seen",
            "transactions",
            "proven_tx_reqs",
            "outputs",
        ] {
            for op in ["INSERT", "UPDATE"] {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "CREATE TRIGGER fault_{op}_{table} BEFORE {op} ON {table} \
                     BEGIN SELECT RAISE(ABORT, 'injected follow-up fault'); END"
                )))
                .write_on(&storage)
                .await
                .unwrap();
            }
        }
        let mut r = report(BroadcastVerification::Confirmed);
        r.evidence = Some(NetworkEvidence::Mined);
        apply_presence_report(
            &storage,
            &MockWalletServices::new(),
            &hold(),
            TXID_HEX,
            &["11".repeat(32)],
            &r,
        )
        .await;
        assert!(
            retire_rejected_broadcast(&storage, &MockWalletServices::new(), TXID_HEX)
                .await
                .is_none()
        );
        let failed = markers.named("post_broadcast_follow_up_write_failed");
        assert_eq!(
            failed.len(),
            4,
            "the presence, the mined evidence, the ancestors and the retire"
        );
        for line in failed {
            assert_eq!(line.txid.as_deref(), Some(TXID_HEX));
            assert!(line.error.is_some_and(|e| !e.is_empty()));
        }
    }

    #[tokio::test]
    async fn a_held_or_inconclusive_report_touches_nothing() {
        use bsv_wallet_toolbox::services::mock::MockWalletServices;

        let (storage, input_id, own_id) = seeded_storage().await;
        for verdict in [
            BroadcastVerification::Confirmed,
            BroadcastVerification::Inconclusive,
        ] {
            let mut r = report(verdict);
            r.network_absent = true;
            apply_presence_report(
                &storage,
                &MockWalletServices::new(),
                &hold(),
                TXID_HEX,
                &[],
                &r,
            )
            .await;
        }
        assert_eq!(output_state(&storage, input_id).await.0, 0);
        assert_eq!(output_state(&storage, own_id).await.0, 1);
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM broadcast_seen WHERE txid = ?")
            .bind(TXID_HEX)
            .fetch_one(storage.pool())
            .await
            .unwrap();
        assert_eq!(rows, 0, "no evidence, no memory row");
    }

    /// Retire a seed with no accepting word: `sending` for both transaction and
    /// request. Toolbox 0.13.0 retires transactions in `sending` or `unproven`,
    /// while toolbox #177's D1 rule refuses any accepting word.
    /// `MockWalletServices` defaults to a successful status response with no
    /// results, so the alive check does not promote this `sending` transaction.
    #[tokio::test]
    async fn retire_keeps_an_input_the_chain_cannot_vouch_for() {
        use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};

        let (storage, input_id, _own_id) = seeded_storage_with("sending", "sending").await;
        let services = MockWalletServices::builder()
            .is_utxo_response(MockResponse::Success(false))
            .build();
        let outcome = retire_rejected_broadcast(&storage, &services, TXID_HEX).await;
        assert_eq!(
            outcome,
            Some(RetireOutcome::Retired {
                restored: 0,
                kept: 1
            })
        );
        let (spendable, spent_by) = output_state(&storage, input_id).await;
        assert_eq!(spendable, 0, "an unknown never releases money");
        assert!(spent_by.is_some());
    }

    #[tokio::test]
    async fn retire_of_an_unknown_txid_is_a_logged_noop() {
        use bsv_wallet_toolbox::services::mock::MockWalletServices;

        let (storage, input_id, _own_id) = seeded_storage().await;
        let outcome =
            retire_rejected_broadcast(&storage, &MockWalletServices::new(), &"ee".repeat(32)).await;
        assert_eq!(outcome, None);
        assert_eq!(output_state(&storage, input_id).await.0, 0);
    }
}
