//! NOTHING IS BUILT ON A PAYMENT THAT FAILED (#746), road by road: what the
//! wallet library answers by itself, and what this wallet's doors answer, each
//! over a store of its own. P (1,000) reads `failed`; C, which the network has
//! seen, spends P's change and has 7,831 (`C.1`) and 10,000 (`C.2`) of change
//! of its own; G (`G.0`, 4,000, proven) is the good coin. So G alone covers
//! 1,000, and of 5,000 only C's change does.
//!
//! Each scene is a transcript, kept in `on_a_failed.txt`, a line a call: what
//! was answered (a refusal whole), what then stands of the actions made here
//! and the coins they hold, what was written, and what was posted. In the
//! store of a RECORD the library's own records withhold C's change; in the
//! other one they cannot be written.

use axum::body::{to_bytes, Body};
use bsv_sdk::primitives::to_base64;
use bsv_sdk::script::template::{SignOutputs, SigningContext};
use bsv_sdk::script::{templates::P2PKH, Script};
use bsv_sdk::transaction::{Beef, MerklePath, Transaction, TransactionInput};
use bsv_sdk::wallet::{Counterparty, KeyDeriver, Protocol, SecurityLevel};
use bsv_wallet_cli::monitor_host::monitor;
use bsv_wallet_cli::server::handlers::create_action_args;
use bsv_wallet_cli::server::{make_router, make_wallet_state, ServerConfig};
use bsv_wallet_toolbox::monitor::TaskConfig;
use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::{MonitorOptions, MonitorStorage, ProofIngestOutcome};
use tower::ServiceExt;

use super::*;

/// What holds a payment, what completes it, and which bytes are used (#746).
#[path = "kept_and_mined.rs"]
mod kept_and_mined;

/// A block for C, and its height.
const C_AT: u32 = 700_301;
/// P, before it failed.
pub(super) const P_STANDS: &str =
    "UPDATE transactions SET status = 'unproven' WHERE transaction_id = 2";
/// P as the store holds it once it failed.
pub(super) const P_FAILS: &str =
    "UPDATE transactions SET status = 'failed' WHERE transaction_id = 2";
/// C's coin of 7,831 as an output a caller keeps in a basket of its own, which
/// it spends by naming it.
const KEEP: &str = "\
    INSERT INTO output_baskets (basket_id, user_id, name) VALUES (9, 1, 'kept'); \
    UPDATE outputs SET change = 0, basket_id = 9, purpose = '', provided_by = 'you' \
    WHERE output_id = 6";

/// A request of P that still waits.
const P_MAY_COME_BACK: &str = "UPDATE proven_tx_reqs SET status = 'unmined' \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 2)";
/// No request of P is on record: the review comes to what stands on P by the
/// bundles alone.
const P_HAS_NO_REQUEST: &str = "DELETE FROM proven_tx_reqs \
    WHERE txid = (SELECT txid FROM transactions WHERE transaction_id = 2)";
const DUE: &str = "UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 minute')";
const G_IS_AWAY: &str = "UPDATE outputs SET spendable = 0 WHERE output_id = 8";
const G_IS_BACK: &str = "UPDATE outputs SET spendable = 1 WHERE output_id = 8";

/// Who is asked: the library's wallet, or this wallet's served doors over it.
#[derive(Clone, Copy, PartialEq)]
enum Door {
    Library,
    Served,
}

/// What a call answered.
struct Made {
    told: String,
    txid: Option<String>,
    reference: Option<String>,
}

type Rows = BTreeMap<String, Vec<String>>;

/// One store, its wallet and the served doors over it.
struct Over {
    old: Old,
    wallet: Arc<Wallet<StorageSqlx, Services>>,
    app: axum::Router,
    door: Door,
    recorded: bool,
    /// The store and the posts as the last line left them.
    left: (Rows, usize),
}

