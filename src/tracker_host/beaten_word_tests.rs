//! The word this wallet stores for a beaten payment: `conflicted` beside a
//! competitor's kept proof, whatever is read of its block, at the write that
//! keeps it on the payment's row ([`beaten::keep`]); and, while that proof
//! checks under our headers, again at every replay of that stored row. The
//! competitor's block is at a height above zero, as every real one is: under a
//! headers view whose tip answered 0 the replay reads the proof as unavailable
//! (the tip below its height) and gives the hints' word, and the write stores
//! `conflicted` beside the proof all the same (#785). Real SQLite and the toolbox's
//! mock services; nothing reaches the network.

use super::tests::{
    block_gone, header, header_with_hash, insert_tx, opts, path_of, wallet_storage,
};
use super::*;
use crate::test_support::first_headers::FirstHeaders;
use crate::test_support::{fixture_txid, p2pkh, raw_tx, txid_of};
use bsv_wallet_toolbox::services::mock::MockWalletServices;

/// The competitor's block, above zero and below the tip.
const HEIGHT: Height = 900;
/// A real block is above zero, and so must this one be: at 0 a tip that
/// read 0 would still be at the proof's height, and the test would pass.
const _: () = assert!(HEIGHT > 0);
const NOW: Timestamp = 1_800_000_000;

/// Our payment and the transaction that beat it, both spending one coin:
/// `(payment, competitor, the competitor's bytes)`.
fn rivals() -> (TxId, TxId, Vec<u8>) {
    let theirs = raw_tx(&[(&fixture_txid(0x31), 0)], &[(700, p2pkh([0x42; 20]))]);
    (txid_of(&our_bytes()), txid_of(&theirs), theirs)
}

/// Our payment's bytes.
fn our_bytes() -> Vec<u8> {
    raw_tx(&[(&fixture_txid(0x31), 0)], &[(900, p2pkh([0x41; 20]))])
}

/// Header services whose block at [`HEIGHT`] holds `competitor` alone (its
/// root is that txid), under a tip at `tip`.
fn headers_with(competitor: &str, tip: Height) -> MockWalletServices {
    let services = MockWalletServices::new();
    services.set_header_for_height(header(HEIGHT, competitor, 0));
    services.set_tip_header(header_with_hash(tip, &"0a".repeat(32), 0));
    services
}

/// The competitor's proof as the row keeps it: its bytes, its path at
/// [`HEIGHT`] and our header's hash there.
async fn kept_proof(services: &MockWalletServices, competitor: &str, raw: &[u8]) -> beaten::Beaten {
    let at = HeaderSnapshot::take(services, [HEIGHT]).await;
    let header = at.header_at(HEIGHT).unwrap().expect("our header there");
    beaten::Beaten {
        proof: Some(beaten::CompetitorProof {
            txid: competitor.to_string(),
            raw: hex::encode(raw),
            path: path_of(competitor, HEIGHT),
            height: HEIGHT,
            header_hash: header.hash,
        }),
        ..Default::default()
    }
}

/// Keep `kept` on `payment`'s row over `services`' headers, as the judge of
/// a beaten payment does; the word the row then stores.
async fn keep(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    payment: &str,
    kept: &beaten::Beaten,
) -> String {
    // The judge reads the row before it keeps anything on it, which makes
    // the tracker's tables on a store that has none.
    assert_eq!(
        beaten::read(storage, payment).await.unwrap(),
        beaten::Beaten::default()
    );
    let written = keep_first(storage, services, payment, kept).await;
    assert!(written.unwrap());
    stored_word(storage, payment).await.unwrap().unwrap().0
}

/// The write of `kept` on a row of `payment` that keeps nothing.
async fn keep_first(
    storage: &StorageSqlx,
    services: &MockWalletServices,
    payment: &str,
    kept: &beaten::Beaten,
) -> Result<bool> {
    let mut headers = HeaderSnapshot::take(services, []).await;
    let (none, opts) = (beaten::Beaten::default(), opts());
    let rows = (&none, kept);
    beaten::keep(storage, services, &mut headers, &opts, payment, rows, NOW).await
}

