//! WHAT HOLDS A PAYMENT, WHAT COMPLETES IT, AND WHICH BYTES ARE USED (#746),
//! at this wallet's doors, each road over a store of its own. T1 pays 1,000
//! from G. Each scene is a transcript, kept in `kept_and_mined.txt`.

use bsv_wallet_cli::broadcast_reconcile::{run_pass, ReconcileOptions};
use bsv_wallet_cli::broadcast_verify::BroadcastVerifier;
use bsv_wallet_cli::config::RefusedPaymentCoins;
use bsv_wallet_cli::refusal_hold::release::{Releaser, Verdict};
use bsv_wallet_cli::refusal_hold::{self, Road};
use bsv_wallet_cli::server::broadcast_follow_up::absent_untaken;
use bsv_wallet_cli::tracker_host::TickOptions;
use bsv_wallet_toolbox::services::{BlockHeader, GetRawTxResult};
use bsv_wallet_toolbox::{GetMerklePathResult, WalletStorageProvider, WriteOne};

use super::*;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
/// The height of the block that holds T1, or the payment that beat it.
const MINED_AT: u32 = 700_302;
/// A broadcaster's word that it refused a payment and keeps nothing of it.
const REFUSED_BY_ALL: &str = r#"{"txid":"x","txStatus":"REJECTED"}"#;
const NO_RECORD: &str = r#"{"error":"transaction not found"}"#;

/// The transcript is the one `kept_and_mined.txt` keeps under `name`.
fn told_as_kept(name: &str, told: &[String]) {
    let told = told.join("\n");
    println!("\n== {name}\n{told}\n== end");
    let scenes = include_str!("kept_and_mined.txt").split("== ");
    let mut scenes = scenes.filter_map(|scene| scene.split_once('\n'));
    let kept = scenes.find(|(of, _)| *of == name);
    assert_eq!(Some(told.as_str()), kept.map(|(_, lines)| lines.trim_end()));
}

/// A local service that gives every request `status` and `body`.
async fn answering(status: u16, body: &'static str) -> String {
    let status = axum::http::StatusCode::from_u16(status).unwrap();
    let app = axum::Router::new().fallback(move || async move {
        let json = [("content-type", "application/json")];
        (status, json, body)
    });
    wire_support::serve_local(app).await
}

/// Services that know `txid`, its bytes and its proof at [`MINED_AT`].
fn knowing(txid: &str, raw: Vec<u8>) -> MockWalletServices {
    let header = BlockHeader {
        version: 536_870_912,
        previous_hash: "0".repeat(64),
        merkle_root: txid.to_string(),
        time: 1_700_000_000,
        bits: 402_917_821,
        nonce: 7,
        hash: format!("{MINED_AT:064x}"),
        height: MINED_AT,
    };
    MockWalletServices::builder()
        .get_raw_tx_response(MockResponse::Success(GetRawTxResult {
            name: "mock".to_string(),
            txid: txid.to_string(),
            raw_tx: Some(raw),
            error: None,
            could_not_look: false,
        }))
        .get_merkle_path_response(MockResponse::Success(GetMerklePathResult {
            name: Some("mock".to_string()),
            merkle_path: Some(path_of(txid)),
            header: Some(header),
            error: None,
            notes: Vec::new(),
        }))
        .build()
}

/// The path of `txid`, alone in the block at [`MINED_AT`], in hex.
fn path_of(txid: &str) -> String {
    let path = MerklePath::from_coinbase_txid(txid.parse().unwrap(), MINED_AT);
    hex::encode(path.to_binary().unwrap())
}

fn tick(refused_coins: RefusedPaymentCoins) -> TickOptions {
    TickOptions {
        refused_coins,
        ..TickOptions::default()
    }
}

impl Over {
    /// The served doors with the callback door open.
    async fn beside_g(sql: &'static str) -> Self {
        let mut over = Self::new(Door::Served, true, false, sql).await;
        over.app = Self::doors(&over.wallet);
        over
    }

