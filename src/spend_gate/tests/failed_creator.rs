//! A coin whose creator the store reads `failed` (#746): what the wallet
//! library answers for it by itself on each road, and what it writes.

use super::must_spend::{all_of, world, World};
use super::{
    create_action, create_action_from, in_other_basket, named_input, opts, pay, served_gate_error,
    set_status, CreateActionArgs, WriteOne,
};
use bsv_sdk::wallet::{CreateActionOptions, CreateActionResult, SendWithResultStatus};
use bsv_sdk::{Txid, WalletRefusalClass};

pub(super) type Answer = bsv_sdk::Result<CreateActionResult>;

/// The library alone, handed an offer and the coins to be spent. The gate is
/// not asked.
pub(super) async fn library(
    world: &World,
    args: CreateActionArgs,
    offer: &[i64],
    must: &[i64],
) -> Answer {
    let made = world
        .wallet
        .create_action_offering(args, Some("gate.local"), offer, must);
    made.await
}

/// Run one statement on the store by hand.
pub(super) async fn by_hand(world: &World, sql: &'static str, id: i64) {
    let write = sqlx::query(sql).bind(id);
    write.write_on(world.wallet.storage()).await.unwrap();
}

/// The coin's `spendable` flag.
pub(super) async fn flag(world: &World, id: i64, up: bool) {
    let sql = if up {
        "UPDATE outputs SET spendable = 1 WHERE output_id = ?"
    } else {
        "UPDATE outputs SET spendable = 0 WHERE output_id = ?"
    };
    by_hand(world, sql, id).await;
}

/// How the coin is kept.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kept {
    /// A caller's own output, in a named basket.
    Basket,
    /// A caller's own output, in the default basket.
    Default,
    /// Change of this wallet.
    Change,
}

/// The named coin kept as `kept`, its flag `up`, its creator `failed` and,
/// but for `proven`, with no proof on record.
async fn failed(kept: Kept, up: bool, proven: bool) -> World {
    let world = world().await;
    let (txid, id) = world.named.clone();
    let storage = world.wallet.storage();
    if kept == Kept::Basket {
        in_other_basket(storage, &txid, world.basket).await;
    }
    if kept != Kept::Change {
        let sql = "UPDATE outputs SET change = 0, provided_by = 'you' WHERE output_id = ?";
        by_hand(&world, sql, id).await;
    }
    if !proven {
        let sql = "UPDATE transactions SET proven_tx_id = NULL WHERE transaction_id = \
                   (SELECT transaction_id FROM outputs WHERE output_id = ?)";
        by_hand(&world, sql, id).await;
        let sql = "DELETE FROM proven_txs WHERE txid = \
                   (SELECT txid FROM outputs WHERE output_id = ?)";
        by_hand(&world, sql, id).await;
    }
    set_status(storage, &txid, "failed").await;
    flag(&world, id, up).await;
    world
}

/// The refusal's two fields: a [`bsv_sdk::Error::WalletRefusal`] has no other.
pub(super) fn refusal(answer: Answer) -> (WalletRefusalClass, String) {
    match answer {
        Err(bsv_sdk::Error::WalletRefusal { class, message }) => (class, message),
        other => panic!("not a refusal of words alone: {other:?}"),
    }
}

/// The library's words for a coin of a failed creator named in `inputs`.
fn failed_ancestor(txid: &str) -> String {
    format!(
        "Failed ancestor: {txid} is failed in this wallet; nothing built on it is assembled or \
         broadcast"
    )
}

/// The library's words for change named in `inputs`, whatever its creator.
pub(super) const UNMANAGED: &str =
    "Validation error: The inputs[0] parameter must be an unmanaged input. \
                         Change outputs are managed by your wallet.";

/// Why the library will not spend the coin when it is named to be spent.
fn must_spend_why(kept: Kept, up: bool) -> &'static str {
    match (kept, up) {
        (Kept::Basket | Kept::Default, _) => "not wallet-managed change",
        (Kept::Change, true) => "not spendable: its transaction is failed",
        (Kept::Change, false) => "spent or reserved",
    }
}

