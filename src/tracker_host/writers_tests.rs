//! What one task may not lose of a row another task proved meanwhile, where
//! the headers it read do not reach the path that task stored (#847): the
//! chain event it delivers, the path itself, and the word beside it. Real
//! SQLite and the toolbox's mock services; nothing reaches the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::BROADCAST_STATUS_MINED;

use super::tests::{
    event_header, header, header_with_hash, insert_tx, mined_at_900, opts, path_of, proof_answer,
    proven_coin, proven_coin_under, wallet_storage, FixedClock,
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

/// The hash of the block `services` answer at [`OLD`].
async fn hash_at_old(services: &MockWalletServices) -> String {
    let bytes = services.get_header_for_height(OLD).await.unwrap();
    header_of(&bytes).unwrap().hash
}

/// What the row stores beside its path.
async fn stands_at(storage: &StorageSqlx, payment: &str) -> (String, Option<Height>, TrackedRow) {
    let (word, height, _) = stored_word(storage, payment).await.unwrap().unwrap();
    let row = load_row(storage, payment).await.unwrap().unwrap();
    (word, height, row)
}

/// Services whose block at [`OLD`] has the merkle root `root`, and that know
/// of no path.
fn at_old(root: &str, tip: &str) -> MockWalletServices {
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(None))
        .build();
    services.set_header_for_height(header(OLD, root, 0));
    services.set_tip_header(header_with_hash(905, &tip.repeat(32), 0));
    services
}

/// A dead payment the toolbox proved in the block that is at [`OLD`] by now,
/// the services that answer that block, and those that answer the one before
/// it at the same height.
async fn dead_and_proved(payment: &str) -> (StorageSqlx, MockWalletServices, MockWalletServices) {
    let (storage, user) = wallet_storage().await;
    proven_coin(&storage, user, payment, OLD, 1_000).await;
    super::dead_proof_tests::dead_row(&storage, payment, "abandoned").await;
    let (new, before) = (at_old(payment, "0c"), at_old(&"0d".repeat(32), "0a"));
    (storage, new, before)
}

/// A pass checks a dead payment's proof against the block about to go; a
/// pass of another process checks it against the new block at the same
/// height and stores `mined`. The first one's store leaves that word its
/// height and its block, so a later fork there still finds the row.
#[tokio::test]
async fn a_dead_rows_failed_check_keeps_the_proof_of_the_new_block_at_the_same_height() {
    let payment = fixture_txid(0xeb);
    let (storage, new, before) = dead_and_proved(&payment).await;
    let hash = hash_at_old(&new).await;
    let clock = FixedClock(1_800_000_000);
    let (store, txid) = (storage.clone(), payment.clone());
    let pass = async move {
        let report = tick(&store, &new, &clock, &opts()).await.unwrap();
        assert_eq!(report.adopted_mined, [txid]);
    };
    let services = FirstHeaders::meanwhile(before, During::Header(OLD), pass);
    let clock = FixedClock(1_800_000_001);
    tick(&storage, &services, &clock, &opts()).await.unwrap();
    assert!(services.other_ran());

    let (word, height, row) = stands_at(&storage, &payment).await;
    assert_eq!((word.as_str(), height), ("mined", Some(OLD)));
    assert_eq!(row.header_hash.as_ref(), Some(&hash));
    assert_eq!(row.bump, Some(path_of(&payment, OLD)));
    let (other, tip) = (fixture_txid(0xd2), fixture_txid(0xee));
    let fork = serde_json::json!({
        "v": 1, "kind": "fork", "height": OLD, "depth": 1,
        "competingTips": [event_header(OLD, &hash, &payment), event_header(OLD, &other, &tip)],
    });
    let fork = decode_envelope(fork.to_string().as_bytes()).unwrap();
    let told = deliver_chain_event(&storage, &services, &clock, &opts(), 1, fork).await;
    assert_eq!(told.unwrap().moved.len(), 1, "a fork there names the row");
}

/// As above, but the other process was also told, before its header service
/// moved, that the new block is gone: its `mined` waits for the recheck. The
/// first pass's replay then moves that proof without a fault, and the word
/// is not written without its height either.
#[tokio::test]
async fn a_dead_rows_failed_check_leaves_a_marked_proof_its_height() {
    let payment = fixture_txid(0xec);
    let (storage, new, before) = dead_and_proved(&payment).await;
    let hash = hash_at_old(&new).await;
    let clock = FixedClock(1_800_000_000);
    let (store, gone, txid) = (storage.clone(), hash.clone(), payment.clone());
    let pass = async move {
        tick(&store, &new, &clock, &opts()).await.unwrap();
        let reorg = super::tests::reorg_at_900(&gone, &txid);
        let reorg = decode_envelope(reorg.to_string().as_bytes()).unwrap();
        let told = deliver_chain_event(&store, &new, &clock, &opts(), 1, reorg).await;
        let moved = &told.unwrap().moved[0];
        assert_eq!((moved.word.as_str(), moved.suspect), ("mined", true));
    };
    let services = FirstHeaders::meanwhile(before, During::Header(OLD), pass);
    let clock = FixedClock(1_800_000_001);
    tick(&storage, &services, &clock, &opts()).await.unwrap();
    assert!(services.other_ran());
    let (word, height, row) = stands_at(&storage, &payment).await;
    assert_eq!((word.as_str(), height), ("mined", Some(OLD)));
    assert_eq!(row.header_hash, Some(hash));
    let kept = row.chain_events();
    assert!(kept.iter().any(|event| event_kind(event) == "reorg"));
}

