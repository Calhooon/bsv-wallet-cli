//! A row that turned `mined` since the ring of tips was last written is of
//! whatever chain was read at that moment (#799): the ring does not vouch for
//! it, so it ends no walk, and a pass looks at its own header before it writes
//! the ring. Each payment here is a received one the wallet holds with its
//! proof, tracked by the pass that sees it, unless a test says otherwise.

use super::dead_proof_tests::{dead_row, mark_of, stored_bytes};
use super::ring_gap_tests::{chain_of, mined, next_pass, pass, txid};
use super::tests::{header_with_hash, insert_tx, opts, path_of, proof_answer};
use super::tests::{proven_coin, wallet_storage, FixedClock};
use super::*;
use crate::test_support::slow_headers::SlowHeaders;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::BROADCAST_STATUS_MINED;

/// The heights the ring does not vouch for.
pub(super) async fn unvouched(storage: &StorageSqlx) -> Vec<Height> {
    let stored = "SELECT value FROM tracker_meta WHERE key = 'tips_unvouched'";
    let value: Option<String> = sqlx::query_scalar(stored)
        .fetch_optional(storage.pool())
        .await
        .unwrap();
    value.map_or_else(Vec::new, |value| serde_json::from_str(&value).unwrap())
}

/// The chain of `old` whose blocks from `fork` up are replaced, those at `new`
/// each by one that holds the payment there.
pub(super) fn replaced(
    old: &[Height],
    tip: Height,
    fork: Height,
    new: &[Height],
) -> MockWalletServices {
    let services = chain_of(old.iter().copied(), tip, Some(fork));
    for height in new {
        let block = header_with_hash(*height, &txid(*height), 1);
        services.set_header_for_height(block.clone());
        if *height == tip {
            services.set_tip_header(block);
        }
    }
    services
}

/// The wallet takes in a payment with its proof at each of `heights`.
pub(super) async fn receive(storage: &StorageSqlx, user: i64, heights: &[Height]) {
    for height in heights {
        proven_coin(storage, user, &txid(*height), *height, 1_000).await;
    }
}

/// A wallet with a payment mined at each of `ours`, its ring the one tip `tip`
/// and vouching for all of them.
pub(super) async fn vouched(ours: &[Height], tip: Height) -> (StorageSqlx, i64) {
    let (storage, user) = wallet_storage().await;
    receive(&storage, user, ours).await;
    for left in [ours, &[]] {
        pass(&storage, &chain_of(ours.iter().copied(), tip, None)).await;
        assert_eq!(unvouched(&storage).await, left);
    }
    assert_eq!(mined(&storage).await, ours);
    assert_eq!(ring_heights(&storage).await, [tip]);
    (storage, user)
}

/// A walk is stopped by a fault and in that pass a payment is proven in the new
/// chain, far under the ring's tip: the next walk does not end at it, and the
/// row of the old chain below it leaves `mined`.
#[tokio::test]
async fn a_row_proven_while_the_ring_waits_does_not_end_the_next_walk() {
    let old = [950, 970, 990];
    let (storage, user) = vouched(&old, 1000).await;
    let new = || replaced(&old, 1001, 960, &[980]);

    receive(&storage, user, &[980]).await;
    let report = pass(&storage, &SlowHeaders::silent_at(new(), &[990])).await;
    assert_eq!(report.faults, [format!("{HEADER_UNREAD} 990")]);
    assert_eq!(report.adopted_mined, [txid(980)]);
    assert_eq!(ring_heights(&storage).await, [1000]);
    assert_eq!(unvouched(&storage).await, [980]);

    let read = next_pass(&storage, &new()).await;
    assert_eq!((read.0, read.1, read.3), (Some(951), 2, vec![950, 980]));
    assert_eq!(ring_heights(&storage).await, [1001]);
    assert_eq!(unvouched(&storage).await, Vec::<Height>::new());
}

