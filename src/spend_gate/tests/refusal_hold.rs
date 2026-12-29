//! The spend gate beside the hold record of a refused payment's coins
//! (`crate::refusal_hold`): an input of an open hold is held out of every
//! offer whatever its `spendable` column reads, and the funds' refusal names
//! the held sum only while a hold is open. Real SQLite and the toolbox's
//! `MockWalletServices` (a mock header service, a mock broadcaster), so
//! nothing reaches the network.

use super::{
    assess, create_action, headers_with, named_input, opts, pay, wallet_with_signable_funding,
    GateError, UserCoins,
};
use crate::test_support::coins::{mined_coin, storage_for};
use crate::test_support::fixture_txid;
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{StorageSqlx, Wallet};

/// The block of the held coin, and the header service's tip.
const MINED_AT: u32 = 900;

/// A store with one mined coin of 6,000 satoshis, spent by our refused
/// payment, whose hold is open when `held`; then the coin's column is
/// flipped back to spendable with no spender, as a library step that
/// restores an input writes it. (storage, the coin's txid, the payment.)
async fn a_flipped_input(identity: &str, held: bool) -> (StorageSqlx, String, String) {
    let (storage, user, basket) = storage_for(identity).await;
    let (coin, id) = mined_coin(&storage, (user, basket), 0xe1, 6_000, MINED_AT).await;
    let refused = fixture_txid(0xe2);
    let row = crate::test_support::holds::refused_payment(&storage, user, &refused, "ref-e2").await;
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
        .bind(row)
        .bind(id)
        .write_on(&storage)
        .await
        .unwrap();
    if held {
        crate::test_support::holds::hold_open(&storage, &refused).await;
    }
    sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
        .bind(id)
        .write_on(&storage)
        .await
        .unwrap();
    (storage, coin, refused)
}

/// A `createAction` of `sats` refused by the gate (spend depth 1): the
/// refusal; a panic when it is built or refused otherwise.
async fn refused_at_the_gate(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    sats: u64,
) -> super::Refusal {
    let mut gate = opts(1, true);
    gate.spend_depth = 1;
    match create_action(wallet, pay(sats), "gate.local", &gate).await {
        Err(GateError::Refused(refusal)) => refusal,
        Ok(_) => panic!("built over a held input"),
        Err(other) => panic!("not the gate's refusal: {other}"),
    }
}

/// A wallet whose one coin, mined, a payment of ours spends: refused, failed,
/// and its hold ended by the operator while the coin was still locked.
/// (wallet, the coin's outpoint txid, the payment.)
async fn a_released_failed_payment() -> (Wallet<StorageSqlx, MockWalletServices>, String, String) {
    let wallet = wallet_with_signable_funding().await;
    let storage = wallet.storage();
    let (user, id, coin): (i64, i64, String) =
        sqlx::query_as("SELECT user_id, output_id, txid FROM outputs")
            .fetch_one(storage.pool())
            .await
            .unwrap();
    // Its own bytes: a take of a payment the wallet cannot read is not applied.
    let raw = crate::test_support::raw_tx(&[(&coin, 0)], &[(900, vec![0x51])]);
    let refused = crate::test_support::txid_of(&raw);
    let row = crate::test_support::holds::refused_payment(storage, user, &refused, "ref-e2").await;
    for sql in [
        "UPDATE outputs SET spendable = 0, spent_by = ?1 WHERE output_id = ?2 AND ?3 <> ''",
        "UPDATE transactions SET status = 'failed', raw_tx = ?3 WHERE transaction_id = ?1 AND ?2 > 0",
        "UPDATE proven_tx_reqs SET status = 'invalid', raw_tx = ?3 \
         WHERE status = 'unsent' AND ?1 + ?2 > 0",
    ] {
        let write = sqlx::query(sql).bind(row).bind(id).bind(&raw);
        let written = write.write_on(storage).await.unwrap();
        assert_eq!(written.rows_affected(), 1, "{sql}");
    }
    crate::test_support::holds::hold_open(storage, &refused).await;
    let now = chrono::Utc::now().timestamp();
    let by_hand = crate::store::refusal_hold::end_by_operator(storage, &refused, now, true).await;
    assert!(by_hand.unwrap(), "released");
    (wallet, coin, refused)
}

/// The library's re-check of locked inputs: the one coin's column is free.
async fn the_recheck_frees_the_coin(storage: &StorageSqlx) {
    let unspent = MockWalletServices::new();
    let recheck = storage.recheck_locked_inputs(&unspent, 20, true).await;
    assert_eq!(recheck.unwrap().restored, 1);
    let free: (i64, Option<i64>) = sqlx::query_as("SELECT spendable, spent_by FROM outputs")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(free, (1, None), "free in the library's row");
}

