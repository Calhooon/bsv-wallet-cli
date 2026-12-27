//! Who gives way, and when (#753): the telling and a request's arrival at
//! its door, in every order, and an answer not yet all written. Loopback
//! only, a router of this file's own.

use super::*;
use crate::test_support::ONE_AT_A_TIME;
use axum::routing::get;
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinSet;

pub(super) const RULES: Rules = Rules {
    who: "test",
    first_head: Duration::from_secs(60),
    idle: Duration::from_secs(60),
    marks: true,
    sends: None,
    age: None,
    stop: None,
};

/// What a connection without TLS is given.
pub(super) const NO_GREETING: Duration = Duration::ZERO;

/// One place, taken under `rules`, and the connection that holds it.
fn one_taken(rules: Rules) -> (Places, Arc<Open>) {
    one_greeted(rules, NO_GREETING)
}

/// [`one_taken`], its connection waiting on its caller once it is `greeting`
/// old.
fn one_greeted(rules: Rules, greeting: Duration) -> (Places, Arc<Open>) {
    let places = Places::new(1, true);
    let open = places.take(&rules, greeting, &mut None);
    (places, open.expect("the one place"))
}

/// Its door has answered, and the answer is all written.
fn answered(open: &Open) {
    open.answers();
    open.ended();
    open.written();
}

/// What the library, a layer, a connection's own task and whoever needs its
/// place may do to it.
#[derive(Clone, Copy, Debug)]
enum Move {
    /// Somebody needs a place: the chooser's.
    Told,
    /// It is as old as its greeting: it waits on its caller from now on.
    Greeted,
    /// The library hands a request over.
    Head,
    /// The request handed over is asked to its door.
    Begins,
    /// A layer says somebody vouched for the caller.
    Vouched,
    /// A stranger's body begins to arrive, and has all arrived.
    Body,
    BodyRead,
    /// Its door has answered; the last of the answer is handed over; all
    /// handed over is written.
    Answered,
    Ended,
    Written,
    /// The library closes the connection.
    Closes,
    /// The library reads something its caller sent.
    Read,
    /// Its own task looks at its socket, where something its caller sent is
    /// unread or nothing is, and leaves or stays.
    Looks {
        sent: bool,
    },
}

const MOVES: [Move; 14] = [
    Move::Told,
    Move::Greeted,
    Move::Head,
    Move::Begins,
    Move::Vouched,
    Move::Body,
    Move::BodyRead,
    Move::Answered,
    Move::Ended,
    Move::Written,
    Move::Closes,
    Move::Read,
    Move::Looks { sent: true },
    Move::Looks { sent: false },
];

/// What a connection is at, as the moves made on it say.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stood {
    /// For a head, the answer before it one it kept or not.
    Waiting {
        kept: bool,
    },
    Door {
        vouched: bool,
    },
    Body,
    Answer {
        kept: bool,
        ended: bool,
    },
    /// Its last answer is all written, one it kept or not.
    Over {
        kept: bool,
    },
}

/// Where a connection stands: what it is at, whether a request has been
/// handed over that is not yet at its door, whether it is told to give its
/// place up, whether a telling was taken back (its place is owed), whether
/// it has yet to ask and to be as old as its greeting, whether the library
/// is closing it, and whether it has left.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stands {
    at: Stood,
    ahead: bool,
    told: bool,
    owed: bool,
    young: bool,
    closing: bool,
    left: bool,
}

impl Stands {
    /// Whether it waits on its caller where it may give way.
    fn waits(self) -> bool {
        match self.at {
            Stood::Waiting { .. } | Stood::Body => true,
            Stood::Answer { kept, .. } | Stood::Over { kept } => !kept,
            Stood::Door { .. } => false,
        }
    }

    /// Whether nobody vouched for the caller of its answer, not all written.
    fn unkept(self) -> bool {
        matches!(self.at, Stood::Answer { kept: false, .. })
    }

    /// Whether its task looks at its socket: told while it waits, or at an
    /// answer nobody vouched for.
    fn looks(self) -> bool {
        self.waits() && (self.told || self.unkept())
    }
}

impl Move {
    /// Whether it can be made where the connection `stands`: nothing once
    /// it has left. The chooser tells and the library finds nothing
    /// unwritten at any time. The library hands a request over once the one
    /// before it has answered, that answer written or not, and asks it to
    /// its door from then on; a layer and the door act on the request at the
    /// door. The library closes a connection with nothing handed over and no
    /// answer unwritten, and reads no head from then on. The library reads behind an answer, and the task looks where
    /// the connection says it does: each is a move where it changes what
    /// the connection is told, and is held to changing nothing elsewhere
    /// after every move ([`Played::play`]).
    fn may(self, stands: Stands) -> bool {
        let Stands { at, ahead, .. } = stands;
        if stands.left {
            return false;
        }
        match self {
            Move::Told | Move::Written => true,
            Move::Greeted => stands.young,
            Move::Read => stands.unkept() && !stands.told,
            Move::Looks { sent } => stands.looks() && (stands.told || sent),
            Move::Head => {
                let reads = matches!(at, Stood::Waiting { .. } | Stood::Answer { .. });
                !ahead && !stands.closing && reads
            }
            Move::Closes => {
                let written = matches!(at, Stood::Waiting { .. } | Stood::Over { .. });
                !ahead && !stands.closing && written
            }
            Move::Begins => ahead,
            Move::Vouched | Move::Answered => matches!(at, Stood::Door { .. }),
            Move::Body => at == Stood::Door { vouched: false },
            Move::BodyRead => at == Stood::Body,
            Move::Ended => matches!(at, Stood::Answer { .. }),
        }
    }
}

/// A greeting no order of moves outlasts.
const FAR_OFF: Duration = Duration::from_secs(3_600);

/// One connection in the one place, and the moves made on it.
struct Played {
    places: Places,
    open: Arc<Open>,
    marks: bool,
    receives: Option<Receives>,
    stands: Stands,
    /// Since it was first told to give its place up: how many requests have
    /// reached their door.
    since_told: Option<usize>,
}

impl Played {
    fn new(marks: bool, young: bool) -> Self {
        // One in its greeting is so until the move that ends it.
        let greeting = if young { FAR_OFF } else { NO_GREETING };
        let (places, open) = one_greeted(Rules { marks, ..RULES }, greeting);
        let stands = Stands {
            at: Stood::Waiting { kept: false },
            ahead: false,
            told: false,
            owed: false,
            young,
            closing: false,
            left: false,
        };
        Self {
            places,
            open,
            marks,
            receives: None,
            stands,
            since_told: None,
        }
    }

