//! AN UPGRADE TAKES NOTHING FROM A PERSON THAT THEY COULD SPEND THE DAY BEFORE,
//! AND OPENS NOTHING ON THEIR HISTORY (#746): a store as a year of the released
//! line leaves it, then the first passes after the upgrade, as `serve` and as
//! `daemon` run them, under each value of `REFUSED_PAYMENT_COINS`.
//!
//! The store is the one the spend gate's and this module's tests plant
//! (`storage_for_named`, `mined_coin`, `raw_tx`): the library's own schema and
//! real bytes, none of the hold record's tables, no post record, and each old
//! post as the note its version of the library wrote (`test_support::posts`).

use super::*;
use crate::refusal_hold::beaten as closes;
use crate::refusal_hold::Road;
use crate::store::refusal_hold::basket_beside_holds;
use crate::test_support::posts::{offered_again, posted, Said};
use crate::test_support::Markers;
use bsv_wallet_toolbox::services::mock::{MockErrorKind, MockResponse};

/// A year, in days and in seconds.
const DAYS: i64 = 365;
const A_YEAR: i64 = DAYS * 86_400;

/// The clock of a pass.
struct Now(u64);

impl bsv_tracker::Clock for Now {
    fn now(&self) -> u64 {
        self.0
    }
}

/// How many payments of each kind.
const EACH: usize = 3;

/// One way an old payment failed, and what became of its coins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Old {
    /// Nobody answered its post; its coin came back and is on offer.
    Unanswered,
    /// The same, the library having written that it was offered again.
    OfferedAgain,
    /// Built on a failed payment, whose change it spends: its own coin and
    /// that one's came back.
    BelowAFailedParent,
    /// The same, its own coin locked still.
    BelowAFailedParentLocked,
    /// Its coin came back and a later payment, mined since, spent it.
    SpentAgain,
    /// The same, its other coin locked still.
    SpentAgainLocked,
    /// Its coin came back and a later payment, not mined yet, spends it.
    SpentAgainLive,
    /// Its coin was found spent for good, and is locked for ever.
    SpentForGood,
    /// Built on a payment that a broadcaster took and that stands.
    OnALiveParent,
    /// Beaten by a transaction of somebody else's, and a broadcaster had taken
    /// it: the coin that one took is gone, the other came back.
    BeatenAndTaken,
    /// Nobody answered its first post, which the releases 0.13.1 to 0.13.10 of
    /// the library noted in a word alone; its coin came back.
    KnownByItsHint,
}

const KINDS: [Old; 11] = [
    Old::Unanswered,
    Old::OfferedAgain,
    Old::BelowAFailedParent,
    Old::BelowAFailedParentLocked,
    Old::SpentAgain,
    Old::SpentAgainLocked,
    Old::SpentAgainLive,
    Old::SpentForGood,
    Old::OnALiveParent,
    Old::BeatenAndTaken,
    Old::KnownByItsHint,
];

/// The note an old release left of a post that nobody answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Left {
    /// The post, with each broadcaster's answer.
    Post,
    /// Its outcome in a word (`immediateBroadcastHint`).
    Hint,
}

/// The store, and the next coin's seed.
struct Year {
    storage: StorageSqlx,
    user: i64,
    basket: i64,
    seed: u8,
}

impl Year {
    async fn new() -> Self {
        let identity = "02".to_string() + &"ab".repeat(32);
        let (storage, user, basket) = storage_for_named(&identity, "a-year").await;
        Self {
            storage,
            user,
            basket,
            seed: 0,
        }
    }

    /// Every kind, [`EACH`] of each, and three coins nothing ever spent.
    async fn full() -> Self {
        let mut year = Self::new().await;
        for kind in KINDS {
            for _ in 0..EACH {
                year.plant(kind).await;
            }
        }
        for _ in 0..3 {
            year.coin().await;
        }
        let s = &year.storage;
        for sql in [
            "UPDATE transactions SET created_at = datetime('now', ?1), updated_at = datetime('now', ?1)",
            "UPDATE proven_tx_reqs SET created_at = datetime('now', ?1), updated_at = datetime('now', ?1)",
            "UPDATE outputs SET created_at = datetime('now', ?1), updated_at = datetime('now', ?1)",
        ] {
            let aged = sqlx::query(sql).bind(format!("-{DAYS} days"));
            aged.write_on(s).await.unwrap();
        }
        s.index_inputs_again().await.unwrap();
        year
    }