impl Over {
    /// The store where P reads `failed` unless `stands`, `sql` run over it.
    async fn new(door: Door, recorded: bool, stands: bool, sql: &'static str) -> Self {
        let old = Old::left_beside(Some((C_AT, C.to_string()))).await;
        drop(old.handle().await);
        old.forget_records().await;
        if !recorded {
            old.sql(A_FAULT_OF_THE_RECORDS).await;
        }
        if stands {
            old.sql(P_STANDS).await;
        }
        old.sql(sql).await;
        let store = old.handle().await;
        MonitorStorage::set_max_acceptable_proof_height(&store, u32::MAX)
            .await
            .unwrap();
        let wallet = make_wallet_state(old.library(store).await);
        let app = make_router(wallet.clone(), ServerConfig::admitting([APP]).unwrap());
        let over = Self {
            old,
            wallet,
            app,
            door,
            recorded,
            left: (Rows::new(), 0),
        };
        let none = over.old.records().await.is_empty();
        assert_eq!(none, stands || !recorded);
        over.marked().await
    }

    /// From here on a line says what is new.
    async fn marked(mut self) -> Self {
        self.left = (self.old.rows().await, self.old.posted());
        self
    }

    /// P fails: with a record, as the next opening of the store writes it.
    async fn p_fails(self) -> Self {
        self.old.sql(P_FAILS).await;
        if self.recorded {
            drop(self.old.handle().await);
        }
        self.marked().await
    }

    /// C's proof comes, and the store checks it.
    async fn c_is_mined(self) -> Self {
        let path = MerklePath::from_coinbase_txid(C.parse().unwrap(), C_AT);
        let (path, hash) = (path.to_binary().unwrap(), format!("{C_AT:064x}"));
        let store = self.wallet.storage();
        let stored = store.ingest_merkle_proof(C, &path, C_AT, &hash, None).await;
        let stored = stored.unwrap();
        assert!(matches!(stored, ProofIngestOutcome::Ingested(_)));
        self.marked().await
    }

    /// `text` with a name for each txid: FUND, P, C and G, then T1, T2, ...
    async fn told(&self, text: &str) -> String {
        let mut raw = self.old.raw().await;
        let txids: Vec<Option<String>> =
            sqlx::query_scalar("SELECT txid FROM transactions ORDER BY transaction_id")
                .fetch_all(&mut raw)
                .await
                .unwrap();
        // A coin's age is the clock's.
        let mut text = text.replace('\n', "\\n");
        for age in ["\"ageMinutes\":", ", made, ", ", received, "] {
            let said = text.split(age).map(str::to_string).enumerate();
            let said = said.map(|(at, rest)| match at {
                0 => rest,
                _ => format!("_{}", rest.trim_start_matches(|c: char| c.is_ascii_digit())),
            });
            text = said.collect::<Vec<String>>().join(age);
        }
        let named = (0..).zip(txids).filter_map(|(at, txid)| Some((at, txid?)));
        named.fold(text, |text, (at, txid): (usize, _)| {
            let old = ["FUND", "P", "C", "G"].get(at);
            let name = old.map_or_else(|| format!("T{}", at - 3), ToString::to_string);
            text.replace(&txid, &name)
        })
    }

    /// The transactions `beef` carries whole.
    async fn carried(&self, beef: &[u8]) -> String {
        let beef = Beef::from_binary(beef).unwrap();
        let whole = beef.txs().iter().filter(|tx| !tx.is_txid_only());
        let whole: Vec<_> = whole.map(|tx| tx.txid().to_string()).collect();
        let named = self.told(&whole.join("+")).await;
        let mut named: Vec<_> = named.split('+').collect();
        named.sort_unstable();
        named.join("+")
    }

    /// Each action made here, its word and its request's, and its coins.
    async fn stands(&self) -> String {
        let mut raw = self.old.raw().await;
        let stands: Vec<String> = sqlx::query_scalar(
            "SELECT 'T' || (t.transaction_id - 4) || ' ' || t.status || '/' || \
             COALESCE((SELECT r.status FROM proven_tx_reqs r WHERE r.txid = t.txid), 'none') || \
             ' holds ' || COALESCE((SELECT group_concat(CASE o.transaction_id WHEN 1 THEN 'FUND' \
             WHEN 2 THEN 'P' WHEN 3 THEN 'C' \
             WHEN 4 THEN 'G' ELSE 'T' || (o.transaction_id - 4) END || '.' || o.vout, ' ') \
             FROM outputs o WHERE o.spent_by = t.transaction_id), 'nothing') \
             FROM transactions t WHERE t.transaction_id > 4 ORDER BY t.transaction_id",
        )
        .fetch_all(&mut raw)
        .await
        .unwrap();
        if stands.is_empty() {
            return "no action".to_string();
        }
        stands.join("; ")
    }

