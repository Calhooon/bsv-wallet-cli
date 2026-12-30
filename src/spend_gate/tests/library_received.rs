//! THE OPENING RUN of the received arm's removal (#746): what the wallet
//! library answers for a received coin not yet proven, handed exactly what
//! this wallet's door hands it, with the gate not consulted. Real SQLite and
//! the toolbox's mock services; nothing reaches the network.

use bsv_sdk::primitives::PrivateKey;
use bsv_sdk::wallet::{
    BasketInsertion, CreateActionInput, CreateActionOptions, CreateActionResult,
    InternalizeActionArgs, SendWithResultStatus,
};
use bsv_sdk::WalletRefusalClass;
use bsv_wallet_toolbox::services::mock::{
    success_post_beef_result, MockResponse, MockWalletServices,
};
use bsv_wallet_toolbox::services::TakenBy;
use bsv_wallet_toolbox::storage::ReceivedWord;
use bsv_wallet_toolbox::{StorageSqlx, Wallet, WriteOne};

use super::received_rule::{paid_to_us, pay_signed, received_payment, spender_of, TIP};
use super::{
    action_rule_labels, create_action_from, header_with_hash, node_holds, take_at, AllowPending,
    CreateActionArgs, GateError, FROM_A_NODES_WORD,
};
use crate::receive_door::{take_in, TakenIn};
use crate::test_support::posts::Said;
use crate::test_support::TestChainTracker;
use crate::tracker_host::{read_creators, TickOptions};

pub(super) type Mocked = Wallet<StorageSqlx, MockWalletServices>;

/// The strongest word a received payment has when it comes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Heard {
    /// No broadcaster took it: the tracker reads its creator `built`.
    Nobody,
    /// A broadcaster has its bytes: `announced`.
    Broadcaster,
    /// A node holds it: `seen`.
    Node,
}

/// A wallet that took in one payment of 9,000 through its own receive door,
/// the broadcaster's answer being `heard`; the payment's txid. Its creator
/// reads the word `heard` names.
pub(super) async fn received(heard: Heard) -> (Mocked, String) {
    taken_in(heard, paid_to_us).await
}

/// The same payment taken in as `args` asks for it.
async fn taken_in(
    heard: Heard,
    args: fn(Vec<u8>, String) -> InternalizeActionArgs,
) -> (Mocked, String) {
    let root = PrivateKey::random();
    let (storage, _, _) =
        crate::test_support::coins::storage_for(&root.public_key().to_hex()).await;
    storage
        .set_chain_tracker(std::sync::Arc::new(TestChainTracker::always_valid(TIP)))
        .await;
    let (beef, txid, sender) = received_payment(&root, 0xe0, 9_000);
    let mut answer = success_post_beef_result("arc", &[&txid]);
    match heard {
        Heard::Nobody => {
            answer = crate::test_support::posts::result("arc", &txid, Said::Faulted);
        }
        Heard::Broadcaster => answer.txid_results[0].taken_by = TakenBy::Broadcaster,
        Heard::Node => {}
    }
    let services = MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(vec![answer]))
        .build();
    services.set_tip_header(header_with_hash(TIP, &"0e".repeat(32), 0));
    let wallet = Wallet::new(Some(root), storage, services).await.unwrap();
    let args = args(beef, sender);
    let taken = take_in(&wallet, wallet.storage(), args, "gate.local").await;
    assert_eq!(
        matches!(taken.unwrap(), TakenIn::Accepted),
        heard == Heard::Node
    );
    let word = match heard {
        Heard::Nobody => "built",
        Heard::Broadcaster => "announced",
        Heard::Node => "seen",
    };
    assert_eq!(creator_word(&wallet, &txid).await, word);
    (wallet, txid)
}

/// The tracker's word of `txid`, as the gate reads it.
async fn creator_word(wallet: &Mocked, txid: &str) -> &'static str {
    let creators = [(txid.to_string(), None)];
    let tick = TickOptions::default();
    let read = read_creators(wallet.storage(), wallet.services(), &tick, &creators).await;
    read.unwrap()[txid].word
}

/// What the library is handed for a payment of 1,000 under `word`.
fn handed(word: &AllowPending) -> CreateActionArgs {
    let mut args = pay_signed(1_000, None);
    action_rule_labels(&mut args, word);
    args
}

