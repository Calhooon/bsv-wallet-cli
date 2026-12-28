//! What a pass without the chain-event feed reads again when a tip of its
//! ring is gone (#799): every mined row above the last tip that stands,
//! whatever the ring skipped, and on an ordinary new block none.

use super::dead_proof_tests::stored_bytes;
use super::tests::{
    header_with_hash, insert_tx, opts, path_of, proof_answer, wallet_storage, FixedClock,
};
use super::*;
use crate::test_support::slow_headers::SlowHeaders;
use crate::test_support::{fixture_named, fixture_txid};
use bsv_wallet_toolbox::services::mock::MockWalletServices;

/// The block of the mined row below every ring here.
const LOW: Height = 90;
/// The block of the one between two tips of it.
const OURS: Height = 103;

/// The header service with its tip at `tip`, every block from `fork` up
/// replaced by one that holds none of our transactions.
fn chain(tip: Height, fork: Option<Height>) -> MockWalletServices {
    chain_of([LOW, OURS], tip, fork)
}

/// [`chain`], each block at a height of `ours` holding the payment there.
pub(super) fn chain_of(
    ours: impl IntoIterator<Item = Height>,
    tip: Height,
    fork: Option<Height>,
) -> MockWalletServices {
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(None))
        .build();
    let ours: BTreeSet<Height> = ours.into_iter().collect();
    let block = |height: Height| match fork {
        Some(fork) if height >= fork => header_with_hash(height, &fixture_txid(0xee), 1),
        _ if ours.contains(&height) => header_with_hash(height, &txid(height), 0),
        _ => header_with_hash(height, &fixture_txid(0xee), 0),
    };
    for height in 1..=tip {
        services.set_header_for_height(block(height));
    }
    services.set_tip_header(block(tip));
    services
}

pub(super) fn txid(height: Height) -> String {
    fixture_named(&format!("our payment at {height}"))
}

/// A wallet with a mined payment at [`LOW`] and one at [`OURS`], after one
/// pass without the feed at each of `tips`; each payment is there from the
/// first of them that is not below it, so the ring vouches for both.
async fn passes_at(tips: &[Height]) -> StorageSqlx {
    let (storage, user) = wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    let mut ours = vec![LOW, OURS];
    for tip in tips {
        let (under, over) = ours.into_iter().partition(|height| height <= tip);
        let under: Vec<Height> = under;
        ours = over;
        mine(&storage, user, under, &chain(110, None)).await;
        pass(&storage, &chain(*tip, None)).await;
    }
    mine(&storage, user, ours, &chain(110, None)).await;
    assert_eq!(ring_heights(&storage).await, tips);
    assert_eq!(mined(&storage).await, [LOW, OURS]);
    storage
}

/// Our payment at each of `heights`, its row `mined` by the header `services`
/// answers there.
pub(super) async fn mine(
    storage: &StorageSqlx,
    user: i64,
    heights: impl IntoIterator<Item = Height>,
    services: &MockWalletServices,
) {
    let heights: Vec<Height> = heights.into_iter().collect();
    let headers = HeaderSnapshot::take(services, heights.iter().copied()).await;
    for height in heights {
        insert_tx(storage, user, &txid(height), "completed").await;
        let mut row = TrackedRow::new(&txid(height));
        row.bump = Some(path_of(&row.txid, height));
        row.read_subject(storage).await.unwrap();
        let (state, fault) = row.replay(&opts().params(), &headers);
        assert_eq!(fault, None);
        let view = (&opts().params(), &headers);
        store_row(storage, &row, &state, 1, view).await.unwrap();
    }
}

pub(super) async fn pass(storage: &StorageSqlx, services: &impl WalletServices) -> TickReport {
    tick(storage, services, &FixedClock(1_800_000_000), &opts())
        .await
        .unwrap()
}

/// The heights of the rows that read `mined`.
pub(super) async fn mined(storage: &StorageSqlx) -> Vec<Height> {
    sqlx::query_scalar("SELECT height FROM tracker_states WHERE word = 'mined' ORDER BY height")
        .fetch_all(storage.pool())
        .await
        .unwrap()
}

/// What one pass over `services` does: where it reads mined rows again from,
/// how many it reads, the headers it asks for, and the rows left `mined`.
pub(super) async fn next_pass(
    storage: &StorageSqlx,
    services: &MockWalletServices,
) -> (Option<Height>, usize, usize, Vec<Height>) {
    let report = pass(storage, services).await;
    let asked = services.call_count("get_header_for_height");
    let read = (report.moved_from, report.tracked, asked);
    (read.0, read.1, read.2, mined(storage).await)
}

