//! A post the daemon's send loop had taken up before `release-held` ran:
//! the command reads the payment again after the retire and ends the hold
//! only on a retired payment (its request `invalid`, its transaction
//! `failed`); the close step opens again a hold the operator ended whose
//! payment is alive again; a retire that faults gives the claimed request
//! its word back. The loop's writes land through the store's test seam
//! ([`crate::store::refusal_hold::seam`]) or a plain write after the
//! release. Real SQLite, the toolbox's `MockWalletServices`, and local HTTP
//! fixtures ([`Fixture`]) for the broadcaster and the chain index; nothing
//! reaches the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;

use super::{ended, held, locked_input, opts, payment, row_of, set_req, set_tx, user_of, NOW};
use crate::broadcast_verify::BroadcastVerifier;
use crate::refusal_hold::release::{Refusal, Releaser, Verdict};
use crate::refusal_hold::{close_ended, end_hold, CloseReport, EndedBy};
use crate::store::refusal_hold::seam::{self, At};
use crate::test_support::holds::beaten;
use crate::test_support::{fixture_txid, Fixture, Markers};
use crate::tracker_host::tests::{header, header_with_hash, insert_tx, wallet_storage};
use crate::tracker_host::TickOptions;

/// The broadcaster's own negative.
const REJECTED: &str = r#"{"txid":"x","txStatus":"REJECTED"}"#;
/// A chain index's clean 404.
const NOT_FOUND: &str = r#"{"error":"not found"}"#;

/// A local port answering `status` and `body` on the verifier's paths for
/// `t` ([`Fixture`]), 404 on any other.
async fn answering(t: &str, status: u16, body: &str) -> Fixture {
    let paths = [
        format!("/tx/{t}"),
        format!("/v1/tx/{t}"),
        format!("/tx/hash/{t}"),
    ];
    let body = &crate::test_support::named(body, t);
    let routes: Vec<(&str, u16, &str)> = paths
        .iter()
        .map(|p| (p.as_str(), status, &body[..]))
        .collect();
    Fixture::start(&routes, 404).await
}

/// `release-held --execute <t>` over the definitive absence, at [`NOW`].
async fn release(storage: &StorageSqlx, t: &str) -> anyhow::Result<Verdict> {
    release_over(storage, &MockWalletServices::new(), t).await
}

/// [`release`] with the wallet library's status sources answering as
/// `services` does.
async fn release_over(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    t: &str,
) -> anyhow::Result<Verdict> {
    release_at(storage, services, &opts(), t).await
}

/// [`release_over`] under the pass's options `tick`.
async fn release_at(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    tick: &TickOptions,
    t: &str,
) -> anyhow::Result<Verdict> {
    let (b, c) = (
        answering(t, 200, REJECTED).await,
        answering(t, 404, NOT_FOUND).await,
    );
    let verifier = BroadcastVerifier::explicit(true, &b.base, Some(&c.base));
    let releaser = Releaser {
        storage,
        services,
        verifier: &verifier,
        tick,
        absence_minutes: 30,
    };
    releaser.release(t, NOW).await
}

/// A held payment of ours, seed `seed`, `sending` with its request
/// `unsent` and one locked input of 5,000 (the coin of seed `seed + 100`,
/// vout 0): (storage, its txid, the coin's outpoint as place 4 keys it).
async fn a_hold(seed: u8) -> (StorageSqlx, String, (String, i64)) {
    let (storage, _) = wallet_storage().await;
    let t = payment(&storage, seed, "sending", "unsent", 5_000).await;
    // Its one post, before the hold, refused by the broadcaster it went to.
    let refused = [("ArcadeV2", crate::test_support::posts::Said::Refused)];
    crate::test_support::posts::posted(&storage, &t, NOW - 1_200, &refused).await;
    held(&storage, &t).await;
    (storage, t, (fixture_txid(seed.wrapping_add(100)), 0))
}

/// The hold ended `operator` by a release of `t` at [`NOW`].
async fn released(storage: &StorageSqlx, t: &str) {
    let verdict = release(storage, t).await.unwrap();
    assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
    assert_eq!(ended(storage, t).await.1.as_deref(), Some("operator"));
}