/// [`a_released_failed_payment`], a take of it heard, then its coin freed.
async fn a_coin_freed_after_the_take() -> (Wallet<StorageSqlx, MockWalletServices>, String, String)
{
    let (wallet, coin, refused) = a_released_failed_payment().await;
    crate::test_support::holds::take_lands(wallet.storage(), &refused).await;
    the_recheck_frees_the_coin(wallet.storage()).await;
    (wallet, coin, refused)
}

/// The gate's refusal of `args` for `coin` alone, held by `payment`.
async fn refused_for_the_hold(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    args: bsv_sdk::wallet::CreateActionArgs,
    (coin, payment): (&str, &str),
) {
    let answer = create_action(wallet, args, "gate.local", &opts(1, true)).await;
    let Err(GateError::Refused(refusal)) = answer else {
        let answer = answer.map(|made| (made.txid, made.send_with_results));
        panic!("not refused for the coin of a payment a broadcaster took: {answer:?}");
    };
    let held: Vec<_> = refusal
        .held
        .iter()
        .map(|c| (&c.outpoint, &c.reason))
        .collect();
    let (outpoint, reason) = (format!("{coin}.0"), place_4_reason(payment));
    assert_eq!(held, [(&outpoint, &reason)]);
}

/// #732: a failed payment is released, a broadcaster's take of it lands, and
/// the re-check of locked inputs frees its coin. With no close step run, the
/// next spend is refused as a held payment's coin is: here by the pick.
#[tokio::test]
async fn a_pick_before_any_close_step_is_refused_the_coin_of_a_released_payment_taken_since() {
    let (wallet, coin, refused) = a_coin_freed_after_the_take().await;
    refused_for_the_hold(&wallet, pay(1_000), (&coin, &refused)).await;
}

/// #732, by a named input.
#[tokio::test]
async fn a_named_input_before_any_close_step_is_refused_the_coin_of_a_payment_taken_since() {
    let (wallet, coin, refused) = a_coin_freed_after_the_take().await;
    let mut args = pay(1_000);
    args.inputs = Some(vec![named_input(&coin)]);
    refused_for_the_hold(&wallet, args, (&coin, &refused)).await;
}

/// #732, by `sendWith`: a payment prepared with the freed coin before the take
/// lands is not sent once it has.
#[tokio::test]
async fn a_send_before_any_close_step_is_refused_the_coin_of_a_released_payment_taken_since() {
    let (wallet, coin, refused) = a_released_failed_payment().await;
    the_recheck_frees_the_coin(wallet.storage()).await;
    let mut args = pay(1_000);
    args.options.as_mut().unwrap().no_send = Some(true);
    let made = create_action(&wallet, args, "gate.local", &opts(1, true)).await;
    let prepared = made.expect("nobody took the payment yet").txid.unwrap();
    crate::test_support::holds::take_lands(wallet.storage(), &refused).await;
    let mut send = pay(0);
    send.outputs = None;
    send.options.as_mut().unwrap().send_with = Some(vec![prepared]);
    refused_for_the_hold(&wallet, send, (&coin, &refused)).await;
}

/// Place 4's reason for an input of the open hold of `refused`.
fn place_4_reason(refused: &str) -> String {
    format!(
        "held: an input of refused payment {refused} until its proof, a competitor's checked \
         proof or the operator (bsv-wallet release-held)"
    )
}

/// T22: the input of an open hold whose column a library step flipped back
/// to spendable is never offered: it is in `held` with place 4's reason. The
/// control: with no hold on record the same coin is offered.
#[tokio::test]
async fn the_gate_never_offers_an_input_of_an_open_hold_whose_column_flipped() {
    let identity = "02".to_string() + &"ab".repeat(32);
    for held in [false, true] {
        let (storage, coin, refused) = a_flipped_input(&identity, held).await;
        let services = headers_with(&coin, MINED_AT, MINED_AT);
        let user: i64 = sqlx::query_scalar("SELECT user_id FROM users LIMIT 1")
            .fetch_one(storage.pool())
            .await
            .unwrap();
        let gate = opts(1, true);
        let coins = UserCoins::new(&storage, user);
        let a = assess(coins, &services, &gate, None).await.unwrap();
        println!(
            "flipped, held {held}: {:?} offered; {:?}",
            a.offered, a.held
        );
        if !held {
            assert_eq!(a.offered_satoshis(), 6_000, "no hold: offered");
            continue;
        }
        assert!(a.offered.is_empty(), "{:?}", a.offered);
        assert_eq!(a.held.len(), 1, "{:?}", a.held);
        let c = &a.held[0];
        assert_eq!(c.outpoint, format!("{coin}.0"));
        assert_eq!(c.word, "held");
        assert_eq!(c.reason, place_4_reason(&refused));
    }
}

