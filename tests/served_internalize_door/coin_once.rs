//! WHAT A BUNDLE BROUGHT TO THIS WALLET MAY DO (#746), served and hermetic: a
//! confiscation transaction (one whose first output script the key library
//! reads as that) with its proof and without it, and two unproven
//! transactions that spend one coin, at `POST /internalizeAction` and at
//! `POST /createAction`. Each scene prints the answer, what of the store
//! moved, and which coins were taken. Every row is written by a call a
//! caller can make: nothing is put in the store by SQL.
//!
//! The rules are the wallet library's. This wallet's own spend gate stands
//! ahead of it at `createAction` and says which coins may be offered, so the
//! scenes also show which of the two answers.

use std::collections::BTreeMap;

use axum::Router;
use bsv_sdk::primitives::{PrivateKey, PublicKey, Writer};
use bsv_sdk::script::{LockingScript, ProtocolEra};
use bsv_sdk::transaction::{MerklePath, Transaction, TransactionOutput, BEEF_V2};
use serde_json::{json, Value};

use crate::support::*;

/// Two payments the wallet holds that spend one coin (#746).
#[path = "one_offered.rs"]
mod one_offered;

/// A first output script of a confiscation transaction.
const FORM: &str = "006a04636674780101";
/// The refusal of a coin another transaction of the bundle spends.
const TWICE: &str = "the parent has no unspent output at vout 0";
/// The refusal of a coin named of a transaction that waits beside another.
const WAITS: &str = "is not spendable: its transaction, or one it is built on, spends an input \
                     that another transaction of the wallet spends, or is built on one that ended";
/// The refusal of a confiscation transaction with no proof, and of its coin
/// spent within 1,000 blocks.
const NOT_JUDGED: &str = "input 0 not judged: this is a confiscation transaction, valid only on \
                          the node's confiscation whitelist.";
/// The tip of the wallet's headers (`rooted`).
const TIP: u32 = 900_000;
/// A block deep enough for any coin.
const DEEP: u32 = ProtocolEra::MAINNET_GENESIS_HEIGHT + 101;

/// A script `00` spends.
fn anyone() -> Vec<u8> {
    hex::decode(format!("14{}757551", "00".repeat(20))).unwrap()
}

/// A transaction that spends `coins` into `outputs`.
fn made(coins: &[(&Transaction, u32)], outputs: &[(u64, Vec<u8>)]) -> Transaction {
    let inputs = coins.iter().map(|(tx, vout)| input(&tx.id(), *vout));
    let outputs = outputs.iter().map(|(satoshis, script)| {
        TransactionOutput::new(*satoshis, LockingScript::from_binary(script).unwrap())
    });
    Transaction::with_params(1, inputs.collect(), outputs.collect(), 0)
}

/// A transaction of two coins of 10,000, made of nothing this test names.
fn maker() -> Transaction {
    let mut tx = made(&[], &[(10_000, anyone()), (10_000, anyone())]);
    tx.inputs_mut().push(input(&"11".repeat(32), 0));
    tx
}

/// A row of a bundle: a transaction, and the block of its proof.
type Row<'a> = (&'a Transaction, Option<u32>);

/// `rows` as a BEEF, in the order given.
fn bundle(rows: &[Row]) -> Vec<u8> {
    let mut w = Writer::new();
    w.write_u32_le(BEEF_V2);
    let proven = rows.iter().filter_map(|(tx, at)| at.map(|at| (tx, at)));
    w.write_var_int(proven.clone().count() as u64);
    for (tx, at) in proven {
        let path = MerklePath::from_coinbase_txid(tx.txid(), at);
        w.write_bytes(&path.to_binary().unwrap());
    }
    w.write_var_int(rows.len() as u64);
    let mut bump = 0;
    for (tx, at) in rows {
        if at.is_some() {
            w.write_u8(1).write_var_int(bump);
            bump += 1;
        } else {
            w.write_u8(0);
        }
        w.write_bytes(&tx.to_binary());
    }
    w.into_bytes()
}

/// [`bundle`] whose subject is `subject`.
fn atomic_of(subject: &Transaction, rows: &[Row]) -> Vec<u8> {
    let subject = subject.txid();
    let head = [&[1, 1, 1, 1], &subject.as_wire_bytes()[..]].concat();
    [head, bundle(rows)].concat()
}

