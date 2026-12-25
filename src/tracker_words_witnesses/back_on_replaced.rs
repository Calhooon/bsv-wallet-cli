//! `reconcile-outputs --execute` after a competitor's block is replaced
//! (#755): the hold that competitor's proof ended is open again before
//! phase (c) asks about the coin the competitor took, and where the round
//! that opens it read no header, the ended hold's own record keeps the coin
//! off while its block is watched.
//!
//! Real SQLite, real bytes and the toolbox's mock services; nothing reaches
//! the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;

use super::cleanup_beaten::{beaten_hold, tick, Beaten};
use super::cleanup_depth::BEATEN_AT;
use crate::commands::cleanup_abandoned::InputSpend;
use crate::commands::reconcile_outputs::reconcile_after_close;
use crate::store::back_on::{HELD, WATCHED};

/// Every provider lists every coin unspent.
async fn unspent(_source: String, _vout: u32) -> InputSpend {
    InputSpend::Unspent
}

/// `cleanup-abandoned` ended a beaten payment at the depth and gave up the
/// coin its competitor took: off, no spender, the hold ended and its block
/// watched. The store, and that coin's transaction and row.
async fn ended_at_the_depth() -> (Beaten, String, i64) {
    let b = Beaten::new(false).await;
    b.cleanup(&b.services(BEATEN_AT + 1, false), true).await;
    let (txid, taken) = b.coins[0].clone();
    assert_eq!(super::output_state(&b.storage, taken).await, (0, None));
    assert_eq!(b.hold().await, Some(beaten_hold(Some("competitor"))));
    (b, txid, taken)
}

/// The command with `--execute` on `chain`, every provider listing every
/// coin unspent: the coin the competitor took is not asked about and stays
/// off, named with `why`.
async fn stays_off(b: &Beaten, chain: &MockWalletServices, (txid, taken): (&str, i64), why: &str) {
    let report = reconcile_after_close(&b.storage, chain, &tick(), true, 10, unspent)
        .await
        .unwrap();
    assert_eq!(super::output_state(&b.storage, taken).await, (0, None));
    assert!(report.turned_on.is_empty(), "{:?}", report.turned_on);
    assert_eq!(report.left_off, [(format!("{txid}.0"), why.to_string())]);
    assert_eq!(report.back_on_checked, 0, "not asked about");
}

/// The competitor's block is replaced and every provider lists the coin it
/// took unspent. The command's round of the close step opens the hold again
/// before phase (c) asks, so the coin is not asked about and stays off. A
/// dry run runs no round and writes nothing.
#[tokio::test]
async fn a_coin_a_replaced_competitor_took_stays_off_under_its_hold_opened_again() {
    let (b, txid, taken) = ended_at_the_depth().await;
    let replaced = b.services(BEATEN_AT + 60, true);
    let dry = reconcile_after_close(&b.storage, &replaced, &tick(), false, 10, unspent).await;
    assert!(!dry.unwrap().applied);
    assert_eq!(b.hold().await, Some(beaten_hold(Some("competitor"))));

    stays_off(&b, &replaced, (&txid, taken), HELD).await;
    assert_eq!(b.hold().await, Some(beaten_hold(None)), "open again");
}

/// The same replaced block, and the header service does not answer the
/// command's round of the close step (a round its bound cuts short leaves
/// the same): no hold is opened again. The ended hold still lists the coin
/// and its block is still watched, and that record alone keeps the coin off,
/// unasked and named. When the header service answers, the round opens the
/// hold again.
#[tokio::test]
async fn a_coin_a_watched_hold_lists_stays_off_when_the_round_reads_no_header() {
    let (b, txid, taken) = ended_at_the_depth().await;
    let silent = b.services(BEATEN_AT + 60, true);
    silent.set_tip_unavailable();
    stays_off(&b, &silent, (&txid, taken), WATCHED).await;
    let ended = Some(beaten_hold(Some("competitor")));
    assert_eq!(b.hold().await, ended, "nothing opened the hold again");

    let replaced = b.services(BEATEN_AT + 60, true);
    stays_off(&b, &replaced, (&txid, taken), HELD).await;
}
