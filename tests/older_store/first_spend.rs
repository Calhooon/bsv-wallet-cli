//! AFTER AN OPENING THAT COULD NOT WRITE THE RECORDS: another process held the
//! write lock while the old store was opened, and has let it go. What this
//! wallet's doors then answer, with no second opening and no review pass, and,
//! in two scenes named for it, what the wallet library itself answers when it is
//! handed the change of C, which this wallet's gate never offers it
//! (`src/spend_gate/lineage.rs`).
//!
//! `balance` is a command, so an opening. It is run beside a write held once
//! more: it reads and records nothing.

use bsv_sdk::wallet::{
    CreateActionArgs, CreateActionInput, CreateActionOptions, CreateActionOutput,
    CreateActionResult, Outpoint, SignActionArgs, WalletInterface,
};
use bsv_wallet_cli::config::Config;
use bsv_wallet_cli::spend_gate::{
    create_action, create_action_from, reference_string, GateError, GateOptions,
};
use bsv_wallet_toolbox::{Services, StorageSqlx, Wallet, WalletStorageWriter};

use super::*;

/// Nothing is built on a payment that failed, road by road (#746).
#[path = "on_a_failed.rs"]
mod on_a_failed;

/// The coins, by their `output_id`: C's 7,831 and 10,000, and the good one.
const OF_C: [i64; 2] = [6, 7];
const OF_G: i64 = 8;
/// Why the gate holds the change of C.
const LINEAGE: &str =
    "dead lineage: ancestor 06b100c6809277b41408db69053d1514ce33aa6b2f18e45a92b2f29b55d85b4c failed";
/// What the library, handed C's change, comes to ([`came_to`]).
type Came = (bool, i64, bool, usize);
const REFUSED: Came = (false, 0, false, 0);
const PICKED: Came = (true, 0, true, 1);
const PICKED_NO_SEND: Came = (true, 0, true, 0);
/// `signAction` in the process that made the action: answered, and the posts.
const SIGNED: (bool, usize) = (true, 1);
/// No record can be written.
const A_FAULT_OF_THE_RECORDS: &str = "\
    CREATE TRIGGER planted BEFORE INSERT ON monitor_events \
    WHEN NEW.event = 'inputHeldByAnother' BEGIN SELECT RAISE(ABORT, 'planted'); END";
const APP: &str = "listed.example";

/// The store's write lock, held by another program.
pub(super) struct Held(SqliteConnection);

impl Held {
    pub(super) async fn on(old: &Old) -> Self {
        let mut raw = old.raw().await;
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut raw)
            .await
            .unwrap();
        Self(raw)
    }

    pub(super) async fn let_go(mut self) {
        sqlx::query("ROLLBACK").execute(&mut self.0).await.unwrap();
        self.0.close().await.unwrap();
    }
}

impl Old {
    /// The store as an opening that wrote no records left it.
    async fn owing() -> Self {
        let old = Self::left().await;
        drop(old.handle().await);
        old.forget_records().await;
        old
    }

    async fn forget_records(&self) {
        self.sql("DELETE FROM monitor_events WHERE event = 'inputHeldByAnother'")
            .await;
    }

    /// This process's opening of the store.
    async fn handle(&self) -> StorageSqlx {
        let identity = PrivateKey::from_hex(ROOT).unwrap().public_key().to_hex();
        let options = StorageSqlxOptions::default();
        let opened = store::open_shared(&self.file(), &identity, options).await;
        opened.unwrap().0
    }

    /// The wallet library's wallet on `store`, on this test's two services.
    async fn library(&self, store: StorageSqlx) -> Wallet<StorageSqlx, Services> {
        let services = wire_support::services(self.headers.clone(), self.arc.clone());
        let headers = services.chaintracks.clone().unwrap();
        store.set_chain_tracker(headers).await;
        let root = PrivateKey::from_hex(ROOT).unwrap();
        Wallet::new(Some(root), store, services).await.unwrap()
    }

    /// The same, opened beside another program's write.
    async fn library_beside_a_write(&self) -> Wallet<StorageSqlx, Services> {
        let write = Held::on(self).await;
        let options = StorageSqlxOptions::default();
        let store = StorageSqlx::open_with_options(&self.file(), options)
            .await
            .unwrap();
        store.make_available().await.unwrap();
        write.let_go().await;
        assert!(self.records().await.is_empty());
        self.library(store).await
    }

    /// `serve`, which opened beside another program's write.
    async fn served_beside_a_write(&self) -> Served {
        let write = Held::on(self).await;
        let served = self.start();
        served.says(NOT_WRITTEN).await;
        write.let_go().await;
        served.answers().await;
        assert!(self.records().await.is_empty());
        served
    }

