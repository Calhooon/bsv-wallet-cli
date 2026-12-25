//! Who may send a prepared payment (#147): the origin that prepared it, with
//! the bearer token or without. To any other origin it is a txid this wallet does not know: the
//! same status and the same body, whatever the payment's state, and nothing
//! of its coins. An origin whose spending grant is revoked sends nothing; one
//! whose payment was granted once sends that payment. Beside them, what a
//! send refuses of its own: a payment whose request ended, and a scoped
//! `allowPending` naming a coin the call could not spend, with no reason
//! given to a call that asked no spending power.
//!
//! The `funded` world, as `send_with` uses it: its broadcaster is a local
//! stub that logs every post.

use axum::Router;
use bsv_wallet_cli::server::{self, ServerConfig};
use bsv_wallet_cli::spend_gate::{self, GateOptions};
use bsv_wallet_cli::store::origin_grants::{self as grants, Answer, Granting, Power, Reach, Reply};
use bsv_wallet_toolbox::WriteOne;
use serde_json::{json, Value};
use tower::ServiceExt;

use super::recorder::{post, ORIGIN, ORIGINATOR};
use super::send_with::{
    freeze_the_coin_of, posts, prepare, status_of, store, submit, template, Output,
};
use super::worlds::{World, UNKNOWN};
use crate::wire_support::on_runtime;

/// Another listed origin.
const OTHER: &str = "http://app.example";
/// An origin no list names: asked per power.
const PAGE: &str = "http://page.example";
const PAGES: &str = "page.example";
const BEARER: &str = "a-test-bearer";

/// `body` posted to `path` of `router` by `origin`.
async fn by(router: &Router, origin: &str, path: &str, body: Value) -> (u16, Value) {
    let mut request = post(path, body);
    request.headers.insert("origin".into(), origin.into());
    let bearer = format!("Bearer {BEARER}");
    request.headers.insert("authorization".into(), bearer);
    let response = router.clone().oneshot(request.to_http()).await.unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await;
    (status, serde_json::from_slice(&bytes.unwrap()).unwrap())
}

/// The txid of the payment `origin` prepares.
async fn prepared_by(router: &Router, origin: &str) -> String {
    txid_of(&by(router, origin, "/createAction", prepare()).await)
}

fn txid_of(answer: &(u16, Value)) -> String {
    assert_eq!(answer.0, 200, "{}", answer.1);
    answer.1["txid"].as_str().unwrap().to_string()
}

/// A payment the owner prepared by a command: the gate's own door, with no
/// origin.
async fn prepared_by_a_command(world: &World) -> String {
    let wallet = &world.wallet;
    let args = serde_json::from_value(json!({
        "description": "prepared by a command", "outputs": [{"lockingScript": super::worlds::P2PKH,
            "satoshis": 1_000, "outputDescription": "an output"}],
        "options": {"noSend": true, "randomizeOutputs": false}
    }));
    let gate = GateOptions::default();
    let made = spend_gate::create_action(wallet, args.unwrap(), "bsv-wallet", &gate).await;
    made.unwrap_or_else(|e| panic!("{e}"))
        .txid
        .unwrap()
        .to_string()
}

/// A payment beside which `named` is sent.
fn beside(named: &str) -> Value {
    json!({"description": "a payment beside it", "outputs": [{"lockingScript":
        super::worlds::P2PKH, "satoshis": 700, "outputDescription": "an output"}],
        "options": {"sendWith": [named], "acceptDelayedBroadcast": false}})
}

/// The answer's status and body with the txid it was asked for blanked.
fn blank(answer: &(u16, Value), txid: &str) -> (u16, String) {
    (answer.0, answer.1.to_string().replace(txid, "<named>"))
}

/// The word an answer gives `txid`.
fn word_of(answer: &(u16, Value), txid: &str) -> Value {
    assert_eq!(answer.0, 200, "{}", answer.1);
    let results = answer.1["sendWithResults"].as_array().unwrap();
    let of = |r: &&Value| r["txid"] == txid;
    results.iter().find(of).unwrap()["status"].clone()
}

