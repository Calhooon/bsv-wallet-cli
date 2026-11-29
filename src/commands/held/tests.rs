//! T36 and T37 of the hold plan: `balance`'s line and `actions`' mark,
//! `--held` and their `--json` keys appear only when a hold is open; with
//! none every answer is as before. The start line of `serve` and `daemon`
//! names the open holds. Real SQLite (the record's own tables), no service.

use std::collections::HashSet;

use serde_json::json;

use super::{add_to_listing, list, mark, total};
use crate::commands::balance::{answer, counted};
use crate::refusal_hold::{OpenHold, Road, UPGRADE_REASON};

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

/// T36: with no hold, `balance` and `actions` (text and `--json`) are the
/// base's bytes; with holds, the line, the keys, the mark and the total.
#[test]
fn balance_and_actions_show_the_hold_only_when_open() {
    assert_eq!(answer(7_000, (0, 0), false), "7000 satoshis");
    assert_eq!(answer(7_000, (0, 0), true), r#"{"satoshis":7000}"#);
    assert_eq!(
        answer(7_000, (2, 9_000), false),
        "7000 satoshis\nheld by 2 refused payment(s): 9000 satoshis (bsv-wallet actions --held)"
    );
    let v: serde_json::Value = serde_json::from_str(&answer(7_000, (2, 9_000), true)).unwrap();
    assert_eq!(
        v,
        json!({"satoshis": 7000, "heldByRefusedPayments": {"count": 2, "satoshis": 9000}})
    );

    let listing = json!({"totalActions": 1, "actions": [{"txid": "aa", "satoshis": -1}]});
    let mut shown = listing.clone();
    add_to_listing(&mut shown, &[], NOW);
    assert_eq!(shown, listing, "no hold: the door's listing unchanged");
    assert_eq!(total(&[]), None);
    assert_eq!(list(&[], NOW, false), "No refused payment is held.");

    let a = hold(
        "aa",
        Road::Daemon,
        "refused by the broadcaster, absent from every chain index",
        4_000,
    );
    let b = hold("bb", Road::Upgrade, UPGRADE_REASON, 5_000);
    assert_eq!(
        mark(&a, NOW),
        "      held: 4000 sats in 2 input(s) since 1h 5m: refused and absent everywhere; \
         bsv-wallet release-held aa"
    );
    assert_eq!(
        mark(&b, NOW),
        format!("      held: 5000 sats in 2 input(s) since 1h 5m: {UPGRADE_REASON}; bsv-wallet release-held bb")
    );
    let holds = [a, b];
    assert_eq!(total(&holds).unwrap(), "held: 2 payment(s), 9000 sats");
    assert!(list(&holds, NOW, false).ends_with("held: 2 payment(s), 9000 sats"));
    add_to_listing(&mut shown, &holds, NOW);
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

/// Row 8: a held input whose column a library step set back to spendable
/// is listed by the door and never counted in `balance`'s `satoshis`.
#[test]
fn balance_never_counts_an_input_of_an_open_hold_whose_column_flipped() {
    let listed = || {
        vec![
            (("11".repeat(32), 0), 5_000_u64),
            (("22".repeat(32), 1), 3_000_u64),
        ]
        .into_iter()
    };
    assert_eq!(counted(listed(), &HashSet::new()), 8_000);
    let held: HashSet<(String, u32)> = [("11".repeat(32), 0)].into_iter().collect();
    assert_eq!(counted(listed(), &held), 3_000);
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
        .execute(storage.writer())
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
        Some("1 refused payment(s) held, 5000 sats: bsv-wallet actions --held")
    );
}