    fn doors(wallet: &Arc<Wallet<StorageSqlx, Services>>) -> axum::Router {
        let config = ServerConfig {
            callback_token: Some(TOKEN.to_string()),
            ..ServerConfig::admitting([APP]).unwrap()
        };
        make_router(wallet.clone(), config)
    }

    /// The same store opened again, with a header for `txid` at [`MINED_AT`].
    async fn mined(mut self, txid: &str) -> Self {
        let roots = [
            (700_101, FUND.to_string()),
            (700_201, G.to_string()),
            (MINED_AT, txid.to_string()),
        ];
        self.old.headers = wire_support::header_stub(false, roots.into(), FUND).await;
        let store = self.old.handle().await;
        MonitorStorage::set_max_acceptable_proof_height(&store, u32::MAX)
            .await
            .unwrap();
        self.wallet = make_wallet_state(self.old.library(store).await);
        self.app = Self::doors(&self.wallet);
        self
    }

    /// `POST /arc-callback`: what the door answered.
    async fn pushed(&self, body: Value) -> String {
        let request = axum::http::Request::post("/arc-callback")
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {TOKEN}"))
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = self.app.clone().oneshot(request).await.unwrap();
        let status = answer.status().as_u16();
        let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        self.told(&format!("{status} {}", String::from_utf8_lossy(&body)))
            .await
    }

    async fn get(&self, route: &str) -> String {
        let request = axum::http::Request::get(route)
            .header("Origin", format!("http://{APP}"))
            .body(Body::empty())
            .unwrap();
        let answer = self.app.clone().oneshot(request).await.unwrap();
        let status = answer.status().as_u16();
        let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        self.told(&format!("{status} {}", String::from_utf8_lossy(&body)))
            .await
    }

    /// The memory's rows about `txid`, as the store holds them.
    async fn words(&self, txid: &str) -> String {
        let mut raw = self.old.raw().await;
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT provider || '=' || status FROM broadcast_seen WHERE txid = ? ORDER BY 1",
        )
        .bind(txid)
        .fetch_all(&mut raw)
        .await
        .unwrap();
        rows.join(" ")
    }

    /// What a person and a caller read of the wallet: `listActions`, the
    /// default basket of `listOutputs` and `balance`.
    async fn read(&self) -> String {
        let (_, actions) = self
            .post("/listActions", json!({ "labels": [], "limit": 100 }))
            .await;
        let of = |a: &Value| {
            let (txid, status) = (a["txid"].as_str(), a["status"].as_str());
            format!("{}={}", txid.unwrap_or("none"), status.unwrap_or("none"))
        };
        let actions = actions["actions"].as_array().unwrap();
        let mut actions: Vec<_> = actions.iter().map(of).collect();
        actions.sort();
        let (_, listed) = self
            .post("/listOutputs", json!({ "basket": "default", "limit": 100 }))
            .await;
        let of = |o: &Value| format!("{}:{}", o["outpoint"].as_str().unwrap(), o["satoshis"]);
        let mut listed: Vec<_> = listed["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(of)
            .collect();
        listed.sort();
        let balance = self.command(&["balance"]).await.told;
        let mut actions = self.told(&actions.join("+")).await;
        let mut listed = self.told(&listed.join("+")).await;
        for text in [&mut actions, &mut listed] {
            let mut parts: Vec<_> = text.split('+').collect();
            parts.sort_unstable();
            *text = parts.join(" ");
        }
        format!("listActions {actions} | listOutputs {listed} | balance {balance}")
    }

    /// T1, queued and never posted, then the words pushed or heard of it: one
    /// service has it and refuses it after, two others refuse it.
    async fn taken_then_refused(&self, held: bool) -> String {
        let made = self.create(paying(1_000, delayed())).await;
        let t = made.txid.unwrap();
        let store = self.wallet.storage();
        if held {
            let road = Road::ReconcileBroadcasts;
            let opened = refusal_hold::open(store, &t, road, road.reason(), 1_800_000_000).await;
            assert!(opened.unwrap().is_some());
        }
        for word in ["SEEN_ON_NETWORK", "REJECTED"] {
            self.pushed(json!({ "txid": t, "txStatus": word })).await;
        }
        for service in ["TaalArcBeef", "WoC"] {
            let told = store.record_broadcast_status(&t, service, "rejected").await;
            told.unwrap();
        }
        t
    }

    /// The store as if the broadcast memory alone knew of the take.
    async fn by_the_memory_alone(&self, txid: &str, reconciled: bool) {
        // The reconciler looks at an `unproven` payment alone.
        let status = match reconciled {
            true => "UPDATE transactions SET status = 'unproven' WHERE txid = ?",
            false => "UPDATE transactions SET status = 'sending' WHERE txid = ?",
        };
        for sql in [
            "UPDATE proven_tx_reqs SET status = 'unsent', history = '{}' WHERE txid = ?",
            status,
            "DELETE FROM tracker_states WHERE txid = ?",
        ] {
            let store = self.wallet.storage();
            sqlx::query(sql).bind(txid).write_on(store).await.unwrap();
        }
    }
}

