//! A coin the store marks not spendable (`spendable = 0`) with no spender
//! (#746): what the wallet library answers for it by itself on each road, and
//! what it writes.

use super::failed_creator::{by_hand, flag, library, refusal, send_of, UNMANAGED};
use super::must_spend::{all_of, world, World};
use super::{
    create_action, create_action_from, in_other_basket, named_input, opts, pay, served_gate_error,
    CreateActionArgs, WalletInterface, WriteOne,
};
use bsv_sdk::wallet::{Outpoint, RelinquishOutputArgs, SendWithResultStatus};
use bsv_sdk::WalletRefusalClass::{InsufficientFunds, InvalidParameter};

/// Who marked the coin.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Way {
    /// `spend_guard::run`, itself: the coin's transaction `unproven`, its post
    /// taken by no broadcaster.
    Guard,
    /// `reconcile-outputs`' statement, a spender this wallet does not know.
    Reconcile,
    /// `cleanup-abandoned`'s two statements: an input of an abandoned payment
    /// let go of, and an output of a transaction no chain holds.
    CleanupInput,
    CleanupOutput,
}

const WAYS: [Way; 4] = [
    Way::Guard,
    Way::Reconcile,
    Way::CleanupInput,
    Way::CleanupOutput,
];

/// The named coin as `way` leaves it, change of this wallet or a basket coin.
async fn lost(way: Way, basket_coin: bool) -> World {
    let world = world().await;
    let (txid, id) = world.named.clone();
    let storage = world.wallet.storage();
    if basket_coin {
        in_other_basket(storage, &txid, world.basket).await;
        let sql = "UPDATE outputs SET change = 0, provided_by = 'you' WHERE output_id = ?";
        by_hand(&world, sql, id).await;
    }
    match way {
        Way::Guard => {
            sqlx::query(
                "INSERT INTO proven_tx_reqs (txid, status, attempts, history, notified, notify, \
                 raw_tx, created_at, updated_at) SELECT txid, 'unmined', 1, '{}', 0, '{}', \
                 raw_tx, created_at, updated_at FROM transactions WHERE txid = ?",
            )
            .bind(&txid)
            .write_on(storage)
            .await
            .unwrap();
            for sql in [
                "UPDATE transactions SET status = 'unproven', is_outgoing = 1, proven_tx_id = NULL \
                 WHERE transaction_id = (SELECT transaction_id FROM outputs WHERE output_id = ?)",
                "DELETE FROM proven_txs WHERE txid = \
                 (SELECT txid FROM outputs WHERE output_id = ?)",
            ] {
                by_hand(&world, sql, id).await;
            }
            the_guard_marks(&world, &txid).await;
        }
        Way::Reconcile => {
            let sql = "UPDATE outputs SET spendable = 0, spent_by = NULL, \
                       updated_at = CURRENT_TIMESTAMP \
                       WHERE output_id = ? AND spendable = 1 AND spent_by IS NULL";
            by_hand(&world, sql, id).await;
        }
        Way::CleanupInput => {
            let sql = "UPDATE outputs SET spendable = 0, spent_by = transaction_id \
                       WHERE output_id = ?";
            by_hand(&world, sql, id).await;
            let sql = "UPDATE outputs SET spendable = 0, spent_by = NULL, \
                       updated_at = CURRENT_TIMESTAMP \
                       WHERE output_id = ? AND spent_by = transaction_id";
            by_hand(&world, sql, id).await;
        }
        Way::CleanupOutput => {
            let sql = "UPDATE outputs SET spendable = 0, updated_at = CURRENT_TIMESTAMP \
                       WHERE transaction_id = \
                       (SELECT transaction_id FROM outputs WHERE output_id = ?)";
            by_hand(&world, sql, id).await;
        }
    }
    assert_eq!(row(&world, id).await, (0, None), "{way:?}");
    world
}

