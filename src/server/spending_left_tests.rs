//! The month counts a payment from the answer that carried its signed
//! bytes (#692), over the served router: a `noSend` action answered and
//! then aborted, and a deferred action signed by `signAction` and then
//! aborted, stay in the page's month, and a spend that would pass the
//! ceiling with them is held as a renewal whose prompt names the signed
//! and unsettled sum; a template never signed and aborted leaves it.

use super::*;

/// The page aborts the action `name` names: 200.
async fn aborted(w: &World, name: &str) {
    let answer = w.post("/abortAction", json!({ "reference": name })).await;
    assert_eq!(answer.0, 200, "{}", answer.3);
}

/// A spend of 1,500 on coin `n` is held past the ceiling of 3,000 as a
/// renewal, its prompt naming the month's 2,000 and all of it signed and
/// unsettled; the owner denies it.
async fn held_past_the_month(w: &World, n: usize) {
    let call = w.begin(n, 1500);
    let row = w.held(1500, true).await;
    assert_eq!(
        w.asked(&row).await,
        "spend 1500 satoshis past this month's ceiling of 3000 \
         (2000 spent, 2000 of it signed and unsettled)"
    );
    w.deny(&row, call).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nosend_payment_whose_bytes_were_answered_counts_through_its_abort() {
    let w = World::new(2).await;
    w.ceiling(3000).await;
    let built = w.call(0, 2000).await;
    assert_eq!(built.0, 200, "{}", built.3);
    assert!(
        built.3["tx"].is_array(),
        "the answer carried the signed bytes"
    );
    aborted(&w, built.3["txid"].as_str().unwrap()).await;
    assert_eq!(w.tally().await, 2000, "counted through its abort");
    held_past_the_month(&w, 1).await;
    assert_eq!(w.tally().await, 2000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deferred_payment_signed_by_sign_action_counts_through_its_abort() {
    let w = World::new(2).await;
    w.ceiling(3000).await;
    let reference = w.template(0, 2000).await;
    w.sign(&reference).await;
    aborted(&w, &reference).await;
    assert_eq!(w.tally().await, 2000, "counted through its abort");
    held_past_the_month(&w, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_template_never_signed_leaves_the_month_when_aborted() {
    let w = World::new(1).await;
    w.ceiling(3000).await;
    let reference = w.template(0, 2000).await;
    assert_eq!(w.tally().await, 2000, "the template counts while it stands");
    aborted(&w, &reference).await;
    assert_eq!(w.tally().await, 0);
    assert!(w.spends().await.is_empty());
}
