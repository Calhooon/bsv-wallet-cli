//! The toolbox's mock whose broadcasters answer every post in a given way:
//! each by name, or the whole call a fault.

use bsv_sdk::transaction::ChainTracker;
use bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory;
use bsv_wallet_toolbox::services::mock::{success_post_beef_result, MockWalletServices};
use bsv_wallet_toolbox::services::PostBeefResult;
use bsv_wallet_toolbox::{Error, Result};
use std::sync::Arc;

use super::posts::{result, Said};

/// How the broadcasters answer a post.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Post {
    /// The first takes it.
    Taken,
    /// Each refuses it and keeps nothing.
    Refused,
    /// One refuses it; the other gives no answer about it.
    OneSilent,
    /// The call itself fails: nobody is known to have answered.
    Fault,
}

/// [`MockWalletServices`], every post answered as [`Post`] says.
pub(crate) struct Posting(pub(crate) MockWalletServices, pub(crate) Post);

forward_to_the_mock!(Posting, {
    async fn post_beef(&self, _beef: &[u8], txids: &[String]) -> Result<Vec<PostBeefResult>> {
        let txid = txids.last().expect("the payment");
        let second = match self.1 {
            Post::Taken => return Ok(vec![success_post_beef_result("ArcadeV2", &[txid])]),
            Post::Fault => return Err(Error::NetworkError("the call was cut off".to_string())),
            Post::Refused => Said::Refused,
            Post::OneSilent => Said::Silent,
        };
        Ok(vec![
            result("ArcadeV2", txid, Said::Refused),
            result("Bitails", txid, second),
        ])
    }

    fn set_broadcast_memory(&self, memory: Arc<dyn BroadcastMemory>) {
        self.0.set_broadcast_memory(memory);
    }

    fn broadcast_memory(&self) -> Option<Arc<dyn BroadcastMemory>> {
        self.0.broadcast_memory()
    }

    async fn get_chain_tracker(&self) -> Result<&dyn ChainTracker> {
        self.0.get_chain_tracker().await
    }
});
