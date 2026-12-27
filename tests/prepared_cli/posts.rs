//! The two abort doors, the served `abortAction` and `abort-action`, by what
//! became of the payment's post (#746): refused while the post is in flight,
//! where it drew no answer and where a broadcaster took it; allowed for a
//! payment never posted and for one every broadcaster refused. The wallet
//! library writes each record itself: its own `createAction`, posted to
//! [`Broadcasters`], on a store in a file. The served door is the router on
//! that store in this process; `abort-action` is the binary on the file.

use std::sync::Arc;

use axum::http::{Request, StatusCode};
use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::transaction::ChainTracker;
use bsv_sdk::wallet::WalletInterface;
use bsv_wallet_cli::server::{self, ServerConfig};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::services::{Holding, PostBeefResult, PostTxResultForTxid};
use bsv_wallet_toolbox::{Chain, Error, Result, Services, ServicesOptions, StorageSqlx, Wallet};
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tower::ServiceExt;

use super::{cli, of_one_coin, on_runtime, payment_args, prepared, said, Prepared, CLOSED};
use super::{DESCRIPTION, PAYMENT};

/// What the broadcasters do with a post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Post {
    /// The call fails: no broadcaster's word comes back.
    Failed,
    /// Two broadcasters answer: one refuses, the other's answer does not
    /// name the payment.
    Silent,
    /// One refuses and the other, an explorer, answers a fault of its own:
    /// whether its node holds the payment is not known.
    Fault,
    /// Arcade's double-spend word, no competitor named: it keeps the payment
    /// beside another transaction of the same coin. The other refuses it.
    Contending,
    /// Arcade answers with a fault of its own; the other refuses it.
    Arcadeless,
    /// One of the two takes it.
    Taken,
    /// Both refuse it: ARC's 465, and an explorer relaying its node's
    /// refusal, whose status is `error` as every refusal of an explorer's is.
    Refused,
}

/// The toolbox's mock with [`Post`]'s answer to every post. A post says it
/// has arrived (`arrived` gains a permit), then waits for one of `answer`.
struct Broadcasters(MockWalletServices, Post, Arc<Semaphore>, Arc<Semaphore>);

/// One broadcaster's `status` for `txid`, and whether it holds the
/// transaction after it.
pub fn answer(name: &str, txid: &str, status: &str, holding: Holding) -> PostBeefResult {
    PostBeefResult {
        name: name.to_string(),
        status: if status == "success" { status } else { "error" }.to_string(),
        txid_results: vec![PostTxResultForTxid {
            txid: txid.to_string(),
            status: status.to_string(),
            double_spend: false,
            competing_txs: None,
            data: None,
            orphan_mempool: false,
            service_error: false,
            holding,
            block_hash: None,
            block_height: None,
            notes: Vec::new(),
        }],
        error: None,
        notes: Vec::new(),
    }
}

forward_to_the_mock!(Broadcasters, {
    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }

    async fn post_beef(&self, _beef: &[u8], txids: &[String]) -> Result<Vec<PostBeefResult>> {
        self.2.add_permits(1);
        self.3.acquire().await.expect("open").forget();
        let txid = txids.last().expect("the payment");
        let other = "0e".repeat(32);
        let second = match self.1 {
            Post::Failed => return Err(Error::ServiceError("no answer".to_string())),
            Post::Silent => answer("Bitails", &other, "465", Holding::DoesNotHold),
            Post::Fault => answer("Bitails", txid, "error", Holding::NotKnown),
            Post::Taken => answer("Bitails", txid, "success", Holding::Holds),
            Post::Refused | Post::Contending | Post::Arcadeless => {
                answer("Bitails", txid, "error", Holding::DoesNotHold)
            }
        };
        let mut first = answer("ArcadeV2", txid, "465", Holding::DoesNotHold);
        if self.1 == Post::Contending {
            // As the library's Arcade provider reads `DOUBLE_SPEND_ATTEMPTED`.
            first = answer("ArcadeV2", txid, "rejected", Holding::Holds);
            first.txid_results[0].double_spend = true;
        } else if self.1 == Post::Arcadeless {
            first = answer("ArcadeV2", txid, "error", Holding::NotKnown);
            first.txid_results[0].service_error = true;
        }
        Ok(vec![first, second])
    }

    fn set_broadcast_memory(
        &self,
        _memory: Arc<dyn bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory>,
    ) {
    }

    fn broadcast_memory(
        &self,
    ) -> Option<Arc<dyn bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory>> {
        None
    }
});

