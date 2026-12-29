//! A carried input's signer fields through the served handler (#237): the
//! toolbox's to refuse (#746), a script that is no hex the handler's.

use super::{at_the_door, mined_coin, served_response, storage_for, store_state, stored_rows};
use crate::test_support::{mock_services, serve_router};
use axum::{body::Body, http::Request, Router};
use bsv_sdk::{
    primitives::PrivateKey,
    script::LockingScript,
    transaction::{Beef, MerklePath, Transaction, TransactionInput, TransactionOutput},
    wallet::{CreateActionInput, Outpoint},
    WalletRefusalClass,
};
use bsv_wallet_toolbox::{Services, StorageSqlx, Wallet};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

struct CarriedWorld {
    wallet: Arc<Wallet<StorageSqlx, Services>>,
    calls: Arc<Mutex<Vec<String>>>,
    mock: tokio::task::JoinHandle<()>,
    body: Value,
    own: String,
}

impl Drop for CarriedWorld {
    fn drop(&mut self) {
        self.mock.abort();
    }
}

/// The wire harness's one-byte puzzle, with a mined funding coin beside it.
async fn world() -> CarriedWorld {
    let mut puzzle = Transaction::new();
    puzzle
        .add_input(TransactionInput::new(
            crate::test_support::fixture_txid(0xe4).parse().unwrap(),
            0,
        ))
        .unwrap();
    puzzle
        .add_output(TransactionOutput::new(
            5_000,
            LockingScript::from_hex("5187").unwrap(),
        ))
        .unwrap();
    let mut beef = Beef::new();
    beef.merge_bump(MerklePath::from_coinbase_txid(
        puzzle.id().parse().unwrap(),
        801,
    ));
    beef.merge_transaction(puzzle.clone());
    let key = PrivateKey::random();
    let (storage, user, basket) = storage_for(&key.public_key().to_hex()).await;
    let (own, _) = mined_coin(&storage, (user, basket), 0xd1, 50_000, 800).await;
    let roots = [(800, own.clone()), (801, puzzle.id())]
        .into_iter()
        .collect();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (url, mock) = headers(roots, calls.clone()).await;
    let services = mock_services(&url);
    let wallet = Arc::new(Wallet::new(Some(key), storage, services).await.unwrap());
    let body = json!({"description": "carried signer", "inputBEEF": beef.to_binary().unwrap(),
        "inputs": [{"outpoint": format!("{}.0", puzzle.id()), "inputDescription": "the puzzle"}],
        "outputs": [{"lockingScript": "76a914dbc0a7c84983c5bf199b7b2d41b3acf0408ee5aa88ac",
            "satoshis": 4991, "outputDescription": "an output"}],
        "options": {"signAndProcess": false, "randomizeOutputs": false}});
    CarriedWorld {
        wallet,
        calls,
        mock,
        body,
        own,
    }
}

/// A local header service with a call log; no request needs a remote service.
async fn headers(
    roots: std::collections::HashMap<u32, String>,
    calls: Arc<Mutex<Vec<String>>>,
) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new().fallback(move |uri: axum::http::Uri| {
        let calls = calls.clone();
        let roots = roots.clone();
        async move {
            calls.lock().unwrap().push(uri.to_string());
            crate::test_support::header_answer(&roots, &uri)
        }
    });
    serve_router(app).await
}

async fn serve(w: &CarriedWorld, body: Value) -> (u16, Value, bool) {
    let app = crate::server::make_router(
        w.wallet.clone(),
        crate::server::ServerConfig::admitting(["gate.local"]).expect("an originator"),
    );
    let request = Request::post("/createAction")
        .header("content-type", "application/json")
        .header("origin", "http://gate.local")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (response, asked) = at_the_door(app.oneshot(request)).await;
    let (status, body) = served_response(response.unwrap()).await;
    (status, body, asked)
}

fn request(w: &CarriedWorld, fields: &Value) -> Value {
    let mut body = w.body.clone();
    body["inputs"][0]
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    body
}

