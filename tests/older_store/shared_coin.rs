//! THE OLD STORE HOLDS TWO PAYMENTS THAT SPEND ONE COIN (#746): beside its own
//! rows it received A (5,000) and B (6,000), each unproven and seen by a node,
//! A's word first, which spend one output of a stranger's mined transaction. The
//! rows are put in by SQL in the shapes 0.13.10 left of G and C: that version
//! took both and counted both.
//!
//! Of this wallet's doors the command line is run here; the served ones are in
//! `served_internalize_door/one_offered.rs`.

use bsv_sdk::script::{LockingScript, UnlockingScript};
use bsv_sdk::transaction::{Beef, MerklePath, Transaction, TransactionInput, TransactionOutput};
use bsv_sdk::wallet::{Counterparty, KeyDeriver, Protocol, SecurityLevel};

use super::first_spend::Held;
use super::*;

/// The stranger's block.
const AT: u32 = 700_301;
/// The mark an opening that looked the store through leaves.
const LOOKED: &str = "sharedCoinsRecorded";
/// The library's warning where the records cannot be written.
const NOT_RECORDED: &str = "shared_coin_records_not_written";
/// What an opening writes of the pair.
const OF_THE_PAIR: &str = "DELETE FROM monitor_events WHERE event = 'sharedCoinsRecorded' \
    OR (event = 'inputHeldByAnother' AND details LIKE '%\"coin\"%')";
/// The records of the pair and the marks, before that and after.
const NOT_YET: (usize, usize) = (0, 0);
const RECORDED: (usize, usize) = (2, 1);
const TO: &str = "1BitcoinEaterAddressDontSendf59kuE";

/// The derivation this wallet's deposit address is made with.
const DERIVATION: [&str; 2] = ["SfKxPIJNgdI=", "NaGLC6fMH50="];

/// The script of the old wallet's deposit address.
fn deposit() -> LockingScript {
    let keys = KeyDeriver::new(Some(PrivateKey::from_hex(ROOT).unwrap()));
    let protocol = Protocol::new(SecurityLevel::Counterparty, "3241645161d8");
    let anyone = Counterparty::Other(KeyDeriver::anyone_key().1);
    let key = keys.derive_public_key(&protocol, &DERIVATION.join(" "), &anyone, true);
    let hash = hex::encode(key.unwrap().hash160());
    LockingScript::from_hex(&format!("76a914{hash}88ac")).unwrap()
}

/// A spend of `coin` into `outputs`.
fn spend(coin: (bsv_sdk::Txid, u32), outputs: &[(u64, LockingScript)]) -> Transaction {
    let mut input = TransactionInput::new(coin.0, coin.1);
    input.unlocking_script = Some(UnlockingScript::from_hex("00").unwrap());
    let outputs = outputs.iter().cloned();
    let outputs = outputs.map(|(satoshis, lock)| TransactionOutput::new(satoshis, lock));
    Transaction::with_params(1, vec![input], outputs.collect(), 0)
}

/// The old store with A and B in it, and their txids.
struct Paired {
    old: Old,
    a: String,
    b: String,
}

impl Paired {
    async fn left() -> Self {
        let anyone = LockingScript::from_hex(&format!("14{}757551", "00".repeat(20))).unwrap();
        let none = bsv_sdk::Txid::from_hex(&"11".repeat(32)).unwrap();
        let maker = spend((none, 0), &[(10_000, anyone)]);
        let ours = deposit();
        let old = Old::left_beside(Some((AT, maker.id()))).await;
        let pair = [5_000, 6_000].map(|sats| spend((maker.txid(), 0), &[(sats, ours.clone())]));
        let mut raw = old.raw().await;
        for (id, tx) in (5i64..).zip(&pair) {
            let mut beef = Beef::new();
            let bump = beef.merge_bump(MerklePath::from_coinbase_txid(maker.txid(), AT));
            beef.merge_raw_tx(maker.to_binary(), Some(bump)).unwrap();
            beef.merge_raw_tx(tx.to_binary(), None).unwrap();
            let beef = beef.to_binary_atomic(tx.txid()).unwrap();
            let (satoshis, script) = (tx.outputs()[0].satoshis.unwrap(), ours.to_binary());
            for put in [
                "INSERT INTO transactions VALUES (?1, 1, NULL, 'unproven', 'pair' || ?1, 0, ?2, \
                 1, 0, 'a payment in', ?3, ?4, ?5, ?9, ?9)",
                "INSERT INTO proven_tx_reqs VALUES (?1, NULL, 'unmined', 1, 0, ?3, NULL, '{}', \
                 '{\"transactionIds\":[' || ?1 || ']}', ?5, ?4, ?9, ?9)",
                "INSERT INTO outputs VALUES (?1 + 10, 1, ?1, 1, 1, 1, 0, ?2, 'storage', 'receive', \
                 'P2PKH', NULL, ?3, ?6, ?7, ?8, NULL, NULL, NULL, NULL, 25, NULL, ?10, ?9, ?9)",
                "INSERT INTO broadcast_seen VALUES (?3, 'arc', 'seen', ?9)",
            ] {
                sqlx::query(put)
                    .bind(id)
                    .bind(i64::try_from(satoshis).unwrap())
                    .bind(tx.id())
                    .bind(&beef)
                    .bind(tx.to_binary())
                    .bind(KeyDeriver::anyone_key().1.to_hex())
                    .bind(DERIVATION[0])
                    .bind(DERIVATION[1])
                    .bind(format!("2026-12-29 14:4{id}:00"))
                    .bind(&script)
                    .execute(&mut raw)
                    .await
                    .unwrap();
            }
        }
        raw.close().await.unwrap();
        let [a, b] = pair.map(|tx| tx.id());
        Self { old, a, b }
    }