/// The roads that could end T1 or free its coin.
const ENDS: [&str; 7] = [
    "abortAction",
    "the library's abortAction",
    "the at-once retire, hold",
    "the at-once retire, release",
    "the reconciler, hold",
    "the reconciler, release",
    "release-held",
];

/// What `road` does about `t`.
async fn by(over: &Over, road: &str, t: &str) -> String {
    use bsv_sdk::wallet::AbortActionArgs;
    let store = over.wallet.storage();
    let nobody = MockWalletServices::new();
    let verifier = BroadcastVerifier::explicit(
        true,
        &answering(200, REFUSED_BY_ALL).await,
        Some(&answering(404, NO_RECORD).await),
    );
    let coins = match road.ends_with("hold") {
        true => RefusedPaymentCoins::Hold,
        false => RefusedPaymentCoins::Release,
    };
    let told = match road {
        "abortAction" => over.abort().await.told,
        "the library's abortAction" => {
            let args = AbortActionArgs {
                reference: t.to_string(),
            };
            match over.wallet.abort_action(args, Some(APP)).await {
                Ok(done) => format!("aborted {}", done.aborted),
                Err(why) => why.to_string(),
            }
        }
        "release-held" => {
            let tick = TickOptions::default();
            let releaser = Releaser {
                storage: store,
                services: &nobody,
                verifier: &verifier,
                tick: &tick,
                absence_minutes: 30,
            };
            match releaser.release(t, 1_800_000_600).await.unwrap() {
                Verdict::Refused(refusal) => refusal.message(t),
                done => format!("{done:?}"),
            }
        }
        road if road.starts_with("the at-once") => {
            absent_untaken(store, &nobody, &tick(coins), t).await;
            "ran".to_string()
        }
        _ => {
            let options = ReconcileOptions::for_command(true, 5, 30, None, coins);
            let ran = run_pass(store, &nobody, &verifier, &options).await.unwrap();
            let about = |txids: Vec<&String>| txids.contains(&&t.to_string());
            let did = [
                ("found absent", about(ran.fatal.iter().collect())),
                (
                    "a refusal's hint",
                    about(ran.refusal_hints.iter().collect()),
                ),
                ("held", about(ran.refusal_held.iter().collect())),
                (
                    "kept, a broadcaster took it",
                    about(ran.kept_announced.iter().map(|(root, _)| root).collect()),
                ),
                (
                    "a retire of it ran",
                    about(ran.retired.iter().map(|poison| &poison.origin).collect()),
                ),
            ];
            let did = did.iter().filter(|(_, so)| *so).map(|(name, _)| *name);
            let did = did.collect::<Vec<_>>().join(", ");
            let of_t = ran.retired.iter().find(|poison| poison.origin == t);
            let came = of_t.map(|poison| format!(": {:?}", poison.outcome));
            format!("T1 {did}{}", came.unwrap_or_default())
        }
    };
    over.told(&told).await
}

