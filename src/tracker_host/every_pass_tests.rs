//! Every pass that has a tip looks at the heights the ring does not vouch for
//! and writes the ring (#809), some progress at each whatever part of its
//! headers is answered, and the record of those heights is bounded however the
//! wallet is run (#799).

use super::ring_gap_tests::{chain_of, mine, mined, next_pass, pass, txid};
use super::tests::{header_with_hash, opts, wallet_storage, FixedClock};
use super::unvouched_tests::{receive, replaced, unvouched, vouched};
use super::*;
use crate::store::unvouched::MOST;
use crate::test_support::fixture_txid;
use crate::test_support::slow_headers::SlowHeaders;
use bsv_wallet_toolbox::services::mock::MockWalletServices;

/// A wallet whose payments at `ours` turned `mined` on the chain under
/// `tip`, none of them vouched for, its ring empty.
async fn unseen(ours: impl IntoIterator<Item = Height> + Clone, tip: Height) -> StorageSqlx {
    let (storage, user) = wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    mine(&storage, user, ours.clone(), &chain_of(ours, tip, None)).await;
    storage
}

/// Two thousand blocks, a payment proven in each: the record never holds more
/// than the one the pass itself proved, the ring is at the tip, and a pass asks
/// for the last tip's header and no other; then the block of the last payment is
/// replaced, and its row leaves `mined` at the first pass after it.
#[tokio::test]
async fn a_wallet_served_for_two_thousand_blocks_keeps_one_height() {
    const FIRST: Height = 1_000;
    const LAST: Height = 2_999;
    let (storage, user) = wallet_storage().await;
    let services = chain_of(FIRST..=LAST, LAST, None);
    for tip in FIRST..=LAST {
        services.set_tip_header(header_with_hash(tip, &txid(tip), 0));
        receive(&storage, user, &[tip]).await;
        let before = services.call_count("get_header_for_height");
        let report = pass(&storage, &services).await;
        assert_eq!(report.adopted_mined, [txid(tip)]);
        assert_eq!(unvouched(&storage).await, [tip]);
        // Its own block's, for its proof; and the last tip's.
        let asked = services.call_count("get_header_for_height") - before;
        assert_eq!(asked, 1 + usize::from(tip > FIRST), "at {tip}");
    }
    let last: Vec<Height> = (LAST - 11..=LAST).collect();
    assert_eq!(ring_heights(&storage).await, last);

    let read = next_pass(&storage, &chain_of(FIRST..=LAST, LAST + 1, Some(LAST))).await;
    assert_eq!((read.0, read.1, read.2), (Some(LAST), 1, 2));
    assert_eq!(read.3, (FIRST..LAST).collect::<Vec<_>>());
}

/// What a pass asks for: one header a new tip, one a payment proven since in a
/// block that is not the tip, and none under a tip that did not move, where the
/// ring is not written either.
#[tokio::test]
async fn a_pass_asks_for_one_header_a_new_tip_and_one_a_payment_proven_below_it() {
    let (storage, user) = vouched(&[90], 105).await;
    let ours = |tip| chain_of([90, 104], tip, None);
    receive(&storage, user, &[104]).await;
    pass(&storage, &ours(106)).await;
    for (tip, asks) in [(107, 2), (108, 1), (108, 0)] {
        assert_eq!(next_pass(&storage, &ours(tip)).await.2, asks, "{tip}");
        assert_eq!(unvouched(&storage).await, Vec::<Height>::new());
    }
    let mark = "UPDATE tracker_meta SET value = value || ' ' WHERE key = 'tips'";
    sqlx::query(mark).write_on(&storage).await.unwrap();
    pass(&storage, &ours(108)).await;
    let kept: String = sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = 'tips'")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert!(kept.ends_with(' '), "not written: {kept}");
}

/// The pass number `round` over `services`, which answers ten headers and, once
/// there is a ring, that of its last tip.
async fn ten_answers(
    storage: &StorageSqlx,
    services: MockWalletServices,
    round: Height,
) -> TickReport {
    let answers = 10 + usize::from(round > 1);
    pass(storage, &SlowHeaders::answering(services, answers)).await
}