    /// The same after the hourly purge of `daemon`'s, which deletes the request of
    /// each payment that failed a month ago; `serve` alone never runs it.
    async fn full_and_purged() -> Self {
        let year = Self::full().await;
        year.purge().await;
        year
    }

    async fn purge(&self) {
        let old = bsv_wallet_toolbox::storage::PurgeParams {
            max_age_days: 30,
            purge_completed: false,
            purge_failed: true,
        };
        let purged = bsv_wallet_toolbox::MonitorStorage::purge_data(&self.storage, old);
        assert!(purged.await.unwrap().count > 0);
    }

    async fn coin(&mut self) -> (String, i64) {
        self.seed += 1;
        mined_coin(
            &self.storage,
            (self.user, self.basket),
            self.seed,
            5_000,
            901,
        )
        .await
    }

    /// A payment of ours that spends `spends` and reads `status`, its request
    /// `request`: its txid and its own output's row.
    async fn payment(
        &self,
        spends: &[&(String, i64)],
        (status, request): (&str, &str),
    ) -> (String, i64) {
        let from: Vec<(&str, u32)> = spends.iter().map(|(txid, _)| (txid.as_str(), 0)).collect();
        let pays = [
            (700, p2pkh([self.seed; 20])),
            (1, p2pkh([status.len() as u8; 20])),
        ];
        let raw = raw_tx(&from, &pays);
        let txid = txid_of(&raw);
        let s = &self.storage;
        let at = (self.user, self.basket);
        let output = coin(s, at, &txid, true, None, 700, 90).await;
        super::super::insert_req(s, &txid, request, "{}").await;
        for sql in [
            "UPDATE transactions SET raw_tx = ?1, status = ?3 WHERE txid = ?2",
            "UPDATE proven_tx_reqs SET raw_tx = ?1 WHERE txid = ?2 AND ?3 = ?3",
        ] {
            let write = sqlx::query(sql).bind(&raw).bind(&txid).bind(status);
            write.write_on(s).await.unwrap();
        }
        if status == "failed" {
            self.off(output).await;
        }
        for (_, id) in spends {
            self.locked(*id, &txid).await;
        }
        (txid, output)
    }

    async fn off(&self, output: i64) {
        sqlx::query("UPDATE outputs SET spendable = 0 WHERE output_id = ?")
            .bind(output)
            .write_on(&self.storage)
            .await
            .unwrap();
    }

    async fn locked(&self, output: i64, by: &str) {
        sqlx::query(
            "UPDATE outputs SET spendable = 0, spent_by = \
             (SELECT transaction_id FROM transactions WHERE txid = ?) WHERE output_id = ?",
        )
        .bind(by)
        .bind(output)
        .write_on(&self.storage)
        .await
        .unwrap();
    }

    async fn back(&self, output: i64) {
        sqlx::query("UPDATE outputs SET spendable = 1, spent_by = NULL WHERE output_id = ?")
            .bind(output)
            .write_on(&self.storage)
            .await
            .unwrap();
    }

    /// A post a year ago that no broadcaster answered.
    async fn unanswered(&self, txid: &str) {
        let at = chrono::Utc::now().timestamp() - A_YEAR;
        posted(&self.storage, txid, at, &[("WoC", Said::Silent)]).await;
    }

    /// The same, as `left` says it.
    async fn unanswered_as(&self, txid: &str, left: Left) {
        if left == Left::Post {
            return self.unanswered(txid).await;
        }
        let at = chrono::Utc::now() - chrono::Duration::seconds(A_YEAR);
        let note = serde_json::json!({"what": "immediateBroadcastHint", "when": at.to_rfc3339(),
            "outcome": "serviceError", "attempts": 1, "words": ["WoC: no answer"],
            "nextReaskMinutes": 2});
        sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
            .bind(serde_json::json!({"notes": [note]}).to_string())
            .bind(txid)
            .write_on(&self.storage)
            .await
            .unwrap();
    }