/// The wallet of one coin with one payment posted to [`Broadcasters`].
async fn posted_to(does: Post) -> Prepared {
    let (dir, root, storage, coin) = of_one_coin().await;
    let services = Broadcasters(
        MockWalletServices::builder().build(),
        does,
        Arc::new(Semaphore::new(0)),
        Arc::new(Semaphore::new(1)),
    );
    let wallet = Wallet::new(Some(root.clone()), storage, services)
        .await
        .unwrap();
    let args = payment_args(DESCRIPTION, PAYMENT, false);
    // A post nobody took is an error to some of the payer's calls: what the
    // store holds is read below, whatever the call answered.
    let _ = wallet.create_action(args, Some("app.example")).await;
    let (txid, reference) = the_payment(wallet.storage()).await;
    Prepared {
        dir,
        root,
        txid,
        reference,
        coin,
        spent: 0,
    }
}

/// The store's one payment of ours: (txid, reference).
async fn the_payment(storage: &StorageSqlx) -> (String, String) {
    sqlx::query_as("SELECT txid, reference FROM transactions WHERE is_outgoing = 1")
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// What an abort could move: the payment's word, its request's, and each
/// coin's (txid, spendable, its spender).
type Standing = (String, String, Vec<(String, bool, Option<i64>)>);

async fn standing(storage: &StorageSqlx) -> Standing {
    let (word, request) = sqlx::query_as(
        "SELECT t.status, r.status FROM transactions t \
         JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.is_outgoing = 1",
    )
    .fetch_one(storage.pool())
    .await
    .unwrap();
    let coins = sqlx::query_as("SELECT txid, spendable, spent_by FROM outputs ORDER BY output_id")
        .fetch_all(storage.pool())
        .await
        .unwrap();
    (word, request, coins)
}

/// `abortAction` of `reference` on the served router over `storage`.
async fn served_abort(
    storage: &StorageSqlx,
    root: &PrivateKey,
    reference: &str,
) -> (StatusCode, Value) {
    let mut options = ServicesOptions::mainnet().without_bananablocks();
    options.arc_url = CLOSED.to_string();
    options.arc_gorillapool_url = None;
    let services = Services::with_options(Chain::Main, options).unwrap();
    let wallet = Wallet::new(Some(root.clone()), storage.clone(), services)
        .await
        .unwrap();
    let config = ServerConfig::admitting(["app.example"]).unwrap();
    let router = server::make_router(server::make_wallet_state(wallet), config);
    let request = Request::builder()
        .method("POST")
        .uri("/abortAction")
        .header("Content-Type", "application/json")
        .header("Origin", "http://app.example")
        .body(axum::body::Body::from(
            json!({ "reference": reference }).to_string(),
        ))
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

/// Both doors refuse the payment 409 `CONFLICT` in the words `why`, the CLI
/// by its txid with exit 1, and leave the payment and its coins as they were.
async fn both_refuse(p: &Prepared, storage: &StorageSqlx, case: &str, why: &str) {
    let before = standing(storage).await;
    let (status, body) = served_abort(storage, &p.root, &p.reference).await;
    eprintln!("#746 {case}: served {status} {body}");
    assert_eq!(status, StatusCode::CONFLICT, "{case}: {body}");
    assert_eq!(body["code"], "CONFLICT", "{case}: {body}");
    assert_eq!(body["message"], why, "{case}");
    assert_eq!(standing(storage).await, before, "{case}: served");

    let (code, out, _) = cli(p, &["--json", "abort-action", &p.txid]);
    eprintln!("#746 {case}: abort-action {code:?} {out}");
    assert_eq!(code, Some(1), "{case}: {out}");
    let refused: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        refused,
        json!({"code": "CONFLICT", "message": why}),
        "{case}"
    );
    assert_eq!(standing(storage).await, before, "{case}: abort-action");
}

/// The library's refusal of a payment that `left`, with this wallet's hint
/// of how the wait ends.
fn left_words(txid: &str, left: &str) -> String {
    format!(
        "Invalid transaction status: cannot abort action: transaction {txid} was {left}; only a \
         transaction every broadcaster keeps nothing of can be aborted (hint: a broadcaster may \
         still hold this transaction, so its coins stay with it. It can be aborted once the \
         wallet has offered it again by itself and every broadcaster that received it has \
         refused it: `bsv-wallet daemon` offers it on its schedule, `bsv-wallet tick` once when \
         an offer is due, `serve` never. One that never refuses it (its calls only time out, or \
         it answers that it keeps it beside another transaction of the same coin) does not end \
         that wait: then `bsv-wallet reconcile-broadcasts --execute` holds the transaction and \
         `bsv-wallet release-held <txid> --execute` ends it, once an offer made \
         TRACKER_AGE_SECS after the last is refused or left unanswered and two status sources \
         do not know it)"
    )
}

const NO_ANSWER: &str = "handed to a broadcaster, with no answer on record";

/// (a) While the post is in flight both doors refuse. The served door knows
/// it from the process, the binary from the mark written ahead of the bytes.
/// The post's answer then lands on a payment that still stands.
#[test]
fn an_abort_beside_the_payments_post_in_flight_is_refused() {
    on_runtime(|| async {
        let (dir, root, storage, coin) = of_one_coin().await;
        let (arrived, answer) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
        let services = Broadcasters(
            MockWalletServices::builder().build(),
            Post::Taken,
            arrived.clone(),
            answer.clone(),
        );
        let wallet = Wallet::new(Some(root.clone()), storage.clone(), services)
            .await
            .unwrap();
        let paying = tokio::spawn(async move {
            let args = payment_args(DESCRIPTION, PAYMENT, false);
            wallet.create_action(args, Some("app.example")).await
        });
        arrived.acquire().await.unwrap().forget();
        let (txid, reference) = the_payment(&storage).await;
        let p = Prepared {
            dir,
            root,
            txid,
            reference,
            coin,
            spent: 0,
        };
        let why = left_words(&p.txid, NO_ANSWER);
        both_refuse(&p, &storage, "(a) in flight", &why).await;
        answer.add_permits(1);
        paying.await.unwrap().unwrap();
        assert_eq!(standing(&storage).await.0, "unproven", "taken");
    });
}

/// (b) A post that drew no answer keeps the payment: one whose call failed,
/// one a broadcaster answered without naming the payment, and one an explorer
/// answered with a fault of its own, whatever the other refused.
#[test]
fn an_abort_of_a_payment_whose_post_drew_no_answer_is_refused() {
    on_runtime(|| async {
        let fault = "handed to Bitails, which answered 'error'";
        for (does, left) in [
            (Post::Failed, NO_ANSWER),
            (Post::Silent, NO_ANSWER),
            (Post::Fault, fault),
        ] {
            let p = posted_to(does).await;
            let storage = p.store().await;
            let why = left_words(&p.txid, left);
            both_refuse(&p, &storage, &format!("(b) {does:?}"), &why).await;
        }
    });
}

/// (c) A payment a broadcaster took is refused by this wallet's own guard.
#[test]
fn an_abort_of_a_payment_a_broadcaster_took_is_refused() {
    on_runtime(|| async {
        let p = posted_to(Post::Taken).await;
        let storage = p.store().await;
        let why = format!(
            "Invalid operation: a broadcaster took transaction {}; it is not aborted. It stays, \
             re-asked, until a proof, a node verdict or a competitor's checked proof decides it",
            p.txid
        );
        both_refuse(&p, &storage, "(c) taken", &why).await;
    });
}

/// (d) never posted and (e) refused by every broadcaster in the one post
/// made of it, an explorer among them: each door aborts it. The payment is `failed` and its coin spendable again.
#[test]
fn an_abort_of_a_payment_never_posted_or_refused_by_all_goes_through() {
    on_runtime(|| async {
        for refused_by_all in [false, true] {
            for served in [false, true] {
                let p = if refused_by_all {
                    posted_to(Post::Refused).await
                } else {
                    prepared().await
                };
                let storage = p.store().await;
                let case = format!("refused by all {refused_by_all}, served {served}");
                if served {
                    let (status, body) = served_abort(&storage, &p.root, &p.reference).await;
                    eprintln!("#746 {case}: {status} {body}");
                    assert_eq!((status, &body), (StatusCode::OK, &json!({"aborted": true})));
                } else {
                    let out = said(&p, &["--json", "abort-action", &p.txid]);
                    let answer: Value = serde_json::from_str(&out).unwrap();
                    eprintln!("#746 {case}: {answer}");
                    assert_eq!(answer["aborted"], true, "{answer}");
                    let warned = answer["warning"].as_str().unwrap_or_default();
                    let said = "every broadcaster on this wallet's record refused it";
                    assert_eq!(warned.contains(said), refused_by_all, "{answer}");
                }
                let (word, _, coins) = standing(&storage).await;
                assert_eq!(word, "failed", "{case}");
                let coin = coins.iter().find(|(txid, _, _)| *txid == p.coin).unwrap();
                assert_eq!((coin.1, coin.2), (true, None), "{case}: the coin is free");
            }
        }
    });
}

/// `release-held` by what the library's record says of the payment's posts:
/// each record the library's own, of its `createAction` and of its pass that
/// offers a waiting payment again (`send_waiting_transactions`, what `daemon`
/// and `tick` run). The status sources are local and both say the payment is
/// nowhere; the wait is the age threshold, in seconds, as the option takes it.
mod released {
    use super::*;
    use axum::{routing::get, Router};
    use bsv_wallet_cli::broadcast_verify::BroadcastVerifier;
    use bsv_wallet_cli::refusal_hold::release::{Refusal, Releaser, Verdict};
    use bsv_wallet_cli::refusal_hold::{open, Road};
    use bsv_wallet_cli::tracker_host::TickOptions;
    use bsv_wallet_toolbox::{MonitorStorage, WalletStorageProvider, WriteOne};
    use std::time::Duration;

    /// `TRACKER_AGE_SECS` as it is by default.
    const DEFAULT_AGE: u64 = 600;

    fn now() -> i64 {
        chrono::Utc::now().timestamp()
    }

    /// A local server that answers every lookup `status` and `body`.
    async fn answering(status: StatusCode, body: &'static str) -> String {
        let handler = move || async move { (status, body) };
        let app = Router::new()
            .route("/tx/{txid}", get(handler))
            .route("/v1/tx/{txid}", get(handler))
            .route("/tx/hash/{txid}", get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{at}")
    }

    /// `release-held --execute` of `txid`, the payment absent everywhere.
    async fn release(storage: &StorageSqlx, txid: &str, age_threshold: u64) -> Verdict {
        let refused = answering(StatusCode::OK, r#"{"txid":"x","txStatus":"REJECTED"}"#).await;
        let nowhere = answering(StatusCode::NOT_FOUND, "{}").await;
        let verifier = BroadcastVerifier::explicit(true, &refused, Some(&nowhere));
        let tick = TickOptions {
            age_threshold,
            ..Default::default()
        };
        let releaser = Releaser {
            storage,
            services: &MockWalletServices::new(),
            verifier: &verifier,
            tick: &tick,
            absence_minutes: 30,
        };
        releaser.release(txid, now()).await.unwrap()
    }

    /// The payment posted to [`Broadcasters`] that do `does`, its hold open.
    async fn held_after(does: Post) -> (Prepared, StorageSqlx) {
        let p = posted_to(does).await;
        let storage = p.store().await;
        let road = Road::ReconcileBroadcasts;
        let opened = open(&storage, &p.txid, road, "absent everywhere", now()).await;
        assert!(opened.unwrap().is_some(), "the hold opened");
        (p, storage)
    }

    /// The library's pass offers the payment again to [`Broadcasters`] that
    /// do `does`. Its schedule alone is brought due.
    async fn offered_again(storage: &StorageSqlx, txid: &str, does: Post) {
        let arrived = Arc::new(Semaphore::new(0));
        let services = Broadcasters(
            MockWalletServices::builder().build(),
            does,
            arrived.clone(),
            Arc::new(Semaphore::new(1)),
        );
        storage.set_services(Arc::new(services));
        sqlx::query(
            "UPDATE proven_tx_reqs SET created_at = datetime(created_at, '-1 hour'), \
             history = json_set(history, '$.offers.lastAt', '2026-01-01T00:00:00Z') \
             WHERE txid = ?",
        )
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
        // After a call that failed whole the pass leaves the broadcasters alone.
        sqlx::query("DELETE FROM monitor_state WHERE key = 'broadcasters_silent'")
            .write_on(storage)
            .await
            .unwrap();
        storage
            .send_waiting_transactions(Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(arrived.available_permits(), 1, "offered once");
    }

    /// Refused `post_unanswered`, waiting for Bitails alone, nothing moved.
    async fn waits_for_bitails(storage: &StorageSqlx, txid: &str, age: u64) {
        let words = waits(storage, txid, age).await;
        assert!(words.contains("Bitails received"), "{words}");
        assert!(!words.contains("Arcade"), "it refused: {words}");
    }

    async fn assert_released(p: &Prepared, storage: &StorageSqlx, age: u64) {
        let verdict = release(storage, &p.txid, age).await;
        assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
        let (word, _, coins) = standing(storage).await;
        assert_eq!(word, "failed");
        let coin = coins.iter().find(|(txid, _, _)| *txid == p.coin).unwrap();
        assert_eq!((coin.1, coin.2), (true, None), "the coin is free");
    }

    /// Every broadcaster refused the one post, an explorer among them, whose
    /// answer reads `error` on the notes: nobody holds it, so nothing is
    /// waited for.
    #[test]
    fn a_payment_every_broadcaster_refused_is_released_with_no_wait() {
        on_runtime(|| async {
            let (p, storage) = held_after(Post::Refused).await;
            assert_released(&p, &storage, DEFAULT_AGE).await;
        });
    }

    /// The wallet's own last step, for a broadcaster that never says: the
    /// first post alone lifts nothing whatever the age, a second offer it
    /// leaves unanswered lifts the wait one age on and not before.
    #[test]
    fn a_broadcaster_that_only_ever_faults_is_waited_for_until_an_offer_one_age_on() {
        on_runtime(|| async {
            for does in [Post::Fault, Post::Silent] {
                let (p, storage) = held_after(does).await;
                waits_for_bitails(&storage, &p.txid, 1).await;
                tokio::time::sleep(Duration::from_millis(2_100)).await;
                waits_for_bitails(&storage, &p.txid, 1).await;
                offered_again(&storage, &p.txid, does).await;
                waits_for_bitails(&storage, &p.txid, DEFAULT_AGE).await;
                assert_released(&p, &storage, 1).await;
            }
        });
    }

    /// The silent one refuses a later offer: nobody holds it, however soon.
    #[test]
    fn a_later_refusal_by_the_silent_broadcaster_ends_the_wait_at_once() {
        on_runtime(|| async {
            let (p, storage) = held_after(Post::Silent).await;
            waits_for_bitails(&storage, &p.txid, DEFAULT_AGE).await;
            offered_again(&storage, &p.txid, Post::Refused).await;
            assert_released(&p, &storage, DEFAULT_AGE).await;
        });
    }

    /// While a post of it is out in this process the release is refused
    /// `sending`, though the request does not read it and every broadcaster
    /// has refused the payment before.
    #[test]
    fn a_payment_whose_post_is_in_flight_is_refused_sending() {
        on_runtime(|| async {
            let (p, storage) = held_after(Post::Refused).await;
            let before = standing(&storage).await;
            assert_eq!(before.1, "unsent");
            let of = [p.txid.clone()];
            let out = WalletStorageProvider::post_in_flight(&storage, &of).await;
            let verdict = release(&storage, &p.txid, DEFAULT_AGE).await;
            assert_eq!(verdict, Verdict::Refused(Refusal::InFlight));
            assert_eq!(Refusal::InFlight.code(), "sending");
            assert_eq!(standing(&storage).await, before);
            drop(out);
            assert_released(&p, &storage, DEFAULT_AGE).await;
        });
    }

    /// Refused `post_unanswered`, nothing moved: the refusal's words.
    async fn waits(storage: &StorageSqlx, txid: &str, age: u64) -> String {
        let before = standing(storage).await;
        let verdict = release(storage, txid, age).await;
        let Verdict::Refused(refusal) = &verdict else {
            panic!("{verdict:?}");
        };
        assert_eq!(refusal.code(), "post_unanswered");
        assert_eq!(standing(storage).await, before);
        refusal.message(txid)
    }

    /// The age these tests wait, and a sleep past it.
    const SHORT_AGE: u64 = 3;

    async fn an_age_passes() {
        tokio::time::sleep(Duration::from_millis(SHORT_AGE * 1_000 + 1_100)).await;
    }

    /// The payment posted to broadcasters that do `first`, then an age later
    /// offered in a call that failed whole: that offer may have reached any
    /// broadcaster, whatever each said before. All are waited for from it on,
    /// the time before it counts for nothing, and the release comes with an
    /// offer that reported one age after it.
    async fn starts_again_at_a_post_with_no_report(first: Post) {
        let (p, storage) = held_after(first).await;
        an_age_passes().await;
        offered_again(&storage, &p.txid, Post::Failed).await;
        let words = waits(&storage, &p.txid, SHORT_AGE).await;
        eprintln!("{first:?}, then no report: {words}");
        for who in ["ArcadeV2", "Bitails"] {
            assert!(words.contains(who), "{who}: {words}");
        }
        assert!(!words.contains("never answered"), "{words}");

        // An offer that reports at once: Arcade refuses it, and Bitails'
        // silence is no older than the offer that failed.
        offered_again(&storage, &p.txid, Post::Fault).await;
        let words = waits(&storage, &p.txid, SHORT_AGE).await;
        assert!(words.contains("Bitails received"), "{words}");
        assert!(!words.contains("ArcadeV2"), "{words}");

        an_age_passes().await;
        offered_again(&storage, &p.txid, Post::Fault).await;
        assert_released(&p, &storage, SHORT_AGE).await;
    }

    /// F1, one refused and the other's answer was a fault.
    #[test]
    fn a_post_with_no_report_after_a_fault_starts_the_wait_again_for_every_broadcaster() {
        on_runtime(|| starts_again_at_a_post_with_no_report(Post::Fault));
    }

    /// F1, one refused and the other never named the payment: the record
    /// reads the same before the failed offer and after it.
    #[test]
    fn a_post_with_no_report_after_a_silence_starts_the_wait_again_for_every_broadcaster() {
        on_runtime(|| starts_again_at_a_post_with_no_report(Post::Silent));
    }

    /// F1, every broadcaster had refused.
    #[test]
    fn a_post_with_no_report_after_every_refusal_starts_a_wait_for_every_broadcaster() {
        on_runtime(|| starts_again_at_a_post_with_no_report(Post::Refused));
    }

    /// F3, a broadcaster had answered that it holds the payment.
    #[test]
    fn a_post_with_no_report_beside_a_broadcaster_that_holds_waits_for_the_others_too() {
        on_runtime(|| starts_again_at_a_post_with_no_report(Post::Contending));
    }

    /// F1's other way in, by the record's own mark written here: a post that
    /// left no note (cut off, or the payment carried in another's bundle)
    /// has no time. Every broadcaster is waited for, and an offer that
    /// reports, the payment out alone, settles it.
    #[test]
    fn a_post_that_left_the_records_mark_alone_waits_for_an_offer_that_reports() {
        on_runtime(|| async {
            for first in [Post::Fault, Post::Refused] {
                let (p, storage) = held_after(first).await;
                an_age_passes().await;
                offered_again(&storage, &p.txid, first).await;
                sqlx::query(
                    "UPDATE proven_tx_reqs SET \
                     history = json_set(history, '$.posts.dirty', json('true')) WHERE txid = ?",
                )
                .bind(&p.txid)
                .write_on(&storage)
                .await
                .unwrap();
                let words = waits(&storage, &p.txid, SHORT_AGE).await;
                for who in ["ArcadeV2", "Bitails"] {
                    assert!(words.contains(who), "{first:?}: {who}: {words}");
                }
                offered_again(&storage, &p.txid, Post::Refused).await;
                assert_released(&p, &storage, SHORT_AGE).await;
            }
        });
    }

    /// F2: a broadcaster that answered that it keeps the payment beside
    /// another transaction is waited for one age, and the wallet's timed last
    /// step ends it: an offer it leaves unanswered an age on.
    #[test]
    fn a_contending_broadcaster_is_let_go_by_an_unanswered_offer_one_age_on() {
        on_runtime(|| async {
            let (p, storage) = held_after(Post::Contending).await;
            waits(&storage, &p.txid, SHORT_AGE).await;
            an_age_passes().await;
            waits(&storage, &p.txid, SHORT_AGE).await;
            offered_again(&storage, &p.txid, Post::Arcadeless).await;
            waits(&storage, &p.txid, DEFAULT_AGE).await;
            assert_released(&p, &storage, SHORT_AGE).await;
        });
    }

    /// F2, the words: what the broadcaster answered, never that it did not.
    /// The same answer to a later offer starts its age again.
    #[test]
    fn a_contending_broadcaster_is_waited_for_in_its_own_words() {
        on_runtime(|| async {
            let (p, storage) = held_after(Post::Contending).await;
            let words = waits(&storage, &p.txid, SHORT_AGE).await;
            eprintln!("contending: {words}");
            assert!(!words.contains("never answered"), "{words}");
            for said in ["ArcadeV2 answered at ", "spends the same coin"] {
                assert!(words.contains(said), "{said}: {words}");
            }
            assert!(!words.contains("Bitails"), "it refused: {words}");

            for _ in 0..2 {
                an_age_passes().await;
                offered_again(&storage, &p.txid, Post::Contending).await;
                let words = waits(&storage, &p.txid, SHORT_AGE).await;
                assert!(words.contains("ArcadeV2 answered at "), "{words}");
            }
        });
    }
}
