//! The coins of a beaten payment's family (`crate::competitor_depth`): what
//! the payment spent, and what the payments built on it spent, while the
//! competitor that beat it is short of `SPEND_DEPTH`. That competitor's
//! block can still be replaced, and then the whole family is mined; a coin
//! freed before is spent twice.
//!
//! Real SQLite and the toolbox's `MockWalletServices` alone (its headers, its
//! explorers, its bytes), so nothing reaches the network.

use bsv_wallet_toolbox::WriteOne;
use std::sync::Arc;

use super::{assess, header, header_with_hash, opts, UserCoins};
use crate::test_support::coins::{coin, mined_coin, storage_for};
use crate::test_support::{fixture_txid, p2pkh, raw_tx, txid_of, TestChainTracker};
use crate::tracker_host::tests::{path_of, proof_answer};
use bsv_sdk::transaction::MerklePath;
use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::GetMerklePathResult;
use bsv_wallet_toolbox::{MonitorStorage, StorageSqlx, WalletServices, WalletStorageProvider};

mod holds;

/// The competitor's block.
const BEATEN_AT: u32 = 950;
/// The blocks of the wallet's own coins, one each.
const COINS_AT: [u32; 3] = [901, 902, 903];

/// Who P is, and whose coin the competitor takes from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// P is ours, and so is the coin.
    Ours,
    /// P is ours; the coin is somebody else's, beside one of ours.
    Foreign,
    /// P is ours and spends the caller's coins alone, none of ours.
    Outside,
    /// P is a received payment: it spends its payer's coins alone.
    Received,
}

/// A payment P that a competitor beat, and a payment C built on P's output.
struct Family {
    storage: StorageSqlx,
    user: i64,
    /// The competitor's block.
    beaten_at: u32,
    /// P's second input, a coin of ours; `None` for one that spends none.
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
    query.write_on(storage).await.unwrap();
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
        .write_on(storage)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, raw_tx, created_at, updated_at) \
         VALUES (?, 'unmined', 0, '{}', 0, '{}', ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(&txid)
    .bind(raw)
    .write_on(storage)
    .await
    .unwrap();
    for id in spends {
        sqlx::query(
            "UPDATE outputs SET spendable = 0, spent_by = \
             (SELECT transaction_id FROM transactions WHERE txid = ?) WHERE output_id = ?",
        )
        .bind(&txid)
        .bind(id)
        .write_on(storage)
        .await
        .unwrap();
    }
    output
}

impl Family {
    /// P and C live, the competitor named on P's request. A `received` P
    /// spends its payer's coins alone.
    async fn live(received: bool) -> Self {
        let shape = if received {
            Shape::Received
        } else {
            Shape::Ours
        };
        Self::of(shape).await
    }

    /// [`Self::live`] of `shape`, on a store of its own that this version
    /// opened before P was beaten.
    async fn of(shape: Shape) -> Self {
        let identity = "02".to_string() + &"ab".repeat(32);
        let (storage, user, basket) = storage_for(&identity).await;
        crate::store::first_open(&storage).await.unwrap();
        Self::beside(&storage, (user, basket), shape, (0xa1, 0), BEATEN_AT).await
    }