/// ONE SERVICE SAYS IT HAS T1, THEN REFUSES IT, AND THE OTHERS REFUSE IT: what
/// each road that could end it does, and what the doors say of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_that_said_it_has_a_payment_holds_it() {
    let mut told = Vec::new();
    for alone in [false, true] {
        let known = if alone {
            "the memory alone"
        } else {
            "as heard"
        };
        for road in ENDS {
            let over = Over::beside_g("").await;
            let t = over.taken_then_refused(road == "release-held").await;
            if alone {
                let reconciled = road.starts_with("the reconciler");
                over.by_the_memory_alone(&t, reconciled).await;
            }
            let did = by(&over, road, &t).await;
            let (stands, words) = (over.stands().await, over.words(&t).await);
            told.push(format!("{known}, {road}: {did} | {stands} | {words}"));
        }
        let over = Over::beside_g("").await;
        let t = over.taken_then_refused(false).await;
        if alone {
            over.by_the_memory_alone(&t, false).await;
        }
        let said = over.get(&format!("/tx/{t}")).await;
        told.push(format!("{known}, GET /tx: {said}"));
        told.push(format!("{known}: {}", over.read().await));
    }
    told_as_kept("taken, then refused", &told);
}

/// THEN A RIVAL OF T1 IS MINED: the proof this store has checked ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_proof_of_a_rival_ends_a_payment_a_service_said_it_has() {
    let over = Over::beside_g("").await;
    let t = over.taken_then_refused(false).await;
    let mut rival = Transaction::new();
    let mut input = TransactionInput::new(G.parse().unwrap(), 0);
    input.unlocking_script = Some(Script::from_binary(&[0x51]).unwrap().into());
    rival.inputs_mut().push(input);
    let output = bsv_sdk::transaction::TransactionOutput::new(
        3_000,
        Script::from_binary(&[0x51]).unwrap().into(),
    );
    rival.outputs_mut().push(output);
    let (raw, beat) = (rival.to_binary(), rival.id());
    let over = over.mined(&beat).await;
    let known = knowing(&beat, raw);
    let store = over.wallet.storage();
    store.set_services(Arc::new(known));
    let rivals = [beat.clone()];
    store
        .queue_competitor_proof_asks(&t, &rivals)
        .await
        .unwrap();
    store.synchronize_transaction_statuses().await.unwrap();
    let said = |text: String| text.replace(&beat, "RIVAL");
    let told = [
        format!("{} | {}", over.stands().await, over.words(&t).await),
        said(format!("GET /tx: {}", over.get(&format!("/tx/{t}")).await)),
        over.read().await,
        said(format!("abortAction: {}", over.abort().await.told)),
    ];
    told_as_kept("a rival's proof", &told);
}

/// The daily task asks for the proof of a request that reads `nosend`.
const STILL_NOSEND: &str = "UPDATE proven_tx_reqs SET status = 'nosend' \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 5)";
/// T1 as an earlier version left a payment it gave up: `failed`, its coin
/// still spent by it.
const GIVEN_UP: &str = "\
    UPDATE transactions SET status = 'failed' WHERE transaction_id = 5; \
    UPDATE outputs SET spendable = 0 WHERE transaction_id = 5; \
    UPDATE proven_tx_reqs SET status = 'invalid' \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 5)";

impl Over {
    /// T1 is mined: its proof is pushed to the callback door.
    async fn proof_pushed(&self, txid: &str) -> String {
        self.pushed(json!({
            "txid": txid, "txStatus": "MINED", "blockHeight": MINED_AT,
            "blockHash": format!("{MINED_AT:064x}"), "merklePath": path_of(txid),
        }))
        .await
    }

