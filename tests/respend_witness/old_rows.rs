//! A replacement an older version signed and never sent (its row
//! `unsigned`, its link unsettled) does not stop the served pass, and the
//! pass does not end it (#746): it, the payment it would have replaced and
//! the coin stay as they were until a person ends it.

use bsv_sdk::wallet::AbortActionArgs;
use bsv_wallet_cli::broadcast_reconcile::run_served_pass;
use bsv_wallet_cli::respend::settle_proven;
use bsv_wallet_cli::tracker_host::{SystemClock, TickOptions};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{AuthId, StorageSqlx, WalletServices, WalletStorageWriter};

use crate::world::{
    capture_markers, coin_state, fixture, plant_replacement, status_source, words, Fixture,
    Replacement, POSTED, UNSENT,
};

/// One pass of the served loop's timer.
async fn pass(storage: &StorageSqlx, services: &dyn WalletServices) {
    let (clock, tick) = (SystemClock, TickOptions::default());
    run_served_pass(storage, services, &clock, &tick, None, None)
        .await
        .expect("the pass runs to its end");
}

/// The mock status sources: every one silent about `f`'s payment.
fn silent(f: &Fixture) -> MockWalletServices {
    status_source(
        &f.phantom,
        "unknown",
        bsv_wallet_toolbox::BroadcastStatus::Unknown,
    )
}

/// The replacement's status and its link's `settled`.
async fn state(f: &Fixture, r: &Replacement) -> (String, i64) {
    sqlx::query_as(
        "SELECT t.status, l.settled FROM respend_links l \
         JOIN transactions t ON t.transaction_id = l.replacement_id WHERE t.txid = ?",
    )
    .bind(&r.txid)
    .fetch_one(f.wallet.storage().pool())
    .await
    .unwrap()
}

/// A coin that waits for a person's re-check: an input a dead action still
/// locks.
async fn lock_by_a_dead_action(f: &Fixture) {
    let s = f.wallet.storage();
    let mut write = s.write_tx().await.unwrap();
    let dead: i64 = sqlx::query_scalar(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, description, txid, created_at, updated_at) \
         SELECT user_id, 'failed', 'dead', 1, 0, 'dead', ?, created_at, updated_at FROM transactions WHERE transaction_id = ? \
         RETURNING transaction_id",
    )
    .bind("dd".repeat(32))
    .bind(f.phantom_row)
    .fetch_one(&mut *write)
    .await
    .unwrap();
    write.commit().await.unwrap();
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
        .bind(dead)
        .bind(f.change)
        .write_on(s)
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unsent_replacement_stands_and_the_pass_runs_to_its_end() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let old = plant_replacement(&f, UNSENT).await;
    lock_by_a_dead_action(&f).await;
    let before = (words(&f).await, coin_state(&f, f.change).await);
    let services = silent(&f);
    let (lines, guard) = capture_markers();
    pass(s, &services).await;
    drop(guard);
    assert_eq!(state(&f, &old).await, ("unsigned".into(), 0));
    let after = (words(&f).await, coin_state(&f, f.change).await);
    assert_eq!(after, before, "the payment and the locked coin stand");
    assert_eq!(coin_state(&f, f.coin).await, (false, Some(f.phantom_row)));
    assert_eq!(services.call_count("post_beef"), 0, "nothing is posted");
    let said = lines.lock().unwrap();
    assert!(!said
        .iter()
        .any(|(marker, _)| marker.starts_with("respend_")));
}

/// Once a person ended it and the payment itself is dead, a replacement holds nothing: the
/// guard does not lock the coin to the dead payment again. While the link is
/// open it does.
#[tokio::test]
async fn an_ended_replacement_reserves_nothing() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let old = plant_replacement(&f, UNSENT).await;
    let free = || async {
        sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
            .bind(f.coin)
            .write_on(s)
            .await
            .unwrap();
        bsv_wallet_cli::spend_guard::run(s).await.unwrap();
        coin_state(&f, f.coin).await
    };
    assert_eq!(free().await, (false, Some(f.phantom_row)), "open");
    pass(s, &silent(&f)).await;
    assert_eq!(free().await, (false, Some(f.phantom_row)), "still open");
    let (user, identity, reference): (i64, String, String) = sqlx::query_as(
        "SELECT t.user_id, u.identity_key, t.reference FROM transactions t \
         JOIN users u ON u.user_id = t.user_id WHERE t.txid = ?",
    )
    .bind(&old.txid)
    .fetch_one(s.pool())
    .await
    .unwrap();
    s.abort_action(
        &AuthId::with_user_id(identity, user),
        AbortActionArgs { reference },
    )
    .await
    .unwrap();
    pass(s, &silent(&f)).await;
    assert_eq!(state(&f, &old).await, ("failed".into(), 1));
    assert_eq!(free().await, (true, None), "ended");
}

/// A posted replacement is not touched by the pass, and one whose bytes
/// do not read ends neither the pass nor the guard.
#[tokio::test]
async fn a_posted_replacement_stays_and_unreadable_bytes_end_nothing() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let old = plant_replacement(&f, POSTED).await;
    pass(s, &silent(&f)).await;
    assert_eq!(state(&f, &old).await, ("sending".into(), 0));
    for table in ["transactions", "proven_tx_reqs"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET raw_tx = x'00' WHERE txid = ?"
        )))
        .bind(&old.txid)
        .write_on(s)
        .await
        .unwrap();
    }
    pass(s, &silent(&f)).await;
    // The coin is given back while the posted replacement still stands (the
    // library's rollback on an unspent hint): the payment's own bytes name
    // the coins the replacement spends, so the guard takes it out again.
    sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
        .bind(f.coin)
        .write_on(s)
        .await
        .unwrap();
    bsv_wallet_cli::spend_guard::run(s).await.unwrap();
    assert_eq!(coin_state(&f, f.coin).await, (false, Some(f.phantom_row)));
}

/// A replacement that was handed over and ended is still read as handed over
/// once the library's purge has run over records older than its age (#877):
/// its link stays open, and the coin stays with the payment it replaces.
#[tokio::test]
async fn after_a_purge_an_ended_replacement_that_was_posted_keeps_its_link() {
    for word in ["invalid", "failed", "doubleSpend"] {
        let f = fixture().await;
        let s = f.wallet.storage();
        let old = plant_replacement(&f, POSTED).await;
        for (sql, word) in [
            (
                "UPDATE transactions SET status = ? WHERE txid = ?",
                "failed",
            ),
            ("UPDATE proven_tx_reqs SET status = ? WHERE txid = ?", word),
        ] {
            let end = sqlx::query(sql).bind(word).bind(old.txid.clone());
            end.write_on(s).await.unwrap();
        }
        let read = || async {
            settle_proven(s).await.unwrap();
            bsv_wallet_cli::spend_guard::run(s).await.unwrap();
            (state(&f, &old).await, coin_state(&f, f.coin).await)
        };
        let before = read().await;
        let held = (false, Some(f.phantom_row));
        assert_eq!(before, (("failed".to_string(), 0), held), "{word}");
        assert!(crate::purge::purged(s).await > 0, "the funding is purged");
        assert_eq!(read().await, before, "{word}");
    }
}
