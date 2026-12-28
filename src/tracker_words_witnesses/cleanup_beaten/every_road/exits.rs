//! THE WAY OUT (#746): each cell of the table that is kept is walked to its end
//! by the exit the table names for it, so no payment is kept for ever and no
//! two wait on each other.

use super::bench::{refused, ASKED_OUT};
use super::*;
pub(super) use crate::refusal_hold::release::Verdict;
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
    if mined(parent) && parent.hold == Hold::Open && parent.rival == Rival::Short {
        return vec![By::Network];
    }
    if mined(parent) || child.is_some_and(mined) {
        // Over already: nothing of it waits.
        return Vec::new();
    }
    let network = looked_for(parent)
        || parent.waits_for() == Some(Exit::Network) && !released(parent)
        || child.and_then(State::keeps) == Some(Exit::Network)
        // Held where it keeps something, and its competitor is looked for.
        || child.is_some_and(|child| {
            child.hold == Hold::EndedUnproven && child.waits_for() == Some(Exit::Network)
        });
    if network {
        return vec![By::Network];
    }
    // A sendWith makes a noSend payment `sending`, whose own cells have the rest.
    let offered = |state: State| !state.unsent();
    if offered(parent) && child.is_none_or(offered) {
        vec![By::Refusal, By::Timeout]
    } else {
        vec![By::Refusal]
    }
}

/// Whether the network still has a word to say of the competitor of `state`.
fn looked_for(state: State) -> bool {
    matches!(
        state.rival,
        Rival::Short | Rival::Deep | Rival::Replaced | Rival::Named
    ) && state.hold != Hold::EndedUnproven
        && !state.name_forgotten()
}

/// Whether its competitor is asked for no more, or was never named, so that none
/// is found.
fn asked_out(state: State) -> bool {
    matches!(state.rival, Rival::LetGo | Rival::LetGoHeldBefore)
        || state.hold == Hold::EndedUnproven && state.rival == Rival::None
}

/// A failed one whose competitor was not found again: the operator may release
/// it whatever a broadcaster said of it. One whose hold its own proof ended has
/// none to release, and a proof of it comes again; one taken after its release
/// waits for the network as any other failed payment that a broadcaster took.
fn released(parent: State) -> bool {
    parent.status == Status::Failed
        && parent.hold != Hold::EndedProof
        && !parent.place.since_the_release()
        && !parent.taken_over_its_name()
        && matches!(
            parent.rival,
            Rival::Asked | Rival::LetGo | Rival::LetGoHeldBefore
        )
}