/// The delivery that says a payment's block is invalid holds that block's
/// header alone; a pass of another process proves the payment in the new
/// block at the same height meanwhile. The proof keeps its word, its height
/// and its block, the event is kept beside it, and the next pass leaves both.
#[tokio::test]
async fn an_invalidation_keeps_the_proof_of_the_new_block_at_the_same_height() {
    let payment = fixture_txid(0xed);
    let (storage, services, clock) = mined_at_900(&payment).await;
    let gone = hash_at_old(&services).await;
    // The new block holds a second transaction, so its root is another.
    let txid: Txid = payment.parse().unwrap();
    let leaves = vec![
        bsv_sdk::transaction::MerklePathLeaf::new_txid(0, txid),
        bsv_sdk::transaction::MerklePathLeaf::new(1, fixture_txid(0xd3).parse().unwrap()),
    ];
    let path = MerklePath::new(OLD, vec![leaves]).unwrap();
    let root = path.compute_root(Some(txid)).unwrap().to_string();
    let path = path.to_hex().unwrap();
    let new = || {
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(Some(path.clone())))
            .build();
        services.set_header_for_height(header(OLD, &root, 0));
        services.set_tip_header(header_with_hash(905, &"0c".repeat(32), 0));
        services
    };
    let hash = hash_at_old(&new()).await;
    let (store, passing, txid) = (storage.clone(), new(), payment.clone());
    let at = FixedClock(clock.now() + 1);
    let pass = async move {
        let report = tick(&store, &passing, &at, &opts()).await.unwrap();
        assert_eq!(report.mined, [txid]);
    };
    let services = FirstHeaders::meanwhile(services, During::Header(OLD), pass);
    let event = serde_json::json!({ "v": 1, "kind": "invalidated", "blockHash": gone });
    let event = decode_envelope(event.to_string().as_bytes()).unwrap();
    deliver_chain_event(&storage, &services, &clock, &opts(), 1, event)
        .await
        .unwrap();
    assert!(services.other_ran());
    assert_eq!(feed_cursor(&storage).await.unwrap(), 1);

    for now in [None, Some(clock.now() + 2)] {
        if let Some(now) = now {
            let pass = tick(&storage, &new(), &FixedClock(now), &opts()).await;
            pass.unwrap();
        }
        let (word, height, row) = stands_at(&storage, &payment).await;
        assert_eq!((word.as_str(), height), ("mined", Some(OLD)), "{now:?}");
        assert_eq!(row.header_hash.as_ref(), Some(&hash), "{now:?}");
        assert_eq!(row.bump.as_ref(), Some(&path), "{now:?}");
        let kept: Vec<_> = row.chain_events().iter().map(event_kind).collect();
        assert_eq!(kept, ["invalidated"], "{now:?}");
    }
    let guard = spend_guard(&storage, &new(), &clock, &opts(), &payment).await;
    assert_eq!(guard.unwrap(), Ok(true), "the event named another block");
}

/// A payment adopted by the toolbox's stored path at [`OLD`] while the block
/// there was one of root `before`: the row holds the path and no block.
async fn adopted_unchecked(storage: &StorageSqlx, payment: &str, before: &str, now: Timestamp) {
    let services = at_old(before, "0a");
    let report = tick(storage, &services, &FixedClock(now), &opts()).await;
    assert_eq!(report.unwrap().adopted_proof_failed, [payment.to_string()]);
    let (word, height, row) = stands_at(storage, payment).await;
    assert_eq!((word.as_str(), height), ("unknown", None));
    assert_eq!(row.bump, Some(path_of(payment, OLD)));
    assert_eq!(row.header_hash, None);
}

/// Another process's pass, whose header service holds the payment's block at
/// [`OLD`]: it checks the very path the row holds and stores `mined`.
async fn checks_the_same_path(storage: StorageSqlx, payment: TxId, now: Timestamp) {
    let services = at_old(&payment, "0c");
    let pass = tick(&storage, &services, &FixedClock(now), &opts()).await;
    pass.unwrap();
    assert_checked_at_old(&storage, &payment).await;
}

/// The row stands as the pass that checked its path at [`OLD`] stored it.
async fn assert_checked_at_old(storage: &StorageSqlx, payment: &str) {
    let hash = hash_at_old(&at_old(payment, "0c")).await;
    let (word, height, row) = stands_at(storage, payment).await;
    assert_eq!((word.as_str(), height), ("mined", Some(OLD)));
    assert_eq!(row.bump, Some(path_of(payment, OLD)));
    assert_eq!(row.header_hash, Some(hash));
    assert_eq!((row.asks, row.next_ask_at), (0, None), "nothing is owed");
}