/// The library asked to spend the coin `txid`.0 by name as `--from` asks it:
/// offered and listed to be spent.
async fn listed(
    wallet: &Mocked,
    txid: &str,
    word: &AllowPending,
) -> bsv_sdk::Result<CreateActionResult> {
    let id: i64 = sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ? AND vout = 0")
        .bind(txid)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap();
    wallet
        .create_action_offering(handed(word), Some("gate.local"), &[id], &[id])
        .await
}

/// The coin `txid`.0 as `createAction`'s `inputs` name it.
pub(super) fn input(txid: &str) -> CreateActionInput {
    CreateActionInput {
        outpoint: bsv_sdk::wallet::Outpoint::new(txid.parse().unwrap(), 0),
        input_description: "a received coin".to_string(),
        unlocking_script: None,
        unlocking_script_length: Some(107),
        sequence_number: None,
    }
}

/// The library asked for the same coin as `createAction`'s `inputs` name it.
async fn as_input(
    wallet: &Mocked,
    txid: &str,
    word: &AllowPending,
) -> bsv_sdk::Result<CreateActionResult> {
    let mut args = handed(word);
    args.inputs = Some(vec![input(txid)]);
    wallet
        .create_action_offering(args, Some("gate.local"), &[], &[])
        .await
}

/// The library's `PaymentHeld` of `txid` at `word`, as its boundary gives it.
pub(super) fn assert_payment_held(err: &bsv_sdk::Error, txid: &str, word: ReceivedWord) {
    let bsv_sdk::Error::WalletRefusal { class, message } = err else {
        panic!("not a typed refusal: {err:?}");
    };
    let held = bsv_wallet_toolbox::Error::PaymentHeld {
        txid: txid.to_string(),
        word,
    };
    assert_eq!(*class, WalletRefusalClass::InvalidOperation);
    assert_eq!(*message, held.to_string());
}

/// Named under the received word and without it, by `--from` and as an input.
async fn the_library_refuses(heard: Heard, stands_on: ReceivedWord) {
    let (wallet, txid) = received(heard).await;
    for word in [AllowPending::Received, AllowPending::Off] {
        let err = listed(&wallet, &txid, &word).await.unwrap_err();
        assert_payment_held(&err, &txid, stands_on);
        let err = as_input(&wallet, &txid, &word).await.unwrap_err();
        assert_payment_held(&err, &txid, stands_on);
    }
    assert_eq!(spender_of(&wallet, &txid).await, None, "nothing written");
}

#[tokio::test]
async fn the_library_refuses_a_named_received_coin_whose_creator_reads_built() {
    the_library_refuses(Heard::Nobody, ReceivedWord::NoBroadcaster).await;
}

#[tokio::test]
async fn the_library_refuses_a_named_received_coin_whose_creator_reads_announced() {
    the_library_refuses(Heard::Broadcaster, ReceivedWord::Broadcaster).await;
}

/// From a node's word on, a coin named by `--from` is spent as the table of
/// the setting says, and refused by name, nothing written, where it does not.
#[tokio::test]
async fn a_named_received_coin_is_spent_from_a_nodes_word_as_the_setting_says() {
    for (take, plain) in FROM_A_NODES_WORD {
        for (word, spends) in [(AllowPending::Off, plain), (AllowPending::Received, true)] {
            let (wallet, txid) = received(Heard::Broadcaster).await;
            take_at(wallet.storage(), take).await;
            listed(&wallet, &txid, &word).await.unwrap_err();
            node_holds(wallet.storage(), &txid).await;
            let made = listed(&wallet, &txid, &word).await;
            assert_eq!(made.is_ok(), spends, "{take:?} {word:?}: {made:?}");
            assert_eq!(spender_of(&wallet, &txid).await.is_some(), spends);
        }
    }
}

/// The coin in the offer and not named: the library picks it by the same
/// table from a node's word on, and passes it over below one at every value.
#[tokio::test]
async fn an_offered_received_coin_is_picked_as_the_setting_says() {
    for (take, plain) in FROM_A_NODES_WORD {
        for heard in [Heard::Nobody, Heard::Broadcaster, Heard::Node] {
            for (word, may) in [(AllowPending::Off, plain), (AllowPending::Received, true)] {
                let (wallet, txid) = received(heard).await;
                take_at(wallet.storage(), take).await;
                let offer: Vec<i64> =
                    sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ?")
                        .bind(&txid)
                        .fetch_all(wallet.storage().pool())
                        .await
                        .unwrap();
                let made = wallet
                    .create_action_offering(handed(&word), Some("gate.local"), &offer, &[])
                    .await;
                let spends = heard == Heard::Node && may;
                assert_eq!(made.is_ok(), spends, "{take:?} {heard:?} {word:?}");
                assert_eq!(spender_of(&wallet, &txid).await.is_some(), spends);
            }
        }
    }
}