    /// Make `made` on the connection itself and say where it then stands,
    /// holding it to the rules: `said` names the order on a failure.
    fn play(&mut self, made: Move, said: &dyn Fn() -> String) {
        let stands = self.stands;
        let Stands {
            at, ahead, told, ..
        } = stands;
        let open = &self.open;
        let mut due = false;
        self.stands = match made {
            Move::Told => {
                let mut chosen = None;
                assert!(self.places.take(&RULES, NO_GREETING, &mut chosen).is_none());
                // Chosen only while it waits on its caller, never in its
                // greeting, and only where it is not told already: whoever
                // told it is the one it leaves for, unless the telling is
                // taken back.
                let waits = stands.waits() && !stands.young;
                assert_eq!(chosen.is_some(), waits && !told, "{}", said());
                assert_eq!(open.gives_way(), waits, "{}", said());
                let told = told || waits;
                Stands { told, ..stands }
            }
            Move::Greeted => {
                let mut state = open.state();
                let At::Caller { since, .. } = &mut state.at else {
                    panic!("{}", said());
                };
                *since = Instant::now();
                Stands {
                    young: false,
                    ..stands
                }
            }
            Move::Head => {
                // Handed over, it is nowhere yet: the connection is as it
                // was, under the same clock; under the same telling too, but
                // at an answer nobody vouched for, where it is told.
                let until = open.until();
                open.handed();
                assert_eq!(open.until(), until, "{}", said());
                let told = told || stands.unkept();
                Stands {
                    ahead: true,
                    told,
                    ..stands
                }
            }
            Move::Begins => match (open.begins(), at) {
                // Behind an answer not all written it waits, and loses
                // with its connection before any door has begun on it.
                (Poll::Pending, Stood::Answer { .. } | Stood::Over { .. }) => stands,
                // From the wait for a head it is at its door, and whoever
                // told its connection finds another; the place is owed.
                (Poll::Ready(()), Stood::Waiting { .. }) => Stands {
                    at: Stood::Door { vouched: false },
                    ahead: false,
                    told: false,
                    owed: stands.owed || told,
                    young: false,
                    closing: false,
                    left: false,
                },
                (begun, _) => panic!("{}: {begun:?}", said()),
            },
            Move::Vouched => {
                open.vouched();
                let at = Stood::Door { vouched: true };
                Stands { at, ..stands }
            }
            Move::Body => {
                self.receives = Some(open.receives());
                let at = Stood::Body;
                Stands { at, ..stands }
            }
            Move::BodyRead => {
                self.receives = None;
                Stands {
                    at: Stood::Door { vouched: false },
                    ahead: false,
                    told: false,
                    owed: stands.owed || told,
                    young: false,
                    closing: false,
                    left: false,
                }
            }
            Move::Answered => {
                // The answer to one that owes its place says it is the last.
                let kept = at == Stood::Door { vouched: true } || !self.marks;
                assert_eq!(open.answers(), (kept, stands.owed), "{}", said());
                let at = Stood::Answer { kept, ended: false };
                Stands { at, ..stands }
            }
            Move::Ended => {
                open.ended();
                let Stood::Answer { kept, .. } = at else {
                    panic!("{}", said());
                };
                let at = Stood::Answer { kept, ended: true };
                Stands { at, ..stands }
            }
            Move::Written => {
                open.written();
                match at {
                    // One told, before that answer's request or since, waits
                    // for no head: it leaves, or, behind an answer it kept,
                    // is polled once more to close.
                    Stood::Answer { ended: true, kept } if told || stands.owed => {
                        due = kept;
                        Stands {
                            at: Stood::Over { kept },
                            told: !kept,
                            ..stands
                        }
                    }
                    // Any other waits for a head, and one handed over behind
                    // that answer is due.
                    Stood::Answer { ended: true, kept } => {
                        due = ahead;
                        let at = Stood::Waiting { kept };
                        Stands { at, ..stands }
                    }
                    _ => stands,
                }
            }
            Move::Closes => {
                // Behind an answer it kept, told or not, it is that
                // answer's until it has closed; any other gives way as before.
                open.closes();
                let (at, told) = match at {
                    Stood::Waiting { kept: true } => (Stood::Over { kept: true }, false),
                    at => (at, told),
                };
                Stands {
                    at,
                    told,
                    owed: true,
                    closing: true,
                    ..stands
                }
            }
            Move::Read => {
                // Behind an answer nobody vouched for, what is read tells
                // the connection; behind one it keeps, nothing changes.
                open.read();
                let told = told || stands.unkept();
                Stands { told, ..stands }
            }
            Move::Looks { sent } => {
                let left = open.leaves(sent);
                // What is found behind an answer nobody vouched for ends
                // the connection, told or not. At its wait for a head, what
                // its caller had sent came first, and so did a request
                // handed over: the telling is taken back, once for what was
                // sent, and the place is owed. Anywhere else one told leaves,
                // whatever is there.
                let first = ahead || (sent && !stands.owed);
                let leaves = match at {
                    Stood::Answer { .. } => told || sent,
                    Stood::Waiting { .. } => told && !first,
                    Stood::Body | Stood::Door { .. } | Stood::Over { .. } => told,
                };
                assert_eq!(left, leaves, "{}", said());
                let owed = stands.owed || (matches!(at, Stood::Waiting { .. }) && told && !left);
                Stands {
                    told: leaves,
                    owed,
                    left,
                    ..stands
                }
            }
        };
        assert_eq!(open.due(), due, "{}", said());
        let stands = self.stands;
        // One told owes its place: one request more is begun at the most,
        // and once an answer of it is all written it leaves, never to wait
        // for another head.
        if let Some(begun) = &mut self.since_told {
            *begun +=
                usize::from(matches!(made, Move::Begins) && matches!(at, Stood::Waiting { .. }));
            assert!(*begun <= 1, "{}: {begun} begun once told", said());
            if matches!(made, Move::Written) && matches!(at, Stood::Answer { ended: true, .. }) {
                let over = matches!(open.state().at, At::Over { .. });
                assert!(over, "{}: waits again", said());
            }
        }
        if stands.told {
            self.since_told.get_or_insert(0);
        }
        // Behind an answer it keeps, what the library reads changes
        // nothing; behind one nobody vouched for, a look that finds nothing
        // leaves one not told where it is.
        if let Stood::Answer { kept: true, .. } = stands.at {
            open.read();
        }
        if stands.unkept() && !stands.told {
            assert!(!open.leaves(false), "{}", said());
        }
        // It waits on its caller by a clock, and closes by one behind an
        // answer it kept, but for a stranger's body, whose door has its own.
        let clocked = match stands.at {
            Stood::Waiting { .. } | Stood::Answer { .. } => true,
            Stood::Over { kept } => kept,
            Stood::Door { .. } | Stood::Body => false,
        };
        assert_eq!(open.until().is_some(), clocked, "{}", said());
        // Its task looks, and so can leave, only where it waits: never with
        // a request at its door, and never at an answer it keeps.
        assert_eq!(open.looks(), stands.looks(), "{}", said());
        assert_eq!(open.gives_way(), stands.told, "{}", said());
        let state = open.state();
        assert_eq!(state.at.waits().is_some(), stands.waits(), "{}", said());
        assert!(
            !state.told || stands.waits(),
            "{}: told where it keeps",
            said()
        );
        assert_eq!(state.told, stands.told, "{}", said());
        assert_eq!(state.ahead, stands.ahead, "{}", said());
        assert_eq!(state.owed, stands.owed, "{}", said());
    }
}

/// Every order of `long` moves that begins with `order`, each made where
/// it can be: how many.
fn orders_from((marks, young): (bool, bool), order: &mut Vec<Move>, long: usize) -> usize {
    let mut played = Played::new(marks, young);
    for (n, made) in order.iter().enumerate() {
        played.play(*made, &|| {
            format!("{order:?} at {n}, marks {marks}, young {young}")
        });
    }
    let stands = played.stands;
    // An order ends where the connection leaves.
    if order.len() == long || stands.left {
        return 1;
    }
    drop(played);
    let mut orders = 0;
    for next in MOVES.into_iter().filter(|next| next.may(stands)) {
        order.push(next);
        orders += orders_from((marks, young), order, long);
        order.pop();
    }
    orders
}

/// Every order, ten moves long or ended sooner by the connection's leaving,
/// of the telling and of what the library, the layers and a connection's own
/// task do, each where it can be done, a request handed over wherever the
/// library can hand one over (the answer before it written or not), the
/// task's look finding something or nothing, where the layers mark and
/// where none does, a connection in its greeting at first or not:
/// - one in its greeting is not told; its first request ends that, as its
///   age does, and from then on it is as any other;
/// - one told is never one with a request at its door or with an answer it
///   keeps unwritten, and the task looks, and so leaves, only where the
///   connection waits: it never gives way with either;
/// - one that waits when it is told gives way at its look unless a request
///   reaches its door first, or its look at its wait for a head finds what
///   its caller had already sent, or a request handed over: the telling is
///   then taken back, and whoever needs a place tells it or another again.
///   What was sent takes one telling back: the look after the next telling
///   ends the connection, whatever it finds;
/// - one told owes its place: from the first telling on, one request more
///   reaches its door at the most, the answer to it is the last and says so,
///   and once an answer is all written the connection waits for no other
///   head: it leaves at its next look, or, behind an answer it keeps, once
///   the library has closed it;
/// - one the library closes behind an answer it keeps is not told, nor looks,
///   until it has closed, and has a clock for it;
/// - a request reaches its door from the wait for a head alone: behind an
///   answer not all written it is not begun, and its connection is under
///   that answer's clock, its telling as before where somebody vouched for
///   that answer's caller; where nobody did, whatever its caller sends on
///   (handed over, read, or found at its look) tells it, and it leaves;
/// - once that answer is written the request is due, once.
#[test]
fn no_order_of_the_telling_and_a_request_cuts_a_request_at_its_door() {
    let _alone = ONE_AT_A_TIME.blocking_lock();
    // They are walked at once: each is a few seconds of one thread.
    std::thread::scope(|all| {
        for (marks, young, played) in [
            (true, false, 964_584),
            (false, false, 745_743),
            (true, true, 1_299_338),
            (false, true, 1_017_396),
        ] {
            all.spawn(move || {
                let orders = orders_from((marks, young), &mut Vec::new(), 10);
                println!("marks {marks}, young {young}: {orders} orders");
                assert_eq!(orders, played, "marks {marks}, young {young}");
            });
        }
    });
}

