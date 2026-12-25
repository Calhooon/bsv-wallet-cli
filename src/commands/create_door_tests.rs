//! The create door's word (#659, lane L1), by command: the tracker's word
//! for an action this wallet signs, read straight after the command
//! returns and before any pass, as the host serves it
//! (`tracker_host::stored_word`, what `GET /tx/{txid}` answers) and as the
//! spend gate reads the creator of the action's own change
//! (`tracker_host::read_creators`).
//!
//! The stack's wallet model writes `built` when the wallet signs an action
//! of its own (bsv-stack-lean `lean/Wallet/Default.lean`, `onCreateD`: a
//! signed action takes the tracker's host act `build`); a signed action of
//! ours whose creator reads `unknown` is a host that did not record its own
//! act (the keeper's answer K3). Each road here is one this host signs by:
//! `send` (to another party and to the wallet's own address), `split`,
//! `drain`, `gift-send`, and the spend gate's door itself for a `noSend`
//! action, one that accepts delayed broadcast and an unsigned template
//! (which is not signed and gets no row).
//!
//! Every wallet here is `split`'s tests' (`wallet_with_proven`): the
//! toolbox's mock services, its header service carrying each coin's block
//! and the tip, its broadcaster the mock's, which takes every post. The
//! wallet library writes that take down at the post, so an action a road
//! posted reads `announced` as soon as the command returns, and one that
//! was signed and not posted reads `built`. The post-broadcast verifier is
//! off. Nothing reaches the network.

use crate::context::WalletContext;
use crate::spend_gate::AllowPending;
use bsv_sdk::primitives::PrivateKey;
use bsv_wallet_cli::tracker_host::{self, TickOptions};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::Chain;
use bsv_wallet_toolbox::WriteOne;

type Ctx = WalletContext<MockWalletServices>;

/// A mainnet wallet holding one coin of 50,000 sats proven at 700,000, the
/// post-broadcast verifier off (`send`'s tests' wallet).
async fn wallet() -> (PrivateKey, Ctx) {
    let root = PrivateKey::random();
    let (ctx, _) = crate::commands::send::genesis_tests::wallet(&root, &[(700_000, 50_000)]).await;
    (root, ctx)
}

/// Another party's P2PKH address.
fn elsewhere() -> String {
    PrivateKey::random().public_key().to_address()
}

/// `send` of 1,000 sats to another party's address, which stands.
async fn send_elsewhere(ctx: &Ctx) {
    crate::commands::send::run(ctx, &elsewhere(), 1_000, AllowPending::Off, &[])
        .await
        .expect("sent");
}

/// The txid of the action the wallet made last, and its status.
async fn last_made(ctx: &Ctx) -> (String, String) {
    sqlx::query_as(
        "SELECT lower(txid), status FROM transactions WHERE is_outgoing = 1 AND txid IS NOT NULL \
         ORDER BY transaction_id DESC LIMIT 1",
    )
    .fetch_one(ctx.wallet.storage().pool())
    .await
    .expect("an action of the wallet's own")
}

/// The creator's word of `txid`: as the host serves it (`None` with no
/// row, the route's 404) and as the gate reads it for the action's change.
async fn words(ctx: &Ctx, txid: &str) -> (Option<String>, &'static str) {
    let served = tracker_host::stored_word(ctx.wallet.storage(), txid)
        .await
        .unwrap()
        .map(|(word, ..)| word);
    let readings = tracker_host::read_creators(
        ctx.wallet.storage(),
        ctx.wallet.services(),
        &TickOptions::default(),
        &[(txid.to_string(), None)],
    )
    .await
    .unwrap();
    (served, readings[txid].word)
}

/// The road's action reads `word`, served and at the gate: `announced`
/// when the road posted it and the broadcaster took it, `built` when it is
/// signed and not posted. The readings are printed for the record of a run.
async fn reads(ctx: &Ctx, word: &'static str, road: &str) {
    let (txid, status) = last_made(ctx).await;
    let seen = words(ctx, &txid).await;
    println!(
        "{road}: status {status}; served {:?}; the gate reads {}",
        seen.0, seen.1
    );
    assert_eq!(
        seen,
        (Some(word.to_string()), word),
        "{road}: status {status}"
    );
}

/// `send` to another party's address: signed and posted.
#[tokio::test]
async fn a_send_reads_announced_once_taken() {
    let (_, ctx) = wallet().await;
    send_elsewhere(&ctx).await;
    reads(&ctx, "announced", "send").await;
}

/// `send` to the wallet's own address: signed, posted and taken in.
#[tokio::test]
async fn a_self_send_reads_announced_once_taken() {
    let (root, ctx) = wallet().await;
    let own = crate::brc29::deposit_address(&root, Chain::Main).unwrap();
    crate::commands::send::run(&ctx, &own, 1_000, AllowPending::Off, &[])
        .await
        .expect("sent");
    reads(&ctx, "announced", "send to its own address").await;
}

