//! `repair-chain`'s branches (#682). The header service of every test is
//! the toolbox's `MockWalletServices` (its `get_header_for_height` answers
//! the headers a test sets, by height, and 80 zero bytes at any other:
//! `bsv-wallet-toolbox-rs` 0.14.0-beta.10 `src/services/mock.rs`,
//! `set_header_for_height` and `get_header_for_height`), through the
//! test-only [`HeaderSource`] impl below, its block 0 the genesis header a
//! test names ([`serving`]); the one production client is aimed at a closed
//! loopback port ([`CLOSED`]) with the process sealed ([`seal_network`]),
//! so no test reaches any service (#637). The service's chain and the
//! samples are `service_tests.rs`'s.

use super::*;
/// A closed loopback port (`src/test_support/seal.rs`).
const CLOSED: &str = "http://127.0.0.1:9";
use crate::test_support::{seal_network, temp_db};
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::services::{BlockHeader, WalletServices};
use bsv_wallet_toolbox::storage::sqlx::StorageSqlxOptions;
use serde_json::json;

impl HeaderSource for MockWalletServices {
    async fn header_at(&self, height: u32) -> Result<Vec<u8>> {
        Ok(WalletServices::get_header_for_height(self, height).await?)
    }
}

/// A testnet proof height, and the roots used below.
pub(super) const H1: u32 = 1_600_000;
pub(super) const H2: u32 = 1_600_010;
pub(super) const H3: u32 = 1_600_020;

/// The published genesis headers (80 bytes each, hex): mainnet's block 0
/// and testnet's (testnet3's).
pub(crate) const MAIN_GENESIS_HEADER: &str = "0100000000000000000000000000000000000000000000000000000000000000000000003ba3edfd7a7b12b27ac72c3e67768f617fc81bc3888a51323a9fb8aa4b1e5e4a29ab5f49ffff001d1dac2b7c";
pub(crate) const TEST_GENESIS_HEADER: &str = "0100000000000000000000000000000000000000000000000000000000000000000000003ba3edfd7a7b12b27ac72c3e67768f617fc81bc3888a51323a9fb8aa4b1e5e4adae5494dffff001d1aa4ae18";

/// Which block 0 a mock header service serves: a chain's genesis, or a
/// header that is neither's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Block0 {
    Main,
    Test,
    Neither,
}

/// The block 0 a mock serves for `block0`: the genesis header's fields
/// (the published header's, which `genesis_headers_are_the_published_ones`
/// pins byte for byte), or a header of another time.
pub(crate) fn block0(block0: Block0) -> BlockHeader {
    let (time, nonce) = match block0 {
        Block0::Main => (1_231_006_505, 2_083_236_893),
        Block0::Test => (1_296_688_602, 414_098_458),
        Block0::Neither => (1_700_000_000, 0),
    };
    BlockHeader {
        version: 1,
        previous_hash: "00".repeat(32),
        merkle_root: "4a5e1e4baab89f3a32518a88c31bc87f618f76673e2cc77ab2127b7afdeda33b".to_string(),
        time,
        bits: 0x1d00_ffff,
        nonce,
        hash: String::new(),
        height: 0,
    }
}

/// A mock header service whose block 0 is `chain`'s and which answers
/// `roots` at their heights.
pub(crate) fn serving(chain: Block0, roots: &[(u32, String)]) -> MockWalletServices {
    let headers = MockWalletServices::new();
    headers.set_header_for_height(block0(chain));
    for (h, r) in roots {
        headers.set_header_for_height(header(*h, r));
    }
    headers
}

/// A testnet configuration over `db`, every service a closed loopback
/// port (no test here calls `run`; `open_unasked` reads its options).
pub(super) fn config_for(db: &str) -> Config {
    seal_network();
    let flags = crate::config::Flags {
        db: db.to_string(),
        testnet: true,
        ..crate::config::Flags::default()
    };
    let vars = [("CHAINTRACKS_URL", CLOSED), ("ARC_URL", CLOSED)]
        .map(|(k, v)| (k.to_string(), v.to_string()));
    Config::from_vars(&flags, vars).expect("the configuration reads")
}

