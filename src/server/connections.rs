//! The connections the wallet's servers hold open (#753): one bound for the
//! process, whatever it serves (`serve-fleet`'s tenants share it), under the
//! open files it may have. The loop is [`crate::serving`]'s.

use crate::serving::{self, Places, Rules, Tls};
use axum::Router;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::net::TcpListener;

/// The connections open at once, more than one browser holds open (Firefox
/// 900, Chromium 256 and as many WebSockets): below it none has to give way.
/// What they hold in all is 48 MiB on paper, under the 256 MiB the wallet
/// may hold for its callers' connections (`tests/connection_cost.rs`).
pub const MOST_OPEN: usize = 1_024;
/// What one connection of a caller the wallet does not admit holds at the
/// most, on paper: about 46,300 bytes measured, answered once at the greatest
/// length and then sent all but the end of the longest head, in a build that
/// can serve TLS as in one that cannot. One of a caller it admits may keep a
/// whole head beside an answer not taken: 86,987 measured, 85 MiB for as
/// many as may be open. What the kernel holds of a connection in its own
/// buffers is not counted here.
pub const HOLDS: usize = 48 * 1024;
/// What one holds at the most over TLS, on paper: about 119,700 bytes measured
/// in that form with the longest message a peer may send not finished either
/// (75,885 with its handshake never finished; 160,423 of a caller admitted).
pub const HOLDS_TLS: usize = 120 * 1024;
/// The connections open at once where the process serves over TLS, more
/// than Chromium holds open: a connection holds more there (its handshake's
/// buffers, and the longest message a peer may send), so that these hold no
/// more in all than [`MOST_OPEN`] without it: 45 MiB on paper.
pub const MOST_OPEN_TLS: usize = 384;
/// A new connection's first head, whole, is due within the relay's time for
/// one; the next within longer than an HTTP client keeps an unused
/// connection (`reqwest`'s 90 s, the MCP server's), so that it is the
/// client's to close, and a caller that stops taking its answer is closed
/// that long after the last byte it took. The router's layers say whom
/// somebody vouched for ([`vouch`]): that caller's answer is written to its
/// end whoever needs a place.
const RULES: Rules = Rules {
    who: "server",
    first_head: Duration::from_secs(15),
    idle: Duration::from_secs(120),
    marks: true,
    sends: None,
    age: None,
    stop: None,
};

/// The process's places, sized at the first use by the open files it was
/// given: at most [`MOST_OPEN_TLS`] where that use serves over TLS, else
/// [`MOST_OPEN`].
fn open(tls: bool) -> &'static Arc<Places> {
    static OPEN: OnceLock<Arc<Places>> = OnceLock::new();
    OPEN.get_or_init(|| {
        let whole = if tls { MOST_OPEN_TLS } else { MOST_OPEN };
        let files = given();
        let most = most_open(files, whole);
        tracing::info!(
            connections = most,
            open_files = files,
            tls,
            "connections held open at the most"
        );
        Arc::new(Places::new(most, true))
    })
}

/// Size the process's places, and say how many, before the first store
/// opens; `tls` where the process serves over TLS.
pub fn ready(tls: bool) {
    open(tls);
}

/// `whole`, or half of `files` where that is less: the stores and the
/// wallet's own calls have the other half.
fn most_open(files: Option<u64>, whole: usize) -> usize {
    let half = files.and_then(|files| usize::try_from(files / 2).ok());
    half.map_or(whole, |half| half.clamp(1, whole))
}

/// The open files the process may have, as whoever started it set them;
/// `None` where there is no limit. It is not raised here: a connection
/// costs the machine more than this process holds for it, so how many it
/// may hold is the operator's to say.
#[cfg(unix)]
fn given() -> Option<u64> {
    use rustix::process::{getrlimit, Resource};
    getrlimit(Resource::Nofile).current
}

#[cfg(not(unix))]
fn given() -> Option<u64> {
    None
}

