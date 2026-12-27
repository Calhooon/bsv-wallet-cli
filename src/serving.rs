//! The one serving loop, the wallet's and the relay's: who is let in, and
//! how long a connection may wait on its caller (#753).
//!
//! - It speaks HTTP/1 alone, over TLS too: one request at a time on a
//!   connection, so a connection holds one answer unsent at most.
//! - A request's head is [`HEAD_MAX`] bytes at most: 431 past it, and the
//!   connection is closed.
//! - A connection waits on its caller by one clock: [`Rules::first_head`]
//!   for its handshake and first head, whole; then [`Rules::idle`] for the
//!   next head, whole, and for an answer, counted from the last byte the
//!   caller took of it: a caller that stops taking its answer is closed
//!   [`Rules::idle`] after the last byte it took. A head that trickles in
//!   does not move the clock. While a request is at its door the clock
//!   stands: the door has its own.
//! - [`Places`] are what may be open at once. Where they are all taken a
//!   caller waits for one, or, where they give way, takes the place of the
//!   connection that has waited on its caller the longest: whoever holds
//!   connections open and asks nothing cannot keep anybody out.
//! - A connection gives way only while it waits on its caller. It is told
//!   under the lock that holds what it is at, and a request that reaches its
//!   door after the telling takes the telling back: no request at its door
//!   is cut for a place, and whoever needed one is given another's.
//! - Over TLS a connection begins to wait on its caller, for a place, once
//!   it is [`GREETING`] old: its handshake is a road's round trips, in which
//!   its caller has something to send and nothing at the socket. It is that
//!   long once, at its start, and the first head's clock runs from its
//!   accept all the same: whoever holds places so holds each no longer than
//!   that, and one that has been answered is told before it.
//! - One told owes its place, whoever its caller is. The one request that
//!   came first is answered whole, and that answer is the connection's last
//!   and says so (`connection: close`): no later request is begun, and it
//!   never waits for a head again. So whoever keeps asking keeps a place no
//!   longer than whoever asks nothing, but for that one answer. What a
//!   caller somebody vouched for had sent behind that request is taken from
//!   the socket and let go: closed with it unread, the kernel would drop the
//!   end of the answer.
//! - The end of a connection behind an answer it keeps is part of that
//!   answer: until the library has closed it (over TLS, until the close
//!   record is written, for which the socket may have no room yet) it does
//!   not give way, and has [`Rules::idle`] for it from the answer's last byte.
//! - An answer not yet all written is its caller's to take: the connection
//!   does not give way before the last of it is written, where somebody
//!   vouched for the caller. Who that is the server's own layers say, on
//!   the request's [`Open`] ([`Open::vouched`]); a server none of whose
//!   layers says so ([`Rules::marks`]) keeps every answer so. The answer of
//!   a caller nobody vouched for gives way as a connection that asks
//!   nothing does.
//! - A request is begun once nothing of the answer before it is unwritten.
//!   One sent ahead of that is handed over and waits: its connection is
//!   still at that answer, under its clock and its telling, and is read no
//!   further. So a connection holds one answer unsent at most whatever is
//!   sent on it, and a caller that takes its answers is answered each in
//!   its turn.
//! - Behind an answer to a caller nobody vouched for, nothing waits: a
//!   request handed over, whatever the library reads and whatever is found
//!   unread at the connection's socket end the connection at once, as one
//!   told to give its place up, with nothing of it begun. What such a caller
//!   sends on before it has taken its answer is not held for it, by the
//!   process or by the kernel: a connection is read (a head, under its clock
//!   and its bound) or it is ended.
//! - A connection told to give its place up looks once at its socket before
//!   it leaves, without waiting: what its caller had already sent while it
//!   waited for a head came first. The telling is taken back, the request is
//!   read and answered, and whoever needs a place tells again. That is once
//!   in the life of a connection: told again before that request is whole,
//!   it leaves whatever is at its socket, and so does one being closed. So a
//!   place that is needed is given within two tellings, whoever sends on.
//! - An answer to a caller nobody vouched for is written through a small
//!   send buffer of its connection's socket, where the server has the rule
//!   ([`Rules::sends`]): what its caller does not take waits in the process,
//!   which counts it, and not in the kernel. The connection's next answer to
//!   a caller somebody vouched for is written through a large one; one that
//!   never had such an answer keeps the kernel's own sizing.
//! - The head of an answer to a caller nobody vouched for is
//!   [`ANSWER_HEAD_MAX`] bytes at most: 431 in its place past that, and the
//!   connection is closed. The library keeps the room it once wrote in, and
//!   a connection's is never grown for such a caller.

