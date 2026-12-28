//! SHAPES beyond one parent and one child (#746), for the cells where the
//! rule's answer could differ: a payment two away (a taken one built on an
//! ended one built on the payment), one with two parents, a root that a road
//! climbs to over more than one payment, a failed child whose coins are still
//! locked, and a hold that reads `competitor` with no proof behind it. And what
//! the wallet library's record keeps of a take that a later refusal follows.

use super::*;
use crate::retire_guard::{kept_above, MayBeMined};
use bsv_wallet_toolbox::services::mock::MockResponse;
use bsv_wallet_toolbox::services::{PostBeefResult, PostTxResultForTxid};
use bsv_wallet_toolbox::MonitorStorage;

const ENDED: State = State::of(Status::Failed, Hold::EndedOperator, Word::Refused);
const RETIRED: State = State::of(Status::Failed, Hold::Retired, Word::Refused);
const ORPHAN: State = State::of(Status::Sending, Hold::None, Word::Orphan);

impl Bench {
    /// One more payment of ours, built on the outputs `spends`, each a
    /// transaction's first: its txid and its own output's id.
    async fn built_on(&self, spends: &[(&str, i64)]) -> (String, i64) {
        let basket: i64 = sqlx::query_scalar("SELECT basket_id FROM outputs WHERE output_id = ?")
            .bind(self.b.coins[0].1)
            .fetch_one(self.b.storage.pool())
            .await
            .unwrap();
        let from: Vec<(&str, u32)> = spends.iter().map(|(txid, _)| (*txid, 0)).collect();
        let raw = raw_tx(&from, &[(500, p2pkh([9; 20]))]);
        let ids: Vec<i64> = spends.iter().map(|(_, id)| *id).collect();
        let output = self.b.unsent(basket, &raw, &ids).await;
        self.b.storage.index_inputs_again().await.unwrap();
        (txid_of(&raw), output)
    }

    async fn output_of(&self, txid: &str) -> i64 {
        sqlx::query_scalar("SELECT output_id FROM outputs WHERE txid = ? AND vout = 0")
            .bind(txid)
            .fetch_one(self.b.storage.pool())
            .await
            .unwrap()
    }

    async fn status(&self, txid: &str) -> String {
        super::super::super::tx_status(&self.b.storage, txid).await
    }
}

/// THE FACT OF THE STORE, where a shape drives a road by its own name.
async fn none_on_offer(bench: &Bench, at: &str) {
    let wrong = wrongly_on_offer(&bench.b.storage).await;
    assert!(wrong.is_empty(), "{at}: {wrong:?}");
}

/// Every road on the parent of the store `bench` keeps, planted from `pair`:
/// what ended, by road.
async fn driven(bench: &mut Bench, pair: Pair) -> Vec<(Way, bool, bool)> {
    let net = Net::new(Some(bench.b.parent.clone())).await;
    let mut out = Vec::new();
    for road in ROADS {
        bench.put_back(Snapshot::Pair).await;
        let cell = Cell::of(bench, pair).await;
        cell.stage(road).await;
        let before = cell.seen().await;
        cell.drive(road, &net).await;
        let after = cell.seen().await;
        let child = pair.1.is_some_and(|one| child_ended(one, &before, &after));
        out.push((road, parent_ended(pair.0, &before, &after), child));
    }
    out
}

/// A GRANDCHILD: a broadcaster took a payment built on an ended child. It was
/// handed the whole chain, so neither the payment nor the child gives a coin
/// back on any road, but where the payment is beaten at the depth: nothing built
/// on it can be mined then, whoever took it, and the child's coin has a way back.
#[tokio::test]
async fn a_taken_grandchild_keeps_the_payment_under_an_ended_child() {
    for parent in PARENT_KINDS {
        for middle in [ENDED, RETIRED, FAILED] {
            let mut bench = Bench::new().await;
            let pair = (parent, Some(middle));
            bench.plant(pair).await;
            let c = bench.b.child.clone();
            let (g, _) = bench.built_on(&[(&c, bench.output_of(&c).await)]).await;
            answered_on_record(&bench.b.storage, &g, ARCADE, "success", false).await;
            bench.keep(Snapshot::Pair).await;
            let mut freed = false;
            for (road, ended, child) in driven(&mut bench, pair).await {
                freed |= child;
                let kept = matches!(rule(road, parent, Some(TAKEN)), Answer::Kept(_));
                assert!(kept || !ended, "{road:?} | {parent:?}: no rule keeps it");
                assert!(!ended, "{road:?} | {parent:?} | {middle:?}: ENDED");
                assert!(
                    !child || parent.dead(),
                    "{road:?} | {parent:?} | {middle:?}: the CHILD's coin"
                );
            }
            assert_eq!(freed, parent.dead(), "{parent:?} | {middle:?}: freed");
        }
    }
}

/// A payment WITH TWO PARENTS keeps both where a broadcaster took it, and
/// goes with the one that is beaten at the depth, the other judged by itself.
#[tokio::test]
async fn a_payment_with_two_parents_keeps_both_or_goes_with_the_beaten_one() {
    for (word, taken) in [("success", true), ("doubleSpend", true), ("465", false)] {
        let mut bench = Bench::new().await;
        // The child of the pair is the second parent: failed, and its other
        // parent, the pair's own, failed too.
        let pair = (FAILED, Some(ENDED));
        bench.plant(pair).await;
        let (p, c) = (bench.b.parent.clone(), bench.b.child.clone());
        let coins = [
            (p.as_str(), bench.output_of(&p).await),
            (c.as_str(), bench.output_of(&c).await),
        ];
        let (x, _) = bench.built_on(&coins).await;
        answered_on_record(&bench.b.storage, &x, ARCADE, word, !taken).await;
        bench.keep(Snapshot::Pair).await;
        for parent in [&p, &c] {
            let kept = kept_above(&bench.b.storage, parent).await.unwrap();
            assert_eq!(kept.is_some(), taken, "{word}: {kept:?}");
        }
        for (road, ended, _) in driven(&mut bench, pair).await {
            assert!(!(taken && ended), "{road:?}: {word}: ENDED");
        }
    }
    // The pair's own parent beaten at the depth: what is built on it goes,
    // though it was taken and has another parent; that one stands or ends by
    // its own record.
    let mut bench = Bench::new().await;
    let beaten = State {
        rival: Rival::Deep,
        ..State::of(Status::Failed, Hold::EndedCompetitor, Word::Refused)
    };
    bench.plant((beaten, None)).await;
    let p = bench.b.parent.clone();
    let coin = bench.b.coins[2].clone();
    let (other, change) = bench.built_on(&[(coin.0.as_str(), coin.1)]).await;
    bench::refused(&bench.b.storage, &other).await;
    let spends = [
        (p.as_str(), bench.output_of(&p).await),
        (other.as_str(), change),
    ];
    let (x, _) = bench.built_on(&spends).await;
    answered_on_record(&bench.b.storage, &x, ARCADE, "success", false).await;
    let cell = Cell::of(&bench, (beaten, None)).await;
    cell.drive(Way::Sweep, &Net::new(None).await).await;
    assert_eq!(bench.status(&x).await, "failed", "it can never be mined");
    assert_eq!(bench.status(&other).await, "sending", "nobody judged it");
    let kept = kept_above(&bench.b.storage, &other).await.unwrap();
    assert_eq!(kept, None, "beaten at the depth, it keeps nobody");
    let own = crate::retire_guard::root_kept(&bench.b.storage, &x, false).await;
    assert_eq!(own.unwrap(), None, "nor a coin of its own");
}

