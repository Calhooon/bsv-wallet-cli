//! Of two payments that spend one coin, one is counted and offered (#746): the
//! later one's answer at the receive door, and each refusal of an action that
//! is itself the second spender. Recorded last of all, so no file before it
//! moves.
use bsv_sdk::script::{LockingScript, UnlockingScript};
use bsv_sdk::transaction::{Beef, MerklePath, Transaction, TransactionInput, TransactionOutput};
use bsv_wallet_cli::server::handlers::WalletState;
use bsv_wallet_toolbox::{MonitorStorage, WriteOne};
use serde_json::{json, Value};

use super::cases_internalize_door::payment;
use super::fixture::NORMALIZER;
use super::recorder::{post, Recorder};
use super::worlds::{p2pkh, parent_tx, P2PKH};
use crate::wire_support::{Req, BOUND, ROOT_KEY};

/// No coin of its own, and a local ARC that takes every post.
const PAIR: &str = "one-offered";
/// The same, and a payment whose child's proof was taken back once an action
/// was built on the child.
const TAKEN_BACK: &str = "one-offered-proof-gone";

/// A received payment that fails as the wallet writes the action built on it.
const FAILS: &str = "payment-fails";

/// A payment that reads `failed` here and is mined, and a received one whose
/// stored bytes are another transaction's.
const FAILED_HERE: &str = "failed-here";

/// The blocks of the two makers, of the mined spender and of the child.
const AT: [u32; 4] = [899_840, 899_841, 899_842, 899_843];

/// A script `00` spends.
fn anyone() -> Vec<u8> {
    hex::decode(format!("14{}757551", "00".repeat(20))).unwrap()
}

/// The wallet's own key for the stranger's payment.
fn ours() -> Vec<u8> {
    let wallet = bsv_sdk::primitives::PrivateKey::from_hex(ROOT_KEY).unwrap();
    p2pkh(&super::payments::derived_key(&wallet).hash160())
}

/// A coin of 10,000 anyone spends.
fn maker(seed: u8) -> Transaction {
    parent_tx(seed, 10_000, &anyone())
}

/// A spend of `of`'s output `vout`.
fn spend(of: &Transaction, vout: u32, outputs: &[(u64, Vec<u8>)]) -> Transaction {
    let mut coin = TransactionInput::new(of.txid(), vout);
    coin.unlocking_script = Some(UnlockingScript::from_hex("00").unwrap());
    let output = |(satoshis, script): &(u64, Vec<u8>)| {
        TransactionOutput::new(*satoshis, LockingScript::from_binary(script).unwrap())
    };
    Transaction::with_params(1, vec![coin], outputs.iter().map(output).collect(), 0)
}

/// The spender in a block, of the second maker's coin.
fn mined() -> Transaction {
    spend(&maker(0xfa), 0, &[(8_000, hex::decode(P2PKH).unwrap())])
}

/// A payment, and the wallet's own that spends the output beside it.
fn below_and_child() -> [Transaction; 2] {
    let below = spend(&maker(0xf9), 0, &[(1_000, ours()), (8_000, anyone())]);
    let child = spend(&below, 1, &[(6_000, ours())]);
    [below, child]
}

/// The payment that fails.
fn failing() -> Transaction {
    spend(&maker(0xf9), 0, &[(4_000, ours())])
}

/// The roots the header stub answers.
pub(crate) fn roots() -> std::collections::HashMap<u32, String> {
    let [_, child] = below_and_child();
    let blocks = [maker(0xf9), maker(0xfa), mined(), child];
    AT.into_iter().zip(blocks.map(|tx| tx.id())).collect()
}

/// `tx` in the block `at`, and what spends it with no proof, if anything does.
fn beef(tx: &Transaction, at: u32, over: Option<&Transaction>) -> Beef {
    let mut beef = Beef::new();
    let bump = beef.merge_bump(MerklePath::from_coinbase_txid(tx.txid(), at));
    beef.merge_raw_tx(tx.to_binary(), Some(bump)).unwrap();
    if let Some(over) = over {
        beef.merge_raw_tx(over.to_binary(), None).unwrap();
    }
    beef
}

