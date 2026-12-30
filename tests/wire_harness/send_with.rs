//! The reference's paying client through the HTTP door (#147): its two
//! wallet calls (`AuthFetch.ts`, ts-stack `57c5f13`, `@bsv/sdk` from
//! 4.1.0): `createAction` with `noSend: true` and
//! `acceptDelayedBroadcast: false`, then `createAction` with
//! `options.sendWith: [txid]` and no inputs or outputs, which the client
//! requires to answer exactly one `unproven` result. The second call sends
//! the prepared payment and builds nothing; `signAction` naming a prepared
//! payment posts it with the signed one. Every coin a named payment spends
//! passes the spend gate again first: one that is held refuses the call,
//! with nothing sent. `noSendChange` is refused by name, 501
//! `SEND_WITH_NOT_SUPPORTED`.
//!
//! Each case runs in the `funded` world (its coins mined, its headers a
//! local stub, every proxy closed: `quiet_environment`), whose one
//! broadcaster is the world's local ARC stub; the stub logs every request
//! it takes, and the cases count them. `acceptDelayedBroadcast` is always
//! named: a `sendWith` alone that leaves it out is sent at once.

use axum::body::to_bytes;
use bsv_wallet_toolbox::WriteOne;
use serde_json::{json, Value};
use sqlx::Row;
use tower::ServiceExt;

use super::recorder::post;
use super::worlds::{World, P2PKH};
use crate::wire_support::on_runtime;

/// The payment the reference's client prepares: one output, its
/// satoshis well under the funded world's largest coin (50,000), so the
/// toolbox takes that coin and makes change.
const PAYMENT: u64 = 1_000;

/// The requests the world's ARC took so far: (path, txids carried).
pub(super) fn posts(world: &World) -> Vec<(String, Vec<String>)> {
    world.arc_posts.lock().unwrap().clone()
}

/// `body` posted to `path` through the world's router: the status and
/// the JSON body.
async fn call(world: &World, path: &str, body: Value) -> (u16, Value) {
    let response = world
        .router
        .clone()
        .oneshot(post(path, body).to_http())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// The reference's call 1: the payment prepared, signed, not sent.
pub(super) fn prepare() -> Value {
    json!({
        "description": "wire paid request",
        "outputs": [{"lockingScript": P2PKH, "satoshis": PAYMENT,
                     "outputDescription": "HTTP request payment"}],
        "options": {"randomizeOutputs": false, "noSend": true, "acceptDelayedBroadcast": false}
    })
}

/// The reference's call 2 (`submitPreparedPayment`), naming `txid`.
pub(super) fn submit(txid: &str) -> Value {
    json!({
        "description": "Submit prepared HTTP payment",
        "options": {"sendWith": [txid], "acceptDelayedBroadcast": false}
    })
}

/// An output as the cases read it: its transaction's txid, vout, satoshis,
/// spendable, its spender's txid.
pub(super) type Output = (String, i64, i64, bool, Option<String>);

/// The store as the cases read it: every transaction (txid, status), every
/// output (its transaction's txid, vout, satoshis, spendable, its
/// spender's txid), every proof request (txid, status).
#[derive(Debug, PartialEq, Eq, Clone)]
pub(super) struct Store {
    transactions: Vec<(String, String)>,
    pub(super) outputs: Vec<Output>,
    requests: Vec<(String, String)>,
}

pub(super) async fn store(world: &World) -> Store {
    let pool = world.wallet.storage().pool();
    let transactions =
        sqlx::query("SELECT COALESCE(txid, ''), status FROM transactions ORDER BY transaction_id")
            .fetch_all(pool)
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
    let outputs = sqlx::query(
        "SELECT COALESCE(t.txid, ''), o.vout, o.satoshis, o.spendable, s.txid \
         FROM outputs o JOIN transactions t ON t.transaction_id = o.transaction_id \
         LEFT JOIN transactions s ON s.transaction_id = o.spent_by ORDER BY o.output_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .iter()
    .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4)))
    .collect();
    let requests = sqlx::query("SELECT txid, status FROM proven_tx_reqs ORDER BY proven_tx_req_id")
        .fetch_all(pool)
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    Store {
        transactions,
        outputs,
        requests,
    }
}