use axum::http::header::{HeaderValue, CONNECTION};
use axum::http::{Request, Response, StatusCode};
use axum::response::IntoResponse;
use axum::Router;
use hyper::body::{Body, Frame, SizeHint};
use hyper::server::conn::http1;
use hyper::service::{service_fn, Service};
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use std::convert::Infallible;
use std::future::Future;
use std::io;
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify};
use tokio::time::Instant;

/// The longest request head.
const HEAD_MAX: usize = 16_384;
/// The longest head of an answer to a caller nobody vouched for, the lines
/// its door and the layers gave it: under the 8,192 bytes `hyper` has room
/// to write a head in before it takes more, which it then keeps.
const ANSWER_HEAD_MAX: usize = 8_000;
/// The most read of a connection at once: under the 8,192 `hyper` first asks
/// for, so that it never asks for more and its buffer stays at 32 KiB.
const READ_MAX: usize = 8_191;
/// The most taken unread from a connection that closes behind the last answer
/// of a caller somebody vouched for: past what a kernel holds unread for one
/// (about 470,000 bytes on a Mac).
const LET_GO_MAX: usize = 1024 * 1024;
/// How long the loop waits after an accept that failed (the process is out
/// of descriptors, say) before it accepts again.
const ACCEPT_RETRY: Duration = Duration::from_secs(1);
/// How often a caller with no place looks again, whatever it was told: the
/// most that a telling taken back costs it, and those who wait behind it.
/// The runtime learns what has arrived before it wakes whoever waits this
/// long, so that what a first look found is read before a second telling.
const LOOK_AGAIN: Duration = Duration::from_millis(5);
/// How old a TLS connection is before its place may be asked of it, where it
/// has not asked: a handshake is one round trip before its first head may
/// come, or two (TLS 1.2, or a key agreement asked for again), and the
/// longest of one road round the world is about this. Where every place is
/// taken by connections this young, a caller that has come in waits for the
/// oldest: with as many before it as there are places, twice this.
const GREETING: Duration = Duration::from_millis(250);
/// What a connection that never asked has left once the server stops.
const LAST_HEAD: Duration = Duration::from_secs(1);

/// What a TLS listener hands its connections to.
#[cfg(feature = "tls")]
pub(crate) type Tls = tokio_rustls::TlsAcceptor;
#[cfg(not(feature = "tls"))]
#[derive(Clone)]
pub(crate) enum Tls {}

/// How long a server's connections may take.
#[derive(Clone, Copy)]
pub(crate) struct Rules {
    /// Whose they are, for the log.
    pub who: &'static str,
    /// The time a new connection has to send its first head.
    pub first_head: Duration,
    /// The time it has, after an answer, to send the next, and after a
    /// byte of an answer to take another.
    pub idle: Duration,
    /// Whether the server's layers mark the requests of the callers somebody
    /// vouched for ([`Open::vouched`]). Where none does, no answer gives way
    /// before it is written.
    pub marks: bool,
    /// The send buffers of the connections' sockets, or `None` where the
    /// kernel sizes each: a rule for a server whose layers mark.
    pub sends: Option<Sends>,
    /// The age a connection is told to close at, and how long after that it
    /// is dropped whatever it is doing.
    pub age: Option<(Duration, Duration)>,
    /// How long the stop waits for the requests in flight.
    pub stop: Option<Duration>,
}

/// The bytes a connection's socket may hold of an answer its caller has not
/// taken, by who the caller is. Both are fixed: once one is set the kernel
/// no longer sizes that socket's buffer itself.
#[derive(Clone, Copy)]
#[cfg_attr(not(test), allow(dead_code))] // no server here has the rule
pub(crate) struct Sends {
    /// Before an answer to a caller nobody vouched for.
    pub unvouched: usize,
    /// Before the next one to a caller somebody vouched for.
    pub vouched: usize,
}

/// What a connection is doing.
enum At {
    /// A request of it is at its door, of a caller somebody `vouched` for or
    /// of one no layer has said so of.
    Door { vouched: bool },
    /// Its caller is still sending a body its door bounds.
    Body { since: Instant },
    /// Its door has answered and the answer is not yet all written, `until`
    /// then: `kept` where the connection does not give way before it is,
    /// `ended` once the last of it has been handed over to be written.
    Answer {
        since: Instant,
        until: Instant,
        kept: bool,
        ended: bool,
    },
    /// It waits on its caller for a head, `until` then. `since` is still to
    /// come while it is in its [`GREETING`]: its place is not asked of it.
    /// It has `asked` before or not, and the answer before was one it `kept`
    /// or not.
    Caller {
        since: Instant,
        until: Instant,
        asked: bool,
        kept: bool,
    },
    /// The last answer of the connection is all written, and it waits for no
    /// head again. Behind one it `kept` it stays until the library has closed
    /// it, under the idle clock; behind any other it leaves.
    Over { since: Instant, kept: bool },
}

