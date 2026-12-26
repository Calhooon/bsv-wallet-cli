//! What the row of a beaten payment keeps of its competitor (the `beaten`
//! kind of the row's stored verdict): the names it is asked for by, its
//! checked proof, and how often and when next it is asked for.
//! [`crate::competitor_depth`] judges by it; the replay feeds it to the
//! tracker by the crate's own door for a competitor's evidence.

use anyhow::Result;
use bsv_sdk::transaction::MerklePath;
use bsv_tracker::{CheckError, Headers, Height, Proof, Timestamp, TxId, Word};
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::{
    ensure_tables, load_row, look_again, store_row_in, word_label, HeaderSnapshot, StoredVerdict,
    TickOptions, TrackedRow,
};
use crate::store::refusal_hold::beaten::{open_replaced_on, set_verdict, verdict_on};

/// A competitor's proof as the row keeps it. The bytes are kept with the
/// path: the crate measures a competitor by its own bytes, never by a length
/// it is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompetitorProof {
    /// The competitor.
    pub txid: TxId,
    /// Its bytes, in hex.
    pub raw: String,
    /// Its merkle path, in hex.
    pub path: String,
    /// Its block's height.
    pub height: Height,
    /// The hash of our header at that height when the proof was last found to
    /// stand.
    pub header_hash: String,
}

impl CompetitorProof {
    /// The proof for the crate's door, built from the bytes.
    ///
    /// # Errors
    ///
    /// What the crate says of bytes or a path that prove nothing.
    pub fn proof(&self) -> std::result::Result<Proof, CheckError> {
        let bad = |e: String| CheckError::InvalidProof(e);
        let raw = hex::decode(&self.raw).map_err(|e| bad(e.to_string()))?;
        let path = MerklePath::from_hex(&self.path).map_err(|e| bad(e.to_string()))?;
        Proof::new(&raw, path)
    }

    /// Whether `other` proves the same transaction at the same height under
    /// the same root: the hash alone may differ ([`Self::header_hash`]).
    fn same_place(&self, other: &Self) -> bool {
        (&self.txid, self.height, &self.path) == (&other.txid, other.height, &other.path)
    }

    /// Whether `headers` read all the crate's check of a proof needs: our
    /// header at its height, and a tip at that height or above.
    fn looked_at(&self, headers: &HeaderSnapshot) -> bool {
        matches!(headers.header_at(self.height), Ok(Some(_)))
            && headers.tip().is_some_and(|(tip, _)| tip >= self.height)
    }

    /// Whether our header at its height was read and carries its root,
    /// whatever was read of the tip.
    fn carried(&self, headers: &HeaderSnapshot) -> bool {
        let root = self.proof().and_then(|proof| proof.root());
        match (headers.header_at(self.height), root) {
            (Ok(Some(header)), Ok(root)) => header.merkle_root.eq_ignore_ascii_case(&root),
            _ => false,
        }
    }
}

/// What the row keeps of the competitors of a beaten payment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Beaten {
    /// The competitors a chain index named, beside those on the request.
    #[serde(default)]
    pub competitors: Vec<TxId>,
    /// The one whose proof checked, while its block stands.
    #[serde(default)]
    pub proof: Option<CompetitorProof>,
    /// The coins of the payment those a chain index named take, by its word,
    /// while no proof is kept: a proof says it by the bytes.
    #[serde(default)]
    pub taken: Vec<(TxId, i64)>,
    /// The proof's block was found standing past the reach of a
    /// reorganisation ([`crate::competitor_depth::watch`]).
    #[serde(default)]
    pub settled: bool,
    /// How many times it was asked for and answered with no proof.
    #[serde(default)]
    pub asks: u32,
    /// Not looked at before this time.
    #[serde(default)]
    pub next_at: Option<Timestamp>,
}

