//! THE WAY OUT (#746): each cell of the table that is kept is walked to its end
//! by the exit the table names for it, so no payment is kept for ever and no
//! two wait on each other.

use super::bench::refused;
use super::*;
use crate::refusal_hold::release::Verdict;
use crate::test_support::posts::{offered_again, posted, Said};

/// The time of a pass long after every wait a hold or an ask begins.
const LATER: i64 = 20_000;

/// How the wait of a cell ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    /// The network's word: a competitor of the parent, its proof at the depth;
    /// or, that competitor sought and not found, the parent's own proof.
    Network,
    /// Each post is answered: every broadcaster refuses the payment.
    Refusal,
    /// No post is answered, one offered an age later neither: under `hold` it
    /// is held, and released.
    Timeout,
}

/// The exits a kept cell of `pair` is walked by.
pub(super) fn ways_of((parent, child): Pair) -> Vec<By> {
    let mined = |state: State| state.status == Status::Completed;
    if mined(parent) || child.is_some_and(mined) {
        // Over already: nothing of it waits.
        return Vec::new();
    }
    let network = matches!(parent.rival, Rival::Short | Rival::Deep)
        || parent.waits_for() == Some(Exit::Network) && !released(parent)
        || child.and_then(State::keeps) == Some(Exit::Network);
    if network {
        return vec![By::Network];
    }
    // A sendWith makes a noSend payment `sending`, whose own cells have the rest.
    let offered = |state: State| {
        let unsent = matches!(
            state.status,
            Status::Unsigned | Status::Unprocessed | Status::NoSend
        );
        !unsent
    };
    if offered(parent) && child.is_none_or(offered) {
        vec![By::Refusal, By::Timeout]
    } else {
        vec![By::Refusal]
    }
}

/// A failed one whose competitor was not found again: the operator may release
/// it whatever a broadcaster said of it.
fn released(parent: State) -> bool {
    parent.status == Status::Failed && parent.rival == Rival::LetGo
}

impl Cell<'_> {
    /// The network's word. What is built on the parent goes with it.
    async fn beaten_at_the_depth(&self) {
        let (s, p) = (self.storage(), self.bench.b.parent.as_str());
        let deep = self.bench.deep(self.pair);
        if self.seen().await.parent != "failed" {
            self.bench.found_beaten(p, self.pair, &deep).await;
        }
        // One failed already, or one with no coin row to ask a chain index of.
        if self.seen().await.parent != "failed" || !self.hold_ended("competitor").await {
            self.bench.recorded_beaten(p).await;
        }
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::beaten::open(s, now).await.unwrap();
        for at in [now + LATER, now + 2 * LATER, now + 3 * LATER] {
            crate::refusal_hold::close_ended(s, &deep, &tick(), at)
                .await
                .unwrap();
        }
        run_sweep(s, &deep, true, (30, &tick())).await.unwrap();
    }

    /// The parent's own proof, as the library writes it.
    async fn mined(&self) {
        for sql in [
            "UPDATE transactions SET status = 'completed' WHERE txid = ?",
            "UPDATE proven_tx_reqs SET status = 'completed' WHERE txid = ?",
        ] {
            write(self.storage(), sql, &self.bench.b.parent).await;
        }
        let now = chrono::Utc::now().timestamp() + LATER;
        crate::refusal_hold::close_ended(self.storage(), &self.services, &tick(), now)
            .await
            .unwrap();
    }

    async fn hold_ended(&self, by: &str) -> bool {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM refusal_holds WHERE txid = ? AND ended_at IS NOT NULL AND ended_by = ?",
        )
        .bind(&self.bench.b.parent)
        .bind(by)
        .fetch_optional(self.storage().pool())
        .await
        .unwrap();
        found.is_some()
    }

    /// Whether nothing of the parent waits any more: it is failed, no hold of
    /// it is open, and its coin is on offer or, `beaten`, another's. The road
    /// of a payment with no coin row left it none.
    async fn over(&self, beaten: bool) -> bool {
        let now = self.seen().await;
        let coin: Option<i64> = sqlx::query_scalar("SELECT 1 FROM outputs WHERE output_id = ?")
            .bind(self.bench.b.coins[1].1)
            .fetch_optional(self.storage().pool())
            .await
            .unwrap();
        now.parent == "failed"
            && !now.parents_hold_open
            && (beaten || coin.is_none() || now.parents_coin)
    }

    /// The last word of `txid`, which stands: a refusal, or silence at two
    /// offers an age apart.
    async fn answered(&self, txid: &str, by: By) {
        let s = self.storage();
        if by == By::Refusal {
            refused(s, txid).await;
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let silent = [(ARCADE, Said::Silent)];
        // The library's record of a call that erred: silent.
        let silence = serde_json::json!({"dirty": false,
            "words": {ARCADE: {"answer": null, "keepsNothing": false}}});
        sqlx::query(
            "UPDATE proven_tx_reqs SET history = json_set(history, '$.posts', json(?)) \
             WHERE txid = ?",
        )
        .bind(silence.to_string())
        .bind(txid)
        .write_on(s)
        .await
        .unwrap();
        posted(s, txid, now - 7_200, &silent).await;
        offered_again(s, txid, now - 60, &silent).await;
    }

    async fn held(&self, txid: &str) -> bool {
        crate::refusal_hold::is_held(self.storage().pool(), txid)
            .await
            .unwrap()
    }

    /// End `txid`, which waits for no word of the network, by its own roads: a
    /// live one is held where it is found absent and released, or aborted
    /// where every broadcaster refused it; a failed one that nobody ended is
    /// held by the road that it keeps something from (the re-check of a locked
    /// coin, or the end of the payment it is built on), and released. What
    /// stands in the way, in words.
    async fn end(&self, txid: &str, state: State, (by, net): (By, &Net)) -> Option<String> {
        let word = |txid: String| async move {
            let pool = self.storage().pool();
            let word = crate::store::refusal_hold::tx_status(pool, &txid).await;
            word.unwrap()
        };
        let stands = word(txid.to_string()).await.as_deref() != Some("failed");
        let posted = matches!(state.status, Status::Sending | Status::Unproven)
            || state.status == Status::NoSend && state.word != Word::None;
        if stands && (posted || self.held(txid).await) {
            self.answered(txid, by).await;
            if by == By::Timeout && !self.held(txid).await {
                let holding = Holding::new(RefusedPaymentCoins::Hold, Road::CleanupAbandoned);
                self.cleanup_absent(txid, holding).await;
            }
        }
        if !stands {
            if state.word == Word::InFlight {
                self.answered(txid, by).await;
            }
            self.checks_at("-1 hour").await;
            self.sweep().await;
            let parent = self.bench.b.parent.as_str();
            if !self.held(txid).await && txid != parent {
                if self.held(parent).await {
                    self.release(parent, net).await;
                } else {
                    self.abort(parent.to_string()).await;
                }
            }
        }
        if self.held(txid).await {
            let said = self.release(txid, net).await;
            if !matches!(said, Verdict::Released(_) | Verdict::Closed(_)) {
                return Some(format!("not released: {said:?}"));
            }
        }
        None
    }
}

