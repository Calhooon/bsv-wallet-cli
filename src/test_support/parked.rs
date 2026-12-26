//! The toolbox's mock whose posts wait: a test looks at the wallet while the
//! bytes are with the broadcasters.

use bsv_sdk::transaction::ChainTracker;
use bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::services::PostBeefResult;
use bsv_wallet_toolbox::Result;
use std::sync::Arc;
use tokio::sync::Semaphore;

/// [`MockWalletServices`], each post held until [`Parked::answer`].
pub(crate) struct Parked(pub(crate) MockWalletServices, Semaphore, Semaphore);

impl Parked {
    pub(crate) fn new(mock: MockWalletServices) -> Self {
        Self(mock, Semaphore::new(0), Semaphore::new(0))
    }

    /// Wait until a post has arrived and is held.
    pub(crate) async fn posted(&self) {
        self.1.acquire().await.unwrap().forget();
    }

    /// Let one held post draw the mock's answer.
    pub(crate) fn answer(&self) {
        self.2.add_permits(1);
    }
}

forward_to_the_mock!(Parked, {
    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }

    async fn post_beef(&self, beef: &[u8], txids: &[String]) -> Result<Vec<PostBeefResult>> {
        self.1.add_permits(1);
        self.2.acquire().await.unwrap().forget();
        self.0.post_beef(beef, txids).await
    }

    fn set_broadcast_memory(&self, memory: Arc<dyn BroadcastMemory>) {
        self.0.set_broadcast_memory(memory);
    }

    fn broadcast_memory(&self) -> Option<Arc<dyn BroadcastMemory>> {
        self.0.broadcast_memory()
    }
});
