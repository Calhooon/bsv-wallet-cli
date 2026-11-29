//! The feed pulled at use (#618, the stack's keeper's K1): the spend
//! gate's one page, when due, with the served pass off.

use std::time::Duration;

use bsv_tracker::Clock;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use super::{write_status, FeedPuller, FeedStatus, PullReport, AT_USE_DEADLINE};
use crate::tracker_host::{self, TickOptions};

/// The feed pulled at use (#618, the stack's keeper's K1): with the served
/// pass off (`BROADCAST_RECONCILE=0`), the spend gate calls
/// [`FeedAtUse::pull_if_due`] before it reads its creators, and the host
/// reads ONE page then when the last pull at use began a pass's interval
/// ago or more, under [`AT_USE_DEADLINE`]. One read an interval while the
/// host acts, none while it is idle: no timer runs. A fault or the
/// deadline is logged as the pass's pull is, and the spend goes on with
/// what the host holds; a pull already in flight is not waited on.
pub struct FeedAtUse {
    puller: tokio::sync::Mutex<FeedPuller>,
    clock: Box<dyn Clock + Send + Sync>,
    deadline: Duration,
}

impl std::fmt::Debug for FeedAtUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedAtUse")
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// A boxed clock, as the pull's.
struct Boxed<'a>(&'a (dyn Clock + Send + Sync));

impl Clock for Boxed<'_> {
    fn now(&self) -> bsv_tracker::Timestamp {
        self.0.now()
    }
}

impl FeedAtUse {
    /// `puller`, pulled at use on the system's clock.
    #[must_use]
    pub fn new(puller: FeedPuller) -> Self {
        Self::with_clock(puller, tracker_host::SystemClock)
    }

    /// `puller`, pulled at use on `clock`.
    #[must_use]
    pub fn with_clock(puller: FeedPuller, clock: impl Clock + Send + Sync + 'static) -> Self {
        Self {
            puller: tokio::sync::Mutex::new(puller),
            clock: Box::new(clock),
            deadline: AT_USE_DEADLINE,
        }
    }

    /// The same, under another deadline.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// The status as last stored, once no pull is in flight.
    pub async fn status(&self) -> FeedStatus {
        self.puller.lock().await.status.clone()
    }

    /// One page, when due: `None` when no pull is due (the last began
    /// under a pass's interval ago) or one is in flight. Never longer than
    /// the deadline: past it the pull is dropped (a delivery's transaction
    /// with it, its cursor unstored), logged as could not look, and the
    /// next due pull reads again from the stored cursor.
    pub async fn pull_if_due<V: WalletServices + ?Sized>(
        &self,
        storage: &StorageSqlx,
        services: &V,
        opts: &TickOptions,
    ) -> Option<PullReport> {
        let Ok(mut puller) = self.puller.try_lock() else {
            return None;
        };
        let clock = Boxed(&*self.clock);
        let now = clock.now();
        if puller
            .used_at
            .is_some_and(|at| now < at.saturating_add(puller.interval_secs))
        {
            return None;
        }
        puller.used_at = Some(now);
        let pull = puller.pull_within((1, self.deadline), (storage, services), &clock, opts);
        if let Ok(report) = tokio::time::timeout(self.deadline, pull).await {
            return Some(report);
        }
        let ms = self.deadline.as_millis();
        puller.could_not_look(
            now,
            format!("the pull at use passed its deadline of {ms} ms"),
        );
        puller.status.updated_at = clock.now();
        write_status(storage, &puller.status).await;
        Some(PullReport {
            pages: 1,
            ..PullReport::default()
        })
    }
}
