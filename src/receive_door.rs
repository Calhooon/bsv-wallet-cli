//! The one door every payment this wallet takes in goes through: the served
//! `internalizeAction`, `fund`, `receive`, `sync`, a `send` or a `split` to
//! ourselves, a `gift-claim` and the pass's owed records.
//!
//! The wallet library records a payment no broadcaster has taken, goes on
//! sending it, and answers with a review instead of `accepted`. That answer
//! is a payment held, not a payment refused, and the two are told apart by
//! type alone ([`reads_held`]), never by a word. Held or accepted, the
//! payment is on the store, so its tracker row is written either way.

use bsv_sdk::wallet::{
    InternalizeActionArgs, ReviewActionResult, ReviewActionResultStatus, ReviewActionsRefusal,
    SendWithResult, SendWithResultStatus, Txid, WalletInterface,
};
use bsv_wallet_toolbox::StorageSqlx;

use crate::server::post_word::atomic_subject;

/// What a person is told of a payment no broadcaster has taken yet.
pub const HELD: &str = "held: this payment is valid and no broadcaster has taken it yet; \
     the wallet goes on sending it; do not ask the payer for a new payment";

/// What a person is told once the wallet has stopped sending a held payment.
pub const ENDED: &str = "ended: no broadcaster took it; ask the payer to send this same payment \
     again, which is taken up anew; a different payment in its place could pay you twice";

/// Where a received payment no broadcaster took stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// The wallet goes on sending it.
    Held,
    /// The wallet stopped sending it, and nobody took it.
    Ended,
    /// It was built on a payment another transaction beat, so it fell with
    /// that one: beaten, not unanswered.
    Beaten {
        /// The beaten payment it was built on.
        payment: String,
        /// The transaction that beat it, where this store holds its proof.
        competitor: Option<String>,
    },
}

impl Standing {
    /// The state's one word, as `GET /tx/{txid}` serves it.
    #[must_use]
    pub const fn state(&self) -> &'static str {
        match self {
            Self::Held => "held",
            Self::Ended => "ended",
            Self::Beaten { .. } => "beaten",
        }
    }

    /// What a person is told of it.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::Held => HELD.to_string(),
            Self::Ended => ENDED.to_string(),
            Self::Beaten {
                payment,
                competitor,
            } => {
                let by = competitor.as_ref().map_or_else(
                    || "another transaction".to_string(),
                    |txid| format!("another transaction, {txid},"),
                );
                format!(
                    "beaten: this payment is built on payment {payment}, and {by} spent a coin \
                     that {payment} spends; this payment was beaten with it, not left \
                     unanswered. None of this wallet's coins went into it: nothing of yours is \
                     owed or freed"
                )
            }
        }
    }
}

/// What the wallet did with a payment handed to it.
#[derive(Debug)]
pub enum TakenIn {
    /// Recorded, and a broadcaster took it (or its proof stands).
    Accepted,
    /// The wallet answered `accepted: false`.
    Declined,
    /// Recorded and still being sent: [`HELD`]. The library's typed answer
    /// is kept for the served body.
    Held(Box<ReviewActionsRefusal>),
}

impl TakenIn {
    /// Whether the payment is the wallet's to count on: taken, not held.
    #[must_use]
    pub const fn accepted(&self) -> bool {
        matches!(self, Self::Accepted)
    }

    /// Whether the payment is on the wallet's store: accepted, or held.
    #[must_use]
    pub const fn recorded(&self) -> bool {
        matches!(self, Self::Accepted | Self::Held(_))
    }

    /// [`HELD`] for a held payment.
    #[must_use]
    pub const fn held_words(&self) -> Option<&'static str> {
        match self {
            Self::Held(_) => Some(HELD),
            Self::Accepted | Self::Declined => None,
        }
    }
}

/// Where a received payment no broadcaster took stands, by the store's own
/// words: held while the wallet goes on sending it, ended once it has
/// stopped (the transaction failed, its request ended, and no record of a
/// take), or beaten when it fell with a payment it was built on. `None` for
/// any other transaction.
///
/// # Errors
///
/// A failed read.
pub async fn standing(storage: &StorageSqlx, txid: &str) -> anyhow::Result<Option<Standing>> {
    let pool = storage.pool();
    let Some((status, request)) = crate::store::received_words(pool, txid).await? else {
        return Ok(None);
    };
    let ended = match (status.as_str(), request.as_deref()) {
        ("sending", _) => false,
        ("failed", Some("invalid")) => true,
        _ => return Ok(None),
    };
    if crate::retire_guard::broadcaster_took(pool, txid).await? {
        return Ok(None);
    }
    if !ended {
        return Ok(Some(Standing::Held));
    }
    let beaten = crate::store::competitors::beaten_ancestor(pool, txid).await?;
    Ok(Some(beaten.map_or(Standing::Ended, |ancestor| {
        Standing::Beaten {
            competitor: ancestor.competitors.first().map(|(txid, _)| txid.clone()),
            payment: ancestor.txid,
        }
    })))
}