/// THE OPENING RUN, the coin named in `inputs`, named to be spent, and alone
/// in the offer: refused, nothing written and nothing posted.
#[tokio::test]
async fn the_library_refuses_a_coin_of_a_failed_creator() {
    for proven in [true, false] {
        for up in [true, false] {
            for kept in [Kept::Basket, Kept::Default, Kept::Change] {
                let world = failed(kept, up, proven).await;
                let (txid, id) = world.named.clone();
                let before = all_of(&world).await;
                let case = format!("{kept:?}, spendable {}, proven {proven}", u8::from(up));

                let mut args = pay(1_000);
                args.inputs = Some(vec![named_input(&txid)]);
                let answer = library(&world, args, &[world.other], &[]).await;
                println!("inputs, {case}: {answer:?}");
                let said = match kept {
                    Kept::Change => (WalletRefusalClass::InvalidParameter, UNMANAGED.to_string()),
                    _ => (WalletRefusalClass::InvalidOperation, failed_ancestor(&txid)),
                };
                assert_eq!(refusal(answer), said, "inputs, {case}");
                assert_eq!(all_of(&world).await, before, "inputs, {case}");

                let answer = library(&world, pay(1_000), &[id, world.other], &[id]).await;
                println!("mustSpend, {case}: {answer:?}");
                let (class, message) = refusal(answer);
                assert_eq!(class, WalletRefusalClass::InvalidParameter);
                let why = must_spend_why(kept, up);
                let said = format!("Validation error: mustSpend[0]: output {txid}.0 is {why}");
                assert_eq!(message, said, "{case}");
                assert_eq!(all_of(&world).await, before, "mustSpend, {case}");

                let answer = library(&world, pay(1_000), &[id], &[]).await;
                println!("plain pick, {case}: {answer:?}");
                let (class, message) = refusal(answer);
                assert_eq!(class, WalletRefusalClass::InsufficientFunds);
                assert!(message.ends_with("have 0"), "{case}: {message}");
                assert_eq!(all_of(&world).await, before, "plain pick, {case}");
            }
        }
    }
}

/// A payment prepared with `noSend` over the change of a payment that was
/// posted and then failed; the coin's flag `up`.
async fn prepared_on_a_failed(up: bool) -> (World, Txid) {
    let world = world().await;
    let id = world.named.1;
    let mut args = pay(1_000);
    args.options.as_mut().unwrap().accept_delayed_broadcast = Some(false);
    let parent = library(&world, args, &[id], &[id]).await.unwrap();
    let parent = parent.txid.unwrap().to_string();
    let coin: i64 = sqlx::query_scalar(
        "SELECT output_id FROM outputs WHERE txid = ? AND change = 1 ORDER BY satoshis DESC",
    )
    .bind(&parent)
    .fetch_one(world.wallet.storage().pool())
    .await
    .unwrap();
    let mut args = pay(500);
    args.options.as_mut().unwrap().no_send = Some(true);
    let made = library(&world, args, &[coin], &[coin]).await.unwrap();
    set_status(world.wallet.storage(), &parent, "failed").await;
    let sql = "UPDATE proven_tx_reqs SET status = 'invalid' WHERE txid = \
               (SELECT txid FROM outputs WHERE output_id = ?)";
    by_hand(&world, sql, coin).await;
    flag(&world, coin, up).await;
    (world, made.txid.unwrap())
}

/// The call that sends `txid`, beside a new action or alone.
pub(super) fn send_of(txid: Txid, beside: bool, delayed: bool) -> CreateActionArgs {
    let mut args = pay(1_000);
    if !beside {
        args.outputs = None;
    }
    args.options = Some(CreateActionOptions {
        send_with: Some(vec![txid]),
        accept_delayed_broadcast: Some(delayed),
        ..Default::default()
    });
    args
}