    /// What `balance` prints beside another program's write.
    pub(super) async fn balance_beside_a_write(&self) -> String {
        let write = Held::on(self).await;
        let (read, _, said) = self.run(&["balance"]);
        write.let_go().await;
        assert!(read, "{said}");
        said.lines().next().unwrap().to_string()
    }

    fn posted(&self) -> usize {
        self.posts.lock().unwrap().len()
    }
}

fn total(listed: &[(String, u64)]) -> u64 {
    listed.iter().map(|(_, satoshis)| satoshis).sum()
}

fn of_c(listed: &[(String, u64)]) -> usize {
    listed.iter().filter(|(o, _)| o.starts_with(C)).count()
}

/// The hold of each coin of C's that a refusal lists.
fn held_of_c(body: &Value) -> Vec<&str> {
    let held = body["held"].as_array().unwrap().iter();
    held.filter(|coin| coin["outpoint"].as_str().unwrap().starts_with(C))
        .map(|coin| coin["reason"].as_str().unwrap())
        .collect()
}

/// (i), (ii), (iii), (iv): one served process, read, spent from and read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_served_wallet_reads_spends_and_reads_again() {
    let old = Old::owing().await;
    let served = old.served_beside_a_write().await;

    let listed = served.listed().await;
    let balance = old.balance_beside_a_write().await;
    println!("(i) balance: {balance}; listOutputs: {listed:?}");
    assert_eq!(balance, "21831 satoshis");
    assert_eq!(listed, with_the_change_of_c());
    assert!(old.records().await.is_empty(), "a read writes nothing");

    let (status, body) = served.pay(3_000).await;
    let (from, records) = (old.paid_from().await, old.records().await);
    println!("(ii) 3000: {status}, from {from:?}; records 0, then {records:?}");
    assert_eq!(status, 200, "{body}");
    assert_eq!(from, [G]);
    assert_eq!(records, OWED);

    let (status, body) = served.pay(5_000).await;
    println!("(iii) 5000: {status} {body}");
    assert_eq!((status, &body["code"]), (402, &json!("INSUFFICIENT_FUNDS")));
    assert_eq!(held_of_c(&body), [LINEAGE; 2]);
    assert_eq!(old.posted(), 1);

    let listed = served.listed().await;
    let balance = old.balance_beside_a_write().await;
    println!("(iv) balance: {balance}; listOutputs: {listed:?}");
    assert_eq!(balance, format!("{} satoshis", total(&listed)));
    assert_eq!((listed.len(), of_c(&listed)), (1, 0));
    assert_eq!(served.said(NOT_WRITTEN), 1);
}

/// (iii) as the first call of its process: refused, in the same words. It
/// picks no coin, so it records nothing; the next spend, which does, records.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_spend_only_that_change_could_cover_is_refused() {
    let old = Old::owing().await;
    let served = old.served_beside_a_write().await;
    let (status, body) = served.pay(5_000).await;
    let records = old.records().await;
    println!("(iii) 5000 first: {status} {body}; records {records:?}");
    assert_eq!((status, &body["code"]), (402, &json!("INSUFFICIENT_FUNDS")));
    assert_eq!(held_of_c(&body), [LINEAGE; 2]);
    assert!(records.is_empty());
    let (status, body) = served.pay(3_000).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(old.records().await, OWED);
    assert_eq!(old.posted(), 1);
}

/// (v) Two payments at one moment, the first calls of the process.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_first_spends_at_one_moment_are_both_answered() {
    let old = Old::owing().await;
    let served = old.served_beside_a_write().await;
    let (one, two) = tokio::join!(served.pay(1_000), served.pay(1_100));
    let records = old.records().await;
    println!("(v) {} and {}; records {records:?}", one.0, two.0);
    assert_eq!((one.0, two.0), (200, 200), "{one:?} {two:?}");
    assert_eq!(records, OWED);
    assert_eq!(old.posted(), 2);
    assert_eq!(spent_of_c(&old).await, 0);
}

/// How many of C's two coins of change a transaction spends.
async fn spent_of_c(old: &Old) -> i64 {
    let mut raw = old.raw().await;
    let spent = "SELECT COUNT(*) FROM outputs WHERE output_id IN (6, 7) AND spent_by IS NOT NULL";
    sqlx::query_scalar(spent).fetch_one(&mut raw).await.unwrap()
}

