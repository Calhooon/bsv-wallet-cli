//! What a person is told after a payment (#746), by each command that makes
//! one: sent, NOT sent, or not settled, and nothing else. Each runs through
//! the library's own `createAction` over [`Posting`], and the network it asks
//! afterwards is a local one. What is told must agree with what the wallet
//! recorded: a person told "NOT sent" pays again.

use super::send::genesis_tests::wallet;
use super::split::genesis_tests::header;
use crate::config::{Config, RefusedPaymentCoins};
use crate::context::WalletContext;
use crate::spend_gate::AllowPending;
use crate::test_support::posting::{Post, Posting};
use axum::http::StatusCode;
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{Chain, WriteOne};
use serde_json::json;
use RefusedPaymentCoins::{Hold, Release};

type Ctx = WalletContext<Posting>;

/// The wallet's one coin.
const COIN: i64 = 50_000;

/// The commands that make a payment.
const COMMANDS: [&str; 4] = ["send", "drain", "gift-send", "split"];

/// What the network says of the payment once it is posted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Network {
    /// Arcade has seen it.
    Seen,
    /// Arcade and both chain indexes have no such transaction.
    Absent,
    /// None of them answers.
    Down,
}

/// The one thing a person is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Told {
    Sent,
    NotSent,
    NotSettled,
}

/// The network after the post, at `{base}/arcade` and `{base}/index`.
async fn network(says: Network) -> String {
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
        let arcade = uri.path().starts_with("/arcade/");
        match says {
            Network::Seen if arcade => {
                let txid = uri.path().rsplit('/').next().unwrap_or_default();
                let word = json!({"txid": txid, "txStatus": "SEEN_ON_NETWORK"});
                (StatusCode::OK, axum::Json(word))
            }
            Network::Down => (StatusCode::SERVICE_UNAVAILABLE, axum::Json(json!({}))),
            _ => (
                StatusCode::NOT_FOUND,
                axum::Json(json!({"error": "transaction not found"})),
            ),
        }
    });
    crate::test_support::serve_router(app).await.0
}

/// A wallet of one coin proven at 700,000, whose broadcasters answer `post`
/// and whose network then `says` what it says.
async fn paying(post: Post, says: Network, coins: RefusedPaymentCoins) -> Ctx {
    crate::test_support::seal_network();
    let root = PrivateKey::random();
    let (made, txids) = wallet(&root, &[(700_000, COIN.unsigned_abs())]).await;
    let mock = MockWalletServices::builder().build();
    mock.set_tip_header(header(900_000, &"0e".repeat(32), true));
    mock.set_header_for_height(header(700_000, &txids[0], true));
    let base = network(says).await;
    let mut config = Config::default();
    config.verify.attempts = 1;
    config.host.refused_payment_coins = coins;
    config.services.arc_url = Some(format!("{base}/arcade"));
    config.services.explorers.bananablocks_base = Some(String::new());
    let bases = &mut config.services.explorers.bases;
    (bases.woc, bases.bitails) = (format!("{base}/index"), format!("{base}/index"));
    bases.gorillapool = None;
    WalletContext::on_store(
        root,
        made.wallet.storage().clone(),
        Posting(mock, post),
        Chain::Main,
        false,
        ":memory:",
        &std::sync::Arc::new(config),
    )
    .await
    .unwrap()
}

/// `command` run once over `ctx`.
async fn run(ctx: &Ctx, command: &str) -> anyhow::Result<()> {
    let elsewhere = PrivateKey::random().public_key();
    let (to, off) = (elsewhere.to_address(), AllowPending::Off);
    match command {
        "send" => super::send::run(ctx, &to, 1_000, off, &[]).await,
        "drain" => super::drain::run(ctx, &to, off).await,
        "split" => super::split::run(ctx, 2, off, &[]).await,
        _ => {
            let (key, at) = (elsewhere.to_hex(), "2030-01-01T00:00:00Z");
            super::gift_send::run(ctx, &key, 1_000, at, 1_000, off).await
        }
    }
}

