//! The coins of a beaten payment's family (`crate::competitor_depth`): what
//! the payment spent, and what the payments built on it spent, while the
//! competitor that beat it is short of `SPEND_DEPTH`. That competitor's
//! block can still be replaced, and then the whole family is mined; a coin
//! freed before is spent twice.
//!
//! Real SQLite and the toolbox's `MockWalletServices` alone (its headers, its
//! explorers, its bytes), so nothing reaches the network.

use std::sync::Arc;

use super::{assess, header, header_with_hash, opts, UserCoins};
use crate::test_support::coins::{coin, mined_coin, storage_for};
use crate::test_support::{fixture_txid, p2pkh, raw_tx, txid_of, TestChainTracker};
use crate::tracker_host::tests::{path_of, proof_answer};
use bsv_sdk::transaction::MerklePath;
use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::GetRawTxResult;
use bsv_wallet_toolbox::{MonitorStorage, StorageSqlx, WalletStorageProvider};

/// The competitor's block.
const BEATEN_AT: u32 = 950;
/// The blocks of the wallet's own coins, one each.
const COINS_AT: [u32; 3] = [901, 902, 903];

/// A payment P that a competitor beat, and a payment C built on P's output.
struct Family {
    storage: StorageSqlx,
    user: i64,
    /// P's second input, a coin of ours; `None` for a received P.
    ours: Option<(String, i64)>,
    /// C's outside input, a coin of ours.
    outside: (String, i64),
    /// The wallet's mined coins, each with its block.
    coins: Vec<(String, u32)>,
    parent: String,
    child: String,
    /// The transaction that spends P's first input.
    competitor: String,
    competitor_raw: Vec<u8>,
}

async fn write(storage: &StorageSqlx, sql: &'static str, args: &[&str]) {
    let mut query = sqlx::query(sql);
    for arg in args {
        query = query.bind(arg.to_string());
    }
    query.execute(storage.writer()).await.unwrap();
}

/// One unproven payment of `user` with real bytes, its output 0 in the
/// default basket, its request `unmined`, spending each output id of `spends`.
async fn payment(
    storage: &StorageSqlx,
    at: (i64, i64),
    raw: &[u8],
    made: bool,
    spends: &[i64],
) -> i64 {
    let txid = txid_of(raw);
    let output = coin(storage, at, &txid, made, None, 900, 90).await;
    sqlx::query("UPDATE transactions SET raw_tx = ? WHERE txid = ?")
        .bind(raw)
        .bind(&txid)
        .execute(storage.writer())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unmined', 0, '{}', 0, '{}', ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(&txid)
    .bind(raw)
    .execute(storage.writer())
    .await
    .unwrap();
    for id in spends {
        sqlx::query(
            "UPDATE outputs SET spendable = 0, spent_by = \
             (SELECT transaction_id FROM transactions WHERE txid = ?) WHERE output_id = ?",
        )
        .bind(&txid)
        .bind(id)
        .execute(storage.writer())
        .await
        .unwrap();
    }
    output
}

impl Family {
    /// P and C live, the competitor named on P's request. A `received` P
    /// spends its payer's coins alone.
    async fn live(received: bool) -> Self {
        let identity = "02".to_string() + &"ab".repeat(32);
        let (storage, user, basket) = storage_for(&identity).await;
        let at = (user, basket);
        let mut coins = Vec::new();
        let mut ids = Vec::new();
        for (n, height) in COINS_AT.into_iter().enumerate() {
            let sats = [5_000, 6_000, 7_000][n];
            let (txid, id) = mined_coin(&storage, at, 0xa1 + n as u8, sats, height).await;
            coins.push((txid.clone(), height));
            ids.push((txid, id));
        }
        let outside = ids[2].clone();
        let (first, second) = if received {
            (fixture_txid(0xd1), fixture_txid(0xd2))
        } else {
            (ids[0].0.clone(), ids[1].0.clone())
        };
        if received {
            // The payer's coins are not ours: only C's outside input is.
            write(
                &storage,
                "UPDATE outputs SET spendable = 0 WHERE txid <> ?",
                &[&outside.0],
            )
            .await;
        }
        let parent_raw = raw_tx(&[(&first, 0), (&second, 0)], &[(900, p2pkh([1; 20]))]);
        let parent = txid_of(&parent_raw);
        let spends = if received {
            vec![]
        } else {
            vec![ids[0].1, ids[1].1]
        };
        let change = payment(&storage, at, &parent_raw, !received, &spends).await;
        let child_raw = raw_tx(&[(&parent, 0), (&outside.0, 0)], &[(800, p2pkh([2; 20]))]);
        payment(&storage, at, &child_raw, true, &[change, outside.1]).await;
        let competitor_raw = raw_tx(&[(&first, 0)], &[(700, p2pkh([3; 20]))]);
        let competitor = txid_of(&competitor_raw);
        let named = serde_json::json!({ "competitorsQueued": [competitor] }).to_string();
        write(
            &storage,
            "UPDATE proven_tx_reqs SET history = ? WHERE txid = ?",
            &[&named, &parent],
        )
        .await;
        Self {
            storage,
            user,
            ours: (!received).then(|| ids[1].clone()),
            outside,
            coins,
            parent,
            child: txid_of(&child_raw),
            competitor,
            competitor_raw,
        }
    }