/// Somebody vouched for `request`'s caller: said to the connection it came
/// on, which then writes its answer to the end whoever needs a place
/// ([`crate::serving`]). Said by the layer that knows, before the door
/// answers; a router served here whose layers never say it has every answer
/// give way as a connection that asks nothing does.
///
/// The wallet's own layers say it of a caller they admit, each where it
/// admits: the bearer's caller, where one is set (`auth_middleware`); the
/// owner at a route of its own or at a host route, and a page
/// `ALLOWED_ORIGINS` lists (`owner_door::routes`, `origin_gate::gate`); any
/// other page once the owner's grant of every power its call asked has
/// admitted that call, a held one's from the owner's answer
/// (`powers::Asker`); and the callback's caller once its token is judged
/// (`arc_callback`). A caller they refuse is nobody's, and so is a page
/// answered with no grant: at an open door, at security level 0, or at a
/// door whose call asked no power. The inspector says it of a request its
/// own rule passes.
pub fn vouch<B>(request: &axum::http::Request<B>) {
    if let Some(open) = request.extensions().get::<Arc<serving::Open>>() {
        open.vouched();
    }
}

/// Serve `app` on `listener` in the process's places until `shutdown`
/// completes, then until every request in flight is answered.
pub async fn serve(listener: TcpListener, app: Router, shutdown: impl Future<Output = ()>) {
    serve_over(listener, app, None, shutdown).await;
}

/// A body is being read of a caller no layer has admitted yet: while the
/// answer lives its connection gives way as one that asks nothing does
/// ([`serving::Open::receives`]). `None` for a request no loop served.
pub(super) fn receives(extensions: &axum::http::Extensions) -> Option<serving::Receives> {
    extensions
        .get::<Arc<serving::Open>>()
        .map(serving::Open::receives)
}

/// [`serve`], over TLS when `tls` is some.
pub(super) async fn serve_over(
    listener: TcpListener,
    app: Router,
    tls: Option<Tls>,
    shutdown: impl Future<Output = ()>,
) {
    let places = open(tls.is_some());
    serving::serve(listener, app, (RULES, places), tls, shutdown).await;
}

/// The TLS side of `of`'s certificate and key, HTTP/1.1 its one protocol.
#[cfg(feature = "tls")]
pub(crate) fn tls(of: &super::TlsConfig) -> anyhow::Result<Tls> {
    use anyhow::Context;
    use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
    use tokio_rustls::rustls::ServerConfig;
    let certs = CertificateDer::pem_file_iter(&of.cert_path)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .with_context(|| format!("the TLS certificate {}", of.cert_path))?;
    let key = PrivateKeyDer::from_pem_file(&of.key_path)
        .with_context(|| format!("the TLS key {}", of.key_path))?;
    let config = ServerConfig::builder().with_no_client_auth();
    let mut config = config.with_single_cert(certs, key)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config).into())
}

#[cfg(not(feature = "tls"))]
pub(super) fn tls(_: &super::TlsConfig) -> anyhow::Result<Tls> {
    anyhow::bail!("TLS requested but binary was built without `--features tls`")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel sizes the send buffers of the wallet's connections: with
    /// no rule for them no option of a socket is set
    /// (`a_sockets_send_buffer_follows_who_its_answers_are_for`).
    #[test]
    fn the_wallet_leaves_the_send_buffers_to_the_kernel() {
        assert!(RULES.marks && RULES.sends.is_none());
    }

    /// The bound is under the open files whatever they are, and is the whole
    /// of it only where they leave as many again and more.
    #[test]
    fn the_connections_leave_the_wallet_its_files() {
        for (files, most, over_tls) in [
            (None, MOST_OPEN, MOST_OPEN_TLS),
            (Some(2_048), MOST_OPEN, MOST_OPEN_TLS),
            (Some(1 << 40), MOST_OPEN, MOST_OPEN_TLS),
            (Some(1_024), 512, MOST_OPEN_TLS),
            (Some(256), 128, 128),
            (Some(1), 1, 1),
        ] {
            assert_eq!(most_open(files, MOST_OPEN), most, "{files:?}");
            assert_eq!(most_open(files, MOST_OPEN_TLS), over_tls, "{files:?}, TLS");
        }
    }
}
