//! The relay's serving loop: how many callers it serves at once and how
//! long each may take.
//!
//! - It speaks HTTP/1 alone, one request at a time on a connection: the
//!   next is not served before the answer to the last is sent, so a
//!   connection holds one answer unsent at most.
//! - At most `RELAY_MAX_CONNECTIONS` connections are open at once; a caller
//!   past that waits in the listener's queue until one ends. The bound is
//!   not the requests' (`RELAY_MAX_IN_FLIGHT`, the doors' own): a wallet
//!   that polls keeps its connection open between its pulls.
//! - A connection's read buffer holds [`READ_BUFFER`] bytes: a request's
//!   head that does not fit is answered 431 and its connection closed.
//! - A new connection must send a whole request head within
//!   `RELAY_HEAD_TIMEOUT_SECS`, and the next within that time of its last
//!   answer, or it is closed.
//! - A request, its wait for a place among the requests in flight and the
//!   reading of its body included, is answered within
//!   `RELAY_REQUEST_TIMEOUT_SECS` (the router's own timer, 408 `TIMEOUT`).
//! - A connection `RELAY_CONN_MAX_SECS` old is told to close once its
//!   request in flight is answered, and is dropped one request's time after
//!   that whatever it is doing.
//!
//! So every connection ends, whatever its caller sends or does not send.

use super::RelayLimits;
use axum::Router;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::service::TowerToHyperService;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};

/// How long the loop waits after an accept that failed (the process is out
/// of descriptors, say) before it accepts again.
const ACCEPT_RETRY: Duration = Duration::from_secs(1);

/// The bytes of a connection's read buffer, and so the longest request head
/// it takes. The relay's own requests' heads are a few hundred bytes: a
/// token is 128 characters at most and rides in the path or a header.
const READ_BUFFER: usize = 16_384;

/// Serve `router` on `listener` under `limits` until `shutdown` completes,
/// then tell every open connection to close and wait, one request's time at
/// most, for them to end. An accept that fails is logged and tried again.
pub async fn serve(
    listener: TcpListener,
    router: Router,
    limits: RelayLimits,
    shutdown: impl Future<Output = ()>,
) {
    let open = Arc::new(Semaphore::new(limits.max_connections as usize));
    let (closing, _) = watch::channel(false);
    tokio::pin!(shutdown);
    loop {
        let accepted = tokio::select! {
            accepted = accept(&listener, &open) => accepted,
            () = &mut shutdown => break,
        };
        if let Some((stream, place)) = accepted {
            let served = connection(stream, router.clone(), limits, closing.subscribe(), place);
            tokio::spawn(served);
        }
    }
    closing.send_replace(true);
    let every_place = open.acquire_many(limits.max_connections);
    if tokio::time::timeout(limits.request_timeout, every_place)
        .await
        .is_err()
    {
        tracing::warn!("relay: stopped with connections still open");
    }
}

/// The next caller and its place among the open connections. A place
/// first, then the caller: past the bound nobody is accepted. `None` after
/// an accept that failed, logged and waited out.
async fn accept(
    listener: &TcpListener,
    open: &Arc<Semaphore>,
) -> Option<(TcpStream, OwnedSemaphorePermit)> {
    let place = Arc::clone(open).acquire_owned().await.ok()?;
    match listener.accept().await {
        Ok((stream, _)) => Some((stream, place)),
        Err(e) => {
            tracing::error!(error = %e, "relay: accept failed");
            tokio::time::sleep(ACCEPT_RETRY).await;
            None
        }
    }
}

/// One connection, served until it ends, is `limits.conn_max` old or the
/// relay is closing; then told to close after its request in flight, and
/// dropped one request's time later. `_place` is its place among the open
/// connections, given back when this returns.
async fn connection(
    stream: TcpStream,
    router: Router,
    limits: RelayLimits,
    mut closing: watch::Receiver<bool>,
    _place: OwnedSemaphorePermit,
) {
    let mut builder = Builder::new(TokioExecutor::new()).http1_only();
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(limits.head_timeout)
        .max_buf_size(READ_BUFFER);
    let served = builder.serve_connection(TokioIo::new(stream), TowerToHyperService::new(router));
    tokio::pin!(served);
    tokio::select! {
        _ = served.as_mut() => return,
        () = tokio::time::sleep(limits.conn_max) => {}
        _ = closing.wait_for(|closing| *closing) => {}
    }
    served.as_mut().graceful_shutdown();
    let _ = tokio::time::timeout(limits.request_timeout, served).await;
}