/// The status the store holds for `txid`.
pub(super) fn status_of(store: &Store, txid: &str) -> Option<String> {
    store
        .transactions
        .iter()
        .find(|(t, _)| t == txid)
        .map(|(_, s)| s.clone())
}

/// The outputs `txid` spends, as (their txid, vout, satoshis, spendable).
fn spent_by(store: &Store, txid: &str) -> Vec<(String, i64, i64, bool)> {
    store
        .outputs
        .iter()
        .filter(|o| o.4.as_deref() == Some(txid))
        .map(|o| (o.0.clone(), o.1, o.2, o.3))
        .collect()
}

/// The prepared payment (call 1): its txid, with no post made.
async fn prepared(world: &World) -> (String, Value) {
    let (status, body) = call(world, "/createAction", prepare()).await;
    assert_eq!(status, 200, "call 1: {body}");
    assert!(posts(world).is_empty(), "call 1 posts nothing");
    let txid = body["txid"].as_str().unwrap().to_string();
    (txid, body)
}

/// `body` posted to `/createAction` as the payer's call 2 sends exactly
/// `txid`: `sendWithResults` alone, one entry, `status`; no transaction
/// row, no output row, no coin taken.
async fn sends_exactly(world: &World, body: Value, txid: &str, status: &str) {
    let before = store(world).await;
    let (code, served) = call(world, "/createAction", body).await;
    assert_eq!(code, 200, "{served}");
    assert_eq!(
        served,
        json!({"sendWithResults": [{"txid": txid, "status": status}]})
    );
    let after = store(world).await;
    assert_eq!(after.transactions.len(), before.transactions.len());
    assert_eq!(after.outputs.len(), before.outputs.len());
    assert_eq!(spent_by(&after, txid), spent_by(&before, txid));
    let taken = |s: &Store| s.outputs.iter().filter(|o| o.4.is_some()).count();
    assert_eq!(taken(&after), taken(&before), "no coin taken");
}

/// The tracker's stored word for `txid`, as `GET /tx/{txid}` answers it.
async fn word(world: &World, txid: &str) -> Value {
    let request = super::recorder::get(&format!("/tx/{txid}")).to_http();
    let response = world.router.clone().oneshot(request).await.unwrap();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice::<Value>(&bytes).unwrap()["word"].clone()
}

/// The library's own `the_payers_two_calls_send_exactly_the_payment`, at
/// this door.
#[test]
fn the_payers_two_calls_send_exactly_the_payment() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (txid, _) = prepared(&world).await;
        assert_eq!(word(&world, &txid).await, "built");

        sends_exactly(&world, submit(&txid), &txid, "unproven").await;
        let posted = posts(&world);
        assert_eq!(posted.len(), 1, "one post: {posted:?}");
        assert_eq!(posted[0].1.last(), Some(&txid), "{posted:?}");
        let after = store(&world).await;
        assert_eq!(status_of(&after, &txid).as_deref(), Some("unproven"));
        assert_eq!(
            word(&world, &txid).await,
            "seen",
            "the take is heard at the door"
        );

        // Named again: already taken, nothing posted a second time.
        sends_exactly(&world, submit(&txid), &txid, "unproven").await;
        assert_eq!(posts(&world).len(), 1);
    });
}

/// A delayed send is queued: `sending`, nothing posted by the call.
#[test]
fn a_delayed_send_with_alone_is_queued() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (txid, _) = prepared(&world).await;
        let body = json!({"description": "queue a payment",
            "options": {"sendWith": [txid], "acceptDelayedBroadcast": true}});
        sends_exactly(&world, body, &txid, "sending").await;
        assert!(posts(&world).is_empty());
        let after = store(&world).await;
        assert_eq!(status_of(&after, &txid).as_deref(), Some("sending"));
    });
}

