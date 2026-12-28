//! #174: served witnesses for the ten misses of nightly 40290596569.

use super::super::*;
use crate::server::post_word::answers::Answer;
use crate::test_support::coins::{mined_coin_with_lock, storage_for};
use crate::test_support::{mock_services, response_answer, serve_router};
use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::IntoResponse,
    routing::post,
    Extension, Router,
};
use bsv_sdk::primitives::PublicKey;
use bsv_sdk::{primitives::PrivateKey, transaction::Beef};
use bsv_wallet_toolbox::WriteOne;
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

#[derive(Default)]
struct Calls {
    posts: AtomicUsize,
    probes: AtomicUsize,
}

#[derive(Clone, Copy)]
pub(super) enum Presence {
    Seen,
    Absent,
    /// Absent, and another road of this store retired the payment while the
    /// probe was in flight, every broadcaster having refused a later offer of
    /// it. The served wallet's own retire cannot be driven here: the library
    /// asks every status source first, two of them have no base to point at
    /// the mock, and the network is sealed.
    Retired,
    /// As [`Presence::Retired`], a broadcaster not having answered.
    FailedUnanswered,
    Unknown,
}

/// How the mock broadcaster answers a post, and the door's
/// `REFUSED_PAYMENT_COINS`. The two other broadcasters every post goes to
/// (`Bitails`, `WhatsOnChain`) have no base to point at the mock and the
/// network is sealed: each faults.
#[derive(Clone, Copy)]
pub(super) struct Door {
    /// The mock answers a definitive refusal (ARC's 465) and not a fault.
    refuses: bool,
    /// The mock answers that another transaction spends the same coin, at
    /// the post and at each probe.
    contends: bool,
    /// The setting the door runs under.
    coins: crate::config::RefusedPaymentCoins,
}

impl Default for Door {
    fn default() -> Self {
        Self {
            refuses: false,
            contends: false,
            coins: crate::config::DEFAULT_REFUSED_PAYMENT_COINS,
        }
    }
}

pub(super) struct World {
    pub(super) wallet: WalletState,
    router: Router,
    funding: String,
    calls: Arc<Calls>,
    mock: tokio::task::JoinHandle<()>,
}

impl Drop for World {
    fn drop(&mut self) {
        self.mock.abort();
    }
}

impl World {
    async fn new(presence: Presence, keep: bool) -> Self {
        Self::serving(presence, keep, Some("handler.test".into())).await
    }

    /// The same world, its caller `seed`-listed or (none) asked per power.
    pub(super) async fn serving(presence: Presence, keep: bool, seed: Option<String>) -> Self {
        Self::at(presence, keep, seed, Door::default()).await
    }

    /// The world whose broadcaster and setting are `door`'s.
    async fn at(presence: Presence, keep: bool, seed: Option<String>, door: Door) -> Self {
        let key = PrivateKey::from_hex(&"01".repeat(32)).unwrap();
        let (storage, user, basket) = storage_for(&key.public_key().to_hex()).await;
        let (funding, _) =
            mined_coin_with_lock(&storage, (user, basket), 0xd3, 50_000, 800, "5187").await;
        // The shared planter makes wallet-managed change; this puzzle is a
        // caller input, whose script is supplied by createAction/signAction.
        sqlx::query("UPDATE outputs SET change = 0 WHERE txid = ?")
            .bind(&funding)
            .write_on(&storage)
            .await
            .unwrap();
        let calls = Arc::new(Calls::default());
        let app = mock_router(
            storage.clone(),
            funding.clone(),
            calls.clone(),
            (presence, door),
            keep,
        );
        let (url, mock) = serve_router(app).await;
        let services = mock_services(&url);
        let wallet = Arc::new(Wallet::new(Some(key), storage, services).await.unwrap());
        let verifier =
            crate::broadcast_verify::BroadcastVerifier::explicit(false, &url, Some(&url));
        let router = Router::new()
            .route("/createAction", post(create_action))
            .route("/signAction", post(sign_action))
            .route("/abortAction", post(abort_action))
            .route("/getPublicKey", post(get_public_key))
            .layer(Extension(Arc::new(tokio::sync::Mutex::new(()))))
            .layer(Extension(verifier))
            .layer(Extension(crate::spend_gate::GateOptions {
                tracker: crate::tracker_host::TickOptions {
                    refused_coins: door.coins,
                    ..Default::default()
                },
                ..Default::default()
            }))
            .layer(Extension(crate::spend_gate::send_with::Deferred::default()))
            // The gate's word on the caller, as `ALLOWED_ORIGINS` would seed
            // it: these handlers are served without the gate (#414 L5b).
            .layer(Extension(crate::server::origin_gate::Admitted {
                origin: "http://handler.test".into(),
                originator: "handler.test".into(),
                seed,
            }))
            .with_state(wallet.clone());
        Self {
            wallet,
            router,
            funding,
            calls,
            mock,
        }
    }