/// A ROOT THAT IS CLIMBED TO, two payments down: the road starts at a payment
/// that it may end, and its root is judged by its own words. An orphan between
/// the two is mined with that root or not at all, so it keeps no root; as the
/// root itself it waits for a parent this wallet does not have, and stands.
#[tokio::test]
async fn a_root_that_a_road_climbs_to_is_asked_itself() {
    for (root, middle, goes) in [
        (LIVE, LIVE, true),
        (LIVE, ORPHAN, true),
        (ORPHAN, LIVE, false),
        (TAKEN, LIVE, false),
        (TAKEN, ORPHAN, false),
        (FAILED_HELD, LIVE, false),
    ] {
        let mut bench = Bench::new().await;
        let pair = (root, Some(middle));
        bench.plant(pair).await;
        let c = bench.b.child.clone();
        let (g, _) = bench.built_on(&[(&c, bench.output_of(&c).await)]).await;
        bench::refused(&bench.b.storage, &g).await;
        let cell = Cell::of(&bench, pair).await;
        let before = cell.seen().await;
        cell.retire_from(&g).await;
        none_on_offer(&bench, "climbed").await;
        let after = cell.seen().await;
        let ended = parent_ended(root, &before, &after);
        assert_eq!(ended, goes, "{root:?} | {middle:?}: {after:?}");
        // The orphan goes with the root alone.
        let orphan = child_ended(middle, &before, &after);
        assert!(goes || !(orphan && middle == ORPHAN), "{root:?}: {after:?}");
    }
}

/// A failed child whose own coins are still locked keeps the payment as one
/// whose coins came back does: which it is says nothing of who may mine it.
#[tokio::test]
async fn a_failed_child_keeps_the_payment_with_its_coins_locked_too() {
    let words = [Word::Took, Word::Contends, Word::Unanswered];
    let mut children: Vec<State> = words
        .map(|w| State::of(Status::Failed, Hold::None, w))
        .into();
    children.push(FAILED_HELD);
    for parent in [LIVE, FAILED, LET_GO] {
        for child in &children {
            let mut bench = Bench::new().await;
            let pair = (parent, Some(*child));
            bench.plant(pair).await;
            for id in [bench.output_of(&bench.b.parent).await, bench.b.coins[2].1] {
                sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
                    .bind(bench.child_row)
                    .bind(id)
                    .write_on(&bench.b.storage)
                    .await
                    .unwrap();
            }
            bench.keep(Snapshot::Pair).await;
            for (road, ended, gone) in driven(&mut bench, pair).await {
                assert!(!ended, "{road:?} | {parent:?} | {child:?}: ENDED");
                assert!(!gone, "{road:?} | {parent:?} | {child:?}: the CHILD's coin");
            }
        }
    }
}

/// A hold that reads `competitor` says that nothing built on its payment can be
/// mined, so only a proof at the depth writes it. The first open of a store by
/// a version that keeps holds writes it for each payment an earlier version
/// recorded beaten, and the open of a beaten payment's hold that has no coin to
/// keep does: neither read a proof, and neither is taken for one.
#[tokio::test]
async fn a_hold_ended_without_a_proof_is_not_taken_for_one() {
    for reason in [
        "beaten under an earlier version: left as it was",
        "beaten, and neither it nor what is built on it spent a coin of this wallet or left it unspent change",
    ] {
        let mut bench = Bench::new().await;
        let pair = (FAILED, Some(TAKEN));
        bench.plant(pair).await;
        sqlx::query(
            "INSERT INTO refusal_holds (txid, opened_at, road, reason, held_inputs, \
               held_satoshis, ended_at, ended_by) VALUES (?, 1, 'beaten', ?, 0, 0, 1, 'competitor')",
        )
        .bind(&bench.b.parent)
        .bind(reason)
        .write_on(&bench.b.storage)
        .await
        .unwrap();
        bench.keep(Snapshot::Pair).await;
        let net = Net::new(Some(bench.b.parent.clone())).await;
        for road in [Way::Recheck, Way::Sweep, Way::BackOn] {
            bench.put_back(Snapshot::Pair).await;
            let cell = Cell::of(&bench, pair).await;
            cell.stage(road).await;
            let before = cell.seen().await;
            cell.drive(road, &net).await;
            let after = cell.seen().await;
            assert!(!parent_ended(pair.0, &before, &after), "{road:?}: {reason}");
            assert!(!child_ended(TAKEN, &before, &after), "{road:?}: {reason}");
        }
        // Kept, it is not kept for ever: the network's word ends both.
        let nets = Nets {
            parent: Net::new(Some(bench.b.parent.clone())).await,
            all: Net::new(None).await,
        };
        bench.keep(Snapshot::Driven).await;
        let stuck = Box::pin(exits::walk(&bench, pair, exits::By::Network, &nets)).await;
        assert_eq!(stuck, None, "{reason}");
    }
}

