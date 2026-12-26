//! Repeated passes of `reconcile-outputs` go on (#771): each chain phase
//! starts after the output row its last pass stopped at, whatever its bound.
//!
//! The store is a file, opened again for every pass, so the place a pass
//! goes on from is the one the command before it left there. Every probe
//! answers "unknown", which moves no coin: only the place can make two
//! passes differ.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::PathBuf;

use bsv_wallet_toolbox::StorageSqlx;

use super::back_on_tests::{run_sql, snapshot, turn_off};
use super::{back_on_lines, chain_check_lines, first_share, reconcile, OutputsReport, Standing};
use crate::commands::cleanup_abandoned::InputSpend;
use crate::store::back_on::{keep_place, place, Phase};
use crate::test_support::coins::{coin, storage_at};

const DAY: i64 = 24 * 60;

/// Whether a phase asks about the coins that read off, and its place.
const PHASES: [(bool, Phase); 2] = [(false, Phase::On), (true, Phase::Off)];

/// A wallet's file whose coins are the rows 1, 2, 3, in that order.
struct Store {
    _dir: tempfile::TempDir,
    file: PathBuf,
}

impl Store {
    /// One mined coin per entry of `ages`, that many minutes since it
    /// changed; reading off with no spender when `off`.
    async fn of(ages: &[i64], off: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Self {
            file: dir.path().join("wallet.db"),
            _dir: dir,
        };
        let (storage, user, basket) = storage_at(&store.file, &"02".repeat(33)).await;
        for (n, age) in (1..).zip(ages) {
            let txid = format!("{n:02x}").repeat(32);
            let id = coin(
                &storage,
                (user, basket),
                &txid,
                false,
                Some(900),
                1_000,
                *age,
            )
            .await;
            assert_eq!(id, n);
            if off {
                turn_off(&storage, id).await;
            }
        }
        store
    }

    async fn open(&self) -> StorageSqlx {
        StorageSqlx::open(self.file.to_str().unwrap())
            .await
            .unwrap()
    }

    /// One pass on the file opened anew: the rows it asked the chain about,
    /// in order, and its report.
    async fn pass(&self, execute: bool, bound: usize) -> (Vec<i64>, OutputsReport) {
        let asked = RefCell::new(Vec::new());
        let report = reconcile(&self.open().await, execute, bound, |txid, _vout| {
            let row = i64::from_str_radix(&txid[..2], 16).unwrap();
            asked.borrow_mut().push(row);
            async { InputSpend::Unknown }
        })
        .await
        .unwrap();
        (asked.into_inner(), report)
    }

    /// One statement on the file.
    async fn sql(&self, sql: &'static str) {
        run_sql(&self.open().await, sql).await;
    }

    /// The place `phase` goes on after, as the file holds it.
    async fn place(&self, phase: Phase) -> i64 {
        place(self.open().await.pool(), phase).await.unwrap()
    }

    /// The rows each of `passes` executing passes asked about.
    async fn passes(&self, passes: usize, bound: usize) -> Vec<Vec<i64>> {
        let mut asked = Vec::new();
        for _ in 0..passes {
            asked.push(self.pass(true, bound).await.0);
        }
        asked
    }
}

/// Five outputs and a bound of two: two passes ask about different ones, the
/// third asks about the last and goes on from the first, and the report says
/// where each stopped. `phase` reads its standing, how many it asked and how
/// many the bound left from the report.
async fn goes_on_and_starts_again(
    store: Store,
    phase: impl Fn(OutputsReport) -> (Standing, usize, usize),
) {
    let want = [
        ([1, 2], (1, 2), 3),
        ([3, 4], (3, 4), 1),
        ([5, 1], (5, 1), 4),
        ([2, 3], (2, 3), 2),
    ];
    for (asked, rows, left) in want {
        let (went, report) = store.pass(true, 2).await;
        assert_eq!(went, asked);
        let (rows, next) = (Some(rows), rows.1);
        assert_eq!(phase(report), (Standing { rows, left, next }, 2, 3));
    }
}