/// The next pass finds every block from 102 replaced, its ring holding 100 and
/// 105: the row at 103 alone is read again, the headers asked for being those
/// at 105, 100 and 103, and it leaves `mined`.
async fn the_gap_is_found(storage: &StorageSqlx) {
    let read = next_pass(storage, &chain(106, Some(102))).await;
    assert_eq!(read, (Some(101), 1, 3, vec![LOW]));
    assert_eq!(ring_heights(storage).await, [100, 106]);
}

/// The ring holds 100 and 105; every block from 102 is replaced. The row at
/// 103 leaves `mined` in that pass and the one under the tip that stands is
/// not read.
#[tokio::test]
async fn a_block_replaced_between_two_ring_tips_moves_its_row_in_that_pass() {
    let storage = passes_at(&[100, 105]).await;
    the_gap_is_found(&storage).await;
}

/// Every tip of the ring is replaced: the mined rows' own headers say how far
/// down. With every one of them replaced too every row is read again, and one
/// still in its block vouches for all below it and is not read.
#[tokio::test]
async fn with_every_ring_tip_replaced_the_rows_own_headers_say_how_far_down() {
    let storage = passes_at(&[100, 105]).await;
    let read = next_pass(&storage, &chain(106, Some(LOW))).await;
    assert_eq!(read, (Some(0), 2, 4, vec![]));

    let storage = passes_at(&[100, 105]).await;
    let read = next_pass(&storage, &chain(106, Some(99))).await;
    assert_eq!(read, (Some(LOW + 1), 1, 4, vec![LOW]));
}

/// A ring of one tip says nothing under it once it is gone; the rows do.
#[tokio::test]
async fn with_the_one_ring_tip_replaced_the_rows_own_headers_say_how_far_down() {
    let storage = passes_at(&[105]).await;
    let read = next_pass(&storage, &chain(106, Some(102))).await;
    assert_eq!(read, (Some(LOW + 1), 1, 3, vec![LOW]));
}

/// An empty ring vouches for no row: before its first tip is written each
/// mined row is looked at by its own header, and the one whose block is
/// replaced is read again.
#[tokio::test]
async fn an_empty_ring_looks_at_every_mined_row_once() {
    let storage = passes_at(&[]).await;
    let read = next_pass(&storage, &chain(106, Some(102))).await;
    assert_eq!(read, (None, 1, 2, vec![LOW]));
    assert_eq!(ring_heights(&storage).await, [106]);
}

/// The header service answers a tip below the ring's last one, or below every
/// one: nothing is read again, no header is asked for a row, every word stays
/// and the ring is as it was. With the tip back over it a block really
/// replaced is found.
#[tokio::test]
async fn a_low_tip_replaces_nothing_and_is_compared_once_it_is_back() {
    // The header at 100 is asked for where the tip answered is above it.
    for (tip, asked) in [(104, 1), (100, 0), (95, 0)] {
        let storage = passes_at(&[100, 105]).await;
        for _ in 0..2 {
            let read = next_pass(&storage, &chain(tip, None)).await;
            assert_eq!(read, (None, 0, asked, vec![LOW, OURS]), "down to {tip}");
            assert_eq!(ring_heights(&storage).await, [100, 105]);
        }
        let back = next_pass(&storage, &chain(106, None)).await;
        assert_eq!((back.0, back.3), (None, vec![LOW, OURS]), "back over {tip}");
    }
    let storage = passes_at(&[100, 105]).await;
    next_pass(&storage, &chain(95, None)).await;
    let read = next_pass(&storage, &chain(106, Some(102))).await;
    assert_eq!((read.0, read.3), (Some(101), vec![LOW]));
}

/// A tip below the ring's last one under which a ring tip was read as
/// replaced: the one above it went too, and what it held is read again.
#[tokio::test]
async fn a_low_tip_over_a_replaced_ring_tip_reads_again() {
    let storage = passes_at(&[100, 103, 105]).await;
    let read = next_pass(&storage, &chain(104, Some(102))).await;
    assert_eq!(read, (Some(101), 1, 2, vec![LOW]));
    assert_eq!(ring_heights(&storage).await, [100, 104]);
}