/// `subject` of `beef` at the receive door, as `output`.
fn door(beef: &mut Beef, subject: &Transaction, output: Value) -> Req {
    let tx = beef.to_binary_atomic(subject.txid()).unwrap();
    let body = json!({"tx": tx, "outputs": [output], "description": "wire one offered"});
    post("/internalizeAction", body)
}

fn apart() -> Value {
    json!({"outputIndex": 0, "protocol": "basket insertion",
        "insertionRemittance": {"basket": "apart"}})
}

/// An unsigned action of `satoshis` over the coin of the maker `seed`.
fn over_the_coin(seed: u8, at: u32, satoshis: u64) -> Req {
    let maker = maker(seed);
    let coin = json!({"outpoint": format!("{}.0", maker.id()), "unlockingScriptLength": 1,
        "inputDescription": "a coin spent already"});
    let body = json!({"description": "wire one offered", "inputs": [coin],
        "inputBEEF": beef(&maker, at, None).to_binary().unwrap(),
        "outputs": [{"lockingScript": P2PKH, "satoshis": satoshis,
            "outputDescription": "an output"}]});
    post("/createAction", body)
}

/// An unsigned action that names the coin of `tx`, which no block holds, and
/// brings it over its maker, in the block `at`.
fn names_the_coin_of(tx: &Transaction, maker: &Transaction, at: u32) -> Req {
    let coin = json!({"outpoint": format!("{}.0", tx.id()), "unlockingScriptLength": 107,
        "inputDescription": "a coin it names"});
    let body = json!({"description": "wire one offered", "inputs": [coin],
        "inputBEEF": beef(maker, at, Some(tx)).to_binary().unwrap(),
        "allowPending": "received",
        "outputs": [{"lockingScript": P2PKH, "satoshis": 500,
            "outputDescription": "an output"}]});
    post("/createAction", body)
}

/// What a world holds before its first row: [`PAIR`] the mined spender, in a
/// basket of the caller's; [`TAKEN_BACK`] the payment, its mined child and an
/// action built on the child and posted, the child's block replaced after.
pub(crate) async fn prepare(name: &str, router: &axum::Router, wallet: &WalletState) {
    let [below, child] = below_and_child();
    let spent = json!({"description": "wire one offered", "outputs": [{"satoshis": 1_000,
        "lockingScript": P2PKH, "outputDescription": "an output"}]});
    let before = match name {
        PAIR => vec![door(&mut beef(&mined(), AT[2], None), &mined(), apart())],
        TAKEN_BACK => vec![
            door(
                &mut beef(&maker(0xf9), AT[0], Some(&below)),
                &below,
                apart(),
            ),
            door(&mut beef(&child, AT[3], None), &child, payment()),
            post("/createAction", spent),
        ],
        FAILS => vec![door(
            &mut beef(&maker(0xf9), AT[0], Some(&failing())),
            &failing(),
            payment(),
        )],
        FAILED_HERE => vec![
            door(
                &mut beef(&maker(0xfa), AT[1], Some(&mined())),
                &mined(),
                apart(),
            ),
            door(
                &mut beef(&maker(0xf9), AT[0], Some(&failing())),
                &failing(),
                apart(),
            ),
        ],
        _ => return,
    };
    let takes_proofs = wallet.storage().set_max_acceptable_proof_height(AT[3]);
    takes_proofs.await.unwrap();
    for request in before {
        let (resp, _) = NORMALIZER.serve(router, &request).await;
        assert_eq!(resp.status, 200, "{name}");
    }
    if name == FAILS {
        let fails = sqlx::query(
            "CREATE TRIGGER payment_fails AFTER UPDATE OF input_beef ON transactions \
             WHEN NEW.status = 'unsigned' BEGIN UPDATE transactions SET status = 'failed' \
             WHERE transaction_id <> NEW.transaction_id; END",
        );
        fails.write_on(wallet.storage()).await.unwrap();
    }
    if name == FAILED_HERE {
        let (gone, other) = (mined().id(), maker(0xf9).to_binary());
        for (sql, bytes, txid) in [
            (
                "UPDATE transactions SET status = 'failed', raw_tx = ? WHERE txid = ?",
                mined().to_binary(),
                gone.clone(),
            ),
            (
                "UPDATE proven_tx_reqs SET status = 'invalid', raw_tx = ? WHERE txid = ?",
                mined().to_binary(),
                gone,
            ),
            (
                "UPDATE transactions SET input_beef = NULL, raw_tx = ? WHERE txid = ?",
                other.clone(),
                failing().id(),
            ),
            (
                "UPDATE proven_tx_reqs SET input_beef = NULL, raw_tx = ? WHERE txid = ?",
                other,
                failing().id(),
            ),
        ] {
            let written = sqlx::query(sql).bind(bytes).bind(txid);
            let written = written.write_on(wallet.storage()).await.unwrap();
            assert_eq!(written.rows_affected(), 1, "{sql}");
        }
    }
    if name == TAKEN_BACK {
        let gone = wallet.storage().demote_stale_proof(&child.id()).await;
        assert!(gone.unwrap());
    }
}

