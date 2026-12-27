//! What a person is told of a payment a broadcaster contends (#746): it
//! answers that another transaction spends the same coin, keeps ours beside
//! that one, and ours may still be mined. Each spending command runs through
//! the library's own `createAction` over [`Contending`]; none may say or
//! imply that the payment was not sent or may be paid again. The
//! post-broadcast verifier is off, so the word is the post's own record.

use super::send::genesis_tests::wallet;
use super::split::genesis_tests::header;
use crate::config::{Config, RefusedPaymentCoins};
use crate::context::WalletContext;
use crate::spend_gate::AllowPending;
use crate::test_support::contending::Contending;
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::Chain;

type Ctx = WalletContext<Contending>;

/// The words a contended payment's sentence holds, and those it never may.
const SAYS: [&str; 6] = [
    "not settled",
    "was handed over",
    "beside another transaction that spends the same coin",
    "one of the two will be mined",
    "DO NOT PAY AGAIN",
    "GET /tx/",
];
const NEVER: [&str; 4] = ["NOT sent", "then retry", "rejected", "failed"];

/// A wallet of one coin of 50,000 sats proven at 700,000 whose broadcaster
/// contends every payment, under `REFUSED_PAYMENT_COINS` at `coins`.
async fn contending(coins: RefusedPaymentCoins) -> (PrivateKey, Ctx) {
    let root = PrivateKey::random();
    let (made, txids) = wallet(&root, &[(700_000, 50_000)]).await;
    let mock = MockWalletServices::builder().build();
    mock.set_tip_header(header(900_000, &"0e".repeat(32), true));
    mock.set_header_for_height(header(700_000, &txids[0], true));
    let mut config = Config::default();
    config.verify.skip = true;
    config.host.refused_payment_coins = coins;
    let ctx = WalletContext::on_store(
        root.clone(),
        made.wallet.storage().clone(),
        Contending(mock),
        Chain::Main,
        false,
        ":memory:",
        &std::sync::Arc::new(config),
    )
    .await
    .unwrap();
    (root, ctx)
}

/// The command's `answer` for the wallet's one payment is that it is not
/// settled, by its txid; the payment stands with its coin, held under `hold`.
async fn not_settled(ctx: &Ctx, answer: anyhow::Result<()>, command: &str) {
    let made: Result<(String, String), _> =
        sqlx::query_as("SELECT txid, status FROM transactions WHERE is_outgoing = 1")
            .fetch_one(ctx.wallet.storage().pool())
            .await;
    let (txid, status) = made.unwrap_or_else(|e| panic!("{command}: {e}: {answer:?}"));
    let Err(told) = answer else {
        panic!("{command}: {txid} is told as sent, exit 0");
    };
    let told = format!("{told:#}");
    println!("{command}: {told}");
    for words in SAYS.iter().chain([&txid.as_str()]) {
        assert!(told.contains(words), "{command}: no '{words}': {told}");
    }
    for words in NEVER {
        assert!(!told.contains(words), "{command}: '{words}': {told}");
    }
    assert_eq!(status, "sending", "{command}");
    let hold = ctx.config.host.refused_payment_coins == RefusedPaymentCoins::Hold;
    let held = crate::refusal_hold::is_held(ctx.wallet.storage().pool(), &txid);
    assert_eq!(held.await.unwrap(), hold, "{command}: held");
    assert_eq!(told.contains("bsv-wallet actions --held"), hold, "{told}");
    assert!(told.contains("bsv-wallet actions"), "{told}");
}

/// Another party's address.
fn elsewhere() -> String {
    PrivateKey::random().public_key().to_address()
}

const VALUES: [RefusedPaymentCoins; 2] = [RefusedPaymentCoins::Hold, RefusedPaymentCoins::Release];

#[tokio::test]
async fn send_of_a_contended_payment_is_not_settled() {
    for coins in VALUES {
        let (_, ctx) = contending(coins).await;
        let answer = super::send::run(&ctx, &elsewhere(), 1_000, AllowPending::Off, &[]).await;
        not_settled(&ctx, answer, "send").await;
    }
}

/// To the wallet's own address: its output is still recorded.
#[tokio::test]
async fn send_to_itself_of_a_contended_payment_is_not_settled() {
    let (root, ctx) = contending(RefusedPaymentCoins::Hold).await;
    let own = crate::brc29::deposit_address(&root, Chain::Main).unwrap();
    let answer = super::send::run(&ctx, &own, 1_000, AllowPending::Off, &[]).await;
    not_settled(&ctx, answer, "send to itself").await;
    let kept: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM outputs WHERE satoshis = 1000 AND change = 1")
            .fetch_one(ctx.wallet.storage().pool())
            .await
            .unwrap();
    assert_eq!(kept, 1, "its own output is recorded");
}

#[tokio::test]
async fn split_of_a_contended_payment_is_not_settled() {
    for coins in VALUES {
        let (_, ctx) = contending(coins).await;
        let answer = super::split::run(&ctx, 2, AllowPending::Off, &[]).await;
        not_settled(&ctx, answer, "split").await;
    }
}

#[tokio::test]
async fn drain_of_a_contended_payment_is_not_settled() {
    for coins in VALUES {
        let (_, ctx) = contending(coins).await;
        let answer = super::drain::run(&ctx, &elsewhere(), AllowPending::Off).await;
        not_settled(&ctx, answer, "drain").await;
    }
}

#[tokio::test]
async fn gift_send_of_a_contended_payment_is_not_settled() {
    for coins in VALUES {
        let (_, ctx) = contending(coins).await;
        let to = PrivateKey::random().public_key().to_hex();
        let at = "2030-01-01T00:00:00Z";
        let answer = super::gift_send::run(&ctx, &to, 1_000, at, 1_000, AllowPending::Off).await;
        not_settled(&ctx, answer, "gift-send").await;
    }
}
