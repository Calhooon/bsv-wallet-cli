//! The tests that decide the screen ahead of the wallet library's doors
//! (GHSA-jjhc-7hvh-c3hm; BRC-237): a BEEF this host hands to a door, one of
//! entries is a transaction of exactly 64 bytes that names a BUMP or that
//! any merkle path of the bundle carries, is refused by name before the
//! door is called: 400 `VALIDATION_ERROR`, nothing stored, nothing posted.
//! The served `internalizeAction`'s `tx` and the served `createAction`'s
//! `inputBEEF`; an entry of exactly 64 bytes that names no BUMP and that no
//! path of the bundle carries is not this screen's and is left to the
//! door; and the controls, an ordinary transaction under its real path and
//! the twin of 65 bytes, are admitted.
//!
//! What the served wallet's concrete `Services` can reach (#637): it is
//! built from the mainnet options with no header service
//! (`support::served_rooted`), and every non-loopback request of this
//! process goes to a closed local port (`seal_network`, called by each test
//! here before a wallet is built), so a request through it is a fault at
//! once. The storage checks roots against a `TestChainTracker` carrying the
//! block's root, and posts through the toolbox's mock, read back by its
//! call count. Nothing is sent. The data is `src/test_support/proof_64.rs`.

use crate::proof_64_data::{child_of, control_raw, one_in_one_out, ordinary, sixty_four, Planted};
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

/// An ordinary transaction under its real path at [`PARENT_HEIGHT`].
fn control() -> Planted {
    ordinary(control_raw(), PARENT_HEIGHT)
}

/// The served wallet whose tracker carries `planted`'s root at its height.
async fn serving(planted: &Planted) -> (WalletState, axum::Router, Arc<MockWalletServices>) {
    seal_network();
    let posts = Arc::new(accepting());
    let roots = [(PARENT_HEIGHT, planted.root.as_str())];
    let (wallet, app) = served_rooted(&PrivateKey::random(), Some(&roots), posts.clone()).await;
    (wallet, app, posts)
}

