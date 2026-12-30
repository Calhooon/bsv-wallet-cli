//! What a bundle brought to this wallet may do (#746), served in the
//! `internalize-beside` world: a payment in a confiscation transaction with no
//! proof, and a coin two transactions spend, one the store's and one the
//! call's. Recorded last of all, so no file before it moves.
use bsv_sdk::script::{LockingScript, UnlockingScript};
use bsv_sdk::transaction::{Beef, MerklePath, Transaction, TransactionInput, TransactionOutput};
use serde_json::json;

use super::cases_received_held::BESIDE;
use super::payments::derived_key;
use super::recorder::{post, Recorder};
use super::worlds::{p2pkh, parent_tx, proven_atomic, P2PKH};
use crate::wire_support::ROOT_KEY;

/// The blocks of the coin's maker and of its first spender.
const MAKER_AT: u32 = 899_860;
const FIRST_AT: u32 = 899_861;

/// The coin's maker, its script one `00` spends.
fn maker() -> Transaction {
    let anyone = format!("14{}757551", "00".repeat(20));
    parent_tx(0xf8, 10_000, &hex::decode(anyone).unwrap())
}

/// A spend of [`maker`]'s coin into `outputs`.
fn spend(outputs: &[(u64, &str)]) -> Transaction {
    let mut coin = TransactionInput::new(maker().txid(), 0);
    coin.unlocking_script = Some(UnlockingScript::from_hex("00").unwrap());
    let output = |(satoshis, script): &(u64, &str)| {
        TransactionOutput::new(*satoshis, LockingScript::from_hex(script).unwrap())
    };
    Transaction::with_params(1, vec![coin], outputs.iter().map(output).collect(), 0)
}

/// The spender the store holds, mined at [`FIRST_AT`].
fn first() -> Transaction {
    spend(&[(8_000, P2PKH)])
}

/// The roots the header stub answers.
pub(crate) fn roots() -> [(u32, String); 2] {
    [(MAKER_AT, maker().id()), (FIRST_AT, first().id())]
}

/// `tx` with no proof, over the maker with its own.
fn over_the_maker(tx: &Transaction) -> Beef {
    let maker = maker();
    let mut beef = Beef::new();
    let bump = beef.merge_bump(MerklePath::from_coinbase_txid(maker.txid(), MAKER_AT));
    beef.merge_raw_tx(maker.to_binary(), Some(bump)).unwrap();
    beef.merge_raw_tx(tx.to_binary(), None).unwrap();
    beef
}

pub(crate) async fn record(r: &mut Recorder) {
    let wallet = bsv_sdk::primitives::PrivateKey::from_hex(ROOT_KEY).unwrap();
    let ours = hex::encode(p2pkh(&derived_key(&wallet).hash160()));
    let paid = spend(&[(0, "006a04636674780101"), (9_000, &ours)]);
    let mut payment = super::cases_internalize_door::payment();
    payment["outputIndex"] = json!(1);
    let door = |tx: Vec<u8>, output| {
        let body = json!({"tx": tx, "outputs": [output], "description": "wire a bundle"});
        post("/internalizeAction", body)
    };
    let tx = over_the_maker(&paid).to_binary_atomic(paid.txid()).unwrap();
    let refused = door(tx, payment);
    let refused = r
        .case("internalizeAction.confiscationUnproven", BESIDE, refused)
        .await;
    assert_eq!(refused.value("/code"), "VALIDATION_ERROR");

    let insertion = json!({"outputIndex": 0, "protocol": "basket insertion",
        "insertionRemittance": {"basket": "first"}});
    let held = door(proven_atomic(&first(), FIRST_AT), insertion);
    let held = r.case("internalizeAction.firstSpender", BESIDE, held).await;
    assert_eq!(held.value("/accepted"), true);

    let second = spend(&[(7_000, P2PKH)]);
    let named = |tx: &Transaction| {
        json!({"outpoint": format!("{}.0", tx.id()), "unlockingScriptLength": 107,
            "inputDescription": "a coin of each"})
    };
    let body = json!({"description": "wire a bundle", "inputs": [named(&first()), named(&second)],
        "inputBEEF": over_the_maker(&second).to_binary().unwrap()});
    let refused = post("/createAction", body);
    let refused = r.case("createAction.oneCoinTwice", BESIDE, refused).await;
    assert_eq!(refused.value("/code"), "VALIDATION_ERROR");
}

/// The manifest's notes of these rows.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("329-internalizeAction.confiscationUnproven.json", "#746: a payment in a confiscation transaction (its first output script says so) with no proof: the wallet library does not judge it, 400 VALIDATION_ERROR in its words, nothing stored, where it was recorded and held before. The same transaction with its proof is taken (`tests/served_internalize_door/coin_once.rs`). New; recorded last, so no file before it moves."),
        ("330-internalizeAction.firstSpender.json", "#746: a mined transaction taken in by its proof, 200: the one that spends 331's coin first. New."),
        ("331-createAction.oneCoinTwice.json", "#746: an action that names a coin of 330's transaction and one of a transaction it brings, with no proof, that spends the coin 330's spends: refused in the wallet library's words, 400 VALIDATION_ERROR, nothing reserved. New."),
    ]
    .map(|(file, why)| (file.to_string(), why.to_string()))
    .to_vec()
}