/// WHAT THE STATES LEAVE OUT of a payment never handed over by itself
/// ([`state`]): no road opens a hold of it, whatever is built on it, and the
/// pass that finds a payment beaten looks for no competitor of one.
#[tokio::test]
async fn no_road_holds_a_payment_that_was_never_handed_over() {
    let unsent = [Status::Unprocessed, Status::NoSend, Status::NonFinal];
    for status in unsent {
        let one = State::of(status, Hold::None, Word::None);
        for pair in [
            (one, None),
            (one, Some(LIVE)),
            (one, Some(TAKEN)),
            (LIVE, Some(one)),
            (FAILED, Some(one)),
        ] {
            let mut bench = Bench::new().await;
            bench.plant(pair).await;
            let of = match pair.0 == one {
                true => bench.b.parent.clone(),
                false => bench.b.child.clone(),
            };
            let nets = Nets {
                parent: Net::new(Some(bench.b.parent.clone())).await,
                all: Net::new(None).await,
            };
            let recorded = |bench: &Bench| {
                let (pool, of) = (bench.b.storage.pool().clone(), of.clone());
                async move {
                    sqlx::query_scalar::<_, i64>(
                        "SELECT (SELECT COUNT(*) FROM refusal_holds WHERE txid = ?1) + \
                           (SELECT COUNT(*) FROM tracker_states \
                             WHERE txid = ?1 AND verdict IS NOT NULL)",
                    )
                    .bind(of)
                    .fetch_one(&pool)
                    .await
                    .unwrap()
                }
            };
            for road in ROADS {
                bench.put_back(Snapshot::Pair).await;
                let cell = Cell::of(&bench, pair).await;
                cell.stage(road).await;
                cell.drive(road, &nets.parent).await;
                assert_eq!(recorded(&bench).await, 0, "{road:?} | {pair:?}");
            }
            bench.put_back(Snapshot::Pair).await;
            let deep = bench.deep(pair, &of);
            bench.found_beaten(&of, pair, &deep).await;
            assert_eq!(recorded(&bench).await, 0, "found beaten | {pair:?}");
        }
    }
}

/// WHAT THE STATES LEAVE OUT of a payment whose record says that a road judged
/// it: the library writes its post record anew at each post, so a word that
/// comes later takes the mark off.
#[tokio::test]
async fn a_later_post_takes_the_mark_of_a_judged_end_off() {
    let mut bench = Bench::new().await;
    bench.plant((RETIRED, None)).await;
    let (s, p) = (bench.b.storage.clone(), bench.b.parent.clone());
    let marked = || async {
        let history = crate::store::history_of(s.pool(), &p).await.unwrap();
        crate::store::refusal_hold::judged_mark(&history.unwrap())
    };
    assert!(marked().await, "as the retire left it");
    for sql in [
        "UPDATE transactions SET status = 'sending' WHERE txid = ?",
        "UPDATE proven_tx_reqs SET status = 'unsent', updated_at = '2026-01-01T00:00:00+00:00' \
         WHERE txid = ?",
    ] {
        write(&s, sql, &p).await;
    }
    posted(&bench, vec![answered(&[&p], true)]).await;
    assert!(!marked().await, "a post was reported since");
}

/// The broadcaster's answer to a post about each of `about`: taken, or refused
/// and not kept.
fn answered(about: &[&str], taken: bool) -> PostBeefResult {
    use crate::test_support::posts::{result, Said};
    use bsv_wallet_toolbox::services::Holding as Keeps;
    let of = |txid: &&str| PostTxResultForTxid {
        status: if taken { "success" } else { "465" }.to_string(),
        holding: if taken {
            Keeps::Holds
        } else {
            Keeps::DoesNotHold
        },
        ..result(ARCADE, txid, Said::Refused).txid_results.remove(0)
    };
    PostBeefResult {
        name: ARCADE.to_string(),
        status: if taken { "success" } else { "error" }.to_string(),
        txid_results: about.iter().map(of).collect(),
        error: None,
        notes: Vec::new(),
    }
}

/// The library's send pass over what is due, its broadcasters answering this.
async fn posted(bench: &Bench, answers: Vec<PostBeefResult>) {
    let services = MockWalletServices::builder()
        .post_beef_response(MockResponse::Success(answers))
        .build();
    let storage = &bench.b.storage;
    storage.set_services(std::sync::Arc::new(services));
    let pass = MonitorStorage::send_waiting_transactions(storage, std::time::Duration::ZERO);
    pass.await.unwrap();
}

/// THE LIBRARY'S RECORD FORGETS A TAKE. A broadcaster takes a payment carried
/// in the post of its child, and refuses a later post of the payment alone: the
/// record then says "refused, keeps nothing" and nothing of the take. The
/// child's own record says it still, and the child keeps the payment: no road
/// ends it.
#[tokio::test]
async fn a_carried_take_that_a_later_refusal_overwrites_is_kept_by_its_child() {
    let mut bench = Bench::new().await;
    let (p, c) = (bench.b.parent.clone(), bench.b.child.clone());
    let s = bench.b.storage.clone();
    let word = |txid: String| {
        let s = s.clone();
        async move {
            let history = crate::store::history_of(s.pool(), &txid).await.unwrap();
            let history: serde_json::Value = serde_json::from_str(&history.unwrap()).unwrap();
            history["posts"].clone()
        }
    };
    // The parent waits for its child's post.
    write(
        &s,
        "UPDATE proven_tx_reqs SET status = 'unprocessed' WHERE txid = ?",
        &p,
    )
    .await;
    posted(&bench, vec![answered(&[&p, &c], true)]).await;
    let carried = word(p.clone()).await;
    let took = serde_json::json!({"answer": "success", "keepsNothing": false});
    assert_eq!(carried["words"][ARCADE], took);
    assert_eq!(carried["dirty"], true, "as a take a later post masks");

    // Offered again by itself, once that is due.
    write(
        &s,
        "UPDATE proven_tx_reqs SET status = 'unsent', updated_at = '2026-01-01T00:00:00+00:00' \
         WHERE txid = ?",
        &p,
    )
    .await;
    posted(&bench, vec![answered(&[&p], false)]).await;
    let after = word(p.clone()).await;
    let refused = serde_json::json!({"answer": "465", "keepsNothing": true});
    assert_eq!(after["words"], serde_json::json!({ARCADE: refused}));
    assert_eq!(after["dirty"], false, "nothing of the take is left on it");

    let kept = kept_above(&s, &p).await.unwrap();
    assert_eq!(kept, Some((c, MayBeMined::Taken)));
    bench.keep(Snapshot::Pair).await;
    let pair = (LIVE, Some(TAKEN));
    for (road, ended, _) in driven(&mut bench, pair).await {
        assert!(!ended, "{road:?}: ENDED");
    }
}