/// Does the receive door's review say the payment is held? It is refuted
/// only where a send result is `Failed` and a review result is `DoubleSpend`
/// or `InvalidTx`. Both enums are open: a status this wallet does not know
/// reads as held, never as refused. A review with no send result is not the
/// receive door's answer.
#[must_use]
pub fn reads_held(review: &ReviewActionsRefusal) -> bool {
    if review.send_with_results.is_empty() {
        return false;
    }
    let failed = review
        .send_with_results
        .iter()
        .any(|sent| match sent.status {
            SendWithResultStatus::Failed => true,
            SendWithResultStatus::Sending | SendWithResultStatus::Unproven => false,
            _ => false,
        });
    let refuting = review
        .review_action_results
        .iter()
        .any(|result| match result.status {
            ReviewActionResultStatus::DoubleSpend | ReviewActionResultStatus::InvalidTx => true,
            ReviewActionResultStatus::ServiceError | ReviewActionResultStatus::Success => false,
            _ => false,
        });
    !(failed && refuting)
}

/// The answer for a payment the library's door accepted. Presented a second
/// time while it is held, a payment merges into the row on the store and the
/// library says `accepted`, though no broadcaster has taken it since: it is
/// held still, and a payer's retry must not read as paid. The review says
/// what the store holds of the post ([`crate::server::post_word::door_status`]),
/// as the first answer did. A store that could not be read leaves the
/// library's answer.
async fn still_held(storage: &StorageSqlx, subject: Option<&str>) -> TakenIn {
    let Some(txid) = subject else {
        return TakenIn::Accepted;
    };
    match standing(storage, txid).await {
        Ok(Some(Standing::Held)) => {}
        Ok(_) => return TakenIn::Accepted,
        Err(e) => {
            tracing::warn!(txid, error = %e, "whether an accepted payment is held could not be read");
            return TakenIn::Accepted;
        }
    }
    let status = crate::server::post_word::door_status(storage, txid).await;
    let Ok(txid) = txid.parse::<Txid>() else {
        return TakenIn::Accepted;
    };
    let mut review = ReviewActionsRefusal::with_members(
        vec![ReviewActionResult {
            txid: Some(txid),
            status,
            competing_txs: None,
            competing_beef: None,
        }],
        vec![SendWithResult {
            txid,
            status: SendWithResultStatus::Sending,
        }],
        Some(txid),
        None,
        None,
    );
    review.message = HELD.to_string();
    TakenIn::Held(Box::new(review))
}

/// Hand `args` to the wallet's door and write the tracker's row for what it
/// recorded (#645), held or accepted.
///
/// # Errors
///
/// The wallet's own refusal or fault: nothing was taken in.
pub async fn take_in<W: WalletInterface + ?Sized>(
    wallet: &W,
    storage: &StorageSqlx,
    args: InternalizeActionArgs,
    originator: &str,
) -> Result<TakenIn, bsv_sdk::Error> {
    let subject = atomic_subject(&args.tx);
    let taken = match wallet.internalize_action(args, Some(originator)).await {
        Ok(result) if result.accepted => still_held(storage, subject.as_deref()).await,
        Ok(_) => TakenIn::Declined,
        Err(bsv_sdk::Error::WalletReviewActions(review)) if reads_held(&review) => {
            tracing::warn!(
                marker = "received_payment_held",
                txid = subject.as_deref().unwrap_or("?"),
                library = %review.message,
                "{HELD}"
            );
            TakenIn::Held(review)
        }
        Err(e) => return Err(e),
    };
    if let Some(txid) = &subject {
        crate::tracker_host::door_word(storage, txid).await;
    }
    Ok(taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(
        sends: &[SendWithResultStatus],
        reviews: &[ReviewActionResultStatus],
    ) -> ReviewActionsRefusal {
        let txid: bsv_sdk::wallet::Txid = "ab".repeat(32).parse().unwrap();
        ReviewActionsRefusal::with_members(
            reviews
                .iter()
                .map(|status| {
                    serde_json::from_value::<ReviewActionResult>(
                        serde_json::json!({"txid": txid.to_string(), "status": status}),
                    )
                    .unwrap()
                })
                .collect(),
            sends
                .iter()
                .map(|status| {
                    serde_json::from_value::<SendWithResult>(
                        serde_json::json!({"txid": txid.to_string(), "status": status}),
                    )
                    .unwrap()
                })
                .collect(),
            Some(txid),
            None,
            None,
        )
    }

    /// The type tells held from refuted: a payment still being sent is held
    /// whatever a broadcaster said of it, one ended without a refuting
    /// result is not called refused, and only `Failed` with a refuting
    /// result is.
    #[test]
    fn held_and_refuted_are_told_by_type() {
        use ReviewActionResultStatus as R;
        use SendWithResultStatus as S;
        for (sends, reviews, held) in [
            (&[S::Sending][..], &[R::ServiceError][..], true),
            (&[S::Sending], &[R::DoubleSpend], true),
            (&[S::Sending], &[R::InvalidTx], true),
            (&[S::Failed], &[R::ServiceError], true),
            (&[S::Failed], &[R::DoubleSpend], false),
            (&[S::Failed], &[R::InvalidTx], false),
            (&[], &[R::ServiceError], false),
        ] {
            assert_eq!(
                reads_held(&review(sends, reviews)),
                held,
                "{sends:?} {reviews:?}"
            );
        }
    }
}
