//! The headers one process remembers for the spend gate's reads (#788).
//!
//! A read of the gate ([`super::read_creators`]) asks the header service for
//! the tip, then for one header at each height a candidate's stored proof
//! names. The tip is asked at every read. A header it was answered before is
//! asked again only when it may have been replaced:
//!
//! - **Under the same tip** (its height and its hash) every remembered header
//!   stands: a header fixes every header below it, by hash.
//! - **When the tip moved**, the header at the last tip's height is asked with
//!   the rest. The same hash: nothing at or below it was replaced, so what was
//!   more than [`TIP_RING`] blocks deep under that tip is kept, and what was
//!   not is asked again. Another hash: a block was replaced, nothing
//!   remembered is used, and the read asks for every header. No answer: what
//!   is remembered is not used in this read.
//! - **A height the wallet's own records doubt** is asked at each read and is
//!   not remembered: one at or above an open split, or one whose
//!   transaction's row keeps a chain event.
//!
//! So this memory answers what the header service would, and needs no word
//! from the feed to be right: under `serve`, or after an event another
//! process took, the check is the same. Only an answered header is kept; a
//! fault is that read's own.
//!
//! In memory only, at most [`MOST`] headers, the lowest dropped first; one a
//! process, with its configuration ([`crate::config::Config::headers`]), so
//! the tenants of a `serve-fleet`, who share one chain and one header
//! service, share it, and a command starts with none.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use bsv_tracker::{Header, Headers, Height};
use bsv_wallet_toolbox::WalletServices;

use super::{HeaderSnapshot, TIP_RING};

/// The most headers remembered: about a megabyte.
const MOST: usize = 4096;

/// A tip: its height and its hash.
type Tip = (Height, String);

/// The headers a process remembers, shared by its clones. See the module.
#[derive(Clone, Default)]
pub struct HeaderMemory(Arc<Mutex<Kept>>);

#[derive(Default)]
struct Kept {
    /// The tip every header of `headers` stood under; none before the first.
    under: Option<Tip>,
    headers: BTreeMap<Height, Header>,
}

impl std::fmt::Debug for HeaderMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HeaderMemory({} headers)", self.kept().headers.len())
    }
}

/// Is the block at `height` settled under a tip at `tip`: out of the reach a
/// reorganisation is looked for in?
fn settled(height: Height, tip: Height) -> bool {
    (u64::from(tip) + 1).saturating_sub(u64::from(height)) > TIP_RING as u64
}

/// One read of the headers, before the open splits are known
/// ([`HeaderRead::judged`]).
pub(super) struct HeaderRead<'a> {
    memory: &'a HeaderMemory,
    snapshot: HeaderSnapshot,
    /// The tip the memory stood under when this read began.
    began_under: Option<Tip>,
    /// The heights answered from the memory.
    recalled: BTreeSet<Height>,
    /// The heights asked for, but for those the rows doubt.
    asked: BTreeSet<Height>,
    /// Whether what was remembered still stands; `None`: could not look.
    stands: Option<bool>,
}

