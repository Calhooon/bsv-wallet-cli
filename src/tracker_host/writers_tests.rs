//! What one task may not lose of a row another task proved meanwhile, where
//! the headers it read do not reach the path that task stored (#847): the
//! chain event it delivers, the path itself, and the word beside it. Real
//! SQLite and the toolbox's mock services; nothing reaches the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::BROADCAST_STATUS_MINED;

use super::tests::{
    event_header, header, header_with_hash, insert_tx, mined_at_900, opts, path_of, proof_answer,
    proven_coin, wallet_storage, FixedClock,
};
use super::*;
use crate::test_support::first_headers::{During, FirstHeaders};
use crate::test_support::{fixture_txid, p2pkh, raw_tx, txid_of};

/// The payment's first block, and the one it is proved in again.
const OLD: Height = 900;
const NEW: Height = 901;

/// Headers under which the payment left the block at [`OLD`] for the one at
/// [`NEW`].
fn moved_headers(services: &MockWalletServices, payment: &str) {
    services.set_header_for_height(header(OLD, &"0d".repeat(32), 0));
    services.set_header_for_height(header(NEW, payment, 0));
    services.set_tip_header(header_with_hash(905, &"0c".repeat(32), 0));
}

/// Another process's passes, `passes` of them: the last one proves the
/// payment at [`NEW`].
async fn proves_again(storage: StorageSqlx, payment: TxId, now: Timestamp, passes: u64) {
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(Some(path_of(&payment, NEW))))
        .build();
    moved_headers(&services, &payment);
    let mut mined = Vec::new();
    for pass in 1..=passes {
        let clock = FixedClock(now + pass);
        let report = tick(&storage, &services, &clock, &opts()).await.unwrap();
        mined = report.mined;
    }
    assert_eq!(mined, [payment]);
}

/// A chain event's delivery loads a row mined at 900 and reads that header
/// alone; a pass of another process proves the payment again at 901 before
/// the delivery stores. The event stays on the row, since the cursor moves
/// past it: a fork's mark holds the coin until a tip rechecks it.
#[tokio::test]
async fn a_delivered_event_is_kept_beside_a_path_a_pass_stored_meanwhile() {
    for kind in ["fork", "reorg"] {
        let payment = fixture_txid(0xe8);
        let (storage, services, clock) = mined_at_900(&payment).await;
        let gone = load_row(&storage, &payment).await.unwrap().unwrap();
        let (other, tip) = (fixture_txid(0xd2), fixture_txid(0xee));
        let ours = event_header(OLD, &gone.header_hash.unwrap(), &payment);
        let event = match kind {
            "fork" => serde_json::json!({
                "v": 1, "kind": kind, "height": OLD, "depth": 1,
                "competingTips": [ours, event_header(OLD, &other, &tip)],
            }),
            _ => serde_json::json!({
                "v": 1, "kind": kind, "forkHeight": OLD, "depth": 1,
                "deactivatedHeaders": [ours], "newTip": event_header(NEW, &other, &tip),
            }),
        };
        let event = decode_envelope(event.to_string().as_bytes()).unwrap();
        let pass = proves_again(storage.clone(), payment.clone(), clock.now(), 1);
        let services = FirstHeaders::meanwhile(services, During::Header(OLD), pass);
        deliver_chain_event(&storage, &services, &clock, &opts(), 1, event)
            .await
            .unwrap();
        assert!(services.other_ran());

        assert_eq!(feed_cursor(&storage).await.unwrap(), 1);
        let row = load_row(&storage, &payment).await.unwrap().unwrap();
        assert_eq!(row.bump, Some(path_of(&payment, NEW)), "{kind}");
        let kept: Vec<_> = row.chain_events().iter().map(event_kind).collect();
        assert_eq!(kept, [kind]);
        if kind != "fork" {
            continue;
        }
        let services = MockWalletServices::new();
        moved_headers(&services, &payment);
        let guard = spend_guard(&storage, &services, &clock, &opts(), &payment).await;
        assert_eq!(guard.unwrap(), Ok(false), "the fork holds the coin");
        let tip = serde_json::json!({
            "v": 1, "kind": "tip", "height": 906, "hash": other,
            "time": 1_700_000_000u32, "header": event_header(906, &other, &tip),
        });
        let tip = decode_envelope(tip.to_string().as_bytes()).unwrap();
        deliver_chain_event(&storage, &services, &clock, &opts(), 2, tip)
            .await
            .unwrap();
        let guard = spend_guard(&storage, &services, &clock, &opts(), &payment).await;
        assert_eq!(guard.unwrap(), Ok(true), "until a tip rechecks it");
    }
}

/// What the row of `payment` says: its path, word, height and pace.
async fn proved_row(storage: &StorageSqlx, payment: &str) -> (TrackedRow, Option<Height>) {
    let row = load_row(storage, payment).await.unwrap().unwrap();
    let height = stored_word(storage, payment).await.unwrap().unwrap().1;
    (row, height)
}

/// The row stands as the pass that proved the payment at 901 stored it.
async fn assert_proved_again(storage: &StorageSqlx, payment: &str) {
    let (row, height) = proved_row(storage, payment).await;
    assert_eq!(row.bump, Some(path_of(payment, NEW)));
    assert_eq!(row.stored_word.as_deref(), Some("mined"));
    let hash = header_of(&header(NEW, payment, 0).to_binary())
        .unwrap()
        .hash;
    assert_eq!((height, row.header_hash), (Some(NEW), Some(hash)));
    assert_eq!((row.asks, row.next_ask_at), (0, None), "nothing is owed");
}