    fn request(&self, options: &Value) -> Value {
        json!({"description": "handler mutant witness",
            "inputs": [{"outpoint": format!("{}.0", self.funding), "unlockingScript": "51"}],
            "outputs": [{"lockingScript": "51", "satoshis": 1000, "outputDescription": "output one"},
                        {"lockingScript": "52", "satoshis": 2000, "outputDescription": "output two"}],
            "options": options})
    }

    async fn serve(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let request = Request::post(path)
            .header("content-type", "application/json")
            .header("origin", "http://handler.test")
            .body(Body::from(body.to_string()))
            .unwrap();
        let (status, _, answer) =
            response_answer(self.router.clone().oneshot(request).await.unwrap()).await;
        (status, answer)
    }

    pub(super) async fn create(&self, options: Value) -> (StatusCode, Value) {
        self.serve("/createAction", self.request(&options)).await
    }

    async fn signed(&self, options: Value) -> (StatusCode, Value) {
        let mut request = self.request(&json!({"signAndProcess": false}));
        request["inputs"][0] =
            json!({"outpoint": format!("{}.0", self.funding), "unlockingScriptLength": 1});
        let (status, unsigned) = self.serve("/createAction", request).await;
        assert_eq!(status, StatusCode::OK, "{unsigned}");
        self.serve(
            "/signAction",
            json!({
                "reference": unsigned["signableTransaction"]["reference"],
                "spends": {"0": {"unlockingScript": "51"}}, "options": options
            }),
        )
        .await
    }

    async fn seen(&self, txid: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT status FROM broadcast_seen WHERE txid = ?")
            .bind(txid)
            .fetch_all(self.wallet.storage().pool())
            .await
            .unwrap()
    }
}

/// The post draws no accepting word (a fault, or with `refuses` ARC's
/// definitive 465), but the independent presence probe can see the tx.
/// `keep` models an acceptance arriving while an absence probe is in flight.
fn mock_router(
    storage: StorageSqlx,
    funding: String,
    calls: Arc<Calls>,
    (presence, door): (Presence, Door),
    keep: bool,
) -> Router {
    Router::new().fallback(
        move |method: axum::http::Method, uri: axum::http::Uri, sent: axum::body::Bytes| {
            let (storage, funding, calls) = (storage.clone(), funding.clone(), calls.clone());
            async move {
                if method == axum::http::Method::POST {
                    calls.posts.fetch_add(1, Ordering::SeqCst);
                    if door.contends {
                        return contending(&posted(&sent));
                    }
                    let (code, detail) = if door.refuses {
                        (465, "fee too low")
                    } else {
                        (503, "unavailable")
                    };
                    return (
                        StatusCode::from_u16(code).unwrap(),
                        Json(json!({"status": code, "detail": detail})),
                    )
                        .into_response();
                }
                if uri.path().starts_with("/v1/tx/") || uri.path().starts_with("/tx/hash/") {
                    calls.probes.fetch_add(1, Ordering::SeqCst);
                    if keep {
                        let txid = uri.path().rsplit('/').next().unwrap();
                        storage
                            .record_broadcast_status(txid, "witness", "accepted")
                            .await
                            .unwrap();
                    }
                    if matches!(presence, Presence::Retired) {
                        let txid = uri.path().rsplit('/').next().unwrap();
                        retired_by_another_road(&storage, txid).await;
                    }
                    if matches!(presence, Presence::FailedUnanswered) {
                        for sql in [
                            "UPDATE transactions SET status = 'failed' WHERE txid = ?",
                            "UPDATE proven_tx_reqs SET status = 'invalid' WHERE txid = ?",
                        ] {
                            let txid = uri.path().rsplit('/').next().unwrap();
                            sqlx::query(sql)
                                .bind(txid)
                                .write_on(&storage)
                                .await
                                .unwrap();
                        }
                    }
                    if door.contends && uri.path().starts_with("/v1/tx/") {
                        return contending(uri.path().rsplit('/').next().unwrap());
                    }
                    return match presence {
                        Presence::Absent | Presence::Retired | Presence::FailedUnanswered => (
                            StatusCode::NOT_FOUND,
                            Json(json!({"status": 404, "detail": "not found"})),
                        )
                            .into_response(),
                        Presence::Seen => {
                            let txid = uri.path().rsplit('/').next().unwrap();
                            Json(json!({"txid": txid, "txStatus": "SEEN_ON_NETWORK"}))
                                .into_response()
                        }
                        Presence::Unknown => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                    };
                }
                let height = if uri.query() == Some("height=800") {
                    800
                } else {
                    900
                };
                Json(json!({"status": "success", "value": {
                    "height": height, "version": 1, "previousHash": "00".repeat(32),
                    "merkleRoot": if height == 800 { funding } else { "0c".repeat(32) },
                    "time": 1_700_000_000, "bits": 486_604_799_u32, "nonce": 0,
                    "hash": format!("{height:064x}")
                }}))
                .into_response()
            }
        },
    )
}