/// A header service that answers ten of the unvouched heights a pass, and a
/// hundred of them: ten fewer at each pass, the lowest first, the ring at the
/// new tip each time, and none left after ten.
#[tokio::test]
async fn a_hundred_heights_at_ten_answers_a_pass_are_done_in_ten_passes() {
    let storage = unseen(1..=100, 200).await;
    for round in 1..=10 {
        let tip = 200 + round;
        let report = ten_answers(&storage, chain_of(1..=100, tip, None), round).await;
        let left: Vec<Height> = (10 * round + 1..=100).collect();
        let fault = left.first().map(|h| format!("{UNVOUCHED_UNREAD} {h}"));
        assert_eq!(report.faults, Vec::from_iter(fault));
        assert_eq!(unvouched(&storage).await, left);
        assert_eq!(ring_heights(&storage).await.last(), Some(&tip));
    }
    assert_eq!(mined(&storage).await, (1..=100).collect::<Vec<_>>());
}

/// The same, the block of one of the ten answered replaced: nothing is vouched
/// for in that pass and the ring stays, its row is read again, and the passes
/// after it go on ten at a time.
#[tokio::test]
async fn a_replaced_height_among_ten_answers_vouches_for_none_and_the_next_passes_go_on() {
    let storage = unseen(1..=100, 200).await;
    let new = |tip| {
        let services = chain_of(1..=100, tip, None);
        services.set_header_for_height(header_with_hash(5, &fixture_txid(0xee), 0));
        services
    };
    let report = ten_answers(&storage, new(201), 1).await;
    assert_eq!(report.moved, [txid(5)]);
    assert_eq!(report.faults, [format!("{UNVOUCHED_UNREAD} 11")]);
    assert_eq!(unvouched(&storage).await, (1..=100).collect::<Vec<_>>());
    assert_eq!(ring_heights(&storage).await, Vec::<Height>::new());

    for round in 1..=10 {
        ten_answers(&storage, new(201 + round), round).await;
    }
    assert_eq!(unvouched(&storage).await, Vec::<Height>::new());
    assert_eq!(ring_heights(&storage).await.last(), Some(&211));
    let left: Vec<Height> = (1..=100).filter(|height| *height != 5).collect();
    assert_eq!(mined(&storage).await, left);
}

/// A tip of the ring replaced over forty mined blocks of the old chain, and a
/// hundred heights not vouched for, at ten answers a pass: the walk comes ten
/// blocks further down at each pass, and once it is done the ring moves, though
/// most of the hundred were not answered.
#[tokio::test]
async fn a_deep_replacement_and_a_long_list_at_ten_answers_a_pass_end() {
    let (storage, user) = vouched(&(161..=200).collect::<Vec<_>>(), 200).await;
    mine(&storage, user, 1..=100, &chain_of(1..=100, 200, None)).await;
    let mut passes = 0;
    while !unvouched(&storage).await.is_empty() {
        passes += 1;
        assert!(passes <= 14, "no progress");
        let new = chain_of(1..=200, 200 + passes, Some(161));
        // At the first pass the ring tip's own header is the highest row's too.
        let report = ten_answers(&storage, new, passes).await;
        let walked = usize::try_from(passes).unwrap().min(4) * 10;
        assert_eq!(mined(&storage).await.len(), 100 + 40 - walked);
        let done = ring_heights(&storage).await != [200];
        assert_eq!(done, passes >= 4, "{:?}", report.faults);
    }
    // None of the hundred moved.
    assert_eq!(mined(&storage).await.len(), 100);
}

/// The record at its cap: the 1,025th height makes the value no longer. What
/// the array has no room for is above its floor and not vouched for: with its
/// block replaced its row leaves `mined`, whichever side of the floor it is on.
#[tokio::test]
async fn the_record_is_no_longer_than_its_cap_and_vouches_for_nothing_above_its_floor() {
    const LOWEST: Height = 900_001;
    let most = Height::try_from(MOST).unwrap();
    let (storage, user) = wallet_storage().await;
    ensure_tables(&storage).await.unwrap();
    let ours = LOWEST..LOWEST + most + 40;
    let mut chain = MockHeaders::new(ours.clone(), LOWEST + 2_000);
    mine(&storage, user, LOWEST..LOWEST + most, &chain.services).await;
    let bytes = record_bytes(&storage).await;
    assert_eq!(bytes, i64::from(most) * 7 + 1);
    mine(&storage, user, LOWEST + most..ours.end, &chain.services).await;
    assert_eq!(record_bytes(&storage).await, bytes);
    // One below them all takes the place of the highest.
    mine(&storage, user, [LOWEST - 1], &chain.services).await;
    assert_eq!(record_bytes(&storage).await, bytes);
    let kept: Vec<Height> = (LOWEST - 1..LOWEST - 1 + most).collect();
    assert_eq!(unvouched(&storage).await, kept);

    // The first pass looks at as many as the record holds, and the ring vouches
    // for those alone.
    chain.replace(LOWEST + most + 20);
    chain.replace(LOWEST + 3);
    let report = pass(&storage, &chain.services).await;
    assert_eq!(report.moved, [txid(LOWEST + 3)]);
    let left: Vec<Height> = (LOWEST + most - 1..ours.end).collect();
    assert_eq!(unvouched(&storage).await, left);
    let report = pass(&storage, &chain.services).await;
    assert_eq!(report.moved, [txid(LOWEST + most + 20)]);
    assert_eq!(unvouched(&storage).await, Vec::<Height>::new());
}

