//! The edges of the hold of road `beaten`: our own payment's proof, a block
//! replaced after the hold ended, what is listed and at how many satoshis,
//! what was beaten before the first open, and the seconds a spend waits.
//! Real SQLite and mock services; the one silent header service is a loopback
//! port of the test's own, behind the sealed network.

use super::{
    balance, beaten, first_open, let_go, open_holds, release_of, storage_for, Family, Shape,
    BEATEN_AT,
};
use crate::spend_gate::tests::opts;
use crate::store::refusal_hold::beaten::sums;
use crate::store::refusal_hold::beside::Beside;
use crate::test_support::coins::mined_coin;
use crate::test_support::{p2pkh, raw_tx, txid_of};
use crate::tracker_host::tests::header_with_hash;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::StorageSqlx;

/// `(road, how it ended)` of the hold of `txid`.
async fn hold_of(storage: &StorageSqlx, txid: &str) -> (String, Option<String>) {
    sqlx::query_as("SELECT road, ended_by FROM refusal_holds WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// The satoshis the open holds of beaten payments keep.
async fn held_sats(storage: &StorageSqlx) -> u64 {
    sums(storage.pool()).await.unwrap().beaten.1
}

/// `word` on the transaction `txid`, `request` on its request.
async fn set_words(family: &Family, txid: &str, word: &str, request: &str) {
    for (sql, word) in [
        ("UPDATE transactions SET status = ? WHERE txid = ?", word),
        (
            "UPDATE proven_tx_reqs SET status = ? WHERE txid = ?",
            request,
        ),
    ] {
        super::write(&family.storage, sql, &[word, txid]).await;
    }
}

/// The close step a spending command runs, at `SPEND_DEPTH` 2.
async fn before_a_spend(family: &Family, services: &MockWalletServices) {
    crate::spend_gate::heal_before_spend(&family.storage, services, &opts(2, true).tick()).await;
}

/// The outside coin of `family`'s child spent by a payment of ours of its
/// own, whose bytes name it: that payment's txid.
async fn spent_elsewhere(family: &Family, seed: u8) -> String {
    let (coin, id) = &family.outside;
    let raw = raw_tx(&[(coin, 0)], &[(600, p2pkh([seed; 20]))]);
    let basket: i64 = sqlx::query_scalar("SELECT basket_id FROM outputs WHERE output_id = ?")
        .bind(id)
        .fetch_one(family.storage.pool())
        .await
        .unwrap();
    super::super::payment(&family.storage, (family.user, basket), &raw, true, &[*id]).await;
    txid_of(&raw)
}

/// Our payment is mined after all, its competitor's block replaced, while the
/// payment built on it still reads `failed`: that one can be mined too. A road
/// had opened its other coin; the hold's end locks it by the child again, and
/// the re-check, due at once, is what gives it back.
#[tokio::test]
async fn our_own_proof_locks_again_what_a_failed_child_spends() {
    let family = beaten(Shape::Ours).await;
    let short = family.services(BEATEN_AT, false);
    family.pass(&short, 2, 0).await;
    family.open_the_columns().await;
    let outside = family.outside.1;
    assert!(family.open(outside).await, "a road opened the coin");

    let replaced = family.services(BEATEN_AT + 60, true);
    set_words(&family, &family.parent, "completed", "completed").await;
    // The library marks the inputs of a payment it proves.
    super::write(
        &family.storage,
        "UPDATE outputs SET spendable = 0, spent_by = \
         (SELECT transaction_id FROM transactions WHERE txid = ?1) WHERE txid IN (?2, ?3)",
        &[&family.parent, &family.coins[0].0, &family.coins[1].0],
    )
    .await;
    family.close(&replaced).await;
    let ended = ("beaten".to_string(), Some("proof".to_string()));
    assert_eq!(hold_of(&family.storage, &family.parent).await, ended);
    assert_eq!(family.words(&family.child).await.0, "failed");
    let offered = family.offered_at(&replaced, 2).await;
    assert!(!offered.contains(&outside), "the child's coin: {offered:?}");

    crate::broadcast_reconcile::run_sweep(&family.storage, &replaced, true, 30)
        .await
        .unwrap();
    let offered = family.offered_at(&replaced, 2).await;
    assert!(
        offered.contains(&outside),
        "the re-check frees it: {offered:?}"
    );
}

/// A spending command ended the hold, with no pass and no feed before or
/// after it: the ring of tips has learnt the tip it ended on, and the next
/// close step, a spending command's own among them, finds the block gone.
#[tokio::test]
async fn a_hold_a_spending_command_ended_opens_again_when_the_block_is_replaced() {
    for by_a_spend in [false, true] {
        let family = beaten(Shape::Ours).await;
        let deep = family.services(BEATEN_AT + 1, false);
        before_a_spend(&family, &deep).await;
        assert_eq!(open_holds(&family.storage).await, 0);
        let tips: Option<String> =
            sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = 'tips'")
                .fetch_optional(family.storage.pool())
                .await
                .unwrap();
        let tip = format!("[{},", BEATEN_AT + 1);
        assert!(tips.clone().unwrap_or_default().contains(&tip), "{tips:?}");

        let replaced = family.services(BEATEN_AT + 60, true);
        if by_a_spend {
            before_a_spend(&family, &replaced).await;
        } else {
            family.close(&replaced).await;
        }
        assert_eq!(open_holds(&family.storage).await, 1, "spend {by_a_spend}");
        assert_eq!(family.offered_at(&deep, 2).await, Vec::<i64>::new());
    }
}

/// The block is replaced by another with the same root: the hold stays ended
/// and the row takes the new block's hash, so that the word that this block is
/// gone too opens it again.
#[tokio::test]
async fn a_block_replaced_by_one_of_the_same_root_is_known_by_its_new_hash() {
    let (family, _) = let_go(Shape::Ours).await;
    let again = family.services(BEATEN_AT + 2, false);
    let new = header_with_hash(BEATEN_AT, &family.competitor, 9);
    again.set_header_for_height(new.clone());
    family.close(&again).await;
    assert_eq!(open_holds(&family.storage).await, 0, "the same root stands");

    let envelope = serde_json::json!({ "v": 1, "kind": "invalidated", "blockHash": new.hash });
    let event = bsv_tracker::decode_envelope(&serde_json::to_vec(&envelope).unwrap()).unwrap();
    let (tick, clock) = (opts(2, true).tick(), super::clock(1));
    crate::tracker_host::deliver_chain_event(&family.storage, &again, &clock, &tick, 7, event)
        .await
        .unwrap();
    assert_eq!(
        open_holds(&family.storage).await,
        1,
        "the new block is gone"
    );
}

/// How long an ended hold is looked at: while its competitor's block is one
/// of the last twelve (the ring's length) a replaced one opens it again; found
/// standing under twelve more, it is settled and no header is asked for.
#[tokio::test]
async fn an_ended_hold_is_watched_while_a_reorganisation_can_reach_it() {
    for (over, watched) in [(11, true), (12, false)] {
        let (family, _) = let_go(Shape::Ours).await;
        family
            .close(&family.services(BEATEN_AT + over, false))
            .await;
        family.close(&family.services(BEATEN_AT + 60, true)).await;
        let open = usize::from(watched);
        assert_eq!(open_holds(&family.storage).await, open, "{over} over it");
    }
}

/// A coin listed at 0, a standing payment outside the family having spent it,
/// counts again once that payment fails: in the held sum while the hold is
/// open, in the balance after it.
#[tokio::test]
async fn a_coin_listed_at_nothing_counts_again_when_its_other_spender_fails() {
    let family = beaten(Shape::Ours).await;
    let other = spent_elsewhere(&family, 0x44).await;
    let short = family.services(BEATEN_AT, false);
    family.close(&short).await;
    assert_eq!(held_sats(&family.storage).await, 6_000, "the coin is spent");

    set_words(&family, &other, "failed", "invalid").await;
    family.open_the_columns().await;
    family.close(&short).await;
    assert_eq!(held_sats(&family.storage).await, 13_000);
    let before = balance(&family.storage).await;
    family.close(&family.services(BEATEN_AT + 1, false)).await;
    assert_eq!(open_holds(&family.storage).await, 0);
    assert_eq!(balance(&family.storage).await, before + 13_000);
}

/// Ruling G. A refused payment's hold open when this version first opens the
/// store, its payment beaten before that: its road and the coins it lists are
/// the ones it had, and what was built on the payment is not held.
#[tokio::test]
async fn a_refused_payment_beaten_before_the_first_open_keeps_its_hold_as_it_was() {
    let identity = "02".to_string() + &"ab".repeat(32);
    let (storage, user, basket) = storage_for(&identity).await;
    let at = (user, basket);
    let family = Family::beside(&storage, at, Shape::Ours, (0xa1, 0), BEATEN_AT).await;
    crate::test_support::holds::hold_open(&storage, &family.parent).await;
    let listed = || async {
        let coins: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT source_txid, vout, satoshis FROM refusal_hold_inputs ORDER BY source_txid",
        )
        .fetch_all(storage.pool())
        .await
        .unwrap();
        coins
    };
    let before = listed().await;
    assert_eq!(before.len(), 2, "{before:?}");
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    first_open(&storage).await;

    let short = family.services(BEATEN_AT, false);
    for minutes in 0..3 {
        family.pass(&short, 2, minutes).await;
        let hold = hold_of(&storage, &family.parent).await;
        assert_eq!(hold, ("daemon".to_string(), None));
        assert_eq!(listed().await, before);
        assert_eq!(family.offered_at(&short, 2).await, vec![family.outside.1]);
    }
    family
        .pass(&family.services(BEATEN_AT + 1, false), 2, 4)
        .await;
    let ended = ("daemon".to_string(), Some("competitor".to_string()));
    assert_eq!(hold_of(&storage, &family.parent).await, ended);
}

/// A store only a beta build could leave: a
/// hold the upgrade pass opened (road `upgrade`), its payment recorded beaten
/// (`failed`, its request `doubleSpend`) before this version first opened
/// the store, so the first open wrote it down as beaten before and left the
/// hold as it stood. The family and the store's identity.
async fn upgrade_hold_beaten_before() -> Family {
    let identity = "02".to_string() + &"ab".repeat(32);
    let (storage, user, basket) = storage_for(&identity).await;
    let family = Family::beside(&storage, (user, basket), Shape::Ours, (0xa1, 0), BEATEN_AT).await;
    let now = chrono::Utc::now().timestamp();
    let (road, reason) = (
        crate::refusal_hold::Road::Upgrade,
        crate::refusal_hold::UPGRADE_REASON,
    );
    let opened = crate::refusal_hold::open(&storage, &family.parent, road, reason, now).await;
    assert!(opened.unwrap().is_some(), "the upgrade pass's hold");
    // A broadcaster never answered its post: nothing offers a failed payment
    // again, so that silence must not keep the hold.
    let silent = [("Bitails", crate::test_support::posts::Said::Faulted)];
    crate::test_support::posts::posted(&storage, &family.parent, now - 1_200, &silent).await;
    family.beaten_by_the_library().await;
    family.open_the_columns().await;
    first_open(&storage).await;
    let written_down: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM refusal_hold_meta WHERE key = ?")
            .bind(format!("beaten_before:{}", family.parent))
            .fetch_one(storage.pool())
            .await
            .unwrap();
    assert_eq!(written_down, 1, "beaten before the first open");
    let words = family.words(&family.parent).await;
    assert_eq!(words, ("failed".to_string(), "doubleSpend".to_string()));
    let open = ("upgrade".to_string(), None);
    assert_eq!(hold_of(&storage, &family.parent).await, open);
    family
}

/// That hold was judged by nothing: `failed` alone says
/// nothing for the road `upgrade`, so the close step left it, no ask for its
/// competitor's proof was ever made, and `release-held` answered
/// `not_answered` for ever. Recorded beaten, it is judged as any other
/// road's hold: `below_depth` while the competitor's proof stands short of
/// the depth, and ended `competitor` at the depth.
#[tokio::test]
async fn an_upgrade_hold_recorded_beaten_ends_with_its_competitor_at_the_depth() {
    use crate::refusal_hold::release::{Refusal, Verdict};
    let family = upgrade_hold_beaten_before().await;
    let storage = &family.storage;
    let short = family.services(BEATEN_AT, false);
    for minutes in 0..3 {
        family.pass(&short, 2, minutes).await;
        let open = ("upgrade".to_string(), None);
        assert_eq!(hold_of(storage, &family.parent).await, open);
    }
    let now = chrono::Utc::now().timestamp();
    let said = release_of(&family, &family.parent, &short, now + 180).await;
    let below = Refusal::BelowDepth(family.parent.clone());
    assert_eq!(said, Verdict::Refused(below));

    family
        .pass(&family.services(BEATEN_AT + 1, false), 2, 4)
        .await;
    let ended = ("upgrade".to_string(), Some("competitor".to_string()));
    assert_eq!(hold_of(storage, &family.parent).await, ended);
}

/// The same hold where no proof of the competitor is found: an ask is made
/// for it now, so once one was answered with none the release is the
/// operator's, and the hold ends `operator`. Its own proof ends it too, as
/// it ends any hold.
#[tokio::test]
async fn an_upgrade_hold_recorded_beaten_ends_by_the_operator_or_by_its_proof() {
    use crate::refusal_hold::release::Verdict;
    let family = upgrade_hold_beaten_before().await;
    family.forget_the_proof().await;
    let gone = family.services_with(
        BEATEN_AT + 60,
        true,
        crate::tracker_host::tests::proof_answer(None),
    );
    let now = chrono::Utc::now().timestamp();
    let verdict = release_of(&family, &family.parent, &gone, now).await;
    assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
    let ended = ("upgrade".to_string(), Some("operator".to_string()));
    assert_eq!(hold_of(&family.storage, &family.parent).await, ended);

    let family = upgrade_hold_beaten_before().await;
    set_words(&family, &family.parent, "completed", "completed").await;
    family.pass(&gone_of(&family), 2, 0).await;
    let ended = ("upgrade".to_string(), Some("proof".to_string()));
    assert_eq!(hold_of(&family.storage, &family.parent).await, ended);
}

/// Services that find no proof of anything, for `family`'s headers.
fn gone_of(family: &Family) -> MockWalletServices {
    let none = crate::tracker_host::tests::proof_answer(None);
    family.services_with(BEATEN_AT + 60, true, none)
}

/// A header service that takes the connection and never answers: the round
/// before a spend gives up after its seconds and the hold stands.
#[tokio::test]
async fn the_round_before_a_spend_gives_up_after_its_seconds() {
    let family = beaten(Shape::Ours).await;
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    let taken = tokio::spawn(async move {
        let mut kept = Vec::new();
        while let Ok((socket, _)) = silent.accept().await {
            kept.push(socket);
        }
    });
    let services = crate::test_support::mock_services(&url);
    let (markers, _guard) = crate::test_support::Markers::capture();
    let tick = opts(2, true).tick();
    let bound = crate::refusal_hold::beaten::BEFORE_SPEND;
    let began = std::time::Instant::now();
    let round = crate::spend_gate::heal_before_spend(&family.storage, &services, &tick);
    let ended = tokio::time::timeout(bound * 2, round).await;
    let took = began.elapsed();
    taken.abort();
    assert!(ended.is_ok(), "still waiting after {took:?}");
    assert!(took >= bound, "a silent service was waited for: {took:?}");
    assert_eq!(markers.named("beaten_round_cut_short").len(), 1);
    assert_eq!(open_holds(&family.storage).await, 1);
}

/// A payment built on the beaten one after its hold opened: the next close
/// step lists the coin it spends, whatever that coin's column reads.
#[tokio::test]
async fn a_child_built_after_the_hold_opened_is_listed_at_the_next_close_step() {
    let family = beaten(Shape::Ours).await;
    let short = family.services(BEATEN_AT, false);
    family.close(&short).await;
    let (change, basket): (i64, i64) =
        sqlx::query_as("SELECT output_id, basket_id FROM outputs WHERE txid = ?")
            .bind(&family.child)
            .fetch_one(family.storage.pool())
            .await
            .unwrap();
    let at = (family.user, basket);
    let (coin, id) = mined_coin(&family.storage, at, 0x61, 8_000, 904).await;
    short.set_header_for_height(super::super::header(904, &coin, 0));
    let raw = raw_tx(&[(&family.child, 0), (&coin, 0)], &[(700, p2pkh([4; 20]))]);
    super::super::payment(&family.storage, at, &raw, true, &[change, id]).await;
    set_words(&family, &txid_of(&raw), "failed", "invalid").await;
    super::write(
        &family.storage,
        "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE txid = ?",
        &[&coin],
    )
    .await;
    family.close(&short).await;
    let kept = Beside::read(family.storage.pool()).await.unwrap();
    assert!(kept.keeps(&coin, 0), "{kept:?}");
    assert_eq!(held_sats(&family.storage).await, 13_000 + 8_000);
    assert_eq!(family.offered_at(&short, 2).await, Vec::<i64>::new());
}

/// `release-held` of a refused payment that shares a coin with a beaten
/// payment's hold is refused `below_depth`, naming that payment.
#[tokio::test]
async fn release_held_is_refused_while_a_beaten_hold_keeps_a_coin_of_the_payment() {
    use crate::refusal_hold::release::{Refusal, Verdict};
    let family = beaten(Shape::Ours).await;
    let refused = spent_elsewhere(&family, 0x45).await;
    set_words(&family, &refused, "sending", "unsent").await;
    crate::test_support::holds::hold_open(&family.storage, &refused).await;
    let short = family.held_short().await;
    let now = chrono::Utc::now().timestamp();
    let verdict = release_of(&family, &refused, &short, now).await;
    let expected = Refusal::BelowDepth(family.parent.clone());
    assert_eq!(expected.code(), "below_depth");
    assert_eq!(verdict, Verdict::Refused(expected));
    assert_eq!(hold_of(&family.storage, &refused).await.1, None);
}

/// Every row and table of the store a read could have written.
async fn everything(storage: &StorageSqlx) -> String {
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .fetch_all(storage.pool())
            .await
            .unwrap();
    let holds: Vec<(String, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT txid, held_inputs, held_satoshis, ended_at FROM refusal_holds ORDER BY txid",
    )
    .fetch_all(storage.pool())
    .await
    .unwrap();
    format!("{tables:?} {holds:?}")
}

/// A payment recorded beaten whose hold no writer has opened yet: a reader
/// leaves the same coins out, at the same satoshis, as the open that follows,
/// lists it, and writes nothing.
#[tokio::test]
async fn a_reader_leaves_out_what_the_next_writer_will_hold() {
    let family = beaten(Shape::Ours).await;
    let storage = &family.storage;
    let before = everything(storage).await;
    let read = (sums(storage.pool()).await.unwrap(), balance(storage).await);
    assert_eq!(read.0.beaten, (1, 13_000), "{read:?}");
    let listed = crate::store::refusal_hold::beside::listed_holds(storage.pool(), 1).await;
    assert_eq!(listed.unwrap()[0].txid, family.parent);
    assert_eq!(everything(storage).await, before, "the read wrote");
    assert_eq!(open_holds(storage).await, 0);

    family.close(&family.services(BEATEN_AT, false)).await;
    assert_eq!(open_holds(storage).await, 1);
    let held = (sums(storage.pool()).await.unwrap(), balance(storage).await);
    assert_eq!(held, read);
}