/// `txid` retired: its record says that its broadcaster refused it and keeps
/// nothing, its transaction reads `failed` and its request `invalid`.
async fn retired_by_another_road(storage: &StorageSqlx, txid: &str) {
    let refused = json!({"posts": {"dirty": false,
        "words": {"arcTaal": {"answer": "465", "keepsNothing": true}}}});
    sqlx::query("UPDATE proven_tx_reqs SET status = 'invalid', history = ? WHERE txid = ?")
        .bind(refused.to_string())
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
    sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
}

/// The txid of the transaction ARC was posted as `{"rawTx": hex}`: a BEEF's
/// last, or one in extended format.
fn posted(sent: &[u8]) -> String {
    use bsv_sdk::transaction::Transaction;
    let body: Value = serde_json::from_slice(sent).unwrap();
    let raw = hex::decode(body["rawTx"].as_str().unwrap()).unwrap();
    let of_beef = Beef::from_binary(&raw)
        .ok()
        .and_then(|beef| beef.txs().last().map(|tx| tx.txid().to_string()));
    of_beef.unwrap_or_else(|| Transaction::from_ef(&raw).unwrap().id())
}

/// ARC's answer for a payment it keeps beside another that spends the same
/// coin.
fn contending(txid: &str) -> axum::response::Response {
    let word = json!({"txid": txid, "txStatus": "DOUBLE_SPEND_ATTEMPTED",
        "competingTxs": ["0e".repeat(32)]});
    Json(word).into_response()
}

async fn broadcast_case(options: Value, expected: bool) {
    let w = World::new(Presence::Seen, false).await;
    let (status, answer) = w.create(options).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(w.calls.posts.load(Ordering::SeqCst) > 0, expected);
    assert_eq!(w.calls.probes.load(Ordering::SeqCst) > 0, expected);
    if let Some(txid) = answer["txid"].as_str() {
        assert_eq!(
            w.seen(txid).await.iter().any(|s| s == "seen"),
            expected,
            "{answer}"
        );
    } else {
        assert!(answer["signableTransaction"].is_object(), "{answer}");
    }
}

#[tokio::test]
async fn broadcast_now_no_send_operand() {
    for no_send in [false, true] {
        broadcast_case(
            json!({"noSend": no_send, "acceptDelayedBroadcast": false}),
            !no_send,
        )
        .await;
    }
}

#[tokio::test]
async fn broadcast_now_accept_delayed_operand() {
    for delayed in [false, true] {
        broadcast_case(
            json!({"noSend": false, "acceptDelayedBroadcast": delayed}),
            !delayed,
        )
        .await;
    }
}

#[tokio::test]
async fn broadcast_now_requires_sign_and_process() {
    broadcast_case(json!({"signAndProcess": false}), false).await;
    broadcast_case(json!({"signAndProcess": true}), true).await;
}

