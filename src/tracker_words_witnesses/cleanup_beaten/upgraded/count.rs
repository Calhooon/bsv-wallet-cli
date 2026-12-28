//! THE OWNER'S COUNT, `docs/upgrade-holds.sql`, BESIDE THE ROADS (#746): the file's
//! own SQL is run on each planted store, and then every road is driven on that
//! store. The count is of the payments that the roads hold, or more, and where it
//! is more this module says by how many and why.

use super::*;
use crate::retire_guard::door;
use bsv_wallet_toolbox::AuthId;

impl Year {
    /// The count, as the file says it.
    pub(super) async fn would_hold_by_the_query(&self) -> i64 {
        let sql = include_str!("../../../../docs/upgrade-holds.sql");
        let (makes, asks) = sql.split_once("WITH RECURSIVE").unwrap();
        let mut writer = self.storage.write_tx().await.unwrap();
        for table in makes
            .split_inclusive(';')
            .filter(|one| one.contains("CREATE"))
        {
            sqlx::query(table).execute(&mut *writer).await.unwrap();
        }
        writer.commit().await.unwrap();
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("WITH RECURSIVE{asks}")))
            .fetch_one(self.storage.pool())
            .await
            .unwrap()
    }

    async fn reading(&self, sql: &'static str) -> Vec<String> {
        let read = sqlx::query_scalar(sql).fetch_all(self.storage.pool());
        read.await.unwrap()
    }

    /// The payments of `failed` that a hold was ever opened for: the row that the
    /// first open writes ended, of one beaten before it, is none.
    async fn ever_held(&self, failed: &[String]) -> Vec<String> {
        let held = "SELECT txid FROM refusal_holds WHERE reason <> \
                    'beaten under an earlier version: left as it was'";
        let held = self.reading(held).await;
        held.into_iter()
            .filter(|txid| failed.contains(txid))
            .collect()
    }
}

/// The roads that end a payment or free its coins, an index calling each coin
/// unspent and nobody knowing any payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Driven {
    /// The served pass of `daemon`, its sweep and its re-check among it.
    Passes,
    /// The abort of each payment that is not mined.
    Aborts,
    /// The retire of each that stands, found absent.
    Retires,
    /// `reconcile-outputs`.
    BackOn,
}

const DRIVEN: [Driven; 4] = [
    Driven::Passes,
    Driven::Aborts,
    Driven::Retires,
    Driven::BackOn,
];

async fn drive(year: &Year, road: Driven) {
    let s = &year.storage;
    let answers = MockWalletServices::new();
    let all = "SELECT txid FROM transactions WHERE status <> 'completed' ORDER BY transaction_id";
    match road {
        Driven::Passes => {
            year.due_again().await;
            year.passes(&answers, RefusedPaymentCoins::Hold, true).await;
        }
        Driven::Aborts => {
            let auth = AuthId::with_user_id("02".to_string() + &"ab".repeat(32), year.user);
            for txid in year.reading(all).await {
                let _ = door::abort_on_store(s, &auth, txid).await;
            }
        }
        Driven::Retires => {
            let live = "SELECT txid FROM transactions WHERE status NOT IN ('completed', 'failed') \
                        ORDER BY transaction_id";
            for txid in year.reading(live).await {
                let act = RetireAct {
                    execute: true,
                    absence_minutes: 30,
                    tick: &tick(),
                };
                let _ = retire_never_announced(s, &answers, &txid, &act).await;
            }
        }
        Driven::BackOn => {
            crate::commands::reconcile_outputs::reconcile_after_close(
                s,
                &answers,
                &tick(),
                true,
                50,
                |_source, _vout| async { InputSpend::Unspent },
            )
            .await
            .unwrap();
        }
    }
    // What a release lets go, the next road meets.
    for _ in 0..3 {
        for hold in crate::refusal_hold::open_holds(s.pool()).await.unwrap() {
            crate::tracker_words_witnesses::release_held::release(s, &hold.txid).await;
        }
        year.due_again().await;
        run_sweep(s, &answers, true, (30, &tick())).await.unwrap();
    }
}

