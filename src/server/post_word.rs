//! The served doors' word for a transaction whose immediate post drew no
//! accepting word.
//!
//! From the toolbox 0.7.4 (bsv-stack-lean #66) a broadcaster's refusal on
//! the immediate post of `createAction`, `signAction` or
//! `internalizeAction` is a hint, never an error: the caller receives the
//! txid with BRC-100's `sending` (or `accepted` from `internalizeAction`),
//! the refusal goes on the proof request's history (`immediateBroadcastHint`:
//! the outcome, the broadcasters' words, the next re-ask), the request is
//! left `unsent` for the re-ask on the cadence, and the transaction's inputs
//! stay locked until a proof, a competitor's checked proof or this wallet's
//! retire. Nothing is released by the refusal.
//!
//! The doors answer with the tracker's word for that state, `built` (no
//! broadcaster took it), the request's status and the hint the toolbox
//! recorded, as `broadcast` beside the toolbox's own fields. A transaction a
//! broadcaster took carries no `broadcast` field: `sendWithResults` already
//! says `unproven`.

use bsv_sdk::wallet::ReviewActionResultStatus;
use bsv_wallet_toolbox::StorageSqlx;
use serde::Serialize;

pub mod answers;

/// The note the receive door writes for each broadcaster its own post of a
/// presentation drew no take from (`user`, `instance`, `outcome`, `word`).
/// Another user's presentation of the same transaction writes the same
/// request's history, so a reader reads its own user's notes alone.
pub const DOOR_POST: &str = "doorPost";

/// The note the toolbox 0.7.4 appends to a request's history when the
/// immediate post drew no accepting word.
pub const IMMEDIATE_HINT: &str = "immediateBroadcastHint";

/// What the inputs of a transaction in this state are, in one word.
pub const INPUTS_LOCKED: &str = "locked";

/// The word for a transaction no broadcaster took on its immediate post.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostWord {
    /// The tracker's word: `built`, a template no broadcaster took.
    pub word: &'static str,
    /// The proof request's status (`unsent` for the re-ask on the cadence).
    pub request: String,
    /// The last note of a post on the request's history, as the toolbox wrote
    /// it: the immediate post's hint (`outcome`, `words`, `attempts`,
    /// `nextReaskMinutes`) or the receive door's note for this user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<serde_json::Value>,
    /// `locked`: until a proof, a competitor's checked proof or this
    /// wallet's retire. A refusal releases nothing.
    pub inputs: &'static str,
    /// The payment's open hold, when it has one ([`crate::refusal_hold`]):
    /// it is held, not failed, and its coins stay spent by it until its
    /// proof, a competitor's checked proof or `bsv-wallet release-held`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldWord>,
    /// Why the payment is not settled and must not be paid again, where a
    /// broadcaster keeps it beside another transaction that spends the same
    /// coin ([`crate::not_settled`]). `createAction`'s and `signAction`'s
    /// answers alone carry it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_settled: Option<String>,
}

/// An open hold as an answer carries it, the three fields `GET /tx/{txid}`
/// gives under `held`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeldWord {
    /// When the hold was opened (unix seconds).
    pub since: i64,
    /// The road that opened it.
    pub road: String,
    /// The words for why it is held.
    pub reason: String,
}

/// The last note of `history` (the toolbox's `{"notes": [...]}`) whose
/// `what` is `what`.
pub fn last_note(history: &str, what: &str) -> Option<serde_json::Value> {
    let h: serde_json::Value = serde_json::from_str(history).ok()?;
    h.get("notes")?
        .as_array()?
        .iter()
        .rev()
        .find(|n| n.get("what").and_then(|w| w.as_str()) == Some(what))
        .cloned()
}

/// The last note of `history` that records a post of `user`'s: the immediate
/// post's hint, or the receive door's note where it names `user`.
fn last_post_note(history: &str, user: Option<i64>) -> Option<serde_json::Value> {
    let h: serde_json::Value = serde_json::from_str(history).ok()?;
    h.get("notes")?
        .as_array()?
        .iter()
        .rev()
        .find(|n| match n.get("what").and_then(|w| w.as_str()) {
            Some(IMMEDIATE_HINT) => true,
            Some(DOOR_POST) => {
                user.is_some() && n.get("user").and_then(serde_json::Value::as_i64) == user
            }
            _ => false,
        })
        .cloned()
}