/// Whether a post of `txid` reached the broadcaster.
fn posted(world: &World, txid: &str) -> bool {
    let named = |post: &(String, Vec<String>)| post.1.iter().any(|t| t == txid);
    posts(world).iter().any(named)
}

/// Another origin's payment and a command's, prepared, then with a coin
/// frozen, then sent by the one that may: each time, to an origin that did
/// not prepare it, it is what a txid the wallet does not know is.
#[test]
fn a_payment_another_prepared_is_a_txid_this_wallet_does_not_know() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let router = &world.router;
        let theirs = prepared_by(router, ORIGIN).await;
        let command = prepared_by_a_command(&world).await;
        let unknown = by(router, OTHER, "/createAction", submit(UNKNOWN)).await;
        assert_eq!(word_of(&unknown, UNKNOWN), "failed");
        let unknown = blank(&unknown, UNKNOWN);
        let before = store(&world).await;
        for txid in [&theirs, &command] {
            let answer = by(router, OTHER, "/createAction", submit(txid)).await;
            assert_eq!(blank(&answer, txid), unknown);
        }
        assert!(posts(&world).is_empty());
        assert_eq!(store(&world).await, before, "nothing moved");

        // A coin of each held: the refusal and its details are the caller's
        // own alone.
        for txid in [&theirs, &command] {
            let coin = freeze_the_coin_of(&world, txid).await;
            let answer = by(router, OTHER, "/createAction", submit(txid)).await;
            assert_eq!(blank(&answer, txid), unknown);
            if txid == &theirs {
                let own = by(router, ORIGIN, "/createAction", submit(txid)).await;
                assert_eq!((own.0, &own.1["code"]), (403, &json!("INPUT_NOT_OFFERED")));
                assert_eq!(own.1["held"][0]["outpoint"], coin);
            }
        }
        thaw(&world).await;

        // Beside a new action and at signAction, the new one alone is sent.
        for txid in [&theirs, &command] {
            let answer = by(router, OTHER, "/createAction", beside(txid)).await;
            assert_eq!(word_of(&answer, txid), "failed");
        }
        assert!(!posted(&world, &theirs) && !posted(&world, &command));

        // Sent by its own, it is taken: the other origin still learns nothing.
        let own = by(router, ORIGIN, "/createAction", submit(&theirs)).await;
        assert_eq!(word_of(&own, &theirs), "unproven");
        let answer = by(router, OTHER, "/createAction", submit(&theirs)).await;
        assert_eq!(blank(&answer, &theirs), unknown);
    });
}

/// `signAction` by an origin that did not prepare what it names, in the call
/// or when the action was made: the action is signed and sent, the named
/// payment is `failed` and stays as it was.
#[test]
fn a_sign_action_does_not_send_what_another_prepared() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let router = &world.router;
        let theirs = prepared_by(router, OTHER).await;
        // The harness's own origin makes both actions; the first names the
        // payment there, the second at the signing.
        let at_the_making = template(&world, json!([theirs])).await;
        let at_the_signing = template(&world, json!([])).await;
        let now = json!({"acceptDelayedBroadcast": false});
        let naming = json!({"sendWith": [theirs], "acceptDelayedBroadcast": false});
        for (reference, options) in [(at_the_making, now), (at_the_signing, naming)] {
            let body = json!({"reference": reference, "spends": {}, "options": options});
            let answer = by(router, ORIGIN, "/signAction", body).await;
            assert_eq!(word_of(&answer, &theirs), "failed");
            assert!(posted(&world, &txid_of(&answer)));
        }
        assert!(!posted(&world, &theirs));
        let status = status_of(&store(&world).await, &theirs);
        assert_eq!(status.as_deref(), Some("nosend"));
    });
}