/// WHATSONCHAIN'S "MISSING INPUTS", as its provider answers it and the library
/// records it. Whatever the status, the entry says `orphan_mempool`; what the
/// node keeps is by the status (the library's `holding_tests.rs`): under a 400,
/// the form its node's refusal is recorded in, it does not hold the payment, so
/// nobody keeps it and it does not read as an orphan; only inside a fault of
/// the service (a 5xx) is that not known, and it reads as one kept for want of
/// its parent.
#[tokio::test]
async fn whatsonchains_missing_inputs_is_an_orphans_word_only_in_a_fault() {
    use crate::refusal_hold::release::{kept_on_record, Why};
    use bsv_wallet_toolbox::services::Holding as Keeps;
    for (code, holding, kept) in [
        (400, Keeps::DoesNotHold, None),
        (502, Keeps::NotKnown, Some(Why::Orphaned)),
    ] {
        let bench = Bench::new().await;
        let (s, c) = (&bench.b.storage, bench.b.child.as_str());
        let mut answer = answered(&[c], false);
        answer.name = "WoC".to_string();
        let entry = &mut answer.txid_results[0];
        entry.status = "error".to_string();
        entry.data = Some("Missing inputs".to_string());
        (entry.orphan_mempool, entry.holding) = (true, holding);
        let parent = &bench.b.parent;
        write(
            s,
            "UPDATE proven_tx_reqs SET status = 'unprocessed' WHERE txid = ?",
            parent,
        )
        .await;
        posted(&bench, vec![answer]).await;
        assert_eq!(kept_on_record(s, c).await.unwrap(), kept, "{code}");
        // Either way it keeps no parent.
        assert_eq!(kept_above(s, parent).await.unwrap(), None, "{code}");
    }
}

/// `release-held --all` ends a chain of held payments, each built on the one
/// before it, in ONE run, however they are listed: it goes round until a round
/// ends nothing, and answers once for each.
#[tokio::test]
async fn release_held_all_ends_a_chain_of_four_in_one_run() {
    use crate::commands::release_held::{answers, Target};
    for oldest_first in [true, false] {
        let bench = Bench::new().await;
        let s = &bench.b.storage;
        let mut chain = vec![bench.b.parent.clone(), bench.b.child.clone()];
        for _ in 0..2 {
            let below = chain.last().unwrap().clone();
            let output = bench.output_of(&below).await;
            chain.push(bench.built_on(&[(&below, output)]).await.0);
        }
        for (i, txid) in chain.iter().enumerate() {
            hold_open(s, txid).await;
            bench::refused(s, txid).await;
            bench::failed(s, txid).await;
            let nth = i64::try_from(i).unwrap();
            sqlx::query("UPDATE refusal_holds SET opened_at = opened_at - 100 + ? WHERE txid = ?")
                .bind(if oldest_first { nth } else { -nth })
                .bind(txid)
                .write_on(s)
                .await
                .unwrap();
        }
        let (net, services, tick) = (Net::new(None).await, MockWalletServices::new(), tick());
        let releaser = crate::refusal_hold::release::Releaser {
            storage: s,
            services: &services,
            verifier: &net.verifier,
            tick: &tick,
            absence_minutes: 30,
        };
        let now = chrono::Utc::now().timestamp() + 9_001;
        let given = answers(&releaser, &Target::All, true, now).await.unwrap();
        let said: Vec<&str> = given.iter().map(|one| one.text.as_str()).collect();
        assert!(given.iter().all(|one| !one.refused), "{said:#?}");
        assert_eq!(given.len(), chain.len(), "each once: {said:#?}");
        let open = crate::refusal_hold::open_holds(s.pool()).await.unwrap();
        assert_eq!(open.len(), 0, "oldest first {oldest_first}");
    }
}

/// AN EARLIER FAILED PAYMENT spends the coin that the payment asked about locks: a
/// broadcaster took it, or never answered of it. The coin stays locked for it on
/// every road that gives coins back. Where a word of the network's alone ends it,
/// `actions --held` lists it with its cause; the other is held, and its hold lists
/// that coin.
#[tokio::test]
async fn an_earlier_failed_spender_keeps_the_coin_of_a_later_one() {
    for (word, parent, road) in [
        (Word::Took, LIVE, Way::CleanupRelease),
        (Word::Took, FAILED, Way::Recheck),
        (Word::Took, FAILED, Way::BackOn),
        (Word::Unanswered, LIVE, Way::CleanupRelease),
        (Word::Unanswered, FAILED, Way::Recheck),
        (Word::Unanswered, FAILED, Way::BackOn),
    ] {
        let mut bench = Bench::new().await;
        let pair = (parent, None);
        bench.plant(pair).await;
        let s = bench.b.storage.clone();
        let (source, coin) = bench.b.coins[1].clone();
        let (earlier, _) = bench.built_on(&[(&source, coin)]).await;
        bench::failed(&s, &earlier).await;
        match word {
            Word::Took => answered_on_record(&s, &earlier, ARCADE, "success", false).await,
            _ => unanswered_on_record(&s, &earlier).await,
        }
        sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
            .bind(bench.parent_row)
            .bind(coin)
            .write_on(&s)
            .await
            .unwrap();
        let cell = Cell::of(&bench, pair).await;
        cell.stage(road).await;
        let net = Net::new(Some(bench.b.parent.clone())).await;
        cell.drive(road, &net).await;
        let seen = cell.seen().await;
        assert!(!seen.parents_coin, "{road:?} | {word:?}: {seen:?}");
        let holds = crate::store::refusal_hold::open_holds(s.pool())
            .await
            .unwrap();
        let held = holds.iter().any(|hold| hold.txid == earlier);
        assert_eq!(
            held,
            word == Word::Unanswered,
            "{road:?} | {word:?}: {holds:?}"
        );
        if held {
            let listed: Option<i64> = sqlx::query_scalar(
                "SELECT satoshis FROM refusal_hold_inputs WHERE txid = ? AND source_txid = ?",
            )
            .bind(&earlier)
            .bind(&source)
            .fetch_optional(s.pool())
            .await
            .unwrap();
            assert!(
                listed.is_some(),
                "{road:?}: its hold does not list the coin"
            );
        }
        let locked = crate::retire_guard::locked_with_no_hold(&s).await.unwrap();
        let of = |one: &crate::retire_guard::Locked| {
            (one.txid == bench.b.parent, one.kept_by == earlier, one.why)
        };
        let shown = locked.iter().map(of).next();
        // `BackOn` meets a coin that no row names the spender of.
        let why = match word {
            Word::Took => MayBeMined::Taken,
            _ => MayBeMined::Held,
        };
        let expected = (road != Way::BackOn).then_some((true, true, why));
        assert_eq!(shown, expected, "{road:?} | {word:?}: {locked:?}");
    }
}

