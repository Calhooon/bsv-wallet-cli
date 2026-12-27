use super::*;

const TXID: &str = "ab00000000000000000000000000000000000000000000000000000000000001";

/// Each act's sentence names what is not to be done again and where to look;
/// `--json` is the code, the word, the txid and the sentence.
#[test]
fn each_act_says_what_not_to_do_again_and_where_to_look() {
    let held = NotSettled::payment(TXID, true).to_string();
    assert!(held.contains("DO NOT PAY AGAIN"), "{held}");
    assert!(held.contains("`bsv-wallet actions --held`"), "{held}");
    let kept = NotSettled::payment(TXID, false).to_string();
    assert!(kept.contains("`bsv-wallet actions` and"), "{kept}");
    let claim = NotSettled::claim(TXID);
    let told = claim.to_string();
    assert!(told.contains("DO NOT CLAIM IT AGAIN") && !told.contains("bsv-wallet actions"));
    assert!(!told.contains("offers it again"), "{told}");
    let unanswered = NotSettled::claim_unanswered(TXID, "Arcade: timed out").to_string();
    let again = "DO NOT CLAIM IT AGAIN: the wallet offers it again itself, by `daemon`, `serve` \
                 or `bsv-wallet tracker-tick`, until a broadcaster answers. To see";
    assert!(unanswered.contains(again), "{unanswered}");
    for told in [held, kept, told, unanswered] {
        assert!(told.starts_with(&format!("not settled: {TXID} was handed over")));
        assert!(told.contains(&format!("`GET /tx/{TXID}`")), "{told}");
    }
    assert_eq!(
        claim.json(),
        json!({"code": "NOT_SETTLED", "status": "not settled", "txid": TXID,
            "message": claim.to_string()})
    );
}

/// The exit code is 3, through any context added on the way; any other fault
/// is handed back and keeps its own (1).
#[test]
fn the_exit_code_is_three_and_any_other_fault_keeps_its_own() {
    for json in [false, true] {
        let told = anyhow::Error::from(NotSettled::payment(TXID, true)).context("send");
        assert_eq!(exit_code(told, json).unwrap(), 3);
        let other = exit_code(anyhow::anyhow!("no funds"), json).unwrap_err();
        assert_eq!(other.to_string(), "no funds");
    }
}

/// Every status the wallet library gives a transaction, and a missing row.
const TRANSACTIONS: [Option<&str>; 10] = [
    None,
    Some("unprocessed"),
    Some("unsigned"),
    Some("nosend"),
    Some("nonfinal"),
    Some("sending"),
    Some("unproven"),
    Some("completed"),
    Some("failed"),
    Some("unfail"),
];

/// Every status it gives a proof request, and a missing one.
const REQUESTS: [Option<&str>; 14] = [
    None,
    Some("unprocessed"),
    Some("nosend"),
    Some("nonfinal"),
    Some("unsent"),
    Some("sending"),
    Some("unmined"),
    Some("callback"),
    Some("unconfirmed"),
    Some("unknown"),
    Some("completed"),
    Some("unfail"),
    Some("invalid"),
    Some("doubleSpend"),
];

const ASKED: [Asked; 4] = [Asked::Nothing, Asked::Held, Asked::Absent, Asked::Contended];

