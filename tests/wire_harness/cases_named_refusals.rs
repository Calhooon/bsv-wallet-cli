//! Two coins named in `createAction`'s `inputs` that the wallet library
//! refuses by itself (#746), its words carried by the door: a basket coin
//! whose own creating transaction the store reads `failed`, in a world of its
//! own, and an outpoint this wallet does not hold, in `fresh`. Recorded last
//! of all, so no file before them moves.
use std::collections::HashMap;

use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use serde_json::json;

use super::cases_not_spendable::one_coin;
use super::recorder::{post, Recorder};
use super::worlds::{funded_lock, parent_tx, UNKNOWN};
use crate::wire_support::ROOT_KEY;

const WORLD: &str = "failed-creator";
/// The world's one coin, as `not-spendable`'s is written.
const COIN: (u8, u32, u64, &str) = (0xb7, 899_870, 50_000, "SQ==");

/// The `failed-creator` world's rows: one output of a payment of ours that
/// failed, never proven, kept in the basket `kept` with its flag still 1.
pub(crate) async fn world(
    storage: &StorageSqlx,
    identity: &str,
    key: &PrivateKey,
) -> HashMap<u32, String> {
    let description = "a failed payment's coin";
    let (rows, txid, _) = one_coin(storage, (identity, key), COIN, description).await;
    for sql in [
        "INSERT INTO output_baskets (user_id, name, number_of_desired_utxos, minimum_desired_utxo_value, created_at, updated_at) \
         SELECT user_id, 'kept', 0, minimum_desired_utxo_value, created_at, updated_at FROM output_baskets \
         WHERE basket_id = (SELECT basket_id FROM outputs WHERE txid = ?)",
        "UPDATE outputs SET change = 0, provided_by = 'you', purpose = '', \
         basket_id = (SELECT basket_id FROM output_baskets WHERE name = 'kept') WHERE txid = ?",
        "UPDATE transactions SET status = 'failed', is_outgoing = 1, proven_tx_id = NULL WHERE txid = ?",
        "DELETE FROM proven_txs WHERE txid = ?",
    ] {
        let written = sqlx::query(sql).bind(&txid).write_on(&rows.store).await;
        assert_eq!(written.unwrap().rows_affected(), 1, "{sql}");
    }
    HashMap::new()
}

/// `POST /createAction` naming `outpoint` alone, with no `inputBEEF`.
fn naming(outpoint: &str) -> serde_json::Value {
    json!({"description": "wire named refusal",
        "inputs": [{"outpoint": outpoint, "unlockingScriptLength": 107,
            "inputDescription": "a named coin"}]})
}

pub(crate) async fn record(r: &mut Recorder) {
    let key = PrivateKey::from_hex(ROOT_KEY).unwrap();
    let (seed, _, satoshis, suffix) = COIN;
    let failed = parent_tx(seed, satoshis, &funded_lock(&key, suffix)).id();
    let door = post("/createAction", naming(&format!("{failed}.0")));
    let refused = r.case("createAction.failedCreatorNamed", WORLD, door).await;
    assert_eq!(refused.value("/code"), "CONFLICT");
    let told = refused.value("/message");
    let told = told.as_str().expect("a message");
    assert!(
        told.starts_with(&format!("Failed ancestor: {failed} ")),
        "{told}"
    );

    let door = post("/createAction", naming(&format!("{UNKNOWN}.0")));
    let refused = r.case("createAction.notHeldNamed", "fresh", door).await;
    assert_eq!(refused.value("/code"), "VALIDATION_ERROR");
    let told = refused.value("/message");
    let told = told.as_str().expect("a message");
    let words = format!(
        "inputs[0]: output {UNKNOWN}:0 not found in storage. \
         Provide input_beef for external inputs."
    );
    assert!(told.ends_with(&words), "{told}");
}

/// The manifest's notes of these rows.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("322-createAction.failedCreatorNamed.json", "#746: a basket coin named in `inputs` whose own creating transaction the store reads `failed`: the wallet library refuses it, 409 CONFLICT, the message naming that transaction. New; recorded last, so no file before it moves."),
        ("323-createAction.notHeldNamed.json", "#746: an outpoint this wallet does not hold, named in `inputs` with no `inputBEEF`: the wallet library's 400 VALIDATION_ERROR, naming the input and the outpoint. New."),
    ]
    .map(|(file, why)| (file.to_string(), why.to_string()))
    .to_vec()
}