/// T25: the funds' refusal names the held sum only while a hold is open:
/// with the hold, the message gains the holds' clause; with no hold on
/// record, it is the base's.
#[tokio::test]
async fn the_402_names_the_held_sum_only_when_a_hold_is_open() {
    for held in [false, true] {
        let root = PrivateKey::random();
        let (storage, coin, _) = a_flipped_input(&root.public_key().to_hex(), held).await;
        let services = headers_with(&coin, MINED_AT, MINED_AT);
        let wallet = Wallet::new(Some(root), storage, services).await.unwrap();
        let refusal = refused_at_the_gate(&wallet, 9_000).await;
        let message = refusal.to_string();
        println!("held {held}: {} {message}", refusal.code());
        assert_eq!(refusal.code(), "INSUFFICIENT_FUNDS");
        let clause = "; 6000 sats are held by 1 refused payment(s) until their proof or the \
                      operator (bsv-wallet actions --held))";
        assert_eq!(message.contains(clause), held, "{message}");
        assert_eq!(message.contains("refused payment"), held, "{message}");
    }
}

/// A failed root of ours (its request `invalid`) and our held payment
/// below it, spending one of the root's outputs and a mined coin of 6,000
/// from outside the chain: (the storage, the root key, the coin's txid, its
/// output id, the held payment).
async fn a_held_payment_below_a_failed_root() -> (StorageSqlx, PrivateKey, String, i64, String) {
    let root_key = PrivateKey::random();
    let (storage, user, basket) = storage_for(&root_key.public_key().to_hex()).await;
    let (coin, coin_id) = mined_coin(&storage, (user, basket), 0xe5, 6_000, MINED_AT).await;
    let root = fixture_txid(0xe6);
    let root_row =
        crate::test_support::holds::refused_payment(&storage, user, &root, "ref-e6").await;
    let root_out = crate::test_support::coins::coin(
        &storage,
        (user, basket),
        &fixture_txid(0xe8),
        true,
        None,
        500,
        90,
    )
    .await;
    let held_payment = fixture_txid(0xe7);
    let held_row =
        crate::test_support::holds::refused_payment(&storage, user, &held_payment, "ref-e7").await;
    for (sql, a, b) in [
        (
            "UPDATE outputs SET transaction_id = ? WHERE output_id = ?",
            root_row,
            root_out,
        ),
        (
            "UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?",
            held_row,
            root_out,
        ),
        (
            "UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?",
            held_row,
            coin_id,
        ),
    ] {
        sqlx::query(sql)
            .bind(a)
            .bind(b)
            .write_on(&storage)
            .await
            .unwrap();
    }
    for sql in [
        "UPDATE transactions SET status = 'failed' WHERE txid = ?",
        "UPDATE proven_tx_reqs SET status = 'invalid' WHERE txid = ?",
    ] {
        sqlx::query(sql)
            .bind(&root)
            .write_on(&storage)
            .await
            .unwrap();
    }
    crate::test_support::holds::hold_open(&storage, &held_payment).await;
    (storage, root_key, coin, coin_id, held_payment)
}