/// The table: every combination of the transaction's status, its request's,
/// its hold, who may hold it, a take on record and the network's answer. The
/// two guarantees, and that each state is given only where its row is named.
#[test]
fn every_combination_is_one_state_and_none_says_pay_again_of_a_payment_that_may_be_mined() {
    let (mut rows, mut sent, mut not_sent) = (0, 0, 0);
    for transaction in TRANSACTIONS {
        for request in REQUESTS {
            for flags in 0..8 {
                let (held, may_be_held, taken) = (flags & 1 > 0, flags & 2 > 0, flags & 4 > 0);
                for asked in ASKED {
                    let recorded = Recorded {
                        transaction,
                        request,
                        held,
                        may_be_held,
                        taken,
                    };
                    let row = format!("{recorded:?}, {asked:?}");
                    rows += 1;
                    match judge(recorded, asked) {
                        State::Taken => {
                            sent += 1;
                            let mined = transaction == Some("completed");
                            assert!(mined || taken, "sent with no take on record: {row}");
                            let against = matches!(asked, Asked::Absent | Asked::Contended);
                            assert!(mined || !against, "{row}");
                        }
                        State::NotSent => {
                            not_sent += 1;
                            let ended = (transaction, request) == (Some("failed"), Some("invalid"));
                            assert!(ended && !held, "its coins are still spent by it: {row}");
                            assert!(!may_be_held && !taken, "somebody may hold it: {row}");
                            let has_it = matches!(asked, Asked::Held | Asked::Contended);
                            assert!(!has_it, "somebody has it: {row}");
                        }
                        State::NotSettled => {}
                    }
                }
            }
        }
    }
    println!("{rows} rows: {sent} sent, {not_sent} not sent");
    assert_eq!((rows, not_sent), (4_480, 2));
    // `completed`: 14 requests, 8 flags, 4 answers. Taken and live: 2
    // transactions, every request but `unfail`, 4 flags, the 2 answers that
    // say nothing against it.
    assert_eq!(sent, 14 * 8 * 4 + 2 * 13 * 4 * 2);
}

/// The rows a payment is left in, by name.
#[test]
fn the_rows_a_posted_payment_is_left_in() {
    use {Asked as A, State as S};
    let of = |transaction, request, held, may_be_held, taken| Recorded {
        transaction: Some(transaction),
        request: Some(request),
        held,
        may_be_held,
        taken,
    };
    for (what, recorded, asked, state) in [
        (
            "taken",
            of("unproven", "unmined", false, true, true),
            A::Nothing,
            S::Taken,
        ),
        (
            "mined",
            of("completed", "completed", false, false, true),
            A::Absent,
            S::Taken,
        ),
        (
            "taken, then nowhere",
            of("unproven", "unmined", false, true, true),
            A::Absent,
            S::NotSettled,
        ),
        (
            "taken, then contended",
            of("unproven", "unmined", false, true, true),
            A::Contended,
            S::NotSettled,
        ),
        (
            "retired",
            of("failed", "invalid", false, false, false),
            A::Absent,
            S::NotSent,
        ),
        (
            "retired by another road while a store holds it",
            of("failed", "invalid", false, false, false),
            BroadcastVerification::Confirmed.into(),
            S::NotSettled,
        ),
        (
            "retired, one silent",
            of("failed", "invalid", false, true, false),
            A::Absent,
            S::NotSettled,
        ),
        (
            "failed, its hold open",
            of("failed", "invalid", true, false, false),
            A::Absent,
            S::NotSettled,
        ),
        (
            "beaten",
            of("failed", "doubleSpend", true, false, false),
            A::Absent,
            S::NotSettled,
        ),
        (
            "one silent, held",
            of("sending", "unsent", true, true, false),
            A::Absent,
            S::NotSettled,
        ),
        (
            "in flight",
            of("sending", "sending", false, true, false),
            A::Nothing,
            S::NotSettled,
        ),
        (
            "refused, could not look",
            of("sending", "unsent", false, false, false),
            A::Nothing,
            S::NotSettled,
        ),
        (
            "refused, the retire refused",
            of("sending", "unsent", false, false, false),
            A::Absent,
            S::NotSettled,
        ),
        (
            "looked at again",
            of("failed", "unfail", false, false, true),
            A::Nothing,
            S::NotSettled,
        ),
    ] {
        assert_eq!(judge(recorded, asked), state, "{what}");
    }
}

/// The sentence of a payment that was not sent says when its coins are back.
#[test]
fn a_payment_not_sent_says_when_its_coins_are_back() {
    for locked in [false, true] {
        let txid = TXID.to_string();
        let said = NotSent { txid, locked }.to_string();
        assert!(said.contains("NOT sent") && said.contains("safe to pay again"));
        assert_eq!(said.contains("Its coins are back"), !locked, "{said}");
        assert_eq!(said.contains("Its coins come back once"), locked, "{said}");
    }
}
