//! The respend as a recorded cancel (#660, lane H9; the plan's R8 and R10;
//! the stack's `forms_by_word`, `seen_refuses_the_forms` and
//! `RespendNeedsTheWord`). The respend works only under the operator's
//! word; the word and the cancel are recorded on the link; it is refused by
//! name from a payment this host ever recorded `seen` (a hint on its
//! tracker row, or a `seen` row in the broadcast memory) and from `stale`;
//! from `announced` it needs the phantom check and the word, from `built`
//! the word alone. Every service is `MockWalletServices` (`world.rs`'s
//! `status_answer`) and every chain tracker `TestChainTracker`: no network.

use bsv_wallet_toolbox::BroadcastStatus;

use crate::world::{coin_state, fixture, headed, status_source, words, Fixture};
use crate::SAID_AT;

/// The broadcast memory's table, when the store has one.
async fn memory_rows(f: &Fixture) -> i64 {
    let s = f.wallet.storage();
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='broadcast_seen'",
    )
    .fetch_one(s.pool())
    .await
    .unwrap();
    if exists == 0 {
        return 0;
    }
    sqlx::query_scalar("SELECT COUNT(*) FROM broadcast_seen")
        .fetch_one(s.pool())
        .await
        .unwrap()
}

/// What a refused respend must leave as it found: no replacement row, no
/// link, the phantom's words and history, its input's lock.
struct Unmoved {
    transactions: i64,
    history: String,
    words: (String, String),
}

async fn unmoved(f: &Fixture) -> Unmoved {
    let s = f.wallet.storage();
    Unmoved {
        transactions: sqlx::query_scalar("SELECT COUNT(*) FROM transactions")
            .fetch_one(s.pool())
            .await
            .unwrap(),
        history: sqlx::query_scalar("SELECT history FROM proven_tx_reqs WHERE txid=?")
            .bind(&f.phantom)
            .fetch_one(s.pool())
            .await
            .unwrap(),
        words: words(f).await,
    }
}

async fn assert_unmoved(f: &Fixture, before: &Unmoved) {
    let after = unmoved(f).await;
    assert_eq!(
        after.transactions, before.transactions,
        "no replacement row"
    );
    assert_eq!(after.history, before.history, "no competitor queued");
    assert_eq!(after.words, before.words, "the phantom's words stand");
    assert_eq!(coin_state(f, f.coin).await, (false, Some(f.phantom_row)));
    let links: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='respend_links'",
    )
    .fetch_one(f.wallet.storage().pool())
    .await
    .unwrap();
    if links == 1 {
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM respend_links")
            .fetch_one(f.wallet.storage().pool())
            .await
            .unwrap();
        assert_eq!(rows, 0, "no link written");
    }
}

/// The phantom's tracker row as the pass would have stored it: `word`,
/// with `hints` (the crate's stored form, oldest first).
async fn tracker_row(f: &Fixture, word: &str, hints: &str) {
    let s = f.wallet.storage();
    // The tracker's tables, made as every read of them makes them.
    bsv_wallet_cli::tracker_host::stored_word(s, &f.phantom)
        .await
        .unwrap();
    sqlx::query(
        "INSERT OR REPLACE INTO tracker_states (txid, built, hints, word) VALUES (?, 1, ?, ?)",
    )
    .bind(&f.phantom)
    .bind(hints)
    .bind(word)
    .execute(s.writer())
    .await
    .unwrap();
}

const ACCEPTED: &str = r#"{"source":"arcade","status":"accepted","observed":1700000000}"#;
const SEEN: &str = r#"{"source":"arcade","status":"seen","observed":1700000060}"#;

/// The link the respend wrote: `(kind, word_at, said_at)`.
async fn record(f: &Fixture, replacement: &str) -> (String, Option<String>, Option<i64>) {
    sqlx::query_as("SELECT l.kind,l.word_at,l.said_at FROM respend_links l JOIN transactions t ON t.transaction_id=l.replacement_id WHERE t.txid=?")
        .bind(replacement)
        .fetch_one(f.wallet.storage().pool())
        .await
        .unwrap()
}

/// T1: a respend with no word is refused by name, and nothing moves: no
/// service is asked, nothing is built, posted or written.
#[tokio::test]
#[ignore = "red at the base: the respend asks no word, so it builds and posts"]
async fn a_respend_with_no_word_is_refused_by_name_and_nothing_moves() {
    let f = fixture().await;
    let absent = status_source(&f.phantom, "unknown", BroadcastStatus::Unknown);
    headed(&absent, &f.funding);
    let before = unmoved(&f).await;
    let err = crate::respend_without_the_word(
        f.wallet.storage(),
        &absent,
        &f.root,
        &f.phantom,
        &["mock"],
    )
    .await
    .expect_err("no word, no cancel");
    let text = err.to_string();
    println!("no word: {text}");
    assert!(text.contains("--cancel"), "{text}");
    assert!(text.contains("back to itself"), "{text}");
    assert_eq!(absent.total_calls(), 0, "no service asked");
    assert_unmoved(&f, &before).await;
}