    /// One payment of `kind`; its txid.
    async fn plant(&mut self, kind: Old) -> String {
        const FAILED: (&str, &str) = ("failed", "invalid");
        let (mine, other) = (self.coin().await, self.coin().await);
        let s = self.storage.clone();
        match kind {
            Old::Unanswered | Old::OfferedAgain | Old::SpentForGood => {
                let (txid, _) = self.payment(&[&mine], FAILED).await;
                self.unanswered(&txid).await;
                if kind == Old::SpentForGood {
                    s.adopt_locked_inputs().await.unwrap();
                    sqlx::query(
                        "UPDATE locked_input_checks SET last_verdict = 'spent-proven' \
                         WHERE output_id = ?",
                    )
                    .bind(mine.1)
                    .write_on(&s)
                    .await
                    .unwrap();
                    return txid;
                }
                self.back(mine.1).await;
                if kind == Old::OfferedAgain {
                    let at = chrono::Utc::now().timestamp() - A_YEAR + 600;
                    offered_again(&s, &txid, at, &[("WoC", Said::Silent)]).await;
                }
                txid
            }
            Old::KnownByItsHint => {
                let (txid, _) = self.payment(&[&mine], FAILED).await;
                self.unanswered_as(&txid, Left::Hint).await;
                self.back(mine.1).await;
                txid
            }
            Old::BelowAFailedParent | Old::BelowAFailedParentLocked => {
                let parent = self.payment(&[&other], FAILED).await;
                self.unanswered(&parent.0).await;
                let (txid, _) = self.payment(&[&parent, &mine], FAILED).await;
                self.unanswered(&txid).await;
                self.back(other.1).await;
                if kind == Old::BelowAFailedParent {
                    self.back(mine.1).await;
                }
                txid
            }
            Old::SpentAgain | Old::SpentAgainLocked | Old::SpentAgainLive => {
                let (txid, _) = self.payment(&[&mine, &other], FAILED).await;
                self.unanswered(&txid).await;
                if kind != Old::SpentAgainLocked {
                    self.back(other.1).await;
                }
                let words = match kind {
                    Old::SpentAgainLive => ("unproven", "unmined"),
                    _ => ("completed", "completed"),
                };
                let (_, change) = self.payment(&[&mine], words).await;
                self.back(change).await;
                txid
            }
            Old::OnALiveParent => {
                let parent = self.payment(&[&other], ("unproven", "unmined")).await;
                let (txid, _) = self.payment(&[&parent, &mine], FAILED).await;
                self.unanswered(&txid).await;
                self.back(parent.1).await;
                self.back(mine.1).await;
                txid
            }
            Old::BeatenAndTaken => {
                let (txid, _) = self
                    .payment(&[&mine, &other], ("failed", "doubleSpend"))
                    .await;
                let theirs = raw_tx(&[(&mine.0, 0)], &[(600, p2pkh([9; 20]))]);
                sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
                    .bind(serde_json::json!({"competitorsQueued": [txid_of(&theirs)]}).to_string())
                    .bind(&txid)
                    .write_on(&s)
                    .await
                    .unwrap();
                let took = s.record_broadcast_status(&txid, "arcade", "accepted");
                took.await.unwrap();
                self.unanswered(&txid).await;
                sqlx::query("UPDATE outputs SET spent_by = NULL WHERE output_id = ?")
                    .bind(mine.1)
                    .write_on(&s)
                    .await
                    .unwrap();
                self.back(other.1).await;
                txid
            }
        }
    }

    /// The coins on offer: on in their columns, and kept by no hold.
    async fn on_offer(&self) -> Vec<i64> {
        let kept = crate::store::refusal_hold::beside::Beside::read(self.storage.pool())
            .await
            .unwrap();
        let on: Vec<(i64, String, u32)> = sqlx::query_as(
            "SELECT o.output_id, t.txid, o.vout FROM outputs o \
               JOIN transactions t ON t.transaction_id = o.transaction_id \
             WHERE o.spendable = 1 AND o.spent_by IS NULL ORDER BY o.output_id",
        )
        .fetch_all(self.storage.pool())
        .await
        .unwrap();
        let on = on
            .into_iter()
            .filter(|(_, txid, vout)| !kept.keeps(txid, *vout));
        on.map(|(id, ..)| id).collect()
    }

    async fn balance(&self) -> u64 {
        basket_beside_holds(self.storage.pool()).await.unwrap()
    }

    /// Every hold a pass opened: the rows the first open writes ended are none.
    async fn holds(&self) -> Vec<(String, String)> {
        let open = crate::refusal_hold::open_holds(self.storage.pool()).await;
        let open = open.unwrap().into_iter();
        open.map(|hold| (hold.txid, hold.reason)).collect()
    }

    /// Every locked coin is due to be asked about.
    async fn due_again(&self) {
        sqlx::query("UPDATE locked_input_checks SET next_check_at = datetime('now', '-1 hour')")
            .write_on(&self.storage)
            .await
            .unwrap();
    }