/// The payments whose coin an earlier failed one spends too, for
/// [`no_road_offers_a_coin_that_an_earlier_failed_payment_spends`].
const LATER_KINDS: [State; 16] = [
    LIVE,
    LIVE_HELD,
    FAILED,
    FAILED_HELD,
    LET_GO,
    ENDED,
    RETIRED,
    State {
        rival: Rival::LetGoHeldBefore,
        ..FAILED_HELD
    },
    State::of(Status::Unsigned, Hold::None, Word::None),
    State::of(Status::Unprocessed, Hold::None, Word::None),
    State::of(Status::NoSend, Hold::None, Word::None),
    State::of(Status::Sending, Hold::None, Word::None),
    State::of(Status::Unproven, Hold::None, Word::Refused),
    // Beaten: short of the depth, at it with its hold open yet, and ended there.
    SHORT,
    AT_THE_DEPTH,
    DEEP,
];

/// Its hold is open, and the next close ends it by its competitor's proof.
const AT_THE_DEPTH: State = State {
    rival: Rival::Deep,
    ..FAILED_HELD
};

/// THE SAME ON EVERY ROAD: whatever road ends the later payment, or frees its
/// coins, the coin that an earlier failed one spends is offered to nobody while
/// that one may still be mined.
async fn no_road_offers_a_coin_that_an_earlier_failed_payment_spends(part: usize) {
    let mut wrong = Vec::new();
    for parent in LATER_KINDS.into_iter().skip(part).step_by(4) {
        for child in [None, Some(LIVE)] {
            if parent.status == Status::Unsigned && child.is_some() {
                continue;
            }
            let words = [Word::Took, Word::Contends, Word::Unanswered];
            // A held one's coin reads on in its column too, its hold alone keeping it.
            for (word, on) in words
                .map(|w| (w, false))
                .into_iter()
                .chain(words.map(|w| (w, true)))
            {
                if on && (parent.hold != Hold::Open || parent.status != Status::Failed) {
                    continue;
                }
                let mut bench = Bench::new().await;
                let pair = (parent, child);
                bench.plant(pair).await;
                let s = bench.b.storage.clone();
                let (source, coin) = bench.b.coins[1].clone();
                let row = "SELECT spendable, spent_by FROM outputs WHERE output_id = ?";
                let was: (bool, Option<i64>) = sqlx::query_as(row)
                    .bind(coin)
                    .fetch_one(s.pool())
                    .await
                    .unwrap();
                // One ended at the depth had its other coin back: it is locked by it yet.
                let was = match was.0 && parent.hold != Hold::Open {
                    true => (false, Some(bench.parent_row)),
                    false => was,
                };
                let (earlier, _) = bench.built_on(&[(&source, coin)]).await;
                bench::failed(&s, &earlier).await;
                match word {
                    Word::Took => {
                        answered_on_record(&s, &earlier, ARCADE, "success", false).await;
                    }
                    Word::Contends => contends_on_record(&s, &earlier, ARCADE).await,
                    _ => unanswered_on_record(&s, &earlier).await,
                }
                sqlx::query("UPDATE outputs SET spendable = ?, spent_by = ? WHERE output_id = ?")
                    .bind(was.0)
                    .bind(was.1)
                    .bind(coin)
                    .write_on(&s)
                    .await
                    .unwrap();
                if on {
                    bench::flipped(&s, &bench.b.parent).await;
                }
                bench.keep(Snapshot::Pair).await;
                let net = Net::new(Some(bench.b.parent.clone())).await;
                for road in ROADS {
                    bench.put_back(Snapshot::Pair).await;
                    let cell = Cell::of(&bench, pair).await;
                    cell.stage(road).await;
                    let before = cell.seen().await;
                    cell.drive(road, &net).await;
                    let after = cell.seen().await;
                    if !before.parents_coin && after.parents_coin {
                        wrong.push(format!(
                            "{road:?} | {parent:?} | {child:?} | {word:?} | on {on}"
                        ));
                    }
                }
            }
        }
    }
    let said = wrong.join("\n");
    assert!(wrong.is_empty(), "{} coins offered:\n{said}", wrong.len());
}

#[tokio::test]
async fn no_road_offers_the_coin_of_an_earlier_one_0() {
    Box::pin(no_road_offers_a_coin_that_an_earlier_failed_payment_spends(
        0,
    ))
    .await;
}

#[tokio::test]
async fn no_road_offers_the_coin_of_an_earlier_one_1() {
    Box::pin(no_road_offers_a_coin_that_an_earlier_failed_payment_spends(
        1,
    ))
    .await;
}

#[tokio::test]
async fn no_road_offers_the_coin_of_an_earlier_one_2() {
    Box::pin(no_road_offers_a_coin_that_an_earlier_failed_payment_spends(
        2,
    ))
    .await;
}

#[tokio::test]
async fn no_road_offers_the_coin_of_an_earlier_one_3() {
    Box::pin(no_road_offers_a_coin_that_an_earlier_failed_payment_spends(
        3,
    ))
    .await;
}