/// A connection told while it waits, whose request is read at its next
/// poll: the request is answered, and whoever told it tells another.
#[tokio::test]
async fn a_request_read_after_the_telling_is_answered() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (places, open) = one_taken(RULES);
    let mut told = None;
    assert!(places.take(&RULES, NO_GREETING, &mut told).is_none());
    assert!(told.as_ref().is_some_and(|told| Arc::ptr_eq(told, &open)));
    let mut polls = 0;
    let request = std::future::poll_fn(|cx| {
        polls += 1;
        if polls == 1 {
            open.enters();
        }
        if polls < 3 {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready("answered")
    });
    assert_eq!(
        clocked(&open, |_| false, pin!(request)).await,
        Some("answered")
    );
    // The telling was taken back: nothing at its door is told again, and once
    // that request is answered the place is given with nobody telling.
    assert!(places.take(&RULES, NO_GREETING, &mut told).is_none());
    assert!(told.is_none(), "a request at its door was told");
    answered(&open);
    assert!(open.gives_way() && open.leaves(true));
}

/// One told that asks nothing gives its place up at once.
#[tokio::test]
async fn one_told_that_asks_nothing_gives_way() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (places, open) = one_taken(RULES);
    let mut told = None;
    let asks_nothing = pin!(std::future::pending::<()>());
    let (gave, ()) = tokio::join!(clocked(&open, |_| false, asks_nothing), async {
        assert!(places.take(&RULES, NO_GREETING, &mut told).is_none());
    });
    assert_eq!(gave, None);
    // Whoever told it waits for that place, and tells nobody else.
    let before = told.clone();
    assert!(places.take(&RULES, NO_GREETING, &mut told).is_none());
    assert!(Arc::ptr_eq(&told.unwrap(), &before.unwrap()));
}

/// One told looks once at its socket before it leaves, without waiting. A
/// request its caller had already sent, which the runtime has not read nor
/// been told of, came first: the connection stays and the telling is taken
/// back. With nothing there it leaves.
#[cfg(unix)]
#[tokio::test]
async fn one_told_looks_at_its_socket_before_it_leaves() {
    let _alone = ONE_AT_A_TIME.lock().await;
    for sent in [true, false] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut caller = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let socket = Socket(Arc::new(Mutex::new(stream)));
        let (places, open) = one_taken(RULES);
        assert!(places.take(&RULES, NO_GREETING, &mut None).is_none() && open.gives_way());
        if sent {
            // Sent and arrived, with no turn of the runtime since: the
            // kernel alone holds it.
            std::io::Write::write_all(&mut caller, ASK).unwrap();
            let by = std::time::Instant::now() + Duration::from_secs(5);
            while !super::unread(&socket.stream()) {
                assert!(std::time::Instant::now() < by, "nothing arrived");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let reads_nothing = pin!(std::future::pending::<()>());
        let mut waits = pin!(clocked(&open, |cx| socket.holds(cx), reads_nothing));
        let once = std::future::poll_fn(|cx| Poll::Ready(waits.as_mut().poll(cx))).await;
        assert_eq!(once.is_pending(), sent, "sent {sent}: {once:?}");
        assert_eq!(open.gives_way(), !sent, "sent {sent}");
    }
}

/// Of two that wait on their callers, the one that has waited longest is
/// told, and stays once for what its caller had sent. Whoever needs a place
/// tells it again, and it leaves whatever is there: nobody stays by sending
/// on, and nobody that waited less is told in its stead.
#[tokio::test]
async fn one_told_again_in_the_same_wait_leaves() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let places = Places::new(2, true);
    let longest = places.take(&RULES, NO_GREETING, &mut None).unwrap();
    let other = places.take(&RULES, NO_GREETING, &mut None).unwrap();
    let mut told = None;
    for leaves in [false, true] {
        assert!(places.take(&RULES, NO_GREETING, &mut told).is_none());
        assert!(told.as_ref().is_some_and(|t| Arc::ptr_eq(t, &longest)));
        assert_eq!(longest.leaves(true), leaves);
        assert!(!other.gives_way());
    }
    // Leaving, it is the one whoever told it waits for.
    assert!(places.take(&RULES, NO_GREETING, &mut told).is_none());
    assert!(Arc::ptr_eq(&told.unwrap(), &longest) && !other.gives_way());
}

/// A connection the library is closing has read its last: told, it leaves,
/// whatever its caller sends.
#[tokio::test]
async fn one_being_closed_leaves_once_told() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (places, open) = one_taken(RULES);
    let io = tokio::io::join(tokio::io::empty(), tokio::io::sink());
    let mut taken = Taken {
        io,
        open: open.clone(),
    };
    taken.shutdown().await.unwrap();
    assert!(!open.gives_way(), "nobody needs its place");
    assert!(places.take(&RULES, NO_GREETING, &mut None).is_none());
    assert!(open.leaves(true));
}

/// `router` served with `most` places, which give way.
pub(crate) async fn served(router: Router, most: usize, rules: Rules) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    served_on(listener, router, most, rules)
}

/// [`served`], on `listener`.
fn served_on(
    listener: TcpListener,
    router: Router,
    most: usize,
    rules: Rules,
) -> std::net::SocketAddr {
    served_in(listener, router, Arc::new(Places::new(most, true)), rules)
}

/// `router` served on `listener` in `places`, which the scene keeps to see
/// how many are taken.
fn served_in(
    listener: TcpListener,
    router: Router,
    places: Arc<Places>,
    rules: Rules,
) -> std::net::SocketAddr {
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        serve(
            listener,
            router,
            (rules, &places),
            None,
            std::future::pending(),
        )
        .await;
    });
    addr
}

pub(crate) const ASK: &[u8] = b"GET / HTTP/1.1\r\nhost: localhost\r\n\r\n";
/// The same, of a caller somebody vouched for ([`doors`]).
pub(crate) const ASK_VOUCHED: &[u8] = b"GET / HTTP/1.1\r\nhost: localhost\r\nvouched: yes\r\n\r\n";

/// The next answer on `stream`, whole, or `None` where it was closed first.
pub(crate) async fn answer(stream: &mut (impl AsyncReadExt + Unpin)) -> Option<String> {
    let mut read = Vec::new();
    while !read.ends_with(b"answered") {
        if stream.read_buf(&mut read).await.ok()? == 0 {
            return None;
        }
    }
    String::from_utf8(read).ok()
}

/// A kept connection is told to give way as its next request comes, over
/// and over, on a runtime of several threads: every request sent before the
/// telling is answered, and no door that began an answer was cut.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_sent_before_the_telling_is_always_answered() {
    let _alone = ONE_AT_A_TIME.lock().await;
    const SERVERS: usize = 8;
    const TIMES: usize = 60;
    let begun = Arc::new(AtomicUsize::new(0));
    let mut running = JoinSet::new();
    for _ in 0..SERVERS {
        let begun = begun.clone();
        let door = get(move || async move {
            begun.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(2)).await;
            "answered"
        });
        // No layer of this router marks its callers: every answer is kept.
        let rules = Rules {
            marks: false,
            ..RULES
        };
        let addr = served(Router::new().route("/", door), 1, rules).await;
        running.spawn(async move {
            for time in 0..TIMES {
                let mut kept = TcpStream::connect(addr).await.unwrap();
                kept.write_all(ASK).await.unwrap();
                assert!(answer(&mut kept).await.is_some(), "{time}: the first");
                // Its next request is on its way before anybody needs its place.
                kept.write_all(ASK).await.unwrap();
                let mut new = TcpStream::connect(addr).await.unwrap();
                new.write_all(ASK).await.unwrap();
                let next = answer(&mut kept).await;
                assert!(next.is_some(), "{time}: a request at its door was cut");
                // The kept one, idle again, gives way to the new one.
                assert!(answer(&mut new).await.is_some(), "{time}: the new caller");
            }
        });
    }
    while let Some(played) = running.join_next().await {
        played.unwrap();
    }
    assert_eq!(begun.load(Ordering::SeqCst), SERVERS * TIMES * 3);
}