/// Under a bearer token a caller is still its origin: to another listed
/// origin and to one with no grant, each holding it, another's payment and a
/// command's are txids the wallet does not know. The origin that prepared one
/// sends it.
#[test]
fn the_bearer_never_stands_in_for_the_origin_that_prepared() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let theirs = prepared_by(&world.router, ORIGIN).await;
        let command = prepared_by_a_command(&world).await;
        let config = ServerConfig {
            auth_token: Some(BEARER.to_string()),
            settings: crate::wire_support::quiet_config(),
            ..ServerConfig::admitting(["app.example", ORIGINATOR]).unwrap()
        };
        let guarded = server::make_router(world.wallet.clone(), config);
        let before = store(&world).await;
        for origin in [OTHER, PAGE] {
            let unknown = by(&guarded, origin, "/createAction", submit(UNKNOWN)).await;
            assert_eq!(word_of(&unknown, UNKNOWN), "failed");
            for txid in [&theirs, &command] {
                let answer = by(&guarded, origin, "/createAction", submit(txid)).await;
                assert_eq!(blank(&answer, txid), blank(&unknown, UNKNOWN), "{origin}");
            }
        }
        assert!(posts(&world).is_empty());
        assert_eq!(store(&world).await, before, "nothing moved");

        let own = by(&guarded, ORIGIN, "/createAction", submit(&theirs)).await;
        assert_eq!(word_of(&own, &theirs), "unproven");
        assert!(posted(&world, &theirs));
    });
}

/// The owner's answer to the one open request.
async fn answer_once(world: &World) {
    let storage = world.wallet.storage();
    for _ in 0..500 {
        let open: Option<i64> = sqlx::query_scalar(
            "SELECT pending_id FROM origin_pending WHERE answered_at IS NULL LIMIT 1",
        )
        .fetch_optional(storage.pool())
        .await
        .unwrap();
        if let Some(id) = open {
            let reply = Reply {
                answer: Answer::Once,
                expiry: 0,
                amount: None,
            };
            let now = chrono::Utc::now().timestamp();
            grants::answer(storage, id, &reply, now).await.unwrap();
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no request was opened");
}

/// A page whose prepare was granted once, holding no standing grant, sends
/// that payment and is asked nothing. A page whose spending grant is revoked
/// is refused at a send as at a spend, at both doors, its own payment too.
#[test]
fn a_page_sends_what_was_granted_once_and_nothing_once_revoked() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let router = world.router.clone();
        let storage = world.wallet.storage();
        grants::ensure(storage).await.unwrap();
        let call = tokio::spawn({
            let router = router.clone();
            async move { by(&router, PAGE, "/createAction", prepare()).await }
        });
        answer_once(&world).await;
        let once = txid_of(&call.await.unwrap());
        let answer = by(&router, PAGE, "/createAction", submit(&once)).await;
        assert_eq!(word_of(&answer, &once), "unproven");

        let now = chrono::Utc::now().timestamp();
        let granting = Granting {
            originator: PAGES,
            power: &Power::Spending,
            amount: Some(100_000),
            expiry: 0,
        };
        grants::grant(storage, &granting, now).await.unwrap();
        let own = prepared_by(&router, PAGE).await;
        let mut unsigned = prepare();
        unsigned["options"] = json!({"signAndProcess": false, "randomizeOutputs": false});
        let (_, made) = by(&router, PAGE, "/createAction", unsigned).await;
        let reference = &made["signableTransaction"]["reference"];
        grants::revoke(storage, PAGES, &Reach::Every, now)
            .await
            .unwrap();
        let before = store(&world).await;
        let sign = json!({"reference": reference, "spends": {},
            "options": {"sendWith": [own], "acceptDelayedBroadcast": false}});
        let spend = by(&router, PAGE, "/createAction", prepare()).await;
        assert_eq!(
            (spend.0, &spend.1["code"]),
            (400, &json!("ERR_PERMISSION_DENIED"))
        );
        for (path, body) in [("/createAction", submit(&own)), ("/signAction", sign)] {
            assert_eq!(by(&router, PAGE, path, body).await, spend, "{path}");
        }
        assert_eq!(store(&world).await, before);
        assert!(!posted(&world, &own));
    });
}

