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
    for told in [held, kept, told] {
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