/// A refused broadcast the probe found absent, its payment retired by the
/// time the handler reads it back: 502 `BROADCAST_REJECTED`.
async fn retired_broadcast() -> World {
    let w = World::new(Presence::Retired, false).await;
    let (status, answer) = w.create(json!({})).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(answer["code"], "BROADCAST_REJECTED");
    // Ended by another road: nothing of it is held.
    assert!(holds_of(&w).await.is_empty());
    let failed: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM transactions WHERE status = 'failed'")
            .fetch_one(w.wallet.storage().pool())
            .await
            .unwrap();
    assert_eq!(failed, 1);
    assert!(w.calls.probes.load(Ordering::SeqCst) >= 2);
    w
}

/// A post that drew no accepting word, its payment found absent, under
/// `door`: the door answers 200 with the payment `built`, its transaction
/// `sending` and its input locked by it. Answers the world, the txid and
/// the answer.
async fn absent_at(door: Door) -> (World, String, Value) {
    let seed = Some("handler.test".into());
    let w = World::at(Presence::Absent, false, seed, door).await;
    let (status, answer) = w.create(json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["broadcast"]["word"], "built", "{answer}");
    assert_eq!(answer["broadcast"]["inputs"], "locked", "{answer}");
    let txid = answer["txid"].as_str().unwrap().to_string();
    assert_eq!(word_of(&w, &txid).await.as_deref(), Some("sending"));
    let locked: (i64, Option<i64>) =
        sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE txid = ? AND vout = 0")
            .bind(&w.funding)
            .fetch_one(w.wallet.storage().pool())
            .await
            .unwrap();
    assert!(
        matches!(locked, (0, Some(_))),
        "the input freed: {locked:?}"
    );
    assert!(w.calls.probes.load(Ordering::SeqCst) >= 2);
    (w, txid, answer)
}

async fn word_of(w: &World, txid: &str) -> Option<String> {
    super::super::super::broadcast_follow_up::tx_status(w.wallet.storage(), txid).await
}

/// The open holds' `(txid, road, reason)`.
async fn holds_of(w: &World) -> Vec<(String, String, String)> {
    let holds = crate::refusal_hold::open_holds(w.wallet.storage().pool()).await;
    let each = holds.unwrap().into_iter();
    each.map(|h| (h.txid, h.road, h.reason)).collect()
}

/// What each broadcaster answered to the payment's last post, as this
/// wallet reads the record the library wrote of it.
async fn answers_of(w: &World, txid: &str) -> Vec<(String, Answer)> {
    let pool = w.wallet.storage().pool();
    let (history, _) = crate::store::request_history(pool, txid)
        .await
        .unwrap()
        .unwrap();
    let mut posts = crate::server::post_word::answers::posts(&history, txid);
    posts.pop().expect("the post is on the record").answers
}

const RELEASE: Door = Door {
    refuses: false,
    contends: false,
    coins: crate::config::RefusedPaymentCoins::Release,
};

/// Under `release` the follow-up retires as before. Here two status sources
/// (`WhatsOnChain` and `Bitails`, sealed) cannot answer the library's retire, so
/// nothing is retired on that: the payment is kept, and no hold is opened.
#[tokio::test]
async fn a_refused_broadcast_is_kept_while_a_status_source_is_down() {
    for refuses in [false, true] {
        let (w, _, answer) = absent_at(Door { refuses, ..RELEASE }).await;
        assert!(answer["broadcast"].get("held").is_none(), "{answer}");
        assert!(holds_of(&w).await.is_empty(), "release opens no hold");
    }
}