/// Two payments sent together, and a broadcaster whose double spend names the
/// first of them whatever it was posted (#746): neither is ended, no coin of
/// either is free, and what is said of the second is no word about it.
#[test]
fn a_double_spend_that_names_another_member_ends_neither() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (first, _) = prepared(&world).await;
        let (_, body) = call(&world, "/createAction", prepare()).await;
        let second = body["txid"].as_str().unwrap().to_string();
        let coins = |s: &Store| [spent_by(s, &first), spent_by(s, &second)];
        let before = coins(&store(&world).await);
        let naming = (super::arc_stub::DOUBLE_SPEND_OF.into(), vec![first.clone()]);
        world.arc_posts.lock().unwrap().push(naming);
        let send = json!({"description": "send both",
            "options": {"sendWith": [first, second], "acceptDelayedBroadcast": false}});
        let (code, served) = call(&world, "/createAction", send).await;
        println!("BATCH {code} {served}; posts {:?}", posts(&world));
        assert_eq!(code, 200, "{served}");
        let after = store(&world).await;
        assert_eq!(coins(&after), before, "no coin freed");
        let mut said = Vec::new();
        for txid in [&first, &second] {
            assert_eq!(status_of(&after, txid).as_deref(), Some("sending"));
            let hint: Option<String> = sqlx::query_scalar(
                "SELECT group_concat(json_extract(n.value, '$.outcome')) FROM proven_tx_reqs r, \
                 json_each(r.history, '$.notes') n WHERE r.txid = ?",
            )
            .bind(txid)
            .fetch_one(world.wallet.storage().pool())
            .await
            .unwrap();
            said.push(hint.unwrap_or_default());
        }
        println!("BATCH said {said:?}");
        assert_eq!(said, ["doubleSpend", "serviceError"]);
    });
}

/// Her abort frees the coins, and a `sendWith` naming the aborted payment,
/// or one that is not this wallet's, answers `failed` with nothing posted.
#[test]
fn an_aborted_or_unknown_payment_is_not_sent() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (txid, _) = prepared(&world).await;
        let reserved = spent_by(&store(&world).await, &txid);
        assert_eq!(reserved.len(), 1, "{reserved:?}");
        abort_frees(&world, &txid, &reserved[0]).await;
        for named in [txid.as_str(), super::worlds::UNKNOWN] {
            sends_exactly(&world, submit(named), named, "failed").await;
            assert_ne!(word(&world, named).await, "seen");
        }
        assert_eq!(posts(&world).len(), 1, "the ordinary payment's alone");
    });
}

/// The feed's `frozen` event on the coin `txid` spends, as the host
/// records it.
pub(super) async fn freeze_the_coin_of(world: &World, txid: &str) -> String {
    let coin = spent_by(&store(world).await, txid)[0].clone();
    let frozen = sqlx::query(
        "INSERT INTO frozen_outpoints (txid, vout, cursor, frozen_at) VALUES (?, ?, 1, 1)",
    )
    .bind(&coin.0)
    .bind(coin.1)
    .write_on(world.wallet.storage())
    .await
    .unwrap();
    assert_eq!(frozen.rows_affected(), 1);
    format!("{}.{}", coin.0, coin.1)
}

/// `body` at `path` is refused by the spend gate naming `coin`; nothing is
/// posted and the store is as it was.
async fn held(world: &World, path: &str, body: Value, coin: &str) {
    let before = store(world).await;
    let (status, served) = call(world, path, body).await;
    assert_eq!(status, 403, "{served}");
    assert_eq!(served["code"], "INPUT_NOT_OFFERED");
    assert_eq!(served["held"].as_array().unwrap().len(), 1, "{served}");
    assert_eq!(served["held"][0]["outpoint"], coin);
    assert_eq!(served["held"][0]["reason"], "frozen: never offered");
    assert!(posts(world).is_empty(), "nothing posted");
    assert_eq!(store(world).await, before, "nothing built, signed or sent");
}