/// A store of one shape that the two reads of the pull request named, each of which
/// the count once answered 0 on, or that shows where it answers more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// Known by the hint alone, its coin locked.
    Hinted,
    /// The same, its other coin spent by a mined payment of ours.
    HintedAndSpentByAMinedOne,
    /// The same, known by an offer's note.
    OfferedAndSpentByAMinedOne,
    /// Nobody answered; its coin came back; a payment built on it stands.
    UnderALiveOne,
    /// Built on a failed payment that gave its coin back and that a broadcaster
    /// took; its own coin locked.
    OnATakenParent,
    /// The same, the parent contended.
    OnAContendedParent,
    /// The same, the parent held.
    OnAHeldParent,
    /// Its coin is locked by a later payment that every broadcaster refused.
    BesideALaterFailedOne,
    /// Its coin came back, and a payment that stands spends it.
    BesideALaterLiveOne,
    /// Beaten under an earlier version, a failed payment built on it, and on that
    /// one that a broadcaster has.
    BeatenTwoBelowALiveOne,
    /// Every broadcaster refused it; its coin locked.
    Refused,
    /// A broadcaster took it; its coin locked.
    Taken,
    /// Every broadcaster refused it and its request was purged; its coin locked.
    Purged,
    /// The same, its coin came back; a payment built on it stands.
    PurgedUnderALiveOne,
    /// Built on such a one that gave its coin back; its own coin locked.
    OnAPurgedParent,
    /// Beaten under an earlier version, its coin given back and its request purged since; a failed
    /// payment that was never posted is built on it, and on that one that a
    /// broadcaster has.
    BeatenAndPurgedTwoBelowALiveOne,
    /// The same, its request looked at again since and given up as `invalid`.
    BeatenAndRewordedTwoBelowALiveOne,
    /// Beaten under an earlier version and given up so, the one that a broadcaster
    /// has built on it.
    BeatenAndRewordedUnderALiveOne,
    /// Built on a failed payment that gave its coin back, whose proof the store has
    /// all the same; its own coin locked.
    OnAParentWithAProof,
    /// The same, an older version's note saying that a broadcaster keeps the parent
    /// for want of a payment before it.
    OnAnOrphanOfTheNotes,
    /// The same, the parent's take written down before a road wrote over it.
    OnAParentTakenOnce,
}

/// Each shape, the failed payments that the roads hold, and how many more the
/// count says: one that every broadcaster refused is let go, one that a broadcaster
/// took waits for the network with no hold.
const SHAPES: [(Shape, i64, i64); 21] = [
    (Shape::Hinted, 1, 0),
    (Shape::HintedAndSpentByAMinedOne, 0, 0),
    (Shape::OfferedAndSpentByAMinedOne, 0, 0),
    (Shape::UnderALiveOne, 1, 0),
    (Shape::OnATakenParent, 1, 0),
    (Shape::OnAContendedParent, 1, 0),
    (Shape::OnAHeldParent, 2, 0),
    (Shape::BesideALaterFailedOne, 1, 1),
    (Shape::BesideALaterLiveOne, 1, 0),
    (Shape::BeatenTwoBelowALiveOne, 1, 0),
    (Shape::Refused, 0, 1),
    (Shape::Taken, 0, 1),
    (Shape::Purged, 1, 0),
    (Shape::PurgedUnderALiveOne, 1, 0),
    (Shape::OnAPurgedParent, 1, 0),
    (Shape::BeatenAndPurgedTwoBelowALiveOne, 1, 0),
    (Shape::BeatenAndRewordedTwoBelowALiveOne, 1, 0),
    (Shape::BeatenAndRewordedUnderALiveOne, 1, 0),
    (Shape::OnAParentWithAProof, 1, 0),
    (Shape::OnAnOrphanOfTheNotes, 1, 0),
    (Shape::OnAParentTakenOnce, 1, 0),
];

const FAILED: (&str, &str) = ("failed", "invalid");

