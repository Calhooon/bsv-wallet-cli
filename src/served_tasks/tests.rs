//! The turn, and what a caller that has none leaves undone; two processes
//! that meet are `tests/one_turn.rs`'s.

use super::*;
use crate::test_support::Markers;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::Error;

/// One holder at a time for one store, by whatever name it is opened; the
/// turn is free once the holder drops it.
#[test]
fn one_caller_holds_a_stores_turn() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("wallet.db");
    std::fs::write(&db, "").unwrap();
    let linked = dir.path().join("linked.db");
    std::os::unix::fs::symlink(&db, &linked).unwrap();
    let other = dir.path().join("other.db");
    std::fs::write(&other, "").unwrap();
    let take = |path: &std::path::Path| take_turn(path.to_str().unwrap()).unwrap();

    let held = take(&db).expect("free");
    assert!(take(&db).is_none());
    assert!(take(&linked).is_none(), "the same store");
    assert!(take(&other).is_some(), "another wallet's");
    drop(held);
    assert!(take(&linked).is_some());
}

/// While another holds the turn the tasks ask nothing and write nothing, and
/// say so; the next pass does what this one did not.
#[tokio::test]
async fn a_pass_whose_turn_is_taken_runs_no_task() {
    let (markers, _capture) = Markers::capture();
    let (storage, _, _) = crate::test_support::coins::storage_for(&"02".repeat(33)).await;
    let storage = Arc::new(storage);
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("wallet.db");
    std::fs::write(&db, "").unwrap();
    let db = db.to_str().unwrap();
    let services = Arc::new(MockWalletServices::new());
    let mut tasks = ServedTasks::new(db, storage.clone(), services.clone());
    let seen = || async { storage.load_header_tracker_state().await.unwrap() };

    let turn = take_turn(db).unwrap().expect("free");
    let at = Instant::now();
    tasks.run(Some((900, "aa")), at, Instant::now).await;
    assert_eq!(services.total_calls(), 0);
    assert!(seen().await.is_none(), "nothing was looked at");
    assert_eq!(markers.named("served_tasks_turn_taken").len(), 1);

    drop(turn);
    tasks.run(Some((900, "aa")), at, Instant::now).await;
    assert_eq!(seen().await.unwrap().last, Some((900, "aa".to_string())));
}

/// A task that fails, or panics, is logged by its name and ends no pass.
#[tokio::test]
async fn a_task_that_fails_or_panics_is_logged() {
    let (markers, _capture) = Markers::capture();
    ran("well", async { Ok(TaskResult::new()) }).await;
    ran("errs", async {
        let mut told = TaskResult::new();
        told.add_error("one".to_string());
        told.add_error("two".to_string());
        Ok(told)
    })
    .await;
    ran("fails", async { Err(Error::Internal("no".to_string())) }).await;
    ran("panics", async { panic!("planted") }).await;
    let told = markers.named("served_task_fault");
    let told: Vec<_> = told
        .iter()
        .map(|line| (line.fields["task"].as_str(), line.fields["fault"].as_str()))
        .collect();
    assert_eq!(told.len(), 3, "{told:?}");
    assert_eq!(told[0], ("errs", "one; two"));
    assert_eq!(told[1].0, "fails");
    assert_eq!(told[2], ("panics", "it panicked"));
}

/// A pass that ran longer than the pace, and the next at its heels, as the
/// loop makes them: the moment each was due is a pace after the other's, the
/// looks are not. The gate waits for a look a full pace after the last ended.
#[tokio::test]
async fn a_look_waits_a_full_pace_from_the_end_of_the_last() {
    let (storage, _, _) = crate::test_support::coins::storage_for(&"02".repeat(33)).await;
    let storage = Arc::new(storage);
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("wallet.db");
    std::fs::write(&db, "").unwrap();
    let services = Arc::new(MockWalletServices::new());
    let mut tasks = ServedTasks::new(db.to_str().unwrap(), storage.clone(), services);
    let pace = tasks.look_every;
    let gate = || async { storage.max_acceptable_proof_height().await.unwrap() };
    let tip = Some((900, "aa"));

    // The clock reads `ended` when the long pass is over.
    let due = Instant::now();
    let ended = due + pace * 3 / 2;
    tasks.run(tip, due, || ended).await;
    tasks.run(tip, due + pace, || ended).await;
    assert_eq!(gate().await, 0, "two looks at once open nothing");

    let later = ended + pace;
    tasks.run(tip, later, || later).await;
    assert_eq!(gate().await, 900, "a full pace later the tip still stood");
}