/// A tip of the ring replaced while the record is full, what it names and a row
/// over its floor all proven on the new chain: that row stands and has no place
/// in the array, and the walk passes over it all the same, down to the row of
/// the old chain.
#[tokio::test]
async fn no_walk_ends_at_a_row_above_the_floor() {
    let (storage, user) = vouched(&[500], 3_000).await;
    let since: Vec<Height> = (1_001..=1_000 + Height::try_from(MOST).unwrap()).collect();
    let proven = [&since[..], &[2_500]].concat();
    let new = replaced(&[500], 3_001, 400, &proven);
    mine(&storage, user, proven.clone(), &new).await;
    assert_eq!(unvouched(&storage).await, since);

    let read = next_pass(&storage, &new).await;
    assert_eq!((read.0, read.3), (Some(0), proven));
    assert_eq!(unvouched(&storage).await, [2_500]);
}

/// With the served pass off, and in a wallet of commands alone, no pass looks:
/// what runs there, the feed's page at use, the close step and the spend
/// gate's reading of a coin, turns no row `mined`, so the record does not grow.
#[tokio::test]
async fn with_the_pass_off_nothing_adds_to_the_record() {
    let (storage, user) = vouched(&[90, 103], 105).await;
    // Received since, tracked by no pass.
    receive(&storage, user, &[104]).await;
    let services = chain_of([90, 103, 104], 106, None);
    let tip = ChainEvent::Tip {
        height: 106,
        hash: header_with_hash(106, &fixture_txid(0xee), 0).hash,
        time: 1,
        header: match decode_envelope(
            serde_json::json!({
                "v": 1, "kind": "tipAge", "seconds": 1,
                "tip": super::tests::event_header(106, &fixture_txid(0xd1), &fixture_txid(0xee)),
            })
            .to_string()
            .as_bytes(),
        ) {
            Ok(ChainEvent::TipAge { tip, .. }) => tip,
            other => panic!("{other:?}"),
        },
    };
    let clock = FixedClock(1_800_000_000);
    for cursor in 1..=3 {
        deliver_chain_event(&storage, &services, &clock, &opts(), cursor, tip.clone())
            .await
            .unwrap();
        crate::refusal_hold::close_ended(&storage, &services, &opts(), 1_800_000_000)
            .await
            .unwrap();
        let creators = [90, 103, 104].map(|height| (txid(height), None));
        read_creators(&storage, &services, &opts(), &creators)
            .await
            .unwrap();
        assert_eq!(mined(&storage).await, [90, 103]);
        assert_eq!(unvouched(&storage).await, Vec::<Height>::new());
    }
}

/// The length of the record as stored.
async fn record_bytes(storage: &StorageSqlx) -> i64 {
    let sql = "SELECT length(value) FROM tracker_meta WHERE key = 'tips_unvouched'";
    let read = sqlx::query_scalar(sql).fetch_one(storage.pool()).await;
    read.unwrap()
}

/// A header service for blocks at mainnet's heights alone.
struct MockHeaders {
    services: MockWalletServices,
}

impl MockHeaders {
    fn new(ours: std::ops::Range<Height>, tip: Height) -> Self {
        let services = MockWalletServices::builder()
            .get_merkle_path_response(super::tests::proof_answer(None))
            .build();
        for height in ours.start - 1..ours.end {
            services.set_header_for_height(header_with_hash(height, &txid(height), 0));
        }
        services.set_tip_header(header_with_hash(tip, &fixture_txid(0xee), 0));
        Self { services }
    }

    fn replace(&mut self, height: Height) {
        let block = header_with_hash(height, &fixture_txid(0xee), 1);
        self.services.set_header_for_height(block);
    }
}