impl Year {
    async fn answered(&self, txid: &str, said: Said) {
        let at = chrono::Utc::now().timestamp() - A_YEAR;
        posted(&self.storage, txid, at, &[("WoC", said)]).await;
    }

    async fn shaped(shape: Shape) -> Self {
        let mut year = Self::new().await;
        let (mine, other) = (year.coin().await, year.coin().await);
        match shape {
            Shape::Hinted => {
                let (txid, _) = year.payment(&[&mine], FAILED).await;
                year.unanswered_as(&txid, Left::Hint).await;
            }
            Shape::HintedAndSpentByAMinedOne | Shape::OfferedAndSpentByAMinedOne => {
                let (txid, _) = year.payment(&[&mine, &other], FAILED).await;
                if shape == Shape::HintedAndSpentByAMinedOne {
                    year.unanswered_as(&txid, Left::Hint).await;
                } else {
                    let at = chrono::Utc::now().timestamp() - A_YEAR;
                    offered_again(&year.storage, &txid, at, &[("WoC", Said::Silent)]).await;
                }
                year.payment(&[&mine], ("completed", "completed")).await;
            }
            Shape::UnderALiveOne => {
                let (txid, made) = year.payment(&[&mine], FAILED).await;
                year.unanswered(&txid).await;
                year.back(mine.1).await;
                year.payment(&[&(txid, made)], ("sending", "unsent")).await;
            }
            Shape::OnATakenParent | Shape::OnAContendedParent | Shape::OnAHeldParent => {
                let parent = year.payment(&[&mine], FAILED).await;
                let s = &year.storage;
                year.unanswered(&parent.0).await;
                match shape {
                    Shape::OnATakenParent => {
                        let took = s.record_broadcast_status(&parent.0, "arcade", "accepted");
                        took.await.unwrap();
                    }
                    Shape::OnAContendedParent => {
                        crate::test_support::posts::contends_on_record(s, &parent.0, "arcade")
                            .await;
                    }
                    _ => {
                        let road = crate::refusal_hold::Road::Upgrade;
                        let why = crate::retire_guard::FAILED_UNANSWERED;
                        let now = chrono::Utc::now().timestamp();
                        crate::refusal_hold::open(s, &parent.0, road, why, now)
                            .await
                            .unwrap();
                    }
                }
                let (txid, _) = year.payment(&[&parent, &other], FAILED).await;
                year.unanswered(&txid).await;
                year.back(mine.1).await;
            }
            Shape::BesideALaterFailedOne => {
                let (earlier, _) = year.payment(&[&mine], FAILED).await;
                year.unanswered(&earlier).await;
                let (later, _) = year.payment(&[&mine, &other], FAILED).await;
                year.answered(&later, Said::Refused).await;
            }
            Shape::BesideALaterLiveOne => {
                let (earlier, _) = year.payment(&[&mine], FAILED).await;
                year.unanswered(&earlier).await;
                year.payment(&[&mine, &other], ("sending", "unsent")).await;
            }
            Shape::BeatenTwoBelowALiveOne => {
                let beaten = year.payment(&[&mine], ("failed", "doubleSpend")).await;
                let between = year.payment(&[&beaten], FAILED).await;
                let top = year
                    .payment(&[&between, &other], ("unproven", "unmined"))
                    .await;
                let took = year
                    .storage
                    .record_broadcast_status(&top.0, "arcade", "accepted");
                took.await.unwrap();
            }
            Shape::BeatenAndPurgedTwoBelowALiveOne
            | Shape::BeatenAndRewordedTwoBelowALiveOne
            | Shape::BeatenAndRewordedUnderALiveOne => {
                let beaten = year.payment(&[&mine], ("failed", "doubleSpend")).await;
                let mut below = beaten.clone();
                if shape != Shape::BeatenAndRewordedUnderALiveOne {
                    below = year.payment(&[&beaten], FAILED).await;
                }
                let (top, _) = year
                    .payment(&[&below, &other], ("unproven", "unmined"))
                    .await;
                let took = year
                    .storage
                    .record_broadcast_status(&top, "arcade", "accepted");
                took.await.unwrap();
                if shape == Shape::BeatenAndPurgedTwoBelowALiveOne {
                    year.back(mine.1).await;
                }
                // This version opened the store, and the library's passes came after.
                year.opened().await;
                let since = if shape == Shape::BeatenAndPurgedTwoBelowALiveOne {
                    "DELETE FROM proven_tx_reqs WHERE txid = ?"
                } else {
                    "UPDATE proven_tx_reqs SET status = 'invalid', history = '{}' WHERE txid = ?"
                };
                for write in [
                    since,
                    "UPDATE transactions SET created_at = datetime('now', '-60 days') \
                     WHERE txid = ?",
                ] {
                    let write = sqlx::query(write).bind(&beaten.0);
                    write.write_on(&year.storage).await.unwrap();
                }
            }
            Shape::OnAParentWithAProof
            | Shape::OnAnOrphanOfTheNotes
            | Shape::OnAParentTakenOnce => {
                let parent = year.payment(&[&mine], FAILED).await;
                let sql = if shape == Shape::OnAnOrphanOfTheNotes {
                    r#"UPDATE proven_tx_reqs SET history = '{"notes":[{"what":
                       "immediateBroadcastHint","when":"2026-01-01T00:00:00Z","attempts":1,
                       "outcome":"orphanMempool","words":["ArcadeV2: error [orphanMempool]"]}]}'
                     WHERE txid = ?"#
                } else if shape == Shape::OnAParentWithAProof {
                    "INSERT INTO proven_txs (txid, height, idx, merkle_path, raw_tx, block_hash, \
                       merkle_root, created_at, updated_at) \
                     SELECT txid, 900000, 0, x'00', raw_tx, '00', '00', datetime('now'), \
                       datetime('now') FROM transactions WHERE txid = ?"
                } else {
                    "INSERT INTO refusal_hold_meta (key, value) VALUES ('taken:' || ?, '1')"
                };
                year.back(mine.1).await;
                year.opened().await;
                let write = sqlx::query(sql).bind(&parent.0);
                write.write_on(&year.storage).await.unwrap();
                let (txid, _) = year.payment(&[&parent, &other], FAILED).await;
                year.unanswered(&txid).await;
            }
            Shape::Purged | Shape::PurgedUnderALiveOne | Shape::OnAPurgedParent => {
                let one = year.payment(&[&mine], FAILED).await;
                year.answered(&one.0, Said::Refused).await;
                for old in [
                    "UPDATE transactions SET created_at = datetime('now', '-60 days')",
                    "UPDATE proven_tx_reqs SET updated_at = datetime('now', '-60 days')",
                ] {
                    sqlx::query(old).write_on(&year.storage).await.unwrap();
                }
                year.purge().await;
                if shape != Shape::Purged {
                    year.back(mine.1).await;
                }
                if shape == Shape::PurgedUnderALiveOne {
                    year.payment(&[&one], ("sending", "unsent")).await;
                } else if shape == Shape::OnAPurgedParent {
                    let (txid, _) = year.payment(&[&one, &other], FAILED).await;
                    year.unanswered(&txid).await;
                }
            }
            Shape::Refused | Shape::Taken => {
                let (txid, _) = year.payment(&[&mine], FAILED).await;
                year.answered(&txid, Said::Refused).await;
                if shape == Shape::Taken {
                    let took = year
                        .storage
                        .record_broadcast_status(&txid, "arcade", "accepted");
                    took.await.unwrap();
                }
            }
        }
        year.opened().await;
        year
    }

    async fn opened(&self) {
        self.storage.index_inputs_again().await.unwrap();
        crate::store::first_open(&self.storage).await.unwrap();
    }
}

