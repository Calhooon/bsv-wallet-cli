//! Every pass that has a tip looks at the heights the ring does not vouch for
//! and writes the ring, with the chain-event feed or without it (#809).

use super::ring_gap_tests::{chain_of, next_pass, pass, txid};
use super::tests::{header_with_hash, wallet_storage};
use super::unvouched_tests::{receive, unvouched, vouched};
use super::*;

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
/// block that is not the tip, and none under a tip that did not move.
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
}