/// Issue 746, box 3, at the served door with the library's own record: the
/// mock broadcaster refuses the payment by a definitive word and the two
/// others fault. The probe finds it absent. Under the default (`hold`) it is
/// held, not retired: no coin is freed, and the caller is answered that it
/// is held (`broadcast.held`), not failed.
#[tokio::test]
async fn a_refusal_beside_a_fault_is_held_and_the_caller_is_told() {
    assert_eq!(
        crate::config::DEFAULT_REFUSED_PAYMENT_COINS,
        crate::config::RefusedPaymentCoins::Hold
    );
    let door = Door {
        refuses: true,
        ..Door::default()
    };
    let (w, txid, answer) = absent_at(door).await;
    // The record the library wrote reads as it is: one definitive refusal,
    // two broadcasters with no written answer.
    let answers = answers_of(&w, &txid).await;
    let said = |a: Answer| answers.iter().filter(|(_, x)| *x == a).count();
    assert_eq!(
        (said(Answer::Refused), said(Answer::Silent), answers.len()),
        (1, 2, 3),
        "{answers:?}"
    );
    let road = crate::refusal_hold::Road::CreateAction.as_str();
    let reason = crate::refusal_hold::UNANSWERED_REASON;
    assert_eq!(
        holds_of(&w).await,
        vec![(txid.clone(), road.to_string(), reason.to_string())]
    );
    let held = &answer["broadcast"]["held"];
    assert_eq!(held["road"], road, "{answer}");
    assert_eq!(held["reason"], reason, "{answer}");
    assert!(held["since"].as_i64().is_some_and(|at| at > 0), "{answer}");
    assert_eq!(answer["sendWithResults"][0]["status"], "sending");
}

/// The same with no refusal at all: every broadcaster faulted, so none has
/// said it keeps nothing. Held under the default.
#[tokio::test]
async fn a_post_no_broadcaster_answered_is_held_under_the_default() {
    let (w, txid, answer) = absent_at(Door::default()).await;
    let answers = answers_of(&w, &txid).await;
    assert!(
        answers.len() == 3 && answers.iter().all(|(_, a)| *a == Answer::Silent),
        "{answers:?}"
    );
    assert_eq!(holds_of(&w).await.len(), 1);
    assert_eq!(answer["broadcast"]["held"]["road"], "createAction");
}

/// A payment ARC contends, at the post and at the follow-up's probe, both
/// chain indexes unable to see it: `createAction` (under either value) and
/// `signAction` answer 200 and say it in `broadcast.notSettled`: handed over,
/// held beside another, not to be paid again.
#[tokio::test]
async fn a_contended_payment_is_answered_as_not_settled() {
    for coins in [RELEASE.coins, Door::default().coins] {
        let door = Door {
            contends: true,
            coins,
            ..RELEASE
        };
        let (w, txid, created) = absent_at(door).await;
        assert!(!holds_of(&w).await.is_empty() || coins == RELEASE.coins);
        let seed = Some("handler.test".into());
        let w = World::at(Presence::Absent, false, seed, door).await;
        let (status, signed) = w.signed(json!({})).await;
        assert_eq!(status, StatusCode::OK, "{signed}");
        let signed_txid = signed["txid"].as_str().unwrap().to_string();
        for (txid, answer) in [(txid, created), (signed_txid, signed)] {
            let told = answer["broadcast"]["notSettled"].as_str();
            let told = told.unwrap_or_else(|| panic!("no word of it: {answer}"));
            for words in [
                txid.as_str(),
                "handed over",
                "beside another transaction that spends the same coin",
                "one of the two will be mined",
                "DO NOT PAY AGAIN",
            ] {
                assert!(told.contains(words), "{words}: {told}");
            }
        }
    }
}

/// A payment some broadcaster never answered about is in the same state, and
/// the doors say it by the same word, held (`hold`) or not (`release`):
/// `broadcast.notSettled` is what a caller branches on. The sentence names
/// who may hold it, and nothing contends it.
#[tokio::test]
async fn a_payment_a_broadcaster_did_not_answer_about_is_answered_as_not_settled() {
    for coins in [RELEASE.coins, Door::default().coins] {
        for refuses in [false, true] {
            let door = Door {
                refuses,
                coins,
                ..RELEASE
            };
            let (w, _, created) = absent_at(door).await;
            let held = holds_of(&w).await.len() == 1;
            assert_eq!(held, coins != RELEASE.coins);
            assert_eq!(created["broadcast"].get("held").is_some(), held);
            let seed = Some("handler.test".into());
            let w = World::at(Presence::Absent, false, seed, door).await;
            let (status, signed) = w.signed(json!({})).await;
            assert_eq!(status, StatusCode::OK, "{signed}");
            for answer in [created, signed] {
                let told = answer["broadcast"]["notSettled"].as_str();
                let told = told.unwrap_or_else(|| panic!("no word of it: {answer}"));
                for words in [
                    answer["txid"].as_str().unwrap(),
                    "Bitails, WoC",
                    "may still be mined",
                    "DO NOT PAY AGAIN",
                ] {
                    assert!(told.contains(words), "{words}: {told}");
                }
                assert!(!told.contains("another transaction"), "{told}");
                assert_eq!(told.contains("arcTaal"), !refuses, "{told}");
            }
        }
    }
}

