//! The toolbox's mock whose one broadcaster answers every post as the
//! library's Arcade provider reads `DOUBLE_SPEND_ATTEMPTED`: another
//! transaction spends the same coin, and it keeps ours beside that one.

use bsv_sdk::transaction::ChainTracker;
use bsv_wallet_toolbox::services::broadcast_memory::BroadcastMemory;
use bsv_wallet_toolbox::services::mock::{double_spend_post_beef_result, MockWalletServices};
use bsv_wallet_toolbox::services::PostBeefResult;
use bsv_wallet_toolbox::Result;
use std::sync::Arc;

/// [`MockWalletServices`], every post contended.
pub(crate) struct Contending(pub(crate) MockWalletServices);

forward_to_the_mock!(Contending, {
    async fn post_beef(&self, _beef: &[u8], txids: &[String]) -> Result<Vec<PostBeefResult>> {
        let txid = txids.last().expect("the payment");
        Ok(vec![double_spend_post_beef_result(
            "ArcadeV2",
            txid,
            &"0e".repeat(32),
        )])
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