/// `answer` as the binary ends it: the exit code, and what is said on stderr.
fn ended(answer: anyhow::Result<()>) -> (u8, String) {
    match answer {
        Ok(()) => (0, String::new()),
        Err(fault) => {
            let said = format!("{fault:#}");
            let code = bsv_wallet_cli::not_settled::exit_code(fault, true).unwrap_or(1);
            (code, said)
        }
    }
}

/// The payment on the store: `(txid, transaction, request)`.
async fn payment(ctx: &Ctx) -> (String, String, String) {
    sqlx::query_as(
        "SELECT t.txid, t.status, r.status FROM transactions t \
         JOIN proven_tx_reqs r ON r.txid = t.txid WHERE t.is_outgoing = 1",
    )
    .fetch_one(ctx.wallet.storage().pool())
    .await
    .unwrap()
}

/// What the wallet offers of its own, in satoshis, once the wallet library's
/// check of a failed payment's coins has run (its schedule, a minute after
/// the payment failed, alone brought due): the whole coin where the payment
/// let it go.
async fn offered(ctx: &Ctx) -> i64 {
    let storage = ctx.wallet.storage();
    storage.adopt_locked_inputs().await.unwrap();
    sqlx::query("UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 hour')")
        .write_on(storage)
        .await
        .unwrap();
    let services = ctx.wallet.services();
    storage
        .recheck_locked_inputs(services, 10, true)
        .await
        .unwrap();
    sqlx::query_scalar("SELECT COALESCE(SUM(satoshis), 0) FROM outputs WHERE spendable = 1")
        .fetch_one(ctx.wallet.storage().pool())
        .await
        .unwrap()
}

/// Every command over a payment `post`ed so, the network then saying so,
/// under `coins`: what it tells is `told`, by its sentence, its exit code and
/// its `--json` word, and the wallet's own record agrees.
async fn each_command_tells(post: Post, says: Network, coins: RefusedPaymentCoins, told: Told) {
    let mut wrong = Vec::new();
    for command in COMMANDS {
        let ctx = paying(post, says, coins).await;
        let (code, said) = ended(Box::pin(run(&ctx, command)).await);
        let (txid, transaction, request) = payment(&ctx).await;
        let held = crate::refusal_hold::is_held(ctx.wallet.storage().pool(), &txid);
        let (held, offered) = (held.await.unwrap(), offered(&ctx).await);
        let seen = format!(
            "{command}, {post:?}, {says:?}, {coins:?}: exit {code}, {transaction}/{request}, \
             held {held}, {offered} sats offered: {said}"
        );
        println!("{seen}");
        let agrees = match told {
            Told::Sent => code == 0 && transaction == "unproven" && !held,
            Told::NotSent => {
                code == 1
                    && said.contains("NOT sent")
                    && said.contains("safe to pay again")
                    && said.contains("Its coins come back once the wallet has checked them")
                    && (transaction.as_str(), request.as_str()) == ("failed", "invalid")
                    && !held
                    && offered == COIN
            }
            Told::NotSettled => {
                code == 3
                    && said.starts_with(&format!("not settled: {txid} was handed over"))
                    && said.contains("may still be mined")
                    && said.contains("DO NOT PAY AGAIN")
                    && said.contains(&format!("GET /tx/{txid}"))
                    && said.contains("--held") == held
                    && !said.contains("NOT sent")
                    && !said.contains("retry")
            }
        };
        if !agrees {
            wrong.push(seen);
        }
    }
    assert!(wrong.is_empty(), "not {told:?}:\n{}", wrong.join("\n"));
}

#[tokio::test]
async fn a_payment_a_broadcaster_took_is_sent() {
    for coins in [Hold, Release] {
        each_command_tells(Post::Taken, Network::Seen, coins, Told::Sent).await;
    }
}

/// The take is on record, and that the network could not be asked is no word
/// against it.
#[tokio::test]
async fn a_payment_taken_and_not_asked_about_is_sent() {
    each_command_tells(Post::Taken, Network::Down, Hold, Told::Sent).await;
}

