//! The month after a payment's signed bytes left (#692): the page of the
//! `spending` world, its month at 89,960 of 100,000, asks a `noSend` spend
//! of exactly the largest coin left (coin 2, which the denied rows never
//! spent; no change drawn), answered once by the owner (its signed bytes in the
//! answer), then aborts it; the owner's listing, while the page's next
//! spend is held past the ceiling, counts the aborted spend in
//! `spentThisMonth`, names the signed and unsettled sum, and the renewal's
//! prompt names it too. Recorded last, so no file before them moves.
use serde_json::json;

use super::cases::exact;
use super::owner::Owner;
use super::recorder::{get, post, Recorder};
use super::worlds::P2PKH;
use crate::wire_support::BOUND;

/// The page the `spending` world's rows ask from.
const PAGE: &str = "http://page.test";

/// The page's spend of `satoshis`, signed and not broadcast.
fn no_send(satoshis: u64) -> crate::wire_support::Req {
    post(
        "/createAction",
        json!({"description": "wire spending month",
            "outputs": [{"lockingScript": P2PKH, "satoshis": satoshis,
                "outputDescription": "an output"}],
            "options": {"noSend": true, "randomizeOutputs": false}}),
    )
    .header("origin", PAGE)
}

pub(crate) async fn record(r: &mut Recorder) {
    let once = Owner {
        after_ms: Some(200),
        answer: Some("once".into()),
        ..Owner::default()
    };
    let built = r
        .case_owned(
            "spending.createAction.noSendAnswered",
            "spending",
            no_send(exact(2)),
            Some(once),
        )
        .await;
    assert!(built
        .body
        .as_ref()
        .is_some_and(|b| b.pointer("/tx").is_some()));
    let abort = post("/abortAction", json!({"reference": BOUND}))
        .header("origin", PAGE)
        .bind("/reference", &built, "/txid");
    let aborted = r
        .case_owned(
            "spending.abortAction.noSendAnswered",
            "spending",
            abort,
            None,
        )
        .await;
    assert!(aborted
        .body
        .as_ref()
        .is_some_and(|b| b.compact().contains(r#""aborted":true"#)));
    let listed = r
        .case_owned(
            "spending.owner.origins.afterAbort",
            "spending",
            get("/origins")
                .without("origin")
                .header("host", "127.0.0.1:3322"),
            Some(Owner {
                holding: vec![no_send(exact(3))],
                ..Owner::default()
            }),
        )
        .await;
    assert!(listed
        .body
        .as_ref()
        .is_some_and(|b| b.compact().contains("unsettledThisMonth")));
}