/// T2: a payment this host once recorded `seen` is refused though every
/// status source is silent now: (a) a `seen` hint on its tracker row, the
/// row's word `seen` and, a row whose word lags its hints, `announced`;
/// (b) a `seen` row in the broadcast memory, by the network's marker and
/// by a broadcaster.
#[tokio::test]
#[ignore = "red at the base: the respend asks the sources alone, which are silent, so it posts"]
async fn a_payment_once_recorded_seen_is_refused_though_the_sources_are_silent() {
    let hinted = format!("[{ACCEPTED},{SEEN}]");
    for (word, hints, memory) in [
        ("seen", hinted.as_str(), None),
        ("announced", hinted.as_str(), None),
        (
            "announced",
            "[]",
            Some(bsv_wallet_toolbox::BROADCAST_PROVIDER_NETWORK),
        ),
        ("announced", "[]", Some("mock")),
    ] {
        let f = fixture().await;
        tracker_row(&f, word, hints).await;
        if let Some(provider) = memory {
            f.wallet
                .storage()
                .record_broadcast_status(
                    &f.phantom,
                    provider,
                    bsv_wallet_toolbox::BROADCAST_STATUS_SEEN,
                )
                .await
                .unwrap();
        }
        let absent = status_source(&f.phantom, "unknown", BroadcastStatus::Unknown);
        headed(&absent, &f.funding);
        let before = unmoved(&f).await;
        let err =
            crate::build_and_post(f.wallet.storage(), &absent, &f.root, &f.phantom, &["mock"])
                .await
                .expect_err("seen once: no cancel");
        let text = err.to_string();
        println!("{word} {hints} {memory:?}: {text}");
        assert!(text.contains("seen"), "{text}");
        assert!(text.contains("not yet"), "{text}");
        assert_eq!(absent.call_count("post_beef"), 0);
        assert_unmoved(&f, &before).await;
    }
}

/// T3: from `stale` the cancel is refused by name.
#[tokio::test]
#[ignore = "red at the base: the respend reads no tracker word, so it posts from stale"]
async fn a_stale_payment_is_refused() {
    let f = fixture().await;
    tracker_row(&f, "stale", &format!("[{ACCEPTED}]")).await;
    let absent = status_source(&f.phantom, "unknown", BroadcastStatus::Unknown);
    headed(&absent, &f.funding);
    let before = unmoved(&f).await;
    let err = crate::build_and_post(f.wallet.storage(), &absent, &f.root, &f.phantom, &["mock"])
        .await
        .expect_err("stale: no cancel");
    let text = err.to_string();
    println!("stale: {text}");
    assert!(text.contains("stale"), "{text}");
    assert_eq!(absent.call_count("post_beef"), 0);
    assert_unmoved(&f, &before).await;
}

/// T4: with the word from `announced`, the phantom check passing, the
/// cancel posts through today's road and the link records the word.
#[tokio::test]
#[ignore = "red at the base: the link has no kind, word_at or said_at column"]
async fn with_the_word_from_announced_the_cancel_posts_and_is_recorded() {
    let f = fixture().await;
    tracker_row(&f, "announced", &format!("[{ACCEPTED}]")).await;
    let absent = status_source(&f.phantom, "unknown", BroadcastStatus::Unknown);
    headed(&absent, &f.funding);
    let replacement =
        crate::build_and_post(f.wallet.storage(), &absent, &f.root, &f.phantom, &["mock"])
            .await
            .expect("the word and the phantom check: the cancel posts");
    assert_eq!(absent.call_count("post_beef"), 1);
    assert!(
        absent.call_count("get_status_for_txids") > 0,
        "the phantom check asked the sources"
    );
    let row = record(&f, &replacement).await;
    println!("announced: {row:?}");
    assert_eq!(
        row,
        ("cancel".into(), Some("announced".into()), Some(SAID_AT))
    );
}

