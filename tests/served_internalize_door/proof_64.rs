//! The tests that decide the screen ahead of the wallet library's doors
//! (GHSA-jjhc-7hvh-c3hm; BRC-237): a BEEF this host hands to a door, one of
//! whose entries carries a merkle path and is a transaction of exactly 64
//! bytes, is refused by name before the door is called: 400
//! `VALIDATION_ERROR`, nothing stored, nothing posted. The served
//! `internalizeAction`'s `tx` and the served `createAction`'s `inputBEEF`;
//! an entry of exactly 64 bytes carried whole without a path is not this
//! screen's and is left to the door; and the control, an ordinary
//! transaction under its real path, is admitted at both doors.
//!
//! What the served wallet's concrete `Services` can reach (#637): it is
//! built from the mainnet options with no header service
//! (`support::served_rooted`), and every non-loopback request of this
//! process goes to a closed local port (`seal_network`, called by each test
//! here before a wallet is built), so a request through it is a fault at
//! once. The storage checks roots against a `TestChainTracker` carrying the
//! block's root, and posts through the toolbox's mock, read back by its
//! call count. Nothing is sent. The data is `src/test_support/proof_64.rs`.

use crate::proof_64_data::{ordinary, sixty_four, Planted};
use crate::seal::seal_network;
use crate::support::*;

use std::sync::Arc;

use axum::http::StatusCode;
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::transaction::Beef;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use serde_json::{json, Value};

/// The rule, as the refusal names it.
const RULE: &str = "a transaction of exactly 64 bytes is not taken as proven by a merkle path \
                    (BRC-237)";

/// An ordinary transaction: one input, one output of 5,000 satoshis locked
/// by a one-byte script.
fn control() -> Planted {
    let mut raw = vec![1, 0, 0, 0, 1];
    raw.extend_from_slice(&[0x11; 32]);
    raw.extend_from_slice(&0u32.to_le_bytes());
    raw.push(0);
    raw.extend_from_slice(&0xffff_ffffu32.to_le_bytes());
    raw.push(1);
    raw.extend_from_slice(&5_000u64.to_le_bytes());
    raw.extend_from_slice(&[1, 0x51]);
    raw.extend_from_slice(&[0, 0, 0, 0]);
    ordinary(raw, PARENT_HEIGHT)
}

/// The served wallet whose tracker carries `planted`'s root at its height.
async fn serving(planted: &Planted) -> (WalletState, axum::Router, Arc<MockWalletServices>) {
    seal_network();
    let posts = Arc::new(accepting());
    let roots = [(PARENT_HEIGHT, planted.root.as_str())];
    let (wallet, app) = served_rooted(&PrivateKey::random(), Some(&roots), posts.clone()).await;
    (wallet, app, posts)
}

/// `createAction` naming output 0 of `txid` as the caller's input, `beef`
/// carried as its `inputBEEF`: an unsigned template.
async fn create_over(app: &axum::Router, txid: &str, beef: &mut Beef) -> (StatusCode, Value) {
    let input_beef = beef.to_binary().expect("a BEEF");
    post_to(
        app,
        "/createAction",
        json!({
            "description": "a spend of a carried source",
            "inputBEEF": input_beef,
            "inputs": [{
                "outpoint": format!("{txid}.0"),
                "unlockingScriptLength": 1,
                "inputDescription": "the carried source",
            }],
            "outputs": [{
                "lockingScript": hex::encode(other_lock()),
                "satoshis": 500,
                "outputDescription": "an output",
            }],
            "options": { "signAndProcess": false, "randomizeOutputs": false },
        }),
    )
    .await
}

fn is_the_rules_refusal(status: StatusCode, body: &Value, txid: &str) -> bool {
    status == StatusCode::BAD_REQUEST
        && body["code"] == "VALIDATION_ERROR"
        && body["message"]
            .as_str()
            .is_some_and(|m| m.contains(RULE) && m.contains(txid))
}

/// (ii) The served `internalizeAction` handed a BEEF whose subject is a
/// transaction of exactly 64 bytes under a path whose root the header
/// source carries: refused by name, nothing stored, nothing posted.
#[tokio::test]
async fn internalize_refuses_a_proven_subject_of_64_bytes() {
    let planted = sixty_four(PARENT_HEIGHT);
    let (wallet, app, posts) = serving(&planted).await;
    let before = stored(&wallet).await;

    let (status, body) =
        internalize(&app, &planted.atomic_beef(), vec![insertion(0, "tokens")]).await;
    let after = stored(&wallet).await;
    assert!(
        is_the_rules_refusal(status, &body, &planted.txid),
        "at the base: {status} {body}; rows before {before:?}, after {after:?}"
    );
    assert_eq!(after, before, "nothing is stored");
    assert_eq!(posts.call_count("post_beef"), 0, "nothing is posted");
}