impl HeaderMemory {
    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tip, then the headers at `heights`: the remembered ones that
    /// stand, the rest asked for together. A height of `doubted` is asked for
    /// whatever is remembered.
    pub(super) async fn read<V: WalletServices + ?Sized>(
        &self,
        services: &V,
        heights: BTreeSet<Height>,
        doubted: &BTreeSet<Height>,
    ) -> HeaderRead<'_> {
        let mut snapshot = HeaderSnapshot::take(services, []).await;
        let tip = snapshot
            .tip()
            .map(|(height, hash)| (height, hash.to_string()));
        let (began_under, found) = self.recall(tip.as_ref(), &heights, doubted);
        let moved = began_under.is_some() && began_under != tip;
        let last = began_under
            .as_ref()
            .filter(|_| moved && !heights.is_empty())
            // At a tip no higher the last one is replaced, or this answer is
            // behind it: nothing to ask.
            .filter(|(last, _)| tip.as_ref().is_some_and(|(now, _)| now > last));
        let ask = heights
            .iter()
            .filter(|height| !found.contains_key(height))
            .copied()
            .chain(last.map(|(height, _)| *height));
        snapshot.extend(services, ask).await;
        let stands = match (&began_under, &tip) {
            (_, None) => None,
            (None, Some(_)) => Some(true),
            (Some(_), Some(_)) if !moved => Some(true),
            (Some((height, _)), Some((now, _))) if height == now => Some(false),
            (Some((height, hash)), Some(_)) if last.is_some() => snapshot
                .header_at(*height)
                .ok()
                .flatten()
                .map(|header| header.hash == *hash),
            _ => None,
        };
        let mut recalled = BTreeSet::new();
        if stands == Some(true) {
            recalled.extend(found.keys().copied());
            let found = found
                .into_iter()
                .map(|(height, header)| (height, Ok(header)));
            snapshot.headers.extend(found);
        } else {
            snapshot.extend(services, found.into_keys()).await;
        }
        let asked = heights
            .into_iter()
            .filter(|height| !recalled.contains(height) && !doubted.contains(height))
            .collect();
        HeaderRead {
            memory: self,
            snapshot,
            began_under,
            recalled,
            asked,
            stands,
        }
    }

    /// The tip the memory stands under, and what it holds at `heights` that a
    /// read at `tip` may use once that tip is known to stand.
    fn recall(
        &self,
        tip: Option<&Tip>,
        heights: &BTreeSet<Height>,
        doubted: &BTreeSet<Height>,
    ) -> (Option<Tip>, BTreeMap<Height, Header>) {
        let kept = self.kept();
        let under = kept.under.clone();
        let (Some((now, _)), Some((last, _))) = (tip, &under) else {
            return (under, BTreeMap::new());
        };
        let same = tip == under.as_ref();
        if !same && now <= last {
            return (under, BTreeMap::new());
        }
        let found = heights
            .iter()
            .filter(|height| !doubted.contains(height) && (same || settled(**height, *last)))
            .filter_map(|height| Some((*height, kept.headers.get(height)?.clone())))
            .collect();
        (under, found)
    }
}

impl HeaderRead<'_> {
    /// The headers of this read once the lowest open split is known: at and
    /// above `floor` nothing remembered is used, a header taken from the
    /// memory there is asked for, and none is kept. The rest of what was
    /// answered is remembered.
    pub(super) async fn judged<V: WalletServices + ?Sized>(
        mut self,
        services: &V,
        floor: Option<Height>,
    ) -> HeaderSnapshot {
        if let Some(floor) = floor {
            let again = self.recalled.split_off(&floor);
            self.asked.split_off(&floor);
            for height in &again {
                self.snapshot.headers.remove(height);
            }
            self.snapshot.extend(services, again).await;
        }
        self.remember(floor);
        self.snapshot
    }

    /// Keep what this read was answered, under its tip.
    fn remember(&self, floor: Option<Height>) {
        let mut kept = self.memory.kept();
        if let Some(floor) = floor {
            kept.headers.split_off(&floor);
        }
        let Some((tip, hash)) = self.snapshot.tip() else {
            return;
        };
        // A read of no header looked at nothing.
        if self.asked.is_empty() && self.recalled.is_empty() {
            return;
        }
        let now = Some((tip, hash.to_string()));
        if kept.under != now {
            // Another read moved the memory on since this one began, or this
            // one could not look: its word is not the memory's.
            let (true, Some(stands)) = (kept.under == self.began_under, self.stands) else {
                return;
            };
            match (&self.began_under, stands) {
                (Some((last, _)), true) => {
                    let last = *last;
                    kept.headers.retain(|height, _| settled(*height, last));
                }
                _ => kept.headers.clear(),
            }
            kept.under = now;
        }
        for height in self.asked.range(..=tip) {
            if let Ok(Some(header)) = self.snapshot.header_at(*height) {
                kept.headers.insert(*height, header);
            }
        }
        while kept.headers.len() > MOST {
            kept.headers.pop_first();
        }
    }
}

#[cfg(test)]
mod tests;