    /// [`Self::of`] on `storage`: its coins made from `seed` in the blocks
    /// [`COINS_AT`] plus `up`, its competitor's block `beaten_at`.
    async fn beside(
        storage: &StorageSqlx,
        at: (i64, i64),
        shape: Shape,
        (seed, up): (u8, u32),
        beaten_at: u32,
    ) -> Self {
        let mut coins = Vec::new();
        let mut ids = Vec::new();
        for (n, height) in COINS_AT.into_iter().enumerate() {
            let sats = [5_000, 6_000, 7_000][n];
            let (txid, id) = mined_coin(storage, at, seed + n as u8, sats, height + up).await;
            coins.push((txid.clone(), height + up));
            ids.push((txid, id));
        }
        let outside = ids[2].clone();
        let strangers = (fixture_txid(seed + 0x30), fixture_txid(seed + 0x31));
        let (first, second) = match shape {
            Shape::Received | Shape::Outside => strangers,
            Shape::Foreign => (strangers.0, ids[1].0.clone()),
            Shape::Ours => (ids[0].0.clone(), ids[1].0.clone()),
        };
        // A coin of ours that P does not spend is no coin of this family.
        let idle: &[usize] = match shape {
            Shape::Received | Shape::Outside => &[0, 1],
            Shape::Foreign => &[0],
            Shape::Ours => &[],
        };
        for n in idle {
            write(
                storage,
                "UPDATE outputs SET spendable = 0 WHERE txid = ?",
                &[&ids[*n].0],
            )
            .await;
        }
        let parent_raw = raw_tx(&[(&first, 0), (&second, 0)], &[(900, p2pkh([1; 20]))]);
        let parent = txid_of(&parent_raw);
        let spends = match shape {
            Shape::Received | Shape::Outside => vec![],
            Shape::Foreign => vec![ids[1].1],
            Shape::Ours => vec![ids[0].1, ids[1].1],
        };
        let made = shape != Shape::Received;
        let change = payment(storage, at, &parent_raw, made, &spends).await;
        let child_raw = raw_tx(&[(&parent, 0), (&outside.0, 0)], &[(800, p2pkh([2; 20]))]);
        payment(storage, at, &child_raw, true, &[change, outside.1]).await;
        let competitor_raw = raw_tx(&[(&first, 0)], &[(700, p2pkh([3; 20]))]);
        let competitor = txid_of(&competitor_raw);
        let named = serde_json::json!({ "competitorsQueued": [competitor] }).to_string();
        write(
            storage,
            "UPDATE proven_tx_reqs SET history = ? WHERE txid = ?",
            &[&named, &parent],
        )
        .await;
        Self {
            storage: storage.clone(),
            user: at.0,
            beaten_at,
            ours: matches!(shape, Shape::Ours | Shape::Foreign).then(|| ids[1].clone()),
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
        let path = path_of(&self.competitor, self.beaten_at);
        self.services_with(tip, replaced, proof_answer(Some(path)))
    }

    /// [`Self::services`] with `path` the answer to every ask for a proof.
    fn services_with(
        &self,
        tip: u32,
        replaced: bool,
        path: MockResponse<GetMerklePathResult>,
    ) -> MockWalletServices {
        let (txid, raw) = (&self.competitor, &self.competitor_raw);
        let services = crate::test_support::holds::competitor_known(txid, raw, path);
        for (txid, height) in &self.coins {
            services.set_header_for_height(header(*height, txid, 0));
        }
        // Every other block, each the one its own tip answered; what is above
        // a replaced block is replaced with it.
        let other = |height: u32| match replaced && height > self.beaten_at {
            true => "0e".repeat(32),
            false => "0c".repeat(32),
        };
        for height in self.beaten_at.saturating_sub(1)..tip {
            services.set_header_for_height(header_with_hash(height, &other(height), 0));
        }
        let root = if replaced {
            "0d".repeat(32)
        } else {
            self.competitor.clone()
        };
        services.set_header_for_height(header_with_hash(self.beaten_at, &root, 0));
        let at_tip = if tip == self.beaten_at {
            root
        } else {
            other(tip)
        };
        services.set_tip_header(header_with_hash(tip, &at_tip, 0));
        services
    }

    /// The wallet library's own road: its proof pass asks for the named
    /// competitor's bytes and proof, and ends P and all that is built on it.
    async fn beaten_by_the_library(&self) {
        let mut tracker = TestChainTracker::new(self.beaten_at);
        tracker.add_root(self.beaten_at, self.competitor.clone());
        self.storage.set_chain_tracker(Arc::new(tracker)).await;
        self.storage
            .set_max_acceptable_proof_height(u32::MAX)
            .await
            .unwrap();
        self.storage
            .set_services(Arc::new(self.services(self.beaten_at, false)));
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
        .write_on(&self.storage)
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
        crate::broadcast_reconcile::run_sweep(
            &self.storage,
            services,
            true,
            (30, &crate::tracker_host::TickOptions::default()),
        )
        .await
        .unwrap();
    }

    /// The holds' close step at `SPEND_DEPTH` 2.
    async fn close(&self, services: &MockWalletServices) {
        self.close_in(services, 0).await;
    }

    /// [`Self::close`], `minutes` from now.
    async fn close_in(&self, services: &dyn WalletServices, minutes: i64) {
        let now = chrono::Utc::now().timestamp() + minutes * 60;
        let tick = opts(2, true).tick();
        crate::refusal_hold::close_ended(&self.storage, services, &tick, now)
            .await
            .unwrap();
    }

    /// The output ids the gate offers at `SPEND_DEPTH` 2.
    async fn offered(&self, services: &MockWalletServices) -> Vec<i64> {
        let coins = UserCoins::new(&self.storage, self.user);
        let a = assess(coins, services, &opts(2, true), None).await.unwrap();
        let mut offered: Vec<i64> = a.offered.iter().map(|(id, _)| *id).collect();
        offered.sort_unstable();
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

    /// One block short of the depth nothing of the family is offered or
    /// counted, whatever an explorer lists and whatever the sweep then writes
    /// in a coin's column; at the depth all of it is. (The sum may fall: the
    /// change of a retired child is no coin any more.)
    async fn frees_at_the_depth_alone(&self) {
        let short = self.services(BEATEN_AT, false);
        let counted = || crate::store::refusal_hold::basket_beside_holds(self.storage.pool());
        self.close(&short).await;
        let before = counted().await.unwrap();
        for _ in 0..2 {
            self.sweep(&short).await;
            self.close(&short).await;
            assert_eq!(self.offered(&short).await, Vec::<i64>::new());
            assert!(
                counted().await.unwrap() <= before,
                "counted one block short"
            );
        }

        let deep = self.services(BEATEN_AT + 1, false);
        self.sweep(&deep).await;
        self.close(&deep).await;
        let mut owed = Vec::new();
        for (coin, id) in self.coins_owed() {
            assert!(self.open(id).await, "{coin} was not restored at the depth");
            owed.push(id);
        }
        owed.sort_unstable();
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
        let family = Family::opened(received).await;
        let short = family.services(BEATEN_AT, false);
        assert_eq!(
            family.offered(&short).await,
            Vec::<i64>::new(),
            "received {received}"
        );
        let deep = family.services(BEATEN_AT + 1, false);
        family.close(&deep).await;
        assert_eq!(family.offered(&deep).await.len(), family.coins_owed().len());
    }
}

impl Family {
    /// A family the library ended, its coins as a restore leaves them:
    /// spendable, no spender.
    async fn opened(received: bool) -> Self {
        let family = Self::live(received).await;
        family.beaten_by_the_library().await;
        for (_, id) in family.coins_owed() {
            sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
                .bind(id)
                .write_on(&family.storage)
                .await
                .unwrap();
        }
        family
    }
}

/// A stored proof higher than the true tip (the row of a block that is no
/// longer in the chain) says nothing of how deep the competitor is.
#[tokio::test]
async fn an_orphaned_higher_proof_does_not_end_the_withholding() {
    let family = Family::opened(false).await;
    let orphan = raw_tx(&[(&fixture_txid(0xd7), 0)], &[(1, p2pkh([9; 20]))]);
    family
        .prove(&txid_of(&orphan), &orphan, BEATEN_AT + 40)
        .await;
    let short = family.services(BEATEN_AT, false);
    assert_eq!(family.offered(&short).await, Vec::<i64>::new());
    family.close(&short).await;
    assert_eq!(family.offered(&short).await, Vec::<i64>::new());
}

/// The competitor's block was replaced: whether the store still holds the
/// old proof or the library has taken it out, the competitor is not at the
/// depth, however high the tip.
#[tokio::test]
async fn a_replaced_block_is_not_the_depth() {
    for received in [false, true] {
        let family = Family::opened(received).await;
        let replaced = family.services(BEATEN_AT + 60, true);
        assert_eq!(
            family.offered(&replaced).await,
            Vec::<i64>::new(),
            "row kept"
        );
        family.close(&replaced).await;
        assert!(family
            .storage
            .demote_stale_proof(&family.competitor)
            .await
            .unwrap());
        family.close(&replaced).await;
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
