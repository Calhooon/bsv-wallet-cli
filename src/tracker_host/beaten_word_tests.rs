//! The word this wallet stores for a beaten payment: `conflicted` beside a
//! competitor's kept proof, whatever is read of its block, at the write that
//! keeps it on the payment's row ([`beaten::keep`]); and, while that proof
//! checks under our headers, again at every replay of that stored row. The
//! competitor's block is at a height above zero, as every real one is: under a
//! headers view whose tip answered 0 the replay reads the proof as unavailable
//! (the tip below its height) and gives the hints' word, and the write stores
//! `conflicted` beside the proof all the same (#785). Real SQLite and the toolbox's
//! mock services; nothing reaches the network.

use super::tests::{header, header_with_hash, insert_tx, opts, path_of, wallet_storage};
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
    let mut headers = HeaderSnapshot::take(services, []).await;
    let written = beaten::keep(
        storage,
        services,
        &mut headers,
        &opts(),
        payment,
        (&beaten::Beaten::default(), kept),
        NOW,
    )
    .await
    .unwrap();
    assert!(written);
    stored_word(storage, payment).await.unwrap().unwrap().0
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

/// Every write of the verdict: our header at the proof's height read with its
/// root, read without it or unread; the tip at or above it, below it or
/// unread; the proof kept already, kept first now, never there or let go now;
/// our own payment proven or not. Our payment reads `mined` where its proof
/// checks; elsewhere a proof on the row stands beside `conflicted`, and a row
/// without one reads its hints' word.
#[tokio::test]
async fn a_proof_kept_always_stands_beside_conflicted_and_none_beside_the_hints_word() {
    let mut wrong = Vec::new();
    for block in [Block::Standing, Block::Replaced, Block::Unread] {
        for tip in [Tip::AtOrAbove, Tip::Below, Tip::Unread] {
            for proof in [Kept::Still, Kept::First, Kept::Never, Kept::Dropped] {
                for ours in [Ours::Unproven, Ours::Proven] {
                    let word = word_after(block, tip, proof, ours).await;
                    let right = match (ours, tip, proof) {
                        (Ours::Proven, Tip::AtOrAbove, _) => "mined",
                        (_, _, Kept::Still | Kept::First) => "conflicted",
                        (_, _, Kept::Never | Kept::Dropped) => "built",
                    };
                    if word != right {
                        wrong.push(format!(
                            "{block:?}, tip {tip:?}, {proof:?}, {ours:?}: {word}"
                        ));
                    }
                }
            }
        }
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// The word the row stores after the write of one cell of that table.
async fn word_after(block: Block, tip: Tip, proof: Kept, ours: Ours) -> String {
    let (storage, payment, competitor, services, with) = beaten_payment().await;
    let mut was = beaten::Beaten::default();
    if matches!(proof, Kept::Still | Kept::Dropped) {
        keep(&storage, &services, &payment, &with).await;
        was = with.clone();
    }
    if ours == Ours::Proven {
        prove_ours(&storage, &payment).await;
    }
    let stays = matches!(proof, Kept::Still | Kept::First);
    // Another name beside it, as the sweep's judge adds one.
    let now = beaten::Beaten {
        competitors: vec![fixture_txid(0x32)],
        proof: with.proof.filter(|_| stays),
        ..Default::default()
    };
    let mut headers = headers_of(block, tip, &competitor, &payment).await;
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
    assert_eq!(beaten::read(&storage, &payment).await.unwrap(), now);
    stored_word(&storage, &payment).await.unwrap().unwrap().0
}

/// Our payment leaves `mined` beside a kept proof with no hold on record, and
/// none of its coins ours: a hold is made all the same, listing nothing, so the
/// close step looks at that proof.
#[tokio::test]
async fn a_payment_with_no_hold_and_no_coin_of_ours_is_held_when_it_leaves_mined() {
    let (storage, payment, _, services, kept) = beaten_payment().await;
    crate::store::first_open(&storage).await.unwrap();
    keep(&storage, &services, &payment, &kept).await;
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
