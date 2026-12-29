//! An outpoint named in `inputs` that this wallet does not hold and whose
//! transaction the caller's `inputBEEF` does not carry whole (#746): what
//! the library refuses by itself, and what the door answers.

use super::user_scope::{another_program_writes, one_wallet, TwoUsers};
use super::*;
use axum::response::IntoResponse;
use bsv_sdk::transaction::Beef;

/// What the caller's `inputBEEF` holds of the outpoint it names: never its
/// transaction whole.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Brings {
    NoBeef,
    /// Another transaction, whole.
    AnotherTransaction,
    /// The named transaction's id and no bytes of it.
    ItsIdAlone,
    /// Bytes that are no BEEF.
    NotABeef,
}

const BRINGS: [Brings; 4] = [
    Brings::NoBeef,
    Brings::AnotherTransaction,
    Brings::ItsIdAlone,
    Brings::NotABeef,
];

impl Brings {
    fn beef(self, txid: &str) -> Option<Vec<u8>> {
        let mut beef = Beef::new();
        match self {
            Self::NoBeef => return None,
            Self::NotABeef => return Some(vec![0, 1, 2]),
            Self::ItsIdAlone => {
                beef.merge_txid_only(txid.parse().unwrap());
            }
            Self::AnotherTransaction => {
                let raw = crate::test_support::fixture_raw(&fixture_txid(0xe7));
                beef.merge_raw_tx(raw, None).unwrap();
            }
        }
        Some(beef.to_binary().unwrap())
    }
}

/// A store of this wallet's 50,000 satoshi change coin and its 9,000 satoshi
/// coin kept in a named basket, both mined.
struct World {
    two: TwoUsers,
    kept: String,
}

/// The wallet alone on its store, both coins its own.
async fn alone() -> (super::user_scope::Alone, String) {
    let alone = one_wallet().await;
    let (storage, services) = (alone.wallet.storage(), alone.wallet.services());
    let (funds, _) = mined_coin(storage, alone.me, 0xa1, 50_000, 800).await;
    let (kept, id) = mined_coin(storage, alone.me, 0xa2, 9_000, 801).await;
    in_other_basket(storage, &kept, alone.me.1).await;
    sqlx::query("UPDATE outputs SET change = 0, provided_by = 'you' WHERE output_id = ?")
        .bind(id)
        .write_on(storage)
        .await
        .unwrap();
    services.set_header_for_height(header(800, &funds, 0));
    services.set_header_for_height(header(801, &kept, 0));
    (alone, kept)
}

/// The same, a second user's coin written to the file beside them.
async fn world() -> World {
    let (alone, kept) = alone().await;
    World {
        two: another_program_writes(alone).await,
        kept,
    }
}

/// A payment of 1,000 satoshis that names `txids`' first outputs. `now`: each
/// with its script given, to be signed and posted at once; else each with
/// its length alone, to be signed later.
fn naming(txids: &[&str], brings: Brings, now: bool) -> CreateActionArgs {
    let mut args = pay(1_000);
    let mut inputs: Vec<_> = txids.iter().map(|txid| named_input(txid)).collect();
    if now {
        args.options.as_mut().unwrap().accept_delayed_broadcast = Some(false);
        for input in &mut inputs {
            input.unlocking_script = Some(vec![0x51]);
            input.unlocking_script_length = None;
        }
    }
    args.input_beef = brings.beef(txids[txids.len() - 1]);
    args.inputs = Some(inputs);
    args
}

/// Every coin and its flags, the tables' counts and counters, and the posts
/// made: what a refusal leaves as it was.
async fn all_of(wallet: &Wallet<StorageSqlx, MockWalletServices>) -> Vec<String> {
    let mut rows = store_state(wallet.storage()).await;
    let posts = wallet.services().call_count("post_beef");
    rows.push(format!("posts {posts}"));
    rows
}

/// The library handed what the door hands it, the gate's word on the named
/// inputs not asked: its answer, and whether its call committed any write
/// (`PRAGMA data_version`: another connection's commits, as one reads them).
async fn library(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    args: CreateActionArgs,
) -> (Result<CreateActionResult, GateError>, bool) {
    let coins = UserCoins::from_wallet(wallet).await.unwrap();
    let offer = assess_inner(coins, wallet.services(), &opts(1, true), None, true)
        .await
        .unwrap();
    assert_eq!(offer.offered_satoshis(), 50_000, "the change coin, offered");
    let mut conn = wallet.storage().pool().acquire().await.unwrap();
    let version = || sqlx::query_scalar::<_, i64>("PRAGMA data_version");
    let before = version().fetch_one(&mut *conn).await.unwrap();
    let answer = run_offered(wallet, args, "gate.local", &offer).await;
    let after = version().fetch_one(&mut *conn).await.unwrap();
    (answer, before != after)
}

/// The refusal's message: the class the caller's 400 is served from, and the
/// message, which is all such a refusal carries.
fn words(answer: Result<CreateActionResult, GateError>) -> String {
    match answer {
        Err(GateError::Wallet(bsv_sdk::Error::WalletRefusal {
            class: bsv_sdk::WalletRefusalClass::InvalidParameter,
            message,
        })) => message,
        other => panic!("not the caller's error: {other:?}"),
    }
}

