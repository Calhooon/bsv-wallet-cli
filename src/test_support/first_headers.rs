//! A header service whose answer moves inside one step: the first reads of
//! the header at one height are the test's own, each a header or no answer,
//! and every read after them is the mock's. Or one in whose first answer of a
//! kind another writer runs, so that what it writes lands between a read of
//! the store and the write that follows the ask, by order and never by timing.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use bsv_sdk::transaction::ChainTracker;
use bsv_wallet_toolbox::services::mock::{MockCallRecord, MockWalletServices};
use bsv_wallet_toolbox::services::{BlockHeader, GetMerklePathResult};
use bsv_wallet_toolbox::{Error, Result, WalletServices};

/// The ask another writer runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum During {
    /// The header at this height.
    Header(u32),
    /// Any transaction's merkle path.
    Path,
}

/// What another writer does.
type Other = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The mock, what the first reads of the header at one height answer, and
/// what runs in the first ask of a kind.
pub(crate) struct Headers {
    mock: MockWalletServices,
    height: u32,
    first: Mutex<VecDeque<Option<BlockHeader>>>,
    other: Mutex<Option<(During, Other)>>,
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
            other: Mutex::new(None),
        })
    }

    /// `mock`, whose first answer to `during` comes after `other` has run.
    pub(crate) fn meanwhile(
        mock: MockWalletServices,
        during: During,
        other: impl Future<Output = ()> + Send + 'static,
    ) -> Self {
        let services = Self::new(mock, 0, []);
        *services.0.other.lock().unwrap() = Some((during, Box::pin(other)));
        services
    }

    /// Whether the other writer ran.
    pub(crate) fn other_ran(&self) -> bool {
        self.0.other.lock().unwrap().is_none()
    }

    /// How many times the mock was asked for the header at `height`.
    pub(crate) fn asked_at(&self, height: u32) -> usize {
        asked_at(&self.0, height)
    }

    /// Whether every one of the first answers was read.
    pub(crate) fn all_read(&self) -> bool {
        self.0.first.lock().unwrap().is_empty()
    }
}

/// How many times `mock` was asked for the header at `height`.
pub(crate) fn asked_at(mock: &MockWalletServices, height: u32) -> usize {
    let asked = mock.call_history();
    let at = [height.to_string()];
    let header = |call: &&MockCallRecord| call.method == "get_header_for_height" && call.args == at;
    asked.iter().filter(header).count()
}

impl std::ops::Deref for Headers {
    type Target = MockWalletServices;

    fn deref(&self) -> &MockWalletServices {
        &self.mock
    }
}

impl Headers {
    /// Run the other writer, when this is the ask it waits for.
    async fn asked(&self, now: During) {
        let other = self
            .other
            .lock()
            .unwrap()
            .take_if(|(during, _)| *during == now);
        if let Some((_, other)) = other {
            other.await;
        }
    }

    /// As [`Self::get_header_for_height`].
    async fn get_merkle_path(&self, txid: &str, use_next: bool) -> Result<GetMerklePathResult> {
        self.asked(During::Path).await;
        self.mock.get_merkle_path(txid, use_next).await
    }

    /// In place of the mock's own, which the forwarding macro would reach.
    async fn get_header_for_height(&self, height: u32) -> Result<Vec<u8>> {
        self.asked(During::Header(height)).await;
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

forward_to_the_mock!(FirstHeaders, broadcasts, {
    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }
});
