//! A replacement an older version signed and never sent (its row
//! `unsigned`, its link unsettled) does not stop the pass: the sweep runs to
//! its end, the replacement is ended, and the payment it would have
//! replaced and its coin stay as they were. At the trial's tip the first
//! such row ended every later served pass.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use crate::world::{
    capture_markers, coin_state, fixture, plant_replacement, status_source, words, Fixture,
    Replacement, POSTED, UNSENT,
};
use crate::ABSENCE;

const ENDED: &str = "respend_unsent_replacement_ended";
const KEPT: &str = "respend_unsent_replacement_kept";

async fn sweep(storage: &StorageSqlx, services: &dyn WalletServices) {
    bsv_wallet_cli::broadcast_reconcile::run_sweep(
        storage,
        services,
        true,
        (
            ABSENCE,
            &bsv_wallet_cli::tracker_host::TickOptions::default(),
        ),
    )
    .await
    .expect("the sweep runs to its end");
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

/// A coin the sweep's last step is asked about: an input a dead action
/// still locks. Its re-check is the proof the sweep went past the old row.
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
    // Its request stands: one with none, a month old, may still be mined.
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'invalid', 0, '{}', '{}', x'00', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind("dd".repeat(32))
    .execute(&mut *write)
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
async fn an_unsent_replacement_is_ended_and_the_pass_runs_to_its_end() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let old = plant_replacement(&f, UNSENT).await;
    lock_by_a_dead_action(&f).await;
    let before = words(&f).await;
    let services = silent(&f);
    let (lines, guard) = capture_markers();
    let report = bsv_wallet_cli::broadcast_reconcile::run_sweep(
        s,
        &services,
        true,
        (
            ABSENCE,
            &bsv_wallet_cli::tracker_host::TickOptions::default(),
        ),
    )
    .await
    .expect("the sweep runs to its end");
    assert_eq!(report.locked.due, 1, "the sweep's last step ran");
    bsv_wallet_cli::spend_guard::run(s).await.unwrap();
    assert_eq!(state(&f, &old).await, ("failed".into(), 1));
    assert_eq!(words(&f).await, before, "the payment stands as it was");
    assert_eq!(coin_state(&f, f.coin).await, (false, Some(f.phantom_row)));
    assert_eq!(services.call_count("post_beef"), 0, "nothing is posted");
    // Said once: a second pass has nothing to say.
    sweep(s, &services).await;
    drop(guard);
    let said: Vec<_> = lines
        .lock()
        .unwrap()
        .iter()
        .filter(|(marker, _)| marker.starts_with("respend_"))
        .cloned()
        .collect();
    assert_eq!(said, [(ENDED.to_string(), Some(old.txid))]);
}

/// Once the payment itself is dead, an ended replacement holds nothing: the
/// guard does not lock the coin to the dead payment again. While the link is
/// open it does.
#[tokio::test]
async fn an_ended_replacement_reserves_nothing() {
    let f = fixture().await;
    let s = f.wallet.storage();
    plant_replacement(&f, UNSENT).await;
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
    sweep(s, &silent(&f)).await;
    assert_eq!(free().await, (true, None), "ended");
}

/// The library refuses to end a replacement a broadcaster took by this
/// store's records: it is kept, said so, and the pass still ends.
#[tokio::test]
async fn an_unsigned_replacement_a_broadcaster_took_is_kept() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let old = plant_replacement(&f, UNSENT).await;
    s.record_broadcast_status(&old.txid, "mock", "accepted")
        .await
        .unwrap();
    let (lines, guard) = capture_markers();
    sweep(s, &silent(&f)).await;
    drop(guard);
    assert_eq!(state(&f, &old).await, ("unsigned".into(), 0));
    assert!(lines
        .lock()
        .unwrap()
        .contains(&(KEPT.to_string(), Some(old.txid))));
}

/// A posted replacement is not touched by the ending, and one whose bytes
/// do not read ends neither the sweep nor the guard.
#[tokio::test]
async fn a_posted_replacement_stays_and_unreadable_bytes_end_nothing() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let old = plant_replacement(&f, POSTED).await;
    sweep(s, &silent(&f)).await;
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
    sweep(s, &silent(&f)).await;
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