/// Whether the gate's hold list (the map place 4 reads) names `coin`.
async fn the_gate_holds(storage: &StorageSqlx, coin: &(String, i64)) -> bool {
    let (kept, _) = crate::store::refusal_hold::kept_now(storage, NOW)
        .await
        .unwrap();
    kept.listed.contains_key(coin)
}

/// `(spendable, spent_by)` of `coin`'s output.
async fn column(storage: &StorageSqlx, coin: &(String, i64)) -> (i64, Option<i64>) {
    sqlx::query_as(
        "SELECT o.spendable, o.spent_by FROM outputs o JOIN transactions s \
         ON s.transaction_id = o.transaction_id WHERE s.txid = ? AND o.vout = ?",
    )
    .bind(&coin.0)
    .bind(coin.1)
    .fetch_one(storage.pool())
    .await
    .unwrap()
}

/// The words of `t`'s request, and its history.
async fn request(storage: &StorageSqlx, t: &str) -> (String, String) {
    sqlx::query_as("SELECT status, history FROM proven_tx_reqs WHERE txid = ?")
        .bind(t)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// The close step at `at`, over a header service that answers nothing.
async fn close_at(storage: &StorageSqlx, at: i64) -> CloseReport {
    let services = MockWalletServices::builder().build();
    close_ended(storage, &services, &opts(), at).await.unwrap()
}

/// F1: a post that took the payment up between the claim and the re-read
/// (after the retire's own writes): the request reads `sending` (the
/// loop's flip) or the payment is live (its accepting word). The hold stays
/// open, the refusal is `sending` with its clause, no release note is
/// written, and the gate's list still holds the coin whatever its column
/// reads (T22 pins that a listed input whose column flipped is never
/// offered).
#[tokio::test]
async fn release_held_keeps_the_hold_of_a_payment_a_post_took_up_during_the_retire() {
    for (seed, (req, tx)) in [
        (0x81, ("sending", "sending")),
        (0x82, ("unmined", "unproven")),
    ] {
        let (storage, t, coin) = a_hold(seed).await;
        seam::set(&t, At::AfterTheRetire(req, tx));
        let verdict = release(&storage, &t).await.unwrap();
        let refusal = Refusal::PostedWhileReleasing(tx.to_string(), req.to_string());
        assert_eq!(verdict, Verdict::Refused(refusal.clone()), "{req}");
        assert_eq!(refusal.code(), "sending");
        assert_eq!(
            refusal.message(&t),
            format!(
                "release-held refused: {t}'s request reads {req}, its transaction {tx}: a post \
                 of it is in flight. It was taken up by a post while the release ran, and its \
                 hold stands; run release-held again after the post's word"
            )
        );
        assert_eq!(
            ended(&storage, &t).await.1,
            None,
            "{req}: the hold stays open"
        );
        let (_, history) = request(&storage, &t).await;
        assert!(!history.contains("operatorRelease"), "{req}: {history}");
        println!(
            "{req}/{tx}: the coin's column {:?}",
            column(&storage, &coin).await
        );
        assert!(
            the_gate_holds(&storage, &coin).await,
            "{req}: held at the gate"
        );
    }
}

/// F3: a retire that faults after the claim puts the request back to the
/// word the claim read, releases nothing (the error says so) and leaves the
/// hold open, the payment and its coin as they were.
#[tokio::test]
async fn release_held_gives_the_claimed_request_back_when_the_retire_faults() {
    let (storage, t, coin) = a_hold(0x83).await;
    seam::set(&t, At::RetireFaults);
    let err = release(&storage, &t).await.expect_err("the retire faults");
    let text = format!("{err:#}");
    assert!(text.contains("nothing was released"), "{text}");
    assert!(text.contains("its request is back to unsent"), "{text}");
    assert_eq!(request(&storage, &t).await.0, "unsent", "the claim undone");
    let tx: String = sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(&t)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(tx, "sending");
    assert_eq!(ended(&storage, &t).await.1, None, "the hold stays open");
    let row = row_of(&storage, &t).await;
    assert_eq!(column(&storage, &coin).await, (0, Some(row)));
}

/// The definitive absence at the verifier, while one of the wallet library's
/// own status sources does not answer: `not_answered`, naming what did not
/// answer. The hold stands, and the payment, its request and its coin are as
/// they were; asked again with every source answering, it is released.
#[tokio::test]
async fn release_held_keeps_the_hold_while_a_status_source_does_not_answer() {
    use bsv_wallet_toolbox::services::mock::{MockErrorKind, MockResponse};
    let (storage, t, coin) = a_hold(0x84).await;
    let down = MockWalletServices::builder()
        .get_status_for_txids_response(MockResponse::Error(
            MockErrorKind::NetworkError,
            "no answer".to_string(),
        ))
        .build();
    let verdict = release_over(&storage, &down, &t).await.unwrap();
    let Verdict::Refused(refusal) = verdict else {
        panic!("released with a source down: {verdict:?}");
    };
    assert_eq!(refusal.code(), "not_answered");
    let message = refusal.message(&t);
    assert!(message.contains("not every status source"), "{message}");
    assert_eq!(request(&storage, &t).await.0, "unsent");
    assert_eq!(ended(&storage, &t).await.1, None, "the hold stands");
    let row = row_of(&storage, &t).await;
    assert_eq!(column(&storage, &coin).await, (0, Some(row)));
    released(&storage, &t).await;
}

/// A status source that holds each of `known` in turn (`None`, nothing), the
/// last one ever after.
fn status_source(known: &[Option<&str>]) -> MockWalletServices {
    use bsv_wallet_toolbox::services::mock::MockResponse;
    use bsv_wallet_toolbox::services::{GetStatusForTxidsResult, TxStatusDetail};
    let answer = |known: &Option<&str>| {
        let held = known.map(|txid| TxStatusDetail {
            txid: txid.to_string(),
            status: "known".to_string(),
            depth: None,
            merkle_path: None,
            block_height: None,
            block_hash: None,
        });
        MockResponse::Success(GetStatusForTxidsResult {
            name: "MockProvider".to_string(),
            status: "success".to_string(),
            error: None,
            results: held.into_iter().collect(),
        })
    };
    MockWalletServices::builder()
        .get_status_for_txids_response(MockResponse::Sequence(known.iter().map(answer).collect()))
        .build()
}

/// A `sending` payment of ours, long past the absence minutes.
async fn an_old_parent(storage: &StorageSqlx, seed: u8) -> String {
    use bsv_wallet_toolbox::WriteOne;
    let parent = fixture_txid(seed);
    insert_tx(storage, user_of(storage).await, &parent, "sending").await;
    sqlx::query("UPDATE transactions SET created_at = '2020-01-01T00:00:00+00:00' WHERE txid = ?")
        .bind(&parent)
        .write_on(storage)
        .await
        .unwrap();
    parent
}

/// The status source holds the held payment's parent at the judged dry run and
/// not a moment later: what goes is what was judged. The parent, and a payment
/// built on it that a broadcaster took, were judged by nobody and stand.
#[tokio::test]
async fn release_held_retires_from_the_judged_root_and_climbs_no_higher() {
    let (storage, t, _) = a_hold(0x86).await;
    let (parent, taken) = (an_old_parent(&storage, 0x87).await, fixture_txid(0x88));
    let user = user_of(&storage).await;
    insert_tx(&storage, user, &taken, "unproven").await;
    set_req(&storage, &taken, "unmined").await;
    locked_input(&storage, &parent, 0, 1_000, &t).await;
    locked_input(&storage, &parent, 1, 1_000, &taken).await;
    let services = status_source(&[Some(&parent), None]);
    let verdict = release_over(&storage, &services, &t).await.unwrap();
    assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
    let word = |txid: String| {
        let pool = storage.pool().clone();
        async move {
            crate::store::refusal_hold::tx_status(&pool, &txid)
                .await
                .unwrap()
        }
    };
    assert_eq!(word(t).await.as_deref(), Some("failed"), "judged");
    assert_eq!(word(taken).await.as_deref(), Some("unproven"), "taken");
    assert_eq!(word(parent).await.as_deref(), Some("sending"), "not judged");
}

/// The judged dry run finds an older payment, which the held one is built on,
/// at a status source: refused `seen`, naming the older one, nothing retired
/// and nothing freed. The next run judges again, and releases the held one
/// alone. Of the held payment itself the answer stays that it is known, and
/// the next run reads that word on record.
#[tokio::test]
async fn release_held_names_the_older_payment_the_network_has_and_judges_again() {
    let (storage, t, coin) = a_hold(0x89).await;
    let older = an_old_parent(&storage, 0x8a).await;
    locked_input(&storage, &older, 0, 1_000, &t).await;
    let seen = Some(older.as_str());
    let services = status_source(&[None, seen, seen, None]);
    let verdict = release_over(&storage, &services, &t).await.unwrap();
    let refusal = Refusal::OlderSeen(older.clone());
    assert_eq!(verdict, Verdict::Refused(refusal.clone()));
    assert_eq!(refusal.code(), "seen");
    assert_eq!(
        refusal.message(&t),
        format!(
            "release-held refused: a status source has {older}, an older payment that {t} is \
             built on, in a mempool or on chain. Nothing is released and its hold stays; run \
             release-held again: it judges {t} anew"
        )
    );
    assert_eq!(request(&storage, &t).await.0, "unsent");
    assert_eq!(ended(&storage, &t).await.1, None, "the hold stands");
    let row = row_of(&storage, &t).await;
    assert_eq!(column(&storage, &coin).await, (0, Some(row)));
    let again = release_over(&storage, &services, &t).await.unwrap();
    assert!(matches!(again, Verdict::Released(_)), "{again:?}");

    let (storage, t, _) = a_hold(0x8b).await;
    let services = status_source(&[Some(&t), None]);
    for code in ["seen", "taken"] {
        let verdict = release_over(&storage, &services, &t).await.unwrap();
        let Verdict::Refused(refusal) = verdict else {
            panic!("released: {verdict:?}");
        };
        assert_eq!(refusal.code(), code);
        let message = refusal.message(&t);
        let ends = "Its hold stays until its proof or a competitor's checked proof";
        assert!(message.ends_with(ends), "{message}");
        assert_eq!(ended(&storage, &t).await.1, None, "the hold stands");
    }
}

/// A held payment built on one a competitor beat, at `SPEND_DEPTH` 2: while
/// the competitor's block is the tip the release is refused `below_depth`,
/// naming the beaten payment, and the hold, the payment and its coin are as
/// they were; one block on, it is released. The store's first open is on
/// record before the payment is beaten: one beaten before it is left as it
/// was, with no hold of the road.
#[tokio::test]
async fn release_held_is_refused_until_the_competitor_is_at_the_spend_depth() {
    let (storage, t, coin) = a_hold(0x86).await;
    crate::store::first_open(&storage).await.unwrap();
    let parent = payment(&storage, 0x87, "sending", "unsent", 1_000).await;
    locked_input(&storage, &parent, 0, 3_000, &t).await;
    let contested = fixture_txid(0x88);
    let competitor = beaten(&storage, &parent, &[(&contested, 0)], 900).await;
    let two = TickOptions {
        spend_depth: 2,
        ..opts()
    };
    let tip_at = |tip: u32, root: &str| {
        let services = MockWalletServices::new();
        services.set_header_for_height(header(900, &competitor, 0));
        services.set_tip_header(header_with_hash(tip, root, 0));
        services
    };

    let short = tip_at(900, &competitor);
    let verdict = release_at(&storage, &short, &two, &t).await.unwrap();
    let Verdict::Refused(refusal) = verdict else {
        panic!("released one block short of the depth: {verdict:?}");
    };
    assert_eq!(refusal.code(), "below_depth");
    let message = refusal.message(&t);
    assert!(message.contains(&parent), "{message}");
    assert_eq!(ended(&storage, &t).await.1, None, "the hold stands");
    assert_eq!(request(&storage, &t).await.0, "unsent");
    let row = row_of(&storage, &t).await;
    assert_eq!(column(&storage, &coin).await, (0, Some(row)));

    let deep = tip_at(901, &"0c".repeat(32));
    let verdict = release_at(&storage, &deep, &two, &t).await.unwrap();
    assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
}

/// Write `t`'s request and transaction live, as the send loop's accepting
/// word writes them.
async fn posted(storage: &StorageSqlx, t: &str) {
    set_req(storage, t, "unmined").await;
    set_tx(storage, t, "unproven").await;
}

/// F2: a hold the operator ended whose payment a post wrote live after the
/// release is opened again by the next close step: the same row, one line
/// at error naming the two words, logged once, and the coin (its column
/// spendable, as the retire gave it back) in the gate's list again.
#[tokio::test]
async fn the_close_step_opens_again_a_released_hold_whose_payment_was_posted() {
    let (storage, t, coin) = a_hold(0x84).await;
    released(&storage, &t).await;
    assert!(!the_gate_holds(&storage, &coin).await, "released");
    posted(&storage, &t).await;
    let (markers, _guard) = Markers::capture();
    let report = close_at(&storage, NOW + 60).await;
    assert_eq!(ended(&storage, &t).await, (None, None), "open again");
    assert_eq!(
        (report.open, report.open_satoshis),
        (1, 5_000),
        "{report:?}"
    );
    let lines = markers.named("refusal_hold_reopened_after_release");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].level, Some(tracing::Level::ERROR));
    for (field, want) in [("tx_status", "unproven"), ("req_status", "unmined")] {
        assert_eq!(lines[0].fields.get(field).map(String::as_str), Some(want));
    }
    assert_eq!(
        column(&storage, &coin).await.0,
        1,
        "its column reads spendable"
    );
    assert!(
        the_gate_holds(&storage, &coin).await,
        "held at the gate again"
    );
    close_at(&storage, NOW + 120).await;
    let again = markers.named("refusal_hold_reopened_after_release");
    assert_eq!(again.len(), 1, "logged once");
}

