//! `createAction`'s `sendWith` and `noSendChange` at the door's mapping
//! (#147): `sendWith`'s txids reach the call, one that is no txid is the
//! caller's error; a non-empty `noSendChange` is refused by name before
//! anything is asked or built.

use super::super::{create_action_args, McCreateActionReq};
use super::answer;
use axum::http::StatusCode;
use serde_json::json;

fn request(options: serde_json::Value) -> McCreateActionReq {
    serde_json::from_value(json!({"description": "a payment", "options": options})).unwrap()
}

/// The txids `sendWith` names reach the call; absent, `null` and `[]` in
/// either option map as before; an entry that is no txid is 400.
#[tokio::test]
async fn a_named_send_with_reaches_the_call() {
    let txid = "ab".repeat(32);
    for (options, named) in [
        (json!({}), None),
        (json!({"sendWith": null, "noSendChange": null}), None),
        (json!({"sendWith": [], "noSendChange": []}), Some(vec![])),
        (json!({"sendWith": [txid]}), Some(vec![txid.clone()])),
    ] {
        let args = create_action_args(request(options.clone())).unwrap().0;
        let sent = args.options.unwrap().send_with;
        let sent = sent.map(|t| t.iter().map(ToString::to_string).collect::<Vec<_>>());
        assert_eq!(sent, named, "{options}");
    }
    let Err(e) = create_action_args(request(json!({"sendWith": ["abc"]}))) else {
        panic!("a sendWith entry that is no txid passed");
    };
    let (status, _, body) = answer(e).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "VALIDATION_ERROR");
}

/// A non-empty `noSendChange`, alone or beside a `sendWith`, is 501
/// `SEND_WITH_NOT_SUPPORTED` naming the option.
#[tokio::test]
async fn a_named_no_send_change_is_refused() {
    let txid = "ab".repeat(32);
    let change = format!("{txid}.1");
    for options in [
        json!({"noSendChange": [change]}),
        json!({"sendWith": [txid], "noSendChange": [change]}),
        json!({"noSendChange": "not a list"}),
    ] {
        let Err(e) = create_action_args(request(options.clone())) else {
            panic!("{options} passed");
        };
        let (status, retry, body) = answer(e).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{options}");
        assert!(retry.is_none());
        assert_eq!(body["code"], "SEND_WITH_NOT_SUPPORTED");
        assert_eq!(body.as_object().unwrap().len(), 2, "{body}");
        let message = body["message"].as_str().unwrap();
        assert!(
            message.starts_with("createAction: noSendChange is not supported: "),
            "{message}"
        );
    }
}