pub(crate) async fn record(r: &mut Recorder) {
    let coin = maker(0xf9);
    let first = spend(&coin, 0, &[(4_000, ours())]);
    let second = spend(&coin, 0, &[(4_500, ours())]);
    let brought = |tx: &Transaction| door(&mut beef(&coin, AT[0], Some(tx)), tx, payment());
    let taken = brought(&first);
    let taken = r.case("internalizeAction.pairFirst", PAIR, taken).await;
    assert_eq!(taken.value("/accepted"), true);
    let held = brought(&second);
    let held = r.case("internalizeAction.pairSecond", PAIR, held).await;
    assert_eq!(held.value("/code"), 5);
    assert_eq!(held.value("/sendWithResults/0/status"), "sending");
    let review = json!({"competingTxs": [first.id()], "status": "doubleSpend",
        "txid": second.id()});
    assert_eq!(held.value("/reviewActionResults/0"), review);

    let [below, _] = below_and_child();
    let first = "the parent has no unspent output at vout 0".to_string();
    let mined = format!("is spent by {}, which is mined", mined().id());
    let built_on = format!("is spent by {}, which it is built on", below.id());
    for (name, world, request, why) in [
        (
            "secondToFirst",
            PAIR,
            over_the_coin(0xf9, AT[0], 12_000),
            first,
        ),
        (
            "secondToMined",
            PAIR,
            over_the_coin(0xfa, AT[1], 9_000),
            mined,
        ),
        (
            "secondToItsOwn",
            TAKEN_BACK,
            over_the_coin(0xf9, AT[0], 11_000),
            built_on,
        ),
    ] {
        let refused = r
            .case(&format!("createAction.{name}"), world, request)
            .await;
        assert_eq!(refused.value("/code"), "VALIDATION_ERROR");
        let message = refused.value("/message");
        assert!(message.as_str().unwrap().ends_with(&why), "{message}");
    }

    // A coin named, asked of the transaction that made it.
    let stranger = |seed| spend(&maker(seed), 0, &[(7_000, anyone())]);
    for (name, seed, at, why) in [
        ("namedWaits", 0xf9, AT[0], "or is built on one that ended"),
        ("namedBesideMined", 0xfa, AT[1], "which is mined"),
    ] {
        let request = names_the_coin_of(&stranger(seed), &maker(seed), at);
        let refused = r.case(&format!("createAction.{name}"), PAIR, request).await;
        assert_eq!(refused.value("/code"), "VALIDATION_ERROR");
        let message = refused.value("/message");
        assert!(message.as_str().unwrap().ends_with(why), "{message}");
    }

    // The whole coin less its fee: no change, whose derivation is random.
    let whole = json!({"description": "wire one offered", "allowPending": "received",
        "outputs": [{"lockingScript": P2PKH, "satoshis": 3_980,
            "outputDescription": "an output"}],
        "options": {"signAndProcess": false, "randomizeOutputs": false}});
    let made = post("/createAction", whole);
    let made = r.case("createAction.beforeItFails", FAILS, made).await;
    let sign = json!({"spends": {}, "reference": BOUND, "options": {"noSend": true}});
    let sign = post("/signAction", sign);
    let sign = sign.bind("/reference", &made, "/signableTransaction/reference");
    let refused = r.case("signAction.overAFailedPayment", FAILS, sign).await;
    assert_eq!(refused.value("/code"), "CONFLICT");
    let message = refused.value("/message");
    let why = format!("Failed ancestor: {} is failed", failing().id());
    assert!(message.as_str().unwrap().starts_with(&why), "{message}");
    record_failed_here(r).await;
}