impl At {
    /// Since when it has waited on its caller where it may give way: no
    /// request of it at its door, and no answer it keeps unwritten or not
    /// yet closed behind.
    fn waits(&self) -> Option<Instant> {
        match *self {
            At::Caller { since, .. } | At::Body { since } => Some(since),
            At::Answer { since, kept, .. } | At::Over { since, kept } => (!kept).then_some(since),
            At::Door { .. } => None,
        }
    }
}

/// What a connection is doing, and whether its place has been asked of it.
struct State {
    at: At,
    /// Told to give its place up, while it waited on its caller: by whoever
    /// needs a place, or by its own task where its caller sent on behind an
    /// answer nobody vouched for. A request that reaches its door after that
    /// takes the telling back, and so, once, does what is found already
    /// sent when the connection looks before it leaves.
    told: bool,
    /// It has been told, and what came first took the telling back; or it is
    /// being closed and reads no more. Nothing clears it: the request that
    /// came first is its last, and once that is answered the connection is
    /// [`At::Over`].
    owed: bool,
    /// A request has been handed over that is not yet at its door: it is
    /// begun once nothing of the answer before it is unwritten.
    ahead: bool,
    /// The last of that answer has been written since: its task polls the
    /// connection once more, which brings the request to its door, or closes
    /// a connection that is [`At::Over`] where the library had yet to see
    /// that nobody reads the rest of the last request.
    due: bool,
}

impl State {
    fn at(at: At) -> Self {
        Self {
            at,
            told: false,
            owed: false,
            ahead: false,
            due: false,
        }
    }

    /// A request is at its door. A telling is taken back by it, and owed.
    fn enters(&mut self) {
        *self = Self {
            owed: self.owed || self.told,
            ..Self::at(At::Door { vouched: false })
        };
    }

    /// Its caller has sent something on. Behind an answer nobody vouched for
    /// that is not all written, the connection is told there: nothing waits
    /// behind such an answer.
    fn sent_on(&mut self) {
        if let At::Answer { kept: false, .. } = self.at {
            self.told = true;
        }
    }
}

/// One open connection, as its places, its clock and its request see it.
///
/// Every move of its [`State`] is made under its one lock. Its own task
/// makes them all but one: the telling ([`tell_longest`]), which whoever
/// needs a place makes, and only of a connection that waits on its caller
/// (its own task tells it too, at an answer nobody vouched for whose caller
/// sent on: [`Open::handed`], [`Open::read`], [`Open::leaves`]).
/// The connection gives way only when its own task finds it told and still
/// waiting, having looked at its socket ([`Open::leaves`]), and its task
/// alone brings a request to its door ([`Open::begins`]), from nowhere but
/// its wait for a head: so none gives way with a request at its door, and
/// none is at its door with an answer unwritten. One told comes to no
/// second wait for a head ([`Open::written`]).
pub(crate) struct Open {
    state: Mutex<State>,
    idle: Duration,
    marks: bool,
    sends: Option<Sends>,
    /// Its socket's send buffer is [`Sends::unvouched`]'s.
    small: AtomicBool,
    /// Wakes its task once it is told.
    wake: Notify,
}

impl Open {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A request has been handed over: it is brought to its door by
    /// [`Open::begins`], wherever the connection is at. At an answer not all
    /// written to a caller nobody vouched for, that caller sent on before it
    /// took its answer: the connection is told here, and gives its place up
    /// with nothing of the request begun ([`Open::gives_way`]).
    fn handed(&self) {
        let mut state = self.state();
        state.ahead = true;
        state.sent_on();
    }

    /// The library read something its caller sent: behind an answer nobody
    /// vouched for that is not all written, the connection is told, as for a
    /// request handed over there.
    fn read(&self) {
        self.state().sent_on();
    }

    /// The request handed over reaches its door, once nothing of the answer
    /// before it is unwritten: until then the connection is at that answer,
    /// under its clock and its telling, and [`Open::written`] has it asked
    /// again.
    fn begins(&self) -> Poll<()> {
        let mut state = self.state();
        if let At::Answer { .. } | At::Over { .. } = state.at {
            return Poll::Pending;
        }
        state.enters();
        Poll::Ready(())
    }

    /// A request of it is at its door: whoever told it to give way finds
    /// another.
    fn enters(&self) {
        self.state().enters();
    }

    /// Somebody vouched for the caller of the request at the door: said by
    /// the layer that knows, before the door answers. Its answer is written
    /// to its end, whoever needs a place.
    pub(crate) fn vouched(&self) {
        if let At::Door { vouched } = &mut self.state().at {
            *vouched = true;
        }
    }