/// The store both tests stand on: our payment, the services whose header at
/// [`HEIGHT`] holds its competitor under a tip above it, and that
/// competitor's proof as a row keeps it. `(store, payment, competitor, the
/// services, the kept proof)`.
async fn beaten_payment() -> (StorageSqlx, TxId, TxId, MockWalletServices, beaten::Beaten) {
    let (payment, competitor, theirs) = rivals();
    let (storage, user) = wallet_storage().await;
    insert_tx(&storage, user, &payment, "failed").await;
    let services = headers_with(&competitor, HEIGHT + 5);
    let kept = kept_proof(&services, &competitor, &theirs).await;
    (storage, payment, competitor, services, kept)
}

/// A payment of ours beaten by a competitor whose kept proof checks: its
/// bytes on the row, its block at a height above zero under our headers.
/// After the keep the stored word reads `conflicted`; the stored row,
/// loaded and replayed against headers read afresh, reads `conflicted` by
/// both of the host's replays; and the row names the competitor it keeps.
#[tokio::test]
async fn a_beaten_payment_stores_conflicted_and_its_stored_row_replays_conflicted() {
    let (storage, payment, competitor, services, kept) = beaten_payment().await;

    assert_eq!(
        keep(&storage, &services, &payment, &kept).await,
        "conflicted"
    );

    // The stored row, read back: it keeps the competitor's bytes and path.
    let row = load_row(&storage, &payment).await.unwrap().unwrap();
    assert_eq!(row.verdict, Some(StoredVerdict::Beaten(kept)));
    assert_eq!(row.heights().collect::<Vec<_>>(), vec![HEIGHT]);

    // Its replay, against headers read afresh at the heights it names.
    let fresh = HeaderSnapshot::take(&services, row.heights()).await;
    let (state, fault) = row.replay(&opts().params(), &fresh);
    assert_eq!(fault, None);
    assert_eq!(word_label(state.word()), "conflicted");
    let Word::Conflicted { competitors } = state.word() else {
        panic!("{:?}", state.word());
    };
    assert_eq!(competitors, &vec![competitor.clone()]);

    // And its replay into a tracker, as a chain event's delivery makes it.
    let mut tracker = Tracker::new(opts().params());
    row.replay_into(&mut tracker, &fresh, &Deactivated::new());
    let word = tracker.get(&payment).map(|state| word_label(state.word()));
    assert_eq!(word, Some("conflicted"));
}

/// The same payment and the same kept proof under headers whose tip reads 0:
/// the crate finds the proof unavailable (the tip is below its block), so the
/// replay's word is the hints', `built`. That says nothing against the proof,
/// whose root our header carries, so the row stores `conflicted` (#785).
#[tokio::test]
async fn under_a_tip_that_reads_zero_the_replay_says_built_and_the_row_stores_conflicted() {
    let (storage, payment, competitor, _, kept) = beaten_payment().await;
    let at_zero = headers_with(&competitor, 0);
    assert_eq!(
        keep(&storage, &at_zero, &payment, &kept).await,
        "conflicted"
    );
    let row = load_row(&storage, &payment).await.unwrap().unwrap();
    let headers = HeaderSnapshot::take(&at_zero, row.heights()).await;
    let (state, _) = row.replay(&opts().params(), &headers);
    assert_eq!(word_label(state.word()), "built");
}

/// What a write reads of our header at the proof's height.
#[derive(Debug, Clone, Copy)]
enum Block {
    /// The header, carrying the proof's root.
    Standing,
    /// Another block's header: the proof's was replaced.
    Replaced,
    /// No answer.
    Unread,
}

/// What it reads of the tip.
#[derive(Debug, Clone, Copy)]
enum Tip {
    AtOrAbove,
    Below,
    Unread,
}

/// What was kept before it of the competitor's proof, and what it keeps.
#[derive(Debug, Clone, Copy)]
enum Kept {
    Still,
    First,
    Never,
    Dropped,
}

/// Our own payment's proof on the row: none, or one in the block above the
/// competitor's, whose header carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ours {
    Unproven,
    Proven,
}

/// Our own payment's block in [`Ours::Proven`].
const OURS_AT: Height = HEIGHT + 1;

/// The row of `payment` as the pass that proved it stores it, its bytes in
/// the store.
async fn prove_ours(storage: &StorageSqlx, payment: &str) {
    ensure_tables(storage).await.unwrap();
    sqlx::query("UPDATE transactions SET raw_tx = ? WHERE txid = ?")
        .bind(our_bytes())
        .bind(payment)
        .write_on(storage)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tracker_states (txid, bump, word, height) VALUES (?1, ?2, 'mined', ?3) \
         ON CONFLICT(txid) DO UPDATE SET bump = ?2, word = 'mined', height = ?3",
    )
    .bind(payment)
    .bind(path_of(payment, OURS_AT))
    .bind(i64::from(OURS_AT))
    .write_on(storage)
    .await
    .unwrap();
}

