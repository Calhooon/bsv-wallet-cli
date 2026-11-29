//! The tests that decide the tracker host's part of the 64-byte rule
//! (GHSA-jjhc-7hvh-c3hm; BRC-237): a transaction of exactly 64 bytes is
//! never taken as proven by a merkle path, at the place where the
//! comparison of a root is this host's own. The host reads the subject's
//! bytes from the wallet's store before it binds a path to a txid: bytes of
//! exactly 64, no proof and a fault of its own; no bytes that hash to the
//! txid, could not look, a fault of its own, never `mined`.
//!
//! Every service is the toolbox's `MockWalletServices` (a header at the
//! height, a tip, one merkle path answer): nothing is asked of a network.
//! The data is `test_support::proof_64`.

use super::tests::{
    header, header_with_hash, opts, proof_answer, reading_of as reading, wallet_storage, FixedClock,
};
use super::*;
use crate::test_support::proof_64::{ordinary, sixty_four, Planted};
use crate::test_support::{p2pkh, raw_tx, Markers};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::BROADCAST_STATUS_ACCEPTED;
use chrono::Utc;

const HEIGHT: u32 = 900;
/// The rule, as every refusal of it names it.
const RULE: &str = "a transaction of exactly 64 bytes is not taken as proven by a merkle path";
/// The fault of a subject whose bytes the store does not hold.
const NOT_READ: &str = "could not look: the store holds no bytes that hash to this txid";

/// An ordinary transaction: one input, one P2PKH output.
fn control() -> Planted {
    let raw = raw_tx(&[(&"11".repeat(32), 0)], &[(1_000, p2pkh([0xdb; 20]))]);
    ordinary(raw, HEIGHT)
}

/// A header service carrying `planted`'s root at [`HEIGHT`] under a tip
/// five blocks on, and answering `planted`'s path to a proof request.
fn services(planted: &Planted) -> MockWalletServices {
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(Some(planted.path.to_hex().unwrap())))
        .build();
    services.set_header_for_height(header(HEIGHT, &planted.root, 0));
    services.set_tip_header(header_with_hash(HEIGHT + 5, &"0a".repeat(32), 0));
    services
}

/// The wallet's own transaction `txid`, out and unproven, a broadcaster's
/// acceptance recorded, its stored bytes `raw` (none when `None`).
async fn unproven(storage: &StorageSqlx, user: i64, txid: &str, raw: Option<&[u8]>) {
    sqlx::query(
        "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
         VALUES (?, 'unproven', ?, 1, 0, 1, 0, 'd', ?, ?, ?, ?)",
    )
    .bind(user)
    .bind(&txid[..8])
    .bind(txid)
    .bind(raw)
    .bind(Utc::now())
    .bind(Utc::now())
    .execute(storage.writer())
    .await
    .unwrap();
    storage
        .record_broadcast_status(txid, "arcade", BROADCAST_STATUS_ACCEPTED)
        .await
        .unwrap();
}

/// A coin of ours whose creator the wallet's store holds as proven under
/// `planted`'s path, the transaction's bytes `planted`'s: `completed`,
/// `proven_tx_id` set, one unspent output.
async fn proven(storage: &StorageSqlx, user: i64, planted: &Planted) {
    let proof = (
        planted.root.as_str(),
        planted.path_bytes(),
        planted.raw.clone(),
    );
    super::tests::proven_coin_under(storage, user, &planted.txid, HEIGHT, 1_000, proof).await;
}

/// One pass at `at`.
async fn pass(storage: &StorageSqlx, services: &MockWalletServices, at: u64) -> TickReport {
    tick(storage, services, &FixedClock(at), &opts())
        .await
        .unwrap()
}

/// Two passes over an unproven transaction of ours: the young one that
/// announces it, and the one past the age threshold that asks for its
/// proof. The second pass's report.
async fn asked(storage: &StorageSqlx, services: &MockWalletServices) -> TickReport {
    let now = Utc::now().timestamp().cast_unsigned();
    pass(storage, services, now).await;
    let report = pass(storage, services, now + 601).await;
    assert_eq!(report.asked, 1, "the proof was asked for: {report:?}");
    report
}