/// T5: with the word from `built` (no broadcaster took it), the cancel
/// posts on the word alone and the link records `built`.
#[tokio::test]
#[ignore = "red at the base: a payment no broadcaster took is refused"]
async fn with_the_word_from_built_the_cancel_posts_and_is_recorded() {
    let f = fixture().await;
    let s = f.wallet.storage();
    // No broadcaster took it: the request is still sending, its history
    // holds no post, the memory nothing, its tracker row `built`.
    sqlx::query("UPDATE proven_tx_reqs SET status='sending',history='{}' WHERE txid=?")
        .bind(&f.phantom)
        .execute(s.writer())
        .await
        .unwrap();
    sqlx::query("UPDATE transactions SET status='sending' WHERE txid=?")
        .bind(&f.phantom)
        .execute(s.writer())
        .await
        .unwrap();
    if memory_rows(&f).await > 0 {
        sqlx::query("DELETE FROM broadcast_seen WHERE txid=?")
            .bind(&f.phantom)
            .execute(s.writer())
            .await
            .unwrap();
    }
    tracker_row(&f, "built", "[]").await;
    assert!(
        !bsv_wallet_cli::retire_guard::broadcaster_took(s.pool(), &f.phantom)
            .await
            .unwrap()
    );
    let absent = status_source(&f.phantom, "unknown", BroadcastStatus::Unknown);
    headed(&absent, &f.funding);
    let replacement = crate::build_and_post(s, &absent, &f.root, &f.phantom, &["mock"])
        .await
        .expect("the word alone from built: the cancel posts");
    assert_eq!(absent.call_count("post_beef"), 1);
    let row = record(&f, &replacement).await;
    println!("built: {row:?}");
    assert_eq!(row, ("cancel".into(), Some("built".into()), Some(SAID_AT)));
}

/// The base's own statement for the table, verbatim (`schema`,
/// `src/respend.rs`, beta `11ff2e75`).
pub(crate) const BASE_TABLE: &str = "CREATE TABLE IF NOT EXISTS respend_links (phantom_id INTEGER PRIMARY KEY REFERENCES transactions(transaction_id), replacement_id INTEGER NOT NULL UNIQUE REFERENCES transactions(transaction_id), settled INTEGER NOT NULL DEFAULT 0)";

/// Make the store's `respend_links` the base's: the table as the base made
/// it, its rows as the base wrote them (its three columns).
async fn as_the_base_made_it(f: &Fixture) {
    let s = f.wallet.storage();
    for sql in [
        "ALTER TABLE respend_links RENAME TO respend_links_later",
        BASE_TABLE,
        "INSERT INTO respend_links (phantom_id,replacement_id,settled) SELECT phantom_id,replacement_id,settled FROM respend_links_later",
        "DROP TABLE respend_links_later",
    ] {
        sqlx::query(sql).execute(s.writer()).await.unwrap();
    }
}

/// T6: a store whose `respend_links` the base made gains the three
/// columns once, at the place the table is made; its old row reads
/// `cancel` with no word; the module's later reads of it (the inputs it
/// reserves, the settle on proof) answer as at the base.
#[tokio::test]
#[ignore = "red at the base: the link has no kind, word_at or said_at column"]
async fn a_table_the_base_made_gains_the_columns_and_its_row_reads_as_before() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let absent = status_source(&f.phantom, "unknown", BroadcastStatus::Unknown);
    headed(&absent, &f.funding);
    let replacement = crate::build_and_post(s, &absent, &f.root, &f.phantom, &["mock"])
        .await
        .expect("the respend posts");
    as_the_base_made_it(&f).await;
    // The place the table is made: a second respend of the phantom reaches
    // it and is refused, its replacement tracked. Twice: the widening is
    // made once.
    for _ in 0..2 {
        let err = crate::build_and_post(s, &absent, &f.root, &f.phantom, &["mock"])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("already tracked"), "{err}");
    }
    let row = record(&f, &replacement).await;
    println!("the base's row: {row:?}");
    assert_eq!(row, ("cancel".into(), None, None));
    // The pending list: the replacement's inputs stay reserved to the
    // phantom.
    bsv_wallet_cli::spend_guard::run(s).await.unwrap();
    assert_eq!(coin_state(&f, f.coin).await, (false, Some(f.phantom_row)));
    // The settle on proof moves the input to the replacement.
    let (replacement_row, services) = crate::lost_bound::settle_ready(&f, &replacement).await;
    bsv_wallet_cli::respend::settle_proven(s, services.as_ref())
        .await
        .unwrap();
    assert_eq!(coin_state(&f, f.coin).await, (false, Some(replacement_row)));
    let settled: i64 =
        sqlx::query_scalar("SELECT settled FROM respend_links WHERE replacement_id=?")
            .bind(replacement_row)
            .fetch_one(s.pool())
            .await
            .unwrap();
    assert_eq!(settled, 1);
}