/// A long answer's length.
pub(super) const LONG: usize = 8 * 1024 * 1024;
/// What `/repeats` answers in one line of its head: past what the head of an
/// answer nobody vouched for may be.
const REPEATED: usize = ANSWER_HEAD_MAX + 1_000;
const ASK_LONG: &[u8] = b"GET /long HTTP/1.1\r\nhost: localhost\r\n\r\n";
pub(super) const ASK_LONG_VOUCHED: &[u8] =
    b"GET /long HTTP/1.1\r\nhost: localhost\r\nvouched: yes\r\n\r\n";

/// A router with a short answer and a long one, and the layer that knows:
/// somebody vouched for a caller that sends `vouched`.
pub(crate) fn doors() -> Router {
    let knows = |request: axum::extract::Request, next: axum::middleware::Next| async move {
        if request.headers().contains_key("vouched") {
            request.extensions().get::<Arc<Open>>().unwrap().vouched();
        }
        next.run(request).await
    };
    Router::new()
        .route("/", get(|| async { "answered" }))
        .route("/long", get(|| async { vec![b'x'; LONG] }))
        .route(
            "/repeats",
            get(|| async { ([("repeated", "a".repeat(REPEATED))], "answered") }),
        )
        .route(
            "/unended",
            get(|| async { axum::body::Body::new(Unended(false)) }),
        )
        .layer(axum::middleware::from_fn(knows))
}

/// An answer's first words and then no more of it: not all written for as
/// long as its connection lives, whatever its caller takes.
struct Unended(bool);

impl hyper::body::Body for Unended {
    type Data = axum::body::Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if std::mem::replace(&mut self.0, true) {
            return Poll::Pending;
        }
        let begun = axum::body::Bytes::from_static(b"begun");
        Poll::Ready(Some(Ok(Frame::data(begun))))
    }
}

/// The head of an answer to a caller nobody vouched for is one the library
/// writes in the room it begins with: a longer one is not written, 431 is in
/// its place and the connection is closed. A caller somebody vouched for is
/// answered as its door answers, and so is every caller where no layer
/// marks.
#[tokio::test]
async fn an_answer_nobody_vouched_for_keeps_to_the_room_first_written_in() {
    let _alone = ONE_AT_A_TIME.lock().await;
    for (marks, vouched, whole) in [
        (true, false, false),
        (true, true, true),
        (false, false, true),
    ] {
        let addr = served(doors(), 2, Rules { marks, ..RULES }).await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let says = if vouched { "vouched: yes\r\n" } else { "" };
        let ask = format!("GET /repeats HTTP/1.1\r\nhost: localhost\r\n{says}\r\n");
        stream.write_all(ask.as_bytes()).await.unwrap();
        // Until its door's words, or the connection's end.
        let mut read = Vec::new();
        while !read.ends_with(b"answered") && stream.read_buf(&mut read).await.unwrap() > 0 {}
        let read = String::from_utf8(read).unwrap();
        let said = format!("marks {marks}, vouched {vouched}: {} bytes", read.len());
        if whole {
            assert!(read.starts_with("HTTP/1.1 200 "), "{said}");
            assert!(read.len() > REPEATED, "{said}");
        } else {
            assert!(read.starts_with("HTTP/1.1 431 "), "{said}");
            assert!(read.len() < 512, "{said}");
        }
    }
}

/// A long answer to a caller somebody vouched for, taken slowly while a
/// thousand callers nobody vouched for come for the two places and stay:
/// each of them is answered, each in the place of the one before it, and the
/// long answer is received whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_to_a_vouched_for_caller_is_written_whoever_comes() {
    let _alone = ONE_AT_A_TIME.lock().await;
    const STRANGERS: usize = 1_000;
    let addr = served(doors(), 2, RULES).await;
    let came = Arc::new(AtomicUsize::new(0));
    let mut slowly = TcpStream::connect(addr).await.unwrap();
    slowly.write_all(ASK_LONG_VOUCHED).await.unwrap();
    let seen = came.clone();
    let taking = tokio::spawn(async move {
        let (mut read, mut whole, mut part) = (0, usize::MAX, vec![0; 64 * 1024]);
        loop {
            // The last of it is taken only once every stranger has come.
            let most = if seen.load(Ordering::SeqCst) < STRANGERS {
                part.len().min(LONG / 2 - read.min(LONG / 2))
            } else {
                part.len()
            };
            if most > 0 {
                match slowly.read(&mut part[..most]).await {
                    Ok(0) | Err(_) => return (read, whole),
                    Ok(n) => {
                        // Its head comes with the first of it.
                        if read == 0 {
                            whole = n - body_of(&part[..n]).unwrap() + LONG;
                        }
                        read += n;
                    }
                }
            }
            if read >= whole {
                return (read, whole);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let mut staying = std::collections::VecDeque::new();
    for n in 0..STRANGERS {
        let mut stranger = TcpStream::connect(addr).await.unwrap();
        stranger.write_all(ASK).await.unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), answer(&mut stranger));
        assert!(answer.await.ok().flatten().is_some(), "stranger {n}");
        // It stays, asking nothing more: the next takes its place.
        staying.push_back(stranger);
        if staying.len() > 8 {
            staying.pop_front();
        }
        came.fetch_add(1, Ordering::SeqCst);
    }
    let (read, whole) = taking.await.unwrap();
    assert_eq!(read, whole, "the answer was cut");
}

/// The unwritten answer of a caller nobody vouched for gives way as one that
/// asks nothing does; where no layer marks, every answer is kept to its end
/// or its clock's.
#[tokio::test]
async fn an_unwritten_answer_nobody_vouched_for_gives_way() {
    let _alone = ONE_AT_A_TIME.lock().await;
    for marks in [true, false] {
        let rules = Rules {
            idle: Duration::from_secs(2),
            marks,
            ..RULES
        };
        let addr = served(doors(), 1, rules).await;
        let began = std::time::Instant::now();
        // Its answer is longer than is written at once, and it takes none.
        let mut stalled = TcpStream::connect(addr).await.unwrap();
        stalled.write_all(ASK_LONG).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut new = TcpStream::connect(addr).await.unwrap();
        new.write_all(ASK).await.unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(10), answer(&mut new));
        assert!(answer.await.ok().flatten().is_some(), "marks {marks}");
        // Kept, the place came free at the answer's clock and no sooner.
        assert_eq!(began.elapsed() < rules.idle, marks, "{:?}", began.elapsed());
        drop(stalled);
    }
}

/// A router whose doors answer without reading what their caller sends:
/// `/refused` with words, `/nothing` with none, `/turn` with the number of
/// the request and `/turn/long` with that and more than is written at once.
/// `began` counts the requests that reached a door.
pub(super) fn unread(began: &Arc<AtomicUsize>) -> Router {
    let turn = |began: &Arc<AtomicUsize>, more: usize| {
        let began = began.clone();
        axum::routing::post(move || async move {
            let turn = began.fetch_add(1, Ordering::SeqCst) + 1;
            format!("#{turn}answered{}", "x".repeat(more))
        })
    };
    let counted = began.clone();
    let counts = move |request: axum::extract::Request, next: axum::middleware::Next| {
        counted.fetch_add(1, Ordering::SeqCst);
        next.run(request)
    };
    let refused = || async { (axum::http::StatusCode::UNAUTHORIZED, "refused") };
    let nothing = || async { axum::http::StatusCode::NO_CONTENT };
    Router::new()
        .route("/refused", axum::routing::post(refused))
        .route("/nothing", axum::routing::post(nothing))
        .layer(axum::middleware::from_fn(counts))
        .route("/", get(|| async { "answered" }))
        .route("/turn", turn(began, 0))
        .route("/turn/long", turn(began, 20_000))
}

/// How a request's body reaches a door that does not read it.
#[derive(Clone, Copy, Debug)]
pub(super) enum Unread {
    /// A byte, read by the server before the door answers.
    Byte,
    /// A byte the caller says it will send once told to: unread when the
    /// door answers.
    Expected,
    /// More than the server reads at once: the rest unread when the door
    /// answers.
    Long,
}

