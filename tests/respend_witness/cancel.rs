//! The respend as a recorded cancel (#660, lane H9; the plan's R8 and R10;
//! the stack's `forms_by_word`, `seen_refuses_the_forms` and
//! `RespendNeedsTheWord`). The respend works only under the operator's
//! word; the word and the cancel are recorded on the link; it is refused by
//! name from a payment this host ever recorded `seen` (a hint on its
//! tracker row, or a `seen` row in the broadcast memory) and from `stale`;
//! from `announced` it needs the phantom check and the word; from `built`
//! it is refused by name at this pin. Every service is `MockWalletServices` (`world.rs`'s
//! `status_answer`) and every chain tracker `TestChainTracker`: no network.

use bsv_wallet_toolbox::BroadcastStatus;

use crate::world::{coin_state, fixture, headed, status_source, words, Fixture};
use crate::SAID_AT;

/// Every status source silent: the phantom unknown to each, under the
/// funding block's header.
fn silent(f: &Fixture) -> bsv_wallet_toolbox::services::mock::MockWalletServices {
    let absent = status_source(&f.phantom, "unknown", BroadcastStatus::Unknown);
    headed(&absent, &f.funding);
    absent
}

/// The cancel with every source silent, refused: nothing posted, nothing
/// moved. Its refusal's text.
async fn refused_while_silent(f: &Fixture) -> String {
    let absent = silent(f);
    let before = unmoved(f).await;
    let err = crate::build_and_post(f.wallet.storage(), &absent, &f.root, &f.phantom, &["mock"])
        .await
        .expect_err("refused");
    assert_eq!(absent.call_count("post_beef"), 0);
    assert_unmoved(f, &before).await;
    err.to_string()
}

/// The cancel with every source silent, posted once: the link it wrote,
/// and the services it asked.
async fn posted_while_silent(
    f: &Fixture,
) -> (
    Record,
    bsv_wallet_toolbox::services::mock::MockWalletServices,
) {
    let absent = silent(f);
    let replacement =
        crate::build_and_post(f.wallet.storage(), &absent, &f.root, &f.phantom, &["mock"])
            .await
            .expect("the cancel posts");
    assert_eq!(absent.call_count("post_beef"), 1);
    (record(f, &replacement).await, absent)
}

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
/// with `hints` (the crate's stored form, in the order heard).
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

/// A link as the respend wrote it: `(kind, word_at, said_at)`.
type Record = (String, Option<String>, Option<i64>);

/// The link the respend wrote for `replacement`.
async fn record(f: &Fixture, replacement: &str) -> Record {
    sqlx::query_as("SELECT l.kind,l.word_at,l.said_at FROM respend_links l JOIN transactions t ON t.transaction_id=l.replacement_id WHERE t.txid=?")
        .bind(replacement)
        .fetch_one(f.wallet.storage().pool())
        .await
        .unwrap()
}

/// T1: a respend with no word is refused by name, and nothing moves: no
/// service is asked, nothing is built, posted or written.
#[tokio::test]
async fn a_respend_with_no_word_is_refused_by_name_and_nothing_moves() {
    let f = fixture().await;
    let absent = silent(&f);
    let before = unmoved(&f).await;
    let gate = bsv_wallet_cli::spend_gate::GateOptions::default();
    let (s, root) = (f.wallet.storage(), &f.root);
    let err = bsv_wallet_cli::respend::build_and_post(
        s,
        &absent,
        root,
        &f.phantom,
        &["mock"],
        &gate,
        None,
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
        let text = refused_while_silent(&f).await;
        println!("{word} {hints} {memory:?}: {text}");
        assert!(text.contains("seen"), "{text}");
        assert!(text.contains("not yet"), "{text}");
    }
}

/// T3: from `stale` the cancel is refused by name.
#[tokio::test]
async fn a_stale_payment_is_refused() {
    let f = fixture().await;
    tracker_row(&f, "stale", &format!("[{ACCEPTED}]")).await;
    let text = refused_while_silent(&f).await;
    println!("stale: {text}");
    assert!(text.contains("stale"), "{text}");
}

