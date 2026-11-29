//! The feed pulled at use (#618, the stack's keeper's K1): the spend
//! gate's one page, when due, with the served pass off. The deadline bounds
//! the act's wait and never the work (the keeper's ruling (iv), #710).

use std::sync::Arc;
use std::time::Duration;

use bsv_tracker::Clock;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use super::{pull_bound, write_status, FeedPuller, FeedStatus, PullReport, AT_USE_DEADLINE};
use crate::tracker_host::{self, TickOptions};

/// The feed pulled at use (#618, the stack's keeper's K1): with the served
/// pass off (`BROADCAST_RECONCILE=0`), the served `createAction`'s spend
/// gate calls [`FeedAtUse::pull_if_due`] before it reads its creators, and
/// the host reads ONE page then when the last pull at use began a pass's
/// interval ago or more. One read an interval while the host acts, none
/// while it is idle: no timer runs.
///
/// The pull runs to its end outside the act (#710): the act hands it to the
/// tenant's [`AtUseWorker`], which runs it within the whole pull's bound
/// ([`pull_bound`], half the interval), and what it delivers lands for the
/// next use. The act waits for it [`AT_USE_DEADLINE`] at most and then
/// judges on what the wallet holds; it writes nothing after its deadline
/// (the pull writes its own status when it ends). One pull in flight at
/// most: an act that finds one in flight, an earlier act's, does not wait
/// on it. The worker holds its own handles of the store and the services,
/// never the spending lock; a delivery takes the store's writer only for
/// its own transaction.
pub struct FeedAtUse {
    puller: Arc<tokio::sync::Mutex<FeedPuller>>,
    clock: Arc<dyn Clock + Send + Sync>,
    deadline: Duration,
    jobs: tokio::sync::mpsc::Sender<Job>,
    /// The puller's tenant, named by the act's lines under `serve-fleet`.
    tenant: Option<u16>,
}

/// One pull at use an act began: its options, and where its report goes.
type Job = (TickOptions, tokio::sync::oneshot::Sender<PullReport>);

/// The pulls at use of one tenant, run outside the acts that begin them,
/// one at a time, in a task of their own ([`serve_beside`], #710 lane F4):
/// a long delivery never shares a task with the server's accept loop, and
/// the task ends when the tenant's server ends. A panic inside one pull
/// ends that pull alone ([`AtUseWorker::run`]); a pull dropped at the end
/// leaves nothing half-written (a delivery and its cursor are one
/// transaction).
pub struct AtUseWorker {
    puller: Arc<tokio::sync::Mutex<FeedPuller>>,
    storage: StorageSqlx,
    services: Arc<dyn WalletServices>,
    clock: Arc<dyn Clock + Send + Sync>,
    jobs: tokio::sync::mpsc::Receiver<Job>,
}

impl std::fmt::Debug for FeedAtUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedAtUse")
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// A shared clock, as the pull's.
struct Shared<'a>(&'a (dyn Clock + Send + Sync));

impl Clock for Shared<'_> {
    fn now(&self) -> bsv_tracker::Timestamp {
        self.0.now()
    }
}

impl FeedAtUse {
    /// `puller`, pulled at use on `clock` into `storage` (the tenant's
    /// store, the one its gate reads) through `services`, and the worker
    /// that runs its pulls (run it beside the tenant's server).
    #[must_use]
    pub fn new(
        puller: FeedPuller,
        (storage, services): (StorageSqlx, Arc<dyn WalletServices>),
        clock: impl Clock + Send + Sync + 'static,
    ) -> (Self, AtUseWorker) {
        let tenant = puller.tenant;
        let puller = Arc::new(tokio::sync::Mutex::new(puller));
        let clock: Arc<dyn Clock + Send + Sync> = Arc::new(clock);
        let (jobs, queue) = tokio::sync::mpsc::channel(1);
        let worker = AtUseWorker {
            puller: Arc::clone(&puller),
            storage,
            services,
            clock: Arc::clone(&clock),
            jobs: queue,
        };
        let at_use = Self {
            puller,
            clock,
            deadline: AT_USE_DEADLINE,
            jobs,
            tenant,
        };
        (at_use, worker)
    }

    /// The same, on the system's clock.
    #[must_use]
    pub fn on_system_clock(
        puller: FeedPuller,
        handles: (StorageSqlx, Arc<dyn WalletServices>),
    ) -> (Self, AtUseWorker) {
        Self::new(puller, handles, tracker_host::SystemClock)
    }

    /// The same, under another deadline for the act's wait.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// The worker's task has ended: no pull at use can begin.
    #[cfg(test)]
    pub(super) fn worker_ended(&self) -> bool {
        self.jobs.is_closed()
    }

    /// The status as last stored, once no pull is in flight.
    pub async fn status(&self) -> FeedStatus {
        self.puller.lock().await.status.clone()
    }

    /// One page, when due, begun outside the act; its report when it ends
    /// inside the deadline. `None` when no pull is due (the last began
    /// under a pass's interval ago), when one is in flight (not waited
    /// on), or when the deadline passed before it ended: the pull then goes on to its
    /// end, at most the whole pull's bound, and the next act reads what it
    /// delivered.
    pub async fn pull_if_due(&self, opts: &TickOptions) -> Option<PullReport> {
        let (reply, report) = tokio::sync::oneshot::channel();
        {
            let Ok(mut puller) = self.puller.try_lock() else {
                return None;
            };
            let now = self.clock.now();
            if puller
                .used_at
                .is_some_and(|at| now < at.saturating_add(puller.interval_secs))
            {
                return None;
            }
            self.jobs.try_send((opts.clone(), reply)).ok()?;
            puller.used_at = Some(now);
        }
        match tokio::time::timeout(self.deadline, report).await {
            Ok(Ok(report)) => Some(report),
            Ok(Err(_)) => {
                tracing::warn!(
                    tenant = self.tenant,
                    "chain feed: the pull at use ended without its report (its worker stopped)"
                );
                None
            }
            Err(_) => {
                tracing::info!(
                    tenant = self.tenant,
                    marker = "chain_feed_pull_goes_on",
                    deadline_ms = self.deadline.as_millis(),
                    "chain feed: the act judges on what the wallet holds; its pull at use goes on outside it"
                );
                None
            }
        }
    }
}