/// (vi) The command line: `send` is the opening and the spend.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_that_opened_beside_a_write_takes_the_good_coin() {
    let old = Old::owing().await;
    let write = Held::on(&old).await;
    let to = "1BitcoinEaterAddressDontSendf59kuE";
    let mut child = old
        .command(&["send", to, "3000"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let warned = lines.any(|line| line.unwrap().contains(NOT_WRITTEN));
    write.let_go().await;
    let rest: Vec<String> = lines.map_while(Result::ok).collect();
    let sent = child.wait().unwrap().success();
    let (from, records) = (old.paid_from().await, old.records().await);
    println!("(vi) send 3000: {sent}, from {from:?}; records {records:?}");
    assert!(warned && sent, "{rest:?}");
    assert_eq!(from, [G]);
    assert_eq!(records, OWED);
}

/// A payment of 1,000 at once.
fn plain() -> CreateActionArgs {
    CreateActionArgs {
        description: "a plain payment".into(),
        input_beef: None,
        inputs: None,
        outputs: Some(vec![CreateActionOutput {
            locking_script: hex::decode(format!("76a914{}88ac", "5e".repeat(20))).unwrap(),
            satoshis: 1_000,
            output_description: "a payment".into(),
            basket: None,
            custom_instructions: None,
            tags: None,
        }]),
        lock_time: None,
        version: None,
        labels: None,
        options: Some(CreateActionOptions {
            accept_delayed_broadcast: Some(false),
            ..Default::default()
        }),
    }
}

/// The same, with C's coin of 7,831 named in `inputs`.
fn naming_c() -> CreateActionArgs {
    CreateActionArgs {
        inputs: Some(vec![CreateActionInput {
            outpoint: Outpoint::new(C.parse().unwrap(), 1),
            input_description: "the change of C".into(),
            unlocking_script: None,
            unlocking_script_length: Some(108),
            sequence_number: None,
        }]),
        ..plain()
    }
}

/// A call that only sends the prepared payment `txid`.
fn only_sending(txid: &str) -> CreateActionArgs {
    let mut args = plain();
    args.outputs = None;
    args.options.as_mut().unwrap().send_with = Some(vec![txid.parse().unwrap()]);
    args
}

fn told<E: std::fmt::Display>(made: &Result<CreateActionResult, E>) -> String {
    match made {
        Ok(made) => format!(
            "made {:?}, to sign {}, sent {:?}",
            made.txid,
            made.signable_transaction.is_some(),
            made.send_with_results
        ),
        Err(why) => format!("refused: {why}"),
    }
}

/// The gate's refusal of a coin of C's.
fn by_the_lineage(made: Result<CreateActionResult, GateError>) {
    let why = told(&made);
    assert!(why.contains(LINEAGE), "{why}");
}

/// `args` with its options changed.
fn with(mut args: CreateActionArgs, change: fn(&mut CreateActionOptions)) -> CreateActionArgs {
    change(args.options.as_mut().unwrap());
    args
}

/// What one road came to: what it was answered, how many of C's coins are
/// taken after it, whether it took the good coin, and what was posted.
async fn came_to<E: std::fmt::Display>(
    road: &str,
    old: &Old,
    made: &Result<CreateActionResult, E>,
) -> Came {
    let mut raw = old.raw().await;
    let good = "SELECT spent_by IS NOT NULL FROM outputs WHERE output_id = 8";
    let good: bool = sqlx::query_scalar(good).fetch_one(&mut raw).await.unwrap();
    let came = (made.is_ok(), spent_of_c(old).await, good, old.posted());
    println!("{road}: {came:?} {}", told(made));
    came
}

/// THE ROADS TO A SPEND, EACH ON A STORE OF ITS OWN, WITHOUT THE GATE. The
/// library's wallet is handed the change of C as each road would hand it were
/// the gate's lineage arm not there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_roads_to_a_spend_without_the_gate() {
    let all = [OF_C[0], OF_C[1], OF_G];
    let no_send = || with(plain(), |o| o.no_send = Some(true));
    let unsigned = || with(plain(), |o| o.sign_and_process = Some(false));
    let roads: [(&str, CreateActionArgs, &[i64], &[i64], _); 7] = [
        ("the pick", plain(), &all, &[], PICKED),
        ("the pick, noSend", no_send(), &all, &[], PICKED_NO_SEND),
        ("the pick, unsigned", unsigned(), &all, &[], PICKED_NO_SEND),
        ("--from", plain(), &all, &OF_C[..1], REFUSED),
        ("--from, noSend", no_send(), &all, &OF_C[..1], REFUSED),
        ("inputs", naming_c(), &[OF_G], &[], REFUSED),
        (
            "inputs, noSend",
            with(naming_c(), |o| o.no_send = Some(true)),
            &[OF_G],
            &[],
            REFUSED,
        ),
    ];
    for (road, args, offer, must, comes) in roads {
        let old = Old::owing().await;
        let wallet = old.library_beside_a_write().await;
        let made = wallet.create_action_offering(args, Some(APP), offer, must);
        let made = made.await;
        assert_eq!(came_to(road, &old, &made).await, comes, "{road}");
    }

    // Where the records cannot be written at the spend either, the library
    // still leaves that change out, and the good coin pays.
    let old = Old::owing().await;
    old.sql(A_FAULT_OF_THE_RECORDS).await;
    let wallet = old.library_beside_a_write().await;
    let made = wallet.create_action_offering(no_send(), Some(APP), &all, &[]);
    let made = made.await;
    let came = came_to("the pick, noSend, a fault of the records", &old, &made);
    assert_eq!(came.await, PICKED_NO_SEND);

    // A payment prepared over C's change before the opening.
    for beside in [false, true] {
        let (old, prepared) = Old::prepared().await;
        let wallet = old.library_beside_a_write().await;
        let mut args = only_sending(&prepared);
        if beside {
            args.outputs = plain().outputs;
        }
        let made = wallet.create_action_offering(args, Some(APP), &[OF_G], &[]);
        let made = made.await;
        let came = came_to("sendWith", &old, &made).await;
        assert_eq!(came, (false, 1, false, 0));
    }
}