/// F2's bounds: a hold the operator ended whose payment stays failed, and
/// one ended `proof` or `competitor` (its payment's words live), are left
/// as they are; nothing is logged.
#[tokio::test]
async fn the_close_step_leaves_a_released_hold_that_stays_failed_and_other_ends() {
    let (markers, _guard) = Markers::capture();
    let cases = [
        (0x85, EndedBy::Operator, false),
        (0x86, EndedBy::Proof, true),
        (0x87, EndedBy::Competitor, true),
    ];
    for (seed, by, live) in cases {
        let (storage, t, _) = a_hold(seed).await;
        if by == EndedBy::Operator {
            released(&storage, &t).await;
        } else {
            assert!(end_hold(&storage, &t, by, NOW).await.unwrap());
        }
        if live {
            posted(&storage, &t).await;
        }
        close_at(&storage, NOW + 60).await;
        let ended_by = ended(&storage, &t).await.1;
        assert_eq!(ended_by.as_deref(), Some(by.as_str()), "{seed:#x}");
    }
    let lines = markers.named("refusal_hold_reopened_after_release");
    assert!(lines.is_empty(), "{lines:?}");
}

/// The look-back is the hold's whole life: a hold the operator ended long
/// before its payment's post lands (a daemon stopped and started again a
/// month later) is opened again by the close step, its line logged once.
#[tokio::test]
async fn the_close_step_opens_again_a_hold_released_a_month_before_the_post() {
    let (storage, t, coin) = released_then_posted(0x88).await;
    let (markers, _guard) = Markers::capture();
    close_at(&storage, NOW + 30 * 86_400).await;
    open_again_once(&storage, &t, &coin, &markers).await;
}

