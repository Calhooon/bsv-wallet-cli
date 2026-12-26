//! Which mined rows a pass without the chain-event feed reads again once a
//! tip of its ring was read as replaced (#799): as many as the replacement is
//! deep, not as many as the wallet has.
//!
//! A mined row keeps the hash of the header its proof was checked against, and
//! a header fixes every header below it. So the walk goes down the heights the
//! mined rows are at, newest first, [`ASKED_TOGETHER`] at most at once, and
//! compares our header at each with the hash kept there:
//!
//! - **Another hash**: that block was replaced, and its rows are read again.
//! - **The same hash**, more than [`TIP_RING`](super::TIP_RING) blocks under
//!   the ring's last tip: everything at or below it stands and the walk ends.
//!   Nearer that tip the same hash ends nothing. A pass that could not finish
//!   still proves the wallet's payments, in blocks of the new chain, beside
//!   rows it did not reach on the old one, and the ring says nothing of either
//!   until a walk has ended.
//! - **No answer**, or a height above the tip answered: could not look. The
//!   walk stops for this pass, no row at or below that height is read again,
//!   and the ring stays as stored, so the next pass walks again from the top.
//!
//! It asks for the headers at the mined heights above the fork, and above the
//! reach of that rule where the fork is higher, and at most one group more.

use anyhow::Result;
use bsv_tracker::{Headers, Height};
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use super::header_memory::settled;
use super::{HeaderSnapshot, ASKED_TOGETHER};

/// What the ring of tips says of a replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Replacement {
    /// The lowest ring tip read as replaced.
    pub(super) lowest: Height,
    /// The ring's last tip as stored: every mined row was in its chain when
    /// a pass kept it.
    pub(super) last: Height,
    /// The highest ring tip under `lowest` that stands.
    pub(super) stands: Option<Height>,
    /// The ring tip under `lowest` whose header was not answered.
    pub(super) unread: Option<Height>,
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

/// Walk down the mined rows above the last ring tip that stands. See the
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
) -> Result<Reread> {
    let mined = crate::store::mined_blocks_above(storage.pool(), ring.stands).await?;
    let tip = snapshot.tip().map_or(0, |(height, _)| height);
    let mut lowest = ring.lowest;
    let mut heights = Vec::new();
    // The highest block under the lowest replaced one that stands.
    let mut stands = None;
    let mut stopped = None;
    'walk: for group in mined.chunks(ASKED_TOGETHER) {
        let below_the_tip = group.iter().map(|(height, _)| *height);
        snapshot
            .extend(services, below_the_tip.filter(|height| *height <= tip))
            .await;
        for (height, kept) in group {
            let Ok(Some(ours)) = snapshot.header_at(*height) else {
                stopped = Some(*height);
                break 'walk;
            };
            if kept.as_ref() != Some(&ours.hash) {
                heights.push(*height);
                lowest = lowest.min(*height);
                stands = None;
            } else if *height < lowest {
                stands = stands.or(Some(*height));
                if settled(*height, ring.last) {
                    break 'walk;
                }
            }
        }
    }
    let stands = stands.or(ring.stands);
    if stopped.is_none() && stands.is_none() {
        stopped = ring.unread;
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