/// What the row of `txid` keeps of its competitors; empty with no row, or
/// one that keeps nothing of them.
///
/// # Errors
///
/// A failed read, or a row held as stored (its hints do not read).
pub async fn read(storage: &StorageSqlx, txid: &str) -> Result<Beaten> {
    ensure_tables(storage).await?;
    Ok(
        match load_row(storage, txid).await?.and_then(|r| r.verdict) {
            Some(StoredVerdict::Beaten(kept)) => kept,
            _ => Beaten::default(),
        },
    )
}

/// [`read`] on `conn`: what a write that depends on it reads inside its own
/// transaction. The row's hints are not read, so one held as stored answers
/// what it keeps too.
///
/// # Errors
///
/// A failed read.
pub(crate) async fn read_on(conn: &mut SqliteConnection, txid: &str) -> Result<Beaten> {
    let verdict = verdict_on(conn, &txid.to_ascii_lowercase()).await?;
    Ok(
        match verdict.and_then(|stored| serde_json::from_str(&stored).ok()) {
            Some(StoredVerdict::Beaten(kept)) => kept,
            _ => Beaten::default(),
        },
    )
}

/// Keep `kept` on the row of `txid`, a new one when it has none, in place of
/// `was`, what its writer read there; and write the word its replay gives
/// against `headers`: `conflicted` while the competitor's proof checks, else
/// the word of its hints, whose own re-ask then looks for the payment's own
/// proof. A proof kept that `headers` could not look at, its header or a tip at
/// its height or above not read, fails that check and says nothing by it
/// (#785): the word is `conflicted` where our header carries its root, and else
/// left to the row's own write ([`store_row_in`]), which leaves `conflicted`
/// beside it. Our own payment `mined` is written over either. Where the row
/// keeps something else than `was` by now, another writer was here since
/// the read: nothing is written, and the answer is `false`.
///
/// The one place a competitor's proof leaves a row. A write without the proof
/// `was` had opens again, itself, the hold that proof ended, so no order of
/// two writers leaves a hold ended on a proof that is gone; and the re-ask for
/// the payment's own proof starts over.
///
/// # Errors
///
/// A failed read or write, or a row held as stored.
pub async fn keep<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    headers: &mut HeaderSnapshot,
    opts: &TickOptions,
    txid: &str,
    (was, kept): (&Beaten, &Beaten),
    now: Timestamp,
) -> Result<bool> {
    let dropped = was.proof.as_ref().is_some_and(|old| {
        let stays = kept.proof.as_ref().is_some_and(|new| new.same_place(old));
        !stays
    });
    let mut row = match load_row(storage, txid).await? {
        Some(row) => row,
        None => TrackedRow::new(txid),
    };
    row.verdict = Some(StoredVerdict::Beaten(kept.clone()));
    if dropped {
        row.asks = 0;
        row.next_ask_at = None;
    }
    headers.extend(services, row.heights()).await;
    let (state, _) = row.replay(&opts.params(), headers);
    let word = match (state.word(), &kept.proof) {
        (Word::Mined(_), _) | (_, None) => Some(word_label(state.word())),
        (_, Some(proof)) if proof.looked_at(headers) => Some(word_label(state.word())),
        (_, Some(proof)) => proof.carried(headers).then_some("conflicted"),
    };
    let mut tx = storage.write_tx().await?;
    if read_on(&mut tx, txid).await? != *was {
        return Ok(false);
    }
    store_row_in(&mut *tx, &row, &state, now, None).await?;
    // The one write of this verdict, and of its word where it could be judged:
    // [`store_row_in`] leaves stored ones.
    let verdict = serde_json::to_string(&row.verdict)?;
    set_verdict(&mut tx, &row.txid, (&verdict, word)).await?;
    let (at, look_at) = look_again(now)?;
    let opened = dropped && open_replaced_on(&mut tx, txid, at, look_at).await?;
    tx.commit().await?;
    if opened {
        crate::competitor_depth::log_held_again(&[txid.to_string()]);
    }
    Ok(true)
}