/// The spend guard's own mark on `txid`'s coins: its request noted as taken by
/// no broadcaster, then [`crate::spend_guard::run`].
async fn the_guard_marks(world: &World, txid: &str) {
    let note = serde_json::json!({"notes": [{
        "when": chrono::Utc::now().to_rfc3339(),
        "what": crate::server::post_word::IMMEDIATE_HINT,
        "outcome": "invalidTx", "attempts": 1,
        "words": ["ARC answered 465"], "nextReaskMinutes": 2
    }]});
    sqlx::query("UPDATE proven_tx_reqs SET status = 'unsent', history = ? WHERE txid = ?")
        .bind(note.to_string())
        .bind(txid)
        .write_on(world.wallet.storage())
        .await
        .unwrap();
    let report = crate::spend_guard::run(world.wallet.storage()).await;
    assert_eq!(report.unwrap().held, vec![txid.to_string()]);
}

/// The coin's `spendable` flag and its spender.
async fn row(world: &World, id: i64) -> (i64, Option<i64>) {
    sqlx::query_as("SELECT spendable, spent_by FROM outputs WHERE output_id = ?")
        .bind(id)
        .fetch_one(world.wallet.storage().pool())
        .await
        .unwrap()
}

/// `pay` in each form a caller asks: posted later, at once, not sent, not
/// signed.
fn forms() -> [(&'static str, CreateActionArgs); 4] {
    let form = |change: fn(&mut bsv_sdk::wallet::CreateActionOptions)| {
        let mut args = pay(1_000);
        change(args.options.as_mut().unwrap());
        args
    };
    [
        ("later", pay(1_000)),
        (
            "at once",
            form(|o| o.accept_delayed_broadcast = Some(false)),
        ),
        ("noSend", form(|o| o.no_send = Some(true))),
        ("unsigned", form(|o| o.sign_and_process = Some(false))),
    ]
}

/// THE OPENING RUN, the pick and a coin named to be spent: beside a good coin
/// the pick spends the good one alone; with no other it is refused for funds;
/// named, it is refused by name. A refusal carries its words alone and leaves
/// nothing written or posted. The same call with the flag up spends the coin:
/// the flag alone refused it.
#[tokio::test]
async fn the_library_passes_over_a_coin_marked_not_spendable() {
    for way in WAYS {
        for (form, args) in forms() {
            let case = format!("{way:?}, {form}");
            let world = lost(way, false).await;
            let (txid, id) = world.named.clone();
            let before = all_of(&world).await;

            let answer = library(&world, args.clone(), &[id], &[]).await;
            println!("(b) the only coin, {case}: {answer:?}");
            let (class, message) = refusal(answer);
            assert_eq!(class, InsufficientFunds, "{case}");
            assert!(message.ends_with("have 0"), "{case}: {message}");
            assert_eq!(all_of(&world).await, before, "{case}");

            let answer = library(&world, args.clone(), &[id, world.other], &[id]).await;
            println!("(c) mustSpend, {case}: {answer:?}");
            let said =
                format!("Validation error: mustSpend[0]: output {txid}.0 is spent or reserved");
            assert_eq!(refusal(answer), (InvalidParameter, said), "{case}");
            assert_eq!(all_of(&world).await, before, "{case}");

            let made = library(&world, args.clone(), &[id, world.other], &[])
                .await
                .unwrap();
            let rows = (row(&world, id).await, row(&world, world.other).await);
            println!(
                "(a) beside a good coin, {case}: txid {:?}, {rows:?}",
                made.txid
            );
            assert_eq!(rows.0, (0, None), "{case}: the marked coin is not taken");
            assert!(rows.1 .1.is_some(), "{case}: the good coin pays");

            if way != Way::Guard {
                flag(&world, id, true).await;
                library(&world, args, &[id], &[id]).await.unwrap();
                assert!(row(&world, id).await.1.is_some(), "{case}: the control");
            }
        }
    }
}

/// THE OPENING RUN, the coin named in `inputs`: refused in words alone,
/// nothing written or posted; with the flag up the basket coin is spent. The
/// guard's coin is an unproven payment's, played in the next run.
#[tokio::test]
async fn the_library_refuses_a_named_input_marked_not_spendable() {
    for way in &WAYS[1..] {
        for basket_coin in [true, false] {
            for (form, mut args) in forms() {
                let case = format!("{way:?}, basket coin {basket_coin}, {form}");
                let world = lost(*way, basket_coin).await;
                let (txid, id) = world.named.clone();
                let mut input = named_input(&txid);
                if form != "unsigned" {
                    input.unlocking_script = Some(vec![0x51]);
                    input.unlocking_script_length = None;
                }
                args.inputs = Some(vec![input]);
                let before = all_of(&world).await;
                let answer = library(&world, args.clone(), &[world.other], &[]).await;
                println!("(d) inputs, {case}: {answer:?}");
                let said = if basket_coin {
                    marked(&txid)
                } else {
                    UNMANAGED.to_string()
                };
                assert_eq!(refusal(answer), (InvalidParameter, said), "{case}");
                assert_eq!(all_of(&world).await, before, "{case}");

                if basket_coin && form == "unsigned" {
                    flag(&world, id, true).await;
                    let made = library(&world, args, &[world.other], &[]).await.unwrap();
                    assert!(made.signable_transaction.is_some(), "{case}: the control");
                    assert!(row(&world, id).await.1.is_some(), "{case}: the control");
                }
            }
        }
    }
}

/// The library's words for a basket coin marked not spendable, in `inputs`.
fn marked(txid: &str) -> String {
    format!(
        "Validation error: The inputs[0] parameter must be spendable output. output {txid}:0 \
         appears to have been spent (spendable=false)."
    )
}

/// THE OPENING RUN, an output of this wallet's own payment that is no change
/// of it, named in `inputs`: refused where it is marked not spendable, by the
/// spend guard itself on the payment posted at once. With the flag up the library spends it, the payment sent or not; that coin is
/// not this file's: another hold of the gate's reads the payment's status.
#[tokio::test]
async fn the_library_reads_the_flag_of_an_own_payments_output() {
    for (form, mut args) in forms() {
        if form == "unsigned" {
            continue;
        }
        for up in [false, true] {
            let world = world().await;
            let to = &mut args.outputs.as_mut().unwrap()[0];
            to.basket = Some("kept".to_string());
            args.options.as_mut().unwrap().randomize_outputs = Some(false);
            let made = library(&world, args.clone(), &[world.other], &[]).await;
            let txid = made.unwrap().txid.unwrap().to_string();
            let (id, status): (i64, String) = sqlx::query_as(
                "SELECT o.output_id, t.status FROM outputs o JOIN transactions t \
                 ON t.transaction_id = o.transaction_id WHERE o.txid = ? AND o.vout = 0",
            )
            .bind(&txid)
            .fetch_one(world.wallet.storage().pool())
            .await
            .unwrap();
            if status == "unproven" && !up {
                the_guard_marks(&world, &txid).await;
            } else {
                flag(&world, id, up).await;
            }
            assert_eq!(row(&world, id).await, (i64::from(up), None));
            let before = all_of(&world).await;
            let mut again = pay(500);
            again.options.as_mut().unwrap().sign_and_process = Some(false);
            again.inputs = Some(vec![named_input(&txid)]);
            let answer = library(&world, again, &[world.named.1], &[]).await;
            println!("(d) own payment's output, {form} ({status}), flag {up}: {answer:?}");
            if up {
                assert!(answer.unwrap().signable_transaction.is_some());
                assert!(row(&world, id).await.1.is_some());
            } else {
                assert_eq!(refusal(answer), (InvalidParameter, marked(&txid)));
                assert_eq!(all_of(&world).await, before, "{form}");
            }
        }
    }
}

/// THE OPENING RUN, a `sendWith` naming a prepared payment whose coin was
/// marked not spendable since, its spender cleared: the library judges no coin
/// of it. Posted at once it goes to the broadcaster; later, it is queued. So
/// this road keeps the gate's own hold.
#[tokio::test]
async fn the_library_sends_a_prepared_payment_of_a_coin_marked_not_spendable() {
    for delayed in [false, true] {
        for beside in [false, true] {
            let (world, txid) = prepared_over_a_marked_coin().await;
            let before = all_of(&world).await;
            let args = send_of(txid, beside, delayed);
            let answer = library(&world, args, &[world.other], &[]).await;
            println!("(e) sendWith, delayed {delayed}, beside {beside}: {answer:?}");
            let sent = answer.unwrap().send_with_results.unwrap();
            let sent = sent.iter().find(|sent| sent.txid == txid).unwrap();
            assert_ne!(sent.status, SendWithResultStatus::Failed);
            let posts = world.wallet.services().call_count("post_beef");
            assert_eq!(posts > 0, !delayed, "posted at once");
            assert_ne!(all_of(&world).await, before, "written");
        }
    }
}

/// A payment prepared with `noSend` over the named coin, the coin then marked
/// not spendable with no spender.
async fn prepared_over_a_marked_coin() -> (World, bsv_sdk::Txid) {
    let world = world().await;
    let id = world.named.1;
    let mut args = pay(1_000);
    args.options.as_mut().unwrap().no_send = Some(true);
    let made = library(&world, args, &[id], &[id]).await.unwrap();
    let sql = "UPDATE outputs SET spendable = 0, spent_by = NULL WHERE output_id = ?";
    by_hand(&world, sql, id).await;
    (world, made.txid.unwrap())
}

/// `relinquishOutput` makes no such coin: it takes the coin out of its basket
/// and leaves the flag up.
#[tokio::test]
async fn a_relinquished_coin_is_not_marked() {
    let world = world().await;
    let (txid, id) = world.named.clone();
    let args = RelinquishOutputArgs {
        basket: "default".to_string(),
        output: Outpoint::from_string(&format!("{txid}.0")).unwrap(),
    };
    let done = world.wallet.relinquish_output(args, Some("gate.local"));
    assert!(done.await.unwrap().relinquished);
    assert_eq!(row(&world, id).await, (1, None));
}

/// The reason a person short of funds reads for a coin `way` marked.
fn told(way: Way) -> &'static str {
    match way {
        Way::Guard => {
            "lost: the store marks it not spendable; the spend guard holds it: no status source \
             holds its transaction yet"
        }
        _ => super::LOST,
    }
}

