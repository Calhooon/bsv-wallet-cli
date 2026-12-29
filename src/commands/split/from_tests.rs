//! `split --from` naming a coin that cannot be spent (#746): refused before
//! anything is written or posted, by the wallet library or by the size.

use super::genesis_tests::{ledger, wallet_with_proven};
use super::*;
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_toolbox::{Chain, WriteOne};

/// `split --from` the wallet's one coin of `satoshis`, named `times`, its
/// change flag as `managed`: what a person reads.
async fn said(satoshis: u64, times: usize, managed: bool) -> String {
    let root = PrivateKey::random();
    let (ctx, txids) = wallet_with_proven(&root, &[(620_538, satoshis)], Chain::Main).await;
    sqlx::query("UPDATE outputs SET change = ?")
        .bind(managed)
        .write_on(ctx.wallet.storage())
        .await
        .unwrap();
    let before = ledger(&ctx).await;
    let from = vec![(txids[0].clone(), 0); times];
    let answer = run(&ctx, 2, crate::spend_gate::AllowPending::Off, &from).await;
    let words = answer.expect_err("refused").to_string();
    println!("split --from {satoshis} sats x{times}, managed {managed}: {words}");
    assert_eq!(ctx.wallet.services().call_count("post_beef"), 0);
    assert_eq!(ledger(&ctx).await, before, "nothing written");
    words
}

/// A coin named twice sizes the outputs from twice its value, and one that is
/// not change is sized as any: the library refuses both, by name.
#[tokio::test]
async fn the_library_refuses_a_split_from_a_coin_it_cannot_spend() {
    assert!(said(50_000, 2, true).await.ends_with("is named twice"));
    let unmanaged = said(50_000, 1, false).await;
    assert!(unmanaged.ends_with("is not wallet-managed change"));
}

/// A coin no larger than the fee reserve is refused for its size first,
/// whatever else is wrong with it.
#[tokio::test]
async fn a_split_from_a_coin_below_the_fee_reserve_is_refused_for_its_size() {
    let words = said(500, 1, false).await;
    assert!(words.starts_with("Balance too low to split"), "{words}");
}