/// [`atomic_of`] its last row.
fn atomic(rows: &[Row]) -> Vec<u8> {
    atomic_of(rows.last().unwrap().0, rows)
}

/// Every order of `rows`.
fn orders<'a>(rows: &[Row<'a>]) -> Vec<Vec<Row<'a>>> {
    let Some((last, rest)) = rows.split_last() else {
        return vec![vec![]];
    };
    let with_last = |order: Vec<Row<'a>>| {
        (0..=order.len()).map(move |at| {
            let mut order = order.clone();
            order.insert(at, *last);
            order
        })
    };
    orders(rest).into_iter().flat_map(with_last).collect()
}

/// What a caller is answered, and what the call left.
#[derive(Debug)]
struct Told {
    status: u16,
    body: Value,
    /// Every table whose rows were counted otherwise after the call.
    moved: BTreeMap<String, i64>,
    /// The coins taken by the call, as `txid.vout`.
    took: Vec<String>,
}

impl Told {
    /// Refused as the caller's request, 400 `VALIDATION_ERROR`, its message
    /// holding `words`; no table moved and no coin taken.
    fn refused(&self, words: &str) {
        let code = &self.body["code"];
        assert_eq!((self.status, code), (400, &json!("VALIDATION_ERROR")));
        let message = self.body["message"].as_str().unwrap();
        assert!(message.contains(words), "{message}");
        self.left_nothing();
    }

    fn left_nothing(&self) {
        assert_eq!(self.moved, BTreeMap::new(), "a row was written");
        assert_eq!(self.took, Vec::<String>::new(), "a coin was taken");
    }

    /// 200, and the coins it took.
    fn taken(&self, coins: &[&Transaction]) {
        assert_eq!(self.status, 200, "{}", self.body);
        let mut names: Vec<_> = coins.iter().map(|tx| format!("{}.0", tx.id())).collect();
        names.sort();
        assert_eq!(self.took, names);
    }
}

impl Told {
    /// Refused in `words` where the two spend one coin, else the action that
    /// took `coins`.
    fn answers(&self, one_coin: bool, words: &str, coins: &[&Transaction]) {
        if one_coin {
            self.refused(words);
        } else {
            self.taken(coins);
        }
    }
}

/// A served wallet whose headers carry the blocks of `proven`.
struct Scene {
    sender: PublicKey,
    wallet: WalletState,
    app: Router,
}

impl Scene {
    async fn new(root: &PrivateKey, sender: &PublicKey, proven: &[(&Transaction, u32)]) -> Self {
        let ids: Vec<_> = proven.iter().map(|(tx, at)| (*at, tx.id())).collect();
        let roots: Vec<_> = ids.iter().map(|(at, id)| (*at, id.as_str())).collect();
        let (wallet, app, _) = sealed(root, &roots).await;
        Self {
            sender: sender.clone(),
            wallet,
            app,
        }
    }

    /// A wallet whose keys are `Paying`'s.
    async fn of(paying: &Paying, proven: &[(&Transaction, u32)]) -> Self {
        Self::new(&paying.root, &paying.sender, proven).await
    }

    /// The rows of every table.
    async fn rows(&self) -> BTreeMap<String, i64> {
        let pool = self.wallet.storage().pool();
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(pool)
        .await
        .unwrap();
        let mut rows = BTreeMap::new();
        for table in tables {
            let sql = format!("SELECT COUNT(*) FROM \"{table}\"");
            let count = sqlx::query_scalar(sqlx::AssertSqlSafe(sql));
            rows.insert(table, count.fetch_one(pool).await.unwrap());
        }
        rows
    }