    /// A connection with a request at its door, and whether a layer has
    /// said somebody vouched for its caller: for the servers' own tests.
    #[cfg(test)]
    pub(crate) fn at_its_door() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::at(At::Door { vouched: false })),
            idle: Duration::ZERO,
            marks: true,
            sends: None,
            small: AtomicBool::new(false),
            wake: Notify::new(),
        })
    }

    #[cfg(test)]
    pub(crate) fn is_vouched(&self) -> bool {
        matches!(self.state().at, At::Door { vouched: true })
    }

    /// Its door has answered: the answer is its caller's to take. Whether
    /// it is kept (its connection does not give way before it is written),
    /// and whether it is the last (its connection owes its place).
    fn answers(&self) -> (bool, bool) {
        let since = Instant::now();
        let mut state = self.state();
        let kept = !self.marks || matches!(state.at, At::Door { vouched: true });
        state.at = At::Answer {
            since,
            until: since + self.idle,
            kept,
            ended: false,
        };
        (kept, state.owed)
    }

    /// The send buffer its socket is to have before an answer, `kept` or
    /// not, is written, where that is another than it has.
    fn sends(&self, kept: bool) -> Option<usize> {
        let sends = self.sends?;
        let was_small = self.small.swap(!kept, Ordering::Relaxed);
        match (was_small, kept) {
            (false, false) => Some(sends.unvouched),
            (true, true) => Some(sends.vouched),
            _ => None,
        }
    }

    /// The last of the answer has been handed over to be written.
    fn ended(&self) {
        if let At::Answer { ended, .. } = &mut self.state().at {
            *ended = true;
        }
    }

    /// All that was handed over has been written: after the last of an
    /// answer, it waits on its caller for the next head, and one handed over
    /// already is due at its door. One that was told to give its place up,
    /// before that answer's request or while its caller took it, waits for no
    /// head: it leaves, behind an answer it keeps once the library has closed
    /// it, for which it is polled once more.
    fn written(&self) {
        let mut state = self.state();
        if let At::Answer {
            ended: true, kept, ..
        } = state.at
        {
            let since = Instant::now();
            if state.owed || state.told {
                state.told = !kept;
                state.at = At::Over { since, kept };
                state.due = kept;
                return;
            }
            state.at = At::Caller {
                since,
                until: since + self.idle,
                asked: true,
                kept,
            };
            state.due = state.ahead;
        }
    }

    /// Whether it ends behind a last answer it kept: see
    /// [`Socket::lets_go`].
    fn kept_its_last(&self) -> bool {
        matches!(self.state().at, At::Over { kept: true, .. })
    }

    /// Whether a request handed over became due at its door since this was
    /// last asked. Asked by its own task, between its polls of the
    /// connection.
    fn due(&self) -> bool {
        std::mem::take(&mut self.state().due)
    }

    /// The caller took a part of its answer.
    fn taken(&self) {
        if let At::Answer { since, until, .. } = &mut self.state().at {
            *since = Instant::now();
            *until = *since + self.idle;
        }
    }

    /// The library closes the connection: it reads no more of it. Behind an
    /// answer it kept, a telling since is taken back: whoever told it finds
    /// another.
    fn closes(&self) {
        let mut state = self.state();
        state.owed = true;
        if let At::Caller {
            since, kept: true, ..
        } = state.at
        {
            state.at = At::Over { since, kept: true };
            state.told = false;
        }
    }

    /// The server stops: one that never asked has [`LAST_HEAD`] left.
    fn stops(&self) {
        if let At::Caller {
            until,
            asked: false,
            ..
        } = &mut self.state().at
        {
            *until = (*until).min(Instant::now() + LAST_HEAD);
        }
    }

    fn until(&self) -> Option<Instant> {
        match self.state().at {
            At::Caller { until, .. } | At::Answer { until, .. } => Some(until),
            At::Over { since, kept } => kept.then(|| since + self.idle),
            At::Door { .. } | At::Body { .. } => None,
        }
    }

    /// Whether it was told to give its place up and still waits on its
    /// caller, no answer kept: it leaves once its own task has looked at its
    /// socket ([`Open::leaves`]).
    fn gives_way(&self) -> bool {
        let state = self.state();
        state.told && state.at.waits().is_some()
    }

    /// Whether its task looks at its socket now, between its polls of the
    /// connection: it was told and still waits, or it is at an answer nobody
    /// vouched for that is not all written, behind which nothing waits.
    fn looks(&self) -> bool {
        let state = self.state();
        let unkept = matches!(state.at, At::Answer { kept: false, .. });
        state.at.waits().is_some() && (state.told || unkept)
    }

    /// Its task has looked at its socket, where something its caller `sent`
    /// is unread or nothing is: whether the connection gives its place up.
    /// Behind an answer nobody vouched for, what was sent ends it, told or
    /// not. At its wait for a head, what its caller had sent before it
    /// looked came first, once, and so did a request handed over, which its
    /// task's next poll brings to its door: the telling is taken back and
    /// the place is owed, and whoever told it tells again.
    fn leaves(&self, sent: bool) -> bool {
        let mut state = self.state();
        if sent {
            state.sent_on();
        }
        let first = state.ahead || (sent && !state.owed);
        if state.told && first && matches!(state.at, At::Caller { .. }) {
            state.told = false;
            state.owed = true;
        }
        state.told && state.at.waits().is_some()
    }

    /// While the answer lives, the request at the door is still being sent
    /// by its caller, whom nobody vouched for, and its connection may have
    /// to give way: no door has begun on it.
    // No layer of this line reads the body of a caller nobody vouched
    // for; the loop's own tests play the move.
    #[allow(dead_code)]
    pub(crate) fn receives(self: &Arc<Self>) -> Receives {
        let since = Instant::now();
        self.state().at = At::Body { since };
        Receives(Arc::clone(self))
    }
}