pub(super) const UNREAD: [Unread; 3] = [Unread::Byte, Unread::Expected, Unread::Long];

/// A request to `path` with a body its door does not read.
pub(super) fn unread_ask(path: &str, body: Unread) -> Vec<u8> {
    let (expect, length) = match body {
        Unread::Byte => ("", 1),
        Unread::Expected => ("expect: 100-continue\r\n", 1),
        Unread::Long => ("", 12_000),
    };
    let head = format!("POST {path} HTTP/1.1\r\nhost: localhost\r\n{expect}content-length: ");
    format!("{head}{length}\r\n\r\n{}", "x".repeat(length)).into_bytes()
}

/// What a socket of these scenes holds unread or unsent, on either side:
/// a caller that takes nothing is felt after a few hundred answers.
const HELD_BY_A_SOCKET: u32 = 16 * 1024;

pub(crate) fn small_buffered() -> tokio::net::TcpSocket {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(HELD_BY_A_SOCKET).unwrap();
    socket.set_send_buffer_size(HELD_BY_A_SOCKET).unwrap();
    socket
}

/// A listener whose connections' sockets hold [`HELD_BY_A_SOCKET`] too: a
/// connection's socket holds what its listener's does.
pub(crate) fn small_listener() -> TcpListener {
    let socket = small_buffered();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    socket.listen(64).unwrap()
}

/// `router` served under `rules` with one place, which gives way, on a
/// [`small_listener`].
pub(crate) fn one_small_place(router: Router, rules: Rules) -> std::net::SocketAddr {
    served_on(small_listener(), router, 1, rules)
}

/// The most sent ahead on one connection: far more than the sockets of both
/// sides hold unread.
const MOST_AHEAD: usize = 4 * 1024 * 1024;

/// A connection to `addr` on which `request` is sent over and over and no
/// answer taken, until the server reads no more of it or [`MOST_AHEAD`]
/// bytes have gone: the connection, and what was sent where the server read
/// it all.
pub(crate) async fn sends_ahead(
    addr: std::net::SocketAddr,
    request: &[u8],
) -> (TcpStream, Option<usize>) {
    let mut stream = small_buffered().connect(addr).await.unwrap();
    let block = request.repeat(16);
    let mut sent = 0;
    while sent < MOST_AHEAD {
        let wrote = tokio::time::timeout(Duration::from_millis(300), stream.write_all(&block));
        if !matches!(wrote.await, Ok(Ok(()))) {
            return (stream, None);
        }
        sent += block.len();
    }
    (stream, Some(sent))
}

/// Whether a new caller of `addr` is answered `within`, and how long it
/// waited.
async fn a_new_caller_is_answered(
    addr: std::net::SocketAddr,
    within: Duration,
) -> (bool, Duration) {
    let asked = std::time::Instant::now();
    let mut new = TcpStream::connect(addr).await.unwrap();
    new.write_all(ASK).await.unwrap();
    let answered = tokio::time::timeout(within, answer(&mut new)).await;
    (answered.ok().flatten().is_some(), asked.elapsed())
}