    /// The coins an action holds.
    async fn held(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT txid || '.' || vout FROM outputs \
             WHERE txid IS NOT NULL AND txid <> '' \
             AND (spent_by IS NOT NULL OR spendable = 0) ORDER BY 1",
        )
        .fetch_all(self.wallet.storage().pool())
        .await
        .unwrap()
    }

    /// `POST route` of `body`: what is told and what it left, printed.
    async fn post(&self, what: &str, route: &str, body: Value) -> Told {
        let (rows, held) = (self.rows().await, self.held().await);
        let (status, body) = post_to(&self.app, route, body).await;
        let mut moved = self.rows().await;
        moved.retain(|table, count| {
            *count -= rows.get(table).copied().unwrap_or(0);
            *count != 0
        });
        let mut took = self.held().await;
        took.retain(|coin| !held.contains(coin));
        let told = Told {
            status: status.as_u16(),
            body,
            moved,
            took,
        };
        let said = if told.status == 200 && told.body["signableTransaction"].is_object() {
            "an unsigned action".to_string()
        } else {
            told.body.to_string()
        };
        println!("CELL {what}: {} {said}", told.status);
        println!("     rows {:?}, coins {:?}", told.moved, told.took);
        told
    }

    /// `POST /internalizeAction` of `tx` with `output`.
    async fn brought(&self, what: &str, tx: &[u8], output: Value) -> Told {
        let body = json!({ "tx": tx, "outputs": [output], "description": "a bundle" });
        self.post(what, "/internalizeAction", body).await
    }

    /// The wallet payment of output `vout`.
    fn payment(&self, vout: u32) -> Value {
        payment_of(vout, PREFIX, SUFFIX, &self.sender.to_hex())
    }

    /// `POST /createAction`, unsigned, of `satoshis` to another key, that
    /// names output 0 of each of `named` and brings `beef`.
    async fn action(
        &self,
        what: &str,
        satoshis: u64,
        named: &[&Transaction],
        beef: Option<Vec<u8>>,
        word: Option<&str>,
    ) -> Told {
        let coin = |tx: &&Transaction| {
            json!({ "outpoint": format!("{}.0", tx.id()),
                "inputDescription": "a named coin", "unlockingScriptLength": 1 })
        };
        let mut body = json!({
            "description": "an action of a bundle",
            "outputs": [{ "lockingScript": hex::encode(other_lock()), "satoshis": satoshis,
                "outputDescription": "an output" }],
            "options": { "signAndProcess": false, "randomizeOutputs": false },
        });
        if !named.is_empty() {
            body["inputs"] = named.iter().map(coin).collect();
        }
        if let Some(beef) = beef {
            body["inputBEEF"] = json!(beef);
        }
        if let Some(word) = word {
            body["allowPending"] = json!(word);
        }
        self.post(what, "/createAction", body).await
    }

    /// `GET /tx/{txid}`, printed.
    async fn word(&self, txid: &str) -> Value {
        let (status, body) = get_from(&self.app, &format!("/tx/{txid}")).await;
        println!("     GET /tx {status} {body}");
        body
    }
}

/// The keys of a payment made ahead of the wallet it pays.
struct Paying {
    root: PrivateKey,
    sender: PublicKey,
}

impl Paying {
    fn new() -> Self {
        Self {
            root: PrivateKey::random(),
            sender: PrivateKey::random().public_key(),
        }
    }

    fn lock(&self) -> Vec<u8> {
        p2pkh(&derived(&self.root, &self.sender, PREFIX, SUFFIX))
    }
}