/// THE OPENING RUN of the signer arm's removal (#746): the library handed what
/// this wallet's door hands it for a carried input, the wallet's coin offered,
/// with the gate not consulted. It refuses each bad signer, alone and after a
/// good input of the wallet's own, before it asks a service anything, and
/// nothing is written: no action, no reserved coin.
#[tokio::test]
async fn the_library_refuses_a_carried_input_with_a_bad_signer() {
    const EMPTY: &str = "The unlockingScript parameter must be hexadecimal string.";
    const ZERO: &str = "The unlockingScriptLength parameter must be a positive integer.";
    const NONE: &str = "unlockingScript or unlockingScriptLength required";
    const MISMATCH: &str = "unlocking script length mismatch: actual 1 vs specified 2";
    let w = world().await;
    let offer: Vec<i64> = sqlx::query_scalar("SELECT output_id FROM outputs")
        .fetch_all(w.wallet.storage().pool())
        .await
        .unwrap();
    assert_eq!(offer.len(), 1);
    let before = store_state(w.wallet.storage()).await;
    let rows = stored_rows(w.wallet.storage()).await;
    let named = |outpoint: &str, script: Option<Vec<u8>>, length| CreateActionInput {
        outpoint: Outpoint::from_string(outpoint).unwrap(),
        input_description: "a named input".to_string(),
        unlocking_script: script,
        unlocking_script_length: length,
        sequence_number: None,
    };
    for (script, length, why, says_which) in [
        (None, None, NONE, true),
        (Some(vec![]), None, EMPTY, false),
        (Some(vec![]), Some(0), EMPTY, false),
        (Some(vec![]), Some(1), EMPTY, false),
        (None, Some(0), ZERO, false),
        (Some(vec![0x51]), Some(0), ZERO, false),
        (Some(vec![0x51]), Some(2), MISMATCH, true),
    ] {
        for own_before in [false, true] {
            let puzzle = w.body["inputs"][0]["outpoint"].as_str().unwrap();
            let mut inputs = vec![named(puzzle, script.clone(), length)];
            if own_before {
                inputs.insert(0, named(&format!("{}.0", w.own), None, Some(107)));
            }
            let mut args = super::pay(4_991);
            args.input_beef = Some(serde_json::from_value(w.body["inputBEEF"].clone()).unwrap());
            args.inputs = Some(inputs);
            let answer = w
                .wallet
                .create_action_offering(args, Some("gate.local"), &offer, &[])
                .await;
            let Err(bsv_sdk::Error::WalletRefusal { class, message }) = answer else {
                panic!("{script:?} {length:?}: not a typed refusal: {answer:?}");
            };
            println!("the library: {script:?} {length:?}: {class:?}: {message}");
            assert_eq!(class, WalletRefusalClass::InvalidParameter);
            let which = format!("inputs[{}]: ", usize::from(own_before));
            let which = if says_which { which.as_str() } else { "" };
            assert!(message.ends_with(&format!("{which}{why}")), "{message}");
            assert!(w.calls.lock().unwrap().is_empty(), "a service was asked");
            assert_eq!(stored_rows(w.wallet.storage()).await, rows);
            assert_eq!(store_state(w.wallet.storage()).await, before);
        }
    }
}

/// Refused by the toolbox, whose words the door carries (`inputs[N]` in `why`
/// is the bad input's place); nothing is written.
async fn refused(fields: Value, why: &str) {
    refused_at_door(fields, why, true).await;
}

/// The bad carried input alone, then after an owned named coin. The handler's
/// own refusal comes before any creator is read.
async fn refused_at_door(fields: Value, why: &str, by_toolbox: bool) {
    let w = world().await;
    let before = store_state(w.wallet.storage()).await;
    let rows = stored_rows(w.wallet.storage()).await;
    for own_before in [false, true] {
        let mut body = request(&w, &fields);
        if own_before {
            body["inputs"].as_array_mut().unwrap().insert(
                0,
                json!({
                "outpoint": format!("{}.0", w.own), "unlockingScriptLength": 107}),
            );
        }
        let (status, answer, asked) = serve(&w, body).await;
        println!("carried refusal: HTTP {status} {answer}; toolbox called: {asked}");
        assert_eq!(status, 400);
        let message = if by_toolbox {
            let place = format!("inputs[{}]", usize::from(own_before));
            format!("Validation error: {}", why.replace("inputs[N]", &place))
        } else {
            why.to_string()
        };
        assert_eq!(
            answer,
            json!({"code": "VALIDATION_ERROR", "message": message})
        );
        assert_eq!(asked, by_toolbox, "the toolbox called");
        if !by_toolbox {
            assert!(w.calls.lock().unwrap().is_empty(), "a creator was read");
        }
        assert_eq!(
            stored_rows(w.wallet.storage()).await,
            rows,
            "nothing stored"
        );
        assert_eq!(
            store_state(w.wallet.storage()).await,
            before,
            "no allocation or sequence change"
        );
    }
}

#[tokio::test]
async fn a_carried_input_with_no_signer_is_refused_by_the_served_toolbox() {
    refused(
        json!({}),
        "inputs[N]: unlockingScript or unlockingScriptLength required",
    )
    .await;
}

