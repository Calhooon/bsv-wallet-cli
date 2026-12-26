//! What a pass without the chain-event feed reads again when a tip of its
//! ring is gone (#799): every mined row above the last tip that stands,
//! whatever the ring skipped, and on an ordinary new block none.

use super::tests::{
    header_with_hash, insert_tx, opts, path_of, proof_answer, wallet_storage, FixedClock,
};
use super::*;
use crate::test_support::fixture_txid;
use bsv_wallet_toolbox::services::mock::MockWalletServices;

/// The block of the mined row below every ring here.
const LOW: Height = 90;
/// The block of the one between two tips of it.
const OURS: Height = 103;

/// The header service with its tip at `tip`, every block from `fork` up
/// replaced by one that holds none of our transactions.
fn chain(tip: Height, fork: Option<Height>) -> MockWalletServices {
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(None))
        .build();
    let block = |height: Height| match (fork, height) {
        (Some(fork), _) if height >= fork => header_with_hash(height, &fixture_txid(0xee), 1),
        (_, LOW | OURS) => header_with_hash(height, &txid(height), 0),
        _ => header_with_hash(height, &fixture_txid(0xee), 0),
    };
    for height in LOW..=tip {
        services.set_header_for_height(block(height));
    }
    services.set_tip_header(block(tip));
    services
}

fn txid(height: Height) -> String {
    fixture_txid(u8::try_from(height).unwrap())
}

/// A wallet with a mined payment at [`LOW`] and one at [`OURS`], after one
/// pass without the feed at each of `tips`.
async fn passes_at(tips: &[Height]) -> StorageSqlx {
    let (storage, user) = wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    let headers = HeaderSnapshot::take(&chain(110, None), [LOW, OURS]).await;
    for height in [LOW, OURS] {
        insert_tx(&storage, user, &txid(height), "completed").await;
        let mut row = TrackedRow::new(&txid(height));
        row.bump = Some(path_of(&row.txid, height));
        row.read_subject(&storage).await.unwrap();
        let (state, fault) = row.replay(&opts().params(), &headers);
        assert_eq!(fault, None);
        store_row(&storage, &row, &state, 1).await.unwrap();
    }
    for tip in tips {
        pass(&storage, &chain(*tip, None)).await;
    }
    assert_eq!(ring_heights(&storage).await, tips);
    assert_eq!(mined(&storage).await, [LOW, OURS]);
    storage
}

async fn pass(storage: &StorageSqlx, services: &MockWalletServices) -> TickReport {
    tick(storage, services, &FixedClock(1_800_000_000), &opts())
        .await
        .unwrap()
}

/// The heights of the rows that read `mined`.
async fn mined(storage: &StorageSqlx) -> Vec<Height> {
    sqlx::query_scalar("SELECT height FROM tracker_states WHERE word = 'mined' ORDER BY height")
        .fetch_all(storage.pool())
        .await
        .unwrap()
}

/// What one pass over `services` does: where it reads mined rows again from,
/// how many it reads, the headers it asks for, and the rows left `mined`.
async fn next_pass(
    storage: &StorageSqlx,
    services: &MockWalletServices,
) -> (Option<Height>, usize, usize, Vec<Height>) {
    let report = pass(storage, services).await;
    let asked = services.call_count("get_header_for_height");
    let read = (report.moved_from, report.tracked, asked);
    (read.0, read.1, read.2, mined(storage).await)
}

/// The ring holds 100 and 105; every block from 102 is replaced. The row at
/// 103 leaves `mined` in that pass and the one under the tip that stands is
/// not read.
#[tokio::test]
async fn a_block_replaced_between_two_ring_tips_moves_its_row_in_that_pass() {
    let storage = passes_at(&[100, 105]).await;
    let read = next_pass(&storage, &chain(106, Some(102))).await;
    // The headers at 105, 100 and 103.
    assert_eq!(read, (Some(101), 1, 3, vec![LOW]));
    assert_eq!(ring_heights(&storage).await, [100, 106]);
}

/// Every tip of the ring is replaced: nothing is left to vouch for any
/// height, and every mined row is read again, one header for each block.
#[tokio::test]
async fn with_every_ring_tip_replaced_every_mined_row_is_read_again() {
    let storage = passes_at(&[100, 105]).await;
    let read = next_pass(&storage, &chain(106, Some(LOW))).await;
    assert_eq!(read, (Some(0), 2, 4, vec![]));

    // One that still stands keeps its word.
    let storage = passes_at(&[100, 105]).await;
    let read = next_pass(&storage, &chain(106, Some(99))).await;
    assert_eq!(read, (Some(0), 2, 4, vec![LOW]));
}

/// A ring of one tip says nothing under it once it is gone.
#[tokio::test]
async fn with_the_one_ring_tip_replaced_every_mined_row_is_read_again() {
    let storage = passes_at(&[105]).await;
    let read = next_pass(&storage, &chain(106, Some(102))).await;
    assert_eq!(read, (Some(0), 2, 3, vec![LOW]));
}

/// An empty ring saw no block that could be gone: the pass reads no mined row
/// again and its tip is the ring's first.
#[tokio::test]
async fn an_empty_ring_reads_no_mined_row_again() {
    let storage = passes_at(&[]).await;
    let read = next_pass(&storage, &chain(106, Some(102))).await;
    assert_eq!(read, (None, 0, 0, vec![LOW, OURS]));
    assert_eq!(ring_heights(&storage).await, [106]);
}

/// The tip went down, between two ring tips or onto the lower one: the higher
/// one is gone, and the rows above the one that stands are read again. One
/// still in its block stays `mined`; one replaced, or above the tip, leaves it,
/// and the latter is `mined` again once the tip is back over it.
#[tokio::test]
async fn a_tip_that_went_down_reads_again_from_the_ring_tip_that_stands() {
    for (tip, fork, left) in [
        (104, Some(102), vec![LOW]),
        (104, None, vec![LOW, OURS]),
        (100, None, vec![LOW]),
    ] {
        let case = format!("down to {tip}, replaced from {fork:?}");
        let storage = passes_at(&[100, 105]).await;
        let (from, rows, _, now) = next_pass(&storage, &chain(tip, fork)).await;
        assert_eq!((from, rows, now), (Some(101), 1, left), "{case}");
        if fork.is_none() {
            let back = next_pass(&storage, &chain(106, None)).await;
            assert_eq!((back.0, back.3), (None, vec![LOW, OURS]), "{case}");
        }
    }
}

/// The control: an ordinary new block, one or several after the last pass,
/// reads no mined row and asks for one header, the last tip's; and one block
/// replaced under a ring that skipped none reads from that block alone.
#[tokio::test]
async fn an_ordinary_new_block_reads_no_mined_row_again() {
    for tip in [106, 109] {
        let storage = passes_at(&[100, 105]).await;
        let read = next_pass(&storage, &chain(tip, None)).await;
        assert_eq!(read, (None, 0, 1, vec![LOW, OURS]), "the tip at {tip}");
    }
    let storage = passes_at(&[103, 104, 105]).await;
    let read = next_pass(&storage, &chain(106, Some(105))).await;
    assert_eq!(read, (Some(105), 0, 2, vec![LOW, OURS]));
}
