//! A coin another action of this wallet spends or has reserved, named in
//! `inputs` or by `--from`, and `--from`'s other named coins (#746).

use super::{
    create_action, create_action_from, fail, in_other_basket, mined_coin_with_lock, named_input,
    opts, pay, served_gate_error, storage_for, store_state, CreateActionArgs, GateError,
    StorageSqlx, Wallet,
};
use crate::tracker_host::tests::{header, header_with_hash};
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::{
    Counterparty, CreateActionInput, CreateActionResult, KeyDeriver, Protocol, SecurityLevel,
};
use bsv_sdk::WalletRefusalClass;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::WriteOne;

type Mocked = Wallet<StorageSqlx, MockWalletServices>;

/// `OP_1 OP_EQUAL`, which the one byte `51` unlocks.
const PUZZLE: &str = "5187";
const PREFIX: &str = "dGVzdC1wcmVmaXg=";
const SUFFIX: &str = "dGVzdC1zdWZmaXg=";

/// A coin: its transaction and its output id.
type Coin = (String, i64);

/// A real store: two mined change coins the wallet signs for (50,000 and
/// 40,000 satoshis) and one puzzle coin (5,000) kept in a named basket.
struct World {
    wallet: Mocked,
    change: [Coin; 2],
    puzzle: Coin,
}

async fn world() -> World {
    let root = PrivateKey::random();
    let (storage, user, basket) = storage_for(&root.public_key().to_hex()).await;
    let key = KeyDeriver::new(Some(root.clone()))
        .derive_private_key(
            &Protocol::new(SecurityLevel::Counterparty, "3241645161d8"),
            &format!("{PREFIX} {SUFFIX}"),
            &Counterparty::Self_,
        )
        .unwrap();
    let lock = format!("76a914{}88ac", hex::encode(key.public_key().hash160()));
    let services = MockWalletServices::builder().post_beef_success().build();
    let mut change = Vec::new();
    for (seed, satoshis, height) in [(0xa1, 50_000, 800), (0xa2, 40_000, 801)] {
        let coin =
            mined_coin_with_lock(&storage, (user, basket), seed, satoshis, height, &lock).await;
        sqlx::query(
            "UPDATE outputs SET derivation_prefix = ?, derivation_suffix = ? WHERE output_id = ?",
        )
        .bind(PREFIX)
        .bind(SUFFIX)
        .bind(coin.1)
        .write_on(&storage)
        .await
        .unwrap();
        services.set_header_for_height(header(height, &coin.0, 0));
        change.push(coin);
    }
    let puzzle = mined_coin_with_lock(&storage, (user, basket), 0xa3, 5_000, 802, PUZZLE).await;
    services.set_header_for_height(header(802, &puzzle.0, 0));
    in_other_basket(&storage, &puzzle.0, basket).await;
    sqlx::query("UPDATE outputs SET change = 0, purpose = '', type = 'custom', provided_by = 'you', derivation_prefix = NULL, derivation_suffix = NULL WHERE output_id = ?")
        .bind(puzzle.1)
        .write_on(&storage)
        .await
        .unwrap();
    services.set_tip_header(header_with_hash(900, &"0c".repeat(32), 0));
    World {
        wallet: Wallet::new(Some(root), storage, services).await.unwrap(),
        change: change.try_into().unwrap(),
        puzzle,
    }
}

/// How the coin's first spender was made.
#[derive(Debug, Clone, Copy, PartialEq)]
enum First {
    /// Signed and posted.
    Sent,
    /// Signed with `noSend`, handed to nobody.
    Prepared,
    /// Not signed: a template with no txid.
    Unsigned,
}

/// The puzzle coin named in `inputs`, with its script.
fn puzzle_input(world: &World) -> CreateActionInput {
    CreateActionInput {
        unlocking_script: Some(vec![0x51]),
        unlocking_script_length: Some(1),
        ..named_input(&world.puzzle.0)
    }
}

fn paying(inputs: Option<Vec<CreateActionInput>>) -> CreateActionArgs {
    CreateActionArgs {
        inputs,
        ..pay(1_000)
    }
}

/// The library alone, handed what this wallet's door hands it: `offer` and
/// `must`, the gate not consulted.
async fn library(
    world: &World,
    args: CreateActionArgs,
    offer: &[i64],
    must: &[i64],
) -> bsv_sdk::Result<CreateActionResult> {
    let door = world
        .wallet
        .create_action_offering(args, Some("gate.local"), offer, must);
    door.await
}