/// What the count says of the store that `plant` makes, and the failed payments
/// that any of the roads held on a store like it.
async fn counted_and_held<F>(plant: impl Fn() -> F) -> (i64, usize)
where
    F: std::future::Future<Output = Year>,
{
    let mut held = std::collections::BTreeSet::new();
    let mut counted = None;
    for road in DRIVEN {
        let year = plant().await;
        let failed =
            "SELECT txid FROM transactions WHERE status = 'failed' ORDER BY transaction_id";
        let failed = year.reading(failed).await;
        let said = year.would_hold_by_the_query().await;
        assert_eq!(*counted.get_or_insert(said), said, "one store, one count");
        Box::pin(drive(&year, road)).await;
        for txid in year.ever_held(&failed).await {
            // Each planting has txids of its own: a payment is its place.
            held.insert(failed.iter().position(|one| *one == txid).unwrap());
        }
    }
    (counted.unwrap(), held.len())
}

#[tokio::test]
async fn the_owners_count_is_never_under_what_the_roads_hold() {
    never_under(&SHAPES[..8]).await;
}

#[tokio::test]
async fn the_owners_count_is_never_under_what_the_roads_hold_of_a_purged_or_a_taken_one() {
    never_under(&SHAPES[8..15]).await;
}

#[tokio::test]
async fn the_owners_count_is_never_under_what_the_roads_hold_of_a_request_gone_since() {
    never_under(&SHAPES[15..]).await;
}