    /// `what: answer | the actions | what was written | what was posted`.
    async fn line(&mut self, what: &str, answer: &Made) -> String {
        let (rows, posted) = (self.old.rows().await, self.old.posted());
        let (before, sent) = std::mem::replace(&mut self.left, (rows, posted));
        // A table made since holds no row before.
        let was = |table: &String| before.get(table).cloned().unwrap_or_default();
        let after = self
            .left
            .0
            .iter()
            .map(|(table, rows)| (table, was(table), rows));
        let moved = after.filter(|(_, was, rows)| was != *rows);
        let moved: Vec<_> = moved
            .map(|(table, was, rows)| format!("{table} {}->{}", was.len(), rows.len()))
            .collect();
        let wrote = match moved.is_empty() {
            true => "nothing written".to_string(),
            false => format!("wrote {}", moved.join(", ")),
        };
        let posts: Vec<_> = self.old.posts.lock().unwrap()[sent..].to_vec();
        let mut posted = Vec::new();
        for (_, txids) in posts {
            let mut names: Vec<_> = self
                .told(&txids.join("+"))
                .await
                .split('+')
                .map(str::to_string)
                .collect();
            names.sort();
            posted.push(names.join("+"));
        }
        let posted = match posted.is_empty() {
            true => "nothing posted".to_string(),
            false => format!("POSTED {}", posted.join(", ")),
        };
        format!(
            "{what}: {} | {} | {wrote} | {posted}",
            answer.told,
            self.stands().await
        )
    }

