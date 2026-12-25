//! A received payment no broadcaster has taken, served: it is held (recorded,
//! still being sent) and the door says so, 502 `PAYMENT_HELD`, where it used
//! to be refused. The `internalize-untaken` world is `internalize`'s rows
//! with no broadcaster to reach: its ARC is a closed local port, and the
//! network is sealed. Recorded last, so no file before it moves.
use serde_json::json;

use super::cases_internalize_door::payment;
use super::cases_internalize_rules::beef;
use super::recorder::{get, post, Recorder};
use super::worlds::Payment;

const WORLD: &str = "internalize-untaken";

pub(crate) async fn record(r: &mut Recorder) {
    let paid = beef(Payment::Wallet).await;
    let door = || {
        post(
            "/internalizeAction",
            json!({"tx": paid, "outputs": [payment()], "description": "wire received held"}),
        )
    };
    let held = r
        .case("internalizeAction.receivedHeld", WORLD, door())
        .await;
    assert_eq!(held.value("/code"), "PAYMENT_HELD");
    assert_eq!(held.value("/broadcast/word"), "built");
    let txid = held.value("/txid");
    let txid = txid.as_str().expect("the payment's txid");
    let word = r
        .case("tx.receivedHeld", WORLD, get(&format!("/tx/{txid}")))
        .await;
    assert_eq!(word.value("/word"), "built", "the tracker's row is written");
    assert_eq!(word.value("/received/state"), "held");
    assert_eq!(word.value("/received/message"), held.value("/message"));
    let listed = r
        .case(
            "listActions.receivedHeld",
            WORLD,
            post("/listActions", json!({"labels": [], "limit": 100})),
        )
        .await;
    let actions = listed.value("/actions");
    let ours = actions.as_array().expect("the actions");
    let ours = ours.iter().find(|a| a["txid"] == txid);
    assert_eq!(ours.expect("recorded")["status"], "sending");
    let outputs = r
        .case(
            "listOutputs.receivedHeld",
            WORLD,
            post("/listOutputs", json!({"basket": "default"})),
        )
        .await;
    assert!(
        !outputs.value("/outputs").to_string().contains(txid),
        "a held payment's coin is not listed as spendable"
    );
    // Presented again while it is held: still held, though the wallet
    // library's own door says accepted.
    let again = r
        .case("internalizeAction.receivedHeldAgain", WORLD, door())
        .await;
    assert_eq!(again.value("/code"), "PAYMENT_HELD");
}

/// The manifest's notes of these rows.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("312-internalizeAction.receivedHeld.json", "A received payment no broadcaster has taken is held: recorded, its transaction `sending`, and still being sent. 502 PAYMENT_HELD (the broadcasters behind this wallet did not take it; nothing of the caller's is wrong, and the call did not complete the payment), its message what to tell the payer, its members the wallet interface's own `sendWithResults` (`sending`) and `reviewActionResults` (`serviceError`), and `broadcast` the host's word on the post. New; recorded last, so no file before it moves."),
        ("313-tx.receivedHeld.json", "GET /tx/{txid} of the held payment: the tracker's word `built`, with the added key `received` {state, message}, present only for a received payment that is held or whose hold ended. New."),
        ("314-listActions.receivedHeld.json", "The held payment on the wallet's record: its action is listed `sending`. New."),
        ("315-listOutputs.receivedHeld.json", "The held payment's coin is not listed in `default`: it is no balance until a broadcaster takes the payment. New."),
        ("316-internalizeAction.receivedHeldAgain.json", "The held payment presented again while it is held: 502 PAYMENT_HELD as before (the wallet library merges it into its row and says accepted; no broadcaster has taken it, so a payer's retry does not read as paid). New."),
    ]
    .map(|(file, why)| (file.to_string(), why.to_string()))
    .to_vec()
}