/// A bench whose `parent` spends a coin that an earlier failed payment, recorded
/// as taken, spends too: with that payment's id and the coin's row.
async fn beside_an_earlier_one(parent: State) -> (Bench, String, i64) {
    let mut bench = Bench::new().await;
    bench.plant((parent, None)).await;
    let s = bench.b.storage.clone();
    let (source, coin) = bench.b.coins[1].clone();
    let (earlier, _) = bench.built_on(&[(&source, coin)]).await;
    bench::failed(&s, &earlier).await;
    answered_on_record(&s, &earlier, ARCADE, "success", false).await;
    sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
        .bind(bench.parent_row)
        .bind(coin)
        .write_on(&s)
        .await
        .unwrap();
    (bench, earlier, coin)
}

/// A hold lists a coin whose column reads on, and the operator ends it: the coin
/// is locked under the earlier failed payment that spends it, in the same act.
#[tokio::test]
async fn an_ending_hold_hands_its_coin_to_an_earlier_failed_payment() {
    let (bench, earlier, coin) = beside_an_earlier_one(FAILED_HELD).await;
    let s = bench.b.storage.clone();
    bench::flipped(&s, &bench.b.parent).await;
    let cell = Cell::of(&bench, (FAILED_HELD, None)).await;
    cell.stage(Way::ReleaseHeld).await;
    let net = Net::new(Some(bench.b.parent.clone())).await;

    cell.drive(Way::ReleaseHeld, &net).await;

    let held = crate::store::refusal_hold::is_held(s.pool(), &bench.b.parent);
    assert!(!held.await.unwrap(), "the hold ends as it would");
    let row: (bool, String) = sqlx::query_as(
        "SELECT o.spendable, t.txid FROM outputs o \
         JOIN transactions t ON t.transaction_id = o.spent_by WHERE o.output_id = ?",
    )
    .bind(coin)
    .fetch_one(s.pool())
    .await
    .unwrap();
    assert_eq!(row, (false, earlier));
}

/// THE SAME WHERE A COMPETITOR'S PROOF ENDS THE HOLD, by either of the two ends that
/// read one: that proof says nothing of the earlier payment, which spends another coin
/// of the beaten one's.
#[tokio::test]
async fn a_hold_ended_by_a_proof_hands_its_coin_to_an_earlier_failed_payment() {
    // `cleanup-abandoned` ends the hold of a live one with the payment.
    for state in [LIVE_HELD, AT_THE_DEPTH] {
        let (bench, earlier, coin) = beside_an_earlier_one(state).await;
        let (s, p) = (bench.b.storage.clone(), bench.b.parent.clone());
        // Its hold alone keeps that coin.
        sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
            .bind(coin)
            .write_on(&s)
            .await
            .unwrap();
        let pair = (state, None);
        let cell = Cell::of(&bench, pair).await;
        if state == LIVE_HELD {
            bench.found_beaten(&p, pair, &bench.deep(pair, &p)).await;
        } else {
            let net = Net::new(Some(p.clone())).await;
            cell.drive(Way::CloseHold, &net).await;
        }
        assert!(cell.hold_ended("competitor").await, "{state:?}");
        let row: (bool, Option<String>) = sqlx::query_as(
            "SELECT o.spendable, t.txid FROM outputs o \
             LEFT JOIN transactions t ON t.transaction_id = o.spent_by WHERE o.output_id = ?",
        )
        .bind(coin)
        .fetch_one(s.pool())
        .await
        .unwrap();
        assert_eq!(row, (false, Some(earlier)), "{state:?}");
    }
}

/// THE RE-CHECK OF A PAYMENT BEATEN AT THE DEPTH: nothing keeps its own coins, and
/// one of them an earlier failed payment spends too, which a broadcaster took or
/// never answered of. A chain index calls that coin unspent, and it stays off.
#[tokio::test]
async fn a_recheck_after_a_proven_end_keeps_the_coin_of_an_earlier_payment() {
    for word in [Word::Took, Word::Unanswered] {
        let mut bench = Bench::new().await;
        bench.plant((DEEP, None)).await;
        let s = bench.b.storage.clone();
        let (source, coin) = bench.b.coins[1].clone();
        let (earlier, _) = bench.built_on(&[(&source, coin)]).await;
        bench::failed(&s, &earlier).await;
        match word {
            Word::Took => answered_on_record(&s, &earlier, ARCADE, "success", false).await,
            _ => unanswered_on_record(&s, &earlier).await,
        }
        sqlx::query("UPDATE outputs SET spendable = 0, spent_by = ? WHERE output_id = ?")
            .bind(bench.parent_row)
            .bind(coin)
            .write_on(&s)
            .await
            .unwrap();
        let cell = Cell::of(&bench, (DEEP, None)).await;
        cell.checks_at("-1 hour").await;
        run_sweep(&s, &cell.services, true, (30, &tick()))
            .await
            .unwrap();
        let on: bool = sqlx::query_scalar("SELECT spendable FROM outputs WHERE output_id = ?")
            .bind(coin)
            .fetch_one(s.pool())
            .await
            .unwrap();
        assert!(!on, "{word:?}: offered");
        // The library picks its coins itself: this one was not due when it asked.
        let due: bool = sqlx::query_scalar(
            "SELECT datetime(next_check_at) <= datetime('now') FROM locked_input_checks \
             WHERE output_id = ?",
        )
        .bind(coin)
        .fetch_one(s.pool())
        .await
        .unwrap();
        assert!(!due, "{word:?}: not put off");
    }
}