async fn never_under(shapes: &[(Shape, i64, i64)]) {
    let mut wrong = Vec::new();
    for (shape, holds, more) in shapes.iter().copied() {
        let (counted, held) = Box::pin(counted_and_held(|| Year::shaped(shape))).await;
        let held = i64::try_from(held).unwrap();
        println!("{shape:?}: the count says {counted}, the roads hold {held}");
        if (held, counted) != (holds, holds + more) {
            wrong.push(format!("{shape:?}: counted {counted}, held {held}"));
        }
    }
    assert_eq!(wrong, [""; 0]);
}

/// The three tables that the file makes on a store with none are the wallet's own,
/// column for column, so a copy it was run on is a store as before.
#[tokio::test]
async fn the_owners_count_makes_no_table_of_its_own() {
    let columns = |year: &Year| {
        let pool = year.storage.pool().clone();
        async move {
            let sql = "SELECT m.name || '.' || c.name || ' ' || c.type || ' ' || c.'notnull' \
                         || ' ' || COALESCE(c.dflt_value, '') || ' ' || c.pk \
                       FROM sqlite_master m JOIN pragma_table_info(m.name) c \
                       WHERE m.name IN ('refusal_holds', 'refusal_hold_meta', 'tracker_states') \
                       ORDER BY 1";
            let read = sqlx::query_scalar::<_, String>(sql).fetch_all(&pool);
            read.await.unwrap()
        }
    };
    let counted = Year::new().await;
    assert_eq!(columns(&counted).await, [""; 0]);
    counted.would_hold_by_the_query().await;
    let ours = Year::new().await;
    crate::store::refusal_hold::ensure_schema(&ours.storage)
        .await
        .unwrap();
    crate::tracker_host::feed_cursor(&ours.storage)
        .await
        .unwrap();
    assert_eq!(columns(&counted).await, columns(&ours).await);
}

/// The store of a year, eleven kinds of old failed payment, [`EACH`] of each: the
/// roads hold those beaten and taken ([`Old::BeatenAndTaken`]), whose coin
/// `reconcile-outputs` would turn on. The count says six more: those that share a
/// coin with a payment a broadcaster has, or are built on one
/// ([`Old::SpentAgainLive`], [`Old::OnALiveParent`]). No road ends that one while the
/// broadcaster has it, and once it is mined it leaves the first of them dead and
/// the second with nothing to keep.
///
/// Purged, those built on a failed payment are held for the coin they lock, and
/// those beaten and taken wait for the network with no hold: the name of what beat
/// them went with the request.
#[tokio::test]
async fn the_owners_count_on_a_store_of_a_year() {
    let (counted, held) = Box::pin(counted_and_held(Year::full)).await;
    println!("a year: the count says {counted}, the roads hold {held}");
    assert_eq!((counted, held), (9, EACH));
    let (counted, held) = Box::pin(counted_and_held(Year::full_and_purged)).await;
    println!("a year, purged: the count says {counted}, the roads hold {held}");
    assert_eq!((counted, held), (12, EACH));
}
