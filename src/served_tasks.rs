//! The wallet library's own tasks where none of its monitors runs: `serve`,
//! and each tenant of `serve-fleet` without `--daemon` (#746).
//!
//! The library stores a merkle proof up to the height its proof gate stands
//! at, and only its header task raises the gate. Without one no payment ever
//! reads `completed`, and the library gives a plain spend no change that
//! stands on a received coin. So the served pass starts four of the library's
//! tasks itself, one after the other, each pass:
//!
//! 1. the review of the stored proofs, at the first pass before anything is
//!    observed and then at the library's own pace for it (ten minutes, from
//!    the end of the last): the one net for a block that left while the
//!    process was down;
//! 2. the header task, given the tip the tracker's pass has just read. The
//!    gate rises when two looks in a row see one tip, a count and no clock, so
//!    this process makes a look only in a pass that began the library's own
//!    pace (a minute) or more after its last look ended, whatever the pass's
//!    interval and however long a pass ran. The first look of a process is
//!    made in its first pass, and the library counts it with the last one on
//!    the store's record (the process before's, or a `tick`'s);
//! 3. the reorg task, on the header task's queue, after each look;
//! 4. the proof pass, which decides itself whether anything is due.
//!
//! Nothing here decides what may be spent or what ends a payment: the tasks
//! do, as they do under `daemon`. Never beside the library's monitor, which
//! runs the same four.
//!
//! One caller at a time across processes: [`take_turn`].

use std::fs::{File, OpenOptions, TryLockError};
use std::future::Future;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

use bsv_wallet_toolbox::monitor::reorg_ops::{new_reorg_queue, REPROVES_PER_PASS};
use bsv_wallet_toolbox::monitor::tasks::{
    CheckForProofsTask, NewHeaderTask, ReorgTask, ReviewProvenTxsTask,
};
use bsv_wallet_toolbox::monitor::{MonitorTask, TaskResult};
use bsv_wallet_toolbox::{
    MonitorOptions, MonitorStorage, StorageSqlx, WalletServices, WalletStorageProvider,
};

/// What a caller whose turn another holds says.
pub const TURN_TAKEN: &str = "another process of this wallet is running the wallet library's \
     tasks or a tracker pass; nothing done this time";

/// The turn to run the library's tasks on the store at `db`: an advisory lock
/// on the file `<db>.tasks.lock`, held until the answer is dropped, a killed
/// process's included. `None` while another caller holds it: the caller skips
/// its turn and never waits. Taken by the served pass here, `tick` and
/// `tracker-tick`; a spend never asks for it.
///
/// # Errors
///
/// The file could not be opened or locked.
pub fn take_turn(db: &str) -> io::Result<Option<File>> {
    // One file for one store, by whatever name each caller opened it.
    let mut path = std::fs::canonicalize(db)?.into_os_string();
    path.push(".tasks.lock");
    let mut open = OpenOptions::new();
    let file = open.create(true).truncate(false).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// A command whose turn another holds says so on stdout, `{"skipped": ...}`
/// under `--json`, and ends well.
pub fn say_turn_taken(json: bool) {
    if json {
        println!("{}", serde_json::json!({ "skipped": TURN_TAKEN }));
    } else {
        println!("skipped: {TURN_TAKEN}");
    }
}

/// The four tasks, kept for the life of the process.
pub struct ServedTasks<V: WalletServices + 'static> {
    db: String,
    storage: Arc<StorageSqlx>,
    header: NewHeaderTask<StorageSqlx, V>,
    reorg: ReorgTask<StorageSqlx, V>,
    review: ReviewProvenTxsTask<StorageSqlx, V>,
    proofs: CheckForProofsTask<StorageSqlx, V>,
    /// The library's own pace for a look at the tip, and for a review.
    look_every: Duration,
    review_every: Duration,
    /// When the last of each ended.
    looked: Option<Instant>,
    reviewed: Option<Instant>,
}