/// `signAction` and `relinquishOutput`, without the gate. An action left
/// unsigned is signed by no later process, and by the one that made it: the
/// pick gave it the good coin. Giving a coin of C's up spends nothing and
/// records nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signature_and_a_coin_given_up_without_the_gate() {
    let all = [OF_C[0], OF_C[1], OF_G];
    let unsigned = || with(plain(), |o| o.sign_and_process = Some(false));
    let sign = |made: &CreateActionResult| SignActionArgs {
        spends: HashMap::new(),
        reference: reference_string(&made.signable_transaction.as_ref().unwrap().reference),
        options: None,
    };
    let old = Old::owing().await;
    let first = old.library_beside_a_write().await;
    let made = first.create_action_offering(unsigned(), Some(APP), &all, &[]);
    let made = made.await.unwrap();
    assert_eq!(spent_of_c(&old).await, 0);
    let later = old.library(old.handle().await).await;
    let signed = later.sign_action(sign(&made), Some(APP)).await;
    println!("signAction, a later process: {:?}", signed.as_ref().err());
    assert!(signed.is_err());
    drop(later);
    let signed = first.sign_action(sign(&made), Some(APP)).await;
    println!("signAction, the same process: {:?}", signed.as_ref().err());
    assert_eq!((signed.is_ok(), old.posted()), SIGNED);
    drop(first);

    let old = Old::owing().await;
    let served = old.served_beside_a_write().await;
    let body = json!({ "basket": "default", "output": format!("{C}.1") });
    let (status, body) = served.post("/relinquishOutput", body).await;
    println!("relinquishOutput: {status} {body}");
    assert_eq!((status, spent_of_c(&old).await), (200, 0));
    assert!(old.records().await.is_empty());
}

/// The same roads through this wallet's doors: the gate names the lineage.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_roads_to_a_spend_through_the_gate() {
    let gate = GateOptions::from_config(&Config::from_pairs(&[]).unwrap());
    let (old, prepared) = Old::prepared().await;
    let wallet = old.library_beside_a_write().await;
    let from = [(C.to_string(), 1)];
    by_the_lineage(create_action_from(&wallet, plain(), APP, &gate, &from).await);
    by_the_lineage(create_action(&wallet, naming_c(), APP, &gate).await);
    by_the_lineage(create_action(&wallet, only_sending(&prepared), APP, &gate).await);
    assert_eq!((spent_of_c(&old).await, old.posted()), (1, 0));
    let made = create_action(&wallet, plain(), APP, &gate).await;
    let came = came_to("a plain spend", &old, &made).await;
    assert_eq!(came, (true, 1, true, 1));

    for fault in [false, true] {
        let old = Old::owing().await;
        if fault {
            old.sql(A_FAULT_OF_THE_RECORDS).await;
        }
        let wallet = old.library_beside_a_write().await;
        let no_send = with(plain(), |o| o.no_send = Some(true));
        let made = create_action(&wallet, no_send, APP, &gate).await;
        let came = came_to("a first spend, noSend", &old, &made).await;
        assert_eq!(came, (true, 0, true, 0));
        assert_eq!(old.records().await.is_empty(), fault);
    }
}

impl Old {
    /// [`Self::owing`], with a payment signed over C's change while P stood and
    /// kept (`noSend`): its txid.
    async fn prepared() -> (Self, String) {
        let old = Self::left().await;
        old.sql(on_a_failed::P_STANDS).await;
        let store = old.handle().await;
        old.forget_records().await;
        let wallet = old.library(store).await;
        let args = with(plain(), |o| o.no_send = Some(true));
        let made = wallet.create_action_offering(args, Some(APP), &OF_C[1..], &[]);
        let txid = made.await.unwrap().txid.unwrap().to_string();
        assert_eq!(spent_of_c(&old).await, 1);
        drop(wallet);
        old.sql(on_a_failed::P_FAILS).await;
        old.forget_records().await;
        (old, txid)
    }
}