pub(super) fn root(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

/// The header a mock header service answers at `height`, carrying `root`.
pub(crate) fn header(height: u32, root: &str) -> BlockHeader {
    BlockHeader {
        merkle_root: root.to_string(),
        height,
        ..BlockHeader::default()
    }
}

/// One stored proof (`txid`, `height`, `root`), written as the toolbox's
/// proof funnel writes the columns the evidence reads.
pub(crate) async fn insert_proof(pool: &sqlx::SqlitePool, txid: &str, height: u32, root: &str) {
    sqlx::query(
        "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, raw_tx) \
         VALUES (?, ?, 0, ?, ?, X'00', X'00')",
    )
    .bind(txid)
    .bind(i64::from(height))
    .bind("ee".repeat(32))
    .bind(root)
    .execute(pool)
    .await
    .unwrap();
}

/// The repair on testnet over `storage`, as `run` drives it.
pub(super) async fn on_testnet<H: HeaderSource>(
    storage: &StorageSqlx,
    db: &str,
    headers: Option<&H>,
    execute: bool,
    unchecked: bool,
) -> Report {
    repair(storage, db, Chain::Test, headers, execute, unchecked)
        .await
        .unwrap()
}

/// A store whose settings row holds `raw` (the legacy `mainnet`, or a
/// word), with one proof per `(height, root)`; opened as `repair-chain`
/// opens it (made available, its word not asked).
pub(super) async fn store(db: &str, raw: &str, proofs: &[(u32, String)]) -> StorageSqlx {
    let storage = StorageSqlx::open_with_options(db, StorageSqlxOptions::default())
        .await
        .unwrap();
    storage
        .migrate("repair-chain", &("02".to_string() + &"ab".repeat(32)))
        .await
        .unwrap();
    let pool = sqlx::SqlitePool::connect(&format!("sqlite:{db}"))
        .await
        .unwrap();
    sqlx::query("UPDATE settings SET chain = ?")
        .bind(raw)
        .execute(&pool)
        .await
        .unwrap();
    for (n, (height, root)) in proofs.iter().enumerate() {
        insert_proof(&pool, &format!("{:02x}", n + 1).repeat(32), *height, root).await;
    }
    pool.close().await;
    drop(storage);
    let storage = StorageSqlx::open_with_options(db, StorageSqlxOptions::default())
        .await
        .unwrap();
    storage.make_available().await.unwrap();
    storage
}

/// The settings row's word as stored, bytes and all.
pub(super) async fn raw_word(db: &str) -> String {
    let pool = sqlx::SqlitePool::connect(&format!("sqlite:{db}"))
        .await
        .unwrap();
    let word: String = sqlx::query_scalar("SELECT chain FROM settings")
        .fetch_one(&pool)
        .await
        .unwrap();
    pool.close().await;
    word
}

/// The three testnet proofs of the legacy store.
pub(super) fn three() -> Vec<(u32, String)> {
    vec![(H1, root(0x11)), (H2, root(0x22)), (H3, root(0x33))]
}

/// `n` proofs at consecutive heights from [`H1`], each its own root.
pub(super) fn ladder(n: u8) -> Vec<(u32, String)> {
    (0..n).map(|i| (H1 + u32::from(i), root(i + 1))).collect()
}

/// A mock testnet header service answering `roots` at their heights.
pub(super) fn mock(roots: &[(u32, String)]) -> MockWalletServices {
    serving(Block0::Test, roots)
}

/// One run: a fresh store holding `raw` and `proofs`, repaired on testnet
/// with the flags against `headers`.
pub(super) struct Run {
    _dir: tempfile::TempDir,
    pub(super) db: String,
    pub(super) report: Report,
}

impl Run {
    pub(super) async fn of<H: HeaderSource>(
        raw: &str,
        proofs: &[(u32, String)],
        headers: Option<&H>,
        flags: (bool, bool),
    ) -> Self {
        let (dir, db) = temp_db();
        let storage = store(&db, raw, proofs).await;
        let report = on_testnet(&storage, &db, headers, flags.0, flags.1).await;
        Self {
            _dir: dir,
            db,
            report,
        }
    }

    pub(super) fn evidence(&self) -> &Evidence {
        self.report.evidence.as_ref().unwrap()
    }

    pub(super) async fn word(&self) -> String {
        raw_word(&self.db).await
    }

    /// Each proof's answer, as read.
    pub(super) fn answers(&self) -> Vec<&str> {
        self.evidence().proofs.iter().map(|p| p.answer).collect()
    }

    /// Each proof's height, as read.
    pub(super) fn heights(&self) -> Vec<u32> {
        self.evidence().proofs.iter().map(|p| p.height).collect()
    }

    /// The report as `--json` prints it.
    pub(super) fn json(&self) -> serde_json::Value {
        serde_json::to_value(&self.report).unwrap()
    }

    /// The printed lines, joined.
    pub(super) fn printed(&self) -> String {
        lines(&self.report).join("\n")
    }

    /// `bsv-wallet --testnet --db <db> <rest>`: the run's store is a
    /// temporary path of no shell character, so it is written bare.
    pub(super) fn command(&self, rest: &str) -> String {
        format!("bsv-wallet --testnet --db {} {rest}", self.db)
    }
}

/// The one line every dry run and write prints of a running daemon.
pub(super) const DAEMON_LINE: &str = "A daemon running on this store keeps the chain word it \
     read at its start: stop it before --execute and start it after.";

/// The dry run (the default) writes nothing and says what `--execute`
/// would write, as a command to follow to the letter; the legacy
/// `mainnet` reads `main`. Block 0 is read before the three proofs.
#[tokio::test]
async fn the_dry_run_writes_nothing_and_says_what_execute_would_write() {
    let headers = mock(&three());
    let run = Run::of("mainnet", &three(), Some(&headers), (false, false)).await;
    assert_eq!(
        (run.report.stored.as_str(), run.report.target),
        ("main", "test")
    );
    assert_eq!(run.report.outcome, Outcome::WouldWrite);
    assert!(!run.report.applied);
    assert_eq!(run.evidence().verdict, Verdict::Agrees);
    assert_eq!(headers.call_count("get_header_for_height"), 4);
    assert_eq!(run.word().await, "mainnet", "nothing written");
    let printed = lines(&run.report);
    let execute = run.command("repair-chain --execute");
    assert_eq!(
        printed[printed.len() - 2..],
        [
            DAEMON_LINE.to_string(),
            format!("Dry run (no write). Re-run as `{execute}` to write the chain word test."),
        ]
    );
    assert!(
        printed.iter().any(|l| l == "Evidence: agrees"),
        "{printed:?}"
    );
}

/// `agrees` with `--execute`: the word written once, `test`; the store
/// then passes the chain word's check on testnet and no longer on mainnet.
#[tokio::test]
async fn agreeing_evidence_with_execute_writes_the_word() {
    let run = Run::of("mainnet", &three(), Some(&mock(&three())), (true, false)).await;
    assert_eq!(run.report.outcome, Outcome::Written);
    assert!(run.report.applied);
    assert_eq!(run.report.refusal, None);
    assert_eq!(run.word().await, "test");
    let printed = lines(&run.report);
    assert!(printed.contains(&"  chain word written: main -> test".to_string()));
    assert!(printed.contains(&DAEMON_LINE.to_string()), "{printed:?}");
    let again = open_unasked(&config_for(&run.db), &run.db).await.unwrap();
    assert_eq!(
        crate::store::require_chain(&again, &run.db, Chain::Test),
        Ok(())
    );
    assert!(crate::store::require_chain(&again, &run.db, Chain::Main).is_err());
}

/// `none` (no proof): `--execute` alone is refused naming the command with
/// `--unchecked`; with `--unchecked` the word is written and the report
/// says with no evidence and repeats the reason. The dry run says so too.
#[tokio::test]
async fn no_evidence_writes_only_with_unchecked_and_says_so() {
    let headers = mock(&[]);
    for (flags, outcome, word) in [
        ((false, false), Outcome::WouldWriteOnlyUnchecked, "mainnet"),
        ((false, true), Outcome::WouldWrite, "mainnet"),
        ((true, false), Outcome::Refused, "mainnet"),
        ((true, true), Outcome::WrittenUnchecked, "test"),
    ] {
        let run = Run::of("mainnet", &[], Some(&headers), flags).await;
        let refused = format!(
            "repair-chain refused: no evidence (the store holds no proof); `{}` writes the word \
             test with no evidence",
            run.command("repair-chain --execute --unchecked")
        );
        let said = match outcome {
            Outcome::WouldWriteOnlyUnchecked => format!("Dry run (no write). {refused}"),
            Outcome::WouldWrite => format!(
                "Dry run (no write). Re-run as `{}` to write the chain word test with no \
                 evidence (the store holds no proof).",
                run.command("repair-chain --execute --unchecked")
            ),
            Outcome::Refused => "Nothing written.".to_string(),
            _ => "  chain word written: main -> test, with no evidence (--unchecked): the store \
                  holds no proof"
                .to_string(),
        };
        assert_eq!(run.evidence().verdict, Verdict::None);
        assert_eq!(
            run.evidence().reason.as_deref(),
            Some("the store holds no proof")
        );
        assert_eq!(run.report.outcome, outcome, "{flags:?}");
        assert_eq!(run.word().await, word);
        assert!(
            run.printed().ends_with(&said),
            "{flags:?}: {}",
            run.printed()
        );
        if outcome == Outcome::Refused {
            // `run` prints the lines, then exits with the refusal.
            assert_eq!(run.report.refusal.as_deref(), Some(refused.as_str()));
        }
    }
    assert_eq!(
        headers.call_count("get_header_for_height"),
        4,
        "no proof: block 0 alone, once a run"
    );
}

/// The word already right: said, nothing written, nothing asked.
#[tokio::test]
async fn a_word_already_right_writes_and_asks_nothing() {
    let headers = MockWalletServices::new();
    let run = Run::of("test", &three(), Some(&headers), (true, true)).await;
    assert_eq!(run.report.outcome, Outcome::Already);
    assert_eq!(run.report.evidence, None);
    assert!(!run.report.applied);
    assert_eq!(headers.total_calls(), 0);
    assert_eq!(
        lines(&run.report).last().unwrap(),
        "The stored chain word already is test: nothing to write."
    );
}

/// A testnet header service that answers every height but [`H2`], where
/// it faults.
struct Half(MockWalletServices);

impl HeaderSource for Half {
    async fn header_at(&self, height: u32) -> Result<Vec<u8>> {
        if height == H2 {
            bail!("mock: the header service is down");
        }
        self.0.header_at(height).await
    }
}

/// A fault is "could not look", never an answer: one fault beside two
/// proofs on the target's service is `agrees` by those two (a positive is
/// enough), the fault named and not read.
#[tokio::test]
async fn a_fault_beside_proofs_on_the_target_is_not_read_and_not_an_answer() {
    let half = Half(mock(&three()));
    let run = Run::of("mainnet", &three(), Some(&half), (true, false)).await;
    assert_eq!(run.answers(), ["matches", "could not look", "matches"]);
    assert_eq!(run.word().await, "test");
    assert_eq!(
        (run.evidence().verdict, run.report.outcome),
        (Verdict::Agrees, Outcome::Written)
    );
}

/// `--json`'s fields: the same facts, the service's chain and the sample
/// among them.
#[tokio::test]
async fn the_json_report_carries_the_same_facts() {
    let run = Run::of("mainnet", &three(), Some(&mock(&three())), (false, false)).await;
    let proofs = [(3u8, H3), (2, H2), (1, H1)].map(|(n, height)| {
        let r = root(0x11 * n);
        let txid = format!("{n:02x}").repeat(32);
        json!({"txid": txid, "height": height, "stored_root": r, "header_root": r, "answer": "matches", "fault": null})
    });
    assert_eq!(
        run.json(),
        json!({
            "db": run.db,
            "stored": "main",
            "target": "test",
            "evidence": {
                "verdict": "agrees",
                "reason": null,
                "header_service_chain": "test",
                "header_service_reason": null,
                "sample": "the newest 3 stored proofs",
                "proofs": proofs,
            },
            "execute": false,
            "unchecked": false,
            "outcome": "would_write",
            "applied": false,
            "refusal": null,
            "notes": [DAEMON_LINE],
        })
    );
}

/// Only the newest three proofs are read.
#[tokio::test]
async fn the_newest_three_proofs_are_read() {
    let proofs = ladder(5);
    let run = Run::of("mainnet", &proofs, Some(&mock(&proofs)), (false, false)).await;
    assert_eq!(run.heights(), vec![H1 + 4, H1 + 3, H1 + 2]);
}

/// A missing file is refused by name, never created.
#[tokio::test]
async fn a_missing_file_is_refused_and_not_created() {
    let (_dir, db) = temp_db();
    let Err(e) = open_unasked(&config_for(&db), &db).await else {
        panic!("a missing file opened");
    };
    assert_eq!(
        e.to_string(),
        format!("no wallet database at {db}: repair-chain repairs an existing one")
    );
    assert!(!std::path::Path::new(&db).exists());
}

/// The decision table, from the words, the verdict and the flags.
#[test]
fn the_decision_table() {
    use Outcome::*;
    use Verdict::{Agrees, Disagrees};
    let none = Some(Verdict::None);
    for (verdict, execute, unchecked, outcome) in [
        (Some(Agrees), false, false, WouldWrite),
        (Some(Agrees), true, false, Written),
        (Some(Agrees), true, true, Written),
        (none, false, false, WouldWriteOnlyUnchecked),
        (none, true, false, Refused),
        (none, true, true, WrittenUnchecked),
        (Some(Disagrees), false, true, WouldRefuse),
        (Some(Disagrees), true, true, Refused),
    ] {
        assert_eq!(decide("main", "test", verdict, execute, unchecked), outcome);
    }
    assert_eq!(decide("test", "test", None, true, true), Already);
}
