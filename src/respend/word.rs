//! The cancel by the payment's word (#660, lane H9; the plan's R8 and R10;
//! bsv-stack-lean `lean/Wallet/Forms.lean`'s `formRefusal`, its theorems
//! `forms_by_word` and `seen_refuses_the_forms`, and `replaceable` in
//! `lean/Wallet/Replace.lean`).
//!
//! The payment's word is its tracker row's stored word. With no row it is
//! the word the pass would adopt it at: `announced` when a broadcaster took
//! it by the wallet's own records ([`crate::retire_guard::broadcaster_took`]),
//! else `built`; a stored `built` the records say a broadcaster took reads
//! `announced` too (the higher word: the row has not heard the take yet).
//!
//! Then, by word: from `built` the cancel is refused by name at this pin,
//! before any service is asked and before anything is built or posted:
//! `built` is derived from "no broadcaster took it", which holds as well
//! for a payment posted into faults alone (a timeout, a 5xx, a 429 at
//! every broadcaster), whose bytes may have reached a broadcaster or be
//! queued for the wallet library's own post. From `announced` it needs the
//! word and today's phantom check (every status source answers, none holds
//! it, the status ladder answers `unknown`); from `seen` and `stale` it is
//! refused by name, and from every other word too (`unknown`, `mined`,
//! `rejected`, `conflicted`, `abandoned`). A payment this host ever
//! recorded held by the network (a `seen` hint, a broadcaster's `mined`
//! claim or a stale-block hint on its tracker row, or a broadcast-memory
//! row `seen` or `mined`) is refused as `seen` is, whatever its word now
//! and whatever the sources answer now. Not yet: the cancel from `built`
//! (it takes the word alone only once the hand-over is written ahead of
//! every post: the plan's H3 and H5), the word `handed` (the tracker's
//! next prerelease; the plan's R2 and row H6), the cancel's refusal for a
//! payment whose signed bytes this host returned to its caller (the
//! stack's 30.20 candidate), and the same-seller replacement.

use anyhow::{anyhow, bail, Result};
use bsv_tracker::Word;
use bsv_wallet_toolbox::StorageSqlx;

use crate::tracker_host::{cancel_record, word_label, CancelRecord};

/// The payment's word the cancel was said at, and whether the phantom
/// check must pass before it is built and again before it is posted (at
/// this pin it always must: the cancel is open from `announced` alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WordAt {
    /// The word, as the tracker labels it; recorded as `word_at`.
    pub label: &'static str,
    /// `announced`: the status sources must be silent.
    pub phantom_check: bool,
}

/// What the cancel needs from a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// Refused at this pin: no broadcaster has answered, and this host
    /// cannot yet tell a payment never handed to anyone from one handed and
    /// not answered.
    NotYet,
    /// The word and the phantom check.
    ThePhantomCheck,
    /// Refused: the network has seen it.
    Seen,
    /// Refused, for the reason given.
    Refused(&'static str),
}

const HANDED: &str = "its bytes were handed to a broadcaster that has not answered, so a \
     broadcaster may hold them";
const STALE: &str = "it was mined in a block that has left the chain, so the network has seen \
     it; its own proof or a competitor's decides it";
const MINED: &str = "a checked proof stands for it";
const UNKNOWN: &str = "the tracker holds no claim that this wallet built it";
const REJECTED: &str = "a node rejected it, so it is never mined";
const CONFLICTED: &str = "a competing spend stands against it; the chain decides it";
const ABANDONED: &str = "this host abandoned it before any broadcaster took it";

/// The model's door by word, over every word of the pinned tracker.
fn needs(word: &Word) -> Needs {
    match word {
        // Not yet: `built` takes the word alone only once the hand-over is
        // written ahead of every post (the plan's H3 and H5); `handed` is
        // admitted only after one re-announce has gone unanswered, and
        // never while an instance's newest hint is `seen` (the plan's R2
        // and row H6), with the tracker's next pin and the lanes after it.
        Word::Built => Needs::NotYet,
        Word::Handed => Needs::Refused(HANDED),
        Word::Announced => Needs::ThePhantomCheck,
        Word::Seen => Needs::Seen,
        Word::Stale => Needs::Refused(STALE),
        Word::Mined(_) => Needs::Refused(MINED),
        Word::Unknown => Needs::Refused(UNKNOWN),
        Word::Rejected { .. } => Needs::Refused(REJECTED),
        Word::Conflicted { .. } => Needs::Refused(CONFLICTED),
        Word::Abandoned => Needs::Refused(ABANDONED),
    }
}