impl<V: WalletServices + 'static> ServedTasks<V> {
    /// The tasks over the store at `db`, whose handle `storage` holds the
    /// chain tracker: without one the library stores no proof.
    #[must_use]
    pub fn new(db: &str, storage: Arc<StorageSqlx>, services: Arc<V>) -> Self {
        if let Some(memory) = storage.broadcast_memory() {
            services.set_broadcast_memory(memory);
        }
        let (s, v) = (|| storage.clone(), || services.clone());
        let queue = new_reorg_queue();
        let header = NewHeaderTask::with_queue(s(), v(), queue.clone());
        let pace = MonitorOptions::default().tasks;
        Self {
            db: db.to_string(),
            reorg: ReorgTask::with_queue(s(), v(), queue),
            review: ReviewProvenTxsTask::new(s(), v()),
            proofs: CheckForProofsTask::with_trigger(s(), v(), header.new_header_received_flag()),
            header,
            storage,
            look_every: pace.new_header.interval,
            review_every: pace.review_proven_txs.interval,
            looked: None,
            reviewed: None,
        }
    }

    /// The tasks' turn in the pass that began `at` and read `tip` (its height
    /// and its hash in display order), `None` when it read none: then nothing
    /// is reviewed or looked at, and the next pass does. A fault is logged and
    /// is that task's alone. `now` reads the clock `at` is of: `Instant::now`.
    ///
    /// Each pace runs from the end of the last look or review to `at`, which
    /// is before the tip was read: a pass that ran long shortens neither.
    pub async fn run(&mut self, tip: Option<(u32, &str)>, at: Instant, now: impl Fn() -> Instant) {
        let _turn = match take_turn(&self.db) {
            Ok(Some(turn)) => turn,
            Ok(None) => {
                tracing::info!(marker = "served_tasks_turn_taken", "{TURN_TAKEN}");
                return;
            }
            Err(e) => {
                tracing::warn!(marker = "served_tasks_no_turn", error = %e, "the wallet library's tasks are not run this pass: their lock file does not open");
                return;
            }
        };
        if let Some((height, hash)) = tip {
            if due(self.reviewed, self.review_every, at) {
                ran("review_proven_txs", self.review_all()).await;
                self.reviewed = Some(now());
            }
            if due(self.looked, self.look_every, at) {
                let look = async { Ok(self.header.observe(height, hash).await) };
                ran("new_header", look).await;
                self.looked = Some(now());
                ran("reorg", self.reorg.run_now()).await;
            }
        }
        ran("check_for_proofs", self.proofs.run()).await;
    }

    /// One review, and again while it leaves moved proofs for the next: it
    /// mends [`REPROVES_PER_PASS`] at a time. One that mends none of what it
    /// left ends it.
    async fn review_all(&self) -> bsv_wallet_toolbox::Result<TaskResult> {
        let mut told = self.review.run().await?;
        if told.items_processed as usize <= REPROVES_PER_PASS {
            return Ok(told);
        }
        let gate = self.storage.max_acceptable_proof_height().await?;
        let mut left = u32::MAX;
        loop {
            let tally = self.review.review(gate).await?.tally;
            told.errors.extend(tally.errors);
            if tally.postponed == 0 || tally.postponed >= left {
                return Ok(told);
            }
            left = tally.postponed;
        }
    }
}

/// Whether what last ended at `ended` is due again in the pass that began `at`.
fn due(ended: Option<Instant>, every: Duration, at: Instant) -> bool {
    ended.is_none_or(|ended| at >= ended + every)
}

/// Run one of the tasks to its end and log what it could not do, in one line.
/// Its panic is its own failed run, as under the library's monitor: the served
/// pass goes on.
async fn ran(task: &str, run: impl Future<Output = bsv_wallet_toolbox::Result<TaskResult>>) {
    let mut run = Box::pin(run);
    let ended =
        std::future::poll_fn(
            |cx| match catch_unwind(AssertUnwindSafe(|| run.as_mut().poll(cx))) {
                Ok(polled) => polled.map(Some),
                Err(_) => Poll::Ready(None),
            },
        );
    let fault = match ended.await {
        Some(Ok(result)) if result.errors.is_empty() => return,
        Some(Ok(result)) => result.errors.join("; "),
        Some(Err(e)) => e.to_string(),
        None => "it panicked".to_string(),
    };
    tracing::warn!(marker = "served_task_fault", task, fault = %fault, "a task of the wallet library's did not do all it was to; it runs again at its pace");
}

#[cfg(test)]
mod tests;