/// The word and the reason of each entry of the refusal's `held` for `txid`.0.
fn entries(body: &serde_json::Value, txid: &str) -> Vec<(String, String)> {
    let held = body["held"].as_array().unwrap().iter();
    held.filter(|coin| coin["outpoint"] == format!("{txid}.0"))
        .map(|coin| {
            let text = |key: &str| coin[key].as_str().unwrap().to_string();
            (text("word"), text("reason"))
        })
        .collect()
}

/// The pick's refusal for funds, as the route serves it: nothing offered, and
/// the message counts the coins its list names.
async fn short(world: &World) -> serde_json::Value {
    let answer = create_action(&world.wallet, pay(1_000), "gate.local", &opts(1, true)).await;
    let (status, body) = served_gate_error(answer.unwrap_err()).await;
    println!("short of funds: {status} {body}");
    assert_eq!((status, &body["code"]), (402, &"INSUFFICIENT_FUNDS".into()));
    assert_eq!(body["offeredSatoshis"], 0);
    let count = body["held"].as_array().unwrap().len();
    let said = format!("0 sats offered, {count} coin(s) held back");
    assert!(body["message"].as_str().unwrap().contains(&said), "{body}");
    body
}

/// A spend the wallet can pay beside a marked coin is made, whoever marked it,
/// the marked coin is as it was, and the marked coins are not read for a
/// listing: that read is a refusal's alone.
#[tokio::test]
async fn a_spend_beside_a_marked_coin_is_made() {
    for way in WAYS {
        let world = lost(way, false).await;
        let made = create_action(&world.wallet, pay(1_000), "gate.local", &opts(1, true)).await;
        assert!(made.unwrap().txid.is_some(), "{way:?}");
        assert_eq!(super::super::marked_reads::taken(), 0, "{way:?}");
        assert_eq!(row(&world, world.named.1).await, (0, None), "{way:?}");
        assert!(row(&world, world.other).await.1.is_some(), "{way:?}");
    }
}