    /// The balance a command reads, how long it took, and what it warned of.
    fn balance(&self) -> (String, Duration, bool) {
        let (read, took, said) = self.old.run(&["balance"]);
        assert!(read, "{said}");
        let sum = said.split_whitespace().next().unwrap().to_string();
        (sum, took, said.contains(NOT_RECORDED))
    }

    /// The store as the version before this rule leaves it: its bytes indexed
    /// and its other records written, and none of the pair.
    async fn unrecorded() -> Self {
        let paired = Self::left().await;
        paired.balance();
        paired.old.sql(OF_THE_PAIR).await;
        assert_eq!(paired.records().await, NOT_YET);
        paired
    }

    /// The records of the pair, and the marks.
    async fn records(&self) -> (usize, usize) {
        let held = self.old.records().await;
        let marks = self.old.rows().await;
        let marks = marks["monitor_events"].iter();
        let marks = marks.filter(|row| row.contains(LOOKED)).count();
        let of_the_pair = held.iter().filter(|row| row.contains("\"coin\""));
        (of_the_pair.count(), marks)
    }

    /// The payments the last action made is built on.
    async fn paid_from(&self) -> Vec<&str> {
        let name = |txid: &String| match txid {
            txid if *txid == self.a => "A",
            txid if *txid == self.b => "B",
            txid if txid == G => "G",
            _ => "another",
        };
        let mut from: Vec<_> = self.old.paid_from().await.iter().map(name).collect();
        from.sort_unstable();
        from
    }
}

/// The first opening records the pair and changes no row that was there; the
/// balance is the good coin's 4,000 and A's 5,000, and was B's 6,000 more. The
/// second opening writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_pair_is_recorded_once_and_counted_once() {
    let paired = Paired::left().await;
    let before = paired.old.rows().await;
    assert_eq!(paired.records().await, NOT_YET);
    let (sum, _, warned) = paired.balance();
    assert_eq!((sum.as_str(), warned), ("9000", false));
    assert_eq!(paired.records().await, RECORDED);
    let first = paired.old.rows().await;
    for (table, rows) in &before {
        // A later version's columns stand after the row's own.
        let now = &first[table];
        let kept = |row: &String| now.iter().any(|now| now.starts_with(row.as_str()));
        assert!(rows.iter().all(kept), "{table}: {rows:#?}\n{now:#?}");
        // The records, and how far the index of inputs was read.
        if !["monitor_events", "monitor_state"].contains(&table.as_str()) {
            assert_eq!(now.len(), rows.len(), "{table}");
        }
    }
    assert_eq!(paired.balance().0, "9000");
    assert_eq!(paired.old.rows().await, first, "the second writes nothing");
}