/// Nobody keeps it, it is nowhere and the wallet has failed it: the one case
/// in which a person may pay again. Its coin is not back yet, for the wallet
/// library gives none back when it fails a payment, and the sentence says so.
#[tokio::test]
async fn a_payment_everybody_refused_and_nobody_has_is_not_sent() {
    for coins in [Hold, Release] {
        each_command_tells(Post::Refused, Network::Absent, coins, Told::NotSent).await;
    }
}

/// The other broadcaster received it and never answered. Under `release` the
/// wallet offers the coin again, and the payment may be mined all the same.
#[tokio::test]
async fn a_payment_one_broadcaster_was_silent_about_is_not_settled() {
    for coins in [Hold, Release] {
        each_command_tells(Post::OneSilent, Network::Absent, coins, Told::NotSettled).await;
    }
}

/// The call that posted it failed: any broadcaster may have it.
#[tokio::test]
async fn a_payment_whose_whole_post_failed_is_not_settled() {
    for coins in [Hold, Release] {
        each_command_tells(Post::Fault, Network::Absent, coins, Told::NotSettled).await;
    }
}

/// Refused by all, but the wallet could not look for it: nothing was failed,
/// its coin is still spent by it.
#[tokio::test]
async fn a_refused_payment_the_wallet_could_not_look_for_is_not_settled() {
    each_command_tells(Post::Refused, Network::Down, Hold, Told::NotSettled).await;
}

/// Taken by one broadcaster, and nowhere to be found once the time to look
/// for it has passed: it is not told as sent.
#[tokio::test]
async fn a_payment_taken_and_then_found_nowhere_is_not_settled() {
    each_command_tells(Post::Taken, Network::Absent, Hold, Told::NotSettled).await;
}

/// The mark in `actions` and `actions --held` of the held payment, over the
/// record the library wrote: the broadcaster that did not answer by its name,
/// and never that the payment was refused.
#[tokio::test]
async fn the_mark_of_a_held_payment_names_who_did_not_answer() {
    let ctx = paying(Post::OneSilent, Network::Absent, Hold).await;
    assert_eq!(ended(run(&ctx, "send").await).0, 3);
    let storage = ctx.wallet.storage();
    let holds = crate::refusal_hold::open_holds(storage.pool()).await;
    let marked = super::held::on_record(storage, holds.unwrap()).await;
    let line = super::held::mark(&marked.unwrap()[0], 0);
    println!("{line}");
    assert!(line.contains("Bitails received it and never answered"));
    assert!(!line.contains("ArcadeV2") && !line.contains("refused"));
}

/// What `balance` answers.
async fn balance(ctx: &Ctx) -> u64 {
    let pool = ctx.wallet.storage().pool();
    let kept = crate::store::refusal_hold::beside::Beside::read(pool).await;
    let listed = super::balance::unheld(ctx, &kept.unwrap()).await.unwrap();
    listed.iter().map(|output| output.satoshis).sum()
}

/// A payment told as not settled made outputs of this wallet's that may never
/// be mined, and `balance` counts none of them from that moment, not only
/// from the next spend or pass on: beside the coin the hold keeps they would
/// be counted twice.
#[tokio::test]
async fn balance_is_right_as_soon_as_a_payment_is_told_as_not_settled() {
    let mut wrong = Vec::new();
    for post in [Post::OneSilent, Post::Fault] {
        for command in ["send", "drain", "gift-send", "split", "send to itself"] {
            let ctx = paying(post, Network::Absent, Hold).await;
            let answer = if command == "send to itself" {
                let own = crate::brc29::deposit_address(&ctx.root_key, Chain::Main).unwrap();
                super::send::run(&ctx, &own, 1_000, AllowPending::Off, &[]).await
            } else {
                run(&ctx, command).await
            };
            assert_eq!(ended(answer).0, 3, "{command}, {post:?}");
            let told = balance(&ctx).await;
            crate::spend_guard::run(ctx.wallet.storage()).await.unwrap();
            let later = balance(&ctx).await;
            println!("{command}, {post:?}: {told} sats, then {later}");
            if (told, later) != (0, 0) {
                wrong.push(format!("{command}, {post:?}: {told} sats, then {later}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