/// R10: the wallet library's own chain retire, not a hand-written flip. A
/// failed root of ours (its request `invalid`) has a held payment below it,
/// which spends one of the root's outputs and a mined coin from outside the
/// chain. The sweep's retire from the root asks the coin of the services,
/// which answer it unspent, so the library restores it (its column reads
/// spendable, no spender). A spend that needs the coin is then the 402 with
/// the coin in `held` (place 4's reason), nothing built, the hold open.
#[tokio::test]
async fn the_librarys_chain_retire_restores_a_held_input_and_the_gate_still_holds_it() {
    let (storage, root_key, coin, coin_id, held_payment) =
        a_held_payment_below_a_failed_root().await;

    let services = MockWalletServices::builder()
        .is_utxo_response(MockResponse::Success(true))
        .build();
    services.set_header_for_height(crate::tracker_host::tests::header(MINED_AT, &coin, 0));
    services.set_tip_header(crate::tracker_host::tests::header_with_hash(
        MINED_AT, &coin, 0,
    ));
    let sweep = crate::test_support::holds::reconcile_by_hand(&storage, &services).await;
    let restored: u32 = sweep.retired.iter().map(|p| p.restored).sum();
    assert_eq!(
        restored, 1,
        "the library restored the held payment's outside input"
    );
    let (spendable, spent_by): (i64, Option<i64>) =
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
            .bind(coin_id)
            .fetch_one(storage.pool())
            .await
            .unwrap();
    assert_eq!(
        (spendable, spent_by),
        (1, None),
        "its column reads spendable, no spender"
    );
    assert!(crate::refusal_hold::is_held(storage.pool(), &held_payment)
        .await
        .unwrap());

    let wallet = Wallet::new(Some(root_key), storage, services)
        .await
        .unwrap();
    let refusal = refused_at_the_gate(&wallet, 4_000).await;
    assert_eq!(refusal.code(), "INSUFFICIENT_FUNDS");
    let listed = refusal
        .held
        .iter()
        .find(|h| h.outpoint == format!("{coin}.0"));
    assert_eq!(
        listed.map(|h| h.reason.clone()),
        Some(place_4_reason(&held_payment)),
        "{:?}",
        refusal.held
    );
    let built: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM transactions WHERE status = 'unsigned' OR status = 'unprocessed'",
    )
    .fetch_one(wallet.storage().pool())
    .await
    .unwrap();
    assert_eq!(built, 0, "nothing built");
    assert!(
        crate::refusal_hold::is_held(wallet.storage().pool(), &held_payment)
            .await
            .unwrap()
    );
}

/// A payment of ours beaten by a competitor: the wallet library opens its
/// other input again at one block. The gate offers that coin only when the
/// competitor's proof is at `SPEND_DEPTH`: until then our payment can still
/// be the one that is mined, and the coin would be spent twice.
#[tokio::test]
async fn a_beaten_payments_other_input_is_offered_only_at_the_spend_depth() {
    const BEATEN_AT: u32 = 950;
    let identity = "02".to_string() + &"ab".repeat(32);
    let (storage, coin, refused) = a_flipped_input(&identity, false).await;
    crate::store::first_open(&storage).await.unwrap();
    let contested = fixture_txid(0xe4);
    let inputs = [(contested.as_str(), 0), (coin.as_str(), 0)];
    let competitor =
        crate::test_support::holds::beaten(&storage, &refused, &inputs, BEATEN_AT).await;
    let user: i64 = sqlx::query_scalar("SELECT user_id FROM users LIMIT 1")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    for (tip, offered) in [(BEATEN_AT, 0), (BEATEN_AT + 1, 6_000)] {
        let services = headers_with(&competitor, BEATEN_AT, tip);
        services.set_header_for_height(super::header(MINED_AT, &coin, 0));
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::close_ended(&storage, &services, &opts(2, true).tick(), now)
            .await
            .unwrap();
        let coins = UserCoins::new(&storage, user);
        let a = assess(coins, &services, &opts(2, true), None)
            .await
            .unwrap();
        assert_eq!(a.offered_satoshis(), offered, "tip {tip}: {:?}", a.held);
        if offered == 0 {
            assert_eq!(a.held.len(), 1, "{:?}", a.held);
            assert_eq!(a.held[0].outpoint, format!("{coin}.0"));
            assert!(a.held[0].reason.contains("SPEND_DEPTH"), "{:?}", a.held);
        }
    }
}

/// The funds' refusal beside a beaten payment's hold: its clause says how many
/// were beaten, what they wait for and what looks again.
#[tokio::test]
async fn the_402_names_a_beaten_payments_hold() {
    let root = PrivateKey::random();
    let (storage, coin, refused) = a_flipped_input(&root.public_key().to_hex(), false).await;
    crate::store::first_open(&storage).await.unwrap();
    let contested = fixture_txid(0xe4);
    let inputs = [(contested.as_str(), 0), (coin.as_str(), 0)];
    let theirs = crate::test_support::holds::beaten(&storage, &refused, &inputs, 950).await;
    let services = headers_with(&theirs, 950, 950);
    services.set_header_for_height(super::header(MINED_AT, &coin, 0));
    let wallet = Wallet::new(Some(root), storage, services).await.unwrap();
    let message = refused_at_the_gate(&wallet, 9_000).await.to_string();
    let clause = "; 6000 sats are held by 1 payment(s) refused or beaten, 1 of them beaten by \
                  another transaction that is not SPEND_DEPTH blocks deep yet (bsv-wallet \
                  actions --held; bsv-wallet tracker-tick looks again))";
    assert!(message.contains(clause), "{message}");
}