    /// One run of the passes of this host's monitor that ask for proofs, over
    /// services that know `txid` (`unfail` asks for a word, not a proof).
    async fn proof_pass(&self, txid: &str) -> String {
        let mut options = MonitorOptions::default();
        let tasks = &mut options.tasks;
        for task in [
            &mut tasks.arcade_events,
            &mut tasks.send_waiting,
            &mut tasks.fail_abandoned,
            &mut tasks.unfail,
            &mut tasks.clock,
            &mut tasks.new_header,
            &mut tasks.reorg,
            &mut tasks.review_proven_txs,
            &mut tasks.purge,
            &mut tasks.compact_beef,
            &mut tasks.monitor_call_history,
            &mut tasks.sync_when_idle,
        ] {
            *task = TaskConfig::disabled();
        }
        let mut raw = self.old.raw().await;
        let bytes: Vec<u8> = sqlx::query_scalar("SELECT raw_tx FROM transactions WHERE txid = ?")
            .bind(txid)
            .fetch_one(&mut raw)
            .await
            .unwrap();
        let services = knowing(txid, bytes);
        let store = Arc::new(self.wallet.storage().clone());
        let host = monitor(store, Arc::new(services), options).unwrap();
        let ran = host.run_once().await.unwrap();
        let errors: Vec<_> = ran.values().flat_map(|ran| ran.errors.clone()).collect();
        self.told(&format!("errors {errors:?}")).await
    }

    /// Each open or ended hold.
    async fn holds(&self) -> String {
        let mut raw = self.old.raw().await;
        let holds: Vec<String> = sqlx::query_scalar(
            "SELECT road || ' ' || COALESCE('ended by ' || ended_by, 'open') FROM refusal_holds",
        )
        .fetch_all(&mut raw)
        .await
        .unwrap();
        holds.join(", ")
    }
}

/// T1, SIGNED WITH noSend, FAILED IN THE WALLET AND MINED ALL THE SAME: its
/// checked proof by the callback door and by the proof pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_payment_that_was_mined() {
    let mut told = Vec::new();
    for (road, waits) in [
        ("the callback door", false),
        ("the proof pass", false),
        ("the proof pass, its request still nosend", true),
    ] {
        let over = Over::beside_g("").await;
        let t = over.create(paying(1_000, no_send())).await.txid.unwrap();
        over.abort().await;
        if waits {
            over.old.sql(STILL_NOSEND).await;
        }
        told.push(format!("{road}, failed: {}", over.stands().await));
        told.push(format!("  {}", over.read().await));
        let over = over.mined(&t).await;
        let said = match road {
            "the callback door" => over.proof_pushed(&t).await,
            _ => over.proof_pass(&t).await,
        };
        told.push(format!("{road}, mined: {said} | {}", over.stands().await));
        told.push(format!("  {}", over.read().await));
        let mut over = over.marked().await;
        let next = over.create(paying(2_000, no_send())).await;
        told.push(over.line("  then 2000, noSend", &next).await);
    }
    told_as_kept("failed, then mined", &told);
}

/// The same with a hold of this wallet's on it, by the road `upgrade`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_hold_of_a_failed_payment_that_was_mined() {
    let over = Over::beside_g("").await;
    let t = over.create(paying(1_000, no_send())).await.txid.unwrap();
    over.old.sql(GIVEN_UP).await;
    let (store, now) = (over.wallet.storage(), 1_800_000_000);
    let reason = refusal_hold::UPGRADE_REASON;
    let opened = refusal_hold::open(store, &t, Road::Upgrade, reason, now).await;
    assert!(opened.unwrap().is_some());
    let mut told = vec![format!(
        "held: {} | {} | {}",
        over.holds().await,
        over.stands().await,
        over.read().await
    )];
    let over = over.mined(&t).await;
    let said = over.proof_pushed(&t).await;
    told.push(format!("mined: {said} | {}", over.holds().await));
    let (store, tick) = (over.wallet.storage(), TickOptions::default());
    let closed = refusal_hold::close_ended(store, over.wallet.services(), &tick, now + 60).await;
    told.push(format!(
        "the close step: ended {} | {} | {} | {}",
        closed.unwrap().ended.len(),
        over.holds().await,
        over.stands().await,
        over.read().await
    ));
    let mut over = over.marked().await;
    let next = over.create(paying(2_000, no_send())).await;
    told.push(over.line("then 2000, noSend", &next).await);
    told_as_kept("held, then mined", &told);
}

