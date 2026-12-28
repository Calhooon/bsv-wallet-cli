//! T36 and T37 of the hold plan: `balance`'s line and `actions`' mark,
//! `--held` and their `--json` keys appear only when a hold is open; with
//! none every answer is as before. The start line of `serve` and `daemon`
//! names the open holds. Real SQLite (the record's own tables), no service.

use bsv_wallet_toolbox::WriteOne;
use serde_json::json;

use super::{add_to_listing, list, mark, total, why, Marked};
use crate::commands::balance::answer;
use crate::refusal_hold::release::{MayHold, Why};
use crate::refusal_hold::{OpenHold, Road};
use crate::retire_guard::FAILED_UNANSWERED;
use crate::server::post_word::answers::Unanswered;
use crate::store::refusal_hold::beaten::Sums;

const NOW: i64 = 1_800_000_000;

fn hold(txid: &str, road: Road, reason: &str, sats: i64) -> OpenHold {
    OpenHold {
        txid: txid.to_string(),
        opened_at: NOW - 3_900,
        road: road.as_str().to_string(),
        reason: reason.to_string(),
        held_inputs: 2,
        held_satoshis: sats,
        tx_status: Some("sending".to_string()),
        req_status: Some("unsent".to_string()),
    }
}

/// `hold` as the listing marks it, `waiting` still to answer.
fn marked(hold: OpenHold, waiting: &[MayHold]) -> Marked {
    let why = why(&hold, waiting);
    Marked { hold, why }
}

/// `who` may still hold a payment, for the reason `why`.
fn may(who: &str, why: Why) -> MayHold {
    let wait = Unanswered {
        broadcaster: who.to_string(),
        since: Some(NOW - 3_900),
        asked_again: None,
    };
    MayHold { wait, why }
}