/// An opening beside another program's write is not stopped: it warns, and
/// counts both. The next one records the pair, and writes nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn beside_a_write_the_pair_is_left_to_the_next_opening() {
    let paired = Paired::unrecorded().await;
    let before = paired.old.rows().await;
    let write = Held::on(&paired.old).await;
    let (sum, took, warned) = paired.balance();
    write.let_go().await;
    assert_eq!((sum.as_str(), warned), ("15000", true));
    assert!(took < AT_ONCE, "{took:?}");
    assert_eq!(paired.old.rows().await, before);

    let (sum, _, warned) = paired.balance();
    assert_eq!((sum.as_str(), warned), ("9000", false));
    assert_eq!(paired.records().await, RECORDED);
    let mut after = paired.old.rows().await;
    let events = "monitor_events".to_string();
    after.insert(events.clone(), before[&events].clone());
    assert_eq!(after, before, "the records alone");
}

/// THE WINDOW: a process that opened beside that write reads the store as the
/// version before this rule did for as long as it runs, the write long ended.
/// It counts and lists both; a payment only the two together cover is built
/// over both, and posted; and making it records nothing of the pair. The next
/// opening does, and what is built on B waits with it: nothing is counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wallet_that_opened_beside_a_write_counts_both_until_the_next_opening() {
    let paired = Paired::unrecorded().await;
    let write = Held::on(&paired.old).await;
    let served = paired.old.start();
    served.says(NOT_RECORDED).await;
    write.let_go().await;
    served.answers().await;

    let coin = |txid: &str, satoshis| (format!("{txid}.0"), satoshis);
    let (a, b) = (coin(&paired.a, 5_000), coin(&paired.b, 6_000));
    let mut both = vec![a, b, coin(G, 4_000)];
    both.sort();
    assert_eq!(served.listed().await, both);
    let counted = paired.old.balance_beside_a_write().await;
    assert_eq!(counted, "15000 satoshis");
    assert_eq!(paired.records().await, NOT_YET);

    let (status, body) = served.pay(10_500).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["sendWithResults"][0]["status"], "unproven", "{body}");
    assert_eq!(paired.paid_from().await, ["A", "B", "G"]);
    assert_eq!(paired.old.posts.lock().unwrap().len(), 1);
    assert_eq!(paired.records().await, NOT_YET);
    assert_eq!(served.pay(1_000).await.0, 200, "from its change");
    assert_eq!(paired.records().await, NOT_YET);
    drop(served);

    assert_eq!(paired.balance().0, "0");
    assert_eq!(paired.records().await, RECORDED);
}

/// The same window in a command, which is the opening and the spend.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_that_opened_beside_a_write_spends_both() {
    for args in [
        vec!["drain", TO],
        vec!["split", "--count", "2"],
        vec!["send", TO, "10500"],
    ] {
        let paired = Paired::unrecorded().await;
        let write = Held::on(&paired.old).await;
        let mut run = paired.old.command(&args);
        run.stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = run.spawn().unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let warned = lines.any(|line| line.unwrap().contains(NOT_RECORDED));
        write.let_go().await;
        let rest: Vec<String> = lines.map_while(Result::ok).collect();
        let done = child.wait().unwrap().success();
        assert!(warned && done, "{args:?}: {rest:?}");
        assert_eq!(paired.paid_from().await, ["A", "B", "G"], "{args:?}");
        assert_eq!(paired.old.posts.lock().unwrap().len(), 1, "{args:?}");
        assert_eq!(paired.records().await, NOT_YET, "{args:?}");
    }
}

/// The commands that spend, each on a store of its own whose first opening it
/// is: the good coin and A's, never B's, by pick or by name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_command_spends_the_payment_that_waits() {
    const WAITS: &str = "another payment of this wallet spends the same coin";
    const NAMED: &str = "spends an input that another transaction of the wallet spends";
    for (what, refusal) in [
        ("send 8500", None),
        ("split", None),
        ("drain", None),
        ("send 9500", Some(WAITS)),
        ("send from B", Some(NAMED)),
        ("split from B", Some(NAMED)),
    ] {
        let paired = Paired::left().await;
        let b = format!("{}:0", paired.b);
        let args = match what {
            "send 8500" => vec!["send", TO, "8500"],
            "send 9500" => vec!["send", TO, "9500"],
            "send from B" => vec!["send", TO, "1000", "--from", &b],
            "split from B" => vec!["split", "--count", "2", "--from", &b],
            "split" => vec!["split", "--count", "2"],
            _ => vec!["drain", TO],
        };
        let (done, _, said) = paired.old.run(&args);
        assert_eq!(done, refusal.is_none(), "{what}: {said}");
        assert!(said.contains(refusal.unwrap_or_default()), "{what}: {said}");
        let from: &[&str] = if done { &["A", "G"] } else { &[] };
        assert_eq!(paired.paid_from().await, from, "{what}");
    }
}
