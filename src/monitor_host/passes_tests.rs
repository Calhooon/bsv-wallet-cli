//! The three passes a coin could come back by, as this host's monitor runs
//! them (#746): `unfail`, `review_status` and `purge`, each alone on a real
//! store. Nothing reaches the network. Where the library's whole pass would
//! give a coin back, the scene ends by running it: the coin was there to give.

use super::monitor;
use crate::test_support::coins::{coin, storage_for};
use crate::test_support::{fixture_txid, p2pkh, raw_tx, txid_of, TestChainTracker};
use async_trait::async_trait;
use bsv_sdk::transaction::{ChainTracker, ChainTrackerError};
use bsv_wallet_toolbox::monitor::tasks::PurgeConfig;
use bsv_wallet_toolbox::monitor::TaskConfig;
use bsv_wallet_toolbox::services::mock::{MockErrorKind, MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::{GetStatusForTxidsResult, TxStatusDetail};
use bsv_wallet_toolbox::WalletStorageProvider;
use bsv_wallet_toolbox::{MonitorOptions, MonitorStorage, StorageSqlx, WriteOne};
use chrono::{DateTime, Duration, Utc};
use std::sync::Arc;

const HEIGHT: u32 = 900;

/// A header service that does not answer.
struct Silent;

#[async_trait]
impl ChainTracker for Silent {
    async fn is_valid_root_for_height(&self, _: &str, _: u32) -> Result<bool, ChainTrackerError> {
        Err(ChainTrackerError::NetworkError("no answer".to_string()))
    }
    async fn current_height(&self) -> Result<u32, ChainTrackerError> {
        Err(ChainTrackerError::NetworkError("no answer".to_string()))
    }
}

/// A store and its user's default basket.
struct Scene {
    storage: StorageSqlx,
    at: (i64, i64),
}

/// An output of the scene: its row, its transaction and that one's bytes.
struct Paid {
    id: i64,
    txid: String,
    raw: Vec<u8>,
}

impl Scene {
    async fn new() -> Self {
        let (storage, user, basket) = storage_for(&("02".to_string() + &"ab".repeat(32))).await;
        crate::store::first_open(&storage).await.unwrap();
        // The header task has read a tip: what is mined here is deep enough.
        let gate = storage.set_max_acceptable_proof_height(u32::MAX).await;
        gate.unwrap();
        let at = (user, basket);
        Self { storage, at }
    }

    async fn write(&self, sql: &'static str, args: &[&str]) {
        let mut query = sqlx::query(sql);
        for arg in args {
            query = query.bind((*arg).to_string());
        }
        query.write_on(&self.storage).await.unwrap();
    }

    /// A transaction that spends output 0 of each of `inputs`, with one
    /// output of ours; `made` by us or received; `mined` with a stored proof
    /// this store has not checked. Its row reads `word`, its request `request`.
    async fn pays(
        &self,
        inputs: &[&str],
        satoshis: u64,
        (made, mined): (bool, bool),
        (word, request): (&str, &str),
    ) -> Paid {
        let inputs: Vec<(&str, u32)> = inputs.iter().map(|txid| (*txid, 0)).collect();
        let raw = raw_tx(&inputs, &[(satoshis, p2pkh([7; 20]))]);
        let txid = txid_of(&raw);
        let sats = i64::try_from(satoshis).unwrap();
        let id = coin(
            &self.storage,
            self.at,
            &txid,
            made,
            mined.then_some(HEIGHT),
            sats,
            90,
        )
        .await;
        for sql in [
            "UPDATE transactions SET raw_tx = ?1, status = ?3 WHERE txid = ?2",
            "UPDATE proven_txs SET raw_tx = ?1 WHERE txid = ?2 AND ?3 = ?3",
            "INSERT INTO proven_tx_reqs (raw_tx, txid, status, attempts, history, notified, notify, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 0, '{}', 0, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        ] {
            let said = if sql.starts_with("INSERT") { request } else { word };
            sqlx::query(sql)
                .bind(&raw)
                .bind(&txid)
                .bind(said.to_string())
                .write_on(&self.storage)
                .await
                .unwrap();
        }
        for table in [
            "UPDATE transactions SET proven_tx_id = (SELECT proven_tx_id FROM proven_txs WHERE txid = ?1) WHERE txid = ?1",
            "UPDATE proven_tx_reqs SET proven_tx_id = (SELECT proven_tx_id FROM proven_txs WHERE txid = ?1) WHERE txid = ?1",
        ] {
            self.write(table, &[&txid]).await;
        }
        Paid { id, txid, raw }
    }

    /// A mined coin of ours.
    async fn coin(&self, seed: u8) -> Paid {
        let source = fixture_txid(seed);
        let done = ("completed", "completed");
        self.pays(&[&source], 5_000, (false, true), done).await
    }

    /// `coin` spent by `spender` on its row.
    async fn spent(&self, coin: &Paid, spender: &Paid) {
        self.write(
            "UPDATE outputs SET spendable = 0, spent_by = \
             (SELECT transaction_id FROM transactions WHERE txid = ?1) \
             WHERE transaction_id = (SELECT transaction_id FROM transactions WHERE txid = ?2)",
            &[&spender.txid, &coin.txid],
        )
        .await;
    }

    /// `txid`'s row and request last written at `when`.
    async fn written_at(&self, txid: &str, when: DateTime<Utc>) {
        for sql in [
            "UPDATE transactions SET updated_at = ? WHERE txid = ?",
            "UPDATE proven_tx_reqs SET updated_at = ? WHERE txid = ?",
        ] {
            let query = sqlx::query(sql).bind(when).bind(txid.to_string());
            query.write_on(&self.storage).await.unwrap();
        }
    }

    /// Every coin's `spendable` and spender but those of `but`.
    async fn coins_but(&self, but: &[&Paid]) -> Vec<(i64, i64, Option<i64>)> {
        let all: Vec<(i64, i64, Option<i64>)> =
            sqlx::query_as("SELECT output_id, spendable, spent_by FROM outputs ORDER BY output_id")
                .fetch_all(self.storage.pool())
                .await
                .unwrap();
        all.into_iter()
            .filter(|(id, ..)| but.iter().all(|paid| paid.id != *id))
            .collect()
    }

    async fn open(&self, coin: &Paid) -> bool {
        let coins = self.coins_but(&[]).await;
        coins
            .iter()
            .any(|(id, open, _)| *id == coin.id && *open == 1)
    }

    async fn word(&self, paid: &Paid) -> String {
        sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
            .bind(&paid.txid)
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
    }

    async fn request(&self, paid: &Paid) -> Option<String> {
        sqlx::query_scalar("SELECT status FROM proven_tx_reqs WHERE txid = ?")
            .bind(&paid.txid)
            .fetch_optional(self.storage.pool())
            .await
            .unwrap()
    }

    /// The bytes on `paid`'s transaction row.
    async fn bytes(&self, paid: &Paid) -> Option<Vec<u8>> {
        sqlx::query_scalar("SELECT raw_tx FROM transactions WHERE txid = ?")
            .bind(&paid.txid)
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
    }

    /// Every locked input is due for its re-check.
    async fn all_due(&self) {
        self.storage.adopt_locked_inputs().await.unwrap();
        self.write(
            "UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 minute')",
            &[],
        )
        .await;
    }

    /// One run of this host's monitor with the task `on` alone.
    async fn run(
        &self,
        services: &Arc<MockWalletServices>,
        on: fn(&mut MonitorOptions) -> &mut TaskConfig,
    ) {
        let mut options = MonitorOptions::default();
        // What the planted rows spend, as an opening of the store reads it.
        self.storage.index_inputs_again().await.unwrap();
        let kept = on(&mut options).clone();
        let t = &mut options.tasks;
        assert!(kept.enabled, "on as the library sets it");
        for task in [
            &mut t.arcade_events,
            &mut t.check_for_proofs,
            &mut t.send_waiting,
            &mut t.fail_abandoned,
            &mut t.unfail,
            &mut t.clock,
            &mut t.new_header,
            &mut t.reorg,
            &mut t.check_no_sends,
            &mut t.review_status,
            &mut t.review_proven_txs,
            &mut t.purge,
            &mut t.compact_beef,
            &mut t.monitor_call_history,
            &mut t.sync_when_idle,
        ] {
            *task = TaskConfig::disabled();
        }
        *on(&mut options) = kept;
        self.storage.set_services(services.clone());
        let host = monitor(Arc::new(self.storage.clone()), services.clone(), options).unwrap();
        let ran = host.run_once().await.unwrap();
        assert_eq!(ran.len(), 1);
        for result in ran.values() {
            assert!(result.errors.is_empty(), "{:?}", result.errors);
        }
    }
}

/// Explorers that list every coin unspent, and know `mined` as mined.
fn services(mined: Option<&str>) -> Arc<MockWalletServices> {
    let known = mined.map(|txid| TxStatusDetail::new(txid, "mined", Some(3)));
    Arc::new(
        MockWalletServices::builder()
            .is_utxo_response(MockResponse::Success(true))
            .get_merkle_path_response(MockResponse::Error(
                MockErrorKind::ServiceError,
                "no proof yet".into(),
            ))
            .get_status_for_txids_response(MockResponse::Success(GetStatusForTxidsResult {
                name: "status".into(),
                status: "success".into(),
                error: None,
                results: known.into_iter().collect(),
            }))
            .build(),
    )
}

/// A payment of ours read as failed and since mined stands again, its change
/// open. Beside it another failed payment holds a coin the explorers list
/// unspent, due for its re-check, and a live one holds its own: the pass
/// moves neither.
#[tokio::test]
async fn unfail_raises_a_mined_payment_and_moves_no_other_payments_coin() {
    let scene = Scene::new().await;
    let (a, b, c) = (
        scene.coin(1).await,
        scene.coin(2).await,
        scene.coin(3).await,
    );
    let ours = (true, false);
    let ended = ("failed", "invalid");
    let wrong = scene.pays(&[&a.txid], 4_000, ours, ended).await;
    let failed = scene.pays(&[&b.txid], 4_100, ours, ended).await;
    let live = scene
        .pays(&[&c.txid], 4_200, ours, ("unproven", "unmined"))
        .await;
    for (coin, spender) in [(&a, &wrong), (&b, &failed), (&c, &live)] {
        scene.spent(coin, spender).await;
    }
    for paid in [&wrong, &failed] {
        let close = "UPDATE outputs SET spendable = 0 WHERE txid = ?";
        scene.write(close, &[&paid.txid]).await;
        scene
            .written_at(&paid.txid, Utc::now() - Duration::hours(2))
            .await;
    }
    scene.all_due().await;
    let before = scene.coins_but(&[&wrong]).await;

    let services = services(Some(&wrong.txid));
    scene.run(&services, |o| &mut o.tasks.unfail).await;

    assert_eq!(scene.word(&wrong).await, "unproven");
    assert_eq!(scene.request(&wrong).await.as_deref(), Some("unmined"));
    assert!(scene.open(&wrong).await, "its change");
    assert_eq!(scene.word(&failed).await, "failed");
    assert_eq!(scene.coins_but(&[&wrong]).await, before);

    scene.all_due().await;
    scene.storage.un_fail().await.unwrap();
    assert!(
        scene.open(&b).await,
        "the library's whole pass gives it back"
    );
}

/// A received payment whose request reads `invalid`, beside a stored proof of
/// another transaction that spends its input. With the header service silent
/// it stands, review after review; once the proof's root checks it ends, with
/// our unsent payment built on it. The other coin that one spent stays locked.
#[tokio::test]
async fn the_review_ends_a_received_payment_on_a_checked_root_and_frees_no_coin() {
    for whole in [false, true] {
        let scene = Scene::new().await;
        let (taken, outside) = (scene.coin(1).await, scene.coin(2).await);
        let mined = ("completed", "completed");
        let other = scene.pays(&[&taken.txid], 4_000, (true, true), mined).await;
        let word = ("unproven", "invalid");
        let received = scene
            .pays(&[&taken.txid], 4_100, (false, false), word)
            .await;
        let inputs = [received.txid.as_str(), &outside.txid];
        let unsent = ("sending", "unsent");
        let built = scene.pays(&inputs, 4_200, (true, false), unsent).await;
        scene.spent(&taken, &other).await;
        scene.spent(&received, &built).await;
        scene.spent(&outside, &built).await;
        let before = scene.coins_but(&[]).await;
        let services = services(None);

        scene.storage.set_chain_tracker(Arc::new(Silent)).await;
        for _ in 0..2 {
            scene.run(&services, |o| &mut o.tasks.review_status).await;
            assert_eq!(scene.word(&received).await, "unproven");
            assert_eq!(scene.word(&built).await, "sending");
            assert_eq!(scene.coins_but(&[]).await, before);
        }

        let headers = TestChainTracker::always_valid(HEIGHT + 100);
        scene.storage.set_chain_tracker(Arc::new(headers)).await;
        if whole {
            scene.storage.review_status().await.unwrap();
        } else {
            scene.run(&services, |o| &mut o.tasks.review_status).await;
        }
        assert_eq!(scene.word(&received).await, "failed");
        assert_eq!(scene.word(&built).await, "failed");
        assert_eq!(scene.open(&outside).await, whole, "whole review {whole}");
        if !whole {
            let spent = [&taken, &outside, &received];
            let ended = scene.coins_but(&[&built]).await;
            let was = before.iter().filter(|(id, ..)| *id != built.id).copied();
            assert_eq!(ended, was.collect::<Vec<_>>());
            for coin in spent {
                assert!(!scene.open(coin).await);
            }
        }
    }
}

/// A day past its age the purge deletes an ended payment's request and a
/// mined one's, and clears the mined one's bytes from its row; a day short of
/// it nothing. A payment that stands keeps its request and bytes however old,
/// and what it spends keeps its proof and a copy of its bytes. No coin moves.
#[tokio::test]
async fn the_purge_takes_nothing_young_and_nothing_a_live_payment_needs() {
    let age = i64::from(PurgeConfig::default().max_age_days);
    let scene = Scene::new().await;
    let ours = (true, false);
    let mut kept = Vec::new();
    let mut gone = Vec::new();
    for (n, days, list) in [(1, age - 1, &mut kept), (3, age + 1, &mut gone)] {
        let mined = scene.coin(n).await;
        let source = scene.coin(n + 1).await;
        let sats = 4_000 + u64::from(n);
        let failed = scene
            .pays(&[&source.txid], sats, ours, ("failed", "invalid"))
            .await;
        scene.spent(&source, &failed).await;
        for paid in [mined, failed] {
            scene
                .written_at(&paid.txid, Utc::now() - Duration::days(days))
                .await;
            list.push(paid);
        }
    }
    let long_ago = Utc::now() - Duration::days(400);
    let mut live = Vec::new();
    for (n, request) in [(5, "unmined"), (6, "invalid")] {
        let parent = scene.coin(n).await;
        let words = ("unproven", request);
        let paid = scene
            .pays(&[&parent.txid], 4_000 + u64::from(n), ours, words)
            .await;
        scene.spent(&parent, &paid).await;
        for txid in [&parent.txid, &paid.txid] {
            scene.written_at(txid, long_ago).await;
        }
        live.push((parent, paid, request));
    }
    let before = scene.coins_but(&[]).await;

    scene.run(&services(None), |o| &mut o.tasks.purge).await;

    for paid in &kept {
        assert!(scene.request(paid).await.is_some());
        assert_eq!(scene.bytes(paid).await.as_ref(), Some(&paid.raw));
    }
    for paid in &gone {
        assert_eq!(scene.request(paid).await, None);
    }
    assert_eq!(scene.bytes(&gone[0]).await, None, "the mined one's row");
    for (parent, paid, request) in &live {
        assert_eq!(scene.request(paid).await.as_deref(), Some(*request));
        assert_eq!(scene.bytes(paid).await.as_ref(), Some(&paid.raw));
        let held: Vec<(Vec<u8>, Vec<u8>)> =
            sqlx::query_as("SELECT raw_tx, merkle_path FROM proven_txs WHERE txid = ?")
                .bind(&parent.txid)
                .fetch_all(scene.storage.pool())
                .await
                .unwrap();
        assert_eq!(held.len(), 1, "its parent's proof");
        assert_eq!(held[0].0, parent.raw);
        assert!(!held[0].1.is_empty());
    }
    assert_eq!(scene.coins_but(&[]).await, before);
}