    /// The first passes after the upgrade, `daemon`'s or `serve`'s, two of
    /// each: no chain index answers, so none frees a coin.
    async fn first_passes(&self, coins: RefusedPaymentCoins, daemon: bool) {
        let silent = MockWalletServices::builder()
            .is_utxo_response(MockResponse::Error(
                MockErrorKind::ServiceError,
                "no index answers".to_string(),
            ))
            .build();
        self.passes(&silent, coins, daemon).await;
    }

    async fn passes(
        &self,
        services: &MockWalletServices,
        coins: RefusedPaymentCoins,
        daemon: bool,
    ) {
        let s = &self.storage;
        let tick = TickOptions {
            refused_coins: coins,
            ..tick()
        };
        crate::store::first_open(s).await.unwrap();
        let _ = crate::refusal_hold::log_open_at_start(s).await;
        for _ in 0..2 {
            if daemon {
                let holding = Holding::new(coins, Road::Daemon);
                reconcile_with(
                    s,
                    HoldingAt(holding, Some((services, &tick))),
                    0,
                    30,
                    true,
                    |_txid| async { super::super::absent_everywhere() },
                    |_source, _vout| async { InputSpend::Unknown },
                )
                .await
                .unwrap();
                run_sweep(s, services, true, (30, &tick)).await.unwrap();
            }
            let now = u64::try_from(chrono::Utc::now().timestamp()).unwrap();
            crate::broadcast_reconcile::run_served_pass(
                s,
                services,
                &Now(now),
                &tick,
                None,
                None,
                30,
            )
            .await
            .unwrap();
            closes::close_before_spend(s, services, &tick).await;
        }
    }
}

/// U5: a store of a year, ten kinds of old failed payment, and the first
/// passes after the upgrade: no hold is opened, no coin that was on offer is
/// withheld, the balance is the same to the satoshi, and nothing is said.
#[tokio::test]
async fn an_upgrade_opens_no_hold_and_withholds_no_coin() {
    for coins in [RefusedPaymentCoins::Hold, RefusedPaymentCoins::Release] {
        for (daemon, purged) in [(false, false), (true, false), (false, true), (true, true)] {
            let year = match purged {
                true => Year::full_and_purged().await,
                false => Year::full().await,
            };
            let (balance, offered) = (year.balance().await, year.on_offer().await);
            assert!(offered.len() > KINDS.len(), "{offered:?}");
            let (markers, _guard) = Markers::capture();
            year.first_passes(coins, daemon).await;
            let at = format!("{coins:?}, daemon {daemon}, purged {purged}");
            assert_eq!(year.holds().await, [], "{at}: held");
            assert_eq!(year.on_offer().await, offered, "{at}: withheld");
            assert_eq!(year.balance().await, balance, "{at}");
            for marker in ["refusal_held", "refusal_holds_share", "refusal_holds_open"] {
                assert_eq!(markers.named(marker).len(), 0, "{at}: {marker}");
            }
        }
    }
}

/// The coins of old payments that are locked still and that no road waits for
/// any more come back at the first pass where an index calls them unspent, and
/// nothing else moves: what an upgrade gives, and takes from nobody.
#[tokio::test]
async fn a_dead_payments_locked_coin_comes_back_after_an_upgrade() {
    for coins in [RefusedPaymentCoins::Hold, RefusedPaymentCoins::Release] {
        let year = Year::full().await;
        let offered = year.on_offer().await;
        year.passes(&MockWalletServices::new(), coins, true).await;
        assert_eq!(year.holds().await, [], "{coins:?}");
        let now = year.on_offer().await;
        assert!(offered.iter().all(|id| now.contains(id)), "{coins:?}");
        let locked = [Old::BelowAFailedParentLocked, Old::SpentAgainLocked];
        assert_eq!(now.len(), offered.len() + locked.len() * EACH, "{coins:?}");
    }
}

