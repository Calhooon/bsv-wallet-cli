//! A prepared payment's send at the create door (#147): a `createAction`
//! that carries only `sendWith` sends the named payments and answers
//! `sendWithResults` alone; a non-empty `noSendChange` is refused by name,
//! 501 `SEND_WITH_NOT_SUPPORTED`, before anything is built, stored or
//! posted. The world is the funded one, whose coins would otherwise fund a
//! new transaction.
use super::recorder::{post, Recorded, Recorder};
use super::worlds::{P2PKH, UNKNOWN};
use crate::wire_support::{Req, BOUND};
use serde_json::json;

/// The reference's call 2 (`AuthFetch.ts` `submitPreparedPayment`, ts-stack
/// `57c5f13`): no inputs, no outputs, the prepared txid.
fn submit(txid: &str) -> Req {
    post(
        "/createAction",
        json!({"description": "Submit prepared HTTP payment",
               "options": {"sendWith": [txid], "acceptDelayedBroadcast": false}}),
    )
}

pub(crate) async fn record(r: &mut Recorder) {
    let unknown = r
        .case("createAction.sendWith", "funded", submit(UNKNOWN))
        .await;
    assert_eq!(unknown.value("/sendWithResults/0/status"), "failed");
    let change = r
        .case(
            "createAction.noSendChange",
            "funded",
            post(
                "/createAction",
                json!({"description": "wire chained payment", "outputs": [
                    {"lockingScript": P2PKH, "satoshis": 1000, "outputDescription": "a payment"}],
                    "options": {"noSend": true, "randomizeOutputs": false,
                                "noSendChange": [format!("{UNKNOWN}.1")]}}),
            ),
        )
        .await;
    assert_eq!(change.value("/code"), "SEND_WITH_NOT_SUPPORTED");
}

/// The prepared payment of 093, sent; recorded last, so no file before
/// these moves.
pub(crate) async fn record_prepared(r: &mut Recorder) {
    let prepared = Recorded {
        file: "093-createAction.noSend.json".to_string(),
        body: None,
    };
    for name in [
        "createAction.sendWithPrepared",
        "createAction.sendWithTakenAlready",
    ] {
        let call = submit(BOUND).bind("/options/sendWith/0", &prepared, "/txid");
        let sent = r.case(name, "funded", call).await;
        assert_eq!(sent.value("").as_object().unwrap().len(), 1);
        assert_eq!(sent.value("/sendWithResults/0/status"), "unproven");
    }
    let malformed = r
        .case("createAction.sendWithMalformed", "funded", submit("abc"))
        .await;
    assert_eq!(malformed.value("/code"), "VALIDATION_ERROR");
}

/// The manifest's notes of these rows.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("292-createAction.sendWith.json", "#147: a createAction that carries only sendWith, naming a txid that is no payment of this wallet: 200, sendWithResults alone, that txid `failed`; nothing built or posted. 501 SEND_WITH_NOT_SUPPORTED before, when the door refused every sendWith."),
        ("293-createAction.noSendChange.json", "#147: noSendChange stays refused by name; its text now says how the change becomes spendable (send the prepared payment first)."),
        ("317-createAction.sendWithPrepared.json", "#147: the prepared payment of 093 sent by a call that carries only sendWith: sendWithResults alone, one entry, `unproven` (the broadcaster took it). New; recorded last, so no file before it moves."),
        ("318-createAction.sendWithTakenAlready.json", "#147: the same call again: the payment is already taken, so it answers the same and posts nothing. New."),
        ("319-createAction.sendWithMalformed.json", "#147: a sendWith entry that is no txid is the caller's 400 VALIDATION_ERROR, before anything is read. New."),
    ]
    .map(|(file, why)| (file.to_string(), why.to_string()))
    .to_vec()
}