/// (a) A payment in a confiscation transaction, with its proof and without;
/// and one that spends such a transaction's coin, by the blocks on it.
#[tokio::test]
async fn a_payment_in_a_confiscation_transaction() {
    let keys = Paying::new();
    let maker = maker();
    let form = hex::decode(FORM).unwrap();
    let paid = made(&[(&maker, 0)], &[(0, form.clone()), (4_500, keys.lock())]);
    let at = TIP - 5;
    let scene = Scene::of(&keys, &[(&maker, DEEP), (&paid, at)]).await;

    let unproven = atomic(&[(&maker, Some(DEEP)), (&paid, None)]);
    let told = scene
        .brought("(a) without its proof", &unproven, scene.payment(1))
        .await;
    told.refused(NOT_JUDGED);
    assert_eq!(scene.word(&paid.id()).await["code"], "NOT_FOUND");
    assert_eq!(balance(&scene.wallet).await, 0);

    // The same transaction, presented again with its proof.
    let proven = atomic(&[(&paid, Some(at))]);
    let told = scene
        .brought("(a) with its proof", &proven, scene.payment(1))
        .await;
    assert_eq!((told.status, &told.body), (200, &json!({"accepted": true})));
    // No row of the tracker's is written for a payment that comes proven.
    assert_eq!(scene.word(&paid.id()).await["code"], "NOT_FOUND");
    assert_eq!(balance(&scene.wallet).await, 4_500);

    for blocks in [999, 1_000] {
        let at = TIP + 1 - blocks;
        let taken = made(&[(&maker, 0)], &[(0, form.clone()), (5_000, anyone())]);
        let paid = made(&[(&taken, 1)], &[(4_500, keys.lock())]);
        let scene = Scene::of(&keys, &[(&taken, at)]).await;
        let tx = atomic(&[(&taken, Some(at)), (&paid, None)]);
        let what = format!("(a) over its coin, {blocks} blocks on");
        let told = scene.brought(&what, &tx, scene.payment(0)).await;
        if blocks < 1_000 {
            told.refused(NOT_JUDGED);
        } else {
            assert_eq!(told.status, 200);
        }
    }
}

/// (b) `inputBEEF` carries a confiscation transaction as an ancestor of the
/// coin the call names.
#[tokio::test]
async fn an_action_over_a_confiscation_transaction() {
    let keys = Paying::new();
    let maker = maker();
    let form = hex::decode(FORM).unwrap();
    let taken = made(&[(&maker, 0)], &[(0, form), (5_000, anyone())]);
    let child = made(&[(&taken, 1)], &[(4_500, anyone())]);
    for (what, at, judged) in [
        ("(b) without its proof", None, false),
        ("(b) with it, 6 blocks on", Some(TIP - 5), false),
        ("(b) with it, 1,000 blocks on", Some(TIP - 999), true),
    ] {
        let mut blocks = vec![(&maker, DEEP)];
        blocks.extend(at.map(|at| (&taken, at)));
        let scene = Scene::of(&keys, &blocks).await;
        let rows = [(&maker, Some(DEEP)), (&taken, at), (&child, None)];
        // A proven transaction brings no ancestor.
        let beef = bundle(&rows[usize::from(at.is_some())..]);
        let told = scene.action(what, 500, &[&child], Some(beef), None).await;
        if judged {
            assert_eq!(told.status, 200, "{what}");
        } else {
            told.refused(NOT_JUDGED);
        }
    }
}

/// (c) Two unproven transactions of one bundle spend one coin, in every order
/// of its rows, under a subject built on both; the control spends two coins.
#[tokio::test]
async fn one_coin_spent_twice_in_one_bundle() {
    let keys = Paying::new();
    let maker = maker();
    for one_coin in [true, false] {
        let first = made(&[(&maker, 0)], &[(4_000, anyone())]);
        let second = made(&[(&maker, u32::from(!one_coin))], &[(3_900, anyone())]);
        let paid = made(&[(&first, 0), (&second, 0)], &[(7_000, keys.lock())]);
        let two = [(&maker, Some(DEEP)), (&first, None), (&second, None)];
        let whole = [two[0], two[1], two[2], (&paid, None)];
        let what = if one_coin { "one coin" } else { "two coins" };
        let mut told = Vec::new();
        for (at, order) in orders(&two).iter().enumerate() {
            let scene = Scene::of(&keys, &[(&maker, DEEP)]).await;
            let what = format!("(c) {what}, order {at}, createAction names a coin of each");
            let beef = Some(bundle(order));
            let named = [&first, &second];
            told.push(scene.action(&what, 500, &named, beef, None).await);
        }
        for (at, order) in orders(&whole).iter().enumerate() {
            let scene = Scene::of(&keys, &[(&maker, DEEP)]).await;
            let door = format!("(c) {what}, order {at}, internalizeAction");
            let (tx, payment) = (atomic_of(&paid, order), scene.payment(0));
            told.push(scene.brought(&door, &tx, payment).await);
            let scene = Scene::of(&keys, &[(&maker, DEEP)]).await;
            let under = format!("(c) {what}, order {at}, createAction names the coin above");
            let beef = Some(bundle(order));
            told.push(scene.action(&under, 500, &[&paid], beef, None).await);
        }
        assert_eq!(told.len(), 6 + 24 * 2);
        for told in told {
            if one_coin {
                told.refused(TWICE);
            } else {
                assert_eq!(told.status, 200);
            }
        }
    }
}