/// The same where the purge deleted what each was answered: one that shares its
/// other coin with a mined payment gives its locked one back. One built on a payment
/// that nobody can say was refused is held for its own locked coin, and that coin
/// alone: nothing that was on offer is withheld, and `release-held` ends it.
#[tokio::test]
async fn a_forgotten_payments_locked_coin_is_held_and_released() {
    for coins in [RefusedPaymentCoins::Hold, RefusedPaymentCoins::Release] {
        let year = Year::full_and_purged().await;
        let (balance, offered) = (year.balance().await, year.on_offer().await);
        let answers = MockWalletServices::new();
        year.passes(&answers, coins, true).await;
        let holds = year.holds().await;
        assert_eq!(holds.len(), EACH, "{coins:?}: {holds:?}");
        let now = year.on_offer().await;
        assert!(offered.iter().all(|id| now.contains(id)), "{coins:?}");
        assert_eq!(now.len(), offered.len() + EACH, "{coins:?}");
        assert!(year.balance().await >= balance, "{coins:?}");
        for (txid, _) in holds {
            let said = crate::tracker_words_witnesses::release_held::release(&year.storage, &txid);
            let said = said.await;
            let released = matches!(said, crate::refusal_hold::release::Verdict::Released(_));
            assert!(released, "{coins:?}: {said:?}");
        }
        year.due_again().await;
        year.passes(&answers, coins, true).await;
        assert_eq!(year.holds().await, [], "{coins:?}: held again");
        assert_eq!(
            year.on_offer().await.len(),
            offered.len() + 2 * EACH,
            "{coins:?}"
        );
    }
}

/// THE STEP WHERE A HOLD OPENS: an old payment that nobody answered of still
/// locks a coin, and its other one is on offer. While no index calls the locked
/// one unspent nothing is freed, so nothing is held. Under `hold` it is held when
/// one does, for that coin alone: the other stays on offer. Under `release` the
/// setting's own road ended it, so the coin comes back and nothing is held. The
/// dry run's preview names it, and writes nothing.
#[tokio::test]
async fn a_hold_opens_where_a_coin_would_be_freed_and_lists_no_coin_on_offer() {
    for (coins, holds, left) in [
        (RefusedPaymentCoins::Hold, true, Left::Post),
        (RefusedPaymentCoins::Hold, true, Left::Hint),
        (RefusedPaymentCoins::Release, false, Left::Post),
        (RefusedPaymentCoins::Release, false, Left::Hint),
    ] {
        let mut year = Year::full().await;
        let (locked, back) = (year.coin().await, year.coin().await);
        let (txid, _) = year.payment(&[&locked, &back], ("failed", "invalid")).await;
        year.unanswered_as(&txid, left).await;
        year.back(back.1).await;
        year.storage.index_inputs_again().await.unwrap();
        let (balance, offered) = (year.balance().await, year.on_offer().await);
        assert!(offered.contains(&back.1));
        let preview = crate::refusal_hold::hold_preview(&year.storage, coins).await;
        let named = preview
            .unwrap()
            .map(|one| one.would_hold)
            .unwrap_or_default();
        let one = crate::store::refusal_hold::Opened {
            held_inputs: 1,
            held_satoshis: 5_000,
        };
        assert_eq!(
            named,
            if holds {
                vec![(txid.clone(), one)]
            } else {
                vec![]
            }
        );
        // Those of the year and this one: the count is of `hold`.
        let counted = year.would_hold_by_the_query().await;
        assert_eq!(counted, 10, "{left:?}");

        year.first_passes(coins, false).await;
        assert_eq!(year.on_offer().await, offered, "{coins:?}");
        assert_eq!(year.balance().await, balance, "{coins:?}");
        assert_eq!(
            year.holds().await,
            [],
            "{coins:?}, {left:?}: no index answers"
        );

        // The index answers, once the coin is due again.
        year.due_again().await;
        let tick = TickOptions {
            refused_coins: coins,
            ..tick()
        };
        let answers = MockWalletServices::new();
        run_sweep(&year.storage, &answers, true, (30, &tick))
            .await
            .unwrap();
        let now = year.on_offer().await;
        assert_eq!(now.contains(&locked.1), !holds, "{coins:?}");
        assert!(offered.iter().all(|id| now.contains(id)), "{coins:?}");
        let held: Vec<String> = year
            .holds()
            .await
            .into_iter()
            .map(|(txid, _)| txid)
            .collect();
        assert_eq!(held, if holds { vec![txid.clone()] } else { vec![] });
        let listed: Vec<String> =
            sqlx::query_scalar("SELECT source_txid FROM refusal_hold_inputs WHERE txid = ?")
                .bind(&txid)
                .fetch_all(year.storage.pool())
                .await
                .unwrap();
        assert_eq!(
            listed,
            if holds {
                vec![locked.0.clone()]
            } else {
                vec![]
            }
        );
    }
}