/// A TAKE THAT THE BROADCAST MEMORY ALONE RECORDS outlives a retire of what is built
/// on the payment. The payment was refused in its post record, found beaten and failed
/// under its hold; that competitor's block is gone and it is asked for no more. The
/// sweep ends what is built on it, and the wallet library writes the payment's own
/// row `rejected` with that. Under `REFUSED_PAYMENT_COINS=release` the hold then ends
/// where nothing says that it may be mined: a broadcaster took it, and it is kept.
#[tokio::test]
async fn a_take_in_the_memory_alone_outlives_a_retire_from_a_failed_payment() {
    let taken = State {
        place: Place::SeenRefused,
        rival: Rival::LetGo,
        ..State::of(Status::Failed, Hold::Open, Word::Took)
    };
    let mut bench = Bench::new().await;
    let pair = (taken, Some(LIVE));
    bench.plant(pair).await;
    let (s, p) = (bench.b.storage.clone(), bench.b.parent.clone());
    let net = Net::new(Some(p.clone())).await;
    let cell = Cell::of(&bench, pair).await;
    cell.drive(Way::Sweep, &net).await;
    assert_eq!(bench.status(&bench.b.child).await, "failed");
    let memory: Vec<String> =
        sqlx::query_scalar("SELECT status FROM broadcast_seen WHERE txid = ?")
            .bind(&p)
            .fetch_all(s.pool())
            .await
            .unwrap();
    let over = memory.iter().all(|word| word == "rejected");
    assert!(
        over && !memory.is_empty(),
        "the library's retire: {memory:?}"
    );

    cell.drive(Way::CloseRelease, &net).await;

    let seen = cell.seen().await;
    assert!(!seen.parents_coin, "offered: {seen:?}");
    assert!(seen.parents_hold_open, "{seen:?}");
    let took = crate::retire_guard::broadcaster_took(s.pool(), &p).await;
    assert!(took.unwrap(), "the take is forgotten");
}

/// What an earlier failed payment keeps from an abort, it keeps no longer than it
/// may be mined: once a broadcaster's refusal is its last word, the abort goes
/// through and the coin comes back.
#[tokio::test]
async fn an_abort_kept_for_an_earlier_payment_goes_through_once_that_one_is_refused() {
    let unsent = State::of(Status::Unprocessed, Hold::None, Word::None);
    let (bench, earlier, coin) = beside_an_earlier_one(unsent).await;
    let s = bench.b.storage.clone();
    let cell = Cell::of(&bench, (unsent, None)).await;
    let net = Net::new(Some(bench.b.parent.clone())).await;
    let on = "SELECT spendable FROM outputs WHERE output_id = ?";
    for refused in [false, true] {
        if refused {
            bench::write(
                &s,
                "UPDATE proven_tx_reqs SET history = '{}' WHERE txid = ?",
                &earlier,
            )
            .await;
            bench::write(&s, "DELETE FROM broadcast_seen WHERE txid = ?", &earlier).await;
            bench::refused(&s, &earlier).await;
        }
        cell.drive(Way::AbortServed, &net).await;
        let offered: bool = sqlx::query_scalar(on)
            .bind(coin)
            .fetch_one(s.pool())
            .await
            .unwrap();
        assert_eq!(offered, refused);
    }
}

/// Where a take is known, and whether a competitor is named beside it.
const BEATEN_AND_TAKEN: [(Place, Rival); 4] = [
    (Place::Record, Rival::None),
    (Place::Record, Rival::Named),
    (Place::Tracker, Rival::Named),
    (Place::Seen, Rival::Named),
];

impl Cell<'_> {
    /// The passes that ask for what beat the held `txid`: named, it is found and
    /// its proof is at the depth; else the asking comes to its end, and the hold is
    /// the operator's to release.
    async fn asked_for(&self, txid: &str, rival: Rival, net: &Net) {
        let deep = self.bench.deep(self.pair, txid);
        let now = chrono::Utc::now().timestamp();
        for n in 0..=bench::ASKED_OUT {
            let at = now + (20_000 << n);
            crate::refusal_hold::close_ended(self.storage(), &deep, &tick(), at)
                .await
                .unwrap();
        }
        if rival == Rival::None {
            self.release(txid, net).await;
        }
    }
}

/// Every open hold, each with its road.
async fn open_roads(s: &StorageSqlx) -> Vec<(String, String)> {
    let open = crate::refusal_hold::open_holds(s.pool()).await.unwrap();
    open.into_iter()
        .map(|hold| (hold.txid, hold.road))
        .collect()
}

/// A failed child beaten under an earlier version, which a broadcaster took, keeps
/// the held payment it is built on, and no road asks for what beat it. The
/// operator's release of that payment, refused for the child, holds the child as
/// beaten: its competitor is asked for from then on, and at the depth the child
/// keeps nobody, so the payment is released.
#[tokio::test]
async fn a_release_refused_for_a_child_beaten_before_holds_that_child() {
    use crate::refusal_hold::release::{Refusal, Verdict};
    for (place, rival) in BEATEN_AND_TAKEN {
        for parent in [LIVE_HELD, FAILED_HELD] {
            let child = State {
                place,
                rival,
                ..State::of(Status::Failed, Hold::EndedUnproven, Word::Took)
            };
            let at = format!("{parent:?} | {child:?}");
            let mut bench = Bench::new().await;
            let pair = (parent, Some(child));
            bench.plant(pair).await;
            let (p, c) = (bench.b.parent.clone(), bench.b.child.clone());
            let s = bench.b.storage.clone();
            let net = Net::new(None).await;
            let mut cell = Cell::of(&bench, pair).await;
            let refused = cell.release(&p, &net).await;
            let taken = matches!(refused, Verdict::Refused(Refusal::Taken(_)));
            assert!(taken, "{at}: {refused:?}");
            let held = open_roads(&s).await;
            assert!(
                held.contains(&(c.clone(), "beaten".into())),
                "{at}: {held:?}"
            );
            // Its own competitor, and nothing of the payment's.
            cell.asked_for(&c, child.rival, &net).await;
            // It stands from now on.
            cell.services = bench.deep(pair, &c);
            let held = open_roads(&s).await;
            assert_eq!(held.len(), 1, "{at}: {held:?}");
            let said = cell.release(&p, &net).await;
            assert!(matches!(said, Verdict::Released(_)), "{at}: {said:?}");
        }
    }
}