/// Two passes load a row whose path no block was found for. One holds the old
/// block, and drops the path; the other holds the new one, and stores the
/// same path checked. A path checked is a write though its bytes are the ones
/// both loaded: the first one's store leaves it.
#[tokio::test]
async fn a_pass_that_dropped_a_path_keeps_the_same_path_another_pass_checked() {
    let (payment, before) = (fixture_txid(0xf0), "0d".repeat(32));
    let (storage, user) = wallet_storage().await;
    proven_coin(&storage, user, &payment, OLD, 1_000).await;
    let now = 1_800_000_000;
    adopted_unchecked(&storage, &payment, &before, now).await;

    let pass = checks_the_same_path(storage.clone(), payment.clone(), now + 1);
    let services = FirstHeaders::meanwhile(at_old(&before, "0a"), During::Path, pass);
    let report = tick(&storage, &services, &FixedClock(now + 2), &opts()).await;
    assert!(services.other_ran());
    let moved = report.unwrap().moved;
    assert_eq!(moved, std::slice::from_ref(&payment), "it dropped the path");
    assert_checked_at_old(&storage, &payment).await;
}

/// The write that keeps a competitor's proof holds the old block, which is
/// the competitor's; a pass of another process checks the payment's own path,
/// the one the row held all along, in the new block at the same height.
/// Nothing is kept over that proof, and the answer says so.
#[tokio::test]
async fn a_competitor_kept_on_the_old_block_leaves_the_same_path_checked_on_the_new_one() {
    let coin = fixture_txid(0x32);
    let ours = raw_tx(&[(&coin, 0)], &[(900, p2pkh([0x41; 20]))]);
    let theirs = raw_tx(&[(&coin, 0)], &[(700, p2pkh([0x42; 20]))]);
    let (payment, competitor) = (txid_of(&ours), txid_of(&theirs));
    let (storage, user) = wallet_storage().await;
    let path = hex::decode(path_of(&payment, OLD)).unwrap();
    let proof = (payment.as_str(), path, ours);
    proven_coin_under(&storage, user, &payment, OLD, 1_000, proof).await;
    let now = 1_800_000_000;
    adopted_unchecked(&storage, &payment, &competitor, now).await;

    let services = at_old(&competitor, "0a");
    let none = beaten::Beaten::default();
    let kept = beaten::Beaten {
        proof: Some(beaten::CompetitorProof {
            txid: competitor.clone(),
            raw: hex::encode(&theirs),
            path: path_of(&competitor, OLD),
            height: OLD,
            header_hash: hash_at_old(&services).await,
        }),
        ..Default::default()
    };
    let pass = checks_the_same_path(storage.clone(), payment.clone(), now + 1);
    let services = FirstHeaders::meanwhile(services, During::Header(OLD), pass);
    let (opts, rows) = (opts(), (&none, &kept));
    let mut headers = HeaderSnapshot::take(&services, []).await;
    let answer = beaten::keep(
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
    assert_checked_at_old(&storage, &payment).await;
    assert!(!answer.unwrap(), "it kept nothing, and says so");
    assert_eq!(beaten::read(&storage, &payment).await.unwrap(), none);
}

/// Two passes load a `stale` row, whose block a reorg took. One still holds
/// the block that replaced it, and is told of no path; to the other the
/// payment's block is back, and it proves the payment by the same path. The
/// first one's store leaves that proof.
#[tokio::test]
async fn a_pass_over_a_stale_row_keeps_the_same_path_another_pass_proved_again() {
    let (payment, now) = (fixture_txid(0xf1), 1_800_000_000);
    let (storage, _) = wallet_storage().await;
    super::tests::stale_row(&storage, &payment, OLD).await;
    let (store, txid) = (storage.clone(), payment.clone());
    let pass = async move {
        let services = MockWalletServices::builder()
            .get_merkle_path_response(proof_answer(Some(path_of(&txid, OLD))))
            .build();
        services.set_header_for_height(header(OLD, &txid, 0));
        services.set_tip_header(header_with_hash(905, &"0c".repeat(32), 0));
        let report = tick(&store, &services, &FixedClock(now + 1), &opts()).await;
        assert_eq!(report.unwrap().mined, std::slice::from_ref(&txid));
        assert_checked_at_old(&store, &txid).await;
    };
    let replaced = at_old(&"0d".repeat(32), "0a");
    let services = FirstHeaders::meanwhile(replaced, During::Path, pass);
    let report = tick(&storage, &services, &FixedClock(now + 2), &opts()).await;
    assert!(services.other_ran());
    let told = report.unwrap().no_proof;
    assert_eq!(told, std::slice::from_ref(&payment), "it held it `stale`");
    assert_checked_at_old(&storage, &payment).await;
}