/// THE OPENING RUN, a `sendWith` that names a payment built on a failed one.
/// Posted at once, this door's default, the library refuses it and writes
/// nothing. Posted later (`acceptDelayedBroadcast: true`) it reads no ancestor:
/// the payment is queued as `sending`, and a new action beside it is signed. So
/// this road keeps the gate's own hold until the library refuses here too.
#[tokio::test]
async fn the_library_queues_a_send_with_over_a_failed_creator() {
    for up in [true, false] {
        for beside in [false, true] {
            let case = format!("sendWith, spendable {}, beside {beside}", u8::from(up));
            let (world, txid) = prepared_on_a_failed(up).await;
            let before = all_of(&world).await;
            let answer = library(&world, send_of(txid, beside, false), &[world.other], &[]).await;
            println!("{case}, at once: {answer:?}");
            let (class, message) = refusal(answer);
            assert_eq!(class, WalletRefusalClass::InvalidOperation);
            assert!(message.starts_with("Failed ancestor: "), "{message}");
            assert_eq!(all_of(&world).await, before, "{case}");

            let answer = library(&world, send_of(txid, beside, true), &[world.other], &[]).await;
            println!("{case}, later: {answer:?}");
            let made = answer.expect("queued");
            assert_eq!(made.tx.is_some(), beside, "{case}: a new action's bytes");
            let sent = made.send_with_results.unwrap();
            let sent = sent.iter().find(|sent| sent.txid == txid).unwrap();
            assert_eq!(sent.status, SendWithResultStatus::Sending, "{case}");
            assert_ne!(all_of(&world).await, before, "{case}: written");
        }
    }
}

/// THE DOOR'S ANSWER for a coin of a failed creator named in `inputs` and by
/// `--from`: the library's, but for a received payment with no proof when the
/// call gives no word. There the hold of a received coin is read first. Nothing
/// is written.
#[tokio::test]
async fn the_door_answers_for_a_coin_of_a_failed_creator() {
    for (made, proven, word) in [
        (true, true, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (false, false, false),
    ] {
        for (kept, up) in [Kept::Basket, Kept::Default, Kept::Change]
            .into_iter()
            .flat_map(|kept| [(kept, true), (kept, false)])
        {
            let world = failed(kept, up, proven).await;
            let (txid, id) = world.named.clone();
            if made {
                let sql = "UPDATE transactions SET is_outgoing = 1 WHERE transaction_id = \
                           (SELECT transaction_id FROM outputs WHERE output_id = ?)";
                by_hand(&world, sql, id).await;
            }
            let before = all_of(&world).await;
            let gate = opts(1, true).with_allow_received(word);
            let mut args = pay(1_000);
            args.inputs = Some(vec![named_input(&txid)]);
            let inputs = create_action(&world.wallet, args, "gate.local", &gate).await;
            let from = [(txid.clone(), 0)];
            let from =
                create_action_from(&world.wallet, pay(1_000), "gate.local", &gate, &from).await;
            assert_eq!(all_of(&world).await, before, "{kept:?}: nothing written");

            let by_inputs = match kept {
                Kept::Change => (400, "VALIDATION_ERROR", UNMANAGED.to_string()),
                _ => (409, "CONFLICT", failed_ancestor(&txid)),
            };
            let by_from = (
                400,
                "VALIDATION_ERROR",
                must_spend_why(kept, up).to_string(),
            );
            let received = "received, no proof; offered under allowPending: received";
            for (answer, librarys) in [(inputs, by_inputs), (from, by_from)] {
                let (status, code, said) = if made || proven || word {
                    librarys
                } else {
                    (403, "INPUT_NOT_OFFERED", received.to_string())
                };
                let (served, body) = served_gate_error(answer.unwrap_err()).await;
                let case = format!("{kept:?}, made {made}, proven {proven}, word {word}: {body}");
                assert_eq!((served, &body["code"]), (status, &code.into()), "{case}");
                let message = body["message"].as_str().unwrap();
                assert!(message.ends_with(&said), "{case}");
            }
        }
    }
}

/// THE DOOR'S ANSWER for a `sendWith` over a failed creator: the gate's own
/// hold, posted at once or later, alone or beside a new action. Nothing is
/// written.
#[tokio::test]
async fn the_door_holds_a_send_with_over_a_failed_creator() {
    for (beside, delayed) in [(false, false), (false, true), (true, false), (true, true)] {
        let (world, txid) = prepared_on_a_failed(true).await;
        let before = all_of(&world).await;
        let args = send_of(txid, beside, delayed);
        let answer = create_action(&world.wallet, args, "gate.local", &opts(1, true)).await;
        let (served, body) = served_gate_error(answer.unwrap_err()).await;
        assert_eq!((served, &body["code"]), (403, &"INPUT_NOT_OFFERED".into()));
        let reason = &body["held"][0]["reason"];
        assert_eq!(reason, "its transaction is failed: never offered");
        assert_eq!(all_of(&world).await, before, "nothing written");
    }
}