/// A hold of seed `seed` the operator released, its payment then written
/// live by a post ([`posted`]): (storage, its txid, its coin).
async fn released_then_posted(seed: u8) -> (StorageSqlx, String, (String, i64)) {
    let (storage, t, coin) = a_hold(seed).await;
    released(&storage, &t).await;
    posted(&storage, &t).await;
    (storage, t, coin)
}

/// `t`'s hold is open again, `coin` in the gate's list again, and one
/// `refusal_hold_reopened_after_release` line at error is logged.
async fn open_again_once(storage: &StorageSqlx, t: &str, coin: &(String, i64), markers: &Markers) {
    assert_eq!(ended(storage, t).await, (None, None), "open again");
    assert!(
        the_gate_holds(storage, coin).await,
        "held at the gate again"
    );
    let lines = markers.named("refusal_hold_reopened_after_release");
    let one_at_error = matches!(lines.as_slice(), [l] if l.level == Some(tracing::Level::ERROR));
    assert!(one_at_error, "one line at error: {lines:?}");
}

/// The close step's read over the hold table ([`HOLD_ROWS`]): the plan
/// SQLite takes with the operator's ended holds read (whenever they ended)
/// is the plan of the open holds' read alone: one scan of the hold table,
/// the payment's two words read by index for the row and for the filter
/// that fetches only a released hold whose payment is alive again; the
/// whole-life look-back adds no scan. The plan is printed for the record.
///
/// [`HOLD_ROWS`]: crate::store::refusal_hold::HOLD_ROWS
#[tokio::test]
async fn the_whole_life_look_back_takes_the_open_holds_plan() {
    let (storage, t, _) = a_hold(0x89).await;
    released(&storage, &t).await;
    let plan = |released: bool| {
        let sql = format!(
            "EXPLAIN QUERY PLAN {}",
            crate::store::refusal_hold::HOLD_ROWS
        );
        let pool = storage.pool().clone();
        async move {
            let rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
                .bind(released)
                .fetch_all(&pool)
                .await
                .unwrap();
            rows.into_iter().map(|r| r.3).collect::<Vec<_>>()
        }
    };
    let (whole_life, open_alone) = (plan(true).await, plan(false).await);
    println!("{whole_life:#?}");
    assert_eq!(whole_life, open_alone);
    let scans: Vec<&String> = whole_life
        .iter()
        .filter(|d| d.starts_with("SCAN"))
        .collect();
    assert_eq!(
        scans.len(),
        1,
        "one scan, of the hold table: {whole_life:?}"
    );
    assert!(scans[0].starts_with("SCAN h"), "{whole_life:?}");
    for table in ["t", "r"] {
        assert!(
            whole_life
                .iter()
                .any(|d| d.starts_with(&format!("SEARCH {table} USING")) && d.contains("INDEX")),
            "{table} read by index: {whole_life:?}"
        );
    }
}

