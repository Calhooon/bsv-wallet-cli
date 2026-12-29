//! `send --from` a coin that cannot be spent, as a person runs it (#746):
//! the refusal in text, and as one JSON object under `--json`.

use super::{cli, on_runtime, prepared};
use bsv_wallet_toolbox::WriteOne;
use serde_json::Value;

const PAYEE: &str = "12tRsyKopKkn5kpxhgNUZ7WaddmU8b8X3w";

/// The library's own refusals (a coin named twice, one of a failed
/// transaction, one that is not change)
/// and this wallet's hold (a coin a payment spends): exit 1, one line of JSON
/// on stdout under `--json`, the same words on stderr without it.
#[test]
fn send_from_a_coin_it_cannot_spend_prints_the_refusal_under_json() {
    on_runtime(|| async {
        let p = prepared().await;
        // The payment as sent, so its change is a coin to spend.
        let store = p.store().await;
        sqlx::query("UPDATE transactions SET status = 'unproven' WHERE txid = ?")
            .bind(&p.txid)
            .write_on(&store)
            .await
            .unwrap();
        let vout: i64 = sqlx::query_scalar(
            "SELECT MIN(vout) FROM outputs WHERE txid = ? AND change = 1 AND spendable = 1",
        )
        .bind(&p.txid)
        .fetch_one(store.pool())
        .await
        .unwrap();
        let change = format!("{}:{vout}", p.txid);
        let taken = format!("{}:0", p.coin);
        let refused = |coins: &[&str], code: &str, why: &str| {
            let mut args = vec!["send", PAYEE, "500"];
            for coin in coins {
                args.extend(["--from", coin]);
            }
            let (exit, out, err) = cli(&p, &args);
            println!("{args:?}: {out}{err}");
            assert_eq!((exit, out.as_str()), (Some(1), ""), "{err}");
            assert!(err.contains(why), "{err}");
            args.insert(0, "--json");
            let (exit, out, err) = cli(&p, &args);
            println!("{args:?}: {out}{err}");
            assert_eq!(exit, Some(1), "{out}{err}");
            let answer: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(answer["code"], code, "{answer}");
            assert!(answer.to_string().contains(why), "{answer}");
        };
        refused(&[&change, &change], "VALIDATION_ERROR", "is named twice");
        refused(&[&taken], "INPUT_NOT_OFFERED", "spent by ");
        sqlx::query("UPDATE transactions SET status = 'failed' WHERE txid = ?")
            .bind(&p.txid)
            .write_on(&store)
            .await
            .unwrap();
        let why = "is not spendable: its transaction is failed";
        refused(&[&change], "VALIDATION_ERROR", why);
        sqlx::query("UPDATE outputs SET change = 0 WHERE txid = ?")
            .bind(&p.txid)
            .write_on(&store)
            .await
            .unwrap();
        let why = "is not wallet-managed change";
        refused(&[&change], "VALIDATION_ERROR", why);
    });
}
