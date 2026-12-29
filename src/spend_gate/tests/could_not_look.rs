//! The library's "could not look" at the door (its #1091): a merkle root the
//! action needs that the header service did not answer for. Served as this
//! door's "try again", 503 `HEADERS_UNAVAILABLE` with its `Retry-After`; it
//! was the caller's 400 `VALIDATION_ERROR` or a 409 `CONFLICT`.

use std::sync::Arc;

use async_trait::async_trait;
use axum::response::IntoResponse;
use bsv_sdk::transaction::{ChainTracker, ChainTrackerError};
use bsv_sdk::TransportFault;

use super::{
    create_action, create_action_from, opts,
    received_rule::{pay_signed, TIP},
    wallet_with_signable_funding, GateError,
};
use crate::server::error::AppError;
use crate::test_support::TestChainTracker;

/// A header service that answers every question with this fault.
struct Faulting(ChainTrackerError);

#[async_trait]
impl ChainTracker for Faulting {
    async fn is_valid_root_for_height(&self, _: &str, _: u32) -> Result<bool, ChainTrackerError> {
        Err(self.0.clone())
    }
    async fn current_height(&self) -> Result<u32, ChainTrackerError> {
        Err(self.0.clone())
    }
}

/// Both of the library's types of it, on the served door and the `--from`
/// door: the 503, its wait, the library's words, the coin free; and the same
/// call spends once the headers answer.
#[tokio::test]
async fn a_root_nobody_could_look_up_is_try_again_and_never_the_callers_fault() {
    let transport = ChainTrackerError::TransportFault {
        fault: TransportFault::MayHaveBeenReceived,
        status: Some(503),
        detail: "headers down".into(),
    };
    for fault in [transport, ChainTrackerError::Other("headers down".into())] {
        for from in [false, true] {
            let wallet = wallet_with_signable_funding().await;
            let read = "SELECT txid, spent_by FROM outputs WHERE spendable = 1";
            let coin = || sqlx::query_as::<_, (String, Option<i64>)>(read);
            let (txid, _) = coin().fetch_one(wallet.storage().pool()).await.unwrap();
            let named = [(txid.clone(), 0)];
            let pay = || async {
                let args = pay_signed(1_000, None);
                match from {
                    true => {
                        create_action_from(&wallet, args, "gate.local", &opts(1, true), &named)
                            .await
                    }
                    false => create_action(&wallet, args, "gate.local", &opts(1, true)).await,
                }
            };
            let headers = Arc::new(Faulting(fault.clone()));
            wallet.storage().set_chain_tracker(headers).await;
            let refused = pay().await.unwrap_err();
            assert!(matches!(refused, GateError::CouldNotLook(_)), "{refused:?}");
            let answer = AppError::from_gate_error(refused).into_response();
            let wait = answer.headers()["retry-after"]
                .to_str()
                .unwrap()
                .to_string();
            let (status, body) = super::served_response(answer).await;
            assert_eq!((status, wait.as_str()), (503, "2"), "{body}");
            assert_eq!(body["code"], "HEADERS_UNAVAILABLE");
            let said = body["message"].as_str().unwrap();
            assert!(said.contains("headers down"), "{said}");
            let free = coin().fetch_all(wallet.storage().pool()).await.unwrap();
            assert_eq!(free, [(txid.clone(), None)], "nothing written");

            let headers = Arc::new(TestChainTracker::always_valid(TIP));
            wallet.storage().set_chain_tracker(headers).await;
            pay().await.expect("the same call, asked again");
        }
    }
}