    /// The headers with the tip at `tip`, the competitor's block carrying it
    /// (or, `replaced`, another block at its height), an explorer that lists
    /// every coin unspent, and the competitor's bytes and proof.
    fn services(&self, tip: u32, replaced: bool) -> MockWalletServices {
        let services = MockWalletServices::builder()
            .is_utxo_response(MockResponse::Success(true))
            .get_raw_tx_response(MockResponse::Success(GetRawTxResult {
                name: "mock".to_string(),
                txid: self.competitor.clone(),
                raw_tx: Some(self.competitor_raw.clone()),
                error: None,
                could_not_look: false,
            }))
            .get_merkle_path_response(proof_answer(Some(path_of(&self.competitor, BEATEN_AT))))
            .build();
        for (txid, height) in &self.coins {
            services.set_header_for_height(header(*height, txid, 0));
        }
        let root = if replaced {
            "0d".repeat(32)
        } else {
            self.competitor.clone()
        };
        services.set_header_for_height(header(BEATEN_AT, &root, 0));
        let at_tip = if tip == BEATEN_AT {
            root
        } else {
            "0c".repeat(32)
        };
        services.set_tip_header(header_with_hash(tip, &at_tip, 0));
        services
    }

    /// The wallet library's own road: its proof pass asks for the named
    /// competitor's bytes and proof, and ends P and all that is built on it.
    async fn beaten_by_the_library(&self) {
        let mut tracker = TestChainTracker::new(BEATEN_AT);
        tracker.add_root(BEATEN_AT, self.competitor.clone());
        self.storage.set_chain_tracker(Arc::new(tracker)).await;
        self.storage
            .set_max_acceptable_proof_height(u32::MAX)
            .await
            .unwrap();
        self.storage
            .set_services(Arc::new(self.services(BEATEN_AT, false)));
        self.storage
            .synchronize_transaction_statuses()
            .await
            .unwrap();
        assert_eq!(
            self.words(&self.parent).await,
            ("failed".into(), "doubleSpend".into())
        );
    }

    /// The other road: P ended, the competitor's proof on record, and C, which
    /// no broadcaster has taken, still being sent.
    async fn beaten_with_the_child_live(&self) {
        self.prove(&self.competitor, &self.competitor_raw, BEATEN_AT)
            .await;
        for (txid, word, request) in [
            (&self.parent, "failed", "doubleSpend"),
            (&self.child, "sending", "unsent"),
        ] {
            let transaction = "UPDATE transactions SET status = ? WHERE txid = ?";
            write(&self.storage, transaction, &[word, txid]).await;
            let asked = "UPDATE proven_tx_reqs SET status = ? WHERE txid = ?";
            write(&self.storage, asked, &[request, txid]).await;
        }
        // The input the competitor took is marked spent by its proof.
        write(
            &self.storage,
            "INSERT INTO locked_input_checks (output_id, attempts, last_verdict, next_check_at) \
             SELECT output_id, 0, 'spent-proven', CURRENT_TIMESTAMP FROM outputs \
             WHERE txid = ? AND spent_by IS NOT NULL",
            &[&self.coins[0].0],
        )
        .await;
    }

