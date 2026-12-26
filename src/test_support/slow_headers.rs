//! A header service with no answer at the heights a test names, and whose
//! answers may wait for each other: what is asked for at once is then known by
//! order and never by timing.

use std::sync::atomic::{AtomicUsize, Ordering};

use bsv_sdk::transaction::ChainTracker;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::{Error, Result, WalletServices};
use tokio::sync::Barrier;

/// The mock, the heights it does not answer, and what its asks wait for.
pub(crate) struct Slow {
    mock: MockWalletServices,
    silent: Vec<u32>,
    together: Option<Barrier>,
    answers: usize,
    now: AtomicUsize,
    most: AtomicUsize,
    asked: AtomicUsize,
}

/// [`Slow`] as the wallet's services.
pub(crate) struct SlowHeaders(Slow);

impl SlowHeaders {
    /// `mock`, but a read of the header at each of `silent` fails.
    pub(crate) fn silent_at(mock: MockWalletServices, silent: &[u32]) -> Self {
        Self(Slow {
            mock,
            silent: silent.to_vec(),
            together: None,
            answers: usize::MAX,
            now: AtomicUsize::new(0),
            most: AtomicUsize::new(0),
            asked: AtomicUsize::new(0),
        })
    }

    /// `mock`, whose header answers come once `n` are asked for at once.
    pub(crate) fn in_groups_of(mock: MockWalletServices, n: usize) -> Self {
        let mut services = Self::silent_at(mock, &[]);
        services.0.together = Some(Barrier::new(n));
        services
    }

    /// `mock`, which answers the first `n` headers asked for and no more: a
    /// header service whose rate limit is `n` a window.
    pub(crate) fn answering(mock: MockWalletServices, n: usize) -> Self {
        let mut services = Self::silent_at(mock, &[]);
        services.0.answers = n;
        services
    }

    /// How many headers were asked for, answered or not.
    pub(crate) fn asked(&self) -> usize {
        self.0.asked.load(Ordering::SeqCst)
    }

    /// The most headers asked for at once.
    pub(crate) fn most_at_once(&self) -> usize {
        self.0.most.load(Ordering::SeqCst)
    }
}

impl std::ops::Deref for Slow {
    type Target = MockWalletServices;

    fn deref(&self) -> &MockWalletServices {
        &self.mock
    }
}

impl Slow {
    /// In place of the mock's own, which the forwarding macro would reach.
    async fn get_header_for_height(&self, height: u32) -> Result<Vec<u8>> {
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        let before = self.asked.fetch_add(1, Ordering::SeqCst);
        if let Some(together) = &self.together {
            together.wait().await;
        }
        self.now.fetch_sub(1, Ordering::SeqCst);
        if before >= self.answers || self.silent.contains(&height) {
            return Err(Error::ServiceError(format!(
                "test: no answer for the header at {height}"
            )));
        }
        self.mock.get_header_for_height(height).await
    }
}

forward_to_the_mock!(SlowHeaders, broadcasts, {
    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }
});
