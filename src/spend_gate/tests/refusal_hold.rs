//! The spend gate beside the hold record of a refused payment's coins
//! (`crate::refusal_hold`): an input of an open hold is held out of every
//! offer whatever its `spendable` column reads, and the funds' refusal names
//! the held sum only while a hold is open. Real SQLite and the toolbox's
//! `MockWalletServices` (a mock header service, a mock broadcaster), so
//! nothing reaches the network.

use super::{assess, create_action, headers_with, opts, pay, GateError, UserCoins};
use crate::test_support::coins::{mined_coin, storage_for};
use crate::test_support::fixture_txid;
use bsv_sdk::primitives::PrivateKey;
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
        .execute(storage.writer())
        .await
        .unwrap();
    if held {
        crate::test_support::holds::hold_open(&storage, &refused).await;
    }
    sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
        .bind(id)
        .execute(storage.writer())
        .await
        .unwrap();
    (storage, coin, refused)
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
        let mut gate = opts(1, true);
        gate.spend_depth = 1;
        let refusal = match create_action(&wallet, pay(9_000), "gate.local", &gate).await {
            Err(GateError::Refused(refusal)) => refusal,
            Ok(_) => panic!("held {held}: built"),
            Err(other) => panic!("held {held}: not the gate's refusal: {other}"),
        };
        let message = refusal.to_string();
        println!("held {held}: {} {message}", refusal.code());
        assert_eq!(refusal.code(), "INSUFFICIENT_FUNDS");
        let clause = "; 6000 sats are held by 1 refused payment(s) until their proof or the \
                      operator (bsv-wallet actions --held))";
        assert_eq!(message.contains(clause), held, "{message}");
        assert_eq!(message.contains("refused payment"), held, "{message}");
    }
}