/// A block between two ring tips is replaced and its header is not answered:
/// that is no word on the block. The row there is as it was, to the byte, the
/// ring too, and the pass says it could not look; at the next one, answered,
/// the row leaves `mined`.
#[tokio::test]
async fn a_row_whose_header_is_not_answered_stays_as_it_is_until_it_is() {
    let storage = passes_at(&[100, 105]).await;
    let was = stored_bytes(&storage, &txid(OURS)).await;
    let silent = SlowHeaders::silent_at(chain(106, Some(102)), &[OURS]);
    for _ in 0..2 {
        let report = pass(&storage, &silent).await;
        assert_eq!(report.faults.len(), 1, "{:?}", report.faults);
        assert_eq!(stored_bytes(&storage, &txid(OURS)).await, was);
        assert_eq!(ring_heights(&storage).await, [100, 105]);
    }
    the_gap_is_found(&storage).await;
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

/// A wallet with a payment mined at each of a thousand heights, 1 to 1,000,
/// and a ring of one tip, 1,000.
async fn a_thousand() -> StorageSqlx {
    let (storage, user) = wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    let services = chain_of(1..=1000, 1000, None);
    mine(&storage, user, 1..=1000, &services).await;
    // Each looked at once, by its own header, before the ring vouches for it:
    // the tip's is the one the pass has.
    pass(&storage, &services).await;
    assert_eq!(services.call_count("get_header_for_height"), 1000 + 999);
    assert_eq!(ring_heights(&storage).await, [1000]);
    storage
}

/// What is read again is as deep as the replacement, not as the wallet: with
/// the one ring tip replaced, the headers asked for are those of the mined
/// heights above the fork and at most one group more, and the walk ends. The
/// first group holds the ring tip's own.
#[tokio::test]
async fn a_replacement_asks_for_as_many_headers_as_it_is_deep_and_a_group_more() {
    for (deep, asked) in [(1, 32), (5, 32), (40, 64)] {
        let storage = a_thousand().await;
        let services = SlowHeaders::silent_at(
            chain_of(1..=1000, 1001, Some(1001 - deep)),
            // Never asked for: a deep mined row's header.
            &(1..=900).collect::<Vec<_>>(),
        );
        let report = pass(&storage, &services).await;
        let read = usize::try_from(deep).unwrap();
        assert_eq!(report.faults, Vec::<String>::new());
        assert_eq!(
            (report.moved_from, report.tracked),
            (Some(1001 - deep), read)
        );
        assert_eq!(services.asked(), asked, "{deep} deep");
        assert!(asked <= read + ASKED_TOGETHER);
        assert_eq!(mined(&storage).await, (1..=1000 - deep).collect::<Vec<_>>());
        assert_eq!(ring_heights(&storage).await, [1001]);
    }
}

/// A header midway is not answered: the rows above it are read again, none at
/// or below it is, and the ring stays; the next pass walks again from the top
/// and finds the rest. Meanwhile a payment was proven in a block of the new
/// chain, between: its header stands, and does not end that walk above the
/// rows it did not reach before.
#[tokio::test]
async fn a_fault_midway_flips_nothing_below_it_and_the_next_pass_finds_the_rest() {
    let (storage, user) = wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    let before = chain_of(1..=1000, 1000, None);
    let ours = [500, 980, 994, 996, 997, 999];
    mine(&storage, user, ours, &before).await;
    pass(&storage, &before).await;
    let after = || {
        let services = chain_of(1..=1000, 1001, Some(996));
        services.set_header_for_height(header_with_hash(998, &txid(998), 1));
        services
    };

    let report = pass(&storage, &SlowHeaders::silent_at(after(), &[997])).await;
    assert_eq!((report.moved_from, report.tracked), (Some(999), 1));
    assert_eq!(report.faults, [format!("{HEADER_UNREAD} 997")]);
    assert_eq!(mined(&storage).await, [500, 980, 994, 996, 997]);
    assert_eq!(ring_heights(&storage).await, [1000]);

    mine(&storage, user, [998], &after()).await;
    let read = pass(&storage, &after()).await;
    assert_eq!((read.moved_from, read.tracked), (Some(995), 3));
    assert_eq!(mined(&storage).await, [500, 980, 994, 998]);
    assert_eq!(ring_heights(&storage).await, [1001]);
}

/// The ring tip under a replaced one is not answered, and no mined row says
/// how far down the replacement reaches: could not look, so nothing below the
/// replaced tip is concluded and the ring stays.
#[tokio::test]
async fn a_ring_tip_not_answered_under_a_replaced_one_concludes_nothing_below_it() {
    let storage = passes_at(&[80, 105]).await;
    let silent = SlowHeaders::silent_at(chain(106, Some(LOW)), &[80]);
    let report = pass(&storage, &silent).await;
    assert_eq!(report.moved_from, Some(LOW));
    assert_eq!(report.faults, [format!("{HEADER_UNREAD} 80")]);
    assert_eq!(ring_heights(&storage).await, [80, 105]);
}
