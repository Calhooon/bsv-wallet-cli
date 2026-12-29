//! #313: the actual allocator and signer spend a named receipt beside a proven coin.
use super::*;
use bsv_wallet_toolbox::WriteOne;

fn draft_payment(satoshis: u64) -> CreateActionArgs {
    let mut args = pay(satoshis);
    let options = args.options.as_mut().unwrap();
    options.no_send = Some(true);
    options.randomize_outputs = Some(false);
    args
}

async fn matching_proven_coin(
    wallet: &Wallet<StorageSqlx, MockWalletServices>,
    row: &sqlx::sqlite::SqliteRow,
    user: i64,
    basket: i64,
) -> i64 {
    let lock: Vec<u8> = row.get("locking_script");
    let (proven, id) = mined_coin_with_lock(
        wallet.storage(),
        (user, basket),
        0xbb,
        50_000,
        901,
        &hex::encode(lock),
    )
    .await;
    wallet
        .services()
        .set_header_for_height(header(901, &proven, 0));
    sqlx::query(
        "UPDATE outputs SET derivation_prefix = ?, derivation_suffix = ? WHERE output_id = ?",
    )
    .bind(row.get::<String, _>("derivation_prefix"))
    .bind(row.get::<String, _>("derivation_suffix"))
    .bind(id)
    .write_on(wallet.storage())
    .await
    .unwrap();
    id
}

async fn funded_receipt() -> (Wallet<StorageSqlx, MockWalletServices>, String, i64) {
    let wallet = wallet_with_signable_funding().await;
    let user = UserCoins::from_wallet(&wallet).await.unwrap();
    let row = user
        .query()
        .build()
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap();
    let source: i64 = row.get("output_id");
    let basket: i64 = sqlx::query_scalar(
        "SELECT basket_id FROM output_baskets WHERE user_id = ? AND name = 'default'",
    )
    .bind(user.user_id())
    .fetch_one(wallet.storage().pool())
    .await
    .unwrap();
    sqlx::query("UPDATE output_baskets SET number_of_desired_utxos = 0 WHERE basket_id = ?")
        .bind(basket)
        .write_on(wallet.storage())
        .await
        .unwrap();
    let proven_id = matching_proven_coin(&wallet, &row, user.user_id(), basket).await;
    let mut args = draft_payment(4_000);
    args.outputs.as_mut().unwrap()[0].locking_script = row.get("locking_script");
    let receipt = wallet
        .create_action_offering(args, Some("from.test"), &[source], &[source])
        .await
        .unwrap();
    let txid = receipt.txid.unwrap().to_string();
    // A synthetic received payment, with real signed bytes and stored ancestry.
    sqlx::query("UPDATE transactions SET is_outgoing = 0, status = 'unproven' WHERE txid = ?")
        .bind(&txid)
        .write_on(wallet.storage())
        .await
        .unwrap();
    sqlx::query("UPDATE outputs SET type = 'P2PKH', change = 1, spendable = 1, provided_by = 'storage', purpose = 'receive', basket_id = ?, derivation_prefix = ?, derivation_suffix = ? WHERE txid = ? AND vout = 0")
        .bind(basket).bind(row.get::<String, _>("derivation_prefix")).bind(row.get::<String, _>("derivation_suffix"))
        .bind(&txid).write_on(wallet.storage()).await.unwrap();
    super::node_holds(wallet.storage(), &txid).await;
    crate::test_support::coins::arrived_over_proven(wallet.storage(), &txid).await;
    (wallet, txid, proven_id)
}

#[tokio::test]
async fn named_receipt_requires_the_rule_then_is_signed_with_proven_coin_untouched() {
    let (wallet, receipt, proven_id) = funded_receipt().await;
    super::take_at(wallet.storage(), super::ReceivedTake::NodeCounted).await;
    let from = vec![(receipt.clone(), 0)];
    let args = draft_payment(1_000);
    let plain = opts(1, true);
    let refused = create_action_from(&wallet, args.clone(), "from.test", &plain, &from)
        .await
        .unwrap_err();
    // The library's answer, by name.
    assert!(matches!(refused, GateError::Wallet(_)), "{refused:?}");
    let refused = refused.to_string();
    assert!(refused.contains(&receipt), "{refused}");
    assert!(
        refused.ends_with("the action does not name underReceivedRule"),
        "{refused}"
    );
    let ruled = plain.with_allow_pending(AllowPending::ReceivedOnly(from.clone()));
    let answer = create_action_from(&wallet, args.clone(), "from.test", &ruled, &from)
        .await
        .unwrap();
    let txid = answer.txid.unwrap().to_string();
    let raw: Vec<u8> = sqlx::query_scalar("SELECT raw_tx FROM transactions WHERE txid = ?")
        .bind(&txid)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap();
    let tx = bsv_sdk::transaction::Transaction::from_binary(&raw).unwrap();
    assert_eq!(tx.inputs().len(), 1);
    assert_eq!(
        tx.inputs()[0].source_txid.map(|t| t.to_string()),
        Some(receipt.clone())
    );
    let spent: Option<i64> = sqlx::query_scalar("SELECT spent_by FROM outputs WHERE output_id = ?")
        .bind(proven_id)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap();
    assert!(spent.is_none(), "the proven coin must remain unspent");
    assert_eq!(
        rules_of(
            wallet.storage(),
            UserCoins::from_wallet(&wallet).await.unwrap().user_id()
        )
        .await
        .unwrap()[&txid],
        RECEIVED_PENDING
    );
    let repeated = create_action_from(&wallet, args, "from.test", &opts(1, true), &from)
        .await
        .unwrap_err();
    // The payment that spends it is named, before the library is asked.
    let GateError::Refused(repeated) = repeated else {
        panic!("{repeated:?}");
    };
    assert_eq!(
        repeated.held[0].reason,
        format!("spent by {txid} (unproven)")
    );
}

#[tokio::test]
async fn named_coins_refuse_foreign_duplicate_and_unmanaged_without_writes() {
    let (wallet, receipt, _) = funded_receipt().await;
    let before = stored_rows(wallet.storage()).await;
    let gate = opts(1, true).with_allow_received(true);
    let act = |from: Vec<(String, u32)>| {
        let (wallet, gate) = (&wallet, &gate);
        async move {
            let made = create_action_from(wallet, pay(1_000), "from.test", gate, &from);
            made.await.unwrap_err()
        }
    };
    let foreign = act(vec![(crate::test_support::fixture_txid(0xaa), 0)]).await;
    assert!(matches!(foreign, GateError::Scope(_)), "{foreign:?}");
    let twice = act(vec![(receipt.clone(), 0), (receipt.clone(), 0)]).await;
    assert!(matches!(twice, GateError::Wallet(_)), "{twice:?}");
    assert!(twice.to_string().ends_with("is named twice"), "{twice}");
    sqlx::query("UPDATE outputs SET change = 0 WHERE txid = ? AND vout = 0")
        .bind(&receipt)
        .write_on(wallet.storage())
        .await
        .unwrap();
    let unmanaged = act(vec![(receipt, 0)]).await;
    assert!(matches!(unmanaged, GateError::Wallet(_)), "{unmanaged:?}");
    let why = "is not wallet-managed change";
    assert!(unmanaged.to_string().ends_with(why), "{unmanaged}");
    assert_eq!(stored_rows(wallet.storage()).await, before);
}