/// A stored word as the crate's [`Word`], its payload empty (the door
/// reads the variant alone). `mined` holds a checked proof no label
/// carries, so it is refused here, as [`needs`] refuses it.
fn word_of(label: &str) -> std::result::Result<Word, &'static str> {
    Ok(match label {
        "unknown" => Word::Unknown,
        "built" => Word::Built,
        "handed" => Word::Handed,
        "announced" => Word::Announced,
        "seen" => Word::Seen,
        "stale" => Word::Stale,
        "rejected" => Word::Rejected {
            reason: String::new(),
        },
        "conflicted" => Word::Conflicted {
            competitors: vec![],
        },
        "abandoned" => Word::Abandoned,
        "mined" => return Err(MINED),
        _ => return Err("its stored tracker word is not one this host writes"),
    })
}

fn refused(txid: &str, label: &str, why: &str) -> anyhow::Error {
    anyhow!("respend refused: {txid}'s word is {label}: {why}; no cancel from {label}")
}

/// The refusal from `built`: what is true of the payment, the way out of a
/// prepared action that was never sent, and what that way out is not for
/// (the keeper's ruling on #660: "never sent" is never "the post failed").
fn not_yet(txid: &str) -> anyhow::Error {
    anyhow!(
        "respend refused: {txid}'s word is built: no broadcaster has answered for this payment. \
         Its bytes may be queued to post or held by a broadcaster that did not answer, so a \
         cancel could race its own payment; the cancel from built is not built yet. A prepared \
         action that was never sent is freed by: bsv-wallet abort-action {txid}. {ABORT_ONLY} \
         {FAULT_MAY_HAVE_LANDED}"
    )
}

/// What `abort-action` is for, said in the refusal from `built`.
const ABORT_ONLY: &str =
    "abort-action is only for an action that was never handed to any broadcaster.";

/// What a faulted post is not, said in the refusal from `built`.
const FAULT_MAY_HAVE_LANDED: &str = "A post that ended in a fault may have been \
     received, so the inputs of such a payment are not safe to free.";

fn seen(txid: &str, label: &str, by: &str) -> anyhow::Error {
    anyhow!(
        "respend refused: {txid} was seen by the network ({by}), and its word is {label}: no \
         cancel once the network has seen a payment, since its payee may have served on it. In \
         its place only a replacement that pays the same payee is open, and this host does not \
         build one: not yet"
    )
}

/// The cancel's word for `txid`, or its refusal by name.
///
/// # Errors
///
/// The refusal by word, or a store read's fault.
pub(super) async fn word_at(storage: &StorageSqlx, txid: &str) -> Result<WordAt> {
    let took = crate::retire_guard::broadcaster_took(storage.pool(), txid).await?;
    let (word, recorded_seen) = match cancel_record(storage, txid).await? {
        CancelRecord::Absent => (if took { Word::Announced } else { Word::Built }, None),
        CancelRecord::Held(fault) => bail!(
            "respend refused: the tracker's row of {txid} does not read ({fault}), so whether \
             the network saw it is not known here; no cancel"
        ),
        CancelRecord::Row { word, seen_by } => match word_of(&word) {
            Ok(word) => (word, seen_by),
            Err(why) => return Err(refused(txid, &word, why)),
        },
    };
    let word = match word {
        Word::Built if took => Word::Announced,
        word => word,
    };
    let seen_by = match recorded_seen {
        Some(by) => Some(format!("{by}, on its tracker row")),
        None => crate::store::respend::seen_in_memory(storage.pool(), txid)
            .await?
            .map(|by| format!("{by}, in the broadcast memory")),
    };
    let label = word_label(&word);
    let phantom_check = match (needs(&word), seen_by) {
        (Needs::Refused(why), _) => return Err(refused(txid, label, why)),
        (Needs::Seen, by) => {
            return Err(seen(
                txid,
                label,
                by.as_deref().unwrap_or("its tracker word"),
            ))
        }
        (_, Some(by)) => return Err(seen(txid, label, &by)),
        (Needs::NotYet, None) => return Err(not_yet(txid)),
        (Needs::ThePhantomCheck, None) => true,
    };
    Ok(WordAt {
        label,
        phantom_check,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every label the tracker host writes, through the door: the model's
    /// `formRefusal` and `replaceable` (`mined` refused as a proof).
    #[test]
    fn every_stored_word_meets_the_models_door() {
        let table: Vec<(&str, std::result::Result<Needs, &str>)> = crate::tracker_host::WORD_LABELS
            .iter()
            .map(|label| (*label, word_of(label).map(|w| needs(&w))))
            .collect();
        assert_eq!(
            table,
            [
                ("unknown", Ok(Needs::Refused(UNKNOWN))),
                ("built", Ok(Needs::NotYet)),
                ("announced", Ok(Needs::ThePhantomCheck)),
                ("seen", Ok(Needs::Seen)),
                ("mined", Err(MINED)),
                ("stale", Ok(Needs::Refused(STALE))),
                ("rejected", Ok(Needs::Refused(REJECTED))),
                ("conflicted", Ok(Needs::Refused(CONFLICTED))),
                ("abandoned", Ok(Needs::Refused(ABANDONED))),
            ]
        );
        assert!(word_of("handed").is_err(), "not yet a word of the pin");
    }
}