/// See [`Open::receives`].
pub(crate) struct Receives(Arc<Open>);

impl Drop for Receives {
    fn drop(&mut self) {
        self.0.enters();
    }
}

/// What may be open at once, of one server or of several.
pub(crate) struct Places {
    most: usize,
    gives_way: bool,
    open: Mutex<Vec<Arc<Open>>>,
    freed: Notify,
}

impl Places {
    /// `most` places; past them a caller waits, or with `gives_way` takes
    /// that of the connection waiting longest on its caller.
    pub(crate) fn new(most: usize, gives_way: bool) -> Self {
        Self {
            most,
            gives_way,
            open: Mutex::default(),
            freed: Notify::new(),
        }
    }

    fn open(&self) -> MutexGuard<'_, Vec<Arc<Open>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place for a caller that has come in, once there is one, whose
    /// connection begins to wait on it once it is `greeting` old.
    async fn place(self: &Arc<Self>, rules: &Rules, greeting: Duration) -> Place {
        let mut told = None;
        loop {
            // Asked for before it looks, so that none freed since is missed,
            // and none freed before it looked wakes it.
            let freed = self.freed.notified();
            if let Some(open) = self.take(rules, greeting, &mut told) {
                return Place {
                    open,
                    of: Arc::clone(self),
                };
            }
            let _ = tokio::time::timeout(LOOK_AGAIN, freed).await;
        }
    }

    /// A free place; or, where they give way and the connection this caller
    /// `told` last is not still giving way, the next told.
    fn take(
        &self,
        rules: &Rules,
        greeting: Duration,
        told: &mut Option<Arc<Open>>,
    ) -> Option<Arc<Open>> {
        let mut all = self.open();
        if all.len() < self.most {
            let now = Instant::now();
            let open = Arc::new(Open {
                state: Mutex::new(State::at(At::Caller {
                    since: now + greeting,
                    until: now + rules.first_head,
                    asked: false,
                    kept: false,
                })),
                idle: rules.idle,
                marks: rules.marks,
                sends: rules.sends,
                small: AtomicBool::new(false),
                wake: Notify::new(),
            });
            all.push(Arc::clone(&open));
            return Some(open);
        }
        let leaving =
            |told: &Arc<Open>| told.gives_way() && all.iter().any(|open| Arc::ptr_eq(open, told));
        if self.gives_way && !told.as_ref().is_some_and(leaving) {
            *told = tell_longest(&all);
        }
        None
    }
}

/// Tell the one of `all` that has waited longest on its caller, and that
/// nobody has told yet, to give its place up: none that has yet to begin. Each one's lock is held from
/// the reading of what it is at until another is found to have waited longer
/// or it is told: what was read of the one told is what it was at.
fn tell_longest(all: &[Arc<Open>]) -> Option<Arc<Open>> {
    let mut longest: Option<(Instant, &Arc<Open>, MutexGuard<'_, State>)> = None;
    for open in all {
        let state = open.state();
        let begun = |since: &Instant| !state.told && *since <= Instant::now();
        let Some(since) = state.at.waits().filter(begun) else {
            continue;
        };
        if longest.as_ref().is_none_or(|(least, ..)| since < *least) {
            longest = Some((since, open, state));
        }
    }
    let (_, open, mut state) = longest?;
    state.told = true;
    drop(state);
    open.wake.notify_one();
    Some(Arc::clone(open))
}

/// A connection's place, given back when dropped.
struct Place {
    open: Arc<Open>,
    of: Arc<Places>,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.of.open().retain(|o| !Arc::ptr_eq(o, &self.open));
        self.of.freed.notify_waiters();
    }
}

