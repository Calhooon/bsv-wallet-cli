//! `--from`'s named coins at the library's must-spend list (#746): what the
//! library refuses by itself, and what the `--from` door answers.

use super::{
    create_action_from, fail, in_other_basket, mined_coin_with_lock, opts, pay, set_status,
    storage_for, store_state, CreateActionArgs, GateError, StorageSqlx, Wallet,
};
use crate::tracker_host::tests::{header, header_with_hash};
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::{Counterparty, CreateActionResult, KeyDeriver, Protocol, SecurityLevel};
use bsv_sdk::WalletRefusalClass;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::storage::ReceivedWord;
use bsv_wallet_toolbox::WriteOne;

const PREFIX: &str = "dGVzdC1wcmVmaXg=";
const SUFFIX: &str = "dGVzdC1zdWZmaXg=";

/// A real store of two mined change coins the wallet signs for, 50,000 and
/// 40,000 satoshis: each its transaction and its output id.
pub(super) struct World {
    pub(super) wallet: Wallet<StorageSqlx, MockWalletServices>,
    pub(super) named: (String, i64),
    pub(super) other: i64,
    pub(super) basket: i64,
}

pub(super) async fn world() -> World {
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
    let mut coins = Vec::new();
    for (seed, satoshis, height) in [(0xa1, 50_000, 800), (0xa2, 40_000, 801)] {
        let coin =
            mined_coin_with_lock(&storage, (user, basket), seed, satoshis, height, &lock).await;
        services.set_header_for_height(header(height, &coin.0, 0));
        coins.push(coin);
    }
    sqlx::query("UPDATE outputs SET derivation_prefix = ?, derivation_suffix = ?")
        .bind(PREFIX)
        .bind(SUFFIX)
        .write_on(&storage)
        .await
        .unwrap();
    services.set_tip_header(header_with_hash(900, &"0c".repeat(32), 0));
    World {
        wallet: Wallet::new(Some(root), storage, services).await.unwrap(),
        named: coins[0].clone(),
        other: coins[1].1,
        basket,
    }
}

/// What is wrong with the coin a caller names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Case {
    Twice,
    /// Kept in a named basket, as a caller's own output is.
    Basket,
    /// Change of this wallet, moved to a named basket.
    ChangeInBasket,
    /// A payment signed and posted spends it.
    Sent,
    /// A payment signed with `noSend` spends it.
    Prepared,
    /// An action not signed yet has reserved it.
    Unsigned,
    /// Its transaction failed, the coin closed with it.
    Failed,
    /// Its transaction has this status, the coin's flag still up.
    Status(&'static str),
}

const CASES: [Case; 11] = [
    Case::Twice,
    Case::Basket,
    Case::ChangeInBasket,
    Case::Sent,
    Case::Prepared,
    Case::Unsigned,
    Case::Failed,
    Case::Status("failed"),
    Case::Status("nosend"),
    Case::Status("sending"),
    Case::Status("unprocessed"),
];

/// The library alone, handed what `--from` hands it: the named coins ahead of
/// the rest of the offer, and their ids to be spent. The gate is not asked.
async fn library(
    world: &World,
    args: CreateActionArgs,
    must: &[i64],
) -> bsv_sdk::Result<CreateActionResult> {
    let mut offer = must.to_vec();
    offer.push(world.other);
    let made = world
        .wallet
        .create_action_offering(args, Some("from.local"), &offer, must);
    made.await
}

/// The store with the named coin as `case` has it.
async fn world_of(case: Case) -> World {
    let world = world().await;
    let storage = world.wallet.storage();
    let (txid, id) = world.named.clone();
    match case {
        Case::Twice => {}
        Case::Basket | Case::ChangeInBasket => {
            in_other_basket(storage, &txid, world.basket).await;
            if case == Case::Basket {
                sqlx::query(
                    "UPDATE outputs SET change = 0, provided_by = 'you' WHERE output_id = ?",
                )
                .bind(id)
                .write_on(storage)
                .await
                .unwrap();
            }
        }
        Case::Sent | Case::Prepared | Case::Unsigned => {
            let mut args = pay(1_000);
            let options = args.options.as_mut().unwrap();
            options.accept_delayed_broadcast = Some(false);
            options.no_send = Some(case == Case::Prepared);
            options.sign_and_process = Some(case != Case::Unsigned);
            let made = library(&world, args, &[id]).await.unwrap();
            assert_eq!(made.txid.is_none(), case == Case::Unsigned);
            let posts = world.wallet.services().call_count("post_beef");
            assert_eq!(posts, usize::from(case == Case::Sent));
        }
        Case::Failed => fail(storage, &txid).await,
        Case::Status(status) => set_status(storage, &txid, status).await,
    }
    world
}