/// THE OPENING RUN: with the gate's word on a named input not asked, the
/// library refuses an outpoint no row of the store knows and another user's
/// coin in the same words, alone and beside a good named coin, and writes
/// and posts nothing.
#[tokio::test]
async fn the_library_refuses_a_named_input_the_wallet_does_not_hold() {
    let absent = fixture_txid(0xcd);
    for brings in BRINGS {
        for now in [false, true] {
            let w = world().await;
            let (wallet, foreign) = (&w.two.wallet, w.two.txid.as_str());
            for beside in [None, Some(w.kept.as_str())] {
                let mut said = Vec::new();
                for named in [absent.as_str(), foreign] {
                    let names: Vec<&str> = beside.into_iter().chain([named]).collect();
                    let before = all_of(wallet).await;
                    let (answer, wrote) = library(wallet, naming(&names, brings, now)).await;
                    println!(
                        "{brings:?}, now {now}, beside {}, foreign {}: {answer:?}, wrote {wrote}",
                        beside.is_some(),
                        named == foreign
                    );
                    said.push(words(answer).replace(named, "<txid>"));
                    assert!(!wrote, "{brings:?}: a write");
                    assert_eq!(all_of(wallet).await, before, "{brings:?}: nothing written");
                }
                assert_eq!(
                    said[0], said[1],
                    "{brings:?}: another user's coin told apart"
                );
            }
        }
    }
}

/// The opening run's control, on a store of this wallet alone: its own coin
/// in a named basket is not refused as unknown; an outpoint it does not hold
/// is, in the words it is refused in where another user's rows stand.
#[tokio::test]
async fn the_library_takes_this_wallets_own_named_coin() {
    let (alone, kept) = alone().await;
    let absent = fixture_txid(0xcd);
    let before = all_of(&alone.wallet).await;
    for names in [vec![absent.as_str()], vec![&kept, &absent]] {
        let (answer, wrote) = library(&alone.wallet, naming(&names, Brings::NoBeef, false)).await;
        println!("alone, {} named: {answer:?}, wrote {wrote}", names.len());
        assert!(words(answer).contains("not found in storage"));
        assert!(!wrote);
        assert_eq!(all_of(&alone.wallet).await, before, "nothing written");
    }
    let (answer, wrote) = library(&alone.wallet, naming(&[&kept], Brings::NoBeef, false)).await;
    let made = answer.unwrap();
    println!(
        "alone, its own coin: signable {}",
        made.signable_transaction.is_some()
    );
    assert!(made.signable_transaction.is_some() && made.txid.is_none());
    assert!(wrote, "a write is seen where one is made");
}

/// THE DOOR'S ANSWER: the library's own refusal, the caller's 400, the same
/// for an outpoint no row knows and another user's coin.
#[tokio::test]
async fn the_door_answers_for_a_named_input_the_wallet_does_not_hold() {
    let absent = fixture_txid(0xcd);
    let w = world().await;
    let wallet = &w.two.wallet;
    let before = all_of(wallet).await;
    for (brings, said) in [
        (
            Brings::NoBeef,
            "output <txid>:0 not found in storage. Provide input_beef for external inputs.",
        ),
        (
            Brings::AnotherTransaction,
            "output <txid>:0 not found in storage or input_beef",
        ),
        (
            Brings::ItsIdAlone,
            "transaction <txid> found in BEEF but has no parsed data",
        ),
        (Brings::NotABeef, "Invalid BEEF at byte 0: Truncated"),
    ] {
        for named in [absent.as_str(), &w.two.txid] {
            for names in [vec![named], vec![w.kept.as_str(), named]] {
                let last = names.len() - 1;
                let args = naming(&names, brings, false);
                let gate = opts(1, true);
                let error = create_action(wallet, args, "gate.local", &gate)
                    .await
                    .unwrap_err();
                let error = crate::server::error::AppError::from_gate_error(error);
                let (status, body) = served_response(error.into_response()).await;
                println!("{brings:?}: {status} {body}");
                let message = match brings {
                    Brings::NotABeef => said.to_string(),
                    _ => format!(
                        "Validation error: inputs[{last}]: {}",
                        said.replace("<txid>", named)
                    ),
                };
                let answer = serde_json::json!({"code": "VALIDATION_ERROR", "message": message});
                assert_eq!((status, body), (400, answer), "{brings:?}");
                assert_eq!(all_of(wallet).await, before, "{brings:?}: nothing written");
            }
        }
    }
}

/// A coin of this wallet the gate holds, named beside one it does not hold,
/// answers first: the gate's 403 lists it and says nothing of the other.
#[tokio::test]
async fn a_held_coin_answers_before_one_the_wallet_does_not_hold() {
    let (alone, kept) = alone().await;
    set_status(alone.wallet.storage(), &kept, "nosend").await;
    let args = naming(&[&fixture_txid(0xcd), &kept], Brings::NoBeef, false);
    let answer = create_action(&alone.wallet, args, "gate.local", &opts(1, true)).await;
    let Err(GateError::Refused(refusal)) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(refusal.code(), "INPUT_NOT_OFFERED");
    assert_eq!(refusal.held.len(), 1);
    assert_eq!(refusal.held[0].outpoint, format!("{kept}.0"));
}
