//! A chain event judges only the rows on the branch it names as replaced
//! (#799): one that arrives after a pass, or the tick itself, proved the
//! payment on the new branch leaves its row exactly as it is.

use super::dead_proof_tests::stored_bytes;
use super::ring_gap_tests::{mined, pass, txid};
use super::tests::{event_header, header_with_hash, opts, path_of, proof_answer};
use super::tests::{proven_coin, wallet_storage, FixedClock};
use super::*;
use crate::test_support::fixture_txid;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::services::BlockHeader;

/// The lowest block replaced, and the tip of the old branch.
const FORK: Height = 102;
const OLD_TIP: Height = 105;
/// The payment's block on the old branch; it is named by it.
const FIRST: Height = 103;

/// The block at `height` of the branch `nonce`, our payment in it when it is
/// at `ours`.
fn block(height: Height, ours: Option<Height>, nonce: u32) -> BlockHeader {
    let ours = ours == Some(height);
    let root = if ours {
        txid(FIRST)
    } else {
        fixture_txid(0xee)
    };
    let nonce = if height < FORK { 0 } else { nonce };
    header_with_hash(height, &root, nonce)
}

/// The header service on the branch `nonce` under `tip`, our payment in the
/// block at `ours`, its proof for whoever asks.
fn branch(tip: Height, ours: Option<Height>, nonce: u32) -> MockWalletServices {
    let path = ours.map(|height| path_of(&txid(FIRST), height));
    let services = MockWalletServices::builder()
        .get_merkle_path_response(proof_answer(path))
        .build();
    for height in 90..=tip {
        services.set_header_for_height(block(height, ours, nonce));
    }
    services.set_tip_header(block(tip, ours, nonce));
    services
}

/// The old branch, our payment in its block at [`FIRST`].
fn old() -> MockWalletServices {
    branch(OLD_TIP, Some(FIRST), 0)
}

/// The event that replaces the blocks from [`FORK`] to [`OLD_TIP`], decoded as
/// the feed's page is.
fn the_event(new_tip: Height) -> ChainEvent {
    let gone: Vec<serde_json::Value> = (FORK..=OLD_TIP)
        .rev()
        .map(|height| {
            let (at, below) = (
                block(height, Some(FIRST), 0),
                block(height - 1, Some(FIRST), 0),
            );
            let mut header = event_header(height, &at.hash, &at.merkle_root);
            header["previousHash"] = below.hash.into();
            header
        })
        .collect();
    let tip = block(new_tip, None, 1);
    let envelope = serde_json::json!({
        "v": 1, "kind": "reorg", "forkHeight": FORK, "depth": gone.len(),
        "deactivatedHeaders": gone, "newTip": event_header(new_tip, &tip.hash, &tip.merkle_root),
    });
    decode_envelope(envelope.to_string().as_bytes()).unwrap()
}

/// The event is delivered over `services`: the rows it moved.
async fn deliver(storage: &StorageSqlx, services: &MockWalletServices) -> Vec<ChainMove> {
    let clock = FixedClock(1_800_000_060);
    let event = the_event(OLD_TIP + 1);
    let delivery = deliver_chain_event(storage, services, &clock, &opts(), 1, event).await;
    delivery.unwrap().moved
}

/// The word, the height and the pending re-ask of our payment.
async fn word(storage: &StorageSqlx) -> (String, Option<Height>, Option<String>) {
    stored_word(storage, &txid(FIRST)).await.unwrap().unwrap()
}

/// The payment is mined again at `again` (in no block yet when none), under
/// `tip`, the pass moves its row, and the event arrives after it, or never:
/// the row after that and after one more pass, the rows the event moved, and
/// the proofs asked for.
async fn pass_then_event(
    again: Option<Height>,
    tip: Height,
    arrives: bool,
) -> (StorageSqlx, [String; 2], usize, usize) {
    let (storage, user) = wallet_storage().await;
    proven_coin(&storage, user, &txid(FIRST), FIRST, 1_000).await;
    for _ in 0..2 {
        pass(&storage, &old()).await;
    }
    assert_eq!(mined(&storage).await, [FIRST]);
    assert_eq!(ring_heights(&storage).await, [OLD_TIP]);

    let new = branch(tip, again, 1);
    pass(&storage, &new).await;
    assert_eq!(mined(&storage).await, Vec::from_iter(again));
    let moved = if arrives {
        deliver(&storage, &new).await.len()
    } else {
        0
    };
    let after_it = stored_bytes(&storage, &txid(FIRST)).await;
    pass(&storage, &new).await;
    let after_the_next = stored_bytes(&storage, &txid(FIRST)).await;
    let asked = new.call_count("get_merkle_path");
    (storage, [after_it, after_the_next], moved, asked)
}

