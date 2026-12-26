//! A header service whose answer moves inside one step: the first reads of
//! the header at one height are the test's own, each a header or no answer,
//! and every read after them is the mock's.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bsv_sdk::transaction::ChainTracker;
use bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory;
use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::services::{BlockHeader, PostBeefResult};
use bsv_wallet_toolbox::{Error, Result};

/// The mock, and what the first reads of the header at one height answer.
pub(crate) struct Headers {
    mock: MockWalletServices,
    height: u32,
    first: Mutex<VecDeque<Option<BlockHeader>>>,
}

/// [`Headers`] as the wallet's services.
pub(crate) struct FirstHeaders(Headers);

impl FirstHeaders {
    /// `mock`, but the first reads of the header at `height` answer `first`
    /// in order, `None` a read that fails.
    pub(crate) fn new(
        mock: MockWalletServices,
        height: u32,
        first: impl IntoIterator<Item = Option<BlockHeader>>,
    ) -> Self {
        Self(Headers {
            mock,
            height,
            first: Mutex::new(first.into_iter().collect()),
        })
    }

    /// Whether every one of the first answers was read.
    pub(crate) fn all_read(&self) -> bool {
        self.0.first.lock().unwrap().is_empty()
    }
}

impl std::ops::Deref for Headers {
    type Target = MockWalletServices;

    fn deref(&self) -> &MockWalletServices {
        &self.mock
    }
}

impl Headers {
    /// In place of the mock's own, which the forwarding macro would reach.
    async fn get_header_for_height(&self, height: u32) -> Result<Vec<u8>> {
        use bsv_wallet_toolbox::WalletServices;
        let first = if height == self.height {
            self.first.lock().unwrap().pop_front()
        } else {
            None
        };
        match first {
            Some(Some(header)) => Ok(header.to_binary()),
            Some(None) => Err(Error::ServiceError(format!(
                "test: no answer for the header at {height}"
            ))),
            None => self.mock.get_header_for_height(height).await,
        }
    }
}

forward_to_the_mock!(FirstHeaders, {
    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }

    async fn post_beef(&self, beef: &[u8], txids: &[String]) -> Result<Vec<PostBeefResult>> {
        self.0.post_beef(beef, txids).await
    }

    fn set_broadcast_memory(&self, memory: Arc<dyn BroadcastMemory>) {
        self.0.set_broadcast_memory(memory);
    }

    fn broadcast_memory(&self) -> Option<Arc<dyn BroadcastMemory>> {
        self.0.broadcast_memory()
    }
});