/// A payment left `failed` with its request `sending` (a release that met
/// a post) is a breach whose line says that state: its hold stands.
#[tokio::test]
async fn the_breach_line_names_a_release_that_met_a_post() {
    let (storage, t, _) = a_hold(0x8a).await;
    set_tx(&storage, &t, "failed").await;
    set_req(&storage, &t, "sending").await;
    let (markers, _guard) = Markers::capture();
    let report = close_at(&storage, NOW + 60).await;
    assert_eq!(report.breaches, [t.as_str()]);
    assert_eq!(ended(&storage, &t).await, (None, None), "the hold stands");
    let lines = markers.named("refusal_hold_breach");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        lines[0].message.as_deref(),
        Some(
            "a held payment reads failed with its request sending: a release that met a post; \
             its hold stands"
        )
    );
}

/// The close step alone at `interval` seconds, run for `for_ms`
/// milliseconds on the test's own task (one step a whole interval after
/// its start), its clock at `at`.
async fn the_pass_off_for(storage: &StorageSqlx, at: i64, for_ms: u64) {
    let (services, tick) = (MockWalletServices::builder().build(), opts());
    let clock = crate::tracker_host::tests::FixedClock(u64::try_from(at).unwrap());
    let mut ticks = crate::broadcast_reconcile::LoopTicks::new(storage, 1).await;
    let alone =
        crate::broadcast_reconcile::close_step_alone(storage, &services, &clock, &tick, &mut ticks);
    let ran = tokio::time::timeout(std::time::Duration::from_millis(for_ms), alone).await;
    assert!(ran.is_err(), "the step alone never returns");
}