/// A payment the gate held back since it was prepared is not sent around the
/// gate, by any of the four ways a `sendWith` is named: alone, beside a new
/// payment, at `signAction`, and at the `createAction` whose unsigned action
/// `signAction` then signs naming nothing.
#[test]
fn a_payment_the_gate_holds_is_not_sent() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (txid, _) = prepared(&world).await;
        let named = json!({"sendWith": [txid], "acceptDelayedBroadcast": false});
        // Before the freeze: an unsigned action that names the payment, and
        // one that names nothing.
        let naming = template(&world, json!([txid])).await;
        let plain = template(&world, json!([])).await;
        let coin = freeze_the_coin_of(&world, &txid).await;

        held(&world, "/createAction", submit(&txid), &coin).await;
        let beside = json!({"description": "a payment beside it", "outputs": [
            {"lockingScript": P2PKH, "satoshis": PAYMENT, "outputDescription": "an output"}],
            "options": named});
        held(&world, "/createAction", beside, &coin).await;
        let sign = json!({"reference": plain, "spends": {}, "options": named});
        held(&world, "/signAction", sign, &coin).await;
        let sign = json!({"reference": naming, "spends": {},
            "options": {"acceptDelayedBroadcast": false}});
        held(&world, "/signAction", sign, &coin).await;

        // The refused action is still pending: signed alone, it is sent.
        let alone = json!({"reference": naming, "spends": {},
            "options": {"sendWith": [], "acceptDelayedBroadcast": false}});
        let (status, body) = call(&world, "/signAction", alone).await;
        assert_eq!(status, 200, "{body}");
        let after = store(&world).await;
        assert_eq!(status_of(&after, &txid).as_deref(), Some("nosend"));
    });
}

/// Her abort of `txid` by its txid (the reference client's own
/// `abortAction({reference: txid})`) succeeds, `coin` is spendable again,
/// and a following ordinary createAction spends it: only the freed coin
/// (50,000) covers 45,000.
async fn abort_frees(world: &World, txid: &str, coin: &(String, i64, i64, bool)) {
    let (status, aborted) = call(world, "/abortAction", json!({"reference": txid})).await;
    assert_eq!(
        (status, &aborted["aborted"]),
        (200, &json!(true)),
        "{aborted}"
    );
    let freed = store(world).await;
    assert!(spent_by(&freed, txid).is_empty());
    assert!(freed
        .outputs
        .iter()
        .any(|o| (&o.0, o.1, o.2, o.3, &o.4) == (&coin.0, coin.1, coin.2, true, &None)));

    let (status, spent) = call(
        world,
        "/createAction",
        json!({"description": "wire after the abort", "outputs": [
            {"lockingScript": P2PKH, "satoshis": 45_000, "outputDescription": "an output"}],
            "options": {"randomizeOutputs": false}}),
    )
    .await;
    assert_eq!(status, 200, "{spent}");
    let spender = spent["txid"].as_str().unwrap();
    let spends = spent_by(&store(world).await, spender);
    assert!(
        spends.iter().any(|o| (&o.0, o.1) == (&coin.0, coin.1)),
        "{spends:?}"
    );
    assert_eq!(posts(world).len(), 1);
}

#[test]
fn no_send_change_is_refused_by_name() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (prepared_txid, prepared_body) = prepared(&world).await;
        let named = prepared_body["noSendChange"][0]
            .as_str()
            .unwrap()
            .to_string();
        assert!(named.starts_with(&prepared_txid));
        let before = store(&world).await;
        let (status, served) = call(
            &world,
            "/createAction",
            json!({
                "description": "wire chained payment",
                "outputs": [{"lockingScript": P2PKH, "satoshis": PAYMENT,
                             "outputDescription": "a second payment"}],
                "options": {"randomizeOutputs": false, "noSend": true,
                            "acceptDelayedBroadcast": false, "noSendChange": [named]}
            }),
        )
        .await;
        assert_eq!(status, 501, "{served}");
        assert_eq!(served["code"], "SEND_WITH_NOT_SUPPORTED");
        let message = served["message"].as_str().unwrap();
        for said in [
            "createAction: noSendChange is not supported: ",
            "does not yet spend a prepared payment's change before that payment is sent",
            "Nothing was built or sent",
            "Send the prepared payment first",
        ] {
            assert!(message.contains(said), "{message}");
        }
        assert!(posts(&world).is_empty(), "nothing posted");
        assert_eq!(store(&world).await, before, "nothing built or stored");
        assert_eq!(
            status_of(&store(&world).await, &prepared_txid).as_deref(),
            Some("nosend")
        );
    });
}