/// The first spender, made `how`, of the puzzle coin beside the first change
/// coin: its txid once signed.
async fn first_spend(world: &World, how: First) -> Option<String> {
    let mut args = paying(Some(vec![puzzle_input(world)]));
    let options = args.options.as_mut().unwrap();
    options.accept_delayed_broadcast = Some(false);
    options.no_send = Some(how == First::Prepared);
    options.sign_and_process = Some(how != First::Unsigned);
    let first = world.change[0].1;
    let made = library(world, args, &[first], &[first]).await.unwrap();
    assert_eq!(made.txid.is_none(), how == First::Unsigned);
    let taken: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM outputs WHERE spent_by IS NOT NULL AND spendable = 0 AND output_id IN (?, ?)")
            .bind(first)
            .bind(world.puzzle.1)
            .fetch_one(world.wallet.storage().pool())
            .await
            .unwrap();
    assert_eq!(taken, 2, "the first spender took both coins");
    made.txid.map(|txid| txid.to_string())
}

/// Every coin, spender, count and transaction status: what a refusal leaves
/// as it was.
async fn all_rows(world: &World) -> Vec<String> {
    let storage = world.wallet.storage();
    let mut rows = store_state(storage).await;
    let statuses: Vec<String> = sqlx::query_scalar(
        "SELECT transaction_id || ' ' || status || ' ' || COALESCE(txid, '-') FROM transactions \
         ORDER BY transaction_id",
    )
    .fetch_all(storage.pool())
    .await
    .unwrap();
    rows.extend(statuses);
    rows
}

/// THE OPENING RUN of the two arms' removal (#746), `inputs`: the library
/// refuses a basket coin another action of this wallet took, by the
/// competing transaction where it has a txid and by the coin's flag where it
/// has none, and writes nothing.
#[tokio::test]
async fn the_library_refuses_a_named_input_another_action_took() {
    for how in [First::Sent, First::Prepared, First::Unsigned] {
        let world = world().await;
        let spender = first_spend(&world, how).await;
        let before = all_rows(&world).await;
        let posts = world.wallet.services().call_count("post_beef");
        let args = paying(Some(vec![puzzle_input(&world)]));
        let answer = library(&world, args, &[world.change[1].1], &[]).await;
        println!("inputs, first spender {how:?}: {answer:?}");
        match (answer.expect_err("the library refuses"), spender) {
            (bsv_sdk::Error::WalletReviewActions(review), Some(spender)) => {
                let [result] = review.review_action_results.as_slice() else {
                    panic!("one result: {review:?}");
                };
                let competing = result.competing_txs.as_ref().unwrap();
                assert_eq!(competing.len(), 1);
                assert_eq!(competing[0].to_string(), spender);
            }
            (bsv_sdk::Error::WalletRefusal { class, message }, None) => {
                assert_eq!(class, WalletRefusalClass::InvalidParameter);
                assert!(message.contains(&world.puzzle.0), "{message}");
            }
            (other, spender) => panic!("{how:?} {spender:?}: {other:?}"),
        }
        assert_eq!(all_rows(&world).await, before, "{how:?}: nothing written");
        assert_eq!(world.wallet.services().call_count("post_beef"), posts);
    }
}

/// THE OPENING RUN, `--from` (the library's `mustSpend`): a coin named twice,
/// one that is not wallet-managed change, one spent, one reserved, one whose
/// transaction failed (its flag either way). Refused by name, nothing written.
#[tokio::test]
async fn the_library_refuses_a_must_spend_coin_it_cannot_spend() {
    let refused = |world: World, must: Vec<i64>, why: &'static str| async move {
        let before = all_rows(&world).await;
        let mut offer = must.clone();
        offer.push(world.change[1].1);
        let answer = library(&world, paying(None), &offer, &must).await;
        println!("mustSpend, {why}: {answer:?}");
        let Err(bsv_sdk::Error::WalletRefusal { class, message }) = answer else {
            panic!("{why}: {answer:?}");
        };
        assert_eq!(class, WalletRefusalClass::InvalidParameter);
        assert!(message.ends_with(why), "{message}");
        assert_eq!(all_rows(&world).await, before, "{why}: nothing written");
    };
    let w = world().await;
    let coin = w.change[0].1;
    refused(w, vec![coin, coin], "is named twice").await;
    let w = world().await;
    let coin = w.puzzle.1;
    refused(w, vec![coin], "is not wallet-managed change").await;
    for how in [First::Sent, First::Prepared, First::Unsigned] {
        let w = world().await;
        first_spend(&w, how).await;
        let coin = w.change[0].1;
        refused(w, vec![coin], "is spent or reserved").await;
    }
    for (flag, why) in [
        (0, "is spent or reserved"),
        (1, "is not spendable: its transaction is failed"),
    ] {
        let w = world().await;
        let (txid, coin) = w.change[0].clone();
        fail(w.wallet.storage(), &txid).await;
        sqlx::query("UPDATE outputs SET spendable = ? WHERE output_id = ?")
            .bind(flag)
            .bind(coin)
            .write_on(w.wallet.storage())
            .await
            .unwrap();
        refused(w, vec![coin], why).await;
    }
}