    /// A stored proof of `txid`, alone in a block at `height`.
    async fn prove(&self, txid: &str, raw: &[u8], height: u32) {
        sqlx::query(
            "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, raw_tx, created_at, updated_at) \
             VALUES (?1, ?2, 0, ?3, ?1, ?4, ?5, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(txid)
        .bind(i64::from(height))
        .bind("bb".repeat(32))
        .bind(MerklePath::from_coinbase_txid(txid.parse().unwrap(), height).to_binary().unwrap())
        .bind(raw)
        .execute(self.storage.writer())
        .await
        .unwrap();
    }

    /// A transaction's word and its request's.
    async fn words(&self, txid: &str) -> (String, String) {
        sqlx::query_as(
            "SELECT t.status, r.status FROM transactions t \
             JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.txid = ?",
        )
        .bind(txid)
        .fetch_one(self.storage.pool())
        .await
        .unwrap()
    }

    /// Whether an output's column reads spendable.
    async fn open(&self, id: i64) -> bool {
        sqlx::query_scalar::<_, i64>("SELECT spendable FROM outputs WHERE output_id = ?")
            .bind(id)
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
            == 1
    }

    /// This wallet's sweep with the tip at `tip`, every re-check due.
    async fn sweep(&self, services: &MockWalletServices) {
        write(
            &self.storage,
            "UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 minute') \
             WHERE last_verdict IS NOT 'spent-proven'",
            &[],
        )
        .await;
        let tick = opts(2, true).tick();
        crate::broadcast_reconcile::run_sweep(&self.storage, services, true, 30, &tick)
            .await
            .unwrap();
    }

    /// The output ids the gate offers at `SPEND_DEPTH` 2.
    async fn offered(&self, services: &MockWalletServices) -> Vec<i64> {
        let coins = UserCoins::new(&self.storage, self.user);
        let a = assess(coins, services, &opts(2, true), None).await.unwrap();
        let mut offered: Vec<i64> = a.offered.iter().map(|(id, _)| *id).collect();
        offered.sort();
        offered
    }

    /// The family's coins of ours that must come back at the depth.
    fn coins_owed(&self) -> Vec<(&'static str, i64)> {
        self.ours
            .iter()
            .map(|(_, id)| ("the payment's other input", *id))
            .chain([("the child's outside input", self.outside.1)])
            .collect()
    }

    /// One block short of the depth nothing of the family is freed or
    /// offered, whatever an explorer lists; at the depth all of it is.
    async fn frees_at_the_depth_alone(&self) {
        let short = self.services(BEATEN_AT, false);
        self.sweep(&short).await;
        for (coin, id) in self.coins_owed() {
            assert!(!self.open(id).await, "{coin} was restored one block short");
        }
        assert_eq!(self.offered(&short).await, Vec::<i64>::new());

        let deep = self.services(BEATEN_AT + 1, false);
        self.sweep(&deep).await;
        let mut owed = Vec::new();
        for (coin, id) in self.coins_owed() {
            assert!(self.open(id).await, "{coin} was not restored at the depth");
            owed.push(id);
        }
        owed.sort();
        assert_eq!(self.offered(&deep).await, owed);
        assert_eq!(self.words(&self.child).await.0, "failed");
    }
}

/// The library ends P and C at the competitor's first block; the sweep's
/// re-check must not then open the coin C spent. Own P, then received P.
#[tokio::test]
async fn a_family_the_library_failed_is_freed_only_at_the_depth() {
    for received in [false, true] {
        let family = Family::live(received).await;
        family.beaten_by_the_library().await;
        assert_eq!(
            family.words(&family.child).await.0,
            "failed",
            "received {received}"
        );
        assert!(
            !family.open(family.outside.1).await,
            "the library frees nothing itself"
        );
        family.frees_at_the_depth_alone().await;
    }
}

/// P ended and C still live: the sweep must not retire C under it before the
/// depth, which would free C's outside input at once.
#[tokio::test]
async fn a_live_child_of_a_beaten_payment_is_retired_only_at_the_depth() {
    for received in [false, true] {
        let family = Family::live(received).await;
        family.beaten_with_the_child_live().await;
        family.frees_at_the_depth_alone().await;
    }
}

/// Coins a road has already opened again are not offered before the depth.
#[tokio::test]
async fn an_opened_coin_of_the_family_is_not_offered_before_the_depth() {
    for received in [false, true] {
        let family = Family::live(received).await;
        family.beaten_by_the_library().await;
        for (_, id) in family.coins_owed() {
            family.open_by_hand(id).await;
        }
        let short = family.services(BEATEN_AT, false);
        assert_eq!(
            family.offered(&short).await,
            Vec::<i64>::new(),
            "received {received}"
        );
        let deep = family.services(BEATEN_AT + 1, false);
        assert_eq!(family.offered(&deep).await.len(), family.coins_owed().len());
    }
}

impl Family {
    /// The coin as a restore leaves it: spendable, no spender.
    async fn open_by_hand(&self, id: i64) {
        sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
            .bind(id)
            .execute(self.storage.writer())
            .await
            .unwrap();
    }
}

/// A stored proof higher than the true tip (the row of a block that is no
/// longer in the chain) says nothing of how deep the competitor is.
#[tokio::test]
async fn an_orphaned_higher_proof_does_not_end_the_withholding() {
    let family = Family::live(false).await;
    family.beaten_by_the_library().await;
    for (_, id) in family.coins_owed() {
        family.open_by_hand(id).await;
    }
    let orphan = raw_tx(&[(&fixture_txid(0xd7), 0)], &[(1, p2pkh([9; 20]))]);
    family
        .prove(&txid_of(&orphan), &orphan, BEATEN_AT + 40)
        .await;
    let short = family.services(BEATEN_AT, false);
    assert_eq!(family.offered(&short).await, Vec::<i64>::new());
}

/// The competitor's block was replaced: whether the store still holds the
/// old proof or the library has taken it out, the competitor is not at the
/// depth, however high the tip.
#[tokio::test]
async fn a_replaced_block_is_not_the_depth() {
    for received in [false, true] {
        let family = Family::live(received).await;
        family.beaten_by_the_library().await;
        for (_, id) in family.coins_owed() {
            family.open_by_hand(id).await;
        }
        let replaced = family.services(BEATEN_AT + 60, true);
        assert_eq!(
            family.offered(&replaced).await,
            Vec::<i64>::new(),
            "row kept"
        );
        assert!(family
            .storage
            .demote_stale_proof(&family.competitor)
            .await
            .unwrap());
        assert_eq!(
            family.offered(&replaced).await,
            Vec::<i64>::new(),
            "row gone, received {received}"
        );
    }
}

/// A received payment built on a beaten one fell with it: `GET /tx/{txid}`
/// says it was beaten and names what beat it, never that nobody answered.
#[tokio::test]
async fn a_received_child_of_a_beaten_payment_reads_beaten() {
    use crate::receive_door::{standing, Standing, ENDED};
    let family = Family::live(true).await;
    write(
        &family.storage,
        "UPDATE transactions SET is_outgoing = 0, status = 'sending' WHERE txid = ?",
        &[&family.child],
    )
    .await;
    write(
        &family.storage,
        "UPDATE proven_tx_reqs SET status = 'unsent' WHERE txid = ?",
        &[&family.child],
    )
    .await;
    let read = || standing(&family.storage, &family.child);
    assert_eq!(read().await.unwrap(), Some(Standing::Held));
    family.beaten_by_the_library().await;
    assert_eq!(
        family.words(&family.child).await,
        ("failed".into(), "invalid".into())
    );
    let stands = read().await.unwrap().unwrap();
    assert_eq!(stands.state(), "beaten");
    let said = stands.message();
    assert!(
        said.contains(&family.parent) && said.contains(&family.competitor),
        "{said}"
    );
    assert!(
        !said.contains(ENDED) && !said.contains("send this same payment"),
        "{said}"
    );

    // The competitor's proof is off the record: no name, and beaten still.
    family
        .storage
        .demote_stale_proof(&family.competitor)
        .await
        .unwrap();
    let said = read().await.unwrap().unwrap().message();
    assert!(
        said.starts_with("beaten: ") && !said.contains(&family.competitor),
        "{said}"
    );
}
