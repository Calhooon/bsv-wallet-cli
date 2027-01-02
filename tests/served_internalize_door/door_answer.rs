//! WHAT A PAYER'S APP IS TOLD OF A PAYMENT THE STORE DOES NOT COUNT (#746):
//! `POST /internalizeAction` on the roads where a take was heard and the
//! payment is held all the same, each beside what `GET /tx/{txid}` says, the
//! tracker's row, and what the next presentation of the same payment is
//! answered once nothing stands in its way; then a plain take and a payment
//! another transaction's proof has beaten.
//!
//! One more road is not here: a counted payment brought by a sync of two
//! stores. This wallet has no door that syncs a store. The library's own
//! `tests/received_door_answer_tests.rs` holds it (`OverATakenOneBesideARival`).

use std::sync::Arc;

use axum::Router;
use bsv_sdk::transaction::{MockChainTracker, Transaction};
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::{BroadcastMemory, MonitorStorage, WriteOne, BROADCAST_STATUS_SEEN};
use serde_json::{json, Value};

use crate::support::*;

/// The block of the transaction that spends the payment's coin too.
const RIVAL_HEIGHT: u32 = PARENT_HEIGHT + 1;
/// The block of the payment's own proof.
const OWN_HEIGHT: u32 = PARENT_HEIGHT + 2;

/// What a payment is held on beside another one that is counted.
const BESIDE: &str = "another transaction is counted in its place, which spends a coin that it, \
                      or a payment it is built on, spends";

/// The payment's one answer, and what stands of it right after.
#[derive(Debug)]
struct Told {
    status: u16,
    body: Value,
    tx: Value,
    row: Option<(i64, String, String)>,
    balance: u64,
}

struct Scene {
    paid: Paid,
    wallet: WalletState,
    app: Router,
}

impl Scene {
    async fn new() -> Self {
        crate::seal::seal_network();
        let paid = Paid::new();
        // Every broadcaster takes a post, and the status sources know it.
        let known = json!({"name": "mock", "status": "success",
            "results": [{"txid": paid.txid, "status": "known"}]});
        let services = MockWalletServices::builder()
            .post_beef_response(MockResponse::Success(vec![success_post_beef_result(
                "arc",
                &[],
            )]))
            .get_status_for_txids_response(MockResponse::Success(
                serde_json::from_value(known).unwrap(),
            ))
            .build();
        let (wallet, app) = served_with(&paid.root, Some(&paid.parent), Arc::new(services)).await;
        Self { paid, wallet, app }
    }

    /// The header service carries `blocks` (`(height, root)`) and the
    /// block of the payment's parent.
    async fn headers(&self, blocks: &[(u32, &str)]) {
        let mut headers = MockChainTracker::new(900_000);
        headers.add_root(PARENT_HEIGHT, self.paid.parent.clone());
        for (height, root) in blocks {
            headers.add_root(*height, (*root).to_string());
        }
        let storage = self.wallet.storage();
        storage.set_chain_tracker(Arc::new(headers)).await;
    }

    /// A mined transaction that spends the payment's first coin, taken in
    /// through the same door with its proof: its txid.
    async fn beside_a_rival(&self) -> String {
        let (parent, _) = paying(&self.paid.lock, 5);
        let mut rival = Transaction::new();
        rival.inputs_mut().push(input(&parent.id(), 0));
        let (_, mut paying) = paying(&other_lock(), 1);
        rival.outputs_mut().append(paying.outputs_mut());
        rival.outputs_mut()[0].satoshis = Some(900);
        let txid = rival.id();
        self.headers(&[(RIVAL_HEIGHT, &txid)]).await;
        let tx = proven(&rival, RIVAL_HEIGHT);
        admitted(&self.app, &tx, vec![insertion(0, "theirs")]).await;
        txid
    }

