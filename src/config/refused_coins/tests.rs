//! The reading of `REFUSED_PAYMENT_COINS` and its row (the hold default).

use super::super::tests::{config, refusal, row};
use super::super::{Config, Source};
use super::{RefusedPaymentCoins, DEFAULT_REFUSED_PAYMENT_COINS, VARIABLE};

/// Unset and blank read the one default, `hold`; `hold` and `release` in
/// any case, trimmed, read as set; the row shows the default with
/// ` (default)` and its source; the start line quotes it.
#[test]
fn the_setting_reads_its_default_and_each_value_in_any_case() {
    assert_eq!(DEFAULT_REFUSED_PAYMENT_COINS, RefusedPaymentCoins::Hold);
    let value = |pairs: &[(&str, &str)]| config(pairs).host.refused_payment_coins;
    assert_eq!(value(&[]), RefusedPaymentCoins::Hold);
    assert_eq!(value(&[(VARIABLE, "")]), RefusedPaymentCoins::Hold);
    assert_eq!(value(&[(VARIABLE, " \t")]), RefusedPaymentCoins::Hold);
    assert_eq!(value(&[(VARIABLE, " Hold")]), RefusedPaymentCoins::Hold);
    assert_eq!(
        value(&[(VARIABLE, "RELEASE ")]),
        RefusedPaymentCoins::Release
    );
    let hold = || "hold (default)".to_string();
    assert_eq!(row(&Config::default(), VARIABLE), (hold(), Source::Default));
    assert_eq!(
        row(&config(&[(VARIABLE, "")]), VARIABLE),
        (hold(), Source::Env)
    );
    assert_eq!(
        row(&config(&[(VARIABLE, "release")]), VARIABLE),
        ("release".to_string(), Source::Env)
    );
    // The row of `release` says what it trades and who asks afterwards;
    // the default's says nothing more than its value.
    let note = |c: &Config| {
        let knobs = c.knobs();
        let knob = knobs.into_iter().find(|k| k.name == VARIABLE);
        knob.unwrap().note
    };
    assert_eq!(note(&Config::default()), None);
    assert_eq!(
        note(&config(&[(VARIABLE, "release")])).as_deref(),
        Some(
            "coins come free on an absence, with no person acting, and a payment mined later \
             is taken back; afterwards its proof is asked for only while `bsv-wallet daemon` \
             runs (under `serve` nothing asks)"
        )
    );
    let line = Config::default().log_line();
    assert!(
        line.contains(" REFUSED_PAYMENT_COINS=\"hold (default)\" "),
        "{line}"
    );
    let line = config(&[(VARIABLE, "release")]).log_line();
    assert!(line.contains(" REFUSED_PAYMENT_COINS=release "), "{line}");
}

/// Any other value is refused by name in the house's form, the default in
/// effect in the configuration `config` prints, the row as set and marked.
#[test]
fn any_other_value_is_refused_by_name_and_reads_as_the_default() {
    let e = refusal(&[(VARIABLE, " maybe ")]);
    assert_eq!(e.variable, VARIABLE);
    assert_eq!(
        e.to_string(),
        "REFUSED_PAYMENT_COINS is \"maybe\", which is not what a refused payment's coins do: \
         `hold` (the default) or `release`: set it so, or unset it for the default"
    );
    let refused = Config::from_pairs(&[(VARIABLE, "held")]).unwrap_err();
    assert_eq!(
        refused.config.host.refused_payment_coins,
        DEFAULT_REFUSED_PAYMENT_COINS
    );
    let k = refused
        .config
        .knobs()
        .into_iter()
        .find(|k| k.name == VARIABLE)
        .unwrap();
    assert_eq!(
        (k.value.to_string().as_str(), k.source),
        ("held", Source::Env)
    );
    assert!(k
        .refused
        .unwrap()
        .starts_with("what a refused payment's coins do"));
}
