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
/// The pull runs to its end outside the act (#710): in a task of its own,
/// within the whole pull's bound ([`pull_bound`], half the interval), and
/// what it delivers lands for the next use. The act that began it waits
/// for it [`AT_USE_DEADLINE`] at most and then judges on what the wallet
/// holds; it writes nothing after its deadline (the pull writes its own
/// status when it ends). One pull in flight at most: an act that finds one
/// in flight, an earlier act's, does not wait on it. The pull holds its
/// own handles of the store and the services, never the spending lock; a
/// delivery takes the store's writer only for its own transaction.
pub struct FeedAtUse {
    puller: Arc<tokio::sync::Mutex<FeedPuller>>,
    storage: StorageSqlx,
    services: Arc<dyn WalletServices>,
    clock: Arc<dyn Clock + Send + Sync>,
    deadline: Duration,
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
    /// `puller`, pulled at use on the system's clock into `storage` (the
    /// tenant's store, the one its gate reads) through `services`.
    #[must_use]
    pub fn new(
        puller: FeedPuller,
        storage: StorageSqlx,
        services: Arc<dyn WalletServices>,
    ) -> Self {
        Self {
            puller: Arc::new(tokio::sync::Mutex::new(puller)),
            storage,
            services,
            clock: Arc::new(tracker_host::SystemClock),
            deadline: AT_USE_DEADLINE,
        }
    }

    /// The same, on `clock`.
    #[must_use]
    pub fn with_clock(mut self, clock: impl Clock + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// The same, under another deadline for the act's wait.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// The status as last stored, once no pull is in flight.
    pub async fn status(&self) -> FeedStatus {
        self.puller.lock().await.status.clone()
    }

    /// One page, when due, begun outside the act; its report when it ends
    /// inside the deadline. `None` when no pull is due (the last began
    /// under a pass's interval ago), when one is in flight (not waited
    /// on), or when the deadline passed first: the pull then goes on to its
    /// end, at most the whole pull's bound, and the next act reads what it
    /// delivered. Past the bound it is dropped (a delivery's transaction
    /// with it, its cursor unstored), its status says it could not look,
    /// and the next due pull reads again from the stored cursor.
    pub async fn pull_if_due(&self, opts: &TickOptions) -> Option<PullReport> {
        let Ok(mut puller) = Arc::clone(&self.puller).try_lock_owned() else {
            return None;
        };
        let now = self.clock.now();
        if puller
            .used_at
            .is_some_and(|at| now < at.saturating_add(puller.interval_secs))
        {
            return None;
        }
        puller.used_at = Some(now);
        let (storage, services) = (self.storage.clone(), Arc::clone(&self.services));
        let (clock, opts) = (Arc::clone(&self.clock), opts.clone());
        let task = tokio::spawn(async move {
            let clock = Shared(&*clock);
            let bound = pull_bound(puller.interval_secs);
            let work = puller.pull_within((1, bound), (&storage, &*services), &clock, &opts);
            if let Ok(report) = tokio::time::timeout(bound, work).await {
                return report;
            }
            let secs = bound.as_secs();
            puller.could_not_look(now, format!("the pull at use passed its bound of {secs} s"));
            puller.status.updated_at = clock.now();
            write_status(&storage, &puller.status).await;
            PullReport {
                pages: 1,
                ..PullReport::default()
            }
        });
        match tokio::time::timeout(self.deadline, task).await {
            Ok(Ok(report)) => Some(report),
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "chain feed: the pull at use ended without its report");
                None
            }
            Err(_) => {
                tracing::info!(
                    marker = "chain_feed_pull_goes_on",
                    deadline_ms = self.deadline.as_millis(),
                    "chain feed: the act judges on what the wallet holds; its pull at use goes on outside it"
                );
                None
            }
        }
    }
}