    /// The payment presented as `tx`: what its app is told, printed.
    async fn told(&self, what: &str, tx: &[u8]) -> Told {
        let (status, body) = internalize(&self.app, tx, self.paid.payment()).await;
        let (_, tx) = get_from(&self.app, &format!("/tx/{}", self.paid.txid)).await;
        let row = sqlx::query_as("SELECT built, hints, word FROM tracker_states WHERE txid = ?")
            .bind(&self.paid.txid)
            .fetch_optional(self.wallet.storage().pool())
            .await
            .unwrap_or_default();
        let told = Told {
            status: status.as_u16(),
            body,
            tx,
            row,
            balance: balance(&self.wallet).await,
        };
        println!(
            "{what}: {} {}\n    GET /tx {}\n    the row {:?}\n    balance {}",
            told.status, told.body, told.tx, told.row, told.balance
        );
        told
    }
}

/// `tx` with a proof of its own at `height`, as `AtomicBEEF`.
fn proven(tx: &Transaction, height: u32) -> Vec<u8> {
    use bsv_sdk::transaction::{Beef, MerklePath};
    let txid = tx.id().parse().unwrap();
    let mut beef = Beef::new();
    let bump = beef.merge_bump(MerklePath::from_coinbase_txid(txid, height));
    beef.merge_raw_tx(tx.to_binary(), Some(bump)).unwrap();
    beef.to_binary_atomic(txid).unwrap()
}

/// A road up to the presentation, what is presented, and what clears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Road {
    /// A node takes the payment, and the write of that take fails.
    TheTakeIsNotWritten,
    /// A node's word is on record ahead of the payment, as an ancestor's is
    /// when its child is seen, beside a transaction whose checked proof has
    /// since left the chain.
    ANodesWordFirst,
    /// It comes with its own checked proof, above the height the store takes
    /// a proof at, beside a transaction whose proof is checked.
    ItsOwnProofDeferred,
}

const ROADS: [Road; 3] = [
    Road::TheTakeIsNotWritten,
    Road::ANodesWordFirst,
    Road::ItsOwnProofDeferred,
];

/// The scene ahead of the presentation, the bytes presented, and the
/// transaction beside it.
async fn ahead_of(road: Road) -> (Scene, Vec<u8>, Option<String>) {
    let scene = Scene::new().await;
    let storage = scene.wallet.storage();
    match road {
        Road::TheTakeIsNotWritten => {
            let cut = "CREATE TRIGGER cut BEFORE INSERT ON broadcast_seen \
                       WHEN NEW.status = 'seen' BEGIN SELECT RAISE(ABORT, 'cut'); END";
            sqlx::query(cut).write_on(storage).await.unwrap();
            let tx = scene.paid.tx.clone();
            (scene, tx, None)
        }
        Road::ANodesWordFirst => {
            let rival = scene.beside_a_rival().await;
            scene.headers(&[]).await;
            let seen = std::slice::from_ref(&scene.paid.txid);
            let memory = storage.sqlx_broadcast_memory();
            memory
                .record_broadcast_status_many("arcade", BROADCAST_STATUS_SEEN, seen)
                .await
                .unwrap();
            let tx = scene.paid.tx.clone();
            (scene, tx, Some(rival))
        }
        Road::ItsOwnProofDeferred => {
            let rival = scene.beside_a_rival().await;
            let own = scene.paid.txid.clone();
            let blocks = [(RIVAL_HEIGHT, rival.as_str()), (OWN_HEIGHT, own.as_str())];
            scene.headers(&blocks).await;
            let gate = storage.set_max_acceptable_proof_height(RIVAL_HEIGHT);
            gate.await.unwrap();
            let tx = scene.paid.carried_proven(OWN_HEIGHT);
            (scene, tx, Some(rival))
        }
    }
}

/// Nothing stands in the payment's way any more.
async fn cleared(scene: &Scene, road: Road, rival: Option<&str>) {
    let storage = scene.wallet.storage();
    match road {
        Road::TheTakeIsNotWritten => {
            let dropped = sqlx::query("DROP TRIGGER cut").write_on(storage).await;
            dropped.unwrap();
        }
        Road::ANodesWordFirst => {
            assert!(storage.demote_stale_proof(rival.unwrap()).await.unwrap());
        }
        Road::ItsOwnProofDeferred => {
            let gate = storage.set_max_acceptable_proof_height(OWN_HEIGHT);
            gate.await.unwrap();
        }
    }
}

