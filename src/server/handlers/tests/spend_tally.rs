//! #414 L6: the spend's row over a broadcast, for a page the seed does not
//! list: a broadcast cleanly refused and retired, its bytes never
//! answered, leaves the tally as it found it; one posted into a fault at
//! every broadcaster stays in it, retired or not (#692); an accepted one
//! keeps its txid.

use super::mutants::{Post, Presence, World};
use crate::store::origin_grants::{self as grants, Granting, Power};
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::time::Duration;

/// The page asked per power, its month's ceiling `amount`, every post a
/// fault.
async fn page(presence: Presence, amount: i64) -> World {
    posting(Post::Fault, presence, amount).await
}

/// The same, every post answered `post`.
async fn posting(post: Post, presence: Presence, amount: i64) -> World {
    let w = World::posting(post, presence, false, None).await;
    let granting = Granting {
        originator: "handler.test",
        power: &Power::Spending,
        amount: Some(amount),
        expiry: 0,
    };
    let now = crate::server::owner_door::now().unwrap();
    grants::grant(w.wallet.storage(), &granting, now)
        .await
        .unwrap();
    w
}

async fn spends(w: &World) -> Vec<(Option<String>, Option<String>, i64)> {
    sqlx::query_as("SELECT txid, reference, satoshis FROM origin_spends ORDER BY spend_id")
        .fetch_all(w.wallet.storage().pool())
        .await
        .unwrap()
}

/// The page's spend of 3,000 (the world's two outputs), answered within
/// 30 seconds: admitted, never held for an owner who never answers.
async fn spend(w: &World) -> (StatusCode, Option<String>, Value) {
    let (status, answer) = tokio::time::timeout(Duration::from_secs(30), w.create(json!({})))
        .await
        .expect("admitted within the ceiling, never held");
    (status, answer["code"].as_str().map(String::from), answer)
}

/// #692's own case: the broadcaster refuses the post (465), the probe
/// finds the payment absent, the door retires it and answers 502 with no
/// bytes: the spend leaves the month.
#[tokio::test]
async fn a_broadcast_refused_and_retired_leaves_no_row_and_the_next_spend_is_admitted() {
    // The spend fills the ceiling's whole month.
    let w = posting(Post::Refused, Presence::Absent, 3000).await;
    let retired = spend(&w).await;
    assert_eq!(
        (retired.0, retired.1.as_deref()),
        (StatusCode::BAD_GATEWAY, Some("BROADCAST_REJECTED")),
        "{}",
        retired.2
    );
    assert!(
        spends(&w).await.is_empty(),
        "the retired spend kept its row"
    );
    // The same spend again: had the row stayed, it would be past the ceiling
    // and held. Admitted, it reaches the spend gate, which holds the coin
    // its failed spender names.
    let again = spend(&w).await;
    assert_eq!(
        (again.0, again.1.as_deref()),
        (StatusCode::FORBIDDEN, Some("INPUT_NOT_OFFERED")),
        "{}",
        again.2
    );
    assert!(spends(&w).await.is_empty());
}

/// The page's spend answered 200 under `presence`: its row holds its txid
/// and its 3,000. Answers the world and the txid.
async fn kept(presence: Presence) -> (World, String) {
    let w = page(presence, 3000).await;
    let (status, code, answer) = spend(&w).await;
    assert_eq!((status, code), (StatusCode::OK, None), "{answer}");
    let txid = answer["txid"].as_str().unwrap().to_string();
    assert_eq!(spends(&w).await, vec![(Some(txid.clone()), None, 3000)]);
    (w, txid)
}

#[tokio::test]
async fn a_broadcast_spend_keeps_its_row_with_its_txid() {
    kept(Presence::Seen).await;
}

/// The month's tally of the page's originator, as the spend door reads it.
async fn tally(w: &World) -> i64 {
    let now = crate::server::owner_door::now().unwrap();
    grants::month_tally(w.wallet.storage(), "handler.test", now)
        .await
        .unwrap()
}

/// #692 item 1: a spend whose post faults and whose inline probe cannot
/// look is answered 200 with its signed bytes and keeps its row (the
/// handler retires nothing); a later road retires it (here the served
/// follow-up's retire, the toolbox's release path that `release-held` and
/// the follow-up both take): its bytes left, so the month still counts
/// it, and its proof keeps it counted.
#[tokio::test]
#[ignore = "red at the base: a failed payment leaves the month though its bytes were answered"]
async fn a_payment_retired_by_a_later_road_after_its_answer_stays_in_the_month() {
    let (w, txid) = kept(Presence::Unknown).await;
    assert_eq!(tally(&w).await, 3000, "kept by the handler, counted");

    crate::server::broadcast_follow_up::retire_rejected_broadcast(
        w.wallet.storage(),
        w.wallet.services(),
        &txid,
    )
    .await;
    assert_eq!(
        crate::server::broadcast_follow_up::tx_status(w.wallet.storage(), &txid)
            .await
            .as_deref(),
        Some("failed"),
        "the later road retired the payment"
    );
    assert_eq!(
        tally(&w).await,
        3000,
        "its bytes were answered: retired, it still counts"
    );

    sqlx::query("UPDATE transactions SET status = 'completed' WHERE txid = ?")
        .bind(&txid)
        .execute(w.wallet.storage().writer())
        .await
        .unwrap();
    assert_eq!(tally(&w).await, 3000, "proven, it counts");
}

/// A spend whose post meets a fault at every broadcaster (503) and whose
/// probe then finds it absent: the door retires it and answers 502, but
/// the bytes were handed to broadcasters that may have received them, so
/// the row stays and the month counts it; the same spend again is held
/// past the ceiling.
#[tokio::test]
#[ignore = "red at the base: the inline retire deletes the row whatever the post's word"]
async fn a_payment_posted_into_a_fault_at_every_broadcaster_counts_through_its_retire() {
    let w = page(Presence::Absent, 3000).await;
    let retired = spend(&w).await;
    assert_eq!(
        (retired.0, retired.1.as_deref()),
        (StatusCode::BAD_GATEWAY, Some("BROADCAST_REJECTED")),
        "{}",
        retired.2
    );
    let txid = spends(&w).await.first().and_then(|r| r.0.clone());
    assert!(txid.is_some(), "the faulted spend kept its row");
    assert_eq!(tally(&w).await, 3000);
    let again = tokio::time::timeout(Duration::from_secs(2), w.create(json!({}))).await;
    assert!(again.is_err(), "past the ceiling: held, never answered");
}
