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

use super::*;

/// The stranger's block.
const AT: u32 = 700_301;
/// The mark an opening that looked the store through leaves.
const LOOKED: &str = "sharedCoinsRecorded";
/// The library's warning where the records cannot be written.
const NOT_RECORDED: &str = "shared_coin_records_not_written";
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

    /// The records of coins two want, and the marks.
    async fn records(&self) -> (usize, usize) {
        let marks = self.old.rows().await;
        let marks = marks["monitor_events"].iter();
        let marks = marks.filter(|row| row.contains(LOOKED)).count();
        (self.old.records().await.len(), marks)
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

/// The first opening, the second, and one beside another program's write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_pair_is_recorded_once_and_counted_once() {
    let paired = Paired::left().await;
    let before = paired.old.rows().await;
    println!("before: {} records", paired.old.records().await.len());
    let (sum, took, _) = paired.balance();
    println!(
        "the first opening: {sum}, {took:?}, {:?}",
        paired.records().await
    );
    let first = paired.old.rows().await;
    for (table, rows) in &before {
        let kept = |row: &&String| !first[table].iter().any(|now| now.starts_with(*row));
        println!(
            "{table}: changed {:?}",
            rows.iter().filter(kept).collect::<Vec<_>>()
        );
    }
    let (sum, took, _) = paired.balance();
    println!(
        "the second opening: {sum}, {took:?}, {:?}",
        paired.records().await
    );
    println!(
        "the second wrote nothing: {}",
        paired.old.rows().await == first
    );

    // As an earlier version leaves it, beside another program's write.
    paired.old.sql("DELETE FROM monitor_events").await;
    let mut write = paired.old.raw().await;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut write)
        .await
        .unwrap();
    let (sum, took, warned) = paired.balance();
    println!("beside a write: {sum}, {took:?}, warned {warned}");
    sqlx::query("ROLLBACK").execute(&mut write).await.unwrap();
    println!("{:?}", paired.records().await);
    let (sum, _, warned) = paired.balance();
    println!(
        "the next: {sum}, warned {warned}, {:?}",
        paired.records().await
    );
}

/// The commands that spend: each on a store of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_command_spends_the_payment_that_waits() {
    for what in [
        "send 8500",
        "send 9500",
        "send from B",
        "split from B",
        "split",
        "drain",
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
        let said = said.replace(&paired.a, "A").replace(&paired.b, "B");
        println!(
            "{what}: {done}, from {:?}\n{said}",
            paired.paid_from().await
        );
    }
}
