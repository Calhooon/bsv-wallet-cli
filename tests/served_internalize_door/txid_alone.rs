//! The tests that decide an ancestor carried by txid alone beside a BUMP
//! that proves it (#650): the stable line's 0.18.8 row
//! (`a_parent_carried_by_txid_alone_beside_its_bump_is_refused` in main's
//! `tests/served_internalize_door.rs`), served on this line. The rule the
//! stable line serves: such a BEEF is refused 400 `VALIDATION_ERROR`,
//! nothing written and nothing posted.
//!
//! What this line answers today, by these tests:
//!
//! - the stable line's own BEEF (a payment whose parent is carried by txid
//!   alone beside the BUMP proving that txid), at `POST /internalizeAction`,
//!   and the same shape as a `createAction` source's `inputBEEF`
//!   (`noSend`): refused 400 `VALIDATION_ERROR` in this line's words, the
//!   input whose parent's output the BEEF does not carry named; nothing
//!   written, nothing posted. Each beside its control, the parent carried
//!   whole: admitted (as wire rows 238, 272 and 273 pin for the payment);
//! - a payment whose parent is carried whole with its own BUMP and whose
//!   grandparent is carried by txid alone beside the BUMP proving it: this
//!   line admits it, where the stable line's rule refuses every entry
//!   carried by txid alone. Its test of record is ignored until this
//!   line's wallet library lists the rule, and a live test beside it pins
//!   today's answer by its shape.
//!
//! What the served wallet's concrete `Services` can reach (#637): it is
//! built from the mainnet options with no header service
//! (`tests/support/served_internalize.rs:121-122`, `served_rooted`), and
//! every non-loopback request of this process goes to a closed local port
//! (`seal_network`, `src/test_support/seal.rs:17`, called by each test here
//! before a wallet is built), so a request through it is a fault at once.
//! The storage checks roots against a `TestChainTracker` carrying each
//! named root (`rooted_store`), and its services, through which the
//! internalize door posts, are the toolbox's mock broadcaster before any
//! request (`served_internalize.rs:127`), read back by its call count. On
//! the `createAction` road every action is `noSend`. Nothing is sent.

use crate::seal::seal_network;
use crate::support::*;

use std::sync::Arc;

use axum::http::StatusCode;
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::transaction::{Beef, MerklePath};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use serde_json::{json, Value};

/// This line's refusal of an input whose parent the BEEF carries by txid
/// alone: the offset of the input, its index and its transaction.
fn parent_is_txid_only(offset: usize, txid: &str) -> String {
    format!(
        "spend refused at offset {offset}, input 0 of {txid}: the parent is a txid-only entry: \
         its output is not in the BEEF"
    )
}

/// The served wallet of `root` whose tracker carries each of `roots`.
async fn serving(
    root: &PrivateKey,
    roots: &[(u32, &str)],
) -> (WalletState, axum::Router, Arc<MockWalletServices>) {
    seal_network();
    let posts = Arc::new(accepting());
    let (wallet, app) = served_rooted(root, Some(roots), posts.clone()).await;
    (wallet, app, posts)
}

/// The proof rows the store holds for `txid`.
async fn proof_rows(wallet: &WalletState, txid: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM proven_txs WHERE txid = ?")
        .bind(txid)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap()
}

/// `answer` is 400 `VALIDATION_ERROR` with `message`, and the store and
/// the broadcaster are as `before` left them: nothing written, no proof
/// row for `ancestor`, nothing credited, nothing posted.
async fn refused_and_untouched(
    (status, body): (StatusCode, Value),
    message: Option<&str>,
    wallet: &WalletState,
    before: (i64, i64, i64, i64, i64),
    ancestor: &str,
    posts: &MockWalletServices,
) {
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], "VALIDATION_ERROR", "{body}");
    if let Some(message) = message {
        assert_eq!(body["message"], message, "{body}");
    }
    assert_eq!(stored(wallet).await, before, "nothing written");
    assert_eq!(proof_rows(wallet, ancestor).await, 0, "no proof row");
    assert_eq!(balance(wallet).await, 0, "nothing credited");
    assert_eq!(posts.call_count("post_beef"), 0, "nothing posted");
}

// ---------------------------------------------------------------------------
// The parent carried by txid alone: refused at both doors
// ---------------------------------------------------------------------------

/// The stable line's BEEF, its payment `Paid`'s: the parent carried by txid
/// alone beside the BUMP proving it, posted to `POST /internalizeAction`.
/// Refused 400 `VALIDATION_ERROR`, the payment's input 0 named; no
/// transaction, output, proof or request row written, no proof row for
/// the parent, nothing credited and nothing posted. The control: the same
/// payment with its parent whole is stored, credited and posted once.
#[tokio::test]
async fn a_parent_carried_by_txid_alone_beside_its_bump_is_refused() {
    let paid = Paid::new();
    let (tx, txid, parent) = txid_alone_paying(&paid.lock, 5, true);
    assert_eq!(
        (&txid, &parent),
        (&paid.txid, &paid.parent),
        "the same payment"
    );
    let (wallet, app, posts) = serving(&paid.root, &[(PARENT_HEIGHT, &parent)]).await;
    let before = stored(&wallet).await;

    let answer = internalize(&app, &tx, paid.payment()).await;
    let message = parent_is_txid_only(122, &txid);
    refused_and_untouched(answer, Some(&message), &wallet, before, &parent, &posts).await;

    admitted(&app, &paid.tx, paid.payment()).await;
    assert_eq!(balance(&wallet).await, 4_500, "the control is credited");
    assert_eq!(posts.call_count("post_beef"), 1, "the control posts once");
}

