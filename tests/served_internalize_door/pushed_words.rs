//! What a broadcaster pushes of an action every broadcaster refused at its
//! post (#746), over a real post through the spend gate's door: whether this
//! wallet would end the action, by its two questions (did a broadcaster take
//! it, did every broadcaster refuse its last post), beside what the wallet
//! library's own rule says when it is asked to end it (`abortAction`). The
//! two agree after every pushed word. Nothing is sent.
//!
//! The stand-ins carry the names the real services' results carry (`WoC`,
//! `arcTaal`, `ArcadeV2`, `Bitails`), by which the library keeps one word a
//! service. They state a rule for every service, a definitive refusal by each;
//! a refusal an explorer gives as an error is read as silence, and leaves the
//! payment held.

use crate::support::*;

use std::sync::atomic::{AtomicBool, Ordering};

use bsv_sdk::transaction::ChainTracker;
use bsv_sdk::wallet::{AbortActionArgs, WalletInterface};
use bsv_wallet_cli::broadcast_verify::{BroadcastVerification, PresenceReport};
use bsv_wallet_cli::server::broadcast_follow_up;
use bsv_wallet_cli::server::handlers::{abort_guarded, create_action_args, internalize_args};
use bsv_wallet_cli::server::post_word::answers::every_broadcaster_refused;
use bsv_wallet_cli::spend_gate::GateOptions;
use bsv_wallet_cli::{refusal_hold, retire_guard, tracker_host};
use bsv_wallet_toolbox::monitor::ArcadeEventsTask;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::{Arc, PostBeefResult};
use bsv_wallet_toolbox::{Result, StorageSqlx, Wallet, WriteOne};
use serde_json::json;

/// The first post taken (the received payment's), every later one refused by
/// a definitive word of each of the three broadcasters: Bitails, WhatsOnChain
/// (`WoC`) and Arcade or, where an address is given, the ARC that answers there.
struct Refusing(MockWalletServices, AtomicBool, Option<String>);