/// THE LINEAGE ARM: C is built on P, which reads `failed`, and P's checked
/// proof arrives. 5,000 is covered by C's change alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn change_built_on_a_failed_payment_that_was_mined() {
    let mut told = Vec::new();
    let mut over = Over::beside_g("").await;
    let made = over.create(paying(5_000, no_send())).await;
    told.push(over.line("P failed, 5000, noSend", &made).await);
    let mut raw = over.old.raw().await;
    let p: String = sqlx::query_scalar("SELECT txid FROM transactions WHERE transaction_id = 2")
        .fetch_one(&mut raw)
        .await
        .unwrap();
    let over = over.mined(&p).await;
    told.push(format!("P mined: {}", over.proof_pushed(&p).await));
    told.push(format!("  {}", over.read().await));
    let mut over = over.marked().await;
    let made = over.create(paying(5_000, no_send())).await;
    told.push(over.line("  then 5000, noSend", &made).await);
    told_as_kept("built on a failed payment, then it is mined", &told);
}

/// `internalizeAction` NAMING T1, `failed` here, with its proof and without.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn internalize_of_a_failed_payment_that_was_mined() {
    let mut told = Vec::new();
    for proven in [false, true] {
        let over = Over::beside_g("").await;
        let (_, made) = over.post("/createAction", paying(1_000, no_send())).await;
        let t = made["txid"].as_str().unwrap().to_string();
        let mut tx: Vec<u8> = serde_json::from_value(made["tx"].clone()).unwrap();
        over.abort().await;
        let over = over.mined(&t).await;
        if proven {
            let signed = Beef::from_binary(&tx).unwrap();
            let raw = signed
                .find_txid(t.parse().unwrap())
                .unwrap()
                .raw_tx()
                .unwrap()
                .to_vec();
            let mut beef = Beef::new();
            let path = MerklePath::from_coinbase_txid(t.parse().unwrap(), MINED_AT);
            let at = beef.merge_bump(path);
            beef.merge_raw_tx(raw, Some(at)).unwrap();
            tx = beef.to_binary_atomic(t.parse().unwrap()).unwrap();
        }
        let body = json!({
            "tx": tx, "description": "a payment that failed here",
            "outputs": [{ "outputIndex": 0, "protocol": "basket insertion",
                "insertionRemittance": { "basket": "kept" } }],
        });
        let (status, answer) = over.post("/internalizeAction", body).await;
        let how = if proven {
            "with its proof"
        } else {
            "with no proof"
        };
        let said = over.told(&format!("{how}: {status} {answer}")).await;
        told.push(format!("{said} | {}", over.stands().await));
        told.push(format!("  {}", over.read().await));
    }
    told_as_kept("internalizeAction of a failed payment", &told);
}

/// Every copy of G's bytes is another transaction's, and no stored bundle
/// carries it.
const G_HAS_NO_COPY: &str = "\
    UPDATE transactions SET input_beef = NULL WHERE transaction_id = 4; \
    UPDATE transactions SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE transaction_id = 4; \
    UPDATE proven_tx_reqs SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 4); \
    UPDATE proven_txs SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 4)";