    async fn post(&self, route: &str, body: Value) -> (u16, Value) {
        let request = axum::http::Request::post(route)
            .header("Content-Type", "application/json")
            .header("Origin", format!("http://{APP}"))
            .body(Body::from(body.to_string()))
            .unwrap();
        let answer = self.app.clone().oneshot(request).await.unwrap();
        let status = answer.status().as_u16();
        let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    async fn refused(&self, why: &str) -> Made {
        Made {
            told: self.told(why).await,
            txid: None,
            reference: None,
        }
    }

    /// What a caller is handed: signed bytes, a template, or neither.
    async fn handed(&self, beef: Option<&[u8]>, sent: &Value, made: Made) -> Made {
        let mut told = match beef {
            Some(beef) => format!("SIGNED, a bundle of {}", self.carried(beef).await),
            None if made.reference.is_some() => "an unsigned action".to_string(),
            None => "no bytes".to_string(),
        };
        for sent in sent.as_array().into_iter().flatten() {
            let word = format!(", sendWith {} {}", sent["txid"], sent["status"]);
            told.push_str(&self.told(&word.replace('"', "")).await);
        }
        Made { told, ..made }
    }

    async fn create(&self, body: Value) -> Made {
        if self.door == Door::Served {
            let (status, body) = self.post("/createAction", body).await;
            return self.served(status, &body).await;
        }
        let (args, _) = create_action_args(serde_json::from_value(body).unwrap()).unwrap();
        self.by_library(self.wallet.create_action(args, Some(APP)).await)
            .await
    }

    async fn by_library(&self, made: bsv_sdk::Result<CreateActionResult>) -> Made {
        let made = match made {
            Ok(made) => made,
            Err(why) => return self.refused(&why.to_string()).await,
        };
        let sent = made.send_with_results.iter().flatten();
        let sent: Vec<_> = sent
            .map(|s| json!({ "txid": s.txid.to_string(), "status": s.status }))
            .collect();
        let signable = made.signable_transaction;
        let answer = Made {
            told: String::new(),
            txid: made.txid.map(|txid| txid.to_string()),
            reference: signable.map(|s| to_base64(&s.reference)),
        };
        self.handed(made.beef.as_deref(), &json!(sent), answer)
            .await
    }

    async fn served(&self, status: u16, body: &Value) -> Made {
        if status != 200 {
            return self.refused(&format!("{status} {body}")).await;
        }
        let text = |value: &Value| value.as_str().map(str::to_string);
        let answer = Made {
            told: String::new(),
            txid: text(&body["txid"]),
            reference: text(&body["signableTransaction"]["reference"]),
        };
        let tx: Option<Vec<u8>> = serde_json::from_value(body["tx"].clone()).unwrap();
        self.handed(tx.as_deref(), &body["sendWithResults"], answer)
            .await
    }

    /// The unsigned action `made` signed with `options`, `script` its first
    /// input's.
    async fn sign(&self, made: &Made, options: Value, script: Option<&str>) -> Made {
        let Some(reference) = &made.reference else {
            return self.refused("nothing to sign").await;
        };
        let spends = script.map_or(json!({}), |s| json!({ "0": { "unlockingScript": s } }));
        let body = json!({ "reference": reference, "spends": spends, "options": options });
        if self.door == Door::Served {
            let (status, body) = self.post("/signAction", body).await;
            return self.served(status, &body).await;
        }
        let args = serde_json::from_value(body).unwrap();
        match self.wallet.sign_action(args, Some(APP)).await {
            Ok(signed) => {
                let made = CreateActionResult {
                    beef: signed.tx,
                    txid: signed.txid,
                    send_with_results: signed.send_with_results,
                    ..Default::default()
                };
                self.by_library(Ok(made)).await
            }
            Err(why) => self.refused(&why.to_string()).await,
        }
    }

    /// 1,000 that must spend `C.2`: the library's must-spend list, or the road
    /// of `--from`.
    async fn must_spend(&self, options: Value) -> Made {
        let body = serde_json::from_value(paying(1_000, options)).unwrap();
        let (args, _) = create_action_args(body).unwrap();
        if self.door == Door::Library {
            let all = [OF_C[0], OF_C[1], OF_G];
            let made = self
                .wallet
                .create_action_offering(args, Some(APP), &all, &OF_C[1..]);
            return self.by_library(made.await).await;
        }
        let gate = GateOptions::from_config(&Config::from_pairs(&[]).unwrap());
        let from = [(C.to_string(), 2)];
        match create_action_from(&self.wallet, args, APP, &gate, &from).await {
            Ok(made) => self.by_library(Ok(made)).await,
            Err(why) => self.refused(&why.to_string()).await,
        }
    }

    /// The kept coin's script, which commits to that input alone.
    async fn kept_script(&self) -> String {
        let mut raw = self.old.raw().await;
        let (lock, prefix, suffix): (Vec<u8>, String, String) = sqlx::query_as(
            "SELECT locking_script, derivation_prefix, derivation_suffix \
             FROM outputs WHERE output_id = 6",
        )
        .fetch_one(&mut raw)
        .await
        .unwrap();
        let protocol = Protocol::new(SecurityLevel::Counterparty, "3241645161d8");
        let key = KeyDeriver::new(Some(PrivateKey::from_hex(ROOT).unwrap()))
            .derive_private_key(
                &protocol,
                &format!("{prefix} {suffix}"),
                &Counterparty::Self_,
            )
            .unwrap();
        let mut draft = Transaction::new();
        let input = TransactionInput::new(C.parse().unwrap(), 1);
        draft.inputs_mut().push(input);
        let (draft, lock) = (draft.to_binary(), Script::from_binary(&lock).unwrap());
        let context = SigningContext::new(&draft, 0, 7_831, &lock);
        let unlock = P2PKH::unlock(&key, SignOutputs::None, true);
        unlock.sign(&context).unwrap().to_hex()
    }
}

/// An action of `satoshis` to another key.
fn paying(satoshis: u64, options: Value) -> Value {
    json!({
        "description": "a payment out",
        "outputs": [{ "lockingScript": format!("76a914{}88ac", "5e".repeat(20)),
            "satoshis": satoshis, "outputDescription": "a payment" }],
        "options": options,
    })
}

/// 7,700 that names `C.1`, 7,831, which covers it whole.
fn naming(script: Option<&str>, options: Value) -> Value {
    let mut body = paying(7_700, options);
    let mut input = json!({ "outpoint": format!("{C}.1"), "inputDescription": "a kept coin" });
    match script {
        Some(script) => input["unlockingScript"] = json!(script),
        None => input["unlockingScriptLength"] = json!(108),
    }
    body["inputs"] = json!([input]);
    body
}

fn no_send() -> Value {
    json!({ "noSend": true })
}
fn at_once() -> Value {
    json!({ "acceptDelayedBroadcast": false })
}
fn delayed() -> Value {
    json!({ "acceptDelayedBroadcast": true })
}
fn unsigned() -> Value {
    json!({ "signAndProcess": false })
}

/// The transcript is the one `on_a_failed.txt` keeps under `name`.
fn kept(name: &str, told: &[String]) {
    let told = told.join("\n");
    println!("\n== {name}\n{told}\n== end");
    let scenes = include_str!("on_a_failed.txt").split("== ");
    let mut scenes = scenes.filter_map(|scene| scene.split_once('\n'));
    let kept = scenes.find(|(of, _)| *of == name);
    assert_eq!(Some(told.as_str()), kept.map(|(_, lines)| lines.trim_end()));
}

/// The roads, one after the other, each on a store of its own.
async fn roads(door: Door, recorded: bool) -> Vec<String> {
    let mut told = Vec::new();
    let failed = || Over::new(door, recorded, false, "");
    // What is made here is made while P stands, and G is kept out of it.
    let prepared = |options: Value| async move {
        let over = Over::new(door, recorded, true, G_IS_AWAY).await;
        let made = over.create(paying(5_000, options)).await;
        assert!(over.stands().await.ends_with(" holds C.1 C.2"));
        over.old.sql(G_IS_BACK).await;
        let over = over.p_fails().await;
        assert_eq!(over.old.records().await.is_empty(), !recorded);
        (over, made)
    };
    for satoshis in [5_000, 1_000] {
        let mut over = failed().await;
        let made = over.create(paying(satoshis, no_send())).await;
        told.push(over.line(&format!("(1) noSend, {satoshis}"), &made).await);
    }
    for satoshis in [5_000, 1_000] {
        let mut over = failed().await;
        let made = over.create(paying(satoshis, unsigned())).await;
        told.push(over.line(&format!("(2) unsigned, {satoshis}"), &made).await);
        if made.reference.is_some() {
            let signed = over.sign(&made, no_send(), None).await;
            told.push(over.line("(2) - signAction, noSend", &signed).await);
        }
    }
    for (how, options) in [("noSend", no_send()), ("at once", at_once())] {
        let (mut over, made) = prepared(unsigned()).await;
        let signed = over.sign(&made, options, None).await;
        let what = format!("(2) signAction of one made before, {how}");
        told.push(over.line(&what, &signed).await);
    }
    for satoshis in [5_000, 1_000] {
        let mut over = failed().await;
        let made = over.create(paying(satoshis, delayed())).await;
        told.push(over.line(&format!("(3) delayed, {satoshis}"), &made).await);
    }
    for (road, beside) in [
        ("(4) sendWith beside 1000", true),
        ("(5) sendWith later", false),
    ] {
        for (how, options) in [("at once", at_once()), ("delayed", delayed())] {
            let (mut over, made) = prepared(no_send()).await;
            let mut body = paying(1_000, options);
            if !beside {
                body.as_object_mut().unwrap().remove("outputs");
            }
            body["options"]["sendWith"] = json!([made.txid.unwrap()]);
            let sent = over.create(body).await;
            told.push(over.line(&format!("{road}, {how}"), &sent).await);
        }
    }
    for (how, options) in [
        ("noSend", no_send()),
        ("at once", at_once()),
        ("unsigned", unsigned()),
    ] {
        let mut over = Over::new(door, recorded, false, KEEP).await;
        let script = over.kept_script().await;
        let script = (how != "unsigned").then_some(script.as_str());
        let made = over.create(naming(script, options)).await;
        told.push(over.line(&format!("(6) C named, {how}"), &made).await);
    }
    for (how, options) in [("noSend", no_send()), ("at once", at_once())] {
        let mut over = failed().await;
        let made = over.must_spend(options).await;
        told.push(over.line(&format!("(7) C to be spent, {how}"), &made).await);
    }
    for satoshis in [5_000, 1_000] {
        let mut over = failed().await;
        let made = over.create(paying(satoshis, at_once())).await;
        let road = if recorded { "(8)" } else { "(9)" };
        told.push(
            over.line(&format!("{road} the pick, {satoshis}"), &made)
                .await,
        );
    }
    told
}

/// THE LIBRARY ALONE: none of this wallet's gate is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_nine_roads_of_the_library_alone() {
    kept("the library, a record", &roads(Door::Library, true).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_nine_roads_of_the_library_alone_with_no_record() {
    kept("the library, no record", &roads(Door::Library, false).await);
}

/// THIS WALLET'S DOORS, its own guard (the lineage arm) in place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_nine_roads_at_the_served_doors() {
    kept("the doors, a record", &roads(Door::Served, true).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_nine_roads_at_the_served_doors_with_no_record() {
    kept("the doors, no record", &roads(Door::Served, false).await);
}

impl Over {
    /// `bsv-wallet --json` with `args`, a process of its own: its exit code
    /// and what it printed.
    async fn command(&self, args: &[&str]) -> Made {
        let args = [&["--json"], args].concat();
        let out = self.old.command(&args).output().unwrap();
        let mut said: Value = serde_json::from_slice(&out.stdout).unwrap();
        if let Some(beef) = said["beef"].as_str() {
            let carried = self.carried(&hex::decode(beef).unwrap()).await;
            said["beef"] = json!(format!("a bundle of {carried}"));
        }
        let code = out.status.code().unwrap();
        self.refused(&format!("exit {code} {said}")).await
    }

    /// What the store keeps as the bundle of the last action's inputs.
    async fn bundle_kept(&self) -> String {
        let mut raw = self.old.raw().await;
        let beef: Option<Vec<u8>> = sqlx::query_scalar(
            "SELECT COALESCE(r.input_beef, t.input_beef) FROM transactions t \
             LEFT JOIN proven_tx_reqs r ON r.txid = t.txid \
             WHERE t.transaction_id > 4 ORDER BY t.transaction_id DESC LIMIT 1",
        )
        .fetch_optional(&mut raw)
        .await
        .unwrap()
        .flatten();
        match beef {
            Some(beef) => format!("keeps a bundle of {}", self.carried(&beef).await),
            None => "keeps no bundle".to_string(),
        }
    }

    /// One run of this host's monitor with the status review alone.
    async fn review(&self) -> Made {
        let services = wire_support::services(self.old.headers.clone(), self.old.arc.clone());
        let mut options = MonitorOptions::default();
        let tasks = &mut options.tasks;
        for task in [
            &mut tasks.arcade_events,
            &mut tasks.check_for_proofs,
            &mut tasks.send_waiting,
            &mut tasks.fail_abandoned,
            &mut tasks.unfail,
            &mut tasks.clock,
            &mut tasks.new_header,
            &mut tasks.reorg,
            &mut tasks.check_no_sends,
            &mut tasks.review_proven_txs,
            &mut tasks.purge,
            &mut tasks.compact_beef,
            &mut tasks.monitor_call_history,
            &mut tasks.sync_when_idle,
        ] {
            *task = TaskConfig::disabled();
        }
        let store = Arc::new(self.wallet.storage().clone());
        let host = monitor(store, Arc::new(services), options).unwrap();
        let ran = host.run_once().await.unwrap();
        let errors: Vec<_> = ran.values().flat_map(|ran| ran.errors.clone()).collect();
        assert_eq!(ran.len(), 1);
        self.refused(&format!("reviewed, errors {errors:?}")).await
    }

    /// The library's re-check of the coins an ended action left locked, as
    /// `reconcile-broadcasts --execute` runs it: every coin listed unspent.
    async fn recheck(&self) -> Made {
        self.old.sql(DUE).await;
        let unspent = MockWalletServices::builder()
            .is_utxo_response(MockResponse::Success(true))
            .build();
        let store = self.wallet.storage();
        store
            .recheck_locked_inputs(&unspent, 10, true)
            .await
            .unwrap();
        self.refused("asked again").await
    }

    async fn abort(&self) -> Made {
        let mut raw = self.old.raw().await;
        let last = "SELECT reference FROM transactions ORDER BY transaction_id DESC LIMIT 1";
        let last: String = sqlx::query_scalar(last).fetch_one(&mut raw).await.unwrap();
        let (status, body) = self
            .post("/abortAction", json!({ "reference": last }))
            .await;
        self.refused(&format!("{status} {body}")).await
    }
}

/// THE COMMANDS, each a process of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_commands_over_a_failed_payment() {
    let (to, coin) = ("1BitcoinEaterAddressDontSendf59kuE", format!("{C}:2"));
    let mut told = Vec::new();
    for recorded in [true, false] {
        for args in [
            &["send", to, "5000"][..],
            &["send", to, "1000"],
            &["send", to, "1000", "--from", &coin],
            &["split", "--count", "2"],
            &["split", "--count", "2", "--from", &coin],
            &["drain", to],
        ] {
            let mut over = Over::new(Door::Served, recorded, false, "").await;
            let said = over.command(args).await;
            let record = if recorded { "a record" } else { "no record" };
            let what = over.told(&format!("{record}, {}", args.join(" "))).await;
            told.push(over.line(&what.replace(to, "TO"), &said).await);
        }
    }
    kept("the commands", &told);
}

/// C HAS A CHECKED PROOF, P reads `failed`: what is built on C, made before
/// the proof and after it.
async fn over_a_proven(door: Door) -> Vec<String> {
    let mut told = Vec::new();
    for (how, options) in [("noSend", no_send()), ("at once", at_once())] {
        let over = Over::new(door, true, false, "").await;
        let mut over = over.c_is_mined().await;
        let made = over.create(paying(5_000, options.clone())).await;
        told.push(over.line(&format!("5000, {how}"), &made).await);
        told.push(format!("  {}", over.bundle_kept().await));
        let over = Over::new(door, true, false, "").await;
        let mut over = over.c_is_mined().await;
        let made = over.must_spend(options).await;
        told.push(over.line(&format!("C to be spent, {how}"), &made).await);
    }
    for (what, made_with, then) in [
        ("signAction, noSend", unsigned(), no_send()),
        ("signAction, at once", unsigned(), at_once()),
        ("sendWith, at once", no_send(), at_once()),
        ("sendWith, delayed", no_send(), delayed()),
    ] {
        let over = Over::new(door, true, true, G_IS_AWAY).await;
        let made = over.create(paying(5_000, made_with)).await;
        let before = over.bundle_kept().await;
        let mut over = over.p_fails().await.c_is_mined().await;
        let done = if let Some(txid) = &made.txid {
            let mut body = json!({ "description": "sends it", "options": then });
            body["options"]["sendWith"] = json!([txid]);
            over.create(body).await
        } else {
            over.sign(&made, then, None).await
        };
        told.push(
            over.line(&format!("made before the proof, {what}"), &done)
                .await,
        );
        told.push(format!("  {before}; then it {}", over.bundle_kept().await));
    }
    told
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payment_with_a_proof_needs_nothing_below_it() {
    kept("C proven, the library", &over_a_proven(Door::Library).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payment_with_a_proof_at_the_served_doors() {
    kept("C proven, the doors", &over_a_proven(Door::Served).await);
}

/// THE STATUS REVIEW, as this host's monitor runs it (`daemon`, `serve-fleet
/// --daemon`, `tick`; `serve` runs none), over an action that holds G beside
/// C's change: P over, and P that may come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_review_of_an_unsent_action_over_a_failed_payment() {
    let mut told = Vec::new();
    for (p, sql) in [
        ("P over", ""),
        ("P over, no request of it", P_HAS_NO_REQUEST),
        ("P may come back", P_MAY_COME_BACK),
    ] {
        for (how, options) in [("unsigned", unsigned()), ("queued", delayed())] {
            let over = Over::new(Door::Served, true, true, "").await;
            let made = over.create(paying(20_000, options)).await;
            over.old.sql(sql).await;
            let mut over = over.p_fails().await;
            told.push(over.line(&format!("{p}, {how}"), &made).await);
            let said = over.review().await;
            told.push(over.line("  the review", &said).await);
            if sql == P_MAY_COME_BACK {
                let said = over.abort().await;
                told.push(over.line("  abortAction", &said).await);
            } else {
                let said = over.recheck().await;
                told.push(over.line("  the re-check of its coins", &said).await);
            }
            let next = over.create(paying(1_000, no_send())).await;
            told.push(over.line("  1000, noSend", &next).await);
        }
    }
    kept("the review", &told);
}