/// T36: with no hold, `balance` and `actions` (text and `--json`) are the
/// base's bytes; with holds, the line, the keys, the mark and the total.
#[test]
fn balance_and_actions_show_the_hold_only_when_open() {
    assert_eq!(answer(7_000, Sums::default(), false), "7000 satoshis");
    assert_eq!(answer(7_000, Sums::default(), true), r#"{"satoshis":7000}"#);
    let refused = Sums {
        refused: (2, 9_000),
        ..Sums::default()
    };
    assert_eq!(
        answer(7_000, refused, false),
        "7000 satoshis\nheld by 2 refused payment(s): 9000 satoshis (bsv-wallet actions --held)"
    );
    let v: serde_json::Value = serde_json::from_str(&answer(7_000, refused, true)).unwrap();
    assert_eq!(
        v,
        json!({"satoshis": 7000, "heldByRefusedPayments": {"count": 2, "satoshis": 9000}})
    );

    let listing = json!({"totalActions": 1, "actions": [{"txid": "aa", "satoshis": -1}]});
    let mut shown = listing.clone();
    add_to_listing(&mut shown, &[], 0, NOW);
    assert_eq!(shown, listing, "no hold: the door's listing unchanged");
    assert_eq!(total(&[], 0), None);
    assert_eq!(list(&[], 0, NOW, false), "No refused payment is held.");

    let reason = "refused by the broadcaster, absent from every chain index";
    let a = marked(hold("aa", Road::Daemon, reason, 4_000), &[]);
    let b = marked(hold("bb", Road::Upgrade, FAILED_UNANSWERED, 5_000), &[]);
    assert_eq!(
        mark(&a, NOW),
        "      held: 4000 sats in 2 input(s) since 1h 5m: refused by every broadcaster that \
         received it, and absent everywhere; bsv-wallet release-held aa"
    );
    assert_eq!(
        mark(&b, NOW),
        format!("      held: 5000 sats in 2 input(s) since 1h 5m: {FAILED_UNANSWERED}; bsv-wallet release-held bb")
    );
    let holds = [a, b];
    assert_eq!(
        total(&holds, 9_000).unwrap(),
        "held: 2 payment(s), 9000 sats"
    );
    assert!(list(&holds, 9_000, NOW, false).ends_with("held: 2 payment(s), 9000 sats"));
    add_to_listing(&mut shown, &holds, 9_000, NOW);
    assert_eq!(shown["actions"][0]["held"]["road"], "daemon");
    assert_eq!(
        shown["actions"][0]["satoshis"], -1,
        "no key of the door's moves"
    );
    assert_eq!(
        shown["heldTotal"],
        json!({"payments": 2, "heldSatoshis": 9000})
    );
}

/// Ruling D: a beaten payment's sats have their own line and their own key,
/// beside the refused ones', and its mark says what it waits for.
#[test]
fn balance_names_the_beaten_payments_on_their_own_line() {
    let both = Sums {
        refused: (2, 9_000),
        beaten: (1, 4_000),
        ..Sums::default()
    };
    assert_eq!(
        answer(7_000, both, false),
        "7000 satoshis\nheld by 2 refused payment(s): 9000 satoshis (bsv-wallet actions --held)\n\
         held by 1 beaten payment(s): 4000 satoshis, until the transaction that beat each is \
         SPEND_DEPTH blocks deep (bsv-wallet actions --held)"
    );
    let v: serde_json::Value = serde_json::from_str(&answer(7_000, both, true)).unwrap();
    assert_eq!(
        v,
        json!({"satoshis": 7000, "heldByRefusedPayments": {"count": 2, "satoshis": 9000},
               "heldByBeatenPayments": {"count": 1, "satoshis": 4000}})
    );
    // What its family made is in no sum and is named apart (#790).
    let change = Sums {
        change: 800,
        ..both
    };
    let said = answer(7_000, change, false);
    let last = said.lines().last().unwrap();
    assert_eq!(
        last,
        "change of beaten payment(s): 800 satoshis, offered again only if the beaten payment is \
         proven"
    );
    let v: serde_json::Value = serde_json::from_str(&answer(7_000, change, true)).unwrap();
    assert_eq!(
        v["heldByBeatenPayments"],
        json!({"count": 1, "satoshis": 4000, "changeSatoshis": 800})
    );
    let c = hold("cc", Road::Beaten, "the reason", 4_000);
    assert_eq!(
        mark(&marked(c.clone(), &[]), NOW),
        "      held: 4000 sats in 2 input(s) since 1h 5m: another transaction beat it and is not \
         SPEND_DEPTH blocks deep yet; bsv-wallet release-held cc"
    );
    // One that spent no coin of ours, held for its change alone.
    let bare = OpenHold {
        held_inputs: 0,
        held_satoshis: 0,
        ..c
    };
    assert_eq!(
        list(&[marked(bare, &[])], 0, NOW, false),
        "  cc\n      held: 0 sats in 0 input(s) since 1h 5m: another transaction beat it and is \
         not SPEND_DEPTH blocks deep yet; it spent no coin of this wallet, and what it made is \
         not offered; bsv-wallet release-held cc\nheld: 1 payment(s), 0 sats"
    );
    let change_alone = Sums {
        beaten: (1, 0),
        change: 900,
        ..Sums::default()
    };
    assert_eq!(
        answer(0, change_alone, false),
        "0 satoshis\nheld by 1 beaten payment(s): 0 satoshis, until the transaction that beat \
         each is SPEND_DEPTH blocks deep (bsv-wallet actions --held)\nchange of beaten \
         payment(s): 900 satoshis, offered again only if the beaten payment is proven"
    );
}

/// T37: the start line names the open holds, and with none logs nothing.
#[tokio::test]
async fn serve_start_logs_the_open_holds() {
    let (storage, user, basket) = crate::test_support::coins::storage_for_named(
        &("02".to_string() + &"cd".repeat(32)),
        "held-start",
    )
    .await;
    let (markers, _guard) = crate::test_support::Markers::capture();
    assert_eq!(crate::refusal_hold::log_open_at_start(&storage).await, None);
    assert!(markers.named("refusal_holds_open").is_empty());
    let (_, coin) =
        crate::test_support::coins::mined_coin(&storage, (user, basket), 0xd1, 5_000, 900).await;
    let t = "d2".repeat(32);
    let row = crate::test_support::holds::refused_payment(&storage, user, &t, "ref-start").await;
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
        .bind(row)
        .bind(coin)
        .write_on(&storage)
        .await
        .unwrap();
    crate::test_support::holds::hold_open(&storage, &t).await;
    assert_eq!(
        crate::refusal_hold::log_open_at_start(&storage).await,
        Some((1, 5_000))
    );
    let lines = markers.named("refusal_holds_open");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(
        lines[0].message.as_deref(),
        Some("1 refused or beaten payment(s) held, 5000 sats: bsv-wallet actions --held")
    );
}

/// Ruling B: before a release of a beaten payment's hold the dry run says
/// that it or its competitor may still be mined, and what follows.
#[test]
fn the_dry_run_of_a_beaten_hold_says_what_may_still_be_mined() {
    use crate::commands::release_held::dry_answer;
    use crate::refusal_hold::release::{BEATEN_WARNING, RELEASE_WARNING};
    let beaten = dry_answer(&Ok(hold("cc", Road::Beaten, "beaten", 4_000)), &[], NOW);
    assert!(beaten.text.contains(BEATEN_WARNING) && !beaten.refused);
    assert_eq!(beaten.json["warning"], BEATEN_WARNING);
    assert!(BEATEN_WARNING.contains("this payment or the one that beat it may still be mined"));
    let refused = dry_answer(&Ok(hold("aa", Road::Daemon, "refused", 4_000)), &[], NOW);
    assert_eq!(refused.json["warning"], RELEASE_WARNING);
}

/// A payment a broadcaster contends was neither refused nor found absent, and
/// its mark says what may still become of it (#746).
#[test]
fn a_contended_payments_mark_says_that_it_may_still_be_mined() {
    let reason = crate::refusal_hold::CONTENDED_REASON;
    let held = hold("cc", Road::CreateAction, reason, 4_000);
    for waiting in [vec![], vec![may("ArcadeV2", Why::Contending)]] {
        let line = mark(&marked(held.clone(), &waiting), NOW);
        assert!(line.contains("one of the two will be mined"), "{line}");
        assert!(!line.contains("refused"), "{line}");
        assert_eq!(line.contains("ArcadeV2"), !waiting.is_empty(), "{line}");
    }
}

/// A hold opened as contended whose payment a broadcaster took since: the mark
/// says that it was taken, not the reason the hold was opened with (#746).
#[test]
fn a_contended_payment_taken_since_is_marked_taken() {
    let reason = crate::refusal_hold::CONTENDED_REASON;
    let held = hold("cc", Road::CreateAction, reason, 4_000);
    let held = marked(held, &[may("Bitails", Why::Took)]);
    let line = mark(&held, NOW);
    assert!(line.contains("Bitails took it"), "{line}");
    assert!(line.contains("its hold stays until its proof"), "{line}");
    assert!(!line.contains(reason), "{line}");
}

/// A payment a broadcaster never answered about was not refused by it: the
/// mark names who did not answer, whichever road held it, in the listing and
/// under `--json` (#746).
#[test]
fn a_payment_a_broadcaster_did_not_answer_about_is_not_marked_refused() {
    for road in [Road::CreateAction, Road::Daemon, Road::ReconcileBroadcasts] {
        let held = hold("dd", road, road.reason(), 4_000);
        let silent = [
            may("Bitails", Why::Silent),
            may("WhatsOnChain", Why::Silent),
        ];
        let held = marked(held, &silent);
        let line = mark(&held, NOW);
        let said = "not settled: Bitails, WhatsOnChain received it and never answered, and may \
                    still hold it";
        assert!(line.contains(said), "{line}");
        assert!(!line.contains("refused"), "{line}");
        let shown = list(&[held], 4_000, NOW, true);
        let shown: serde_json::Value = serde_json::from_str(&shown).unwrap();
        assert_eq!(shown["held"][0]["onRecord"], said);
        assert_eq!(shown["held"][0]["reason"], road.reason());
    }
}

/// A failed payment that locks coins with no hold is said with its cause, and is
/// no line and no key where there is none.
#[test]
fn a_failed_payment_that_locks_coins_with_no_hold_is_listed_with_its_cause() {
    use super::add_locked;
    use crate::retire_guard::{Keeper, Locked, MayBeMined};
    let none = list(&[], 0, NOW, false);
    assert_eq!(add_locked(none.clone(), &[], false), none);
    let empty = list(&[], 0, NOW, true);
    assert_eq!(add_locked(empty.clone(), &[], true), empty);
    let one = |kept_by: &str, why| Locked {
        txid: "aa".to_string(),
        inputs: 2,
        satoshis: 700,
        kept_by: kept_by.to_string(),
        why,
        keeper: Keeper::Failed,
    };
    let own = one("aa", MayBeMined::Taken);
    assert_eq!(
        add_locked(none, std::slice::from_ref(&own), false),
        "No refused payment is held.\n  aa\n      not held: 700 sats in 2 input(s) locked: it failed \
         here, but a broadcaster took it, so it may still be mined; if it is, these coins are \
         spent; if another transaction that takes one of its inputs is mined instead, those it \
         did not take come back once it is SPEND_DEPTH blocks deep\nlocked with no hold: 1 payment(s), \
         700 sats"
    );
    let shown: serde_json::Value = serde_json::from_str(&add_locked(
        empty,
        &[one("bb", MayBeMined::Contended)],
        true,
    ))
    .unwrap();
    assert_eq!(shown["held"], json!([]));
    let row = &shown["lockedByFailed"][0];
    assert_eq!(row["lockedSatoshis"], 700);
    assert_eq!(row["keptBy"], "bb");
    let cause = row["cause"].as_str().unwrap();
    assert!(cause.contains("keeps bb beside another"), "{cause}");
}

/// The same where the network has no word to say: the act that ends it is named,
/// whichever payment keeps the coins, held already or not.
#[test]
fn a_locked_payment_that_a_release_ends_names_the_act() {
    use super::add_locked;
    use crate::retire_guard::{Keeper, Locked, MayBeMined};
    let said = |kept_by: &str, why, keeper| {
        let one = Locked {
            txid: "aa".to_string(),
            inputs: 1,
            satoshis: 700,
            kept_by: kept_by.to_string(),
            why,
            keeper,
        };
        add_locked(String::new(), &[one], false)
    };
    let silent = said("aa", MayBeMined::MayBeHeld, Keeper::Failed);
    for words in [
        "did not answer that it keeps nothing",
        "bsv-wallet reconcile-broadcasts --execute",
        "bsv-wallet release-held aa --execute",
    ] {
        assert!(silent.contains(words), "{words}: {silent}");
    }
    let held = said("bb", MayBeMined::Held, Keeper::Failed);
    let act = "bb is held; its coins come back after bsv-wallet release-held bb --execute";
    assert!(held.contains(act), "{held}");
    let live = said("bb", MayBeMined::MayBeHeld, Keeper::Live);
    assert!(live.contains("once bb has failed"), "{live}");
    assert!(!live.contains("release-held"), "{live}");
}

/// WHAT GIVES THE COINS BACK where a broadcaster took the payment that keeps them:
/// each case says what is true of it. The one coin of a payment comes back by no
/// transaction that takes it; a mined one's never do; one beaten under an earlier
/// version is held first; and the depth is said.
#[test]
fn each_locked_payment_says_what_gives_its_coins_back() {
    use super::add_locked;
    use crate::retire_guard::{Keeper, Locked, MayBeMined};
    let said = |inputs, kept_by: &str, keeper| {
        let one = Locked {
            txid: "aa".to_string(),
            inputs,
            satoshis: 700,
            kept_by: kept_by.to_string(),
            why: MayBeMined::Taken,
            keeper,
        };
        let all = add_locked(String::new(), &[one], false);
        let line = all.lines().find(|line| line.contains("locked: "));
        line.unwrap().split_once("locked: ").unwrap().1.to_string()
    };
    let took = "it failed here, but a broadcaster took";
    assert_eq!(
        said(1, "aa", Keeper::Failed),
        format!(
            "{took} it, so it may still be mined; if it is, this coin is spent; the coin comes \
             back only once a transaction that takes another input of it instead is SPEND_DEPTH \
             blocks deep"
        )
    );
    assert_eq!(
        said(2, "bb", Keeper::Live),
        format!(
            "{took} bb, so bb may still be mined; its coins come back once a transaction that \
             takes an input of bb instead, and none of them, is SPEND_DEPTH blocks deep"
        )
    );
    assert_eq!(
        said(2, "bb", Keeper::Mined),
        "it failed here, but bb, built on it, is mined, so it is mined too: its coins are spent \
         and do not come back"
    );
    assert_eq!(
        said(1, "aa", Keeper::Mined),
        "it failed here, but a proof of it is stored, so it is mined: its coins are spent and do \
         not come back"
    );
    assert_eq!(
        said(1, "aa", Keeper::BeatenBefore),
        format!(
            "{took} it, so it may still be mined; it was beaten under an earlier version, and \
             once a chain index calls one of these coins unspent it is held, by a pass of the \
             running wallet or by bsv-wallet reconcile-broadcasts --execute; what the transaction \
             that beat it did not take comes back once that one is SPEND_DEPTH blocks deep, or \
             after bsv-wallet release-held aa --execute"
        )
    );
}