/// `split` of two outputs: signed, posted and taken in.
#[tokio::test]
async fn a_split_reads_announced_once_taken() {
    let (_, ctx) = wallet().await;
    crate::commands::split::run(&ctx, 2, AllowPending::Off, &[])
        .await
        .expect("split");
    reads(&ctx, "announced", "split").await;
}

/// `drain` to another party's address: signed and posted.
#[tokio::test]
async fn a_drain_reads_announced_once_taken() {
    let (_, ctx) = wallet().await;
    crate::commands::drain::run(&ctx, &elsewhere(), AllowPending::Off)
        .await
        .expect("drained");
    reads(&ctx, "announced", "drain").await;
}

/// `gift-send` of 1,000 sats: signed and posted.
#[tokio::test]
async fn a_gift_send_reads_announced_once_taken() {
    let (_, ctx) = wallet().await;
    let recipient = PrivateKey::random().public_key().to_hex();
    crate::commands::gift_send::run(&ctx, &recipient, 1_000, "+90d", 1_000, AllowPending::Off)
        .await
        .expect("the gift is sent");
    reads(&ctx, "announced", "gift-send").await;
}

/// An action through the spend gate's door with `options`: 1,000 sats to
/// another party, its arguments read as the served door reads a request.
async fn gated(ctx: &Ctx, options: serde_json::Value) {
    let lock = bsv_sdk::script::templates::P2PKH::lock_from_address(&elsewhere()).unwrap();
    let request = serde_json::json!({
        "outputs": [{ "satoshis": 1000, "lockingScript": lock.to_hex(), "outputDescription": "paid out" }],
        "description": "the create door's tests",
        "options": options,
    });
    let (args, _) = bsv_wallet_cli::server::handlers::create_action_args(
        serde_json::from_value(request).unwrap(),
    )
    .unwrap();
    crate::spend_gate::create_action(&ctx.wallet, args, "create.door", &ctx.gate())
        .await
        .expect("the action");
}

/// A `noSend` action: signed, not posted. It reads `built` and stays
/// there until it is sent.
#[tokio::test]
async fn a_no_send_action_reads_built_at_signing() {
    let (_, ctx) = wallet().await;
    gated(&ctx, serde_json::json!({ "noSend": true })).await;
    assert_eq!(
        ctx.wallet.services().call_count("post_beef"),
        0,
        "not posted"
    );
    reads(&ctx, "built", "noSend").await;
}

/// An action that accepts delayed broadcast: signed, not posted by the
/// call. It reads `built` until it is sent.
#[tokio::test]
async fn a_delayed_action_reads_built_at_signing() {
    let (_, ctx) = wallet().await;
    gated(&ctx, serde_json::json!({ "acceptDelayedBroadcast": true })).await;
    reads(&ctx, "built", "delayed").await;
}

/// An unsigned template (`signAndProcess` false): nothing is signed, so
/// the tracker holds no row for it.
#[tokio::test]
async fn an_unsigned_template_has_no_row() {
    let (_, ctx) = wallet().await;
    gated(&ctx, serde_json::json!({ "signAndProcess": false })).await;
    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM tracker_states t JOIN transactions x ON lower(x.txid) = t.txid \
         WHERE x.is_outgoing = 1",
    )
    .fetch_one(ctx.wallet.storage().pool())
    .await
    .unwrap_or(0);
    assert_eq!(rows, 0, "no row for a template");
}

/// The tracker's row of `txid`, every column the host keeps.
async fn row(ctx: &Ctx, txid: &str) -> Option<(i64, String, String, i64)> {
    sqlx::query_as("SELECT built, word, hints, updated_at FROM tracker_states WHERE txid = ?")
        .bind(txid)
        .fetch_optional(ctx.wallet.storage().pool())
        .await
        .unwrap()
}

/// Written once: a second write (the internalize door's, on the same
/// transaction) and the pass's adoption change nothing. The pass adopts no row for the action (it has one) and it
/// still reads `announced`.
#[tokio::test]
async fn a_second_write_and_the_pass_change_nothing() {
    let (_, ctx) = wallet().await;
    send_elsewhere(&ctx).await;
    let (txid, _) = last_made(&ctx).await;
    let written = row(&ctx, &txid).await;
    // The internalize door's word on the same transaction: nothing moves.
    tracker_host::door_word(ctx.wallet.storage(), &txid).await;
    assert_eq!(row(&ctx, &txid).await, written, "a second write");
    let report = tracker_host::tick(
        ctx.wallet.storage(),
        ctx.wallet.services(),
        &tracker_host::SystemClock,
        &TickOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.adopted, 0, "{report:?}");
    let (word, ..) = tracker_host::stored_word(ctx.wallet.storage(), &txid)
        .await
        .unwrap()
        .expect("a row");
    assert_eq!(word, "announced");
}

