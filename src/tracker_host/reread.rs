//! Which mined rows a pass reads again (#799, #809): as many as the
//! replacement is deep, not as many as the wallet has.
//!
//! A mined row keeps the hash of the header its proof was checked against, and
//! a header fixes every header below it. Every pass that has a tip looks, with
//! the chain-event feed or without it: the feed's page is pulled and its events
//! delivered before the tick, so for a block the tick still finds replaced no
//! event is coming now, and one that comes later finds its rows moved
//! ([`super::TrackedRow::is_off`]).
//!
//! **What the ring vouches for.** Every mined row is in the chain of the
//! ring's last tip, but for those at the heights recorded as unvouched
//! ([`store::unvouched`]): the one writer of a row's word records the height of
//! each row that turns `mined`, whoever turned it, since its block is of
//! whatever chain was read at that moment. Such a height is forgotten only in
//! the write that moves the ring to the tip it was compared under.
//!
//! **The walk.** Once a tip of the ring was read as replaced, [`walk`] goes
//! down the heights the mined rows the ring vouches for are at, newest first,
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
//!
//! **The unvouched heights.** Then [`own_headers`] reads our header at each of
//! them, lowest first, a group at a time, and stops after the first group with
//! no answer in it:
//!
//! - **The same hash**: it stands, and the write of the ring vouches for it.
//! - **Another hash**: that block was replaced, and its rows are read again.
//! - **No answer**: the height stays recorded, and is asked first at the next
//!   pass.
//!
//! **What is written.** The ring moves to the tip once the walk is done, and
//! what stands is vouched for in that write, whatever was not answered: a
//! header service that answers ten headers a pass is asked for ten others at
//! the next. Where the walk stopped, or a block at an unvouched height was
//! replaced and others were not answered, nothing is vouched for and the ring
//! stays.

use anyhow::Result;
use bsv_tracker::{Headers, Height};
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use super::{HeaderSnapshot, Ring, ASKED_TOGETHER, HEADER_UNREAD, UNVOUCHED_UNREAD};
use crate::store::unvouched::{self as store, MinedBlock, Unvouched};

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

/// What a pass's look at the ring and at the mined rows' own blocks found.
#[derive(Debug, Default)]
pub(super) struct Look {
    /// Where a ring tip was replaced: the lowest height a replaced block may
    /// be at.
    pub(super) from: Option<Height>,
    /// The heights whose mined rows are read again, each header answered.
    pub(super) replaced: Vec<Height>,
    /// What could not be looked at.
    pub(super) faults: Vec<String>,
    /// The ring to write; none where it stays as stored.
    ring: Option<Ring>,
    /// The unvouched heights whose block stands, with its hash.
    stand: Vec<(Height, String)>,
}

impl Look {
    /// Write the ring, once the rows read again are stored. See the module.
    ///
    /// # Errors
    ///
    /// A failed read or write.
    pub(super) async fn keep(&self, storage: &StorageSqlx) -> Result<()> {
        match &self.ring {
            Some(ring) => super::write_ring(storage, ring, &self.stand, &self.replaced).await,
            None => Ok(()),
        }
    }
}

/// Compare the ring and the unvouched rows with our headers. See the module.
/// Nothing is written.
///
/// # Errors
///
/// A failed read of the store.
pub(super) async fn look<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    snapshot: &mut HeaderSnapshot,
) -> Result<Look> {
    let kept = super::read_ring(storage).await;
    let (replaced, ring) = super::moved_since(services, snapshot, kept.clone()).await;
    let Some(ring) = ring else {
        return Ok(Look::default());
    };
    let unvouched = Unvouched::read(storage.pool()).await?;
    let mut look = Look::default();
    let mut done = true;
    if let Some(replaced) = replaced {
        let walked = walk(storage, services, snapshot, &replaced, &unvouched).await?;
        look.from = Some(walked.from);
        look.replaced = walked.heights;
        if let Some(height) = walked.stopped {
            look.faults.push(format!("{HEADER_UNREAD} {height}"));
            done = false;
        }
    }
    let own = own_headers(storage, services, snapshot, &unvouched).await?;
    if let Some(height) = own.unread {
        look.faults.push(format!("{UNVOUCHED_UNREAD} {height}"));
        done &= own.replaced.is_empty();
    }
    look.replaced.extend(own.replaced);
    look.stand = own.stand;
    // An unmoved ring with nothing to vouch for is not written again.
    let news = ring != kept || !unvouched.is_empty() || !look.replaced.is_empty();
    look.ring = (done && news).then_some(ring);
    Ok(look)
}

/// Our header's hash at `height`; `None`: could not look.
fn ours(snapshot: &HeaderSnapshot, height: Height) -> Option<String> {
    match snapshot.tip() {
        Some((tip, hash)) if tip == height => Some(hash.to_string()),
        Some((tip, _)) if tip > height => Some(snapshot.header_at(height).ok()??.hash),
        _ => None,
    }
}

/// Ask for the headers of `blocks`, in their order, those under the tip alone:
/// the tip's own is known, and none above it is.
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

/// What our headers say of the unvouched heights.
#[derive(Debug, Default)]
struct Own {
    /// Those whose block stands, with its hash.
    stand: Vec<(Height, String)>,
    /// Those whose block was replaced.
    replaced: Vec<Height>,
    /// The lowest one whose header was not answered.
    unread: Option<Height>,
}

/// Read our header at the heights the ring does not vouch for that a mined row
/// is at, [`store::MOST`] of them at most. See the module.
async fn own_headers<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    snapshot: &mut HeaderSnapshot,
    unvouched: &Unvouched,
) -> Result<Own> {
    let mut own = Own::default();
    if unvouched.is_empty() {
        return Ok(own);
    }
    let mut blocks = unvouched.blocks(storage.pool(), &[]).await?;
    blocks.truncate(store::MOST);
    for group in blocks.chunks(ASKED_TOGETHER) {
        ask(services, snapshot, group).await;
        for (height, kept) in group {
            match ours(snapshot, *height) {
                None => own.unread = own.unread.or(Some(*height)),
                Some(hash) if kept.as_ref() == Some(&hash) => own.stand.push((*height, hash)),
                Some(_) => own.replaced.push(*height),
            }
        }
        if own.unread.is_some() {
            break;
        }
    }
    Ok(own)
}

/// What the walk found.
#[derive(Debug, PartialEq, Eq)]
struct Walked {
    /// The lowest height a replaced block may be at; where the walk stopped,
    /// the lowest one read as replaced.
    from: Height,
    /// The heights whose mined rows are read again, each header answered.
    heights: Vec<Height>,
    /// The height whose header was not answered, where the walk stopped.
    stopped: Option<Height>,
}

/// Walk down the mined rows above the last ring tip that stands, but for the
/// `unvouched` ones: they say nothing of the chain the ring was on. The newest
/// is asked for first, so that whatever part of a group is answered is a walk
/// that got as far. See the module.
async fn walk<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    snapshot: &mut HeaderSnapshot,
    ring: &Replacement,
    unvouched: &Unvouched,
) -> Result<Walked> {
    let mut mined = store::mined_blocks_above(storage.pool(), ring.stands).await?;
    mined.retain(|(height, _)| !unvouched.holds(*height));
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
    Ok(Walked {
        from,
        heights,
        stopped,
    })
}