/// The same entry as a proven ancestor of an unproven subject: the screen
/// reads every entry of the BEEF, not its subject alone.
#[tokio::test]
async fn internalize_refuses_a_proven_ancestor_of_64_bytes() {
    let planted = sixty_four(PARENT_HEIGHT);
    let (wallet, app, posts) = serving(&planted).await;
    let before = stored(&wallet).await;
    let mut child = bsv_sdk::transaction::Transaction::new();
    child.set_version(1);
    child.inputs_mut().push(input(&planted.txid, 0));
    child
        .outputs_mut()
        .push(bsv_sdk::transaction::TransactionOutput {
            satoshis: Some(900),
            locking_script: bsv_sdk::script::LockingScript::from_binary(&other_lock()).unwrap(),
            change: false,
        });
    let mut beef = planted.beef();
    beef.merge_raw_tx(child.to_binary(), None).unwrap();
    let tx = beef.to_binary_atomic(&child.id()).unwrap();

    let (status, body) = internalize(&app, &tx, vec![insertion(0, "tokens")]).await;
    let after = stored(&wallet).await;
    assert!(
        is_the_rules_refusal(status, &body, &planted.txid),
        "at the base: {status} {body}; rows before {before:?}, after {after:?}"
    );
    assert_eq!(after, before, "nothing is stored");
    assert_eq!(posts.call_count("post_beef"), 0, "nothing is posted");
}

/// (iii) The served `createAction` handed that entry as a proven source in
/// `inputBEEF`: refused by name, nothing stored.
#[tokio::test]
async fn create_refuses_a_proven_source_of_64_bytes() {
    let planted = sixty_four(PARENT_HEIGHT);
    let (wallet, app, posts) = serving(&planted).await;
    let before = stored(&wallet).await;

    let (status, body) = create_over(&app, &planted.txid, &mut planted.beef()).await;
    let after = stored(&wallet).await;
    assert!(
        is_the_rules_refusal(status, &body, &planted.txid),
        "at the base: {status} {body}; rows before {before:?}, after {after:?}"
    );
    assert_eq!(after, before, "nothing is stored");
    assert_eq!(posts.call_count("post_beef"), 0, "nothing is posted");
}

/// A transaction of exactly 64 bytes as the subject of a bundle whose BUMP
/// index names a BUMP that does not carry it (the control's path, under a
/// root the tracker carries): refused by name at both doors, nothing
/// stored, nothing posted.
#[tokio::test]
async fn a_subject_of_64_bytes_under_a_bump_that_does_not_carry_it_is_refused() {
    let planted = sixty_four(PARENT_HEIGHT);
    let other = control();
    let (wallet, app, posts) = serving(&other).await;
    let before = stored(&wallet).await;
    let mut beef = planted.beef_under(&other.path);

    let tx = planted.atomic_under(&other.path);
    let (status, body) = internalize(&app, &tx, vec![insertion(0, "tokens")]).await;
    let (created, made) = create_over(&app, &planted.txid, &mut beef).await;
    let after = stored(&wallet).await;
    assert!(
        is_the_rules_refusal(status, &body, &planted.txid)
            && is_the_rules_refusal(created, &made, &planted.txid),
        "at the base: internalizeAction {status} {body}; createAction {created} {made}; rows \
         before {before:?}, after {after:?}"
    );
    assert_eq!(after, before, "nothing is stored");
    assert_eq!(posts.call_count("post_beef"), 0, "nothing is posted");
}

/// An entry of exactly 64 bytes carried whole WITHOUT a path is not this
/// screen's: the door is called and answers in its own words (the entry's
/// source is in no BEEF, so the door has no proof to stand it on).
#[tokio::test]
async fn an_unproven_entry_of_64_bytes_is_left_to_the_door() {
    let planted = sixty_four(PARENT_HEIGHT);
    let (wallet, app, posts) = serving(&planted).await;
    let before = stored(&wallet).await;
    let mut beef = Beef::new();
    beef.merge_raw_tx(planted.raw.clone(), None).unwrap();
    let tx = beef.to_binary_atomic(&planted.txid).unwrap();

    let (status, body) = internalize(&app, &tx, vec![insertion(0, "tokens")]).await;
    println!("the door's answer to an unproven entry of 64 bytes: {status} {body}");
    assert_ne!(status, StatusCode::OK, "{body}");
    assert!(
        !body["message"].as_str().unwrap_or_default().contains(RULE),
        "the screen does not refuse an entry without a path: {body}"
    );
    assert_eq!(stored(&wallet).await, before, "nothing is stored");
    assert_eq!(posts.call_count("post_beef"), 0, "nothing is posted");
}

/// (vi) The control: an ordinary transaction under its real path is
/// admitted at both doors, before and after.
#[tokio::test]
async fn an_ordinary_proven_entry_is_admitted_at_both_doors() {
    let planted = control();
    let (wallet, app, _posts) = serving(&planted).await;
    let (status, body) =
        internalize(&app, &planted.atomic_beef(), vec![insertion(0, "tokens")]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["accepted"], true);
    let (transactions, outputs, proven, ..) = stored(&wallet).await;
    assert_eq!((transactions, outputs, proven), (1, 1, 1));

    let (_wallet, app, _posts) = serving(&planted).await;
    let (status, body) = create_over(&app, &planted.txid, &mut planted.beef()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["signableTransaction"]["reference"].is_string(),
        "{body}"
    );
}
