//! A transaction of exactly 64 bytes is never taken as proven by a merkle
//! path (BRC-237; bsv-rs's advisory GHSA-jjhc-7hvh-c3hm). This host
//! applies the rule at its own two places:
//!
//! - [`read_subject`] and [`bind`], the tracker host's one road from a
//!   txid and a merkle path to the tracker crate's [`Proof`]: the subject's
//!   bytes are read from the wallet's store before a `Proof` is built, and
//!   a subject of exactly 64 bytes, or one the store holds no bytes of,
//!   is bound to no path, so its word stays below `mined`.
//! - [`screen_beef`], the check this host makes ahead of the wallet
//!   library's doors and its verifier: a BEEF one of whose entries is a
//!   transaction of exactly 64 bytes that names a BUMP or that any merkle
//!   path of the bundle carries is refused by name before the door is
//!   called.
//!
//! The rule does not reach a transaction of any other length. A genuine
//! transaction of exactly 64 bytes (one input with an empty unlocking
//! script, one output with a four-byte script; never one this wallet
//! signs, never a BRC-29 payment) is never read as `mined` here, and a
//! BEEF that proves one is refused.

use bsv_sdk::transaction::{Beef, MerklePath};
use bsv_tracker::{CheckError, HeaderError, Proof};
use bsv_wallet_toolbox::StorageSqlx;

/// The one length the rule names.
pub const SIXTY_FOUR: usize = 64;

/// The rule, as every refusal of it names it.
pub const RULE: &str =
    "a transaction of exactly 64 bytes is not taken as proven by a merkle path (BRC-237)";

/// The fault of a subject whose bytes the store does not hold.
pub const NOT_READ: &str = "could not look: the store holds no bytes that hash to this txid";

/// The cause [`NOT_READ`] names: the store's, never the header service's.
/// A coin whose creator it holds is held under these words alone.
pub const NO_BYTES: &str = "the store holds no bytes that hash to this txid";

/// Why the tracker host binds no path to a txid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectRefusal {
    /// The subject's bytes, read from the store, are exactly 64.
    SixtyFour,
    /// The store holds no bytes that hash to the txid: could not look.
    NotRead,
}

impl SubjectRefusal {
    /// The marker the refusal is logged under.
    #[must_use]
    pub const fn marker(self) -> &'static str {
        match self {
            Self::SixtyFour => "tracker_subject_64_bytes",
            Self::NotRead => "tracker_subject_not_read",
        }
    }

    /// The refusal as the tracker's check fault: the rule is an invalid
    /// proof; no bytes is a fault of the header side's kind, could not
    /// look, which no host road reads as a verdict on the path.
    #[must_use]
    pub fn check_error(self) -> CheckError {
        match self {
            Self::SixtyFour => CheckError::InvalidProof(RULE.to_string()),
            Self::NotRead => CheckError::Headers(HeaderError(NOT_READ.to_string())),
        }
    }
}

/// The subject's bytes as this host found them for a proof's bind: the
/// bytes themselves, which hash to its txid and are not 64 long, or why no
/// path is bound to it.
pub type Subject = Result<Vec<u8>, SubjectRefusal>;

/// The subject's bytes wherever this host holds them, judged: `Ok` with
/// the bytes that hash to `txid` and are not 64 long; the refusal
/// otherwise.
/// The places, in order: the store's transaction rows
/// (`transactions`, `proven_txs`, `proven_tx_reqs`), then the tracker
/// row's own BEEFs ([`crate::tracker_host::held_raws`]). The hash is the
/// binding: bytes that do not hash to `txid` are no bytes of it, wherever
/// they were found.
///
/// # Errors
///
/// The store's fault when a place could not be read.
pub async fn read_subject(storage: &StorageSqlx, txid: &str) -> anyhow::Result<Subject> {
    let mut found = crate::store::subject::stored_raws(storage.pool(), txid).await?;
    found.extend(crate::tracker_host::held_raws(storage, txid).await?);
    Ok(judge(found.iter().map(Vec::as_slice), txid))
}

/// The judgment of [`read_subject`] on the candidate bytes it read.
fn judge<'a>(found: impl IntoIterator<Item = &'a [u8]>, txid: &str) -> Subject {
    match found
        .into_iter()
        .find(|raw| is_the_transaction_of(raw, txid))
    {
        Some(raw) if raw.len() == SIXTY_FOUR => Err(SubjectRefusal::SixtyFour),
        Some(raw) => Ok(raw.to_vec()),
        None => Err(SubjectRefusal::NotRead),
    }
}