/// A marked coin another record holds too is listed once: frozen by that word;
/// under a refused payment's hold, as marked, the reason that was read first.
#[tokio::test]
async fn a_marked_coin_held_twice_is_listed_once() {
    let world = lost(Way::Reconcile, false).await;
    let (txid, _) = world.named.clone();
    flag(&world, world.other, false).await;
    let storage = world.wallet.storage();
    crate::store::refusal_hold::ensure_schema(storage)
        .await
        .unwrap();
    for sql in [
        "INSERT INTO refusal_holds (txid, opened_at, road, reason, held_inputs, held_satoshis) \
         SELECT printf('%064x', 7), 100, 'daemon', 'a test', 1, 50000 WHERE ? <> ''",
        "INSERT INTO refusal_hold_inputs (txid, source_txid, vout, satoshis) \
         SELECT printf('%064x', 7), ?, 0, 50000",
    ] {
        let write = sqlx::query(sql).bind(&txid);
        write.write_on(storage).await.unwrap();
    }
    let said = |word: &str, why: &str| vec![(word.to_string(), why.to_string())];
    let body = short(&world).await;
    assert_eq!(
        super::super::marked_reads::taken(),
        1,
        "one refusal, one read"
    );
    assert_eq!(entries(&body, &txid), said("lost", super::LOST));
    super::freeze(storage, &txid, 7).await;
    let body = short(&world).await;
    assert_eq!(entries(&body, &txid), said("frozen", super::FROZEN));
}

