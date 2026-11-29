//! A post the daemon's send loop had taken up before `release-held` ran:
//! the command reads the payment again after the retire and ends the hold
//! only on a retired payment (its request `invalid`, its transaction
//! `failed`); the close step opens again a hold the operator ended whose
//! payment is alive again; a retire that faults gives the claimed request
//! its word back. The loop's writes land through the store's test seam
//! ([`crate::store::refusal_hold::seam`]) or a plain write after the
//! release. Real SQLite, the toolbox's `MockWalletServices`, and local HTTP
//! fixtures on `127.0.0.1:0` for the broadcaster and the chain index;
//! nothing reaches the network.

use axum::http::StatusCode;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;

use super::{ended, held, opts, payment, row_of, set_req, set_tx, NOW};
use crate::broadcast_verify::BroadcastVerifier;
use crate::refusal_hold::release::{Refusal, Releaser, Verdict};
use crate::refusal_hold::{close_ended, end, CloseReport, EndedBy, RELEASED_LOOKBACK_SECS};
use crate::store::refusal_hold::seam::{self, At};
use crate::test_support::{fixture_txid, Markers};
use crate::tracker_host::tests::wallet_storage;

/// The broadcaster's own negative.
const REJECTED: (StatusCode, &str) = (StatusCode::OK, r#"{"txid":"x","txStatus":"REJECTED"}"#);
/// A chain index's clean 404.
const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, r#"{"error":"not found"}"#);

/// A local port answering `code` and `body` on the verifier's paths.
async fn answering((code, body): (StatusCode, &'static str)) -> String {
    let handler = move || async move {
        let mut resp = axum::response::Response::new(axum::body::Body::from(body));
        *resp.status_mut() = code;
        resp.headers_mut().insert(
            reqwest::header::CONTENT_TYPE.as_str(),
            "application/json".parse().unwrap(),
        );
        resp
    };
    let app = axum::Router::new()
        .route("/tx/{txid}", axum::routing::get(handler))
        .route("/v1/tx/{txid}", axum::routing::get(handler))
        .route("/tx/hash/{txid}", axum::routing::get(handler));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    base
}

/// `release-held --execute <t>` over the definitive absence, at [`NOW`].
async fn release(storage: &StorageSqlx, t: &str) -> anyhow::Result<Verdict> {
    let (b, c) = (answering(REJECTED).await, answering(NOT_FOUND).await);
    let verifier = BroadcastVerifier::explicit(true, &b, Some(&c));
    let (services, tick) = (MockWalletServices::new(), opts());
    let releaser = Releaser {
        storage,
        services: &services,
        verifier: &verifier,
        tick: &tick,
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
    let held = crate::store::refusal_hold::held_inputs(storage.pool());
    held.await.unwrap().contains_key(coin)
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

/// F2's bounds: a hold the operator ended whose payment stays failed, one
/// ended `proof` or `competitor` (its payment's words live), and one the
/// operator ended more than [`RELEASED_LOOKBACK_SECS`] before the step are
/// left as they are; nothing is logged.
#[tokio::test]
async fn the_close_step_leaves_a_released_hold_that_stays_failed_and_other_ends() {
    let (markers, _guard) = Markers::capture();
    let (storage, t, _) = a_hold(0x85).await;
    released(&storage, &t).await;
    close_at(&storage, NOW + 60).await;
    assert_eq!(ended(&storage, &t).await.1.as_deref(), Some("operator"));
    for (seed, by) in [(0x86, EndedBy::Proof), (0x87, EndedBy::Competitor)] {
        let (storage, t, _) = a_hold(seed).await;
        assert!(end(&storage, &t, by, NOW).await.unwrap());
        posted(&storage, &t).await;
        close_at(&storage, NOW + 60).await;
        assert_eq!(ended(&storage, &t).await.1.as_deref(), Some(by.as_str()));
    }
    let (storage, t, _) = a_hold(0x88).await;
    released(&storage, &t).await;
    posted(&storage, &t).await;
    close_at(&storage, NOW + RELEASED_LOOKBACK_SECS + 1).await;
    assert_eq!(ended(&storage, &t).await.1.as_deref(), Some("operator"));
    let lines = markers.named("refusal_hold_reopened_after_release");
    assert!(lines.is_empty(), "{lines:?}");
}