#[tokio::test]
async fn a_carried_input_with_a_mismatched_length_is_refused_by_the_served_toolbox() {
    refused(
        json!({"unlockingScript": "51", "unlockingScriptLength": 2}),
        "inputs[N]: unlocking script length mismatch: actual 1 vs specified 2",
    )
    .await;
}

async fn reaches_toolbox(fields: Value) {
    let w = world().await;
    let (status, answer, asked) = serve(&w, request(&w, &fields)).await;
    assert_eq!(status, 200, "{answer}");
    assert!(asked, "the toolbox was not called");
    assert!(answer["signableTransaction"]["tx"].is_array(), "{answer}");
    assert!(
        !w.calls.lock().unwrap().is_empty(),
        "the toolbox checks the BEEF"
    );
}

#[tokio::test]
async fn a_carried_input_with_only_a_length_reaches_the_served_toolbox() {
    reaches_toolbox(json!({"unlockingScriptLength": 1})).await;
}

#[tokio::test]
async fn a_carried_input_with_a_script_reaches_the_served_toolbox() {
    reaches_toolbox(json!({"unlockingScript": "51"})).await;
    reaches_toolbox(json!({"unlockingScript": "51", "unlockingScriptLength": 1})).await;
}

#[tokio::test]
async fn a_carried_input_with_an_empty_script_is_refused_by_the_served_toolbox() {
    refused(
        json!({"unlockingScript": ""}),
        "The unlockingScript parameter must be hexadecimal string.",
    )
    .await;
}

#[tokio::test]
async fn a_carried_input_with_an_empty_script_and_a_length_is_refused_by_the_served_toolbox() {
    for length in [0, 1] {
        refused(
            json!({"unlockingScript": "", "unlockingScriptLength": length}),
            "The unlockingScript parameter must be hexadecimal string.",
        )
        .await;
    }
}

#[tokio::test]
async fn a_carried_input_with_zero_length_and_no_script_is_refused_by_the_served_toolbox() {
    for fields in [
        json!({"unlockingScriptLength": 0}),
        json!({"unlockingScript": null, "unlockingScriptLength": 0}),
    ] {
        refused(
            fields,
            "The unlockingScriptLength parameter must be a positive integer.",
        )
        .await;
    }
}

#[tokio::test]
async fn a_carried_input_treats_null_signer_fields_as_absent() {
    refused(
        json!({"unlockingScript": null, "unlockingScriptLength": null}),
        "inputs[N]: unlockingScript or unlockingScriptLength required",
    )
    .await;
    reaches_toolbox(json!({"unlockingScript": null, "unlockingScriptLength": 1})).await;
    reaches_toolbox(json!({"unlockingScript": "51", "unlockingScriptLength": null})).await;
}

#[tokio::test]
async fn a_carried_input_with_a_non_hex_script_is_refused_by_the_served_handler() {
    for script in ["zz", "5g"] {
        refused_at_door(
            json!({"unlockingScript": script}),
            "The unlockingScript parameter must be hexadecimal string.",
            false,
        )
        .await;
    }
}

#[tokio::test]
async fn a_carried_input_with_an_odd_length_script_is_refused_by_the_served_handler() {
    for (script, length) in [("5", 1), (" 5 ", 1), ("51g", 3)] {
        refused_at_door(
            json!({"unlockingScript": script}),
            &format!("The unlockingScript parameter must be even length, not {length}."),
            false,
        )
        .await;
    }
}

#[tokio::test]
async fn a_carried_input_with_even_utf16_length_uses_the_hex_refusal() {
    refused_at_door(
        json!({"unlockingScript": "éa"}),
        "The unlockingScript parameter must be hexadecimal string.",
        false,
    )
    .await;
}

#[tokio::test]
async fn a_carried_input_with_odd_utf16_length_uses_the_even_length_refusal() {
    refused_at_door(
        json!({"unlockingScript": "é"}),
        "The unlockingScript parameter must be even length, not 1.",
        false,
    )
    .await;
}

#[tokio::test]
async fn a_carried_input_with_a_bom_padded_script_reaches_the_served_toolbox() {
    reaches_toolbox(json!({"unlockingScript": "\u{feff}51", "unlockingScriptLength": 1})).await;
}

#[tokio::test]
async fn a_carried_input_with_a_padded_script_reaches_the_served_toolbox() {
    reaches_toolbox(json!({"unlockingScript": " 51 "})).await;
    reaches_toolbox(json!({"unlockingScript": " 51 ", "unlockingScriptLength": 1})).await;
}

#[tokio::test]
async fn a_carried_input_with_a_whitespace_script_is_refused_by_the_served_toolbox() {
    refused(
        json!({"unlockingScript": "  "}),
        "The unlockingScript parameter must be hexadecimal string.",
    )
    .await;
}