/// The payment kept in a basket of the caller's (a basket insertion): a
/// received coin that is no change of the wallet's.
fn into_a_basket(beef: Vec<u8>, sender: String) -> InternalizeActionArgs {
    let mut args = paid_to_us(beef, sender);
    let output = &mut args.outputs[0];
    output.protocol = "basket insertion".to_string();
    output.payment_remittance = None;
    output.insertion_remittance = Some(BasketInsertion {
        basket: "tokens".to_string(),
        custom_instructions: None,
        tags: None,
    });
    args
}

/// The coin `txid`.0 named in `inputs` at the door, under `word`.
async fn at_the_door(
    wallet: &Mocked,
    txid: &str,
    word: &AllowPending,
) -> Result<CreateActionResult, GateError> {
    let gate = super::opts(1, true).with_allow_pending(word.clone());
    let mut args = super::pay(1_000);
    args.inputs = Some(vec![input(txid)]);
    super::create_action(wallet, args, "gate.local", &gate).await
}

/// AT THE DOOR: a received coin in a named basket whose creator reads `word`,
/// named in `inputs`. Without the caller's word it is 403 with `reason` and
/// nothing is written; with the word the library's answer is carried, and the
/// coin is spent.
async fn the_door_holds_an_insertion_without_the_callers_word(word: &str, reason: &str) {
    let (wallet, txid) = taken_in(Heard::Node, into_a_basket).await;
    if word == "stale" {
        sqlx::query("DELETE FROM tracker_states WHERE txid = ?")
            .bind(&txid)
            .write_on(wallet.storage())
            .await
            .unwrap();
        crate::tracker_host::tests::stale_state(wallet.storage(), &txid, 900).await;
        let other = super::header(900, &"0c".repeat(32), 0);
        wallet.services().set_header_for_height(other);
    }
    assert_eq!(creator_word(&wallet, &txid).await, word);
    let kept: (i64, String, String) = sqlx::query_as(
        "SELECT o.change, o.purpose, b.name FROM outputs o \
         JOIN output_baskets b ON b.basket_id = o.basket_id WHERE o.txid = ?",
    )
    .bind(&txid)
    .fetch_one(wallet.storage().pool())
    .await
    .unwrap();
    assert_eq!(kept, (0, "receive".to_string(), "tokens".to_string()));

    let refused = at_the_door(&wallet, &txid, &AllowPending::Off).await;
    assert_eq!(spender_of(&wallet, &txid).await, None, "{word}: spent");
    let (status, body) = super::served_gate_error(refused.unwrap_err()).await;
    assert_eq!((status, &body["code"]), (403, &"INPUT_NOT_OFFERED".into()));
    assert_eq!(body["held"].as_array().map(Vec::len), Some(1), "{body}");
    let held = &body["held"][0];
    assert_eq!(held["outpoint"], format!("{txid}.0"));
    assert_eq!(
        (&held["word"], &held["reason"]),
        (&word.into(), &reason.into())
    );

    let made = at_the_door(&wallet, &txid, &AllowPending::Received).await;
    assert!(made
        .expect("the library's answer")
        .signable_transaction
        .is_some());
    assert!(spender_of(&wallet, &txid).await.is_some());
}

/// A node holds the payment.
#[tokio::test]
async fn the_door_holds_a_named_seen_basket_insertion_without_the_callers_word() {
    the_door_holds_an_insertion_without_the_callers_word(
        "seen",
        "depth 1: 0 blocks; received, no proof; offered under allowPending: received",
    )
    .await;
}

/// The payment's block left the chain.
#[tokio::test]
async fn the_door_holds_a_named_stale_basket_insertion_without_the_callers_word() {
    the_door_holds_an_insertion_without_the_callers_word(
        "stale",
        "stale: its block left the chain; received, confirming again; \
         offered under allowPending: received",
    )
    .await;
}