/// Undo `freeze_the_coin_of`.
async fn thaw(world: &World) {
    sqlx::query("DELETE FROM frozen_outpoints")
        .write_on(world.wallet.storage())
        .await
        .unwrap();
}

/// A payment whose request reads `invalid` or `doubleSpend` while its
/// transaction still reads `nosend` is not sent, alone or beside a new action.
#[test]
fn a_payment_whose_request_ended_is_not_sent() {
    on_runtime(|| async {
        for ended in ["invalid", "doubleSpend"] {
            let world = World::build("funded").await;
            let router = &world.router;
            let txid = prepared_by(router, ORIGIN).await;
            sqlx::query("UPDATE proven_tx_reqs SET status = ? WHERE txid = ?")
                .bind(ended)
                .bind(&txid)
                .write_on(world.wallet.storage())
                .await
                .unwrap();
            for body in [submit(&txid), beside(&txid)] {
                let answer = by(router, ORIGIN, "/createAction", body).await;
                assert_eq!(word_of(&answer, &txid), "failed", "{ended}");
            }
            assert!(!posted(&world, &txid), "{ended}");
        }
    });
}

/// The coins of the prepared payment `txid` a scoped word cannot reach: one
/// it spends and its own change.
async fn coins_of(world: &World, txid: &str) -> [String; 2] {
    let store = store(world).await;
    let spent = |o: &&Output| o.4.as_deref() == Some(txid);
    let change = |o: &&Output| o.0 == txid && o.2 != 1_000;
    let spent = store.outputs.iter().find(spent).unwrap();
    let change = store.outputs.iter().find(change).unwrap();
    [spent, change].map(|o| format!("{}:{}", o.0, o.1))
}

/// `body` under a scoped `allowPending` naming `coin`.
fn scoped(mut body: Value, coin: &str) -> Value {
    body["allowPending"] = json!({"received": [coin]});
    body
}

/// A call that asks no spending power, one that only sends or one whose
/// outputs sum to 0, has a scoped `allowPending` judged as any other call's,
/// and is told which coin was refused and never why: a coin of another's
/// prepared payment is answered as one the wallet does not know. A call that
/// was admitted to spend reads the reason.
#[test]
fn a_refused_scope_gives_its_reason_to_a_spender_alone() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let router = &world.router;
        let theirs = prepared_by(router, ORIGIN).await;
        let before = store(&world).await;
        let [spent, change] = coins_of(&world, &theirs).await;
        let nowhere = format!("{UNKNOWN}:0");

        let mut nothing_paid = prepare();
        nothing_paid["outputs"][0]["satoshis"] = json!(0);
        for origin in [PAGE, ORIGIN] {
            for body in [submit(UNKNOWN), submit(&theirs), nothing_paid.clone()] {
                for coin in [&nowhere, &spent, &change] {
                    let answer = by(router, origin, "/createAction", scoped(body.clone(), coin));
                    let message = format!(
                        "Invalid argument: allowPending: received names {coin}, which is not \
                         a received coin this wallet could spend under it"
                    );
                    let refused = json!({"code": "VALIDATION_ERROR", "message": message});
                    assert_eq!(answer.await, (400, refused), "{origin} {body}");
                }
            }
        }

        for (coin, why) in [
            (&nowhere, "not a coin of this wallet".to_string()),
            (&spent, format!("spent by {theirs}")),
            (
                &change,
                "own change of an action of this wallet".to_string(),
            ),
        ] {
            let (status, answer) =
                by(router, ORIGIN, "/createAction", scoped(prepare(), coin)).await;
            assert_eq!((status, &answer["code"]), (400, &json!("VALIDATION_ERROR")));
            let message = answer["message"].as_str().unwrap();
            assert!(message.contains(&why), "{message}");
        }
        assert_eq!(store(&world).await, before);
        assert!(posts(&world).is_empty());
    });
}
