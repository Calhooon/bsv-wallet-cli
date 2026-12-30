//! A received payment no broadcaster has taken, served: it is held (recorded,
//! still being sent) and the door says so, the reference's review-actions error
//! (400, code 5, `sending`), where it used to read as accepted. The `internalize-untaken` world is `internalize`'s rows
//! with no broadcaster to reach: its ARC is a closed local port, and the
//! network is sealed. Recorded last, so no file before it moves.
use serde_json::json;

use super::cases_internalize_door::payment;
use super::cases_internalize_rules::beef;
use super::recorder::{get, post, Recorder};
use super::worlds::{p2pkh, parent_tx, proven_atomic, Payment, P2PKH};
use crate::wire_support::ROOT_KEY;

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
    assert_eq!(held.value("/code"), 5);
    assert_eq!(held.value("/sendWithResults/0/status"), "sending");
    assert_eq!(held.value("/broadcast/word"), "built");
    let txid = held.value("/txid");
    let txid = txid.as_str().expect("the payment's txid");
    let word = r
        .case("tx.receivedHeld", WORLD, get(&format!("/tx/{txid}")))
        .await;
    assert_eq!(word.value("/word"), "built", "the tracker's row is written");
    assert_eq!(word.value("/received/state"), "held");
    assert_eq!(
        word.value("/received/message"),
        bsv_wallet_cli::receive_door::HELD
    );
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
    // Presented again while it is held: held still.
    let again = r
        .case("internalizeAction.receivedHeldAgain", WORLD, door())
        .await;
    assert_eq!(again.value("/code"), 5);
    assert_eq!(
        again.value("/reviewActionResults"),
        held.value("/reviewActionResults")
    );
    assert_eq!(
        again.value("/sendWithResults"),
        held.value("/sendWithResults")
    );
}

/// The held payment's coin named in `createAction`'s `inputs` (#746): the
/// wallet library's refusal, the same with the caller's word and without it.
/// Recorded last of all, so no file before it moves.
pub(crate) async fn record_named(r: &mut Recorder) {
    let paid = beef(Payment::Wallet).await;
    let txid = bsv_sdk::transaction::Transaction::from_atomic_beef(&paid)
        .expect("an AtomicBEEF")
        .id();
    let mut messages = Vec::new();
    for (name, word) in [
        ("receivedHeldNamed", json!("received")),
        ("receivedHeldNamedNoWord", json!(null)),
    ] {
        let named = json!({"outpoint": format!("{txid}.0"), "unlockingScriptLength": 107,
            "inputDescription": "a held payment"});
        let mut body = json!({"description": "wire received held", "inputs": [named]});
        if !word.is_null() {
            body["allowPending"] = word;
        }
        let door = post("/createAction", body);
        let refused = r.case(&format!("createAction.{name}"), WORLD, door).await;
        assert_eq!(refused.value("/code"), "CONFLICT");
        messages.push(refused.value("/message"));
    }
    let told = messages[0].as_str().expect("a message");
    assert!(
        told.starts_with(&format!("Payment held: {txid} ")),
        "{told}"
    );
    assert_eq!(messages[0], messages[1]);
}

/// The `internalize-beside` world: two transactions that spend one coin, each
/// in a block of its own, and a store that takes a proof up to the first's
/// height alone.
pub(crate) const BESIDE: &str = "internalize-beside";
const OTHER_AT: u32 = 899_870;
const PAID_AT: u32 = 899_871;

/// The other transaction, and the payment to the wallet's derived key.
fn two_spends() -> [bsv_sdk::transaction::Transaction; 2] {
    let wallet = bsv_sdk::primitives::PrivateKey::from_hex(ROOT_KEY).unwrap();
    let ours = p2pkh(&super::payments::derived_key(&wallet).hash160());
    [
        parent_tx(0xf7, 7_000, &hex::decode(P2PKH).unwrap()),
        parent_tx(0xf7, 9_000, &ours),
    ]
}