/// What the store's bytes and a checked proof decide at the two doors.
async fn record_failed_here(r: &mut Recorder) {
    let coin = json!({"outpoint": format!("{}.0", failing().id()), "unlockingScriptLength": 107,
        "inputDescription": "a coin it names"});
    let body = json!({"description": "wire one offered", "inputs": [coin],
        "allowPending": "received",
        "outputs": [{"lockingScript": P2PKH, "satoshis": 500,
            "outputDescription": "an output"}]});
    let body = post("/createAction", body);
    let refused = r
        .case("createAction.namedWithNoBytes", FAILED_HERE, body)
        .await;
    assert_eq!(refused.value("/code"), "VALIDATION_ERROR");
    let message = refused.value("/message");
    let why = format!(
        "inputs[0]: the bytes of transaction {} are not stored: inputBEEF may carry them",
        failing().id()
    );
    assert!(message.as_str().unwrap().ends_with(&why), "{message}");

    let proven = door(&mut beef(&mined(), AT[2], None), &mined(), apart());
    let name = "internalizeAction.failedThenMined";
    let taken = r.case(name, FAILED_HERE, proven).await;
    assert_eq!(taken.value("/accepted"), true);
}

/// The manifest's notes of these rows.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("332-internalizeAction.pairFirst.json", "#746: a received payment a node takes, 200: the first of two that spend one coin. New; recorded last, so no file before it moves."),
        ("333-internalizeAction.pairSecond.json", "#746: the second payment that spends 332's coin, valid and taken by the same node: held, 400, numeric code 5, `sending`, `reviewActionResults` `doubleSpend` and `competingTxs` naming 332's, where it answered 200 accepted and a balance counted the coin twice. It is kept, and taken once 332's ends or its own proof is checked (`tests/served_internalize_door/one_offered.rs`). New."),
        ("334-createAction.secondToFirst.json", "#746: an action that names the coin 332's spends and that 332's own coin would pay for: 400 VALIDATION_ERROR, the coin is spent in the bundle, nothing reserved. New."),
        ("335-createAction.secondToMined.json", "#746: an action that names a coin a mined transaction of the wallet spends: 400 VALIDATION_ERROR naming that one, `which is mined`, nothing reserved. New."),
        ("336-createAction.secondToItsOwn.json", "#746: an action that names a coin spent by a payment that what pays for it is built on, whose child's block was replaced since: 400 VALIDATION_ERROR naming that payment, `which it is built on`, nothing reserved. New."),
        ("337-createAction.namedWaits.json", "#746: an action that names a coin of a transaction it brings, in no block, that spends the coin 332's payment spends: 400 VALIDATION_ERROR naming the input and the coin, whose transaction would wait beside 332's; nothing written. New; recorded last, so no file before it moves."),
        ("338-createAction.namedBesideMined.json", "#746: the same where a mined transaction of the wallet spends that coin: 400 VALIDATION_ERROR naming the coin spent and the mined one, `which is mined`; nothing written. New."),
        ("339-createAction.beforeItFails.json", "#746: an unsigned action over a received payment, which fails as the action is written. New; recorded last, so no file before it moves."),
        ("340-signAction.overAFailedPayment.json", "#746: 339's action signed with `noSend`: 409 CONFLICT naming the failed payment, no signed bytes handed out, the action left as it was; it answered 200 with them. New."),
        ("341-createAction.namedWithNoBytes.json", "#746: an action that names a coin whose transaction's stored bytes are another's, with no `inputBEEF`: 400 VALIDATION_ERROR naming the input and the transaction, nothing written; it answered 409 CONFLICT. New; recorded last, so no file before it moves."),
        ("342-internalizeAction.failedThenMined.json", "#746: a payment that reads `failed` here, brought with a proof this store checks: 200, and it is completed; it answered 400. New."),
    ]
    .map(|(file, why)| (file.to_string(), why.to_string()))
    .to_vec()
}