/// The same of C, its coin of 7,831 kept in a basket of its own.
const C_HAS_NO_COPY: &str = "\
    INSERT INTO output_baskets (basket_id, user_id, name) VALUES (9, 1, 'kept'); \
    UPDATE outputs SET change = 0, basket_id = 9, purpose = '', provided_by = 'you' \
    WHERE output_id = 6; \
    UPDATE transactions SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE transaction_id = 3; \
    UPDATE proven_tx_reqs SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 3)";
/// The same of T1.
const T_HAS_NO_COPY: &str = "\
    UPDATE transactions SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE transaction_id = 5; \
    UPDATE proven_tx_reqs SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 5)";

/// T1's request holds another transaction's bytes, its action its own.
const T_HAS_ONE_COPY: &str = "\
    UPDATE proven_tx_reqs SET raw_tx = (SELECT raw_tx FROM proven_txs \
      WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 1)) \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 5)";

/// STORED BYTES ARE USED ONLY WHERE THEY HASH TO THEIR TXID, at the served
/// `createAction`: on the pick, in `inputs` and in `sendWith`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transaction_with_no_right_copy_of_its_bytes() {
    let mut told = Vec::new();
    // The library by itself: this wallet's gate is not asked.
    for (what, sql, stands) in [
        ("G alone", G_HAS_NO_COPY, false),
        ("G beside C", G_HAS_NO_COPY, true),
        ("C named", C_HAS_NO_COPY, true),
    ] {
        let mut over = Over::new(Door::Library, true, stands, sql).await;
        let body = match what {
            "C named" => naming(Some(&over.kept_script().await), no_send()),
            _ => paying(1_000, no_send()),
        };
        let made = over.create(body).await;
        told.push(over.line(&format!("the library, {what}"), &made).await);
    }
    for (how, options) in [
        ("noSend", no_send()),
        ("at once", at_once()),
        ("unsigned", unsigned()),
    ] {
        // C's change is held back, so G alone covers it.
        let mut over = Over::new(Door::Served, true, false, G_HAS_NO_COPY).await;
        let made = over.create(paying(1_000, options.clone())).await;
        told.push(over.line(&format!("G alone, {how}"), &made).await);
        let mut over = Over::new(Door::Served, true, true, G_HAS_NO_COPY).await;
        let made = over.create(paying(1_000, options.clone())).await;
        told.push(over.line(&format!("G beside C, {how}"), &made).await);
        let mut over = Over::new(Door::Served, true, true, C_HAS_NO_COPY).await;
        let script = over.kept_script().await;
        let script = (how != "unsigned").then_some(script.as_str());
        let made = over.create(naming(script, options)).await;
        told.push(over.line(&format!("C named, {how}"), &made).await);
    }
    for (door, what, sql, beside) in [
        (
            Door::Library,
            "the library, no copy of T1",
            T_HAS_NO_COPY,
            false,
        ),
        (
            Door::Library,
            "the library, one copy of T1",
            T_HAS_ONE_COPY,
            false,
        ),
        (Door::Served, "no copy of T1", T_HAS_NO_COPY, false),
        (Door::Served, "no copy of T1", T_HAS_NO_COPY, true),
        (Door::Served, "one copy of T1", T_HAS_ONE_COPY, false),
    ] {
        let over = Over::new(door, true, false, "").await;
        let t = over.create(paying(1_000, no_send())).await.txid.unwrap();
        over.old.sql(sql).await;
        let mut over = over.marked().await;
        let mut body = json!({ "description": "sends it", "options": at_once() });
        if beside {
            body = paying(500, at_once());
        }
        body["options"]["sendWith"] = json!([t]);
        let sent = over.create(body).await;
        let how = if beside { "beside 500" } else { "alone" };
        told.push(over.line(&format!("{what}, sendWith {how}"), &sent).await);
        if !beside {
            let back = over.abort().await;
            told.push(over.line("  abortAction", &back).await);
            told.push(format!("  {}", over.read().await));
        }
    }
    told_as_kept("no right copy", &told);
}
