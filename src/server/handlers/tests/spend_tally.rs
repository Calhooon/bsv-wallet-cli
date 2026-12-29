//! #414 L6: the spend's row over a broadcast, for a page the seed does not
//! list: a refused broadcast retired leaves the tally as it found it, an
//! accepted one keeps its txid.

use super::mutants::{Presence, World};
use crate::store::origin_grants::{self as grants, Granting, Power};
use axum::http::StatusCode;
use bsv_wallet_toolbox::WriteOne;
use serde_json::{json, Value};
use std::time::Duration;

/// The page asked per power, its month's ceiling `amount`.
async fn page(presence: Presence, amount: i64) -> World {
    let w = World::serving(presence, false, None).await;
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

#[tokio::test]
async fn a_broadcast_refused_and_retired_leaves_no_row_and_the_next_spend_is_admitted() {
    // The spend fills the ceiling's whole month.
    let w = page(Presence::Retired, 3000).await;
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
    // and held. Admitted, it reaches the wallet library, whose review names
    // the coin's failed spender (#746).
    let again = spend(&w).await;
    assert_eq!(again.0, StatusCode::BAD_REQUEST, "{}", again.2);
    assert_eq!(again.2["code"], 5);
    assert_eq!(again.2["reviewActionResults"][0]["status"], "doubleSpend");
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

/// #692 item 1: a spend whose broadcast is refused and whose inline probe
/// cannot look keeps its row (the handler retires nothing), and the served
/// follow-up's retire leaves it too: the library ends no payment a
/// broadcaster may hold (#944), so it counts on. Once it is ended (by SQL, as
/// a rival's checked proof ends it) the month no longer counts it. Its own
/// proof brings it back, and it counts again.
#[tokio::test]
async fn an_ended_payment_leaves_the_month_and_its_proof_brings_it_back() {
    let (w, txid) = kept(Presence::Unknown).await;
    assert_eq!(tally(&w).await, 3000, "kept by the handler, counted");

    crate::server::broadcast_follow_up::retire_rejected_broadcast(
        w.wallet.storage(),
        &bsv_wallet_toolbox::services::mock::MockWalletServices::new(),
        &txid,
    )
    .await;
    assert_eq!(
        crate::server::broadcast_follow_up::tx_status(w.wallet.storage(), &txid)
            .await
            .as_deref(),
        Some("sending"),
        "a broadcaster may hold it: not retired"
    );
    assert_eq!(tally(&w).await, 3000, "a payment that stands is a spend");

    sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
        .bind(&txid)
        .write_on(w.wallet.storage())
        .await
        .unwrap();
    assert_eq!(tally(&w).await, 0, "an ended payment is not a spend");

    sqlx::query("UPDATE transactions SET status = 'completed' WHERE txid = ?")
        .bind(&txid)
        .write_on(w.wallet.storage())
        .await
        .unwrap();
    assert_eq!(tally(&w).await, 3000, "its own proof: it counts again");
}