/// Serve `router` on `listener` under `rules`, each connection in one of
/// `places`, until `shutdown` completes; then tell every open connection to
/// close and wait for them to end. An accept that fails is logged and tried
/// again.
pub(crate) async fn serve(
    listener: TcpListener,
    router: Router,
    (rules, places): (Rules, &Arc<Places>),
    tls: Option<Tls>,
    shutdown: impl Future<Output = ()>,
) {
    let (closing, _) = watch::channel(false);
    let greeting = tls.as_ref().map_or(Duration::ZERO, |_| GREETING);
    let mut shutdown = pin!(shutdown);
    loop {
        let come = async {
            let stream = accept(&listener, rules.who).await?;
            Some((stream, places.place(&rules, greeting).await))
        };
        let come = tokio::select! {
            come = come => come,
            () = &mut shutdown => break,
        };
        if let Some((stream, place)) = come {
            let closing = closing.subscribe();
            tokio::spawn(connection(
                stream,
                tls.clone(),
                router.clone(),
                rules,
                closing,
                place,
            ));
        }
    }
    drop(listener);
    closing.send_replace(true);
    // Each open connection holds a receiver until it ends.
    let ended = closing.closed();
    match rules.stop {
        None => ended.await,
        Some(within) => {
            if tokio::time::timeout(within, ended).await.is_err() {
                tracing::warn!("{}: stopped with connections still open", rules.who);
            }
        }
    }
}

async fn accept(listener: &TcpListener, who: &str) -> Option<TcpStream> {
    match listener.accept().await {
        Ok((stream, _)) => Some(stream),
        Err(e) => {
            tracing::error!(error = %e, "{who}: accept failed");
            tokio::time::sleep(ACCEPT_RETRY).await;
            None
        }
    }
}

/// One connection, from its accept to its end.
async fn connection(
    stream: TcpStream,
    tls: Option<Tls>,
    router: Router,
    rules: Rules,
    closing: watch::Receiver<bool>,
    place: Place,
) {
    let socket = Socket(Arc::new(Mutex::new(stream)));
    let Some(tls) = tls else {
        return requests(socket.clone(), &socket, router, rules, closing, &place.open).await;
    };
    #[cfg(not(feature = "tls"))]
    match tls {}
    #[cfg(feature = "tls")]
    {
        // Boxed: a connection without TLS holds no room for one with it.
        let over_tls = async {
            let greeting = pin!(tls.accept(socket.clone()));
            let greeted = clocked(&place.open, |cx| socket.holds(cx), greeting).await;
            if let Some(Ok(stream)) = greeted {
                requests(stream, &socket, router, rules, closing, &place.open).await;
            }
        };
        Box::pin(over_tls).await;
    }
}

/// `io`'s requests, read from and answered on `socket`, until it ends, its
/// clock runs out, its place is needed, its caller sends on behind an answer
/// nobody vouched for, it is `rules.age` old or the server stops; then told
/// to close after its request in flight.
async fn requests(
    io: impl AsyncRead + AsyncWrite + Unpin,
    socket: &Socket,
    router: Router,
    rules: Rules,
    mut closing: watch::Receiver<bool>,
    open: &Arc<Open>,
) {
    let router = TowerToHyperService::new(router);
    let door = service_fn(|mut request: Request<hyper::body::Incoming>| {
        open.handed();
        request.extensions_mut().insert(Arc::clone(open));
        async {
            // The library hands a request over with the answer before it
            // unwritten, where it read on past what that answer's door left
            // unread: no door begins on it until that answer is written, and
            // behind an answer nobody vouched for the connection has ended.
            std::future::poll_fn(|_| open.begins()).await;
            let mut answer = router.call(request).await?;
            let (kept, last) = open.answers();
            if last {
                closes_after(&mut answer);
            }
            // Before a byte of the answer is written.
            if let Some(most) = open.sends(kept) {
                socket.sends(most);
            }
            // An answer nobody vouched for is written in the room the
            // library begins with: one with a longer head is not written.
            if !kept && head_of(&answer) > ANSWER_HEAD_MAX {
                answer = head_too_long();
            }
            let open = Arc::clone(open);
            Ok::<_, Infallible>(answer.map(|body| Answered { body, open }))
        }
    });
    let io = Taken {
        io,
        open: Arc::clone(open),
    };
    let mut served = pin!(http1::Builder::new()
        .max_buf_size(HEAD_MAX)
        .serve_connection(TokioIo::new(io), door));
    let aged = async {
        match rules.age {
            Some((age, _)) => tokio::time::sleep(age).await,
            None => std::future::pending().await,
        }
    };
    let sent = |cx: &mut Context<'_>| socket.holds(cx);
    let told_to_close = tokio::select! {
        _ = clocked(open, sent, served.as_mut()) => None,
        () = aged => Some(rules.age.map(|(_, left)| left)),
        _ = closing.wait_for(|closing| *closing) => Some(rules.stop),
    };
    if let Some(within) = told_to_close {
        served.as_mut().graceful_shutdown();
        open.stops();
        let rest = clocked(open, sent, served);
        match within {
            Some(within) => drop(tokio::time::timeout(within, rest).await),
            None => drop(rest.await),
        }
    }
    if open.kept_its_last() {
        socket.lets_go();
    }
}