/// `told` is the held answer: 400, code 5, `sending`, the library's held
/// sentence on the word it stands on (`on`), and none of it in the balance.
/// Who is named as spending its coin too.
fn held(told: &Told, on: &str) -> Value {
    assert_eq!((told.status, &told.body["code"]), (400, &json!(5)));
    let sent = &told.body["sendWithResults"][0]["status"];
    assert_eq!(sent, "sending", "{told:?}");
    let message = told.body["message"].as_str().unwrap();
    let says = format!("The payment is valid and held: {on}. It ");
    assert!(message.starts_with(&says), "{message}");
    assert!(message.ends_with("the payer has nothing more to do."));
    assert_eq!(told.balance, 0, "{told:?}");
    told.body["reviewActionResults"][0]["competingTxs"].clone()
}

/// `told` is the plain `accepted`, and the payment is in the balance.
fn accepted(told: &Told) {
    assert_eq!((told.status, &told.body), (200, &json!({"accepted": true})));
    assert_eq!(told.balance, 4_500, "{told:?}");
}

/// Held, and held when it is presented again, until nothing stands in its way:
/// the same payment is then accepted.
#[tokio::test]
async fn a_payment_the_store_does_not_count_is_held_until_its_next_presentation_takes_it() {
    for road in ROADS {
        let (scene, tx, rival) = ahead_of(road).await;
        let told = scene.told(&format!("{road:?}"), &tx).await;
        let named = rival.as_ref().map_or(Value::Null, |rival| json!([rival]));
        // What the store holds the payment on, in the library's words.
        let on = match road {
            Road::TheTakeIsNotWritten => "no broadcaster has answered for it yet",
            Road::ANodesWordFirst | Road::ItsOwnProofDeferred => "a node holds it",
        };
        assert_eq!(held(&told, on), named, "{road:?}");
        // The tracker reads the words on record: a node's is `seen`.
        let word = if rival.is_some() { "seen" } else { "built" };
        assert_eq!(told.tx["word"], word, "{road:?}");
        assert_eq!(told.row.as_ref().unwrap().2, word, "{road:?}");

        held(&scene.told(&format!("{road:?}, again"), &tx).await, on);
        cleared(&scene, road, rival.as_deref()).await;
        let told = scene.told(&format!("{road:?}, cleared"), &tx).await;
        if road != Road::ANodesWordFirst {
            accepted(&told);
            continue;
        }
        // The rival stands with no proof now: of two payments that spend one
        // coin, the one a node was heard to have first is counted, and this one
        // is held, naming it, until that one ends or its own proof is checked.
        assert_eq!(held(&told, BESIDE), named, "{road:?}");
        let (at, txid) = (OWN_HEIGHT, scene.paid.txid.as_str());
        scene.headers(&[(at, txid)]).await;
        let proven = scene.paid.carried_proven(at);
        let what = format!("{road:?}, its own proof");
        accepted(&scene.told(&what, &proven).await);
    }
}

/// The controls: a node takes the payment; and another transaction's checked
/// proof stands against it, which is `failed`, naming that transaction, with
/// nothing written.
#[tokio::test]
async fn a_plain_take_is_accepted_and_a_payment_beaten_by_a_proof_is_refused() {
    let scene = Scene::new().await;
    let tx = scene.paid.tx.clone();
    accepted(&scene.told("a plain take", &tx).await);

    let scene = Scene::new().await;
    let rival = scene.beside_a_rival().await;
    let tx = scene.paid.tx.clone();
    let told = scene.told("beaten by a proof", &tx).await;
    assert_eq!((told.status, &told.body["code"]), (400, &json!(5)));
    let sent = &told.body["sendWithResults"][0]["status"];
    assert_eq!(sent, "failed", "{told:?}");
    let named = &told.body["reviewActionResults"][0]["competingTxs"];
    assert_eq!(named, &json!([rival]));
    assert_eq!((told.balance, &told.row), (0, &None));
}
