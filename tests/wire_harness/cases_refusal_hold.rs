//! The doors beside an open hold of a refused payment's coins (the hold
//! default, `bsv_wallet_cli::refusal_hold`), in the `refusal-held` world:
//! the funds' refusal behind an open hold (402 `INSUFFICIENT_FUNDS`, the
//! held input in `held[]` with place 4's reason and the message's holds'
//! clause), the abort of the held payment (409 `CONFLICT`), its
//! `GET /tx/{txid}` (the `held` key), and `GET /health` without a hold (the
//! `fresh` world) and with one. Every added key and clause appears only
//! while a hold is open, so no row before them moves. Recorded last, in a
//! world of its own.

use bsv_wallet_toolbox::WriteOne;
use std::collections::HashMap;

use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::StorageSqlx;
use serde_json::json;

use super::recorder::{get, post, Recorder};
use super::worlds::P2PKH;

const WORLD: &str = "refusal-held";
/// The world's one coin: (seed of the parent's input, height mined,
/// satoshis, derivation suffix under the funded coins' prefix).
const COIN: (u8, u32, u64, &str) = (0xb7, 899_868, 40_000, "SQ==");
/// The refused payment that holds the coin.
pub(crate) const HELD: &str = "7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a";
/// When its hold was opened (unix seconds): a fixed hour, so the replay's
/// `since` is the recording's.
const OPENED_AT: i64 = 1_800_000_000;

/// The `refusal-held` world's rows: one mined coin, spent by our refused
/// payment [`HELD`] (`sending`, its request `unsent`, the tracker's word
/// `built`), whose hold is open; then the coin's column flipped back to
/// spendable with no spender, as a library step that restores an input
/// writes it.
pub(crate) async fn world(
    storage: &StorageSqlx,
    identity: &str,
    key: &PrivateKey,
) -> HashMap<u32, String> {
    let description = "a coin a refused payment holds";
    let (rows, txid, height) =
        super::cases_not_spendable::one_coin(storage, (identity, key), COIN, description).await;
    let payment = sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'sending', 'ref-7a7a7a7a', 1, 0, 1, 0, 'a refused payment', ?, X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(rows.user)
    .bind(HELD)
    .write_on(&rows.store)
    .await
    .unwrap()
    .last_insert_rowid();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unsent', 1, '{}', 0, '{}', X'01000000', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(HELD)
    .write_on(&rows.store)
    .await
    .unwrap();
    let spent = sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE txid = ?")
        .bind(payment)
        .bind(&txid)
        .write_on(&rows.store)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(spent, 1, "the world's one coin");
    let road = bsv_wallet_cli::refusal_hold::Road::Daemon;
    let reason = bsv_wallet_cli::refusal_hold::ABSENCE_REASON;
    let opened = bsv_wallet_cli::refusal_hold::open(storage, HELD, road, reason, OPENED_AT).await;
    assert!(opened.unwrap().is_some(), "the hold opened");
    sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE txid = ?")
        .bind(&txid)
        .write_on(&rows.store)
        .await
        .unwrap();
    bsv_wallet_cli::tracker_host::stored_word(storage, HELD)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tracker_states (txid, word) VALUES (?, 'built')")
        .bind(HELD)
        .write_on(&rows.store)
        .await
        .unwrap();
    HashMap::from([(height, txid)])
}

/// The rows of a world its own module plants, by `name`: the received
/// rule's, the not-spendable coin's (#646), the refusal hold's and the held
/// internalize's.
pub(crate) async fn world_named(
    name: &str,
    storage: &StorageSqlx,
    identity: &str,
    key: &PrivateKey,
) -> HashMap<u32, String> {
    match name {
        "received-rule" | "received-default" => {
            super::cases_received_rule::world(storage, identity, key).await
        }
        "not-spendable" => super::cases_not_spendable::world(storage, identity, key).await,
        "failed-creator" => super::cases_named_refusals::world(storage, identity, key).await,
        "internalize-held" => {
            super::held_world::seed_internalize_held(storage, identity, key).await
        }
        "internalize-beside" => super::cases_received_held::beside(storage).await,
        _ => world(storage, identity, key).await,
    }
}

/// The `broken-holds` world: the hold record's two tables, spoiled: there
/// to read, and keeping none of the columns `GET /health` reads.
pub(crate) async fn broken_holds(storage: &StorageSqlx) {
    for sql in [
        "CREATE TABLE refusal_holds (txid TEXT PRIMARY KEY)",
        "CREATE TABLE refusal_hold_inputs (txid TEXT NOT NULL)",
    ] {
        sqlx::query(sql).write_on(storage).await.unwrap();
    }
}