/// What the lines of `answer`'s head take, as they are written.
fn head_of<B>(answer: &Response<B>) -> usize {
    let lines = answer.headers().iter();
    lines
        .map(|(name, value)| name.as_str().len() + value.len() + 4)
        .sum()
}

/// `answer` says that its connection closes after it.
fn closes_after<B>(answer: &mut Response<B>) {
    let close = HeaderValue::from_static("close");
    answer.headers_mut().insert(CONNECTION, close);
}

/// In place of an answer whose head is past [`ANSWER_HEAD_MAX`]: 431, after
/// which the connection is closed.
fn head_too_long() -> axum::response::Response {
    let mut answer = StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE.into_response();
    closes_after(&mut answer);
    answer
}

/// `doing`'s output, or `None` once `open`'s clock has run out or it gives
/// its place up. `sent` is its look at its socket: whether something its
/// caller sent is there unread, asked without a wait, the task woken once
/// something is.
async fn clocked<F: Future>(
    open: &Open,
    sent: impl Fn(&mut Context<'_>) -> bool,
    mut doing: Pin<&mut F>,
) -> Option<F::Output> {
    let mut woken = pin!(open.wake.notified());
    let mut clock = pin!(tokio::time::sleep(Duration::ZERO));
    std::future::poll_fn(|cx| {
        if let Poll::Ready(done) = doing.as_mut().poll(cx) {
            return Poll::Ready(Some(done));
        }
        // A request handed over behind an answer is due once that answer
        // is written, which the library learns after it last looked: polled
        // once more, it brings the request to its door, or closes behind the
        // last answer.
        if open.due() {
            cx.waker().wake_by_ref();
        }
        // A request reaches its door only as `doing` is polled, which it is
        // not from here on: one that leaves below does so with nothing of
        // it begun, and one whose request came first was untold.
        let ended = open.until().is_some_and(|until| {
            if clock.deadline() != until {
                clock.as_mut().reset(until);
            }
            clock.as_mut().poll(cx).is_ready()
        });
        // Woken for each telling, the one after a telling taken back too.
        while woken.as_mut().poll(cx).is_ready() {
            woken.set(open.wake.notified());
        }
        if ended {
            return Poll::Ready(None);
        }
        // It looks at its socket where it was told, before it leaves,
        // and after every poll that left an answer nobody vouched for not
        // all written: what is sent behind that answer ends it. What was
        // already sent to one told while it waited for a head is read at
        // its next poll, which the runtime owes it: the kernel holds it.
        // Told again before its head is whole, it leaves.
        if open.looks() && open.leaves(sent(cx)) {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

/// A connection's socket, as the library reads and writes it and as the
/// connection's own task looks at it between its polls of the library: one
/// task, which takes the lock for one call at a time.
#[derive(Clone)]
struct Socket(Arc<Mutex<TcpStream>>);

impl Socket {
    fn stream(&self) -> MutexGuard<'_, TcpStream> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether something its caller sent is there unread. The runtime is
    /// asked, which wakes `cx`'s task once something comes; where it has not
    /// been told of any, the kernel is asked itself, which may hold what the
    /// runtime has yet to learn of. Neither waits.
    fn holds(&self, cx: &mut Context<'_>) -> bool {
        let stream = self.stream();
        let mut byte = [0];
        match stream.poll_peek(cx, &mut ReadBuf::new(&mut byte)) {
            Poll::Ready(sent) => sent.is_ok_and(|sent| sent > 0),
            Poll::Pending => unread(&stream),
        }
    }

    /// What its caller had sent and nothing will read is taken and dropped,
    /// without a wait and [`LET_GO_MAX`] bytes at the most: a socket closed
    /// with bytes unread is reset, and the kernel then drops what it still
    /// holds of the answer.
    fn lets_go(&self) {
        let stream = self.stream();
        let mut left = LET_GO_MAX;
        let mut some = [0; 4_096];
        while left > 0 {
            match taken(&stream, &mut some) {
                0 => return,
                read => left = left.saturating_sub(read),
            }
        }
    }

    /// The kernel is to hold `most` bytes unsent for it. Where it cannot be
    /// told, the kernel's own sizing stands, which is logged once.
    fn sends(&self, most: usize) {
        static SAID: Once = Once::new();
        match send_buffer(&self.stream(), most) {
            // A connection its caller has ended has no buffer to size.
            Err(e) if e.kind() != io::ErrorKind::InvalidInput => SAID.call_once(|| {
                tracing::warn!(error = %e, "connections' send buffers are left to the kernel");
            }),
            _ => {}
        }
    }
}

/// Set `stream`'s send buffer to `most` bytes.
#[cfg(unix)]
fn send_buffer(stream: &TcpStream, most: usize) -> io::Result<()> {
    Ok(rustix::net::sockopt::set_socket_send_buffer_size(
        stream, most,
    )?)
}

#[cfg(not(unix))]
fn send_buffer(_: &TcpStream, _: usize) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Whether the kernel holds for `stream` a byte nothing has read: asked of
/// the kernel, without a wait and without taking the byte.
#[cfg(unix)]
fn unread(stream: &TcpStream) -> bool {
    use rustix::net::{recv, RecvFlags};
    let look = RecvFlags::PEEK | RecvFlags::DONTWAIT;
    recv(stream, &mut [0][..], look).is_ok_and(|(read, _)| read > 0)
}

/// How many bytes the kernel held unread for `stream`, taken into `some`
/// without a wait.
#[cfg(unix)]
fn taken(stream: &TcpStream, some: &mut [u8]) -> usize {
    use rustix::net::{recv, RecvFlags};
    recv(stream, some, RecvFlags::DONTWAIT).map_or(0, |(read, _)| read)
}

#[cfg(not(unix))]
fn taken(_: &TcpStream, _: &mut [u8]) -> usize {
    0
}

#[cfg(not(unix))]
fn unread(_: &TcpStream) -> bool {
    false
}

impl AsyncRead for Socket {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.stream()).poll_read(cx, buf)
    }
}

impl AsyncWrite for Socket {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.stream()).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut *self.stream()).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream().is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.stream()).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.stream()).poll_shutdown(cx)
    }
}

