//! What a broadcaster pushes of an action every broadcaster refused at its
//! post (#746), over a real post through the spend gate's door: whether this
//! wallet would end the action, by its two questions (did a broadcaster take
//! it, did every broadcaster refuse its last post), beside what the wallet
//! library's own rule says when it is asked to end it (`abortAction`). The
//! two agree after every pushed word. Nothing is sent.

use crate::support::*;

use std::sync::atomic::{AtomicBool, Ordering};

use bsv_sdk::transaction::ChainTracker;
use bsv_sdk::wallet::{AbortActionArgs, WalletInterface};
use bsv_wallet_cli::server::handlers::{create_action_args, internalize_args};
use bsv_wallet_cli::server::post_word::answers::every_broadcaster_refused;
use bsv_wallet_cli::spend_gate::GateOptions;
use bsv_wallet_cli::{retire_guard, tracker_host};
use bsv_wallet_toolbox::monitor::ArcadeEventsTask;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::PostBeefResult;
use bsv_wallet_toolbox::{Result, StorageSqlx, Wallet};
use serde_json::json;

/// The first post taken (the received payment's), every later one refused by
/// a definitive word of each of the three broadcasters.
struct Refusing(MockWalletServices, AtomicBool);

forward_to_the_mock!(Refusing, {
    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }

    async fn post_beef(&self, beef: &[u8], txids: &[String]) -> Result<Vec<PostBeefResult>> {
        if !self.1.swap(true, Ordering::SeqCst) {
            return self.0.post_beef(beef, txids).await;
        }
        let txid = txids.last().expect("a named transaction");
        let names = ["ArcadeV2", "Bitails", "WhatsOnChain"];
        let refused = |name| {
            let entry = json!({"txid": txid, "status": "465", "holding": "doesNotHold"});
            let result = json!({"name": name, "status": "error", "txid_results": [entry]});
            serde_json::from_value(result).unwrap()
        };
        Ok(names.map(refused).into())
    }

    fn set_broadcast_memory(
        &self,
        memory: std::sync::Arc<dyn bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory>,
    ) {
        self.0.set_broadcast_memory(memory);
    }

    fn broadcast_memory(
        &self,
    ) -> Option<std::sync::Arc<dyn bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory>>
    {
        self.0.broadcast_memory()
    }
});

/// An action every broadcaster refused: its wallet and txid.
async fn refused_action() -> (Wallet<StorageSqlx, Refusing>, String) {
    let paid = Paid::new();
    let storage = rooted_store(&paid.root, Some(&[(PARENT_HEIGHT, paid.parent.as_str())])).await;
    let took = vec![success_post_beef_result("arc", &[])];
    let mock = MockWalletServices::builder()
        .height(900_000)
        .post_beef_response(MockResponse::Success(took))
        .build();
    let services = Refusing(mock, AtomicBool::new(false));
    let wallet = Wallet::new(Some(paid.root.clone()), storage, services)
        .await
        .unwrap();
    let payment = json!({"tx": paid.tx, "outputs": paid.payment(), "description": "a payment"});
    let args = internalize_args(serde_json::from_value(payment).unwrap());
    let taken = wallet.internalize_action(args, Some("pushed.words")).await;
    assert!(taken.unwrap().accepted);
    tracker_host::door_word(wallet.storage(), &paid.txid).await;
    let request = json!({"description": "an action refused", "allowPending": "received",
        "outputs": [{"lockingScript": hex::encode(other_lock()), "satoshis": 1000,
            "outputDescription": "a payment"}]});
    let (args, pending) = create_action_args(serde_json::from_value(request).unwrap()).unwrap();
    let gate = GateOptions::default().with_allow_pending(pending);
    let made = bsv_wallet_cli::spend_gate::create_action(&wallet, args, "pushed.words", &gate);
    let txid = made.await.unwrap().txid.unwrap().to_string();
    (wallet, txid)
}

#[tokio::test]
async fn this_wallet_would_end_a_refused_action_where_the_library_would() {
    let eight = ["SEEN_IN_ORPHAN_MEMPOOL", "UNKNOWN"].repeat(5);
    for (name, pushed, ends) in [
        ("nothing", vec![], true),
        ("a take", vec!["SEEN_ON_NETWORK"], false),
        ("a refusal", vec!["REJECTED"], true),
        ("a double spend", vec!["DOUBLE_SPEND_ATTEMPTED"], true),
        (
            "a take, then a refusal",
            vec!["SEEN_ON_NETWORK", "REJECTED"],
            false,
        ),
        ("more than are kept", eight, true),
    ] {
        let (wallet, txid) = refused_action().await;
        let storage = wallet.storage();
        for word in pushed {
            let event = serde_json::from_value(json!({"txid": txid, "txStatus": word})).unwrap();
            let ask = AtomicBool::new(false);
            let heard = ArcadeEventsTask::<StorageSqlx>::apply_event(storage, &event, &ask);
            heard.await.unwrap();
        }
        let row = sqlx::query_as("SELECT history FROM proven_tx_reqs WHERE txid = ?");
        let (history,): (String,) = row.bind(&txid).fetch_one(storage.pool()).await.unwrap();
        let took = retire_guard::broadcaster_took(storage.pool(), &txid)
            .await
            .unwrap();
        let refused = every_broadcaster_refused(&history, &txid);
        let args = AbortActionArgs {
            reference: txid.clone(),
        };
        let library = wallet.abort_action(args, Some("pushed.words")).await;
        let kept: serde_json::Value = serde_json::from_str(&history).unwrap();
        println!(
            "PUSHED {name}: took {took}, every broadcaster refused {refused}; library {:?}; {}",
            library
                .as_ref()
                .map(|r| r.aborted)
                .map_err(ToString::to_string),
            kept["heard"]["Arcade"]
        );
        assert_eq!(library.is_ok(), ends, "{name}: the library");
        assert_eq!(!took && refused, ends, "{name}: this wallet");
    }
}