/// A fault writing the row is logged by name and never fails the action:
/// the send answers, its action is stored, the tracker holds no row.
#[tokio::test]
async fn a_fault_writing_the_row_is_logged_and_the_action_stands() {
    let (markers, _guard) = crate::test_support::Markers::capture();
    let (_, ctx) = wallet().await;
    // The tracker's tables exist (a read creates them), then refuse a row.
    tracker_host::stored_word(ctx.wallet.storage(), &"00".repeat(32))
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER no_row BEFORE INSERT ON tracker_states \
         BEGIN SELECT RAISE(FAIL, 'no row'); END",
    )
    .write_on(ctx.wallet.storage())
    .await
    .unwrap();
    send_elsewhere(&ctx).await;
    let (txid, status) = last_made(&ctx).await;
    assert_eq!(status, "unproven");
    assert_eq!(row(&ctx, &txid).await, None);
    let logged = markers.named("signed_word_not_written");
    assert_eq!(logged.len(), 1, "{:?}", markers.all());
    assert_eq!(logged[0].txid.as_deref(), Some(txid.as_str()));
}

/// A wallet of two mined coins, 50,000 and 30,000, the first an input of our
/// refused payment, whose hold is open, and its column set back to spendable.
async fn with_a_held_coin() -> (Ctx, String) {
    let root = PrivateKey::random();
    let coins = [(700_000, 50_000), (700_001, 30_000)];
    let (ctx, txids) = crate::commands::send::genesis_tests::wallet(&root, &coins).await;
    let storage = ctx.wallet.storage();
    let user: i64 = sqlx::query_scalar("SELECT user_id FROM outputs WHERE txid = ?")
        .bind(&txids[0])
        .fetch_one(storage.pool())
        .await
        .unwrap();
    let refused = "e7".repeat(32);
    let row = crate::test_support::holds::refused_payment(storage, user, &refused, "ref-e7").await;
    for (sql, held) in [
        (
            "UPDATE outputs SET spendable = 0, spent_by = ?1 WHERE txid = ?2",
            false,
        ),
        (
            "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE txid = ?2 AND ?1 > 0",
            true,
        ),
    ] {
        if held {
            crate::test_support::holds::hold_open(storage, &refused).await;
        }
        sqlx::query(sql)
            .bind(row)
            .bind(&txids[0])
            .write_on(storage)
            .await
            .unwrap();
    }
    (ctx, txids[0].clone())
}

/// `drain` and an unscoped `split` are sized beside the holds: what they ask
/// for the gate then admits, and the held coin is left where it was.
#[tokio::test]
async fn a_drain_and_a_split_are_sized_beside_a_held_coin() {
    for road in ["drain", "split"] {
        let (ctx, held) = with_a_held_coin().await;
        let done = match road {
            "drain" => crate::commands::drain::run(&ctx, &elsewhere(), AllowPending::Off).await,
            _ => crate::commands::split::run(&ctx, 2, AllowPending::Off, &[]).await,
        };
        done.unwrap_or_else(|e| panic!("{road}: {e:#}"));
        assert_eq!(ctx.wallet.services().call_count("post_beef"), 1, "{road}");
        let spent: Option<i64> = sqlx::query_scalar("SELECT spent_by FROM outputs WHERE txid = ?")
            .bind(&held)
            .fetch_one(ctx.wallet.storage().pool())
            .await
            .unwrap();
        assert_eq!(spent, None, "{road} left the held coin");
    }
}

/// `drain` looks at a beaten payment's hold before it sizes: at the depth the
/// coin that comes back is drained with the rest.
#[tokio::test]
async fn a_drain_looks_at_the_beaten_holds_before_it_sizes() {
    let (ctx, coin) = with_a_held_coin().await;
    let storage = ctx.wallet.storage();
    crate::store::first_open(storage).await.unwrap();
    let contested = "e8".repeat(32);
    let inputs = [(contested.as_str(), 0), (coin.as_str(), 0)];
    let refused = "e7".repeat(32);
    let theirs = crate::test_support::holds::beaten(storage, &refused, &inputs, 800_000).await;
    let block = crate::commands::split::genesis_tests::header(800_000, &theirs, false);
    ctx.wallet.services().set_header_for_height(block);
    crate::commands::drain::run(&ctx, &elsewhere(), AllowPending::Off)
        .await
        .expect("drained");
    let sent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM outputs WHERE spent_by = \
         (SELECT transaction_id FROM transactions WHERE is_outgoing = 1 AND status <> 'failed' \
          ORDER BY transaction_id DESC LIMIT 1)",
    )
    .fetch_one(storage.pool())
    .await
    .unwrap();
    assert_eq!(sent, 2, "both coins drained");
}