/// The headers as a write under `block` and `tip` reads them.
async fn headers_of(block: Block, tip: Tip, competitor: &str, payment: &str) -> HeaderSnapshot {
    let services = headers_with(
        competitor,
        match tip {
            Tip::Below => HEIGHT - 1,
            Tip::AtOrAbove | Tip::Unread => HEIGHT + 5,
        },
    );
    services.set_header_for_height(header(OURS_AT, payment, 0));
    if matches!(tip, Tip::Unread) {
        services.set_tip_unavailable();
    }
    if matches!(block, Block::Replaced) {
        services.set_header_for_height(header(HEIGHT, &"0d".repeat(32), 0));
    }
    let unread = matches!(block, Block::Unread).then_some(None);
    HeaderSnapshot::take(
        &FirstHeaders::new(services, HEIGHT, unread),
        [HEIGHT, OURS_AT],
    )
    .await
}

/// The word the row reads before the write: as the writes before it left it, or
/// one an older version left there beside the kept proof.
const PRIOR: [Option<&str>; 4] = [None, Some("stale"), Some("built"), Some("announced")];

/// The hold of the payment on record before the write: none, or one so ended.
const HOLDS: [Option<&str>; 4] = [None, Some("proof"), Some("competitor"), Some("operator")];

/// Every write of the verdict: our header at the proof's height read with its
/// root, read without it or unread; the tip at or above it, below it or
/// unread; the proof kept already, kept first now, never there or let go now;
/// our own payment proven or not; its hold absent or ended by each end; and,
/// beside a proof kept already, the word the row read before it. Our payment
/// reads `mined` where its proof checks; elsewhere a proof on the row stands
/// beside `conflicted`, and a row without one reads its hints' word.
/// And the hold as stored: open wherever a proof is left beside `conflicted`,
/// but for one a competitor or the operator ended, which the write that leaves
/// `mined` alone opens; not touched anywhere else.
#[tokio::test]
async fn a_proof_kept_always_stands_beside_conflicted_and_an_open_hold() {
    let (mut wrong, mut looked) = (Vec::new(), 0);
    for block in [Block::Standing, Block::Replaced, Block::Unread] {
        for tip in [Tip::AtOrAbove, Tip::Below, Tip::Unread] {
            for proof in [Kept::Still, Kept::First, Kept::Never, Kept::Dropped] {
                // Only a proof there already stands beside a word before it.
                let still = matches!(proof, Kept::Still);
                let priors = if still { &PRIOR[..] } else { &PRIOR[..1] };
                for ours in [Ours::Unproven, Ours::Proven] {
                    for ended in HOLDS {
                        for prior in priors {
                            looked += 1;
                            let cell = Cell {
                                block,
                                tip,
                                proof,
                                ours,
                                ended,
                                prior: *prior,
                            };
                            wrong.extend(cell.wrong().await);
                        }
                    }
                }
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
    assert_eq!(looked, 288 + 3 * 72);
}

/// One cell of that table.
#[derive(Debug, Clone, Copy)]
struct Cell {
    block: Block,
    tip: Tip,
    proof: Kept,
    ours: Ours,
    /// What ended the hold on record before the write, of [`HOLDS`].
    ended: Option<&'static str>,
    /// Of [`PRIOR`].
    prior: Option<&'static str>,
}

impl Cell {
    /// What the store reads after the write, where it is not what it must be.
    async fn wrong(self) -> Option<String> {
        let after = after_the_write(self).await;
        let word = match (self.ours, self.tip, self.proof) {
            (Ours::Proven, Tip::AtOrAbove, _) => "mined",
            (_, _, Kept::Still | Kept::First) => "conflicted",
            (_, _, Kept::Never | Kept::Dropped) => "built",
        };
        let before = (self.proof, self.ours, self.prior);
        let left_mined = matches!(before, (Kept::Still, Ours::Proven, None));
        let opened = left_mined || matches!(self.ended, None | Some("proof"));
        let hold = match (word, opened) {
            ("conflicted", true) => Some("open"),
            _ => self.ended,
        };
        let right = (word.to_string(), hold.map(str::to_string));
        (after != right).then(|| format!("{self:?}: {after:?}"))
    }
}

/// `word` on the stored row of `payment`, where it has one.
async fn read_as(storage: &StorageSqlx, payment: &str, word: &str) {
    ensure_tables(storage).await.unwrap();
    sqlx::query("UPDATE tracker_states SET word = ? WHERE txid = ?")
        .bind(word)
        .bind(payment)
        .write_on(storage)
        .await
        .unwrap();
}

/// The hold of `payment` as stored: `open`, what ended it, or none.
async fn stored_hold(storage: &StorageSqlx, payment: &str) -> Option<String> {
    sqlx::query_scalar("SELECT COALESCE(ended_by, 'open') FROM refusal_holds WHERE txid = ?")
        .bind(payment)
        .fetch_optional(storage.pool())
        .await
        .unwrap()
}

/// The word and the hold the store keeps after the write of one cell of that
/// table, the hold before it as `ended` says and the row's word as `prior` does.
async fn after_the_write(cell: Cell) -> (String, Option<String>) {
    let Cell { proof, ours, .. } = cell;
    let (storage, payment, competitor, services, with) = beaten_payment().await;
    crate::store::first_open(&storage).await.unwrap();
    let mut was = beaten::Beaten::default();
    if matches!(proof, Kept::Still | Kept::Dropped) {
        keep(&storage, &services, &payment, &with).await;
        was = beaten::read(&storage, &payment).await.unwrap();
    }
    if ours == Ours::Proven {
        prove_ours(&storage, &payment).await;
    }
    if let Some(prior) = cell.prior {
        read_as(&storage, &payment, prior).await;
    }
    sqlx::query("DELETE FROM refusal_holds")
        .write_on(&storage)
        .await
        .unwrap();
    if let Some(ended) = cell.ended {
        sqlx::query(
            "INSERT INTO refusal_holds (txid, opened_at, road, reason, held_inputs, \
               held_satoshis, ended_at, ended_by) VALUES (?, 1, 'beaten', 'test', 0, 0, 2, ?)",
        )
        .bind(&payment)
        .bind(ended)
        .write_on(&storage)
        .await
        .unwrap();
    }
    let stays = matches!(proof, Kept::Still | Kept::First);
    // Another name beside it, as the sweep's judge adds one.
    let now = beaten::Beaten {
        competitors: vec![fixture_txid(0x32)],
        proof: with.proof.filter(|_| stays),
        ..Default::default()
    };
    let mut headers = headers_of(cell.block, cell.tip, &competitor, &payment).await;
    beaten::read(&storage, &payment).await.unwrap();
    let (opts, rows) = (opts(), (&was, &now));
    let written = beaten::keep(
        &storage,
        &services,
        &mut headers,
        &opts,
        &payment,
        rows,
        NOW,
    );
    assert!(written.await.unwrap());
    let stored = beaten::read(&storage, &payment).await.unwrap();
    // A hold opened by the write is looked at later.
    let next_at = stored.next_at;
    assert_eq!(stored, beaten::Beaten { next_at, ..now });
    let word = stored_word(&storage, &payment).await.unwrap().unwrap().0;
    (word, stored_hold(&storage, &payment).await)
}

/// A write that leaves no competitor's proof beside another word than `mined`
/// reads nothing of the hold's record: with a record no read of it can answer,
/// a plain row and a `mined` one beside a proof are written all the same, and
/// the write that does leave one is the error.
#[tokio::test]
async fn a_row_without_a_kept_proof_is_written_without_a_read_of_the_holds() {
    let (storage, payment, _, services, kept) = beaten_payment().await;
    crate::store::first_open(&storage).await.unwrap();
    for sql in [
        "DROP TABLE refusal_holds",
        "CREATE TABLE refusal_holds (unreadable INTEGER)",
    ] {
        sqlx::query(sql).write_on(&storage).await.unwrap();
    }
    beaten::read(&storage, &payment).await.unwrap();
    let write = |row: TrackedRow| {
        let (storage, services) = (&storage, &services);
        async move {
            let headers = HeaderSnapshot::take(services, row.heights()).await;
            let (state, _) = row.replay(&opts().params(), &headers);
            store_row(storage, &row, &state, NOW, (&opts().params(), &headers)).await
        }
    };
    write(TrackedRow::new(&payment)).await.unwrap();

    let keeps = StoredVerdict::Beaten(kept);
    services.set_header_for_height(header(OURS_AT, &payment, 0));
    prove_ours(&storage, &payment).await;
    let mut row = load_row(&storage, &payment).await.unwrap().unwrap();
    row.verdict = Some(keeps);
    write(row).await.unwrap();
    let word = stored_word(&storage, &payment).await.unwrap().unwrap().0;
    assert_eq!(word, "mined");

    // As stored by now: over an older load, the write above is another task's.
    let mut row = load_row(&storage, &payment).await.unwrap().unwrap();
    row.bump = None;
    let read = write(row).await.unwrap_err();
    assert!(format!("{read:#}").contains("no such column"), "{read:#}");
}

/// Our payment leaves `mined` beside a kept proof with no hold on record, and
/// none of its coins ours: a hold is made all the same, listing nothing, so the
/// close step looks at that proof.
#[tokio::test]
async fn a_payment_with_no_hold_and_no_coin_of_ours_is_held_when_it_leaves_mined() {
    let (storage, payment, _, services, kept) = beaten_payment().await;
    // The proof was kept before the store had the record of the holds.
    keep(&storage, &services, &payment, &kept).await;
    crate::store::first_open(&storage).await.unwrap();
    prove_ours(&storage, &payment).await;
    let pool = storage.pool();
    assert!(!crate::refusal_hold::is_held(pool, &payment).await.unwrap());
    services.set_header_for_height(header(OURS_AT, &"0d".repeat(32), 0));
    let clock = super::tests::FixedClock(NOW);
    let guard = spend_guard(&storage, &services, &clock, &opts(), &payment).await;
    assert_eq!(guard.unwrap(), Ok(false));
    let word = stored_word(&storage, &payment).await.unwrap().unwrap().0;
    assert_eq!(word, "conflicted");
    let open = crate::refusal_hold::open_holds(pool).await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].road.as_str(), open[0].held_inputs), ("beaten", 0));
}