#[tokio::test]
async fn repeated_passes_ask_about_every_spendable_output_and_start_again() {
    goes_on_and_starts_again(Store::of(&[9; 5], false).await, |report| {
        (
            report.on_standing,
            report.chain_checked,
            report.more_to_check,
        )
    })
    .await;
}

/// The same for the coins that read off, none changed in the last day.
#[tokio::test]
async fn repeated_passes_ask_about_every_coin_that_reads_off_and_start_again() {
    goes_on_and_starts_again(Store::of(&[3 * DAY; 5], true).await, |report| {
        (report.off_standing, report.back_on_checked, report.more_off)
    })
    .await;
}

/// A pass that stops at the last row leaves the next one the first.
#[tokio::test]
async fn a_pass_that_ends_at_the_last_output_starts_the_next_from_the_first() {
    let store = Store::of(&[9; 4], false).await;
    assert_eq!(store.passes(3, 2).await, [[1, 2], [3, 4], [1, 2]]);
}

/// Row 3 changed an hour ago: every pass asks about it first, wherever the
/// place stands, and the rest of the bound goes on through the others.
#[tokio::test]
async fn a_coin_changed_in_the_last_day_is_asked_about_first_at_every_pass() {
    let old = 3 * DAY;
    let store = Store::of(&[old, old, 60, old, old], true).await;
    let asked = store.passes(5, 2).await;
    assert_eq!(asked, [[3, 1], [3, 2], [3, 4], [3, 5], [3, 1]]);
}

/// More coins changed in the last day than the bound: the newest come first
/// at every pass, a quarter of the bound still goes on by the place, and
/// every coin is reached, the old ones and the day's that did not fit.
#[tokio::test]
async fn more_coins_changed_in_a_day_than_the_bound_do_not_stop_the_place() {
    let old = 3 * DAY;
    let store = Store::of(&[old, 60, 50, 40, 30, 20, old], true).await;
    let asked = store.passes(4, 4).await;
    let want = [[6, 5, 4, 1], [6, 5, 4, 2], [6, 5, 4, 3], [6, 5, 4, 7]];
    assert_eq!(asked, want);
}

/// The day's coins never take the whole bound, nor more than three quarters
/// of it.
#[test]
fn at_least_one_check_of_every_bound_goes_on_from_the_place() {
    assert_eq!(
        [1, 2, 3, 4, 5, 6, 7, 8].map(first_share),
        [0, 1, 2, 3, 3, 4, 5, 6]
    );
    assert_eq!((first_share(0), first_share(200)), (0, 150));
}

/// The smallest bounds, with more coins of the day than any of them: the
/// place moves at every pass, and within as many passes as there are coins
/// each one is asked about, the old ones among them.
#[tokio::test]
async fn a_bound_below_four_still_goes_on_through_every_coin() {
    let old = 3 * DAY;
    for bound in 1..=3 {
        let store = Store::of(&[old, 60, 50, 40, 30, old], true).await;
        let (mut reached, mut stood) = (BTreeSet::new(), 0);
        for nth in 1..=6 {
            reached.extend(store.pass(true, bound).await.0);
            let stands = store.place(Phase::Off).await;
            assert_ne!(stands, stood, "bound {bound}, pass {nth}");
            stood = stands;
        }
        assert_eq!(Vec::from_iter(reached), [1, 2, 3, 4, 5, 6], "bound {bound}");
    }
}

/// The place is a row number, not a count: rows that are gone, the one it
/// stands on among them, are stepped over.
#[tokio::test]
async fn rows_that_are_gone_are_stepped_over() {
    for off in [false, true] {
        let store = Store::of(&[3 * DAY; 7], off).await;
        store
            .sql("DELETE FROM outputs WHERE output_id IN (2, 5)")
            .await;
        assert_eq!(store.passes(1, 2).await, [[1, 3]], "off: {off}");
        store.sql("DELETE FROM outputs WHERE output_id = 3").await;
        assert_eq!(store.passes(2, 2).await, [[4, 6], [7, 1]], "off: {off}");
    }
}