/// The same near the tip, between two tips of the ring: what is looked at again
/// from the lowest replaced block is all of it, and a dead row whose proof is
/// in the new block at 102 is adopted in that pass, its pause still running.
#[tokio::test]
async fn a_row_proven_while_the_ring_waits_does_not_raise_where_the_pass_reads_from() {
    let (storage, user) = vouched(&[90], 100).await;
    receive(&storage, user, &[104]).await;
    // The proof the wallet holds of this one is in no block of the old chain.
    receive(&storage, user, &[102]).await;
    dead_row(&storage, &txid(102), "rejected").await;
    for _ in 0..2 {
        pass(&storage, &chain_of([90, 104], 105, None)).await;
    }
    assert_eq!(ring_heights(&storage).await, [100, 105]);
    assert!(mark_of(&storage, &txid(102)).await.2.is_some());
    let new = || replaced(&[90, 104], 106, 102, &[102, 103]);

    receive(&storage, user, &[103]).await;
    let report = pass(&storage, &SlowHeaders::silent_at(new(), &[104])).await;
    assert_eq!(report.moved_from, Some(105));
    assert_eq!(mined(&storage).await, [90, 103, 104]);

    let read = next_pass(&storage, &new()).await;
    assert_eq!((read.0, read.3), (Some(101), vec![90, 102, 103]));
}

/// A payment proven in a block of a chain that then loses, by a pass that left
/// the ring: the old chain's tip stands again, and the row leaves `mined`.
#[tokio::test]
async fn a_row_proven_in_a_chain_that_loses_leaves_mined_though_the_ring_stands() {
    let old = [990, 998];
    let (storage, user) = vouched(&old, 1000).await;
    receive(&storage, user, &[1001]).await;
    let other = replaced(&old, 1001, 995, &[1001]);
    pass(&storage, &SlowHeaders::silent_at(other, &[998])).await;
    assert_eq!(mined(&storage).await, [990, 998, 1001]);
    assert_eq!(ring_heights(&storage).await, [1000]);

    // The ring's tip and the payment's own block, and no other.
    let read = next_pass(&storage, &chain_of(old, 1002, None)).await;
    assert_eq!(read, (None, 1, 2, vec![990, 998]));
    assert_eq!(ring_heights(&storage).await, [1000, 1002]);
}

/// The next pass, on the chain whose one payment is at 90: its row alone is
/// left `mined`, and the ring's tip was not replaced.
async fn only_90_stands(storage: &StorageSqlx) {
    let read = next_pass(storage, &chain_of([90], 106, None)).await;
    assert_eq!((read.0, read.3), (None, vec![90]));
}

/// The same for a row turned `mined` between two passes, by the guard of a
/// spend: its proof was in no block when the pass tracked it.
#[tokio::test]
async fn a_row_a_spend_turned_mined_between_two_passes_leaves_mined_when_its_chain_loses() {
    let (storage, user) = vouched(&[90], 105).await;
    receive(&storage, user, &[103]).await;
    let report = pass(&storage, &chain_of([90], 105, None)).await;
    assert_eq!(report.adopted_proof_failed, [txid(103)]);

    let other = replaced(&[90], 106, 102, &[103]);
    let clock = FixedClock(1_800_000_000);
    let guard = spend_guard(&storage, &other, &clock, &opts(), &txid(103)).await;
    assert_eq!(guard.unwrap(), Ok(true));
    assert_eq!(mined(&storage).await, [90, 103]);
    assert_eq!(unvouched(&storage).await, [103]);

    only_90_stands(&storage).await;
}

/// The header service answers a tip under the ring's last one, on another
/// chain, and a payment is proven there by the pass's own ask. With the tip
/// back on the ring's chain the row is read again.
#[tokio::test]
async fn a_payment_proven_under_a_low_tip_is_read_again_when_the_tip_is_back() {
    let (storage, user) = vouched(&[90], 105).await;
    insert_tx(&storage, user, &txid(103), "unproven").await;
    storage
        .record_broadcast_status(&txid(103), "arcade", BROADCAST_STATUS_MINED)
        .await
        .unwrap();
    let low = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(Some(path_of(&txid(103), 103))))
        .build();
    low.set_header_for_height(header_with_hash(103, &txid(103), 1));
    low.set_tip_header(header_with_hash(104, &txid(104), 1));
    assert_eq!(pass(&storage, &low).await.mined, [txid(103)]);
    assert_eq!(ring_heights(&storage).await, [105]);

    only_90_stands(&storage).await;
}