/// THE DOOR'S ANSWER for a coin marked not spendable, by the pick, named in
/// `inputs` and by `--from`: the library's, whoever marked it, with nothing
/// written. Short of funds, the person is told of the marked change that could
/// have paid, and of the spend guard where it made the mark. The guard's coin
/// named in `inputs` is played without a stored parent, so the library asks for
/// that first.
#[tokio::test]
async fn the_door_answers_for_a_coin_marked_not_spendable() {
    for way in WAYS {
        for basket_coin in [true, false] {
            let case = format!("{way:?}, basket coin {basket_coin}");
            let world = lost(way, basket_coin).await;
            // Its own per store: the options keep the headers read.
            let gate = opts(1, true);
            let (txid, id) = world.named.clone();
            // The other coin is taken: nothing else could pay.
            flag(&world, world.other, false).await;
            let before = all_of(&world).await;

            let mut said = vec![("lost".to_string(), told(way).to_string())];
            if basket_coin {
                said.clear(); // Never picked, so never listed.
            }
            assert_eq!(entries(&short(&world).await, &txid), said, "{case}");

            let mut args = pay(1_000);
            args.inputs = Some(vec![named_input(&txid)]);
            let answer = create_action(&world.wallet, args, "gate.local", &gate).await;
            let inputs = served_gate_error(answer.unwrap_err()).await;
            let from = [(txid.clone(), 0)];
            let answer =
                create_action_from(&world.wallet, pay(1_000), "gate.local", &gate, &from).await;
            let from = served_gate_error(answer.unwrap_err()).await;
            let in_inputs = match (basket_coin, way) {
                (true, Way::Guard) => "ancestor(s) not stored".to_string(),
                (true, _) => marked(&txid),
                (false, _) => UNMANAGED.to_string(),
            };
            let by_from = if basket_coin {
                "is not wallet-managed change"
            } else {
                "is spent or reserved"
            };
            for ((status, body), said) in [(inputs, in_inputs.as_str()), (from, by_from)] {
                println!("named, {case}: {status} {body}");
                assert_eq!((status, &body["code"]), (400, &"VALIDATION_ERROR".into()));
                assert!(body["message"].as_str().unwrap().contains(said), "{case}");
            }
            assert_eq!(all_of(&world).await, before, "{case}: nothing written");
            assert_eq!(row(&world, id).await, (0, None), "{case}");
        }
    }
}

/// THE DOOR'S ANSWER for a `sendWith` over such a coin: the gate's own hold,
/// at once or later, alone or beside a new action. Nothing is written.
#[tokio::test]
async fn the_door_holds_a_send_with_over_a_coin_marked_not_spendable() {
    for (beside, delayed) in [(false, false), (false, true), (true, false), (true, true)] {
        let (world, txid) = prepared_over_a_marked_coin().await;
        let before = all_of(&world).await;
        let args = send_of(txid, beside, delayed);
        let answer = create_action(&world.wallet, args, "gate.local", &opts(1, true)).await;
        let (status, body) = served_gate_error(answer.unwrap_err()).await;
        assert_eq!((status, &body["code"]), (403, &"INPUT_NOT_OFFERED".into()));
        assert_eq!(body["held"][0]["word"], "lost");
        assert_eq!(body["held"][0]["reason"], super::LOST);
        assert_eq!(all_of(&world).await, before, "nothing written");
    }
}