/// [`asked`]'s report and the stored word of `txid` after it.
async fn asked_word(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    txid: &str,
) -> (TickReport, String) {
    let report = asked(storage, services).await;
    (report, word(storage, txid).await)
}

/// A store holding the 64-byte witness as a proven coin of ours, a header
/// service carrying its block, and a capture of the log's markers.
async fn stored_64() -> (
    Planted,
    StorageSqlx,
    MockWalletServices,
    Markers,
    tracing::subscriber::DefaultGuard,
) {
    let planted = sixty_four(HEIGHT);
    let (storage, user) = wallet_storage().await;
    proven(&storage, user, &planted).await;
    let services = services(&planted);
    let (markers, guard) = Markers::capture();
    (planted, storage, services, markers, guard)
}

/// The stored word of `txid`, `(no row)` without one.
async fn word(storage: &StorageSqlx, txid: &str) -> String {
    stored_word(storage, txid)
        .await
        .unwrap()
        .map_or("(no row)".to_string(), |(word, ..)| word)
}

fn names(faults: &[String], txid: &str, what: &str) -> bool {
    faults
        .iter()
        .any(|line| line.starts_with(txid) && line.contains(what))
}

/// (i) A row whose stored bytes are exactly 64, the wallet's store holding
/// a path for it under a root the header service carries: the pass does not
/// adopt it as `mined`, the fault names the rule under a marker of its own,
/// and the spend gate's reading of it as a creator offers nothing.
#[tokio::test]
async fn a_stored_path_for_a_subject_of_64_bytes_is_never_mined() {
    let (planted, storage, services, markers, _guard) = stored_64().await;

    let gate = reading(
        &storage,
        &services,
        &planted.txid,
        Some(planted.path_bytes()),
    )
    .await;
    let report = pass(&storage, &services, 100).await;
    let stored = word(&storage, &planted.txid).await;
    assert!(
        gate.word != "mined"
            && !gate.door
            && !gate.offered()
            && report.adopted_mined.is_empty()
            && stored != "mined",
        "the gate's reading {gate:?}; the pass's adopted_mined {:?}, the stored word {stored}",
        report.adopted_mined
    );
    assert!(
        gate.fault.as_deref().is_some_and(|f| f.contains(RULE)),
        "the reading's fault: {gate:?}"
    );
    assert!(
        names(&report.faults, &planted.txid, RULE),
        "the faults: {:?}",
        report.faults
    );
    assert!(!markers.named("tracker_subject_64_bytes").is_empty());
    assert_eq!(services.call_count("get_merkle_path"), 0);
}

/// (iv) The courier's road: the wallet's own unproven transaction whose
/// stored bytes are exactly 64, and a proof source answering a path for it
/// under a root the header service carries. The word stays below `mined`,
/// the fault names the rule, and nothing is handed to the wallet's proof
/// funnel.
#[tokio::test]
async fn a_carried_path_for_a_subject_of_64_bytes_is_never_mined() {
    let planted = sixty_four(HEIGHT);
    let (storage, user) = wallet_storage().await;
    unproven(&storage, user, &planted.txid, Some(&planted.raw)).await;
    let services = services(&planted);

    let report = asked(&storage, &services).await;
    let stored = word(&storage, &planted.txid).await;
    assert!(
        report.mined.is_empty() && stored != "mined",
        "the pass: mined {:?}, the stored word {stored}, stored {:?}",
        report.mined,
        report.stored
    );
    assert!(
        names(&report.faults, &planted.txid, RULE),
        "the faults: {:?}",
        report.faults
    );
    assert!(report.stored.is_empty(), "{:?}", report.stored);
    let bump: Option<String> = sqlx::query_scalar("SELECT bump FROM tracker_states WHERE txid = ?")
        .bind(&planted.txid)
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(bump, None, "no path is kept on the row");
}