#[test]
fn empty_lists_are_the_call_as_before() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (status, body) = call(
            &world,
            "/createAction",
            json!({
                "description": "wire empty lists",
                "outputs": [{"lockingScript": P2PKH, "satoshis": PAYMENT,
                             "outputDescription": "an output"}],
                "options": {"randomizeOutputs": false, "noSend": true,
                            "sendWith": [], "noSendChange": []}
            }),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let txid = body["txid"].as_str().unwrap();
        assert_eq!(
            status_of(&store(&world).await, txid).as_deref(),
            Some("nosend")
        );
        assert!(posts(&world).is_empty());
        let (status, body) = call(
            &world,
            "/createAction",
            json!({
                "description": "wire null lists",
                "outputs": [{"lockingScript": P2PKH, "satoshis": PAYMENT,
                             "outputDescription": "an output"}],
                "options": {"randomizeOutputs": false, "sendWith": null, "noSendChange": null}
            }),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(posts(&world).len(), 1);
    });
}

/// The funded world's unsigned template (`signAndProcess: false`) naming
/// `send_with`: its reference.
pub(super) async fn template(world: &World, send_with: Value) -> Value {
    let (status, template) = call(
        world,
        "/createAction",
        json!({
            "description": "wire template",
            "outputs": [{"lockingScript": P2PKH, "satoshis": PAYMENT,
                         "outputDescription": "an output"}],
            "options": {"signAndProcess": false, "randomizeOutputs": false,
                        "sendWith": send_with, "acceptDelayedBroadcast": false}
        }),
    )
    .await;
    assert_eq!(status, 200, "{template}");
    template["signableTransaction"]["reference"].clone()
}

#[test]
fn a_sign_action_naming_a_prepared_payment() {
    on_runtime(|| async {
        let world = World::build("funded").await;
        let (prepared_txid, _) = prepared(&world).await;
        let reference = template(&world, json!([])).await;
        let before = store(&world).await;

        let (status, body) = call(
            &world,
            "/signAction",
            json!({"reference": reference, "spends": {},
                   "options": {"sendWith": [prepared_txid], "acceptDelayedBroadcast": false}}),
        )
        .await;
        let after = store(&world).await;
        let made: Vec<_> = after
            .transactions
            .iter()
            .filter(|t| !before.transactions.iter().any(|b| b.0 == t.0))
            .cloned()
            .collect();
        let signed = body["txid"].as_str().unwrap_or_default().to_string();

        // The signed payment and the named one, each posted and taken, and
        // nothing made beyond the one asked.
        assert_eq!(status, 200, "{body}");
        let posted = posts(&world);
        for txid in [&signed, &prepared_txid] {
            let carried = |post: &&(String, Vec<String>)| post.1.contains(txid);
            assert_eq!(posted.iter().filter(carried).count(), 1, "{posted:?}");
        }
        assert_eq!(made, vec![(signed.clone(), "unproven".to_string())]);
        let mut named: Vec<_> = body["sendWithResults"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["txid"].as_str().unwrap(), r["status"].as_str().unwrap()))
            .collect();
        named.sort_unstable();
        let mut want = vec![
            (signed.as_str(), "unproven"),
            (prepared_txid.as_str(), "unproven"),
        ];
        want.sort_unstable();
        assert_eq!(named, want);
        for txid in [&signed, &prepared_txid] {
            assert_eq!(status_of(&after, txid).as_deref(), Some("unproven"));
            assert_eq!(word(&world, txid).await, "seen");
        }
    });
}