/// A place past the last row (the rows after it are gone) starts from the
/// first.
#[tokio::test]
async fn a_place_past_the_last_output_starts_from_the_first() {
    for (off, phase) in PHASES {
        let store = Store::of(&[3 * DAY; 3], off).await;
        keep_place(&store.open().await, phase, 99).await.unwrap();
        assert_eq!(store.passes(2, 2).await, [[1, 2], [3, 1]], "{phase:?}");
    }
}

/// The place is written only when it moved: an executing pass that went
/// round every output, or asked about none, writes nothing.
#[tokio::test]
async fn a_place_that_did_not_move_is_not_written() {
    for (off, phase) in PHASES {
        let store = Store::of(&[3 * DAY; 3], off).await;
        let fresh = snapshot(&store.open().await).await;
        assert_eq!(store.pass(true, 3).await.0, [1, 2, 3]);
        let after = snapshot(&store.open().await).await;
        assert_eq!(after, fresh, "{phase:?}: no table made, no row changed");

        assert_eq!(store.pass(true, 2).await.0, [1, 2]);
        // From here on a write of any place fails the pass.
        store
            .sql(
                "CREATE TRIGGER no_place BEFORE INSERT ON tracker_meta \
             BEGIN SELECT RAISE(ABORT, 'a place was written'); END",
            )
            .await;
        assert!(store.pass(true, 0).await.0.is_empty(), "{phase:?}");
        assert_eq!(store.place(phase).await, 2, "{phase:?}");
    }
}

/// A dry run reads the place and leaves it: it asks what the next executing
/// pass will ask, twice over, and nothing in the store moves.
#[tokio::test]
async fn a_dry_run_reads_the_place_and_does_not_move_it() {
    for (off, phase) in PHASES {
        let store = Store::of(&[3 * DAY; 5], off).await;
        let fresh = snapshot(&store.open().await).await;
        assert_eq!(store.pass(false, 2).await.0, [1, 2]);
        let after = snapshot(&store.open().await).await;
        assert_eq!(after, fresh, "no table made, no row changed");

        assert_eq!(store.pass(true, 2).await.0, [1, 2]);
        for _ in 0..2 {
            assert_eq!(store.pass(false, 2).await.0, [3, 4], "{phase:?}");
            assert_eq!(store.place(phase).await, 2, "{phase:?}");
        }
        assert_eq!(store.pass(true, 2).await.0, [3, 4], "{phase:?}");
    }
}

/// The report's words, one line a phase: from where to where, what is left,
/// and where the next pass starts.
#[tokio::test]
async fn the_report_says_where_each_phase_stands() {
    let store = Store::of(&[9; 5], false).await;
    let mut lines = Vec::new();
    for (execute, bound) in [(false, 2), (true, 4), (true, 2), (true, 9)] {
        let (_, report) = store.pass(execute, bound).await;
        lines.push(chain_check_lines(&report, execute)[1].clone());
    }
    let left = "left before it starts again from the first";
    assert_eq!(
        lines,
        [
            format!("  by output row: 1 to 2; 3 {left}; a dry run keeps no place, so the next pass starts where this one did"),
            format!("  by output row: 1 to 4; 1 {left}; the next pass goes on after 4"),
            format!("  by output row: 5 to the last, then from the first to 1; 4 {left}; the next pass goes on after 1"),
            format!("  by output row: 2 to the last, then from the first to 1; 0 {left}; the next pass starts from the first"),
        ]
    );

    let store = Store::of(&[60, 3 * DAY, 3 * DAY], true).await;
    let (_, report) = store.pass(true, 2).await;
    assert_eq!(
        back_on_lines(&report, true)[..3],
        [
            "Phase (c) back on: 2 output(s) that read off with no spender probed (1 more not \
             asked about: --max-chain-checks bounds each phase by itself; run again with \
             --execute to go on)"
                .to_string(),
            "  changed in the last day, taken first: 1".to_string(),
            format!("  by output row: 2 to 2; 1 {left}; the next pass goes on after 2"),
        ]
    );
}