/// `raw` is the transaction of `txid`: its bytes parse as a transaction
/// and hash to that txid. Bytes stored under a txid they do not hash to
/// are no bytes of it. The same check as
/// `respend::own_transaction`, kept here so this file stands alone.
fn is_the_transaction_of(raw: &[u8], txid: &str) -> bool {
    bsv_sdk::transaction::Transaction::from_binary(raw)
        .is_ok_and(|tx| tx.id().eq_ignore_ascii_case(txid))
}

/// The tracker crate's [`Proof`] of `txid` under `path`, built only on
/// [`read_subject`]'s `Ok`: `subject` is its answer, `None` when it was
/// not read (could not look). The bytes are carried to the bind; the bind
/// names the proof by its txid. A refusal is logged under its marker, once
/// a row a process and again only when the row's fault changes.
///
/// # Errors
///
/// The refusal's check fault, or the tracker crate's for the path.
pub fn bind(txid: &str, subject: Option<&Subject>, path: MerklePath) -> Result<Proof, CheckError> {
    match subject.map_or(Err(SubjectRefusal::NotRead), |found| {
        found.as_deref().map_err(|refusal| *refusal)
    }) {
        Ok(raw) => {
            with_logged(|logged| logged.forget(txid));
            Proof::new(raw, path)
        }
        Err(refusal) => {
            if !with_logged(|logged| logged.newly(txid, refusal)) {
                return Err(refusal.check_error());
            }
            tracing::warn!(
                marker = refusal.marker(),
                txid = %txid,
                "no merkle path is bound to this transaction: {}",
                match refusal {
                    SubjectRefusal::SixtyFour => RULE,
                    SubjectRefusal::NotRead => NOT_READ,
                }
            );
            Err(refusal.check_error())
        }
    }
}

crate::log_once::memory! {
    /// Each txid's refusal [`bind`] last logged, so a row's refusal is
    /// logged once a process, and again only when its fault changes.
    fn with_logged: SubjectRefusal
}

/// An entry of a BEEF that is a transaction of exactly 64 bytes and that
/// names a BUMP or that a merkle path of the bundle carries:
/// [`screen_beef`]'s refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenSixtyFour {
    /// The entry's txid.
    pub txid: String,
}

impl std::fmt::Display for ProvenSixtyFour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "transaction {}: {RULE}", self.txid)
    }
}

impl std::error::Error for ProvenSixtyFour {}

/// The check ahead of the wallet library's doors: refuse `beef` (a BEEF or
/// an Atomic BEEF) when one of its entries is a transaction of exactly 64
/// bytes that names a BUMP (whichever BUMP it names) or whose txid any
/// merkle path of the bundle carries at level 0. Bytes that do not read as
/// a BEEF, and an entry of 64 bytes that names no BUMP and that no path of
/// the bundle carries (an unproven transaction), are left to the door. Kept at the pin of a fixed key
/// library as a second check: a door below this host is not the only one
/// that reads a path.
///
/// # Errors
///
/// [`ProvenSixtyFour`], naming the entry.
pub fn screen_beef(beef: &[u8]) -> Result<(), ProvenSixtyFour> {
    match Beef::from_binary(beef) {
        Ok(beef) => screen_parsed(&beef),
        Err(_) => Ok(()),
    }
}