/// T4: with the word from `announced`, the phantom check passing, the
/// cancel posts through today's road and the link records the word.
#[tokio::test]
async fn with_the_word_from_announced_the_cancel_posts_and_is_recorded() {
    let f = fixture().await;
    tracker_row(&f, "announced", &format!("[{ACCEPTED}]")).await;
    let (row, absent) = posted_while_silent(&f).await;
    assert!(
        absent.call_count("get_status_for_txids") > 0,
        "the phantom check asked the sources"
    );
    println!("announced: {row:?}");
    assert_eq!(
        row,
        ("cancel".into(), Some("announced".into()), Some(SAID_AT))
    );
}

/// The phantom as no broadcaster took it by this host's records: its
/// transaction and request `sending` (the request's word `req`), its
/// request's history `history`, no broadcast-memory row, its tracker row
/// `built` with no hints.
async fn untaken(f: &Fixture, req: &str, history: &str) {
    untaken_unrowed(f, req, history).await;
    tracker_row(f, "built", "[]").await;
    assert!(
        !bsv_wallet_cli::retire_guard::broadcaster_took(f.wallet.storage().pool(), &f.phantom)
            .await
            .unwrap()
    );
}

/// [`untaken`]'s words with no tracker row and no tracker table made.
async fn untaken_unrowed(f: &Fixture, req: &str, history: &str) {
    let s = f.wallet.storage();
    sqlx::query("UPDATE proven_tx_reqs SET status=?,history=? WHERE txid=?")
        .bind(req)
        .bind(history)
        .bind(&f.phantom)
        .execute(s.writer())
        .await
        .unwrap();
    sqlx::query("UPDATE transactions SET status='sending' WHERE txid=?")
        .bind(&f.phantom)
        .execute(s.writer())
        .await
        .unwrap();
    if memory_rows(f).await > 0 {
        sqlx::query("DELETE FROM broadcast_seen WHERE txid=?")
            .bind(&f.phantom)
            .execute(s.writer())
            .await
            .unwrap();
    }
}

/// The cancel from `built`, with the word, refused by name before any
/// service is asked: nothing posted, nothing moved, no link. Its text.
async fn refused_from_built(f: &Fixture) -> String {
    let absent = silent(f);
    let before = unmoved(f).await;
    let err = crate::build_and_post(f.wallet.storage(), &absent, &f.root, &f.phantom, &["mock"])
        .await
        .expect_err("no cancel from built at this pin");
    assert_eq!(absent.call_count("post_beef"), 0, "nothing posted");
    assert_eq!(absent.total_calls(), 0, "no service asked");
    assert_unmoved(f, &before).await;
    let text = err.to_string();
    assert!(text.contains("word is built"), "{text}");
    assert!(text.contains("no broadcaster has answered"), "{text}");
    assert!(text.contains("not built yet"), "{text}");
    assert!(text.contains("bsv-wallet abort-action"), "{text}");
    // The keeper's two sentences (#660): the pointer is for a payment never
    // handed over, and a faulted post is not one.
    assert!(
        text.contains(
            "abort-action is only for an action that was never handed to any broadcaster."
        ),
        "{text}"
    );
    assert!(
        text.contains(
            "A post that ended in a fault may have been received, so the inputs of such a \
             payment are not safe to free."
        ),
        "{text}"
    );
    text
}

/// T5: with the word, from `built` (no broadcaster took it by this host's
/// records, its history empty), the cancel is refused by name: this host
/// cannot yet tell a payment never handed to anyone from one handed and
/// not answered.
#[tokio::test]
async fn with_the_word_from_built_the_cancel_is_refused_by_name() {
    let f = fixture().await;
    untaken(&f, "sending", "{}").await;
    let text = refused_from_built(&f).await;
    println!("built: {text}");
}