/// A caller that sends its requests ahead and takes no answer: none of
/// them is begun while the answer before it is unwritten, so the server
/// reads no more of it than its buffers hold, and its connection waits on
/// its caller as any other does: it gives its place to a new caller at
/// once where nobody vouched for it, and at its answer's clock where no
/// layer marks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_sent_ahead_is_begun_once_the_answer_before_it_is_written() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let mut wrong = Vec::new();
    let each = UNREAD.into_iter().flat_map(|body| {
        ["/refused", "/nothing"]
            .into_iter()
            .flat_map(move |path| [true, false].map(|marks| (body, path, marks)))
    });
    for (body, path, marks) in each {
        let said = format!("{path}, {body:?}, marks {marks}");
        let began = Arc::new(AtomicUsize::new(0));
        let rules = Rules {
            idle: Duration::from_secs(1),
            marks,
            ..RULES
        };
        let addr = one_small_place(unread(&began), rules);
        let (taking_nothing, read_whole) = sends_ahead(addr, &unread_ask(path, body)).await;
        let began = began.load(Ordering::SeqCst);
        if let Some(sent) = read_whole {
            wrong.push(format!(
                "{said}: all {sent} bytes read and {began} requests begun with no answer taken"
            ));
        }
        let within = Duration::from_secs(1) + if marks { Duration::ZERO } else { rules.idle };
        let (answered, waited) = a_new_caller_is_answered(addr, within).await;
        if !answered {
            wrong.push(format!(
                "{said}: a new caller was not answered within {within:?}, {began} requests begun"
            ));
        }
        if began == 0 {
            wrong.push(format!("{said}: none of its requests was begun"));
        }
        println!("{said}: {began} requests begun, the new caller waited {waited:?}");
        drop(taking_nothing);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The answers on `taking`, each in its turn, until `most` have come, the
/// connection ends or nothing comes for `quiet`: how many.
async fn turns_taken(
    taking: &mut (impl AsyncReadExt + Unpin),
    most: usize,
    quiet: Duration,
) -> usize {
    let (mut read, mut turns, mut part) = (Vec::new(), 0, vec![0; 64 * 1024]);
    while turns < most {
        let n = match tokio::time::timeout(quiet, taking.read(&mut part)).await {
            Ok(Ok(n)) if n > 0 => n,
            _ => break,
        };
        read.extend_from_slice(&part[..n]);
        // Each whole answer read so far.
        while let Some(end) = find(&read, b"answered") {
            let start = read[..end].iter().rposition(|b| *b == b'#').unwrap();
            turns += 1;
            assert_eq!(&read[start + 1..end], turns.to_string().as_bytes());
            read.drain(..end + b"answered".len());
        }
    }
    turns
}

/// How much has come of the body of the one answer in `read`, or `None`
/// where its head has not.
pub(super) fn body_of(read: &[u8]) -> Option<usize> {
    Some(read.len() - find(read, b"\r\n\r\n")? - 4)
}

/// Where `what` first is in `read`.
fn find(read: &[u8], what: &[u8]) -> Option<usize> {
    read.windows(what.len()).position(|part| part == what)
}

/// `router`, each of its callers said to its connection as one somebody
/// vouched for.
pub(super) fn vouched_for(router: Router) -> Router {
    let vouches = |request: axum::extract::Request, next: axum::middleware::Next| {
        request.extensions().get::<Arc<Open>>().unwrap().vouched();
        next.run(request)
    };
    router.layer(axum::middleware::from_fn(vouches))
}

/// How many requests the turn scenes send ahead on a connection.
const AHEAD: usize = 1_000;

/// [`AHEAD`] requests sent ahead on one connection to `router`'s one small
/// place under `rules`, every `long_every`th answered at length, the answers
/// taken late, by when the server has written all it can: how many came,
/// each in its turn, and how many requests reached a door.
async fn turns_sent_ahead(
    router: fn(Router) -> Router,
    rules: Rules,
    body: Unread,
    long_every: usize,
) -> (usize, usize) {
    let began = Arc::new(AtomicUsize::new(0));
    let addr = one_small_place(router(unread(&began)), rules);
    let stream = small_buffered().connect(addr).await.unwrap();
    let (mut taking, mut sending) = stream.into_split();
    let sent = tokio::spawn(async move {
        for turn in 1..=AHEAD {
            let path = if turn % long_every == 0 {
                "/turn/long"
            } else {
                "/turn"
            };
            if sending.write_all(&unread_ask(path, body)).await.is_err() {
                break;
            }
        }
        sending
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let turns = turns_taken(&mut taking, AHEAD, Duration::from_secs(3)).await;
    sent.abort();
    (turns, began.load(Ordering::SeqCst))
}

/// A caller somebody vouched for that sends its requests ahead and takes
/// its answers, however late, is answered each in its turn: whether the
/// server had read what a door left unread or not, and whether an answer is
/// written at once or not; and so is every caller where no layer marks.
/// (Where a door leaves unread more than the server reads at once, the
/// connection is closed after that answer, and nothing is sent ahead on it.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_sent_ahead_are_answered_in_turn_as_their_caller_takes_them() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let mut wrong = Vec::new();
    let each = [Unread::Byte, Unread::Expected]
        .into_iter()
        .flat_map(|body| {
            [(usize::MAX, true), (usize::MAX, false), (7, true)].map(|(l, m)| (body, l, m))
        });
    for (body, long_every, marks) in each {
        let router = if marks { vouched_for } else { |router| router };
        let rules = Rules { marks, ..RULES };
        let (turns, began) = turns_sent_ahead(router, rules, body, long_every).await;
        println!("{body:?}, every {long_every} long, marks {marks}: {turns} answered");
        if turns != AHEAD {
            wrong.push(format!(
                "{body:?}, every {long_every} long, marks {marks}: {turns} of {AHEAD} answered, \
                 {began} begun"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// How long until every place of `places` is free, or `None` where one is
/// still taken `within`. A connection's end is read here, on the server's
/// own side: a caller with bytes still unsent may learn of it only by its
/// own kernel's clock, seconds later.
pub(crate) async fn all_free_within(places: &Places, within: Duration) -> Option<Duration> {
    let since = std::time::Instant::now();
    while !places.open().is_empty() {
        if since.elapsed() > within {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    Some(since.elapsed())
}

/// A caller nobody vouched for that sends its requests ahead and takes no
/// answer is ended where an answer of its cannot be written and more of its
/// own is behind it, with nobody asking for its place: whether the server had
/// read what a door left unread or not. Nothing it sent behind that answer
/// reaches a door, and what it was answered before then came each in its turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_sent_on_behind_an_answer_nobody_vouched_for_is_not_begun() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let mut wrong = Vec::new();
    for body in UNREAD {
        let began = Arc::new(AtomicUsize::new(0));
        let places = Arc::new(Places::new(1, true));
        let addr = served_in(small_listener(), unread(&began), places.clone(), RULES);
        let (mut sent_on, read_whole) = sends_ahead(addr, &unread_ask("/turn", body)).await;
        let freed = all_free_within(&places, Duration::from_secs(1)).await;
        let turns = turns_taken(&mut sent_on, usize::MAX, Duration::from_secs(1)).await;
        let began = began.load(Ordering::SeqCst);
        println!("{body:?}: {began} begun, {turns} answers taken, its place free in {freed:?}");
        if read_whole.is_some() {
            wrong.push(format!("{body:?}: all it sent was read, {began} begun"));
        }
        if turns == 0 || turns > began {
            wrong.push(format!("{body:?}: {turns} answers of {began} begun"));
        }
        if freed.is_none() {
            wrong.push(format!(
                "{body:?}: still open with nobody asking for its place"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Whether `stream` is ended by its server `within`, as its caller sees it:
/// its end, or a reset.
async fn ended_within(stream: &mut TcpStream, within: Duration) -> bool {
    let to_its_end = async {
        let mut part = vec![0; 64 * 1024];
        while matches!(stream.read(&mut part).await, Ok(1..)) {}
    };
    tokio::time::timeout(within, to_its_end).await.is_ok()
}

/// What a caller sends on behind an answer it has not all taken.
#[derive(Clone, Copy, Debug)]
enum SentOn {
    Request,
    HalfAHead,
    Byte,
    /// More than a kernel holds unread for one connection, where the bound
    /// on all of them leaves that much to each.
    Flood,
}

const SENT_ON: [SentOn; 4] = [
    SentOn::Request,
    SentOn::HalfAHead,
    SentOn::Byte,
    SentOn::Flood,
];

/// The most the callers of one scene send on behind answers they have not
/// taken, all of them together. What a server does not read of it waits in
/// the kernel's buffers, which are every program's on the machine: a scene
/// is held to this before its first byte is sent.
const MOST_SENT_ON: usize = 64_000_000;
/// The most one of them sends on: more than the kernel of a Mac holds unread
/// for one loopback connection (about 470,000 bytes).
const FLOOD: usize = 500_000;

/// What became of the callers of one scene.
#[derive(Debug)]
struct SentOnScene {
    /// How long after they sent on every place was free, with nobody asking
    /// for one: `None` where one was still taken a second later.
    freed: Option<Duration>,
    /// How many of them saw their own connection ended within a second.
    ended: usize,
    /// What was taken from them all, of what they sent on.
    accepted: usize,
    /// The longest a caller somebody vouched for waited for its answer.
    waited: Duration,
}

/// A caller somebody vouched for asks on a new connection: how long its
/// answer took, or `None` where none came within a second.
async fn a_vouched_for_caller_asks(addr: std::net::SocketAddr) -> Option<Duration> {
    let asked = std::time::Instant::now();
    let answered = async {
        let mut new = TcpStream::connect(addr).await.ok()?;
        new.write_all(ASK_VOUCHED).await.ok()?;
        answer(&mut new).await
    };
    let answered = tokio::time::timeout(Duration::from_secs(1), answered).await;
    answered.ok().flatten().map(|_| asked.elapsed())
}

/// A caller that has asked for [`Unended`], `says` a line of its head and
/// `more` sent with it, once the answer has begun.
async fn asks_unended(addr: std::net::SocketAddr, says: &str, more: &str) -> TcpStream {
    let mut caller = TcpStream::connect(addr).await.unwrap();
    let asks = format!("GET /unended HTTP/1.1\r\nhost: localhost\r\n{says}\r\n{more}");
    caller.write_all(asks.as_bytes()).await.unwrap();
    let mut read = Vec::new();
    while !read.ends_with(b"begun\r\n") {
        assert!(caller.read_buf(&mut read).await.unwrap() > 0, "no answer");
    }
    caller
}

/// `places` places, each taken by a caller nobody vouched for whose answer
/// is not all written, `leftover` where a byte more came with its request;
/// then each sends `sent` on behind that answer, all of them at once.
async fn sent_on_behind_answers_not_taken(
    places: usize,
    sent: SentOn,
    leftover: bool,
) -> SentOnScene {
    let flood = FLOOD.min(MOST_SENT_ON / places);
    let taken = Arc::new(Places::new(places, true));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = served_in(listener, doors(), taken.clone(), RULES);
    let mut callers = Vec::new();
    for _ in 0..places {
        callers.push(asks_unended(addr, "", if leftover { "G" } else { "" }).await);
    }
    // Every place is taken, and one somebody vouched for still has one: it
    // is given the place of the caller that has waited longest.
    let before = a_vouched_for_caller_asks(addr).await;
    let mut waited = before.expect("before any sent on");
    assert!(places * flood <= MOST_SENT_ON, "{places} x {flood}");
    let mut sending = JoinSet::new();
    for mut caller in callers {
        sending.spawn(async move {
            let on: &[u8] = match sent {
                SentOn::Request => ASK,
                SentOn::HalfAHead => &ASK[..ASK.len() / 2],
                SentOn::Byte => b"G",
                SentOn::Flood => &vec![b'x'; flood],
            };
            let mut accepted = 0;
            for part in on.chunks(64 * 1024) {
                let wrote = tokio::time::timeout(Duration::from_millis(300), caller.write(part));
                match wrote.await {
                    Ok(Ok(n)) if n == part.len() => accepted += n,
                    Ok(Ok(n)) => return (accepted + n, caller),
                    _ => return (accepted, caller),
                }
            }
            (accepted, caller)
        });
    }
    let mut sent_on = Vec::new();
    while let Some(caller) = sending.join_next().await {
        sent_on.push(caller.unwrap());
    }
    let freed = all_free_within(&taken, Duration::from_secs(1)).await;
    let after = a_vouched_for_caller_asks(addr).await;
    waited = waited.max(after.expect("once they sent on"));
    let (mut ended, mut accepted) = (0, 0);
    let by = tokio::time::Instant::now() + Duration::from_secs(1);
    for (took, mut caller) in sent_on {
        accepted += took;
        let left = by.saturating_duration_since(tokio::time::Instant::now());
        ended += usize::from(ended_within(&mut caller, left).await);
    }
    SentOnScene {
        freed,
        ended,
        accepted,
        waited,
    }
}

/// The places a scene of callers that send on is played at.
const SENT_ON_AT: [usize; 1] = [16];

/// Whatever a caller nobody vouched for sends on behind an answer it has not
/// all taken ends its connection, with nobody asking for its place: a whole
/// request, half a head, one byte, or more than a kernel holds unread;
/// whether the library reads it or it waits at the socket (the library reads
/// no further where a byte more came with the request). Every place is free
/// within a second of what they sent; every place taken that way, one
/// somebody vouched for is answered within a second throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_is_sent_on_behind_an_answer_nobody_vouched_for_ends_its_connection() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let mut wrong = Vec::new();
    for places in SENT_ON_AT {
        for (sent, leftover) in SENT_ON.into_iter().flat_map(|s| [(s, false), (s, true)]) {
            let scene = sent_on_behind_answers_not_taken(places, sent, leftover).await;
            println!("{places} places, {sent:?}, leftover {leftover}: {scene:?}");
            // No more was taken than the scene's bound, and no caller
            // somebody vouched for waited a second. What they saw of their own
            // connections' end is said, not judged: it is their kernel's.
            let bounded = scene.accepted <= MOST_SENT_ON && scene.waited.as_secs() < 1;
            if scene.freed.is_none() || scene.ended > places || !bounded {
                wrong.push(format!(
                    "{places} places, {sent:?}, leftover {leftover}: {scene:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What a caller somebody vouched for sends on behind its answer waits for
/// that answer, as before, and so does any caller's where no layer marks:
/// its connection is not ended for it.
#[tokio::test]
async fn what_is_sent_on_behind_a_kept_answer_waits_for_it() {
    let _alone = ONE_AT_A_TIME.lock().await;
    for (marks, says) in [(true, "vouched: yes\r\n"), (false, "")] {
        let places = Arc::new(Places::new(1, true));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rules = Rules { marks, ..RULES };
        let addr = served_in(listener, doors(), places.clone(), rules);
        let mut caller = asks_unended(addr, says, "").await;
        let on = [ASK, &vec![b'x'; 64 * 1024]].concat();
        caller.write_all(&on).await.unwrap();
        let freed = all_free_within(&places, Duration::from_millis(500)).await;
        assert_eq!(freed, None, "marks {marks}: ended for what it sent on");
    }
}

/// A caller that sent its requests ahead, took what it was given and left:
/// its connection ends, and its place is free with nobody asking for it
/// (every answer kept, and a clock far off).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_whose_caller_has_left_is_ended_whatever_it_sent_ahead() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let mut wrong = Vec::new();
    for body in UNREAD {
        let began = Arc::new(AtomicUsize::new(0));
        let rules = Rules {
            marks: false,
            ..RULES
        };
        let addr = one_small_place(unread(&began), rules);
        let (mut gone, _) = sends_ahead(addr, &unread_ask("/turn", body)).await;
        let taken = turns_taken(&mut gone, usize::MAX, Duration::from_millis(300)).await;
        drop(gone);
        let (answered, waited) = a_new_caller_is_answered(addr, Duration::from_secs(2)).await;
        let began = began.load(Ordering::SeqCst);
        println!("{body:?}: {taken} answers taken of {began}, then gone: waited {waited:?}");
        if !answered {
            wrong.push(format!(
                "{body:?}: its caller gone, {taken} answers taken of {began}: its place was \
                 still taken after {waited:?}"
            ));
        }
        if taken == 0 {
            wrong.push(format!("{body:?}: it was given no answer to take"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A caller nobody vouched for that keeps asking: its next request is sent
/// as soon as its last is answered, one at a time, on a connection it opens
/// again whenever that one is closed. `opened` counts them. It ends its own
/// side at once, so that no port of this machine waits on it.
async fn keeps_asking(addr: std::net::SocketAddr, opened: Arc<AtomicUsize>) {
    loop {
        let Ok(mut stream) = TcpStream::connect(addr).await else {
            tokio::time::sleep(Duration::from_millis(5)).await;
            continue;
        };
        opened.fetch_add(1, Ordering::Relaxed);
        stream.set_zero_linger().unwrap();
        while stream.write_all(ASK).await.is_ok() && answer(&mut stream).await.is_some() {}
    }
}

/// One attempt of a caller somebody vouched for, on a new connection: its
/// whole answer, `Ok(None)` where the connection closed with no byte of one,
/// or what is wrong with what came.
async fn one_attempt(addr: std::net::SocketAddr) -> Result<Option<()>, String> {
    let connected = TcpStream::connect(addr).await;
    let mut new = connected.map_err(|e| format!("not connected: {e}"))?;
    // A write that fails finds the connection closed: what came is read.
    let _ = new.write_all(ASK_VOUCHED).await;
    let mut read = Vec::new();
    while !read.ends_with(b"answered") {
        if !matches!(new.read_buf(&mut read).await, Ok(1..)) {
            break;
        }
    }
    let text = String::from_utf8_lossy(&read);
    match text.split_once("\r\n\r\n") {
        _ if read.is_empty() => Ok(None),
        Some((head, "answered")) if head.starts_with("HTTP/1.1 200 ") => Ok(Some(())),
        _ => Err(format!("not a whole answer: {text:?}")),
    }
}

/// A caller somebody vouched for asks, and asks again on a new connection
/// where its own closed with no byte of an answer, as any caller may: how
/// long after its first attempt its whole answer came, a second at the most.
/// `attempts` counts them.
async fn asks_until_answered(
    addr: std::net::SocketAddr,
    attempts: &AtomicUsize,
) -> Result<Duration, String> {
    let asked = std::time::Instant::now();
    let answered = async {
        loop {
            attempts.fetch_add(1, Ordering::Relaxed);
            if one_attempt(addr).await?.is_some() {
                return Ok(asked.elapsed());
            }
        }
    };
    let answered = tokio::time::timeout(Duration::from_secs(1), answered).await;
    answered.unwrap_or_else(|_| Err("not answered within a second".into()))
}

/// More callers that keep asking than there are places: a caller somebody
/// vouched for, on a new connection each time, is answered whole within a
/// second of its first attempt. A connection that closes before its request
/// has come gives no answer, and it asks again inside that second; it is not
/// closed so as a habit: three attempts for two asks at the most, over them
/// all. (One request and one short answer of each are outstanding at the most.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callers_that_keep_asking_keep_no_vouched_for_caller_out() {
    let _alone = ONE_AT_A_TIME.lock().await;
    const PLACES: usize = 16;
    const ASKING: usize = 40;
    const ASKS: usize = 20;
    let opened = Arc::new(AtomicUsize::new(0));
    let addr = served(doors(), PLACES, RULES).await;
    let mut asking = JoinSet::new();
    for _ in 0..ASKING {
        asking.spawn(keeps_asking(addr, opened.clone()));
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let attempts = AtomicUsize::new(0);
    let mut waits = Vec::new();
    for _ in 0..ASKS {
        waits.push(asks_until_answered(addr, &attempts).await);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(asking);
    let opened = opened.load(Ordering::Relaxed);
    let attempts = attempts.into_inner();
    let resends = attempts - ASKS;
    println!("{ASKING} asking of {PLACES} places, {opened} connections: waits {waits:?}");
    println!("{resends} resends of {ASKS} asks");
    // Every one of them came, and some had to come again.
    assert!(opened > ASKING, "{opened} connections of {ASKING} callers");
    assert!(waits.iter().all(Result::is_ok), "{waits:?}");
    assert!(
        2 * attempts <= 3 * ASKS,
        "{attempts} attempts of {ASKS} asks"
    );
}

/// `stream`'s connection, idle, is told to give its place up just after
/// `sends` has arrived at its socket: nothing else runs in between.
fn told_behind(places: &Places, stream: &TcpStream, sends: &[u8]) {
    assert_eq!(stream.try_write(sends).unwrap(), sends.len());
    told_once_it_has_come(places);
}

/// The one of `places` that waits longest is told, once what was sent it a
/// moment ago has arrived, with nothing else run in between.
pub(super) fn told_once_it_has_come(places: &Places) {
    // What this machine sends itself has arrived by when it is written, or
    // very soon after.
    std::thread::sleep(Duration::from_millis(20));
    let mut told = None;
    assert!(places.take(&RULES, NO_GREETING, &mut told).is_none());
    assert!(told.is_some(), "nobody waited on its caller");
}

/// One told, whoever its caller is, answers whole the one request that came
/// first, says on that answer that it closes, and closes: what was sent
/// behind that request is not begun.
#[tokio::test]
async fn one_that_owes_its_place_closes_after_the_answer_it_owed() {
    let _alone = ONE_AT_A_TIME.lock().await;
    for says in ["", "vouched: yes\r\n"] {
        let places = Arc::new(Places::new(1, true));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = served_in(listener, doors(), places.clone(), RULES);
        let ask = format!("GET / HTTP/1.1\r\nhost: localhost\r\n{says}\r\n");
        let mut kept = TcpStream::connect(addr).await.unwrap();
        for _ in 0..2 {
            kept.write_all(ask.as_bytes()).await.unwrap();
            let answered = answer(&mut kept).await.unwrap();
            assert!(!answered.contains("connection:"), "{says}: {answered}");
        }
        // The library has gone back to waiting for a head.
        tokio::time::sleep(Duration::from_millis(20)).await;
        told_behind(&places, &kept, ask.as_bytes());
        let last = answer(&mut kept).await.unwrap();
        assert!(last.contains("connection: close\r\n"), "{says}: {last}");
        let freed = all_free_within(&places, Duration::from_secs(1)).await;
        assert!(freed.is_some(), "{says}: still open");
        assert_eq!(kept.read(&mut [0; 16]).await.unwrap(), 0, "{says}");
    }
}

/// A caller somebody vouched for whose place is owed has the last answer
/// whole, however long it is and whatever it had sent behind its request.
#[tokio::test]
async fn the_last_answer_of_a_vouched_for_caller_comes_whole() {
    let _alone = ONE_AT_A_TIME.lock().await;
    for behind in [0, 1, 400, 1_500] {
        let places = Arc::new(Places::new(1, true));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = served_in(listener, doors(), places.clone(), RULES);
        let mut kept = TcpStream::connect(addr).await.unwrap();
        kept.write_all(ASK).await.unwrap();
        answer(&mut kept).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let sends = [ASK_LONG_VOUCHED, &ASK_LONG_VOUCHED.repeat(behind)].concat();
        told_behind(&places, &kept, &sends);
        // It takes its answer late, a part at a time.
        let (mut read, mut part) = (Vec::new(), vec![0; 256 * 1024]);
        let ended = loop {
            tokio::time::sleep(Duration::from_millis(5)).await;
            match kept.read(&mut part).await {
                Ok(0) => break Ok(()),
                Ok(n) => read.extend_from_slice(&part[..n]),
                Err(e) => break Err(e),
            }
        };
        let came = body_of(&read);
        println!("{behind} behind: {came:?} bytes, {ended:?}");
        assert!(
            came == Some(LONG) && ended.is_ok(),
            "{behind} behind: {came:?} of {LONG}, {ended:?}"
        );
    }
}

/// One that owes its place and has a long call at its door keeps that call,
/// and whoever needs a place meanwhile is given another's: at no time is
/// more open than there are places.
#[tokio::test]
async fn a_long_call_of_one_that_owes_its_place_keeps_no_new_caller_waiting() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let (begun, go) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let at_door = (begun.clone(), go.clone());
    let long = get(move || async move {
        at_door.0.notify_one();
        at_door.1.notified().await;
        "answered"
    });
    let places = Arc::new(Places::new(2, true));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let router = doors().route("/waits", long);
    let addr = served_in(listener, router, places.clone(), RULES);
    let mut owes = TcpStream::connect(addr).await.unwrap();
    owes.write_all(ASK).await.unwrap();
    answer(&mut owes).await.unwrap();
    let mut idle = TcpStream::connect(addr).await.unwrap();
    idle.write_all(ASK).await.unwrap();
    answer(&mut idle).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    told_behind(
        &places,
        &owes,
        b"GET /waits HTTP/1.1\r\nhost: localhost\r\n\r\n",
    );
    begun.notified().await;
    for _ in 0..3 {
        let waited = a_vouched_for_caller_asks(addr).await;
        assert!(waited.is_some(), "a new caller waited a second");
        assert!(places.open().len() <= 2);
    }
    assert!(ended_within(&mut idle, Duration::from_secs(1)).await);
    go.notify_one();
    let last = answer(&mut owes).await.expect("the call at its door");
    assert!(last.contains("connection: close\r\n"), "{last}");
}

/// The most the scene below asks for in answers, all of its callers
/// together: what is written of them and not taken waits in the kernel's
/// buffers.
const MOST_ASKED: usize = 64_000_000;

/// An answer of `left` bytes, given a part at a time, which counts in
/// `given` what has been taken from it to be written.
struct Counted {
    left: usize,
    given: Arc<AtomicUsize>,
}

impl hyper::body::Body for Counted {
    type Data = axum::body::Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        const PART: usize = 8 * 1024;
        let part = self.left.min(PART);
        if part == 0 {
            return Poll::Ready(None);
        }
        self.left -= part;
        self.given.fetch_add(part, Ordering::SeqCst);
        let part = axum::body::Bytes::from_static(&[b'x'; PART]).slice(..part);
        Poll::Ready(Some(Ok(Frame::data(part))))
    }
}

/// `places` callers under `rules`, each asking for a long answer and taking
/// none of it: how much of each answer the server has let go of a second
/// later, on average.
async fn let_go_of_an_answer_not_taken(places: usize, rules: Rules) -> usize {
    let long = MOST_ASKED / places;
    assert!(places * long <= MOST_ASKED, "{places} x {long}");
    let given = Arc::new(AtomicUsize::new(0));
    let counts = given.clone();
    let door = get(move || async move {
        axum::body::Body::new(Counted {
            left: long,
            given: counts,
        })
    });
    let addr = served(Router::new().route("/", door), places, rules).await;
    let mut callers = Vec::new();
    for _ in 0..places {
        let mut caller = small_buffered().connect(addr).await.unwrap();
        caller.write_all(ASK).await.unwrap();
        callers.push(caller);
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    given.load(Ordering::SeqCst) / places
}

/// The rule of these scenes' send buffers.
const SENDS: Sends = Sends {
    unvouched: 64 * 1024,
    vouched: 128 * 1024,
};

/// What an answer nobody vouched for leaves in the machine's buffers where
/// its caller does not take it is bounded: the server lets go of less than half a
/// megabyte, most of it the caller's own kernel's. Without the rule the
/// kernel sizes the server's buffer too, and more is let go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_not_taken_waits_in_the_process_not_in_the_kernel() {
    let _alone = ONE_AT_A_TIME.lock().await;
    let rules = Rules {
        sends: Some(SENDS),
        ..RULES
    };
    let ruled = let_go_of_an_answer_not_taken(16, rules).await;
    let unruled = let_go_of_an_answer_not_taken(16, RULES).await;
    println!("{ruled} bytes of each let go, {unruled} without the rule");
    assert!(ruled < 512 * 1024 && ruled < unruled, "{ruled}, {unruled}");
}

/// The send buffer of a connection's socket is the small one from its first
/// answer to a caller nobody vouched for, and the large one from the next to
/// a caller somebody vouched for; before any such answer, where the rule is
/// off and where no layer marks, it is as the kernel made it.
#[cfg(unix)]
#[tokio::test]
async fn a_sockets_send_buffer_follows_who_its_answers_are_for() {
    let _alone = ONE_AT_A_TIME.lock().await;
    use rustix::net::sockopt::socket_send_buffer_size;
    let (small, large) = (Some(SENDS.unvouched), Some(SENDS.vouched));
    let asks = [ASK_VOUCHED, ASK, ASK, ASK_VOUCHED, ASK_VOUCHED, ASK];
    for (sends, marks, expected) in [
        (Some(SENDS), true, [None, small, small, large, large, small]),
        (Some(SENDS), false, [None; 6]),
        (None, true, [None; 6]),
    ] {
        let rules = Rules {
            sends,
            marks,
            ..RULES
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut caller = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let stream = stream.into_std().unwrap();
        // The same socket, to be asked what its buffer is.
        let same = stream.try_clone().unwrap();
        let stream = TcpStream::from_std(stream).unwrap();
        let as_made = socket_send_buffer_size(&same).unwrap();
        let place = Arc::new(Places::new(1, true))
            .place(&rules, NO_GREETING)
            .await;
        let (_stop, closing) = watch::channel(false);
        tokio::spawn(connection(stream, None, doors(), rules, closing, place));
        for (n, (ask, most)) in asks.into_iter().zip(expected).enumerate() {
            caller.write_all(ask).await.unwrap();
            assert!(answer(&mut caller).await.is_some());
            let has = socket_send_buffer_size(&same).unwrap();
            // Linux answers with twice what it was told.
            let right = most.map_or(has == as_made, |most| has == most || has == 2 * most);
            assert!(right, "answer {n}, marks {marks}: {has}, not {most:?}");
        }
    }
}