/// (c) The same coin where one of its two spenders is proven: it has the coin.
#[tokio::test]
async fn one_coin_spent_by_a_proven_transaction_and_an_unproven_one() {
    let keys = Paying::new();
    let maker = maker();
    let mined = made(&[(&maker, 0)], &[(4_000, anyone())]);
    let paid = made(&[(&maker, 0), (&mined, 0)], &[(7_000, keys.lock())]);
    let rows = [
        (&maker, Some(DEEP)),
        (&mined, Some(DEEP + 1)),
        (&paid, None),
    ];
    let blocks = [(&maker, DEEP), (&mined, DEEP + 1)];
    let scene = Scene::of(&keys, &blocks).await;
    let what = "(c) beside a proven spender, internalizeAction";
    let told = scene.brought(what, &atomic(&rows), scene.payment(0)).await;
    told.refused(TWICE);
    let scene = Scene::of(&keys, &blocks).await;
    let what = "(c) beside a proven spender, createAction";
    let told = scene
        .action(what, 500, &[&paid], Some(bundle(&rows)), None)
        .await;
    told.refused(TWICE);
}

/// Two payments to one wallet that spend one coin (or two), and the wallet.
struct Pair {
    one_coin: bool,
    scene: Scene,
    maker: Transaction,
    /// Its coin is held in a basket of the caller's, so no pick takes it.
    apart: Transaction,
    /// The wallet's change.
    ours: Transaction,
}

impl Pair {
    /// Neither taken in yet.
    async fn untaken(one_coin: bool) -> Self {
        let keys = Paying::new();
        let maker = maker();
        let apart = made(&[(&maker, 0)], &[(4_000, keys.lock())]);
        let ours = made(&[(&maker, u32::from(!one_coin))], &[(4_500, keys.lock())]);
        let scene = Scene::of(&keys, &[(&maker, DEEP)]).await;
        Self {
            one_coin,
            scene,
            maker,
            apart,
            ours,
        }
    }

    /// `tx` taken in at this wallet's door, as `output`.
    async fn take(&self, tx: &Transaction, output: Value) {
        let tx = atomic(&self.with_proof(tx));
        admitted(&self.scene.app, &tx, vec![output]).await;
    }

    /// Ours taken in as the wallet's change.
    async fn new(one_coin: bool) -> Self {
        let pair = Self::untaken(one_coin).await;
        pair.take(&pair.ours, pair.scene.payment(0)).await;
        pair
    }

    /// `tx` brought beside `first`, which is stored: taken too, or, where the
    /// two spend one coin, kept and held, naming `first`. Of two payments that
    /// spend one coin, one is counted, listed and offered to an action until a
    /// checked proof decides; the other is kept and waits.
    async fn beside(&self, tx: &Transaction, first: &Transaction, output: Value) {
        let brought = atomic(&self.with_proof(tx));
        let told = self.scene.brought("beside the first", &brought, output);
        let told = told.await;
        if self.one_coin {
            let review = &told.body["reviewActionResults"][0];
            let named = json!({ "txid": tx.id(), "status": "doubleSpend",
                "competingTxs": [first.id()] });
            assert_eq!((told.status, review), (400, &named), "{}", told.body);
            assert_eq!(told.body["sendWithResults"][0]["status"], "sending");
        } else {
            assert_eq!(told.status, 200, "{}", told.body);
        }
    }

    /// Both stored, the other one in a basket of the caller's.
    async fn stored(one_coin: bool) -> Self {
        let pair = Self::new(one_coin).await;
        let apart = insertion(0, "apart");
        pair.beside(&pair.apart, &pair.ours, apart).await;
        pair
    }

    fn with_proof<'a>(&'a self, tx: &'a Transaction) -> [Row<'a>; 2] {
        [(&self.maker, Some(DEEP)), (tx, None)]
    }
}