/// The store's schema as `sqlite_master` lists it: `(type, name, sql)`.
async fn schema(f: &Fixture) -> Vec<(String, String, Option<String>)> {
    sqlx::query_as("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
        .fetch_all(f.wallet.storage().pool())
        .await
        .unwrap()
}

/// A refused cancel writes no schema (#660): on a store with no tracker
/// tables the payment has no tracker row, so its word is `built` by the
/// host's records, and the refusal leaves `sqlite_master` as it found it.
#[tokio::test]
async fn a_refused_cancel_on_a_store_without_tracker_tables_writes_no_schema() {
    let f = fixture().await;
    untaken_unrowed(&f, "sending", "{}").await;
    let before = schema(&f).await;
    assert!(
        !before
            .iter()
            .any(|(_, name, _)| name.starts_with("tracker_")),
        "the store has no tracker table: {before:?}"
    );
    let text = refused_from_built(&f).await;
    assert_eq!(schema(&f).await, before, "no schema written");
    println!("no tracker tables: {text}");
}

/// The post note the wallet library writes on a request's history after a
/// post every broadcaster answered with a fault (bsv-wallet-toolbox-rs
/// 0.14.0-beta.10 `src/storage/sqlx/process_action.rs:993`,
/// `record_stored_post_words`: `processActionPost` with the per-broadcaster
/// `words`, the four counts and `serviceError`). Each word is the library's
/// `PostBeefResult` as serde writes it (`src/services/traits.rs:912-931`:
/// no `rename_all`, so its key is `txid_results`).
fn faulted_post_note(req: &str) -> String {
    serde_json::json!({"notes": [{
        "what": "processActionPost",
        "when": "2026-11-29T00:00:00+00:00",
        "reqStatus": req,
        "attempts": 1,
        "words": [
            {"name": "arcade", "status": "error", "txid_results": [], "error": "timeout", "notes": []},
            {"name": "bitails", "status": "error", "txid_results": [], "error": "503 Service Unavailable", "notes": []},
            {"name": "whatsonchain", "status": "error", "txid_results": [], "error": "429 Too Many Requests", "notes": []}
        ],
        "successCount": 0,
        "doubleSpendCount": 0,
        "statusErrorCount": 0,
        "serviceErrorCount": 3,
        "serviceError": "no broadcaster answered"
    }]})
    .to_string()
}

/// The reader's state: a payment posted that met only faults (its request
/// `sending` or `unsent`, its history the post note with service errors and
/// no success). Its bytes may have reached a broadcaster all the same; the
/// cancel is refused as from `built`.
#[tokio::test]
async fn a_payment_posted_into_faults_alone_is_refused_as_built() {
    for req in ["sending", "unsent"] {
        let f = fixture().await;
        untaken(&f, req, &faulted_post_note(req)).await;
        let text = refused_from_built(&f).await;
        println!("{req}, faults alone: {text}");
    }
}

const STALE_BLOCK: &str = r#"{"source":"arcade","status":"stale_block","observed":1700000120}"#;

/// A stale-block hint says the network held the payment (a broadcaster
/// saw it mined in a block): a row whose only hint it is reads as seen, at
/// `announced` and at `built`.
#[tokio::test]
async fn a_stale_block_hint_is_a_sighting() {
    for word in ["announced", "built"] {
        let f = fixture().await;
        tracker_row(&f, word, &format!("[{STALE_BLOCK}]")).await;
        let text = refused_while_silent(&f).await;
        println!("{word}, a stale-block hint: {text}");
        assert!(text.contains("seen by the network"), "{text}");
        assert!(text.contains("arcade, on its tracker row"), "{text}");
    }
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
async fn a_table_the_base_made_gains_the_columns_and_its_row_reads_as_before() {
    let f = fixture().await;
    let s = f.wallet.storage();
    let absent = silent(&f);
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
    let reserved = coin_state(&f, f.coin).await;
    assert!(
        !reserved.0 && reserved.1 == Some(f.phantom_row),
        "{reserved:?}"
    );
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