impl AtUseWorker {
    /// Run the pulls the acts begin, one at a time, until the acts' handle
    /// ([`FeedAtUse`]) is gone or the task is ended. A pull that panics or
    /// faults ends alone: the panic is logged at error once, naming
    /// `tenant` (its port), the status says the pull could not look, no
    /// pull is left in flight, and the next due act begins another.
    pub async fn run(mut self, tenant: u16) {
        while let Some((opts, reply)) = self.jobs.recv().await {
            // The puller is held across the pull and its panic, so no
            // reader sees the status between the two.
            let mut puller = self.puller.lock().await;
            let outcome = Caught(Some(Box::pin(self.pull(&mut puller, &opts)))).await;
            let report = match outcome {
                Ok(report) => report,
                Err(words) => self.panicked(&mut puller, tenant, &words).await,
            };
            drop(puller);
            // The act may have stopped waiting: the report is its, if so.
            reply.send(report).ok();
        }
    }

    /// A pull that panicked: said once at error, and stored as a pull that
    /// could not look, so the next due pull reads again from the stored
    /// cursor.
    async fn panicked(&self, puller: &mut FeedPuller, tenant: u16, words: &str) -> PullReport {
        tracing::error!(
            marker = "chain_feed_pull_panicked",
            tenant,
            error = %words,
            "chain feed: a pull at use panicked; that pull alone ended, and the next due act begins another"
        );
        puller.status.state = "reconnecting".into();
        puller.status.last_error = Some(format!("the pull at use panicked: {words}"));
        puller.status.updated_at = self.clock.now();
        puller.retrying = true;
        write_status(&self.storage, &puller.status, puller.tenant).await;
        PullReport::default()
    }

    /// The task of these pulls, for `tenant` (its port).
    #[must_use]
    pub fn start(self, tenant: u16) -> AtUseTask {
        AtUseTask(tokio::spawn(self.run(tenant)))
    }

    /// One page within the whole pull's bound. Past the bound the pull is
    /// dropped (a delivery's transaction with it, its cursor unstored), its
    /// status says it could not look, and the next due pull reads again
    /// from the stored cursor.
    async fn pull(&self, puller: &mut FeedPuller, opts: &TickOptions) -> PullReport {
        let clock = Shared(&*self.clock);
        let now = clock.now();
        let bound = pull_bound(puller.interval_secs);
        let work = puller.pull_within((1, bound), (&self.storage, &*self.services), &clock, opts);
        if let Ok(report) = tokio::time::timeout(bound, work).await {
            return report;
        }
        let secs = bound.as_secs();
        puller.could_not_look(now, format!("the pull at use passed its bound of {secs} s"));
        puller.status.updated_at = clock.now();
        write_status(&self.storage, &puller.status, puller.tenant).await;
        PullReport {
            pages: 1,
            ..PullReport::default()
        }
    }
}

/// A tenant's server beside the task of its pulls at use (#710, lane F4):
/// with a worker, its task is begun ([`AtUseWorker::start`]), `serve` runs
/// to its end, and the task is then ended and joined
/// ([`AtUseTask::end`]), so no pull outlives its tenant's server. A panic
/// inside a pull reaches neither the server nor, under `serve-fleet`, any
/// other tenant.
pub async fn serve_beside<T>(
    serve: impl std::future::Future<Output = T>,
    worker: Option<AtUseWorker>,
    tenant: u16,
) -> T {
    let Some(worker) = worker else {
        return serve.await;
    };
    let pulls = worker.start(tenant);
    let served = serve.await;
    pulls.end().await;
    served
}

/// The task of one tenant's pulls at use. Ended by [`AtUseTask::end`] or
/// when dropped (the server's task cut): a pull in flight then is dropped
/// with its transaction.
pub struct AtUseTask(tokio::task::JoinHandle<()>);

impl AtUseTask {
    /// End the task and wait until it has ended.
    pub async fn end(mut self) {
        self.0.abort();
        // Cancelled, or ended on its own: either way it is gone.
        (&mut self.0).await.ok();
    }
}

impl Drop for AtUseTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// One pull's future, its panic caught there: the worker's task outlives
/// it.
struct Caught<F>(Option<std::pin::Pin<Box<F>>>);

impl<F: std::future::Future> std::future::Future for Caught<F> {
    type Output = Result<F::Output, String>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        use std::task::Poll;
        let Some(pull) = self.0.as_mut() else {
            return Poll::Pending;
        };
        let polled =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pull.as_mut().poll(cx)));
        let ended = match polled {
            Ok(Poll::Pending) => return Poll::Pending,
            Ok(Poll::Ready(report)) => Ok(report),
            Err(panic) => Err(panic_words(&*panic)),
        };
        // The pull's future goes now, its holds with it.
        self.0 = None;
        Poll::Ready(ended)
    }
}

/// What a panic said.
fn panic_words(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic with no words".into())
}
