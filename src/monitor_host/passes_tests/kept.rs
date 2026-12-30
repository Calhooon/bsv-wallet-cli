//! What the library's purge leaves in a store shaped like one an early
//! version wrote (#746, #877): of every payment a copy of its signed bytes, of
//! every ended one its request and the record of its end. In both orders with
//! the pass that asks after failed payments, at the purge's own age and at 0
//! days. `--nocapture` prints the table.

use super::*;
use bsv_sdk::wallet::AbortActionArgs;
use bsv_wallet_toolbox::{AuthId, WalletStorageWriter};

/// The purge over what is more than `days` old, as the monitor's task calls it.
pub(super) async fn purge(scene: &Scene, days: u32) -> u32 {
    // Over 0 days old is not what was written this moment.
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let library = PurgeConfig::default();
    let params = PurgeParams {
        max_age_days: days,
        purge_completed: library.purge_completed_data,
        purge_failed: library.purge_failed,
    };
    let purged = MonitorStorage::purge_data(&scene.storage, params).await;
    purged.unwrap().count
}

/// Every record of `scene` last written 400 days ago.
pub(super) async fn long_ago(scene: &Scene) {
    let when = Utc::now() - Duration::days(400);
    for sql in [
        "UPDATE transactions SET updated_at = ?",
        "UPDATE proven_tx_reqs SET updated_at = ?",
        "UPDATE proven_txs SET updated_at = ?",
    ] {
        let aged = sqlx::query(sql).bind(when);
        aged.write_on(&scene.storage).await.unwrap();
    }
}

/// Where the store holds bytes that hash to `txid`.
pub(super) async fn copies(scene: &Scene, txid: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    for (place, sql) in [
        ("payment", "SELECT raw_tx FROM transactions WHERE txid = ?"),
        (
            "request",
            "SELECT raw_tx FROM proven_tx_reqs WHERE txid = ?",
        ),
        ("proof", "SELECT raw_tx FROM proven_txs WHERE txid = ?"),
    ] {
        let raw: Option<Option<Vec<u8>>> = sqlx::query_scalar(sql)
            .bind(txid)
            .fetch_optional(scene.storage.pool())
            .await
            .unwrap();
        if raw
            .flatten()
            .is_some_and(|raw| crate::respend::own_transaction(&raw, txid).is_some())
        {
            found.push(place);
        }
    }
    found
}

/// One payment of the run: what it is, whether it ended, and what its end is
/// read from (its request's history, or the library's own record of it).
struct Kind {
    name: &'static str,
    paid: Paid,
    ended: Option<End>,
}