/// A spend of a carried source, signed and not sent: one input naming
/// output 0 of `txid` (an output `00` unlocks) and one output of 1,000 to
/// another key, `input_beef` carried as the request's `inputBEEF`.
async fn create_over(app: &axum::Router, txid: &str, input_beef: Vec<u8>) -> (StatusCode, Value) {
    post_to(
        app,
        "/createAction",
        json!({
            "description": "a spend of a carried source",
            "inputBEEF": input_beef,
            "inputs": [{
                "outpoint": format!("{txid}.0"),
                "unlockingScript": "00",
                "inputDescription": "the carried source",
            }],
            "outputs": [{
                "lockingScript": hex::encode(other_lock()),
                "satoshis": 1000,
                "outputDescription": "an output",
            }],
            "options": { "noSend": true, "randomizeOutputs": false },
        }),
    )
    .await
}

/// The anyone lock `paying`'s parent locks with: `00` unlocks it.
fn anyone() -> Vec<u8> {
    hex::decode(format!("14{}757551", "00".repeat(20))).unwrap()
}

/// The same shape as a `createAction` source: a source whose parent the
/// `inputBEEF` carries by txid alone beside the BUMP proving it, the spend
/// `noSend`. Refused 400 `VALIDATION_ERROR`, the source's input 0 named,
/// nothing written and nothing posted. The control: the source's parent
/// carried whole is signed (its txid and its bytes answered), not posted.
#[tokio::test]
async fn a_source_whose_parent_is_carried_by_txid_alone_beside_its_bump_is_refused() {
    let (atomic, source, parent) = txid_alone_paying(&anyone(), 5, true);
    let input_beef = Beef::from_binary(&atomic).unwrap().to_binary().unwrap();
    let (wallet, app, posts) = serving(&PrivateKey::random(), &[(PARENT_HEIGHT, &parent)]).await;
    let before = stored(&wallet).await;

    let answer = create_over(&app, &source, input_beef).await;
    let message = parent_is_txid_only(86, &source);
    refused_and_untouched(answer, Some(&message), &wallet, before, &parent, &posts).await;

    let (whole, whole_source, _) = beef_paying(&anyone());
    assert_eq!(whole_source, source, "the same source");
    let whole = Beef::from_binary(&whole).unwrap().to_binary().unwrap();
    let (status, body) = create_over(&app, &source, whole).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["txid"].is_string() && body["tx"].is_array(), "{body}");
    assert_eq!(posts.call_count("post_beef"), 0, "noSend posts nothing");
}

// ---------------------------------------------------------------------------
// A grandparent carried by txid alone under a proven parent
// ---------------------------------------------------------------------------

/// `paid`'s payment with its parent carried whole beside its own BUMP at
/// [`PARENT_HEIGHT`] and the parent's own source, the grandparent, carried
/// by txid alone beside the BUMP proving it one block below: the
/// `AtomicBEEF` and the grandparent's txid.
fn txid_alone_grandparent(paid: &Paid) -> (Vec<u8>, String) {
    let (parent, child) = paying(&paid.lock, 5);
    let grandparent = parent.inputs()[0].get_source_txid().unwrap();
    let mut beef = Beef::new();
    beef.merge_bump(MerklePath::from_coinbase_txid(
        &grandparent,
        PARENT_HEIGHT - 1,
    ));
    beef.merge_txid_only(grandparent.clone());
    let bump = beef.merge_bump(MerklePath::from_coinbase_txid(&parent.id(), PARENT_HEIGHT));
    beef.merge_raw_tx(parent.to_binary(), Some(bump)).unwrap();
    beef.merge_raw_tx(child.to_binary(), None).unwrap();
    (beef.to_binary_atomic(&child.id()).unwrap(), grandparent)
}

/// [`txid_alone_grandparent`]'s BEEF posted to a served wallet whose
/// tracker carries both roots: the wallet, the door's answer, the store
/// before, the grandparent's txid and the broadcaster.
async fn post_txid_alone_grandparent() -> (
    WalletState,
    (StatusCode, Value),
    (i64, i64, i64, i64, i64),
    String,
    Arc<MockWalletServices>,
) {
    let paid = Paid::new();
    let (tx, grandparent) = txid_alone_grandparent(&paid);
    let roots = [
        (PARENT_HEIGHT, paid.parent.as_str()),
        (PARENT_HEIGHT - 1, grandparent.as_str()),
    ];
    let (wallet, app, posts) = serving(&paid.root, &roots).await;
    let before = stored(&wallet).await;
    let answer = internalize(&app, &tx, paid.payment()).await;
    (wallet, answer, before, grandparent, posts)
}

/// The rule the stable line serves, for an ancestor carried by txid alone
/// whose child the BEEF proves: refused 400 `VALIDATION_ERROR`, nothing
/// written and nothing posted.
#[tokio::test]
#[ignore = "red until this line's wallet library lists the rule (#650)"]
async fn a_grandparent_carried_by_txid_alone_beside_its_bump_is_refused() {
    let (wallet, answer, before, grandparent, posts) = post_txid_alone_grandparent().await;
    refused_and_untouched(answer, None, &wallet, before, &grandparent, &posts).await;
}

/// The known gap, as this line answers it today: the same BEEF is admitted
/// (200), the payment stored and credited as the unproven child of its
/// proven parent and posted once, and no proof row written for the
/// grandparent. This test fails the day the answer changes; the lane that
/// pins a wallet library listing the rule deletes it and removes the
/// ignore above.
#[tokio::test]
async fn known_gap_a_grandparent_carried_by_txid_alone_is_admitted_today() {
    let (wallet, (status, body), _, grandparent, posts) = post_txid_alone_grandparent().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(proof_rows(&wallet, &grandparent).await, 0, "no proof row");
    assert_eq!(balance(&wallet).await, 4_500, "the payment credited");
    assert_eq!(posts.call_count("post_beef"), 1, "the payment posted");
}