/// The coins a caller names in `case`.
fn named(world: &World, case: Case) -> Vec<(String, i64)> {
    vec![world.named.clone(); if case == Case::Twice { 2 } else { 1 }]
}

/// Every coin, its spender and flags, each table's count, every
/// transaction's status, and the posts made: what a refusal leaves as it was.
pub(super) async fn all_of(world: &World) -> Vec<String> {
    let storage = world.wallet.storage();
    let mut rows = store_state(storage).await;
    let statuses: Vec<String> = sqlx::query_scalar(
        "SELECT transaction_id || ' ' || status || ' ' || COALESCE(txid, '-') FROM transactions \
         UNION ALL SELECT 'request ' || proven_tx_req_id || ' ' || status FROM proven_tx_reqs",
    )
    .fetch_all(storage.pool())
    .await
    .unwrap();
    rows.extend(statuses);
    let posts = world.wallet.services().call_count("post_beef");
    rows.push(format!("posts {posts}"));
    rows
}

/// THE OPENING RUN: with none of `--from`'s own checks asked, the library
/// refuses each coin it cannot spend by name, and writes and posts nothing.
#[tokio::test]
async fn the_library_refuses_a_must_spend_coin_it_cannot_spend() {
    for case in CASES {
        let world = world_of(case).await;
        let must: Vec<i64> = named(&world, case).iter().map(|coin| coin.1).collect();
        let before = all_of(&world).await;
        let answer = library(&world, pay(1_000), &must).await;
        println!("mustSpend, {case:?}: {answer:?}");
        let Err(bsv_sdk::Error::WalletRefusal { class, message }) = answer else {
            panic!("{case:?}: {answer:?}");
        };
        // A received payment in flight is held, not misnamed.
        let held = case == Case::Status("sending");
        let want = if held {
            WalletRefusalClass::InvalidOperation
        } else {
            WalletRefusalClass::InvalidParameter
        };
        assert_eq!(class, want, "{case:?}");
        let (txid, id) = &world.named;
        let said = match case {
            Case::Twice => format!("mustSpend[1]: output {id} is named twice"),
            Case::Basket | Case::ChangeInBasket => {
                format!("mustSpend[0]: output {txid}.0 is not wallet-managed change")
            }
            Case::Sent | Case::Prepared | Case::Unsigned | Case::Failed => {
                format!("mustSpend[0]: output {txid}.0 is spent or reserved")
            }
            Case::Status("sending") => {
                ReceivedWord::NoBroadcaster.said().to_string()
                    + ". Its coin can be spent once a node holds it"
            }
            Case::Status(status) => {
                format!(
                    "mustSpend[0]: output {txid}.0 is not spendable: its transaction is {status}"
                )
            }
        };
        assert!(message.ends_with(&said), "{case:?}: {message}");
        assert_eq!(all_of(&world).await, before, "{case:?}: nothing written");
    }
}

/// THE DOOR'S ANSWER for `--from`: the library's own refusal, but where
/// another hold of this wallet's gate is read first (a coin an action of ours
/// spends, or one of a `noSend` transaction). Nothing is
/// written either way.
#[tokio::test]
async fn the_from_door_answers_for_a_coin_it_cannot_spend() {
    for case in CASES {
        let world = world_of(case).await;
        let from: Vec<_> = named(&world, case).into_iter().map(|c| (c.0, 0)).collect();
        let before = all_of(&world).await;
        let gate = opts(1, true);
        let answer =
            create_action_from(&world.wallet, pay(1_000), "from.local", &gate, &from).await;
        let error = answer.unwrap_err();
        println!("--from, {case:?}: {error}");
        let (by_library, why) = match case {
            Case::Twice => (true, "is named twice"),
            Case::Basket | Case::ChangeInBasket => (true, "is not wallet-managed change"),
            Case::Sent | Case::Prepared | Case::Unsigned => (false, "spent by "),
            Case::Failed => (true, "is spent or reserved"),
            Case::Status("nosend") => (false, "its transaction is nosend"),
            Case::Status("sending") => (true, "is valid and held: no broadcaster"),
            Case::Status(_) => (true, "is not spendable: its transaction is "),
        };
        let librarys = matches!(
            error,
            GateError::Wallet(bsv_sdk::Error::WalletRefusal {
                class: WalletRefusalClass::InvalidParameter | WalletRefusalClass::InvalidOperation,
                ..
            })
        );
        let gates = matches!(&error, GateError::Refused(r) if r.code() == "INPUT_NOT_OFFERED");
        assert_eq!((librarys, gates), (by_library, !by_library), "{case:?}");
        assert!(error.to_string().contains(why), "{case:?}: {error}");
        assert_eq!(all_of(&world).await, before, "{case:?}: nothing written");
    }
}