#[derive(Clone, Copy)]
enum End {
    /// An early version ended it: the words on its request.
    Words(&'static str),
    /// This version did: the library's record beside the payment.
    Recorded(&'static str),
}

const NO_BYTES: &str = "UPDATE transactions SET raw_tx = NULL WHERE txid = ?1";
const NO_PROOF_BYTES: &str = "UPDATE proven_txs SET raw_tx = X'00' WHERE txid = ?1";

/// The store: each payment signed, and but for the last two none with bytes
/// on its own row.
async fn old_store(scene: &Scene) -> Vec<Kind> {
    let ours = (true, false);
    let mut kinds = Vec::new();
    for (seed, name, mined, words, blank, ended) in [
        (
            1,
            "failed, request doubleSpend",
            ours,
            ("failed", "doubleSpend"),
            NO_BYTES,
            Some(End::Words("beaten")),
        ),
        (
            2,
            "failed, request invalid",
            ours,
            ("failed", "invalid"),
            NO_BYTES,
            Some(End::Words("refused")),
        ),
        (
            3,
            "failed, request failed",
            ours,
            ("failed", "failed"),
            NO_BYTES,
            Some(End::Words("refused")),
        ),
        (
            4,
            "completed, its proof holds the bytes",
            (true, true),
            ("completed", "completed"),
            NO_BYTES,
            None,
        ),
        (
            5,
            "completed, its proof holds other bytes",
            (true, true),
            ("completed", "completed"),
            NO_BYTES,
            None,
        ),
        (
            6,
            "completed, no proof",
            ours,
            ("completed", "completed"),
            NO_BYTES,
            None,
        ),
        (
            7,
            "completed, no proof, request invalid",
            ours,
            ("completed", "invalid"),
            NO_BYTES,
            None,
        ),
        (8, "nosend", ours, ("nosend", "nosend"), NO_BYTES, None),
        (
            9,
            "completed, no proof, bytes on its own row",
            ours,
            ("completed", "completed"),
            "",
            None,
        ),
        (
            10,
            "nosend, given up in this version",
            ours,
            ("nosend", "nosend"),
            "",
            Some(End::Recorded("abortedByUser")),
        ),
    ] {
        let source = scene.coin(seed).await;
        let paid = scene.pays(&[&source.txid], 4_000, mined, words).await;
        scene.spent(&source, &paid).await;
        if !blank.is_empty() {
            scene.write(blank, &[&paid.txid]).await;
        }
        if seed == 5 {
            scene.write(NO_PROOF_BYTES, &[&paid.txid]).await;
        }
        if seed == 9 {
            let bare = "DELETE FROM proven_tx_reqs WHERE txid = ?1";
            scene.write(bare, &[&paid.txid]).await;
        }
        match ended {
            Some(End::Words(heard)) => {
                let history = serde_json::json!({ "notes": [{ "what": heard }] }).to_string();
                let write = "UPDATE proven_tx_reqs SET history = ?1 WHERE txid = ?2";
                scene.write(write, &[&history, &paid.txid]).await;
            }
            Some(End::Recorded(_)) => give_up(scene, &paid).await,
            None => {}
        }
        kinds.push(Kind { name, paid, ended });
    }
    kinds
}

/// Its user gives `paid` up.
async fn give_up(scene: &Scene, paid: &Paid) {
    let identity: String = sqlx::query_scalar("SELECT identity_key FROM users")
        .fetch_one(scene.storage.pool())
        .await
        .unwrap();
    let reference = format!("ref-{}", &paid.txid[..8]);
    let user = AuthId::with_user_id(identity, scene.at.0);
    let given_up = scene
        .storage
        .abort_action(&user, AbortActionArgs { reference })
        .await;
    assert!(given_up.unwrap().aborted);
}

/// The end of `kind` as the store tells it now, `None` where it no longer
/// does.
async fn end_told(scene: &Scene, kind: &Kind) -> Option<String> {
    let end = kind.ended?;
    let request = scene.request(&kind.paid).await?;
    let (sql, cause) = match end {
        End::Words(heard) => (
            "SELECT history ->> '$.notes[0].what' FROM proven_tx_reqs WHERE txid = ?",
            heard,
        ),
        End::Recorded(cause) => (
            "SELECT end_cause FROM action_records WHERE txid = ? AND ended = 1",
            cause,
        ),
    };
    let told: Option<Option<String>> = sqlx::query_scalar(sql)
        .bind(&kind.paid.txid)
        .fetch_optional(scene.storage.pool())
        .await
        .unwrap();
    (told.flatten().as_deref() == Some(cause)).then(|| format!("{request}, {cause}"))
}

/// Checks `kinds` after `step`, prints a line for each, and names what is lost.
async fn look(scene: &Scene, kinds: &[Kind], step: &str, lost: &mut Vec<String>) {
    for kind in kinds {
        let copies = copies(scene, &kind.paid.txid).await;
        let request = scene.request(&kind.paid).await;
        let told = end_told(scene, kind).await;
        let end = match (&kind.ended, &told) {
            (None, _) => "-",
            (Some(_), Some(told)) => told,
            (Some(_), None) => "LOST",
        };
        let request = request.as_deref().unwrap_or("none");
        println!(
            "| {step} | {} | {} | {request} | {end} |",
            kind.name,
            copies.join(", ")
        );
        if copies.is_empty() || (kind.ended.is_some() && told.is_none()) {
            lost.push(format!("{step}: {}", kind.name));
        }
    }
}

/// Sources that answer and know no transaction.
fn nobody_knows() -> Arc<MockWalletServices> {
    services(None)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Asks,
    Purges,
}

/// Two rounds of each order, the records aged again between them: the
/// monitor's timers may meet in either, and `tick` asks once and then purges.
#[tokio::test]
async fn after_a_purge_every_payment_has_its_bytes_and_every_ended_one_its_end() {
    let mut lost = Vec::new();
    println!("| after | payment | its bytes are on | request | its end |");
    println!("|---|---|---|---|---|");
    for days in [PurgeConfig::default().max_age_days, 0] {
        for order in [[Step::Asks, Step::Purges], [Step::Purges, Step::Asks]] {
            let scene = Scene::new().await;
            let kinds = old_store(&scene).await;
            look(&scene, &kinds, "seeded", &mut lost).await;
            assert!(lost.is_empty(), "the seed: {lost:?}");
            let mut purged = 0;
            for round in 1..=2 {
                long_ago(&scene).await;
                for step in order {
                    match step {
                        Step::Asks => {
                            let asked = nobody_knows();
                            scene.run(&asked, |o| &mut o.tasks.unfail).await;
                        }
                        Step::Purges => purged += purge(&scene, days).await,
                    }
                    let first = order[0];
                    let step = format!("{days} days, {first:?} first, round {round}, {step:?}");
                    look(&scene, &kinds, &step, &mut lost).await;
                }
            }
            // It did purge: what a proof holds is held there alone.
            assert!(purged > 0);
            let proven = &kinds[3].paid;
            assert_eq!(copies(&scene, &proven.txid).await, ["proof"]);
            assert_eq!(scene.request(proven).await, None);
        }
    }
    assert!(lost.is_empty(), "lost:\n{}", lost.join("\n"));
}