/// THE WAY OUT of an old payment that nobody answered of and that locks a coin
/// with no hold, under `serve` and under `daemon`: both run the served pass, which
/// asks a chain index of the coin when it is due and holds the payment where the
/// coin is called unspent; `release-held` ends the hold, and the next re-check
/// gives the coin back. Until then `actions --held` lists it and names the acts.
#[tokio::test]
async fn an_old_payments_locked_coin_comes_back_by_a_pass_and_a_release() {
    let hold = RefusedPaymentCoins::Hold;
    for daemon in [false, true] {
        for left in [Left::Post, Left::Hint] {
            let at = format!("daemon {daemon}, {left:?}");
            let mut year = Year::new().await;
            let locked = year.coin().await;
            let (txid, _) = year.payment(&[&locked], ("failed", "invalid")).await;
            year.unanswered_as(&txid, left).await;
            year.storage.index_inputs_again().await.unwrap();
            year.first_passes(hold, daemon).await;
            assert_eq!(year.holds().await, [], "{at}");
            let listed = crate::retire_guard::locked_with_no_hold(&year.storage).await;
            let listed = listed.unwrap();
            assert_eq!(listed.len(), 1, "{at}: {listed:?}");
            let said = crate::commands::held::add_locked(String::new(), &listed, false);
            for act in ["reconcile-broadcasts --execute", "release-held"] {
                assert!(said.contains(act), "{at}: {said}");
            }

            year.due_again().await;
            let answers = MockWalletServices::new();
            year.passes(&answers, hold, daemon).await;
            assert_eq!(year.holds().await.len(), 1, "{at}: not held");
            assert!(!year.on_offer().await.contains(&locked.1), "{at}: offered");

            let said = crate::tracker_words_witnesses::release_held::release(&year.storage, &txid);
            let said = said.await;
            let released = matches!(said, crate::refusal_hold::release::Verdict::Released(_));
            assert!(released, "{at}: {said:?}");
            year.due_again().await;
            year.passes(&answers, hold, daemon).await;
            assert_eq!(year.on_offer().await, [locked.1], "{at}: not back");
            assert_eq!(year.holds().await, [], "{at}: held again");
        }
    }
}

/// U5's preview on the store of a year: nothing.
#[tokio::test]
async fn the_preview_says_nothing_of_a_year() {
    let year = Year::full().await;
    let preview = |coins| crate::refusal_hold::hold_preview(&year.storage, coins);
    let held = preview(RefusedPaymentCoins::Hold).await.unwrap().unwrap();
    assert_eq!(held.would_hold, []);
    assert!(held.lines()[0].contains("would hold 0 payment(s)"));
    let released = preview(RefusedPaymentCoins::Release).await.unwrap();
    assert_eq!(released, None);
}

mod count;

/// THE FIGURE: a hold counts no coin that another standing payment spends, and
/// counts it once that one has failed, in the line of the hold and in the total,
/// where it is one coin however many failed payments list it.
#[tokio::test]
async fn a_hold_counts_a_coin_again_once_the_other_that_spends_it_failed() {
    let mut year = Year::new().await;
    let (its, shared) = (year.coin().await, year.coin().await);
    let (held, _) = year.payment(&[&its, &shared], ("failed", "invalid")).await;
    let (other, _) = year.payment(&[&shared], ("sending", "sending")).await;
    year.storage.index_inputs_again().await.unwrap();
    let reason = ("upgrade", "a test's");
    let opened = crate::store::refusal_hold::open_by_bytes(&year.storage, &held, reason, 1);
    assert_eq!(opened.await.unwrap().unwrap().held_satoshis, 5_000);
    let figures = || async {
        let pool = year.storage.pool();
        let rows = crate::store::refusal_hold::open_holds(pool).await.unwrap();
        let sum = crate::store::refusal_hold::open_sum(pool).await.unwrap();
        (rows[0].held_satoshis, sum)
    };
    assert_eq!(figures().await, (5_000, (1, 5_000)));
    for word in ["completed", "unproven", "failed"] {
        sqlx::query("UPDATE transactions SET status = ? WHERE txid = ?")
            .bind(word)
            .bind(&other)
            .write_on(&year.storage)
            .await
            .unwrap();
        let sats = if word == "failed" { 10_000 } else { 5_000 };
        let sum = u64::try_from(sats).unwrap();
        assert_eq!(figures().await, (sats, (1, sum)), "{word}");
    }
}
