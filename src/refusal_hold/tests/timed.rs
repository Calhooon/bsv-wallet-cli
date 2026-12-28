//! What a timer leaves alone ([`crate::monitor_host`]'s list): the served
//! pass and the close step alone end no payment and free no coin, though an
//! explorer lists every coin unspent.

use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};

use super::{
    coin, ended, fixture_txid, header, header_with_hash, holds, inputs_of, insert_tx, is_held,
    locked_input, open_holds, payment, set_req, user_of, wallet_storage, Road,
};

/// Services that vouch for every coin and hold no transaction.
fn vouching() -> MockWalletServices {
    MockWalletServices::builder()
        .is_utxo_response(MockResponse::Success(true))
        .build()
}

/// A transaction's word and its request's.
async fn words(storage: &StorageSqlx, txid: &str) -> (String, String) {
    sqlx::query_as(
        "SELECT t.status, r.status FROM transactions t \
         JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = ?",
    )
    .bind(txid)
    .fetch_one(storage.pool())
    .await
    .unwrap()
}

/// A failed payment whose coin is locked, and one built on it still being
/// sent: the pass leaves the coins locked and every word as it was, and asks
/// no explorer. A person's pass over the same store then does both.
#[tokio::test]
async fn a_timed_pass_leaves_a_failed_payments_coin_locked_and_its_child_alive() {
    let (storage, _) = wallet_storage().await;
    let failed = payment(&storage, 0x11, "failed", "invalid", 5_000).await;
    let child = payment(&storage, 0x12, "sending", "unsent", 3_000).await;
    locked_input(&storage, &failed, 0, 900, &child).await;
    let read = || async {
        (
            words(&storage, &failed).await,
            inputs_of(&storage, &failed).await,
            words(&storage, &child).await,
            inputs_of(&storage, &child).await,
        )
    };
    let before = read().await;
    assert_eq!(before.0, ("failed".into(), "invalid".into()));
    assert_eq!((before.1.len(), before.3.len()), (1, 2));

    let services = vouching();
    for _ in 0..2 {
        holds::timed_pass(&storage, &services).await;
        assert_eq!(read().await, before);
    }
    assert_eq!(services.call_count("is_utxo"), 0, "no explorer asked");

    let by_hand = holds::reconcile_by_hand(&storage, &services).await;
    assert_eq!(by_hand.retired.len(), 1, "the person's command retires");
    assert_eq!(words(&storage, &child).await.0, "failed");
    assert!(inputs_of(&storage, &failed).await.is_empty(), "and frees");
}

/// A coin the spend guard holds, its transaction held by a status source
/// since: the pass leaves it held, and the next spend's own run releases it.
#[tokio::test]
async fn a_timed_pass_releases_nothing_the_spend_guard_holds() {
    let (storage, _) = wallet_storage().await;
    let txid = fixture_txid(0x21);
    insert_tx(&storage, user_of(&storage).await, &txid, "unproven").await;
    set_req(&storage, &txid, "unsent").await;
    coin(&storage, &txid, 0, 700, None).await;
    let history = serde_json::json!({
        "notes": [{ "what": crate::server::post_word::IMMEDIATE_HINT, "when": "2026-12-01T00:00:00Z" }]
    });
    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
        .bind(history.to_string())
        .bind(&txid)
        .write_on(&storage)
        .await
        .unwrap();
    let spendable = || async {
        sqlx::query_scalar::<_, i64>("SELECT spendable FROM outputs WHERE txid = ?")
            .bind(&txid)
            .fetch_one(storage.pool())
            .await
            .unwrap()
    };
    let pass = holds::timed_pass(&storage, &vouching()).await;
    assert_eq!(pass.guard.held, [txid.as_str()], "a pass still holds");
    set_req(&storage, &txid, "unmined").await;
    let pass = holds::timed_pass(&storage, &vouching()).await;
    assert!(pass.guard.released.is_empty(), "{:?}", pass.guard);
    assert_eq!(spendable().await, 0);
    let spend = crate::spend_guard::run(&storage).await.unwrap();
    assert_eq!(spend.released, [txid.as_str()]);
    assert_eq!(spendable().await, 1);
}

/// A held payment whose competitor is at the spend depth, on road `beaten`
/// and on another: neither the pass nor the close step alone ends the hold; a
/// person's close step does.
#[tokio::test]
async fn a_timed_close_step_ends_no_hold_on_a_competitor() {
    for road in [Road::Beaten, Road::CleanupAbandoned] {
        let (storage, _) = wallet_storage().await;
        let txid = payment(&storage, 0x31, "sending", "unsent", 1_500).await;
        let now = chrono::Utc::now().timestamp();
        super::open(&storage, &txid, road, super::REASON, now - 600)
            .await
            .unwrap()
            .expect("a hold opened");
        let source = fixture_txid(0x31 + 100);
        let competitor = holds::beaten(&storage, &txid, &[(&source, 0)], 900).await;
        let services = vouching();
        services.set_header_for_height(header(900, &competitor, 0));
        services.set_tip_header(header_with_hash(950, &"0c".repeat(32), 0));
        let locked = inputs_of(&storage, &txid).await;

        let pass = holds::timed_pass(&storage, &services).await;
        assert!(pass.holds.ended.is_empty(), "{road:?}: {:?}", pass.holds);
        let (clock, tick) = (
            crate::tracker_host::SystemClock,
            crate::tracker_host::TickOptions::default(),
        );
        let mut ticks = crate::broadcast_reconcile::LoopTicks::new(&storage, 1).await;
        let alone = crate::broadcast_reconcile::close_step_alone(
            &storage, &services, &clock, &tick, &mut ticks,
        );
        let ran = tokio::time::timeout(std::time::Duration::from_millis(1_500), alone).await;
        assert!(ran.is_err(), "the step alone never returns");
        assert!(is_held(storage.pool(), &txid).await.unwrap(), "{road:?}");
        assert_eq!(open_holds(storage.pool()).await.unwrap().len(), 1);
        assert_eq!(inputs_of(&storage, &txid).await, locked);

        let by_hand = super::close_ended(&storage, &services, &tick, now + 60).await;
        assert_eq!(by_hand.unwrap().ended.len(), 1, "{road:?}");
        let by = ended(&storage, &txid).await.1;
        assert_eq!(by.as_deref(), Some("competitor"), "{road:?}");
    }
}