/// [`BESIDE`]'s store: the roots the header stub must answer.
pub(crate) async fn beside(
    storage: &bsv_wallet_toolbox::StorageSqlx,
) -> std::collections::HashMap<u32, String> {
    let gate =
        bsv_wallet_toolbox::MonitorStorage::set_max_acceptable_proof_height(storage, OTHER_AT);
    gate.await.unwrap();
    let [other, paid] = two_spends();
    let two = [(OTHER_AT, other.id()), (PAID_AT, paid.id())];
    two.into_iter()
        .chain(super::cases_bundles::roots())
        .collect()
}

/// A payment the store does not count though its own proof was checked: the
/// other transaction's proof stands.
pub(crate) async fn record_beside(r: &mut Recorder) {
    let [other, paid] = two_spends();
    let insertion = json!({"outputIndex": 0, "protocol": "basket insertion",
        "insertionRemittance": {"basket": "theirs"}});
    let door = |tx, height, output| {
        let tx = proven_atomic(tx, height);
        post(
            "/internalizeAction",
            json!({"tx": tx, "outputs": [output], "description": "wire received beside"}),
        )
    };
    let taken = door(&other, OTHER_AT, insertion);
    let taken = r.case("internalizeAction.other", BESIDE, taken).await;
    assert_eq!(taken.value("/accepted"), true);
    let held = door(&paid, PAID_AT, payment());
    let held = r.case("internalizeAction.heldBeside", BESIDE, held).await;
    assert_eq!(held.value("/code"), 5);
    assert_eq!(held.value("/sendWithResults/0/status"), "sending");
    let named = held.value("/reviewActionResults/0/competingTxs");
    assert_eq!(named, json!([other.id()]));
}

/// The manifest's notes of these rows.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("312-internalizeAction.receivedHeld.json", "A received payment no broadcaster has taken is held: recorded, its transaction `sending`, and still being sent. The answer is the reference's review-actions error (400, `isError`, numeric code 5), which a client of the interface reads as a typed error: its message what to tell the payer, `sendWithResults` `sending`, `reviewActionResults` `serviceError`, and `broadcast` the host's word on the post. New; recorded last, so no file before it moves."),
        ("313-tx.receivedHeld.json", "GET /tx/{txid} of the held payment: the tracker's word `built`, with the added key `received` {state, message}, present only for a received payment that is held or whose hold ended. New."),
        ("314-listActions.receivedHeld.json", "The held payment on the wallet's record: its action is listed `sending`. New."),
        ("315-listOutputs.receivedHeld.json", "The held payment's coin is not listed in `default`: it is no balance until a broadcaster takes the payment. New."),
        ("316-internalizeAction.receivedHeldAgain.json", "The held payment presented again while it is held: the same review-actions error as before (no broadcaster has taken it since, so a payer's retry does not read as paid). New."),
        ("320-createAction.receivedHeldNamed.json", "#746: a held payment's coin named in `inputs` under `allowPending: received`: the wallet library refuses it (its `PaymentHeld`), 409 CONFLICT, the message naming the payment, the word it stands on and what it waits for. The gate decides nothing about it. New; recorded last, so no file before it moves."),
        ("321-createAction.receivedHeldNamedNoWord.json", "#746: the same with no `allowPending`: the same answer, where the gate's own hold answered 403 INPUT_NOT_OFFERED before. New."),
        ("327-internalizeAction.other.json", "#746: a mined transaction taken in by its proof, 200: the one that spends 328's coin too. New; recorded last, so no file before it moves."),
        ("328-internalizeAction.heldBeside.json", "#746: a payment whose own checked proof is above the height this world's store takes one at, beside 327, whose proof stands on the same coin: held, 400, numeric code 5, `sending`, where it answered 200 accepted while its coins were in no balance; `reviewActionResults` is `doubleSpend` and `competingTxs` names 327's. The same payment presented once the store takes its proof is accepted (`tests/served_internalize_door/door_answer.rs`). New."),
    ]
    .map(|(file, why)| (file.to_string(), why.to_string()))
    .to_vec()
}