/// [`screen_beef`] on a BEEF already read.
///
/// # Errors
///
/// [`ProvenSixtyFour`], naming the entry.
pub fn screen_parsed(beef: &Beef) -> Result<(), ProvenSixtyFour> {
    for entry in beef.txs() {
        // Path-carrying: the entry names a BUMP, or a BUMP of the bundle
        // holds its txid at level 0, as any leaf (`MerklePath::contains`).
        // The index is read as the bytes carry it: `bump_index` answers
        // none for an entry of exactly 64 bytes, the ones judged here.
        let carried = entry.bump_index_as_written().is_some()
            || beef.bumps().iter().any(|bump| bump.contains(entry.txid()));
        if !carried {
            continue;
        }
        let len = entry
            .raw_tx()
            .map(<[u8]>::len)
            .or_else(|| entry.tx().map(|tx| tx.to_binary().len()));
        if len == Some(SIXTY_FOUR) {
            return Err(ProvenSixtyFour {
                txid: entry.txid().to_string(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::proof_64::{ordinary, sixty_four};
    use crate::test_support::{p2pkh, raw_tx};

    fn control_raw() -> Vec<u8> {
        raw_tx(&[(&"11".repeat(32), 0)], &[(1_000, p2pkh([0xdb; 20]))])
    }

    #[test]
    fn the_fault_names_the_stores_cause() {
        assert!(NOT_READ.ends_with(NO_BYTES), "{NOT_READ}");
    }

    #[test]
    fn a_proven_entry_of_64_bytes_is_refused_by_name() {
        let planted = sixty_four(900);
        for bytes in [planted.atomic_beef(), planted.beef().to_binary().unwrap()] {
            let refused = screen_beef(&bytes).unwrap_err();
            assert_eq!(refused.txid, planted.txid);
            assert!(refused.to_string().contains(RULE), "{refused}");
        }
    }

    #[test]
    fn a_subject_of_64_bytes_under_a_bump_that_does_not_carry_it_is_refused() {
        let planted = sixty_four(900);
        let other = ordinary(control_raw(), 900);
        let bytes = planted.beef_under(&other.path).to_binary().unwrap();
        assert_eq!(screen_beef(&bytes).unwrap_err().txid, planted.txid);
        let atomic = planted.atomic_under(&other.path);
        assert_eq!(screen_beef(&atomic).unwrap_err().txid, planted.txid);
    }

    #[test]
    fn an_entry_of_64_bytes_without_a_path_and_an_ordinary_proven_entry_pass() {
        let planted = sixty_four(900);
        let mut beef = Beef::new();
        beef.merge_raw_tx(planted.raw.clone(), None).unwrap();
        assert_eq!(screen_beef(&beef.to_binary().unwrap()), Ok(()));
        let control = ordinary(control_raw(), 900);
        assert_eq!(screen_beef(&control.atomic_beef()), Ok(()));
        assert_eq!(screen_beef(b"not a beef"), Ok(()));
    }

    #[test]
    fn an_entry_of_64_bytes_a_path_of_the_bundle_carries_is_refused() {
        let planted = sixty_four(900);
        let child = raw_tx(&[(&planted.txid, 0)], &[(900, p2pkh([0xdb; 20]))]);
        let child_txid = bsv_sdk::transaction::Transaction::from_binary(&child)
            .unwrap()
            .id();
        for bytes in [
            planted.carried_beef(&[]),
            planted.carried_atomic(&planted.txid, &[]),
            planted.carried_atomic(&child_txid, std::slice::from_ref(&child)),
        ] {
            let parsed = Beef::from_binary(&bytes).unwrap();
            let entry = parsed.find_txid(planted.txid.parse().unwrap()).unwrap();
            assert_eq!(entry.bump_index(), None, "the entry names no BUMP");
            assert!(parsed.bumps()[0].contains(planted.txid.parse().unwrap()));
            assert_eq!(screen_parsed(&parsed).unwrap_err().txid, planted.txid);
            assert_eq!(screen_beef(&bytes).unwrap_err().txid, planted.txid);
        }
    }

    #[test]
    fn an_entry_of_64_bytes_no_path_carries_and_naming_no_bump_is_left_to_the_door() {
        let planted = sixty_four(900);
        let other = ordinary(control_raw(), 900);
        let beside = crate::test_support::proof_64::Planted {
            path: other.path.clone(),
            ..planted.clone()
        };
        let bytes = beside.carried_beef(&[]);
        let parsed = Beef::from_binary(&bytes).unwrap();
        assert_eq!(
            parsed
                .find_txid(planted.txid.parse().unwrap())
                .unwrap()
                .bump_index(),
            None
        );
        assert!(!parsed.bumps()[0].contains(planted.txid.parse().unwrap()));
        assert_eq!(screen_beef(&bytes), Ok(()));
    }

    #[test]
    fn the_judgment_of_the_stored_bytes() {
        let planted = sixty_four(900);
        let control = ordinary(control_raw(), 900);
        let other = raw_tx(&[(&"22".repeat(32), 1)], &[]);
        assert_eq!(
            judge([planted.raw.as_slice()], &planted.txid),
            Err(SubjectRefusal::SixtyFour)
        );
        assert_eq!(
            judge([control.raw.as_slice()], &control.txid),
            Ok(control.raw.clone())
        );
        assert_eq!(
            judge([other.as_slice(), control.raw.as_slice()], &control.txid),
            Ok(control.raw.clone())
        );
        assert_eq!(
            judge([other.as_slice()], &control.txid),
            Err(SubjectRefusal::NotRead)
        );
        assert_eq!(judge([], &control.txid), Err(SubjectRefusal::NotRead));
    }

    #[test]
    fn bind_builds_a_proof_only_on_the_subjects_ok() {
        let control = ordinary(control_raw(), 900);
        let found = Ok(control.raw.clone());
        let bound = bind(&control.txid, Some(&found), control.path.clone()).unwrap();
        assert_eq!(bound.txid(), control.txid);
        for (subject, text) in [
            (Some(Err(SubjectRefusal::SixtyFour)), RULE),
            (Some(Err(SubjectRefusal::NotRead)), NOT_READ),
            (None, NOT_READ),
        ] {
            let fault = bind(&control.txid, subject.as_ref(), control.path.clone()).unwrap_err();
            assert!(fault.to_string().contains(text), "{fault}");
        }
    }
}