pub(crate) async fn record(r: &mut Recorder) {
    let refused = r
        .case(
            "createAction.refusalHeld",
            WORLD,
            post(
                "/createAction",
                json!({"description": "wire refusal held",
                    "outputs": [{"lockingScript": P2PKH, "outputDescription": "an output",
                        "satoshis": 1000}],
                    "options": {"randomizeOutputs": false}}),
            ),
        )
        .await;
    assert_eq!(refused.value("/code"), "INSUFFICIENT_FUNDS");
    assert_eq!(refused.value("/held/0/word"), "held");
    let aborted = r
        .case(
            "abortAction.refusalHeld",
            WORLD,
            post("/abortAction", json!({"reference": "ref-7a7a7a7a"})),
        )
        .await;
    assert_eq!(aborted.value("/code"), "CONFLICT");
    let word = r
        .case("tx.refusalHeld", WORLD, get(&format!("/tx/{HELD}")))
        .await;
    assert_eq!(word.value("/held/road"), "daemon");
    r.case("health.none", "fresh", get("/health")).await;
    let health = r.case("health.refusalHeld", WORLD, get("/health")).await;
    assert_eq!(health.value("/refusalHolds/open"), 1);
    let fault = r
        .case("health.hostFault", "broken-holds", get("/health"))
        .await;
    assert_eq!(fault.value("/code"), "ERR_HEALTH");
}

/// The manifest's notes of rows 301 to 306.
pub(crate) fn notes() -> Vec<(String, String)> {
    [
        (
            "301-createAction.refusalHeld.json",
            "The hold default for a refused payment's coins (the owner's word of 2026-11-28), the refusal-held world: a mined coin spent by our refused payment 7a7a..7a (sending, its request unsent), whose hold is open, then the coin's column flipped back to spendable with no spender. Every added key and clause appears only while a hold is open; new, recorded last, so no file before it moves. 402 INSUFFICIENT_FUNDS: the flipped input is in held[] with the word held and place 4's reason, nothing offered, and the message gains the holds' clause.",
        ),
        (
            "302-abortAction.refusalHeld.json",
            "The hold default for a refused payment's coins (the owner's word of 2026-11-28), the refusal-held world: a mined coin spent by our refused payment 7a7a..7a (sending, its request unsent), whose hold is open, then the coin's column flipped back to spendable with no spender. Every added key and clause appears only while a hold is open; new, recorded last, so no file before it moves. 409 CONFLICT: the abort of the held payment by its reference is refused with place 3's text; nothing freed.",
        ),
        (
            "303-tx.refusalHeld.json",
            "The hold default for a refused payment's coins (the owner's word of 2026-11-28), the refusal-held world: a mined coin spent by our refused payment 7a7a..7a (sending, its request unsent), whose hold is open, then the coin's column flipped back to spendable with no spender. Every added key and clause appears only while a hold is open; new, recorded last, so no file before it moves. GET /tx/{txid} of the held payment: its word with the added key held, {since, road, reason}.",
        ),
        (
            "304-health.none.json",
            "The hold default: GET /health, a new host read of the wallet's router, in the fresh world with no hold: refusalHolds all zeros. New, recorded last.",
        ),
        (
            "305-health.refusalHeld.json",
            "The hold default for a refused payment's coins (the owner's word of 2026-11-28), the refusal-held world: a mined coin spent by our refused payment 7a7a..7a (sending, its request unsent), whose hold is open, then the coin's column flipped back to spendable with no spender. Every added key and clause appears only while a hold is open; new, recorded last, so no file before it moves. GET /health with the hold open: one hold of 40000 sats, the basket beside it 40000 (the flipped input counted once, as held), pastShare true.",
        ),
        (
            "306-health.hostFault.json",
            "The hold default: GET /health over a store fault, the broken-holds world (the hold record's two tables there to read and keeping none of the columns the read asks): 500 ERR_HEALTH, the host routes' fault, as /chain-feed's ERR_CHAIN_FEED and /tx/{txid}'s ERR_TX_WORD. New, recorded last, so no file before it moves.",
        ),
    ]
    .into_iter()
    .map(|(f, n)| (f.to_string(), n.to_string()))
    .collect()
}