/// (d) Two spenders of one coin at `createAction`: the call brings one, names
/// one, or neither: refused where it brings or names one, a named one by name,
/// and an action of the
/// store's own two is given the coin of the one that is offered alone. (e) Without the caller's word
/// this wallet's gate answers first for a named coin no block holds.
#[tokio::test]
async fn a_pair_of_spenders_at_create_action() {
    let word = Some("received");
    for one_coin in [true, false] {
        let of = if one_coin { "one coin" } else { "two coins" };

        // Its bytes and its coin come with the call, and the pick adds ours.
        let pair = Pair::new(one_coin).await;
        let beef = bundle(&pair.with_proof(&pair.apart));
        let what = format!("(d) {of}, brought and named, the pick adds ours");
        let scene = &pair.scene;
        let told = scene
            .action(&what, 6_000, &[&pair.apart], Some(beef), word)
            .await;
        told.answers(one_coin, WAITS, &[&pair.ours]);

        // Its bytes alone come, and the store holds both.
        let pair = Pair::stored(one_coin).await;
        let beef = bundle(&pair.with_proof(&pair.apart));
        let what = format!("(d) {of}, its bytes brought, both stored");
        let scene = &pair.scene;
        let told = scene.action(&what, 1_000, &[], Some(beef), word).await;
        told.answers(one_coin, TWICE, &[&pair.ours]);

        // Its coin is named, and the store holds both.
        let pair = Pair::stored(one_coin).await;
        let what = format!("(d) {of}, named, no word");
        let named = [&pair.apart];
        let told = pair.scene.action(&what, 6_000, &named, None, None).await;
        println!("     (e) the gate's hold: {}", told.body["held"][0]);
        assert_eq!(told.body["code"], "INPUT_NOT_OFFERED");
        told.left_nothing();
        let what = format!("(d) {of}, named, the pick adds ours");
        let told = pair.scene.action(&what, 6_000, &named, None, word).await;
        told.answers(one_coin, WAITS, &[&pair.apart, &pair.ours]);

        // A coin of each is named, the store holding one and the call
        // bringing both.
        let pair = Pair::untaken(one_coin).await;
        pair.take(&pair.apart, insertion(0, "apart")).await;
        let mut rows = pair.with_proof(&pair.apart).to_vec();
        rows.push((&pair.ours, None));
        let what = format!("(d) {of}, a coin of each named, one stored");
        let (scene, named) = (&pair.scene, [&pair.apart, &pair.ours]);
        let told = scene
            .action(&what, 6_000, &named, Some(bundle(&rows)), word)
            .await;
        told.answers(one_coin, WAITS, &[&pair.apart]);
        // The same, the store holding both and the call bringing nothing.
        let pair = Pair::untaken(one_coin).await;
        pair.take(&pair.apart, insertion(0, "apart")).await;
        let output = insertion(0, "apart");
        pair.beside(&pair.ours, &pair.apart, output).await;
        let what = format!("(d) {of}, a coin of each named, both stored");
        let (scene, named) = (&pair.scene, [&pair.apart, &pair.ours]);
        let told = scene.action(&what, 6_000, &named, None, word).await;
        told.answers(one_coin, WAITS, &named);

        // Neither: both are the store's, and the call names nothing of them.
        for satoshis in [1_000, 6_000] {
            let pair = Pair::new(one_coin).await;
            let output = pair.scene.payment(0);
            pair.beside(&pair.apart, &pair.ours, output).await;
            // The coin two payments spend is counted once.
            let counted = balance(&pair.scene.wallet).await;
            assert_eq!(counted, if one_coin { 4_500 } else { 8_500 });
            let what = format!("(d) {of}, neither, an action of {satoshis}");
            let told = pair.scene.action(&what, satoshis, &[], None, word).await;
            println!("     apart {}, ours {}", pair.apart.id(), pair.ours.id());
            if satoshis < 4_500 {
                told.taken(&[&pair.ours]);
            } else if one_coin {
                // No action is built over two payments that spend one coin.
                let code = &told.body["code"];
                assert_eq!((told.status, code), (402, &json!("INSUFFICIENT_FUNDS")));
                told.left_nothing();
            } else {
                told.taken(&[&pair.ours, &pair.apart]);
            }
        }
    }
}