/// WHERE THE LIBRARY DOES NOT REFUSE: that coin named in `inputs` with no
/// word of the caller. Below a node's word the library refuses it whatever
/// the caller said; from that word on it spends it, the word not asked for,
/// so the gate still holds it.
#[tokio::test]
async fn the_library_spends_a_named_basket_insertion_without_the_callers_word() {
    for word in [AllowPending::Off, AllowPending::Received] {
        let (wallet, txid) = taken_in(Heard::Broadcaster, into_a_basket).await;
        let err = as_input(&wallet, &txid, &word).await.unwrap_err();
        assert_payment_held(&err, &txid, ReceivedWord::Broadcaster);
        node_holds(wallet.storage(), &txid).await;
        if !word.is_on() {
            let refused = at_the_door(&wallet, &txid, &word).await;
            assert!(matches!(refused, Err(GateError::Refused(_))), "{refused:?}");
            assert_eq!(spender_of(&wallet, &txid).await, None);
        }
        let made = as_input(&wallet, &txid, &word).await.expect("a template");
        assert!(made.signable_transaction.is_some());
        assert!(spender_of(&wallet, &txid).await.is_some());
    }
}

/// WHERE THE LIBRARY DOES NOT REFUSE: a `sendWith` of a prepared payment over
/// a received coin whose payment is held again. The library judges no coin
/// there and sends it; the gate holds such a coin only where the payment's own
/// word and the send's do not both reach it, so under both nothing holds it.
#[tokio::test]
async fn the_library_sends_a_prepared_payment_over_a_held_receipt() {
    let (wallet, txid) = received(Heard::Node).await;
    let made = listed(&wallet, &txid, &AllowPending::Received).await;
    let payment = made.unwrap().txid.unwrap();
    for sql in [
        "DELETE FROM broadcast_seen WHERE txid = ?",
        "UPDATE transactions SET status = 'sending' WHERE txid = ?",
    ] {
        let written = sqlx::query(sql).bind(&txid).write_on(wallet.storage());
        written.await.unwrap();
    }
    let mut args = pay_signed(0, None);
    args.outputs = None;
    args.options = Some(CreateActionOptions {
        send_with: Some(vec![payment]),
        ..Default::default()
    });
    let sent = wallet
        .create_action_offering(args, Some("gate.local"), &[], &[])
        .await
        .expect("the library refuses nothing");
    let results = sent.send_with_results.expect("results");
    assert_eq!(results[0].status, SendWithResultStatus::Sending);
}

/// WHERE THE LIBRARY DOES NOT REFUSE: a receipt its own record holds as
/// proven while our headers no longer carry its block (`serve`, where no
/// monitor takes the proof back). It spends the coin with no word, so the
/// gate still holds it.
#[tokio::test]
async fn the_library_spends_a_completed_receipt_whose_block_left_the_chain() {
    let root = PrivateKey::random();
    let owner = crate::test_support::coins::storage_for(&root.public_key().to_hex()).await;
    let (storage, user, basket) = owner;
    let (txid, id) =
        crate::test_support::coins::mined_coin(&storage, (user, basket), 0xf5, 50_000, 900).await;
    sqlx::query("UPDATE outputs SET purpose = 'receive' WHERE output_id = ?")
        .bind(id)
        .write_on(&storage)
        .await
        .unwrap();
    crate::tracker_host::tests::stale_row(&storage, &txid, 900).await;
    let services = super::headers_with(&"0c".repeat(32), 900, 905);
    let wallet = Wallet::new(Some(root), storage, services).await.unwrap();
    assert_eq!(creator_word(&wallet, &txid).await, "stale");

    let gate = super::opts(1, true);
    let refused = super::create_action(&wallet, super::delayed(), "gate.local", &gate).await;
    let Err(GateError::Refused(refusal)) = refused else {
        panic!("the gate handed it over: {refused:?}");
    };
    assert_eq!(refusal.held.len(), 1);
    assert!(refusal.held[0].reason.starts_with("stale: "));
    assert_eq!(super::spent_by(wallet.storage(), id).await, None);

    let made = wallet
        .create_action_offering(super::delayed(), Some("gate.local"), &[id], &[])
        .await;
    assert!(made
        .expect("the library refuses nothing")
        .signable_transaction
        .is_some());
}