/// The word for `txid`, as the user `identity` reads it, when its immediate
/// post drew no accepting word and no broadcaster took it since; `None` otherwise (no request, a request
/// past the post, a word a broadcaster gave, a read that failed).
pub async fn post_word(storage: &StorageSqlx, identity: &str, txid: &str) -> Option<PostWord> {
    let row: Option<(String, String, Option<i64>)> = sqlx::query_as(
        "SELECT r.status, r.history, u.user_id FROM proven_tx_reqs r \
         LEFT JOIN users u ON u.identity_key = ? WHERE r.txid = ? LIMIT 1",
    )
    .bind(identity)
    .bind(txid)
    .fetch_optional(storage.pool())
    .await
    .ok()?;
    let (request, history, user) = row?;
    if !matches!(request.as_str(), "unsent" | "sending" | "unprocessed") {
        return None;
    }
    if crate::retire_guard::broadcaster_took(storage.pool(), txid)
        .await
        .unwrap_or(true)
    {
        return None;
    }
    // A hold that could not be read is not served as "no hold" silently:
    // the answer goes without the field and the fault is logged.
    let held = crate::store::refusal_hold::open_hold_of(storage.pool(), txid).await;
    let held = held.unwrap_or_else(|fault| {
        tracing::warn!(%txid, %fault, "the payment's hold was not read for its answer");
        None
    });
    Some(PostWord {
        word: "built",
        request,
        hint: last_post_note(&history, user),
        inputs: INPUTS_LOCKED,
        held: held.map(|(since, road, reason)| HeldWord {
            since,
            road,
            reason,
        }),
        not_settled: None,
    })
}

/// [`post_word`] of a payment of the caller's own, with what a person is told
/// where it is contended: by the follow-up's probe (`contended`), or by a
/// broadcaster's own last word on record.
pub async fn payment_word(
    storage: &StorageSqlx,
    identity: &str,
    txid: &str,
    contended: bool,
) -> Option<PostWord> {
    use crate::refusal_hold::release::{kept_on_record, Why};
    let mut word = post_word(storage, identity, txid).await?;
    let on_record = kept_on_record(storage, txid).await.unwrap_or_else(|fault| {
        tracing::warn!(%txid, %fault, "the payment's post record was not read for its answer");
        None
    });
    if contended || on_record == Some(Why::Contending) {
        let told = crate::not_settled::NotSettled::payment(txid, word.held.is_some());
        word.not_settled = Some(told.to_string());
    }
    Some(word)
}

/// What the broadcasters said to the last post of the payment `txid`, as its
/// request's history keeps it for the user whose payment it is.
/// `ServiceError`, no word about the payment, when no note says otherwise.
pub(crate) async fn door_status(storage: &StorageSqlx, txid: &str) -> ReviewActionResultStatus {
    let kept = crate::store::request_history(storage.pool(), txid).await;
    kept.ok()
        .flatten()
        .and_then(|(history, user)| last_post_note(&history, Some(user)))
        .and_then(|note| serde_json::from_value(note.get("outcome")?.clone()).ok())
        .unwrap_or(ReviewActionResultStatus::ServiceError)
}

/// The subject txid of an Atomic BEEF (BRC-95: the prefix `0x01010101`,
/// then the txid's 32 bytes in reverse order), without parsing the rest.
pub fn atomic_subject(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 36 || bytes[..4] != [0x01, 0x01, 0x01, 0x01] {
        return None;
    }
    let mut txid = bytes[4..36].to_vec();
    txid.reverse();
    Some(hex::encode(txid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_hint_is_read_from_the_toolbox_history() {
        let h = r#"{"notes":[{"what":"immediateBroadcastHint","outcome":"serviceError"},{"what":"other"},{"what":"immediateBroadcastHint","outcome":"invalidTx","nextReaskMinutes":2}]}"#;
        let n = last_note(h, IMMEDIATE_HINT).unwrap();
        assert_eq!(n["outcome"], "invalidTx");
        assert!(last_note("{}", IMMEDIATE_HINT).is_none());
        assert!(last_note("not json", IMMEDIATE_HINT).is_none());
    }

    /// The receive door's note is read beside the older one, the last wins,
    /// and another user's presentation of the same transaction is never
    /// served as this user's.
    #[test]
    fn the_doors_note_is_read_for_its_own_user_alone() {
        let h = r#"{"notes":[{"what":"immediateBroadcastHint","outcome":"invalidTx"},{"what":"doorPost","user":1,"outcome":"serviceError"},{"what":"doorPost","user":2,"outcome":"theirs"}]}"#;
        assert_eq!(
            last_post_note(h, Some(1)).unwrap()["outcome"],
            "serviceError"
        );
        assert_eq!(last_post_note(h, Some(2)).unwrap()["outcome"], "theirs");
        assert_eq!(last_post_note(h, Some(3)).unwrap()["outcome"], "invalidTx");
        assert_eq!(last_post_note(h, None).unwrap()["outcome"], "invalidTx");
    }

    #[test]
    fn the_subject_of_an_atomic_beef_is_read_from_its_prefix() {
        let mut b = vec![1, 1, 1, 1];
        let mut id: Vec<u8> = (0u8..32).collect();
        b.extend(&id);
        b.extend([2, 0, 0xbe, 0xef]);
        id.reverse();
        assert_eq!(atomic_subject(&b), Some(hex::encode(id)));
        assert_eq!(atomic_subject(&[2, 0, 0xbe, 0xef]), None);
    }
}
