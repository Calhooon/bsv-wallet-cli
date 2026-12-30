//! The holds once the library's purge has run over records older than its age
//! (#877): each keeps the word and the names it stood on.

use bsv_wallet_toolbox::StorageSqlx;

use super::{close_at_tip, ended, held, held_outpoints, payment, set_req, set_tx, NOW};
use crate::refusal_hold::{end, open, open_holds, EndedBy, OpenHold, Road};
use crate::store::refusal_hold::{beaten::subject, payment_words};
use crate::test_support::{fixture_txid, holds, purge::purged};
use crate::tracker_host::tests::wallet_storage;

/// What a hold is read by: the open ones with their payments' words, their
/// coins, then of each payment its words, the coins its bytes spend and the
/// competitors named on it.
type Read = (Vec<OpenHold>, Vec<(String, u32)>, Vec<String>);

async fn read(storage: &StorageSqlx, payments: &[&String]) -> Read {
    let mut of_each = Vec::new();
    for txid in payments {
        let words = payment_words(storage.pool(), txid).await.unwrap();
        let subject = subject(storage.pool(), txid).await.unwrap();
        of_each.push(format!("{words:?} {subject:?}"));
    }
    let open = open_holds(storage.pool()).await.unwrap();
    let coins = held_outpoints(storage.pool()).await.unwrap();
    (open, coins, of_each)
}

/// A payment another beat, one refused and one the operator released, each
/// ended: every read of their holds is after the purge what it was, and the
/// beaten one's hold ends with its competitor at the depth.
#[tokio::test]
async fn after_a_purge_each_hold_reads_as_it_did_and_ends_as_it_would() {
    let (storage, _) = wallet_storage().await;
    let lost = payment(&storage, 0x71, "sending", "unsent", 1_500).await;
    held(&storage, &lost).await;
    let source = fixture_txid(0x71 + 100);
    let competitor = holds::beaten(&storage, &lost, &[(&source, 0)], 900).await;
    let refused = payment(&storage, 0x72, "failed", "invalid", 1_200).await;
    let opened = open(&storage, &refused, Road::Upgrade, "an upgrade row", NOW).await;
    assert!(opened.unwrap().is_some());
    let released = payment(&storage, 0x73, "sending", "unsent", 900).await;
    held(&storage, &released).await;
    set_tx(&storage, &released, "failed").await;
    set_req(&storage, &released, "failed").await;
    let by_hand = end(&storage, &released, EndedBy::Operator, NOW).await;
    assert!(by_hand.unwrap());
    // A mined payment, for the purge to clear.
    let mined = payment(&storage, 0x74, "completed", "invalid", 100).await;

    let payments = [&lost, &refused, &released];
    let before = read(&storage, &payments).await;
    assert_eq!(before.0.len(), 2);
    assert!(before.2[0].contains(&competitor), "{:?}", before.2);
    assert!(purged(&storage).await > 0);
    let gone = payment_words(storage.pool(), &mined).await.unwrap();
    assert!(!format!("{gone:?}").contains("invalid"), "purged: {gone:?}");
    assert_eq!(read(&storage, &payments).await, before);

    let short = close_at_tip(&storage, &competitor, 900).await;
    assert!(short.ended.is_empty(), "one block, depth 2: {short:?}");
    let deep = close_at_tip(&storage, &competitor, 901).await;
    assert_eq!(deep.ended, [(lost.clone(), EndedBy::Competitor)]);
    let (_, by) = ended(&storage, &lost).await;
    assert_eq!(by.as_deref(), Some("competitor"));
}