impl Cell<'_> {
    /// One beaten under an earlier version is asked about by no road until it is
    /// held, and the network's word reaches it by that hold alone: where it keeps
    /// a coin, or the held payment it is built on, a road holds it. What is not, in
    /// words.
    async fn held_by_a_road(&self, net: &Net) -> Option<String> {
        let (parent, child) = self.pair;
        let left =
            |state: State| state.status == Status::Failed && state.hold == Hold::EndedUnproven;
        // One whose own competitor is looked for ends by that, and lets this one go.
        let childs = child
            .filter(|child| !looked_for(*child))
            .and_then(State::keeps)
            == Some(Exit::Network);
        if left(parent) && (childs || parent.waits_for() == Some(Exit::Network)) {
            self.checks_at("-1 hour").await;
            self.sweep().await;
            // Or a chain index says that its coin went to another, and nothing of
            // it is left to free.
            let gone: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM locked_input_checks WHERE output_id = ? \
                   AND last_verdict LIKE 'spent%'",
            )
            .bind(self.bench.b.coins[1].1)
            .fetch_optional(self.storage().pool())
            .await
            .unwrap();
            let held = gone.is_some() || self.held(&self.bench.b.parent).await;
            return (!held).then(|| "beaten before, no road holds it".to_string());
        }
        if childs && child.is_some_and(left) && parent.hold == Hold::Open && !looked_for(parent) {
            self.release(&self.bench.b.parent, net).await;
            let held = self.held(&self.bench.b.child).await;
            return (!held).then(|| "the child, beaten before: no road holds it".to_string());
        }
        None
    }

    /// The network's word. What is built on the parent goes with it.
    async fn beaten_at_the_depth(&self) {
        let (s, p) = (self.storage(), self.bench.b.parent.as_str());
        let deep = self.bench.deep(self.pair, p);
        let childs = self.bench.deep(self.pair, &self.bench.b.child);
        if self.pair.0.status == Status::Completed {
            let now = chrono::Utc::now().timestamp() + LATER;
            crate::refusal_hold::close_ended(s, &deep, &tick(), now)
                .await
                .unwrap();
            return;
        }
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
        // A hold that the sweep opened where something waits on the payment.
        crate::refusal_hold::close_ended(s, &deep, &tick(), now + 3 * LATER + 1)
            .await
            .unwrap();
        run_sweep(s, &deep, true, (30, &tick())).await.unwrap();
        // What the sweep ended, or its own competitor beat.
        for at in [now + 4 * LATER, now + 5 * LATER] {
            crate::refusal_hold::close_ended(s, &childs, &tick(), at)
                .await
                .unwrap();
        }
        // What the last sweep held, by the competitor of the parent.
        crate::refusal_hold::close_ended(s, &deep, &tick(), now + 5 * LATER + 1)
            .await
            .unwrap();
        // One that was never sent by itself is its owner's to end.
        if self.pair.1.is_some_and(State::unsent) {
            self.abort_the_child().await;
        }
    }

    /// The same word of what is built on the parent alone.
    async fn child_beaten_at_the_depth(&self) {
        let (s, c) = (self.storage(), self.bench.b.child.as_str());
        if !self.pair.1.is_some_and(looked_for) {
            self.bench.recorded_beaten(c).await;
        }
        let childs = self.bench.much_later(self.pair, c);
        let now = chrono::Utc::now().timestamp();
        crate::refusal_hold::beaten::open(s, now).await.unwrap();
        for at in [now + 6 * LATER, now + 7 * LATER, now + 8 * LATER] {
            crate::refusal_hold::close_ended(s, &childs, &tick(), at)
                .await
                .unwrap();
        }
    }

    /// Its owner's abort of what is built on the payment, by its reference:
    /// one not signed yet has no txid.
    async fn abort_the_child(&self) {
        let named: Option<String> =
            sqlx::query_scalar("SELECT reference FROM transactions WHERE transaction_id = ?")
                .bind(self.bench.child_row)
                .fetch_optional(self.storage().pool())
                .await
                .unwrap();
        self.abort(named.unwrap()).await;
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

    pub(super) async fn hold_ended(&self, by: &str) -> bool {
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
            || state.unsent() && state.word != Word::None;
        if stands && (posted || self.held(txid).await) {
            self.answered(txid, by).await;
            // An `unproven` one is no abort's: it ends by its absence.
            let absent = by == By::Timeout || state.status == Status::Unproven;
            if absent && !self.held(txid).await {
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
    let mut cell = Cell::of(bench, pair).await;
    cell.posts.lock().unwrap().clear();
    let (p, c) = (bench.b.parent.as_str(), bench.b.child.as_str());
    if by == By::Network {
        if let Some(why) = cell.held_by_a_road(&nets.all).await {
            return Some(why);
        }
        // Its competitor is asked for no more.
        if asked_out(parent) || parent.rival == Rival::Asked && parent.hold != Hold::Open {
            cell.mined().await;
            let now = cell.seen().await;
            let over = now.parent == "completed" && !now.parents_hold_open;
            return (!over).then(|| format!("its own proof does not end it: {now:?}"));
        }
        cell.beaten_at_the_depth().await;
        let stands = child.is_some() && cell.seen().await.child.as_deref() != Some("failed");
        if parent.place == Place::Purged && (stands || cell.held(p).await) {
            // With no request nothing of its own is looked for: what it is held
            // for goes by a competitor of that one's.
            cell.child_beaten_at_the_depth().await;
        }
        let now = cell.seen().await;
        if parent.status == Status::Completed {
            return now
                .parents_hold_open
                .then(|| format!("its hold stays: {now:?}"));
        }
        let left = now.childs_hold_open;
        // The library ends what is built on a beaten payment by that one's request,
        // and a purged one names nobody that beat it: each is the operator's.
        if left && (parent.place == Place::Purged || child.is_some_and(State::name_forgotten)) {
            cell.services = bench.deep(pair, p);
            let said = cell.release(c, &nets.all).await;
            return (!matches!(said, Verdict::Released(_)))
                .then(|| format!("the child: not released: {said:?}"));
        }
        if left && child.is_some_and(asked_out) {
            // Its own competitor was never found, and is asked for until the
            // asking is over: the operator's.
            let asked = bench.deep(pair, c);
            let now = chrono::Utc::now().timestamp();
            for n in 6..6 + ASKED_OUT {
                let at = now + (LATER << n);
                crate::refusal_hold::close_ended(&bench.b.storage, &asked, &tick(), at)
                    .await
                    .unwrap();
            }
            let said = cell.release(c, &nets.all).await;
            return (!matches!(said, Verdict::Released(_)))
                .then(|| format!("the child: not released: {said:?}"));
        }
        if left {
            return Some(format!("the child's hold is left open: {now:?}"));
        }
        let gone = now.child.as_deref().is_none_or(|word| word == "failed");
        if gone && now.parents_hold_open && parent.place == Place::Purged {
            // Held for what it kept, which is over: the operator's.
            let said = cell.release(p, &nets.all).await;
            return (!matches!(said, Verdict::Released(_)))
                .then(|| format!("not released: {said:?}"));
        }
        return (!gone || !cell.over(true).await).then(|| format!("not ended: {now:?}"));
    }
    // The close step opens again the hold of one that is live, or was taken, after
    // its release, and that hold ends first.
    let now = chrono::Utc::now().timestamp();
    crate::refusal_hold::close_ended(&bench.b.storage, &cell.services, &tick(), now)
        .await
        .unwrap();
    if let Some(child) = child {
        if looked_for(child) {
            // The pass that finds it beaten, and the close of its hold.
            let deep = bench.deep(pair, c);
            if cell.seen().await.child.as_deref() != Some("failed") {
                bench.found_beaten(c, pair, &deep).await;
            }
            let now = chrono::Utc::now().timestamp();
            for at in [now + LATER, now + 2 * LATER, now + 3 * LATER] {
                crate::refusal_hold::close_ended(&bench.b.storage, &deep, &tick(), at)
                    .await
                    .unwrap();
            }
            if cell.seen().await.child.as_deref() != Some("failed") {
                bench.found_beaten(c, pair, &deep).await;
            }
            // It stands from now on.
            let rival = Rival::Deep;
            cell.services = bench.services((parent, Some(State { rival, ..child })));
        } else if child.keeps().is_some() || cell.held(c).await {
            if let Some(why) = cell.end(c, child, (by, &nets.all)).await {
                return Some(format!("the child: {why}"));
            }
        }
        if cell.seen().await.child.as_deref() != Some("failed") {
            // Never held: its owner's abort, once every broadcaster refuses one
            // that waited for this parent.
            if child.waits_for() == Some(Exit::Refusal) && by == By::Refusal {
                cell.answered(c, by).await;
            }
            cell.abort_the_child().await;
        }
    }
    // Where the first try is refused for what is built on the payment, that one
    // is held by then: it ends, and then the payment.
    for last in [false, true] {
        let mut why = cell.end(p, parent, (by, &nets.parent)).await;
        if why.is_none() && cell.seen().await.parent != "failed" {
            cell.drive(Way::AbortServed, &nets.parent).await;
        }
        let ended = why.is_none() && cell.seen().await.parent == "failed";
        let Some(child) = child.filter(|_| !last && !ended) else {
            match why.take() {
                Some(why) => return Some(why),
                None => break,
            }
        };
        if let Some(why) = cell.end(c, child, (by, &nets.all)).await {
            return Some(format!("the child: {why}"));
        }
    }
    // A coin the retire left to its re-check.
    if !cell.seen().await.parents_coin {
        cell.drive(Way::Recheck, &nets.parent).await;
    }
    // One that no row names the spender of: the first look holds a payment that was
    // answered of since, and that hold is released.
    if !cell.seen().await.parents_coin {
        cell.drive(Way::BackOn, &nets.parent).await;
        if cell.held(p).await {
            cell.release(p, &nets.parent).await;
            cell.drive(Way::BackOn, &nets.parent).await;
        }
    }
    // Or it held what is built on the payment, for that one's own coin: it ends, and
    // the coin comes back at the next look.
    if !cell.seen().await.parents_coin && child.is_some() && cell.held(c).await {
        cell.release(c, &nets.all).await;
        cell.drive(Way::Recheck, &nets.parent).await;
        cell.drive(Way::BackOn, &nets.parent).await;
    }
    let now = cell.seen().await;
    (!cell.over(false).await).then(|| format!("not ended: {now:?}"))
}
