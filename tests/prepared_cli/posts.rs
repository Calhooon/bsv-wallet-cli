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
use bsv_wallet_toolbox::services::{PostBeefResult, PostTxResultForTxid};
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
    /// One of the two takes it.
    Taken,
    /// Both refuse it (ARC's 465).
    Refused,
}

/// The toolbox's mock with [`Post`]'s answer to every post. A post says it
/// has arrived (`arrived` gains a permit), then waits for one of `answer`.
struct Broadcasters(MockWalletServices, Post, Arc<Semaphore>, Arc<Semaphore>);

/// One broadcaster's `status` for `txid`.
pub fn answer(name: &str, txid: &str, status: &str) -> PostBeefResult {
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
            Post::Silent => answer("Bitails", &other, "465"),
            Post::Taken => answer("Bitails", txid, "success"),
            Post::Refused => answer("Bitails", txid, "465"),
        };
        Ok(vec![answer("ArcadeV2", txid, "465"), second])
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
         an offer is due, `serve` never)"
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
/// and one a broadcaster answered without naming the payment, whatever the
/// other refused.
#[test]
fn an_abort_of_a_payment_whose_post_drew_no_answer_is_refused() {
    on_runtime(|| async {
        for does in [Post::Failed, Post::Silent] {
            let p = posted_to(does).await;
            let storage = p.store().await;
            let why = left_words(&p.txid, NO_ANSWER);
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

/// (d) never posted and (e) refused by every broadcaster: each door aborts
/// it. The payment is `failed` and its coin spendable again.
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