/// Two passes load a row whose block was replaced and drop its path. One is
/// told of no other path; the other proves the payment at 901 and stores it
/// first. The first one's store leaves that proof as it is.
#[tokio::test]
async fn a_pass_that_dropped_the_old_path_keeps_the_one_another_pass_checked() {
    let payment = fixture_txid(0xe9);
    let (storage, _, clock) = mined_at_900(&payment).await;
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(None))
        .build();
    moved_headers(&services, &payment);
    let pass = proves_again(storage.clone(), payment.clone(), clock.now(), 1);
    let services = FirstHeaders::meanwhile(services, During::Path, pass);
    let report = tick(&storage, &services, &clock, &opts()).await.unwrap();
    assert!(services.other_ran());
    assert_eq!(
        report.moved,
        std::slice::from_ref(&payment),
        "it dropped the old path"
    );
    assert_proved_again(&storage, &payment).await;
}

/// A pass adopts a creator by the toolbox's stored path, which fails its
/// root check, and keeps it on the row. Another process's passes adopted it
/// the same way meanwhile and proved it at 901: that proof stands.
#[tokio::test]
async fn an_adoption_whose_path_failed_keeps_the_one_another_pass_checked() {
    let payment = fixture_txid(0xea);
    let (storage, user) = wallet_storage().await;
    proven_coin(&storage, user, &payment, OLD, 1_000).await;
    let services = MockWalletServices::new();
    moved_headers(&services, &payment);
    let clock = FixedClock(1_800_000_000);
    let pass = proves_again(storage.clone(), payment.clone(), clock.now(), 2);
    let services = FirstHeaders::meanwhile(services, During::Header(OLD), pass);
    let report = tick(&storage, &services, &clock, &opts()).await.unwrap();
    assert!(services.other_ran());
    assert_eq!(report.adopted_proof_failed, std::slice::from_ref(&payment));
    assert_proved_again(&storage, &payment).await;
}

/// The write that keeps a competitor's proof loads an unproven payment and
/// reads the competitor's block; a pass of another process proves the
/// payment itself at 901 meanwhile. Nothing is kept over that proof, and the
/// answer says so: the row stays `mined` at its height, and the judge's next
/// look, which reads that block too, keeps the competitor beside it.
#[tokio::test]
async fn a_competitor_kept_while_the_payment_was_proved_leaves_the_proof_its_word() {
    let coin = fixture_txid(0x31);
    let ours = raw_tx(&[(&coin, 0)], &[(900, p2pkh([0x41; 20]))]);
    let theirs = raw_tx(&[(&coin, 0)], &[(700, p2pkh([0x42; 20]))]);
    let (payment, competitor) = (txid_of(&ours), txid_of(&theirs));
    let (storage, user) = wallet_storage().await;
    insert_tx(&storage, user, &payment, "unproven").await;
    sqlx::query("UPDATE transactions SET raw_tx = ? WHERE txid = ?")
        .bind(&ours)
        .bind(&payment)
        .write_on(&storage)
        .await
        .unwrap();
    let now = 1_800_000_000;
    storage
        .record_broadcast_status(&payment, "arcade", BROADCAST_STATUS_MINED)
        .await
        .unwrap();
    // The payment's row, unproven, and the judge's read of it.
    ensure_tables(&storage).await.unwrap();
    door_word(&storage, &payment).await;

    let services = MockWalletServices::new();
    moved_headers(&services, &payment);
    let block = header(OLD, &competitor, 0);
    let header_hash = header_of(&block.to_binary()).unwrap().hash;
    services.set_header_for_height(block);
    let none = beaten::Beaten::default();
    let kept = beaten::Beaten {
        proof: Some(beaten::CompetitorProof {
            txid: competitor.clone(),
            raw: hex::encode(&theirs),
            path: path_of(&competitor, OLD),
            height: OLD,
            header_hash,
        }),
        ..Default::default()
    };
    let pass = proves_again(storage.clone(), payment.clone(), now, 1);
    let services = FirstHeaders::meanwhile(services, During::Header(OLD), pass);
    let (opts, rows) = (opts(), (&none, &kept));
    let mut headers = HeaderSnapshot::take(&services, []).await;
    let first = beaten::keep(
        &storage,
        &services,
        &mut headers,
        &opts,
        &payment,
        rows,
        now + 2,
    )
    .await;
    assert!(services.other_ran());
    assert_proved_again(&storage, &payment).await;
    assert!(!first.unwrap(), "it kept nothing, and says so");
    assert_eq!(beaten::read(&storage, &payment).await.unwrap(), none);

    let next = beaten::keep(
        &storage,
        &services,
        &mut headers,
        &opts,
        &payment,
        rows,
        now + 3,
    )
    .await;
    assert!(next.unwrap());
    assert_eq!(beaten::read(&storage, &payment).await.unwrap(), kept);
    let (row, height) = proved_row(&storage, &payment).await;
    let word = row.stored_word.as_deref();
    assert_eq!((word, height), (Some("mined"), Some(NEW)));
    assert_eq!(row.bump, Some(path_of(&payment, NEW)));
}