/// Row 1: with the served pass off (`BROADCAST_RECONCILE=0`) the loop runs
/// the close step alone at its interval: a hold the operator ended whose
/// payment a post wrote live is open again after one interval, its error
/// line logged once over two intervals.
#[tokio::test]
async fn with_the_pass_off_a_released_hold_whose_payment_was_posted_is_open_again() {
    let (storage, t, coin) = released_then_posted(0x8b).await;
    let (markers, _guard) = Markers::capture();
    the_pass_off_for(&storage, NOW + 60, 1_500).await;
    open_again_once(&storage, &t, &coin, &markers).await;
    the_pass_off_for(&storage, NOW + 120, 1_500).await;
    let again = markers.named("refusal_hold_reopened_after_release");
    assert_eq!(again.len(), 1, "logged once");
}

/// Row 1's cost: with no hold on record the loop with the pass off reads
/// the record's tables' existence and nothing else. The store here has no
/// table at all, so any read past `sqlite_master` fails and its fault is
/// logged at warn: over two intervals no line of any kind is logged and no
/// table is created.
#[tokio::test]
async fn with_the_pass_off_and_no_hold_only_the_existence_check_is_read() {
    let storage = crate::test_support::file_store().await;
    let lines = Lines::default();
    let _guard = lines.capture();
    the_pass_off_for(&storage, NOW, 2_500).await;
    let logged = lines.0.lock().unwrap().clone();
    assert!(logged.is_empty(), "{logged:?}");
    let tables: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(tables, 0, "no table created");
}