/// A payment the wallet failed while a broadcaster had not answered
/// (`release`) may still be mined: the door does not answer that it was
/// rejected, which a client reads as leave to pay again.
#[tokio::test]
async fn a_payment_failed_with_a_broadcaster_silent_is_not_answered_as_rejected() {
    let w = World::new(Presence::FailedUnanswered, false).await;
    let (status, answer) = w.create(json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let txid = answer["txid"].as_str().unwrap();
    assert_eq!(word_of(&w, txid).await.as_deref(), Some("failed"));
    let broadcast = &answer["broadcast"];
    let told = broadcast["notSettled"].as_str().unwrap();
    assert!(told.contains("DO NOT PAY AGAIN"), "{told}");
    assert_eq!(broadcast["word"], "built", "{answer}");
    assert_eq!(broadcast["request"], "invalid", "{answer}");
}

/// A payment queued for a later send was never handed over: nothing became of
/// it, and it carries no such word.
#[tokio::test]
async fn a_payment_queued_for_a_later_send_is_not_told_as_handed_over() {
    let w = World::new(Presence::Absent, false).await;
    let options = json!({"acceptDelayedBroadcast": true});
    let (status, answer) = w.create(options).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["sendWithResults"][0]["status"], "sending");
    assert_eq!(answer["broadcast"]["word"], "built", "{answer}");
    assert!(answer["broadcast"].get("notSettled").is_none(), "{answer}");
}

#[tokio::test]
async fn rejection_outcome_eq_to_ne_mutant() {
    retired_broadcast().await;
}

#[tokio::test]
async fn rejection_failed_status_eq_to_ne_mutant() {
    retired_broadcast().await;
}