/// The control: a payment proven in an ordinary new block costs no header more
/// where its block is the last tip, which the next pass asks for anyway, and one
/// more, once, where it is another; with the tip unmoved, its own alone.
#[tokio::test]
async fn a_payment_proven_in_a_new_block_costs_one_header_at_most() {
    for (at, asks) in [(106, [1, 1]), (104, [2, 1])] {
        let (storage, user) = vouched(&[90], 105).await;
        receive(&storage, user, &[at]).await;
        pass(&storage, &chain_of([90, at], 106, None)).await;
        for (tip, asks) in [107, 108].into_iter().zip(asks) {
            let read = next_pass(&storage, &chain_of([90, at], tip, None)).await;
            assert_eq!(
                read,
                (None, 0, asks, vec![90, at]),
                "at {at}, the tip {tip}"
            );
        }
    }
    let (storage, user) = vouched(&[90], 105).await;
    receive(&storage, user, &[104]).await;
    pass(&storage, &chain_of([90, 104], 105, None)).await;
    for asks in [1, 0] {
        let read = next_pass(&storage, &chain_of([90, 104], 105, None)).await;
        assert_eq!(read, (None, 0, asks, vec![90, 104]));
    }
}

/// The header of a payment proven since the last pass is not answered: its row
/// is as it was, the pass says it could not look, and the height stays recorded
/// while the ring moves on; answered, the ring vouches for it.
#[tokio::test]
async fn an_unvouched_header_not_answered_leaves_the_row_and_its_record() {
    let (storage, user) = vouched(&[90], 105).await;
    receive(&storage, user, &[104]).await;
    let ours = |tip| chain_of([90, 104], tip, None);
    pass(&storage, &ours(105)).await;
    let was = stored_bytes(&storage, &txid(104)).await;
    let report = pass(&storage, &SlowHeaders::silent_at(ours(106), &[104])).await;
    assert_eq!(report.faults, [format!("{UNVOUCHED_UNREAD} 104")]);
    assert_eq!(stored_bytes(&storage, &txid(104)).await, was);
    assert_eq!(ring_heights(&storage).await, [105, 106]);
    assert_eq!(unvouched(&storage).await, [104]);

    pass(&storage, &ours(106)).await;
    assert_eq!(ring_heights(&storage).await, [105, 106]);
    assert_eq!(unvouched(&storage).await, Vec::<Height>::new());
}

/// The write of the ring vouches for what the pass looked at and no more: a row
/// another writer turned `mined` meanwhile, at a height the pass read as
/// standing or at another, stays unvouched; and so does a replaced block's row
/// that is held as stored (its hints do not read), which still says `mined`.
#[tokio::test]
async fn the_ring_vouches_for_no_row_it_did_not_look_at() {
    let (storage, user) = vouched(&[90], 105).await;
    receive(&storage, user, &[103, 104]).await;
    pass(&storage, &chain_of([103, 104], 105, None)).await;
    let mut tx = storage.write_tx().await.unwrap();
    let looked_at = [(103, "the hash of another block".to_string())];
    crate::store::unvouched::vouch_on(&mut tx, &looked_at, &[])
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(unvouched(&storage).await, [103, 104]);

    let (storage, _) = vouched(&[90, 103], 105).await;
    sqlx::query("UPDATE tracker_states SET hints = 'unreadable' WHERE height = 103")
        .write_on(&storage)
        .await
        .unwrap();
    for _ in 0..2 {
        pass(&storage, &replaced(&[90, 103], 106, 102, &[])).await;
        assert_eq!(mined(&storage).await, [90, 103]);
        assert_eq!(unvouched(&storage).await, [103]);
    }
}
