//! Which mined rows a pass reads again (#799, #809): as many as the
//! replacement is deep, not as many as the wallet has. Every pass that has a
//! tip looks, with the chain-event feed or without it.
//!
//! A mined row keeps the hash of the header its proof was checked against, and
//! a header fixes every header below it.
//!
//! **What the ring vouches for.** Every mined row is in the chain of the
//! ring's last tip, but for those at the heights recorded as unvouched
//! ([`store::record_unvouched_on`]): the one writer of a row's word records
//! the height of each row that turns `mined`, whoever turned it, since its
//! block is of whatever chain was read at that moment. A pass that is to write
//! the ring first reads our header at each of them ([`unvouched`]):
//!
//! - **The same hash**: it stands, and the write of the ring vouches for it.
//! - **Another hash**: that block was replaced, and its rows are read again.
//! - **No answer**: could not look. The ring is not written in this pass and
//!   the height stays recorded.
//!
//! **The walk.** Once a tip of the ring was read as replaced, [`walk`] goes
//! down the heights the other mined rows are at, newest first,
//! [`ASKED_TOGETHER`] at most at once, and compares our header at each:
//!
//! - **Another hash**: that block was replaced, and its rows are read again.
//! - **The same hash**: the row was in the old chain and is in this one, so
//!   everything at or below it that the ring vouches for stands, and the walk
//!   ends.
//! - **No answer**, or a height above the tip answered: could not look. The
//!   walk stops for this pass, no row at or below that height is read again,
//!   and the ring stays as stored, so the next pass walks again from the top.
//!
//! The walk asks for the headers at the mined heights above the fork, and at
//! most one group more.

use std::collections::BTreeSet;

use anyhow::Result;
use bsv_tracker::{Headers, Height};
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};
use sqlx::SqliteConnection;

use super::{HeaderSnapshot, ASKED_TOGETHER};
use crate::store::{self, MinedBlock};

/// What the ring of tips says of a replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Replacement {
    /// The lowest ring tip read as replaced.
    pub(super) lowest: Height,
    /// The highest ring tip under `lowest` that stands.
    pub(super) stands: Option<Height>,
    /// The ring tip under `lowest` whose header was not answered.
    pub(super) unread: Option<Height>,
}

/// What a pass saw of the mined rows' own blocks.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    /// The unvouched heights as this pass read them.
    unvouched: BTreeSet<Height>,
    /// Those whose block stands, with its hash.
    stand: Vec<(Height, String)>,
    /// The heights whose rows are read again, each header answered.
    pub(super) replaced: Vec<Height>,
    /// The highest unvouched height whose header was not answered.
    pub(super) unread: Option<Height>,
}

impl Seen {
    /// In the write of the ring: vouch for the heights that stand. A height
    /// whose rows were read as replaced is unvouched for as long as one of
    /// them still reads `mined`.
    pub(super) async fn vouch_on(&self, conn: &mut SqliteConnection) -> Result<()> {
        store::vouch_on(conn, &self.stand, &self.replaced).await
    }
}

/// Our header's hash at `height`; `None`: could not look.
fn ours(snapshot: &HeaderSnapshot, height: Height) -> Option<String> {
    match snapshot.tip() {
        Some((tip, hash)) if tip == height => Some(hash.to_string()),
        Some((tip, _)) if tip > height => Some(snapshot.header_at(height).ok()??.hash),
        _ => None,
    }
}

/// Ask for the headers of `blocks`, those under the tip alone: the tip's own
/// is known, and none above it is.
async fn ask<V: WalletServices + ?Sized>(
    services: &V,
    snapshot: &mut HeaderSnapshot,
    blocks: &[MinedBlock],
) {
    let tip = snapshot.tip().map_or(0, |(height, _)| height);
    let below = blocks.iter().map(|(height, _)| *height);
    snapshot
        .extend(services, below.filter(|height| *height < tip))
        .await;
}

/// Read our header at every height the ring does not vouch for that a mined
/// row is at. See the module.
///
/// # Errors
///
/// A failed read of the store.
pub(super) async fn unvouched<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    snapshot: &mut HeaderSnapshot,
) -> Result<Seen> {
    let mut seen = Seen {
        unvouched: store::unvouched_heights(storage.pool()).await?,
        ..Seen::default()
    };
    if seen.unvouched.is_empty() {
        return Ok(seen);
    }
    let blocks = store::mined_blocks_at(storage.pool(), &seen.unvouched).await?;
    ask(services, snapshot, &blocks).await;
    for (height, kept) in blocks {
        match ours(snapshot, height) {
            None => seen.unread = seen.unread.or(Some(height)),
            Some(hash) if kept.as_ref() == Some(&hash) => seen.stand.push((height, hash)),
            Some(_) => seen.replaced.push(height),
        }
    }
    Ok(seen)
}

/// What the walk found.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Reread {
    /// The lowest height a replaced block may be at; where the walk stopped,
    /// the lowest one read as replaced.
    pub(super) from: Height,
    /// The heights whose mined rows are read again, each header answered.
    pub(super) heights: Vec<Height>,
    /// The height whose header was not answered, where the walk stopped.
    pub(super) stopped: Option<Height>,
}

/// Walk down the mined rows above the last ring tip that stands, but for those
/// `seen` read already: they say nothing of the chain the ring was on. See the
/// module.
///
/// # Errors
///
/// A failed read of the store.
pub(super) async fn walk<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    snapshot: &mut HeaderSnapshot,
    ring: &Replacement,
    seen: &Seen,
) -> Result<Reread> {
    let mut mined = store::mined_blocks_above(storage.pool(), ring.stands).await?;
    mined.retain(|(height, _)| !seen.unvouched.contains(height));
    let mut lowest = ring.lowest;
    let mut heights = Vec::new();
    // The highest block under the lowest replaced one that stands.
    let mut stands = ring.stands;
    let mut stopped = ring.unread;
    'walk: for group in mined.chunks(ASKED_TOGETHER) {
        ask(services, snapshot, group).await;
        for (height, kept) in group {
            let Some(ours) = ours(snapshot, *height) else {
                stopped = Some(*height);
                break 'walk;
            };
            if kept.as_ref() != Some(&ours) {
                heights.push(*height);
                lowest = lowest.min(*height);
            } else if *height < lowest {
                stands = Some(*height);
                stopped = None;
                break 'walk;
            }
        }
    }
    let from = match stopped {
        Some(_) => lowest,
        None => stands.map_or(0, |height| height + 1),
    };
    Ok(Reread {
        from,
        heights,
        stopped,
    })
}