/// A failed payment beaten under an earlier version, its coin locked, under a
/// failed child that a broadcaster took: the child keeps it for the network, and
/// no road asks for what beat it. The pass that keeps its coin holds it as beaten,
/// so its competitor is asked for, and at the depth the coin's hold ends.
#[tokio::test]
async fn a_payment_beaten_before_under_a_failed_taken_child_is_held() {
    for road in [Way::Recheck, Way::BackOn] {
        for (place, rival) in BEATEN_AND_TAKEN {
            let parent = State {
                rival,
                ..State::of(Status::Failed, Hold::EndedUnproven, Word::Refused)
            };
            let child = State {
                place,
                ..State::of(Status::Failed, Hold::None, Word::Took)
            };
            let at = format!("{road:?} | {child:?}");
            let mut bench = Bench::new().await;
            let pair = (parent, Some(child));
            bench.plant(pair).await;
            let p = bench.b.parent.clone();
            let s = bench.b.storage.clone();
            let cell = Cell::of(&bench, pair).await;
            cell.stage(road).await;
            let net = Net::new(None).await;
            cell.drive(road, &net).await;
            let held = open_roads(&s).await;
            assert_eq!(held, [(p.clone(), "beaten".into())], "{at}");
            if rival == Rival::None {
                // No competitor is ever found: the taken child goes on keeping it,
                // until the network's word on that one.
                let said = cell.release(&p, &net).await;
                assert!(matches!(said, exits::Verdict::Refused(_)), "{at}: {said:?}");
                continue;
            }
            cell.asked_for(&p, rival, &net).await;
            assert!(open_roads(&s).await.is_empty(), "{at}: not ended");
            assert!(cell.hold_ended("competitor").await, "{at}");
        }
    }
}

/// A proof is a take whenever it came: a beaten payment that the operator let go
/// stays let go for what a broadcaster said before the release, and a proof of it
/// stored since, which no request of a failed payment says, keeps it.
#[tokio::test]
async fn a_proof_after_the_operators_release_keeps_the_payment() {
    let mut bench = Bench::new().await;
    for place in [Place::Record, Place::Seen, Place::Tracker] {
        let let_go = State {
            place,
            rival: Rival::LetGo,
            ..State::of(Status::Failed, Hold::EndedOperator, Word::Took)
        };
        bench.plant((let_go, None)).await;
        let (s, p) = (&bench.b.storage, bench.b.parent.as_str());
        let kept = crate::retire_guard::may_be_mined(s, p).await.unwrap();
        assert_eq!(kept, None, "{place:?}");
        write(
            s,
            "INSERT INTO proven_txs (txid, height, idx, block_hash, merkle_root, merkle_path, \
               raw_tx, created_at, updated_at) VALUES (?1, 900, 0, ?1, ?1, X'00', X'00', \
               '2020-01-01 00:00:00', '2020-01-01 00:00:00')",
            p,
        )
        .await;
        let kept = crate::retire_guard::may_be_mined(s, p).await.unwrap();
        assert_eq!(kept, Some(MayBeMined::Taken), "{place:?}");
    }
}

/// What ended with the beaten payment it is built on is as dead as that one: a
/// payment built on both, which a broadcaster took, goes by the pass, and neither
/// it nor its parent keeps anything.
#[tokio::test]
async fn what_ended_with_its_parent_keeps_nobody_and_takes_what_is_on_it() {
    let beaten = State {
        rival: Rival::Deep,
        ..State::of(Status::Failed, Hold::EndedCompetitor, Word::Refused)
    };
    for word in [Word::Refused, Word::Took] {
        let mut bench = Bench::new().await;
        let pair = (
            beaten,
            Some(State::of(Status::Failed, Hold::EndedCompetitor, word)),
        );
        bench.plant(pair).await;
        let c = bench.b.child.clone();
        let (g, _) = bench.built_on(&[(&c, bench.output_of(&c).await)]).await;
        let s = &bench.b.storage;
        answered_on_record(s, &g, ARCADE, "success", false).await;
        for one in [&c, &g] {
            let kept = crate::retire_guard::by_its_words(s, one).await.unwrap();
            assert_eq!(kept, None, "{word:?}");
        }
        let cell = Cell::of(&bench, pair).await;
        cell.drive(Way::Sweep, &Net::new(None).await).await;
        assert_eq!(bench.status(&g).await, "failed", "{word:?}");
    }
}

/// A NAME ON A REQUEST THAT READS NO `doubleSpend` IS THE SAME AS NONE: taken
/// again since a competitor was named, a payment is judged on every road as one
/// that nobody named a competitor of, with nothing and with a live payment on it.
#[tokio::test]
async fn a_competitor_named_before_a_later_take_changes_no_road() {
    let taken = |status, hold| State {
        place: Place::Request,
        ..State::of(status, hold, Word::Took)
    };
    let mut bench = Bench::new().await;
    for state in [
        taken(Status::Failed, Hold::None),
        taken(Status::Failed, Hold::EndedOperator),
        taken(Status::Unproven, Hold::None),
        taken(Status::Completed, Hold::None),
    ] {
        for child in [None, Some(LIVE)] {
            let pair = (state, child);
            let mut done = Vec::new();
            for named in [false, true] {
                bench.plant(pair).await;
                if named {
                    sqlx::query(
                        "UPDATE proven_tx_reqs SET history = \
                           json_set(history, '$.competitorsQueued', json(?)) WHERE txid = ?",
                    )
                    .bind(serde_json::json!([bench.b.competitor]).to_string())
                    .bind(&bench.b.parent)
                    .write_on(&bench.b.storage)
                    .await
                    .unwrap();
                    bench.keep(Snapshot::Pair).await;
                }
                done.push(driven(&mut bench, pair).await);
            }
            assert_eq!(done[0], done[1], "{pair:?}");
        }
    }
}

/// THE LIBRARY'S PURGE deletes the request of a payment that failed a month ago, and
/// every answer with it. What was said is not known any more, so the payment may
/// still be mined; one of this month with no request never had one.
#[tokio::test]
async fn a_purged_payment_reads_as_one_nobody_answered() {
    use crate::retire_guard::{may_be_mined, MayBeMined};
    let mut bench = Bench::new().await;
    let purged = State {
        place: Place::Purged,
        ..State::of(Status::Failed, Hold::None, Word::Unanswered)
    };
    bench.plant((purged, None)).await;
    let (s, p) = (&bench.b.storage, bench.b.parent.as_str());
    let kept = may_be_mined(s, p).await.unwrap();
    assert_eq!(kept, Some(MayBeMined::MayBeHeld));
    let sql = "UPDATE transactions SET created_at = datetime('now', '-2 days') WHERE txid = ?";
    write(s, sql, p).await;
    assert_eq!(may_be_mined(s, p).await.unwrap(), None);
}