/// Every line logged on this thread while a [`Lines::capture`] guard
/// lives, by level and fields, whatever its target.
#[derive(Clone, Default)]
struct Lines(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl Lines {
    fn capture(&self) -> tracing::subscriber::DefaultGuard {
        use tracing_subscriber::layer::SubscriberExt;
        crate::test_support::init();
        let subscriber = tracing_subscriber::registry().with(self.clone());
        tracing::subscriber::set_default(subscriber)
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Lines {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let mut marked = crate::test_support::Marked::default();
        event.record(&mut marked);
        let line = format!("{} {:?}", event.metadata().level(), marked.fields);
        self.0.lock().unwrap().push(line);
    }
}

/// Two held payments, one built on the other: a release of the older is
/// refused, naming the newer, which may still be mined with the older's bytes.
/// The newer is released first, alone, and then the older. Nothing is left
/// that nobody can end.
#[tokio::test]
async fn release_held_ends_the_newest_first_and_never_under_one_still_held() {
    let (storage, newer, coin) = a_hold(0x8c).await;
    let older = payment(&storage, 0x8d, "sending", "unsent", 1_000).await;
    use bsv_wallet_toolbox::WriteOne;
    sqlx::query("UPDATE transactions SET created_at = '2020-01-01T00:00:00+00:00' WHERE txid = ?")
        .bind(&older)
        .write_on(&storage)
        .await
        .unwrap();
    locked_input(&storage, &older, 0, 1_000, &newer).await;
    let refused = [("ArcadeV2", crate::test_support::posts::Said::Refused)];
    crate::test_support::posts::posted(&storage, &older, NOW - 1_200, &refused).await;
    held(&storage, &older).await;

    let verdict = release(&storage, &older).await.unwrap();
    let Verdict::Refused(refusal) = verdict else {
        panic!("released: {verdict:?}");
    };
    assert_eq!(refusal.code(), "post_unanswered");
    assert!(refusal.message(&older).contains(&newer));
    let row = row_of(&storage, &newer).await;
    assert_eq!(column(&storage, &coin).await, (0, Some(row)));
    assert_eq!(ended(&storage, &newer).await.1, None, "the newer is held");

    released(&storage, &newer).await;
    assert_eq!(ended(&storage, &older).await.1, None, "the older is held");
    released(&storage, &older).await;
}

/// A held payment that is failed already frees its coins with no retire: not
/// while one built on it may still be mined.
#[tokio::test]
async fn release_held_keeps_a_failed_payment_with_a_taken_one_built_on_it() {
    let (storage, t, coin) = a_hold(0x8e).await;
    let taken = fixture_txid(0x8f);
    insert_tx(&storage, user_of(&storage).await, &taken, "unproven").await;
    set_req(&storage, &taken, "unmined").await;
    locked_input(&storage, &t, 0, 1_000, &taken).await;
    set_tx(&storage, &t, "failed").await;
    set_req(&storage, &t, "invalid").await;
    let verdict = release(&storage, &t).await.unwrap();
    let Verdict::Refused(refusal) = verdict else {
        panic!("released: {verdict:?}");
    };
    assert_eq!(refusal.code(), "taken");
    assert!(refusal.message(&t).contains(&taken));
    assert_eq!(ended(&storage, &t).await.1, None, "the hold stands");
    assert!(the_gate_holds(&storage, &coin).await);
}