/// An answer's body, which tells its connection when the last of it has
/// been handed over to be written: it is dropped then, and not before.
struct Answered<B> {
    body: B,
    open: Arc<Open>,
}

impl<B: Body + Unpin> Body for Answered<B> {
    type Data = B::Data;
    type Error = B::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.body).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl<B> Drop for Answered<B> {
    fn drop(&mut self) {
        self.open.ended();
    }
}

/// A connection as its requests are read from it and answered on it: read
/// [`READ_MAX`] bytes at a time, and telling when its caller takes what is
/// written and when all of it is.
struct Taken<I> {
    io: I,
    open: Arc<Open>,
}

impl<I: Unpin> Taken<I> {
    fn io(self: Pin<&mut Self>) -> Pin<&mut I> {
        Pin::new(&mut self.get_mut().io)
    }

    fn told(&self, written: Poll<io::Result<usize>>) -> Poll<io::Result<usize>> {
        if matches!(written, Poll::Ready(Ok(1..))) {
            self.open.taken();
        }
        written
    }
}

impl<I: AsyncRead + Unpin> AsyncRead for Taken<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let most = buf.remaining().min(READ_MAX);
        let mut some = ReadBuf::new(buf.initialize_unfilled_to(most));
        let read = self.as_mut().io().poll_read(cx, &mut some);
        let length = some.filled().len();
        buf.advance(length);
        // What is read behind an answer nobody vouched for ends it.
        if length > 0 {
            self.open.read();
        }
        read
    }
}

impl<I: AsyncWrite + Unpin> AsyncWrite for Taken<I> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = self.as_mut().io().poll_write(cx, buf);
        self.told(written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let written = self.as_mut().io().poll_write_vectored(cx, bufs);
        self.told(written)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    /// Asked once nothing handed over is left unwritten.
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let flushed = self.as_mut().io().poll_flush(cx);
        if matches!(flushed, Poll::Ready(Ok(()))) {
            self.open.written();
        }
        flushed
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.open.closes();
        self.io().poll_shutdown(cx)
    }
}

#[cfg(test)]
#[path = "serving_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[cfg(feature = "tls")]
#[path = "serving_tls_tests.rs"]
mod tls_tests;
