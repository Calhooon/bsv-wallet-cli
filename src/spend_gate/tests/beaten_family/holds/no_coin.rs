//! A beaten payment of ours that spends the caller's coins alone (#790): its
//! hold lists no coin of this wallet, and what it made is its unspent change,
//! which the open hold keeps. The gate and every sum read the same holds. On a
//! store in a file, by the real writers.

use super::edges::hold_of;
use super::two_writers::proof_kept;
use super::unread::{file_family_of, Left};
use super::{balance, Family, Shape, BEATEN_AT};
use crate::store::refusal_hold::beaten::sums;

/// What the payment's change is worth to the wallet.
const CHANGE: u64 = 900;

/// The payment alone, nothing built on it, live and tracked: its store, and
/// its change, offered.
async fn alone() -> (tempfile::TempDir, Family, i64) {
    let (dir, family) = file_family_of(Shape::Outside).await;
    let change = family.without_the_child().await;
    family.taken_and_tracked().await;
    let short = family.services(BEATEN_AT, false);
    assert_eq!(family.offered_at(&short, 2).await, vec![change], "before");
    assert_eq!(balance(&family.storage).await, CHANGE);
    (dir, family, change)
}

impl Family {
    /// The store as it was before the child was built: the payment's change
    /// is unspent, its output id the answer.
    async fn without_the_child(&self) -> i64 {
        let child = "(SELECT transaction_id FROM transactions WHERE txid = ?)";
        for sql in [
            "DELETE FROM proven_tx_reqs WHERE txid = ?".to_string(),
            format!("DELETE FROM outputs WHERE transaction_id = {child}"),
            format!("UPDATE outputs SET spent_by = NULL WHERE spent_by = {child}"),
            "DELETE FROM transactions WHERE txid = ?".to_string(),
        ] {
            super::write(&self.storage, String::leak(sql), &[&self.child]).await;
        }
        let back = "UPDATE outputs SET spendable = 1 WHERE txid = ?";
        super::write(&self.storage, back, &[&self.parent]).await;
        sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ?")
            .bind(&self.parent)
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
    }

    /// The hold is open and lists no coin; the gate offers nothing, and the
    /// sums `balance --json` and `GET /health` print say the same: nothing to
    /// spend, no coin held, the change named apart.
    async fn change_held(&self, case: &str) {
        assert_eq!(self.left().await, Left::Open, "{case}");
        let short = self.services(BEATEN_AT, false);
        assert_eq!(
            self.offered_at(&short, 2).await,
            Vec::<i64>::new(),
            "{case}"
        );
        let sums = sums(self.storage.pool()).await.unwrap();
        assert_eq!((sums.beaten, sums.change), ((1, 0), CHANGE), "{case}");
        assert_eq!(balance(&self.storage).await, 0, "{case}");
    }
}

/// The competitor's proof is kept while the payment is not `mined`, so its hold
/// is open; its block is then replaced and the proof let go, nothing answering
/// for another, and the word is the hints' again. The hold stays open, and the
/// gate holds the change as every sum does.
#[tokio::test]
async fn the_gate_and_the_balance_agree_on_a_hold_that_lists_no_coin() {
    let (_dir, family, _) = alone().await;
    let short = family.services(BEATEN_AT, false);
    family.named_beaten(&short, &family.competitor).await;
    assert!(proof_kept(&family).await);
    assert_eq!(family.word().await, "conflicted");
    family.change_held("the proof kept").await;

    let replaced = family.services(BEATEN_AT + 60, true);
    family.close_in(&replaced, 1).await;
    assert!(!proof_kept(&family).await, "the proof was let go");
    assert_eq!(family.word().await, "announced", "the hints' word");
    let hold = hold_of(&family.storage, &family.parent).await;
    assert_eq!(hold, ("beaten".to_string(), None));
    family.change_held("the proof let go").await;
}