/// The event that arrives after the pass moves no row, and not a byte of ours
/// and no proof request tells the wallet that heard it from one that did not.
async fn the_event_changes_nothing(again: Option<Height>, tip: Height) -> StorageSqlx {
    let (_, unheard, _, asks) = pass_then_event(again, tip, false).await;
    let (storage, heard, moved, asked) = pass_then_event(again, tip, true).await;
    assert_eq!((heard, moved, asked), (unheard, 0, asks), "{again:?}");
    storage
}

#[tokio::test]
async fn an_event_after_the_pass_leaves_a_payment_in_no_new_block_as_it_is() {
    let storage = the_event_changes_nothing(None, 106).await;
    assert_ne!(word(&storage).await.0, "mined");
}

#[tokio::test]
async fn an_event_after_the_pass_leaves_a_payment_mined_again_above_the_old_tip_as_it_is() {
    let storage = the_event_changes_nothing(Some(106), 107).await;
    assert_eq!(word(&storage).await, ("mined".into(), Some(106), None));
}

#[tokio::test]
async fn an_event_after_the_pass_leaves_a_payment_mined_again_at_a_replaced_height_as_it_is() {
    let storage = the_event_changes_nothing(Some(104), 106).await;
    assert_eq!(word(&storage).await, ("mined".into(), Some(104), None));
}

/// Our payment first proven at 104 of the new branch, by one pass over it: the
/// store, that branch, and what the pass reported.
async fn first_proven_on_the_new() -> (StorageSqlx, MockWalletServices, TickReport) {
    let (storage, user) = wallet_storage().await;
    proven_coin(&storage, user, &txid(FIRST), 104, 1_000).await;
    let new = branch(106, Some(104), 1);
    let report = pass(&storage, &new).await;
    (storage, new, report)
}

/// No block of the payment's was replaced and no pass read one again: the
/// tick proved it for the first time, on the new branch at a height the event
/// names, one pass before that event arrived.
#[tokio::test]
async fn an_event_after_the_tick_first_proved_the_payment_leaves_it_mined() {
    let (storage, new, report) = first_proven_on_the_new().await;
    assert_eq!(report.adopted_mined, [txid(FIRST)]);
    let was = stored_bytes(&storage, &txid(FIRST)).await;

    assert_eq!(deliver(&storage, &new).await.len(), 0);
    assert_eq!(stored_bytes(&storage, &txid(FIRST)).await, was);
}

/// A row that keeps an earlier event is still being judged, on the new branch:
/// the late one joins it, and the proof is checked against our header, never
/// against the old block at its height.
#[tokio::test]
async fn an_event_does_not_check_a_marked_row_of_the_new_branch_against_the_old_block() {
    let (storage, new, _) = first_proven_on_the_new().await;
    let fork = serde_json::json!({
        "v": 1, "kind": "fork", "height": 104, "depth": 1,
        "competingTips": [
            event_header(104, &fixture_txid(0xd1), &txid(FIRST)),
            event_header(104, &fixture_txid(0xd2), &fixture_txid(0xee)),
        ],
    });
    sqlx::query("UPDATE tracker_states SET chain = ?, reask = 'fork@104'")
        .bind(serde_json::json!([fork.to_string()]).to_string())
        .write_on(&storage)
        .await
        .unwrap();
    deliver(&storage, &new).await;
    let (word, height, _) = word(&storage).await;
    assert_eq!((word.as_str(), height), ("mined", Some(104)));
}

/// The control: a row on the branch the event names leaves `mined` by it, its
/// re-ask naming the word's own height (bsv-tracker #111), not the fork's.
#[tokio::test]
async fn an_event_moves_the_row_on_the_branch_it_replaces() {
    let (storage, user) = wallet_storage().await;
    proven_coin(&storage, user, &txid(FIRST), FIRST, 1_000).await;
    pass(&storage, &old()).await;
    let moved = deliver(&storage, &branch(106, Some(104), 1)).await;
    assert_eq!(moved.len(), 1);
    let stale = ("stale".into(), None, Some(format!("reorg@{FIRST}")));
    assert_eq!(word(&storage).await, stale);
}