/// `createAction` naming output 0 of `txid` as the caller's input,
/// `input_beef` carried as its `inputBEEF`: an unsigned template.
async fn create_over(app: &axum::Router, txid: &str, input_beef: Vec<u8>) -> (StatusCode, Value) {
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

/// The doors handed `internalized` (the served `internalizeAction`'s `tx`)
/// and `created` (the served `createAction`'s `inputBEEF`, spending output 0
/// of `txid`), on a wallet whose tracker carries `root`'s block root: each
/// refuses by the rule naming `txid`, nothing stored, nothing posted.
async fn refused_at_the_doors(
    root: &Planted,
    txid: &str,
    internalized: Option<Vec<u8>>,
    created: Option<Vec<u8>>,
) {
    let (wallet, app, posts) = serving(root).await;
    let before = stored(&wallet).await;
    let mut answers = Vec::new();
    if let Some(tx) = internalized {
        let answer = internalize(&app, &tx, vec![insertion(0, "tokens")]).await;
        answers.push(("internalizeAction", answer));
    }
    if let Some(beef) = created {
        answers.push(("createAction", create_over(&app, txid, beef).await));
    }
    let after = stored(&wallet).await;
    assert!(
        answers
            .iter()
            .all(|(_, (status, body))| is_the_rules_refusal(*status, body, txid)),
        "the doors' answers: {answers:?}; rows before {before:?}, after {after:?}"
    );
    assert_eq!(after, before, "nothing is stored");
    assert_eq!(posts.call_count("post_beef"), 0, "nothing is posted");
}

/// (ii) The served `internalizeAction` handed a BEEF whose subject is a
/// transaction of exactly 64 bytes under a path whose root the header
/// source carries.
#[tokio::test]
async fn internalize_refuses_a_proven_subject_of_64_bytes() {
    let planted = sixty_four(PARENT_HEIGHT);
    refused_at_the_doors(&planted, &planted.txid, Some(planted.atomic_beef()), None).await;
}

/// The same entry as a proven ancestor of an unproven subject: the screen
/// reads every entry of the BEEF, not its subject alone.
#[tokio::test]
async fn internalize_refuses_a_proven_ancestor_of_64_bytes() {
    let planted = sixty_four(PARENT_HEIGHT);
    let child = bsv_sdk::transaction::Transaction::from_binary(&child_of(&planted.txid)).unwrap();
    let mut beef = planted.beef();
    beef.merge_raw_tx(child.to_binary(), None).unwrap();
    let tx = beef.to_binary_atomic(&child.id()).unwrap();
    refused_at_the_doors(&planted, &planted.txid, Some(tx), None).await;
}

/// (iii) The served `createAction` handed that entry as a proven source in
/// `inputBEEF`.
#[tokio::test]
async fn create_refuses_a_proven_source_of_64_bytes() {
    let planted = sixty_four(PARENT_HEIGHT);
    let beef = planted.beef().to_binary().unwrap();
    refused_at_the_doors(&planted, &planted.txid, None, Some(beef)).await;
}

/// The served `createAction` handed a source of exactly 64 bytes that a
/// merkle path of its `inputBEEF` carries: refused by the rule.
#[tokio::test]
async fn create_refuses_a_source_of_64_bytes_a_path_of_the_bundle_carries() {
    let planted = sixty_four(PARENT_HEIGHT);
    let beef = planted.carried_beef(&[]);
    refused_at_the_doors(&planted, &planted.txid, None, Some(beef)).await;
}

/// The served `internalizeAction` handed a bundle whose subject is a
/// transaction of exactly 64 bytes that a merkle path of the bundle
/// carries: refused by the rule.
#[tokio::test]
async fn internalize_refuses_a_subject_of_64_bytes_a_path_of_the_bundle_carries() {
    let planted = sixty_four(PARENT_HEIGHT);
    let tx = planted.carried_atomic(&planted.txid, &[]);
    refused_at_the_doors(&planted, &planted.txid, Some(tx), None).await;
}

/// The same entry as an ancestor of an unproven subject: refused by the
/// rule, naming the ancestor.
#[tokio::test]
async fn internalize_refuses_an_ancestor_of_64_bytes_a_path_of_the_bundle_carries() {
    let planted = sixty_four(PARENT_HEIGHT);
    let child = child_of(&planted.txid);
    let child_txid = bsv_sdk::transaction::Transaction::from_binary(&child)
        .unwrap()
        .id();
    let tx = planted.carried_atomic(&child_txid, &[child]);
    refused_at_the_doors(&planted, &planted.txid, Some(tx), None).await;
}

/// The twin of 65 bytes: an ordinary transaction one byte longer than the
/// rule's, under its real path, in both writings of the bundle: the
/// served `createAction` builds its template on it.
#[tokio::test]
async fn create_takes_a_source_of_65_bytes_a_path_of_the_bundle_carries() {
    let twin = ordinary(
        one_in_one_out(&"11".repeat(32), 5_000, &[0x75, 0x51, 0x61, 0x61, 0x61]),
        PARENT_HEIGHT,
    );
    assert_eq!(twin.raw.len(), 65);
    for input_beef in [twin.carried_beef(&[]), twin.beef().to_binary().unwrap()] {
        let (_wallet, app, posts) = serving(&twin).await;
        let (status, body) = create_over(&app, &twin.txid, input_beef).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(
            body["signableTransaction"]["reference"].is_string(),
            "{body}"
        );
        assert_eq!(posts.call_count("post_beef"), 0, "nothing is posted");
    }
}

/// A transaction of exactly 64 bytes as the subject of a bundle whose BUMP
/// index names a BUMP that does not carry it (the control's path, under a
/// root the tracker carries): refused at both doors.
#[tokio::test]
async fn a_subject_of_64_bytes_under_a_bump_that_does_not_carry_it_is_refused() {
    let planted = sixty_four(PARENT_HEIGHT);
    let other = control();
    let tx = planted.atomic_under(&other.path);
    let beef = planted.beef_under(&other.path).to_binary().unwrap();
    refused_at_the_doors(&other, &planted.txid, Some(tx), Some(beef)).await;
}

/// An entry of exactly 64 bytes in a bundle that carries no merkle path,
/// the entry naming no BUMP, is not this screen's: the door is called and
/// answers in its own words (the entry's source is in no BEEF, so the door
/// has no proof to stand it on).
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
    let (status, body) =
        create_over(&app, &planted.txid, planted.beef().to_binary().unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["signableTransaction"]["reference"].is_string(),
        "{body}"
    );
}