#[tokio::test]
async fn rejection_and_to_or_mutant_keeps_a_concurrent_acceptance() {
    let w = World::new(Presence::Absent, true).await;
    let (status, answer) = w.create(json!({})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let txid = answer["txid"].as_str().unwrap();
    assert!(w.seen(txid).await.iter().any(|s| s == "accepted"));
    assert_ne!(
        super::super::super::broadcast_follow_up::tx_status(w.wallet.storage(), txid)
            .await
            .as_deref(),
        Some("failed")
    );
    assert!(w.calls.probes.load(Ordering::SeqCst) >= 2);
}

async fn sending_guard(sign: bool, no_send: bool) {
    let w = World::new(Presence::Unknown, false).await;
    if no_send {
        // Model another actor queuing the transaction before the answer:
        // the result has no sending entry, even though post_word has a row.
        sqlx::query(
            "CREATE TRIGGER queue_no_send AFTER INSERT ON proven_tx_reqs \
            WHEN NEW.status = 'nosend' BEGIN UPDATE proven_tx_reqs SET status = 'unsent' \
            WHERE proven_tx_req_id = NEW.proven_tx_req_id; END",
        )
        .write_on(w.wallet.storage())
        .await
        .unwrap();
    }
    let options = json!({"noSend": no_send});
    let (status, answer) = if sign {
        w.signed(options).await
    } else {
        w.create(options).await
    };
    assert_eq!(status, StatusCode::OK, "{answer}");
    let results = answer["sendWithResults"].as_array().unwrap();
    assert_eq!(
        results.iter().any(|r| r["status"] == "sending"),
        !no_send,
        "{answer}"
    );
    assert_eq!(answer.get("broadcast").is_some(), !no_send, "{answer}");
    if no_send {
        let txid = answer["txid"].as_str().unwrap();
        assert!(
            super::super::super::post_word::post_word(
                w.wallet.storage(),
                w.wallet.identity_key(),
                txid
            )
            .await
            .is_some(),
            "the queued row must expose a guard forced to true"
        );
    } else {
        assert_eq!(answer["broadcast"]["word"], "built");
    }
}

#[tokio::test]
async fn create_sending_guard_true_and_false_mutants() {
    sending_guard(false, false).await;
    sending_guard(false, true).await;
}

/// BRC-100 defers this held caller input's script by length at createAction,
/// then supplies it at signAction. Toolbox #211 follows the reference's
/// completeSignedTransaction.ts:19 at edf6e03: allocated or already-scripted
/// inputs cannot take a caller spend. The sending guard's claim is unchanged.
#[tokio::test]
async fn sign_sending_guard_deferred_caller_input_true_and_false_mutants() {
    sending_guard(true, false).await;
    sending_guard(true, true).await;
}

fn mapped_options(request: &Value) -> CreateActionOptions {
    let mapped = serde_json::from_value(request.clone()).unwrap();
    create_action_args(mapped).unwrap().0.options.unwrap()
}

#[tokio::test]
async fn delete_accept_delayed_broadcast_option_mutant() {
    for delayed in [false, true] {
        let w = World::new(Presence::Seen, false).await;
        let request = w.request(&json!({"acceptDelayedBroadcast": delayed}));
        assert_eq!(
            mapped_options(&request).accept_delayed_broadcast,
            Some(delayed)
        );
        let (status, answer) = w.serve("/createAction", request).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(w.calls.posts.load(Ordering::SeqCst) > 0, !delayed);
    }
}

#[tokio::test]
async fn delete_randomize_outputs_option_mutant() {
    let w = World::new(Presence::Seen, false).await;
    let request = w.request(&json!({"noSend": true, "randomizeOutputs": false}));
    // Toolbox 0.13.0 currently preserves order even without this option.
    // Assert the exact argument too, so its omission cannot pass by accident.
    assert_eq!(mapped_options(&request).randomize_outputs, Some(false));
    let (status, answer) = w.serve("/createAction", request).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let bytes: Vec<u8> = serde_json::from_value(answer["tx"].clone()).unwrap();
    let beef = Beef::from_binary(&bytes).unwrap();
    let tx = beef
        .find_atomic_transaction(answer["txid"].as_str().unwrap().parse().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(tx.outputs()[0].locking_script.to_hex(), "51");
    assert_eq!(tx.outputs()[1].locking_script.to_hex(), "52");
}

#[tokio::test]
async fn delete_protocol_security_level_zero_arm_mutant() {
    let protocol = parse_protocol_id(&json!([0, "name"])).unwrap();
    assert_eq!(protocol.security_level, SecurityLevel::Silent);
    let w = World::new(Presence::Seen, false).await;
    let (status, answer) = w
        .serve(
            "/getPublicKey",
            json!({
                "protocolID": [0, "names"], "keyID": "witness", "counterparty": "self"
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(PublicKey::from_hex(answer["publicKey"].as_str().unwrap()).is_ok());
}

/// BRC-100 0100.md:718, 745, 769: the reference stays `Base64String` through
/// the served create/sign/abort flow (toolbox #285, bsv-rs #105).
#[tokio::test]
async fn deferred_reference_round_trips_create_sign_and_abort_as_base64() {
    let w = World::new(Presence::Unknown, false).await;
    let mut request = w.request(&json!({"signAndProcess": false, "noSend": true}));
    request["inputs"][0] =
        json!({"outpoint": format!("{}.0", w.funding), "unlockingScriptLength": 1});
    let (status, created) = w.serve("/createAction", request).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let reference = created["signableTransaction"]["reference"]
        .as_str()
        .unwrap();
    let raw = bsv_sdk::primitives::from_base64(reference).unwrap();
    assert_eq!(raw.len(), 12);
    assert_eq!(bsv_sdk::primitives::to_base64(&raw), reference);
    let stored: String =
        sqlx::query_scalar("SELECT reference FROM transactions WHERE status = 'unsigned'")
            .fetch_one(w.wallet.storage().pool())
            .await
            .unwrap();
    assert_eq!(stored, reference);
    let (status, signed) = w
        .serve(
            "/signAction",
            json!({
                "reference": reference,
                "spends": {"0": {"unlockingScript": "51"}},
                "options": {"noSend": true}
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{signed}");
    assert!(signed["txid"].is_string(), "{signed}");
    let (status, aborted) = w
        .serve("/abortAction", json!({"reference": reference}))
        .await;
    assert_eq!(status, StatusCode::OK, "{aborted}");
    assert_eq!(aborted["aborted"], true);
    assert_eq!(w.calls.posts.load(Ordering::SeqCst), 0);
}