/// Each write that opens the hold beside a kept proof says so once it is
/// committed: the first proof kept, a pass's or a guard's write of the row, and
/// a chain event's. With its commit refused (a constraint the store checks at
/// the commit alone) the write is an error, the hold is not there and no line
/// says it is; the same write committed then logs the one line.
#[tokio::test]
async fn a_hold_opened_by_a_write_that_does_not_commit_is_not_logged() {
    for by in ["keep", "row", "event"] {
        let (storage, payment, _, services, kept) = beaten_payment().await;
        crate::store::first_open(&storage).await.unwrap();
        beaten::read(&storage, &payment).await.unwrap();
        if by != "keep" {
            keep(&storage, &services, &payment, &kept).await;
            prove_ours(&storage, &payment).await;
            let sql = "UPDATE refusal_holds SET ended_at = 1, ended_by = 'proof'";
            sqlx::query(sql).write_on(&storage).await.unwrap();
            services.set_header_for_height(header(OURS_AT, &"0d".repeat(32), 0));
        }
        let (markers, _guard) = crate::test_support::Markers::capture();
        for sql in [
            "CREATE TABLE refused (id INTEGER PRIMARY KEY, \
               missing INTEGER REFERENCES refused(id) DEFERRABLE INITIALLY DEFERRED)",
            "CREATE TRIGGER refuse AFTER UPDATE ON refusal_holds \
             BEGIN INSERT INTO refused (missing) VALUES (99); END",
        ] {
            sqlx::query(sql).write_on(&storage).await.unwrap();
        }
        for committed in [false, true] {
            if committed {
                let sql = "DROP TRIGGER refuse";
                sqlx::query(sql).write_on(&storage).await.unwrap();
            }
            let clock = super::tests::FixedClock(NOW);
            let written = match by {
                "keep" => keep_first(&storage, &services, &payment, &kept)
                    .await
                    .map(drop),
                "row" => spend_guard(&storage, &services, &clock, &opts(), &payment)
                    .await
                    .map(drop),
                _ => {
                    let tip = (HEIGHT + 5, &*"0a".repeat(32));
                    let event = block_gone(OURS_AT, &payment, tip);
                    deliver_chain_event(&storage, &services, &clock, &opts(), 7, event)
                        .await
                        .map(drop)
                }
            };
            match written {
                Ok(()) => assert!(committed, "{by}"),
                Err(e) => assert!(format!("{e:#}").contains("FOREIGN KEY"), "{by}: {e:#}"),
            }
            let open = stored_hold(&storage, &payment).await.as_deref() == Some("open");
            assert_eq!(open, committed, "{by}");
            let lines = markers.named("refusal_held").len();
            assert_eq!(lines, usize::from(committed), "{by}, committed {committed}");
        }
    }
}
