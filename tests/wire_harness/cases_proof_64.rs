//! A transaction of exactly 64 bytes is never taken as proven by a merkle
//! path (BRC-237; bsv-rs's advisory GHSA-jjhc-7hvh-c3hm), at the served
//! doors, in the `funded` world: this host screens every bundle a caller
//! hands to a door of the wallet library, and an entry of exactly 64 bytes
//! that names a BUMP or that any merkle path of the bundle carries is
//! refused by name before the door, 400 `VALIDATION_ERROR`, nothing asked,
//! stored or posted. The subject is the witnesses' data
//! (`src/test_support/proof_64.rs`), whose block root the header stub
//! answers at [`AT`]. The accepting side of a proven BEEF is 286. Recorded last, so
//! no file before them moves.

use serde_json::json;

use super::cases_scripts::{basket_listing, insertion_into};
use super::proof_64_data::{child_of, control_raw, ordinary, sixty_four};
use super::recorder::{post, Recorder};

const WORLD: &str = "funded";
/// The basket the rows insert into.
const BASKET: &str = "wire proof64";
/// The height of the witnesses' block, whose root the header stub answers
/// (at least 100 below its tip, as the others, bsv-rs #734).
pub(crate) const AT: u32 = 899_870;

/// The witnesses' block root at [`AT`], for the header stub.
pub(crate) fn root() -> (u32, String) {
    (AT, sixty_four(AT).root)
}

fn insertion(atomic: &[u8], description: &str) -> serde_json::Value {
    insertion_into(BASKET, atomic, description)
}

pub(crate) async fn record(r: &mut Recorder) {
    let planted = sixty_four(AT);
    r.case(
        "internalizeAction.proof64.provenSubject",
        WORLD,
        post(
            "/internalizeAction",
            insertion(&planted.atomic_beef(), "wire proof64 subject"),
        ),
    )
    .await;

    // The same entry as a proven ancestor of an unproven subject.
    let child = child_of(&planted.txid);
    let child_txid = bsv_sdk::transaction::Transaction::from_binary(&child)
        .unwrap()
        .id();
    let mut beef = planted.beef();
    beef.merge_raw_tx(child, None).unwrap();
    let atomic = beef.to_binary_atomic(child_txid.parse().unwrap()).unwrap();
    r.case(
        "internalizeAction.proof64.provenAncestor",
        WORLD,
        post(
            "/internalizeAction",
            insertion(&atomic, "wire proof64 ancestor"),
        ),
    )
    .await;

    // The subject under a BUMP index naming a BUMP that does not carry it.
    let other = ordinary(control_raw(), AT - 1);
    r.case(
        "internalizeAction.proof64.foreignBump",
        WORLD,
        post(
            "/internalizeAction",
            insertion(
                &planted.atomic_under(&other.path),
                "wire proof64 foreign BUMP",
            ),
        ),
    )
    .await;

    let source = planted.beef().to_binary().unwrap();
    record_source(
        r,
        "createAction.proof64.provenSource",
        &planted.txid,
        source,
    )
    .await;
    basket_listing(r, "listOutputs.proof64.basket", WORLD, BASKET).await;
    // The same source, a merkle path of the bundle carrying it.
    let carried = planted.carried_beef(&[]);
    record_source(
        r,
        "createAction.proof64.carriedSource",
        &planted.txid,
        carried,
    )
    .await;
}

/// The 64-byte entry as a proven source of `txid` in a caller's
/// `inputBEEF`, recorded as `name`.
async fn record_source(r: &mut Recorder, name: &str, txid: &str, input_beef: Vec<u8>) {
    r.case(
        name,
        WORLD,
        post(
            "/createAction",
            json!({
                "description": "wire proof64 source",
                "inputBEEF": input_beef,
                "inputs": [{
                    "outpoint": format!("{txid}.0"),
                    "unlockingScriptLength": 1,
                    "inputDescription": "the carried source",
                }],
                "outputs": [{
                    "lockingScript": "51",
                    "satoshis": 500,
                    "outputDescription": "an output",
                }],
                "options": {"signAndProcess": false, "randomizeOutputs": false},
            }),
        ),
    )
    .await;
}

pub(crate) fn notes() -> Vec<(String, String)> {
    [
        ("295-internalizeAction.proof64.provenSubject.json", "BRC-237 (GHSA-jjhc-7hvh-c3hm): a basket insertion whose subject is a transaction of exactly 64 bytes under a merkle path whose root the header stub answers: refused by the host's screen before the door, 400 VALIDATION_ERROR naming the transaction and the rule; nothing stored (299), nothing posted. New; recorded last, so no file before it moves."),
        ("296-internalizeAction.proof64.provenAncestor.json", "BRC-237: the same entry as the proven ancestor of an unproven subject: the screen reads every entry, 400 VALIDATION_ERROR naming the ancestor; nothing stored (299)."),
        ("297-internalizeAction.proof64.foreignBump.json", "BRC-237: the 64-byte subject under a BUMP index naming a BUMP that does not carry it: 400 VALIDATION_ERROR by the rule, before the door; nothing stored (299)."),
        ("298-createAction.proof64.provenSource.json", "BRC-237: createAction with the 64-byte entry as a proven source in inputBEEF: 400 VALIDATION_ERROR naming the transaction and the rule, before the spend gate reads a coin; nothing built."),
        ("299-listOutputs.proof64.basket.json", "BRC-237: the basket after 295 to 298 holds nothing: the refusals stored nothing."),
        ("300-createAction.proof64.carriedSource.json", "BRC-237: createAction with the 64-byte entry as a source in inputBEEF that a merkle path of the bundle carries: 400 VALIDATION_ERROR naming the transaction and the rule, before the spend gate reads a coin; nothing built. New; recorded last, so no file before it moves."),
    ]
    .into_iter()
    .map(|(f, n)| (f.to_string(), n.to_string()))
    .collect()
}