/// (v) A row with no bytes in the store and a path: could not look. The
/// word stays below `mined` and the fault is its own, on the courier's road
/// and at the spend gate's reading alike; and bytes stored under a txid
/// they do not hash to are no bytes of that transaction.
#[tokio::test]
async fn a_path_for_a_subject_the_store_holds_no_bytes_of_is_could_not_look() {
    let planted = control();
    // One capture for both stores: the row's refusal is logged once.
    let (markers, _guard) = Markers::capture();
    for stored_bytes in [None, Some(raw_tx(&[(&"22".repeat(32), 1)], &[]))] {
        let (storage, user) = wallet_storage().await;
        unproven(&storage, user, &planted.txid, stored_bytes.as_deref()).await;
        let services = services(&planted);

        let (report, stored) = asked_word(&storage, &services, &planted.txid).await;
        // A second store: the gate's reading of a creator with no row.
        let (other, user) = wallet_storage().await;
        if let Some(bytes) = &stored_bytes {
            unproven(&other, user, &"33".repeat(32), Some(bytes)).await;
        }
        let gate = reading(&other, &services, &planted.txid, Some(planted.path_bytes())).await;
        assert!(
            report.mined.is_empty() && stored != "mined" && gate.word != "mined" && !gate.offered(),
            "({} stored bytes) the pass mined {:?}, the stored word {stored}; the gate's \
             reading {gate:?}",
            stored_bytes.as_ref().map_or(0, Vec::len),
            report.mined
        );
        assert!(
            names(&report.faults, &planted.txid, NOT_READ),
            "the faults: {:?}",
            report.faults
        );
        assert!(!markers.named("tracker_subject_not_read").is_empty());
        assert!(
            gate.fault.as_deref().is_some_and(|f| f.contains(NOT_READ)),
            "the reading's fault: {gate:?}"
        );
        // The store's cause, never the header service's: the gate holds
        // the coin on it without a re-read and without `Retry-After`.
        assert!(!gate.headers_fault, "the reading's fault: {gate:?}");
    }
}

/// (vi) The control: an ordinary transaction whose bytes the store holds,
/// under its real path, is `mined` on the courier's road, `mined` again
/// from the store's own proof, and offered by the spend gate.
#[tokio::test]
async fn an_ordinary_subject_with_its_real_path_is_mined() {
    let planted = control();
    let services = services(&planted);

    let (storage, user) = wallet_storage().await;
    unproven(&storage, user, &planted.txid, Some(&planted.raw)).await;
    let report = asked(&storage, &services).await;
    assert_eq!(report.mined, vec![planted.txid.clone()], "{report:?}");
    assert_eq!(word(&storage, &planted.txid).await, "mined");
    assert!(report.faults.is_empty(), "{:?}", report.faults);

    let (storage, user) = wallet_storage().await;
    proven(&storage, user, &planted).await;
    let gate = reading(
        &storage,
        &services,
        &planted.txid,
        Some(planted.path_bytes()),
    )
    .await;
    assert!(gate.word == "mined" && gate.offered(), "{gate:?}");
    let report = pass(&storage, &services, 100).await;
    assert_eq!(
        report.adopted_mined,
        vec![planted.txid.clone()],
        "{report:?}"
    );
    assert_eq!(word(&storage, &planted.txid).await, "mined");
}

/// A row's refusal is logged once a process: passes and gate readings over
/// the same row log one line under its marker, and a row whose fault
/// changes logs the new fault once.
#[tokio::test]
async fn a_rows_refusal_is_logged_once() {
    let (planted, storage, services, markers, _guard) = stored_64().await;
    for at in [100, 200, 300] {
        pass(&storage, &services, at).await;
        reading(
            &storage,
            &services,
            &planted.txid,
            Some(planted.path_bytes()),
        )
        .await;
    }
    let lines = markers.named("tracker_subject_64_bytes");
    assert_eq!(lines.len(), 1, "{lines:?}");

    // Another store holds no bytes of the same txid: the fault changes.
    let (other, _user) = wallet_storage().await;
    for _ in 0..2 {
        reading(&other, &services, &planted.txid, Some(planted.path_bytes())).await;
    }
    assert_eq!(markers.named("tracker_subject_not_read").len(), 1);
    assert_eq!(markers.named("tracker_subject_64_bytes").len(), 1);
}
