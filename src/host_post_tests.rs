//! The one function that posts, over a real store and mock broadcasters: what
//! the wallet library's record holds after each way a post can go, and what
//! the library's `fail_abandoned` then does.

use bsv_sdk::transaction::Beef;
use bsv_wallet_toolbox::services::mock::{
    error_post_beef_result, success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};

use crate::host_post::{post, NotPosted};
use crate::test_support::fixture_txid;
use crate::test_support::posts::{
    after_fail_abandoned, record, stands_on_record, waits_with_a_coin,
};
use crate::tracker_host::tests::{insert_tx, opts, wallet_storage, FixedClock};

/// A payment of ours never sent, its coin reserved, and its bundle.
async fn waiting() -> (StorageSqlx, String, Vec<u8>) {
    let (storage, user) = wallet_storage().await;
    let txid = fixture_txid(0x51);
    insert_tx(&storage, user, &txid, "unprocessed").await;
    waits_with_a_coin(&storage, &txid).await;
    let mut beef = Beef::new();
    let raw = crate::test_support::fixture_raw(&txid);
    beef.merge_raw_tx(raw, None).unwrap();
    (storage, txid, beef.to_binary().unwrap())
}

/// The control: with no post on record the pass ends the action and its coin
/// is free again, so what holds the ones below is the record.
#[tokio::test]
async fn an_action_never_posted_is_ended_by_age_and_frees_its_coin() {
    let (storage, txid, _) = waiting().await;
    let after = after_fail_abandoned(&storage, &txid).await;
    assert_eq!(after, ("failed".to_string(), false));
}

#[tokio::test]
async fn a_post_taken_or_in_doubt_stands_on_the_record() {
    for taken in [true, false] {
        let (storage, txid, beef) = waiting().await;
        let answer = if taken {
            success_post_beef_result("Arcade", &[&txid])
        } else {
            error_post_beef_result("Arcade", "503 Service Unavailable")
        };
        let services = MockWalletServices::builder()
            .post_beef_response(MockResponse::Success(vec![answer]))
            .build();
        let posted = post(&storage, &services, &beef, &txid).await.unwrap();
        assert!(posted.unrecorded.is_none());
        assert_eq!(posted.words.len(), 1);
        stands_on_record(&storage, &txid, "Arcade").await;
    }
}

/// A post that errs may have left: the start stands with no report.
#[tokio::test]
async fn a_post_that_errs_holds_the_payment() {
    let (storage, txid, beef) = waiting().await;
    let services = MockWalletServices::builder()
        .post_beef_network_error("cut off")
        .build();
    let erred = post(&storage, &services, &beef, &txid).await.unwrap_err();
    assert!(matches!(erred, NotPosted::NoAnswer(_)), "{erred}");
    let record = record(&storage, &txid).await;
    assert!(record.written_as_leaving && record.unreported, "{record:?}");
    let after = after_fail_abandoned(&storage, &txid).await;
    assert_eq!(after, ("unprocessed".to_string(), true));
}

/// Nothing leaves for a payment that has ended, nor with no start written.
#[tokio::test]
async fn no_start_sends_nothing() {
    let (storage, txid, beef) = waiting().await;
    let services = MockWalletServices::new();
    let unread = post(&storage, &services, b"no bundle", &txid).await;
    assert!(matches!(unread, Err(NotPosted::NotStarted(_))));
    sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
        .bind(&txid)
        .write_on(&storage)
        .await
        .unwrap();
    match post(&storage, &services, &beef, &txid).await {
        Err(NotPosted::Ended { txid: ended }) => assert_eq!(ended, txid),
        other => panic!("{other:?}"),
    }
    assert_eq!(services.call_count("post_beef"), 0);
}

/// The announce of a payment whose lock time has come: a broadcaster called
/// it not final, the pass hands it over again at its time.
#[tokio::test]
async fn the_announce_at_the_lock_time_is_on_the_librarys_record() {
    use crate::tracker_host::{heard, tick, Keep, Reannounce};
    use bsv_tracker::{Hint, HintStatus};
    let lock = 2_000_000_000;
    // Taken, then once more called not final; then ended before its time.
    for (answer, ended) in [("taken", false), ("not final", false), ("taken", true)] {
        let (storage, txid, beef) = waiting().await;
        let words = match answer {
            "taken" => success_post_beef_result("Arcade", &[&txid]),
            _ => error_post_beef_result("Arcade", "476 non-final"),
        };
        let services = MockWalletServices::builder()
            .post_beef_response(MockResponse::Success(vec![words]))
            .build();
        let again = Reannounce {
            beef,
            at: lock,
            on_accept: None,
        };
        let said = HintStatus::Rejected {
            reason: "476 non-final".to_string(),
        };
        let hint = Hint::new("Arcade|rejected".to_string(), said, lock - 3600);
        let (before, at) = (FixedClock(lock - 3600), FixedClock(lock));
        let keep = Keep::Reannounce(again);
        heard(&storage, &before, &opts(), &txid, hint, Some(lock), keep)
            .await
            .unwrap();
        if ended {
            sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
                .bind(&txid)
                .write_on(&storage)
                .await
                .unwrap();
        }
        let report = tick(&storage, &services, &at, &opts()).await.unwrap();
        assert_eq!(services.call_count("post_beef"), usize::from(!ended));
        if ended {
            assert!(report.reannounced.is_empty());
            assert!(report.faults[0].contains("nothing posted"), "{report:?}");
        } else {
            assert!(report.faults.is_empty(), "{report:?}");
            stands_on_record(&storage, &txid, "Arcade").await;
        }
    }
}
