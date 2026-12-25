//! `cleanup-abandoned` and a competitor's depth (`crate::competitor_depth`):
//! what it does while the competitor is short of `SPEND_DEPTH`, and at it.
//!
//! Real SQLite and the toolbox's mock services alone; the broadcast verifier
//! is switched off, so nothing reaches the network.

use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::{BoundSpender, UtxoVerdict};
use bsv_wallet_toolbox::{BlockHeader, Chain, GetMerklePathResult, StorageSqlx};

use super::{absent_everywhere, insert_output, insert_req, insert_tx, spent_coin_fixture};
use crate::commands::cleanup_abandoned::{
    reconcile, reconcile_with, InputSpend, InputWord, ReconcileReport,
};
use crate::config::{Config, Flags, RefusedPaymentCoins};
use crate::refusal_hold::{Holding, Road};

/// The competitor's block.
const BEATEN_AT: u32 = 950;

fn header(height: u32, merkle_root: &str) -> BlockHeader {
    BlockHeader {
        version: 1,
        previous_hash: "00".repeat(32),
        merkle_root: merkle_root.to_string(),
        time: 1_700_000_000,
        bits: 402_917_821,
        nonce: 7,
        height,
        hash: format!("{height:064x}"),
    }
}

/// `reconcile --execute` at `SPEND_DEPTH` 2 with the tip at `tip`: the chain
/// index names `competitor`, mined at 950, as the spender of every input.
async fn cleanup(storage: &StorageSqlx, competitor: &str, tip: u32) -> ReconcileReport {
    let path = bsv_sdk::transaction::MerklePath::from_coinbase_txid(
        competitor.parse().unwrap(),
        BEATEN_AT,
    );
    let services = MockWalletServices::builder()
        .is_utxo_with_spender_response(MockResponse::Success((
            UtxoVerdict::Spent,
            Some(BoundSpender {
                txid: competitor.to_string(),
                confirmed: true,
            }),
        )))
        .get_merkle_path_response(MockResponse::Success(GetMerklePathResult {
            name: Some("mock".to_string()),
            merkle_path: Some(path.to_hex().unwrap()),
            header: None,
            error: None,
            notes: vec![],
        }))
        .build();
    services.set_header_for_height(header(BEATEN_AT, competitor));
    services.set_tip_header(if tip == BEATEN_AT {
        header(BEATEN_AT, competitor)
    } else {
        header(tip, &"0c".repeat(32))
    });
    let vars = [
        ("SPEND_DEPTH", "2"),
        ("BSV_WALLET_SKIP_BROADCAST_VERIFY", "1"),
        ("CHAINTRACKS_URL", "off"),
    ];
    let config = Config::from_vars(
        &Flags::default(),
        vars.map(|(k, v)| (k.to_string(), v.to_string())),
    )
    .unwrap();
    reconcile(
        storage,
        &services,
        Chain::Main,
        &config,
        Road::CleanupAbandoned,
        0,
        true,
    )
    .await
    .unwrap()
}

/// An output's `spendable` and `spent_by`.
async fn lock(storage: &StorageSqlx, id: i64) -> (i64, Option<i64>) {
    sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
        .bind(id)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

async fn word(storage: &StorageSqlx, txid: &str) -> String {
    sqlx::query_scalar("SELECT status FROM transactions WHERE txid = ?")
        .bind(txid)
        .fetch_one(storage.pool())
        .await
        .unwrap()
}

/// The command itself, not its depth check alone: one block short of the
/// depth the payment, its input and its request stand; at the depth it is
/// ended.
#[tokio::test]
async fn cleanup_ends_a_beaten_payment_only_at_the_depth() {
    let (t, competitor) = ("a7".repeat(32), "98".repeat(32));
    let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;

    let short = cleanup(&storage, &competitor, BEATEN_AT).await;
    assert_eq!(short.conflict_below_depth, std::slice::from_ref(&t));
    assert!(short.conflicted.is_empty() && short.abandoned.is_empty());
    assert_eq!(lock(&storage, coin).await, (0, Some(t_row)));
    assert_eq!(word(&storage, &t).await, "sending");

    let deep = cleanup(&storage, &competitor, BEATEN_AT + 1).await;
    assert_eq!(deep.conflicted, std::slice::from_ref(&t));
    assert!(deep.conflict_below_depth.is_empty());
    assert_eq!(lock(&storage, coin).await, (0, None));
    assert_eq!(word(&storage, &t).await, "failed");
}

/// A payment built on one found beaten in the same pass is kept with it: its
/// own absence frees nothing while the competitor is short of the depth.
#[tokio::test]
async fn cleanup_keeps_what_is_built_on_a_payment_beaten_below_the_depth() {
    let (t, child, source) = ("a8".repeat(32), "a9".repeat(32), "22".repeat(32));
    let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
    let (user, basket): (i64, i64) =
        sqlx::query_as("SELECT user_id, basket_id FROM outputs WHERE output_id = ?")
            .bind(coin)
            .fetch_one(storage.pool())
            .await
            .unwrap();
    let child_row = insert_tx(&storage, user, &child, "sending").await;
    insert_req(&storage, &child, "unsent", "{}").await;
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE transaction_id = ?")
        .bind(child_row)
        .bind(t_row)
        .execute(storage.writer())
        .await
        .unwrap();
    let g = insert_tx(&storage, user, &source, "completed").await;
    let outside = insert_output(&storage, user, basket, g, &source, false, Some(child_row)).await;

    let report = reconcile_with(
        &storage,
        Holding::new(RefusedPaymentCoins::Release, Road::CleanupAbandoned),
        0,
        30,
        true,
        |_txid| async { absent_everywhere() },
        |src: String, _vout| async move {
            if src == "11".repeat(32) {
                InputWord::BelowDepth {
                    txid: "98".repeat(32),
                }
            } else {
                InputSpend::Unspent.into()
            }
        },
    )
    .await
    .unwrap();
    let mut kept = report.conflict_below_depth.clone();
    kept.sort();
    assert_eq!(kept, [t, child.clone()]);
    assert!(report.abandoned.is_empty());
    assert_eq!(lock(&storage, outside).await, (0, Some(child_row)));
    assert_eq!(word(&storage, &child).await, "sending");
}