/// AT THE DOOR ITSELF, the arm gone: a coin named by `--from` or in `inputs`
/// whose payment no node holds is refused in the library's words, whatever
/// the caller's word, and nothing is written.
#[tokio::test]
async fn the_door_carries_the_librarys_answer_for_a_named_held_payment() {
    for (heard, stands_on) in [
        (Heard::Nobody, ReceivedWord::NoBroadcaster),
        (Heard::Broadcaster, ReceivedWord::Broadcaster),
    ] {
        let (wallet, txid) = received(heard).await;
        for word in [AllowPending::Off, AllowPending::Received] {
            let gate = super::opts(1, true).with_allow_pending(word);
            let from = [(txid.clone(), 0)];
            let args = pay_signed(1_000, None);
            let named = create_action_from(&wallet, args, "gate.local", &gate, &from).await;
            let mut args = pay_signed(1_000, None);
            args.inputs = Some(vec![input(&txid)]);
            let input = super::create_action(&wallet, args, "gate.local", &gate).await;
            for answer in [named, input] {
                let Err(GateError::Wallet(err)) = answer else {
                    panic!("not the library's answer: {answer:?}");
                };
                assert_payment_held(&err, &txid, stands_on);
            }
        }
        assert_eq!(spender_of(&wallet, &txid).await, None);
    }
}

/// What every reader of a request's history in this wallet says of `txid`.
async fn read_of_the_history(wallet: &Mocked, txid: &str) -> Vec<String> {
    use crate::server::post_word::{self, answers};
    use crate::store::{competitors, refusal_hold::beaten, request_history};
    let storage = wallet.storage();
    let pool = storage.pool();
    let (history, _) = request_history(pool, txid).await.unwrap().unwrap();
    let identity = wallet.identity_key();
    vec![
        format!("{:?}", post_word::last_note(&history, "doorPost")),
        format!(
            "{:?}",
            post_word::last_note(&history, post_word::IMMEDIATE_HINT)
        ),
        format!("{:?}", post_word::post_word(storage, identity, txid).await),
        format!("{:?}", answers::posts(&history, txid)),
        format!("{:?}", answers::unanswered(&history, txid)),
        format!("{:?}", answers::unanswered_since_held(&history, txid, 1)),
        format!("{:?}", answers::every_broadcaster_refused(&history, txid)),
        format!("{:?}", competitors::queued(&history)),
        format!("{:?}", beaten::subject(pool, txid).await.unwrap()),
        format!(
            "{:?}",
            crate::retire_guard::broadcaster_took(pool, txid).await
        ),
    ]
}

/// The library keeps what each service said of a posted payment under `heard`
/// in its request's history. No reader of a history in this wallet answers by
/// it: each says the same with the key and without it, of a payment held, of
/// one a node holds and of one of ours nobody took.
#[tokio::test]
async fn no_reader_of_a_history_answers_by_what_the_library_keeps_under_heard() {
    let (held, held_txid) = received(Heard::Nobody).await;
    let (taken, taken_txid) = received(Heard::Node).await;
    let mut ours = handed(&AllowPending::Received);
    ours.options.get_or_insert_default().no_send = None;
    let sent =
        bsv_sdk::wallet::WalletInterface::create_action(&taken, ours, Some("gate.local")).await;
    let ours = sent.unwrap().txid.unwrap().to_string();
    for (wallet, txid) in [(&held, &held_txid), (&taken, &taken_txid), (&taken, &ours)] {
        let storage = wallet.storage();
        let key = "SELECT json_type(history, '$.heard') FROM proven_tx_reqs WHERE txid = ?";
        let kept = || sqlx::query_scalar::<_, Option<String>>(key).bind(txid);
        let kept_now = kept().fetch_one(storage.pool()).await.unwrap();
        assert_eq!(kept_now.as_deref(), Some("object"), "{txid}");
        let with = read_of_the_history(wallet, txid).await;
        sqlx::query(
            "UPDATE proven_tx_reqs SET history = json_remove(history, '$.heard') WHERE txid = ?",
        )
        .bind(txid)
        .write_on(storage)
        .await
        .unwrap();
        assert_eq!(kept().fetch_one(storage.pool()).await.unwrap(), None);
        assert_eq!(read_of_the_history(wallet, txid).await, with, "{txid}");
        println!("{with:#?}");
    }
}
