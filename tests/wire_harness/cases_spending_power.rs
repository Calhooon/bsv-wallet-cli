//! The spending power (#414, the design's L6, sections (1) and (2), W6):
//! a page the seed does not list spends from the `spending` world, its
//! `createAction` held on a spending row and answered by the owner, each
//! answer as the door serves it. Each call asks for exactly a coin less the
//! toolbox's fee (`exact`), so no change output is drawn at random; the
//! toolbox takes the largest coin first, so the cases spend them in order.
//! Recorded last, so no file before them moves.
use serde_json::json;

use super::cases::exact;
use super::owner::Owner;
use super::recorder::{get, post, Recorder};
use super::worlds::P2PKH;

/// A page the seed does not list.
const PAGE: &str = "http://page.test";

/// The page's broadcast spend of `satoshis`.
fn spend(satoshis: u64) -> crate::wire_support::Req {
    post(
        "/createAction",
        json!({"description": "wire spending power",
            "outputs": [{"lockingScript": P2PKH, "satoshis": satoshis,
                "outputDescription": "an output"}],
            "options": {"acceptDelayedBroadcast": false, "randomizeOutputs": false}}),
    )
    .header("origin", PAGE)
}

fn answered(answer: &str, amount: Option<i64>) -> Owner {
    Owner {
        after_ms: Some(200),
        answer: Some(answer.into()),
        amount,
        ..Owner::default()
    }
}

pub(crate) async fn record(r: &mut Recorder) {
    record_once_and_grant(r).await;
    record_past_the_ceiling(r).await;
}

/// 217 and 218: held with no row, answered once, then granted a ceiling.
async fn record_once_and_grant(r: &mut Recorder) {
    // No spending row: held on a row of its own, answered once; the door's
    // own 200, echoed, and no grant row written.
    let once = r
        .case_owned(
            "spending.createAction.heldOnce",
            "spending",
            spend(exact(0)),
            Some(answered("once", None)),
        )
        .await;
    assert!(once
        .body
        .as_ref()
        .is_some_and(|b| b.pointer("/txid").is_some()));
    // Again: held, answered grant with a ceiling of 100,000; the door's
    // 200. The once spend is tallied, so this month holds both.
    let granted = r
        .case_owned(
            "spending.createAction.heldGranted",
            "spending",
            spend(exact(1)),
            Some(answered("grant", Some(100_000))),
        )
        .await;
    assert!(granted
        .body
        .as_ref()
        .is_some_and(|b| b.pointer("/txid").is_some()));
}

/// 219 and 220: past the ceiling, held as a renewal: denied, and listed.
async fn record_past_the_ceiling(r: &mut Recorder) {
    // Past the ceiling (89,960 spent of 100,000; this call 29,980): held
    // on a spending row with renewal 1, denied: 400 Permission denied.
    let denied = r
        .case_owned(
            "spending.createAction.pastCeilingDenied",
            "spending",
            spend(exact(2)),
            Some(answered("deny", None)),
        )
        .await;
    assert!(denied.body.as_ref().is_some_and(
        |b| b.pointer("/message").and_then(|m| m.as_str()) == Some("Permission denied.")
    ));
    // The renewal, as the owner reads it: the same spend held past the
    // ceiling while the owner lists the rows (GET /origins): its row of
    // kind spending, renewal true, the prompt naming the ceiling and the
    // month's tally; the spending grant row with this month's spend.
    let listed = listed_holding(r, "spending.owner.origins.renewal", spend(exact(2))).await;
    assert!(listed
        .body
        .as_ref()
        .is_some_and(|b| b.compact().contains(r#""renewal":true"#)));
}

/// The owner's listing (`GET /origins`) of the `spending` world while the
/// page's `held` call waits on its prompt, recorded as `name`.
pub(crate) async fn listed_holding(
    r: &mut Recorder,
    name: &str,
    held: crate::wire_support::Req,
) -> super::recorder::Recorded {
    r.case_owned(
        name,
        "spending",
        get("/origins")
            .without("origin")
            .header("host", "127.0.0.1:3322"),
        Some(Owner {
            holding: vec![held],
            ..Owner::default()
        }),
    )
    .await
}
