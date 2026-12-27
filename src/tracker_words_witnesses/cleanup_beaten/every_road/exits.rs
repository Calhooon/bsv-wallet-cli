//! THE WAY OUT (#746): each cell of the table that is kept is walked to its end
//! by the exit the table names for it, so no payment is kept for ever and no
//! two wait on each other.

use super::*;

/// The time of a pass long after every wait a hold or an ask begins.
const LATER: i64 = 20_000;

impl Cell {
    /// The network's word: a competitor of the parent, its proof at the depth.
    /// What is built on the parent goes with it.
    async fn beaten_at_the_depth(&self) {
        let (s, p) = (&self.b.storage, self.b.parent.as_str());
        let deep = self.b.services(BEATEN_AT + 1, false);
        if self.seen().await.parent != "failed" {
            self.b.cleanup(&deep, true).await;
        }
        // One failed already, or one with no coin row to ask a chain index of.
        if self.seen().await.parent != "failed" || !self.parents_hold_ended("competitor").await {
            failed(s, p).await;
            // As the library leaves one that a competitor beat.
            sqlx::query(
                "UPDATE proven_tx_reqs SET status = 'doubleSpend', \
                   history = json_set(history, '$.competitorsQueued', json(?)) WHERE txid = ?",
            )
            .bind(serde_json::json!([self.b.competitor]).to_string())
            .bind(p)
            .write_on(s)
            .await
            .unwrap();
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

    async fn parents_hold_ended(&self, by: &str) -> bool {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM refusal_holds WHERE txid = ? AND ended_at IS NOT NULL AND ended_by = ?",
        )
        .bind(&self.b.parent)
        .bind(by)
        .fetch_optional(self.b.storage.pool())
        .await
        .unwrap();
        found.is_some()
    }

    /// Every post is answered: the parent is refused, and the child where it
    /// is the one waited for.
    async fn all_refused(&self, child: Child) {
        self.posts.lock().unwrap().clear();
        refused(&self.b.storage, &self.b.parent).await;
        if child.may_be_mined() == Some(Exit::Refusal) {
            refused(&self.b.storage, &self.b.child).await;
        }
    }

    /// The road that ends the parent as it stands now.
    async fn its_own_road(&self) -> Way {
        let now = self.seen().await;
        if now.parents_hold_open {
            Way::ReleaseHeld
        } else if now.parent == "failed" {
            Way::Recheck
        } else {
            Way::AbortServed
        }
    }

    /// Whether nothing of the parent waits any more: it is failed, no hold of
    /// it is open, and its coin is on offer or, `beaten`, another's. The road
    /// of a payment with no coin row left it none.
    async fn over(&self, beaten: bool) -> bool {
        let now = self.seen().await;
        let coin: Option<i64> = sqlx::query_scalar("SELECT 1 FROM outputs WHERE output_id = ?")
            .bind(self.b.coins[1].1)
            .fetch_optional(self.b.storage.pool())
            .await
            .unwrap();
        now.parent == "failed"
            && !now.parents_hold_open
            && (beaten || coin.is_none() || now.parents_coin)
    }
}

/// Walk the kept cell from where `road` left it; what is wrong, in words.
async fn walk(cell: &Cell, (road, child): (Way, Child), nets: &(Net, Net)) -> Option<String> {
    // What the child waits for, then what the parent does.
    let mut exits = vec![match rule(road, cell.parent, child) {
        Answer::Kept(exit) => exit,
        Answer::Ended(_) => return None,
    }];
    if exits == [Exit::OtherRoad] {
        exits = match cell.parent {
            // Over already.
            Parent::BeatenAtDepth => return None,
            Parent::TookAsAncestor | Parent::InFlight => vec![Exit::Refusal],
            _ => Vec::new(),
        };
        exits.extend(child.may_be_mined());
        exits.push(Exit::OtherRoad);
    } else if exits == [Exit::Refusal] && child.may_be_mined() != Some(Exit::Refusal) {
        exits.extend(child.may_be_mined());
    }
    for exit in &exits {
        match exit {
            Exit::Network => {
                cell.beaten_at_the_depth().await;
                let now = cell.seen().await;
                let gone = now.child.as_deref().is_none_or(|word| word == "failed");
                return (!gone || !cell.over(true).await)
                    .then(|| format!("{exits:?} does not end it: {now:?}"));
            }
            Exit::Refusal => cell.all_refused(child).await,
            Exit::ReleaseChild => {
                let said = cell.release(&cell.b.child, &nets.1).await;
                if !matches!(said, crate::refusal_hold::release::Verdict::Released { .. }) {
                    return Some(format!("the child is not released: {said:?}"));
                }
            }
            Exit::OtherRoad => {}
        }
    }
    let way = cell.its_own_road().await;
    cell.drive(way, &nets.0).await;
    let now = cell.seen().await;
    // A coin the retire left to its re-check.
    if now.parent == "failed" && !now.parents_hold_open && !now.parents_coin {
        cell.drive(Way::Recheck, &nets.0).await;
    }
    let ended = cell.over(false).await;
    (!ended).then(|| format!("{exits:?} then {way:?} does not end it: {now:?}"))
}

async fn walk_all(
    pair: (Parent, Child),
    dir: std::path::PathBuf,
    nets: &(Net, Net),
) -> Vec<String> {
    let (parent, child) = pair;
    let planted = plant(parent, child, &dir).await;
    let mut stuck = Vec::new();
    for road in ROADS {
        if matches!(rule(road, parent, child), Answer::Ended(_)) {
            continue;
        }
        let copy = dir.join(format!("{parent:?}-{child:?}-{road:?}.db"));
        let cell = Cell::of(&planted, pair, &copy).await;
        cell.drive(road, &nets.0).await;
        if let Some(why) = walk(&cell, (road, child), nets).await {
            stuck.push(format!("{road:?} | {parent:?} | {child:?}: {why}"));
        }
        drop(cell);
        let _ = std::fs::remove_file(&copy);
    }
    stuck
}

/// The kept cells of `parent`'s part of the table that their exit does not end.
async fn stuck_cells(parent: Parent) -> Vec<String> {
    let asked = Beaten::owned_by(&key().public_key().to_hex(), false, 1).await;
    let nets = (Net::new(Some(asked.parent)).await, Net::new(None).await);
    let nets = std::rc::Rc::new(nets);
    each_child(|child, dir| {
        let nets = nets.clone();
        async move { walk_all((parent, child), dir, &nets).await }
    })
    .await
}

macro_rules! exits {
    ($($name:ident: $parent:ident),* $(,)?) => {
        const WALKED: &[Parent] = &[$(Parent::$parent),*];
        $(#[tokio::test]
        async fn $name() {
            let stuck = stuck_cells(Parent::$parent).await;
            assert!(stuck.is_empty(), "{} stuck cells:\n{}", stuck.len(), stuck.join("\n"));
        })*
    };
}

exits! {
    a_live_payment_ends: Live,
    one_taken_as_an_ancestor_ends: TookAsAncestor,
    one_whose_post_is_in_flight_ends: InFlight,
    a_held_payment_ends: LiveHeld,
    a_failed_held_payment_ends: FailedHeld,
    the_coin_of_a_failed_payment_comes_back: Failed,
    one_beaten_at_the_depth_is_over: BeatenAtDepth,
    one_beaten_short_of_the_depth_ends: BeatenShort,
    one_whose_competitor_was_let_go_ends: BeatenLetGo,
    a_refused_one_whose_competitor_was_let_go_ends: DoubleSpendLetGo,
}

#[test]
fn every_state_of_the_payment_is_walked() {
    assert_eq!(WALKED, PARENTS);
}