/// THE DOOR'S ANSWER for a taken coin named in `inputs`: the library's review
/// of a sent spender, its refusal of a reservation, and this wallet's own
/// hold where the spender is a payment prepared with `noSend`.
#[tokio::test]
async fn the_door_serves_the_librarys_refusal_of_a_taken_input() {
    for how in [First::Sent, First::Prepared, First::Unsigned] {
        let world = world().await;
        let spender = first_spend(&world, how).await;
        let before = all_rows(&world).await;
        let args = paying(Some(vec![puzzle_input(&world)]));
        let answer = create_action(&world.wallet, args, "gate.local", &opts(1, true)).await;
        let (status, mut body) = served_gate_error(answer.unwrap_err()).await;
        assert_eq!(all_rows(&world).await, before, "{how:?}: nothing written");
        let txid = spender.unwrap_or_default();
        match how {
            First::Sent => {
                assert_eq!((status, body["code"].as_i64()), (400, Some(5)));
                let result = body["reviewActionResults"][0].as_object_mut().unwrap();
                assert!(result.remove("competingBeef").unwrap().is_object());
                assert_eq!(result["status"], "doubleSpend");
                assert_eq!(result["competingTxs"], serde_json::json!([txid]));
            }
            First::Prepared => {
                assert_eq!((status, &body["code"]), (403, &"INPUT_NOT_OFFERED".into()));
                let why = format!("spent by {txid} (unproven)");
                assert_eq!(body["held"][0]["reason"], why);
                assert!(body.get("reviewActionResults").is_none());
            }
            First::Unsigned => {
                assert_eq!((status, &body["code"]), (400, &"VALIDATION_ERROR".into()));
                let message = body["message"].as_str().unwrap();
                assert!(message.ends_with("(spendable=false)."), "{message}");
            }
        }
        println!("the door, first spender {how:?}: HTTP {status} {body}");
    }
}

/// THE DOOR'S ANSWER for `--from`: the library's own for each coin it cannot
/// spend, but where another hold of this wallet's gate speaks first (a coin a
/// `noSend` payment spends, a coin of a failed transaction).
#[tokio::test]
async fn the_from_door_carries_the_librarys_refusal() {
    #[derive(Debug, Clone, Copy)]
    enum Named {
        Twice,
        Unmanaged,
        Taken(First),
        Failed,
    }
    for (named, by_library, why) in [
        (Named::Twice, true, "is named twice"),
        (Named::Unmanaged, true, "is not wallet-managed change"),
        (Named::Taken(First::Sent), true, "is spent or reserved"),
        (Named::Taken(First::Unsigned), true, "is spent or reserved"),
        (Named::Taken(First::Prepared), false, "spent by "),
        (Named::Failed, false, "its transaction is failed"),
    ] {
        let world = world().await;
        let mut from = vec![(world.change[0].0.clone(), 0)];
        match named {
            Named::Twice => from.push(from[0].clone()),
            Named::Unmanaged => from = vec![(world.puzzle.0.clone(), 0)],
            Named::Taken(how) => drop(first_spend(&world, how).await),
            Named::Failed => fail(world.wallet.storage(), &from[0].0).await,
        }
        let before = all_rows(&world).await;
        let gate = opts(1, true);
        let answer =
            create_action_from(&world.wallet, paying(None), "gate.local", &gate, &from).await;
        let error = answer.unwrap_err();
        println!("--from, {named:?}: {error}");
        assert_eq!(matches!(error, GateError::Wallet(_)), by_library);
        assert!(error.to_string().contains(why), "{error}");
        assert_eq!(all_rows(&world).await, before, "{named:?}: nothing written");
    }
}
