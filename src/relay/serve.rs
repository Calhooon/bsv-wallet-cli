//! The relay's serving loop ([`crate::serving`]) under the relay's limits:
//! how many callers it serves at once and how long each may take.
//!
//! - At most `RELAY_MAX_CONNECTIONS` connections are open at once; a caller
//!   past that is accepted and waits until one ends. The bound is not the requests'
//!   (`RELAY_MAX_IN_FLIGHT`, the doors' own): a wallet that polls keeps its
//!   connection open between its pulls.
//! - A new connection must send a whole request head within
//!   `RELAY_HEAD_TIMEOUT_SECS`, and the next within that time of its last
//!   answer (of the last its caller took of it), or it is closed; a caller
//!   that stops taking its answer is closed that long after the last byte
//!   it took. The
//!   relay's own requests' heads are a few hundred bytes of the 16,384 a
//!   head may have: a token is 128 characters at most and rides in the path
//!   or a header.
//! - A request, its wait for a place among the requests in flight and the
//!   reading of its body included, is answered within
//!   `RELAY_REQUEST_TIMEOUT_SECS` (the router's own timer, 408 `TIMEOUT`).
//! - A connection `RELAY_CONN_MAX_SECS` old is told to close once its
//!   request in flight is answered, and is dropped one request's time after
//!   that whatever it is doing.
//!
//! So every connection ends, whatever its caller sends or does not send.

use super::RelayLimits;
use crate::serving::{Places, Rules};
use axum::Router;
use std::future::Future;
use std::sync::Arc;
use tokio::net::TcpListener;

/// Serve `router` on `listener` under `limits` until `shutdown` completes,
/// then tell every open connection to close and wait, one request's time at
/// most, for them to end. An accept that fails is logged and tried again.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    limits: RelayLimits,
    shutdown: impl Future<Output = ()>,
) {
    let rules = Rules {
        who: "relay",
        first_head: limits.head_timeout,
        idle: limits.head_timeout,
        marks: false,
        sends: None,
        age: Some((limits.conn_max, limits.request_timeout)),
        stop: Some(limits.request_timeout),
    };
    let places = Arc::new(Places::new(limits.max_connections as usize, false));
    crate::serving::serve(listener, router, (rules, &places), None, shutdown).await;
}