/// Walk the kept cell from where its road left it; what is wrong, in words.
pub(super) async fn walk(bench: &Bench, pair: Pair, by: By, nets: &Nets) -> Option<String> {
    let (parent, child) = pair;
    let cell = Cell::of(bench, pair).await;
    cell.posts.lock().unwrap().clear();
    let (p, c) = (bench.b.parent.as_str(), bench.b.child.as_str());
    if by == By::Network {
        if matches!(parent.rival, Rival::LetGo | Rival::LetGoHeldBefore) {
            cell.mined().await;
            let now = cell.seen().await;
            let over = now.parent == "completed" && !now.parents_hold_open;
            return (!over).then(|| format!("its own proof does not end it: {now:?}"));
        }
        cell.beaten_at_the_depth().await;
        let now = cell.seen().await;
        let gone = now.child.as_deref().is_none_or(|word| word == "failed");
        return (!gone || !cell.over(true).await).then(|| format!("not ended: {now:?}"));
    }
    if let Some(child) = child {
        // The close step opens again the hold of one that is live after its
        // release, and that hold ends first.
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::close_ended(&bench.b.storage, &cell.services, &tick(), now)
            .await
            .unwrap();
        if child.rival == Rival::Deep {
            // The pass that finds it beaten, and the close of its hold.
            if cell.seen().await.child.as_deref() != Some("failed") {
                bench.found_beaten(c, pair, &cell.services).await;
            }
            let now = chrono::Utc::now().timestamp() + LATER;
            crate::refusal_hold::close_ended(&bench.b.storage, &cell.services, &tick(), now)
                .await
                .unwrap();
        } else if child.keeps().is_some() || cell.held(c).await {
            if let Some(why) = cell.end(c, child, (by, &nets.all)).await {
                return Some(format!("the child: {why}"));
            }
        }
        if cell.seen().await.child.as_deref() != Some("failed") {
            // Never held: its owner's abort. One not signed yet has no txid.
            let named: Option<String> =
                sqlx::query_scalar("SELECT reference FROM transactions WHERE transaction_id = ?")
                    .bind(bench.child_row)
                    .fetch_optional(bench.b.storage.pool())
                    .await
                    .unwrap();
            cell.abort(named.unwrap()).await;
        }
    }
    if let Some(why) = cell.end(p, parent, (by, &nets.parent)).await {
        return Some(why);
    }
    if cell.seen().await.parent != "failed" {
        cell.drive(Way::AbortServed, &nets.parent).await;
    }
    // A coin the retire left to its re-check.
    if !cell.seen().await.parents_coin {
        cell.drive(Way::Recheck, &nets.parent).await;
    }
    // One that no row names the spender of.
    if !cell.seen().await.parents_coin {
        cell.drive(Way::BackOn, &nets.parent).await;
    }
    let now = cell.seen().await;
    (!cell.over(false).await).then(|| format!("not ended: {now:?}"))
}