forward_to_the_mock!(Refusing, {
    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }

    async fn post_beef(&self, beef: &[u8], txids: &[String]) -> Result<Vec<PostBeefResult>> {
        if !self.1.swap(true, Ordering::SeqCst) {
            return self.0.post_beef(beef, txids).await;
        }
        let txid = txids.last().expect("a named transaction");
        let refused = |name| {
            let entry = json!({"txid": txid, "status": "465", "holding": "doesNotHold"});
            let result = json!({"name": name, "status": "error", "txid_results": [entry]});
            serde_json::from_value(result).unwrap()
        };
        let first = match &self.2 {
            Some(base) => {
                let arc = Arc::new(base.clone(), None, Some("arcTaal"))?;
                arc.post_beef(beef, txids).await?
            }
            None => refused("ArcadeV2"),
        };
        Ok(vec![first, refused("Bitails"), refused("WoC")])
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
async fn refused_action(arc: Option<String>) -> (Wallet<StorageSqlx, Refusing>, String) {
    let paid = Paid::new();
    let storage = rooted_store(&paid.root, Some(&[(PARENT_HEIGHT, paid.parent.as_str())])).await;
    let took = vec![success_post_beef_result("arc", &[])];
    let mock = MockWalletServices::builder()
        .height(900_000)
        .post_beef_response(MockResponse::Success(took))
        .build();
    let services = Refusing(mock, AtomicBool::new(false), arc);
    let wallet = Wallet::new(Some(paid.root.clone()), storage, services)
        .await
        .unwrap();
    let payment = json!({"tx": paid.tx, "outputs": paid.payment(), "description": "a payment"});
    let args = internalize_args(serde_json::from_value(payment).unwrap());
    let taken = wallet.internalize_action(args, Some("pushed.words")).await;
    assert!(taken.unwrap().accepted);
    tracker_host::door_word(wallet.storage(), &paid.txid).await;
    let txid = pay(&wallet).await.expect("a coin to pay with");
    (wallet, txid)
}

/// A payment of the wallet's coin through the spend gate's door: its txid,
/// or the refusal's words.
async fn pay(wallet: &Wallet<StorageSqlx, Refusing>) -> std::result::Result<String, String> {
    let request = json!({"description": "an action refused", "allowPending": "received",
        "outputs": [{"lockingScript": hex::encode(other_lock()), "satoshis": 1000,
            "outputDescription": "a payment"}]});
    let (args, pending) = create_action_args(serde_json::from_value(request).unwrap()).unwrap();
    let gate = GateOptions::default().with_allow_pending(pending);
    let made = bsv_wallet_cli::spend_gate::create_action(wallet, args, "pushed.words", &gate);
    let made = made.await.map_err(|e| format!("{e:?}"))?;
    Ok(made.txid.unwrap().to_string())
}

#[tokio::test]
async fn this_wallet_would_end_a_refused_action_where_the_library_would() {
    let eight = ["SEEN_IN_ORPHAN_MEMPOOL", "UNKNOWN"].repeat(5);
    for (name, pushed, ends) in [
        ("nothing", vec![], true),
        ("a take", vec!["SEEN_ON_NETWORK"], false),
        ("a refusal", vec!["REJECTED"], true),
        // The service keeps both transactions: it may still have this one.
        ("a double spend", vec!["DOUBLE_SPEND_ATTEMPTED"], false),
        (
            "a take, then a refusal",
            vec!["SEEN_ON_NETWORK", "REJECTED"],
            false,
        ),
        ("more than are kept", eight, true),
    ] {
        let (wallet, txid) = refused_action(None).await;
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

/// Two broadcasters refuse and keep nothing; the third is ARC, by its answer
/// (#746). The wallet ends the payment by itself only where ARC's word is
/// definitive and it keeps nothing: then the coin comes back and is spent
/// again. A lock time out of range (469) does not say what ARC keeps, and a
/// timeout told under 465 is no refusal: the payment is held once, its coin
/// is offered to nothing, and the served `abortAction` refuses it. The
/// library's own abort refuses the first and would end the second, which it
/// records as kept by nobody: this wallet does not end that one by itself.
#[tokio::test]
async fn only_a_refusal_that_keeps_nothing_ends_a_payment_beside_two_that_do() {
    for (http, body, ends, library_ends) in [
        (
            469,
            r#"{"status":469,"detail":"lock time out of range"}"#,
            false,
            false,
        ),
        (
            465,
            r#"{"status":465,"detail":"validation timed out"}"#,
            false,
            true,
        ),
        (
            465,
            r#"{"status":465,"detail":"STATEDREASON"}"#,
            true,
            false,
        ),
    ] {
        let said = (axum::http::StatusCode::from_u16(http).unwrap(), body);
        let answer = axum::routing::post(move || async move { said });
        let app = axum::Router::new().route("/v1/tx", answer);
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", socket.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(socket, app).await.ok() });
        let (wallet, txid) = refused_action(Some(base)).await;
        let (storage, services) = (wallet.storage(), wallet.services());

        let row = sqlx::query_as("SELECT history FROM proven_tx_reqs WHERE txid = ?");
        let (history,): (String,) = row.bind(&txid).fetch_one(storage.pool()).await.unwrap();
        assert_eq!(every_broadcaster_refused(&history, &txid), ends, "{body}");

        let absent = PresenceReport::from_verification(BroadcastVerification::Rejected);
        let opts = tracker_host::TickOptions::default();
        broadcast_follow_up::apply_presence_report(storage, services, &opts, &txid, &[], &absent)
            .await;
        let holds = refusal_hold::open_holds(storage.pool())
            .await
            .unwrap()
            .len();
        let status = broadcast_follow_up::tx_status(storage, &txid).await;
        let status = status.as_deref().unwrap_or_default();
        // The look that gives a retired payment's coins back, a minute on.
        sqlx::query("UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 minute')")
            .write_on(storage)
            .await
            .unwrap();
        storage
            .recheck_locked_inputs(services, 20, true)
            .await
            .unwrap();
        let next = pay(&wallet).await;

        let abort = || AbortActionArgs {
            reference: txid.clone(),
        };
        let door = abort_guarded(&wallet, abort(), "pushed.words").await;
        let door = door.map(|r| r.aborted).map_err(|e| format!("{e:?}"));
        let library = wallet.abort_action(abort(), Some("pushed.words")).await;
        println!("ARC {http} {body}: {status}, holds {holds}; next {next:?}; door {door:?}; library {library:?}");
        let word = if ends { ("failed", 0) } else { ("sending", 1) };
        assert_eq!((status, holds), word, "{body}");
        assert_eq!(next.is_ok(), ends, "{body}: {next:?}");
        assert!(door.is_err(), "{body}: {door:?}");
        assert_eq!(library.is_ok(), library_ends, "{body}: {library:?}");
    }
}
