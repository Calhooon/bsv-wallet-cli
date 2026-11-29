//! The pause after a 429 or a 403, the process's (the stack's keeper's
//! ruling (ii) after #618's lane F2, #710): the header service's word is
//! about the caller, and the caller is one process at one address however
//! many wallets it carries.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use super::FeedStatus;

/// The pauses of one process, one a header service (keyed by its base,
/// `CHAINTRACKS_URL` without a trailing slash: two services are two
/// pauses). Made once at the process's start (`daemon`, `serve-fleet
/// --daemon`) and handed to every tenant's puller, its pull at use and its
/// `GET /chain-feed`; never a static, so two tests of one binary never meet
/// each other's pause. While a pause stands no pull of the process makes a
/// request to that service; at its end ONE request is made, by whichever
/// pull is due, and its answer is every pull's: a page read whole (a 200)
/// ends it for all; a refusal starts the same pause again for all; any
/// other answer, or none (a 5xx, a 408, a timeout, a body it cannot read,
/// another 4xx), keeps it: the next ONE request is one pass's interval
/// after this one, by whichever pull is due then (#710, lane F4). A 4xx
/// that stops a tenant until a restart stops that tenant alone. The cursor
/// stays each tenant's. Held in memory: a restart inside a pause asks
/// again at once.
#[derive(Debug, Default)]
pub struct FeedPauses(Mutex<HashMap<String, Pause>>);

/// What the served doors hold of the daemon's feed (`ServerConfig::feed`;
/// `serve` holds neither).
#[derive(Debug, Clone, Default)]
pub struct ServedFeed {
    /// The pull at use, with the served pass off (#618).
    pub at_use: Option<Arc<super::FeedAtUse>>,
    /// The process's pauses: `GET /chain-feed` says `paused` while one
    /// stands at its source, whichever tenant met it (#710).
    pub pauses: Option<Arc<FeedPauses>>,
}

/// One standing pause.
#[derive(Debug, Clone)]
struct Pause {
    /// Seconds since the epoch until which no request is made.
    until: u64,
    /// The refusal that started it (`HTTP 429: ...`).
    detail: String,
    /// The one request at its end is in flight.
    asking: bool,
}

/// Leave to make one request: a request no pause holds, or the one request
/// at a pause's end. A ticket at a pause's end dropped unanswered (no page
/// was read: a timeout, a body cut short or unreadable, a pull cut, the
/// process stopping) keeps the pause, its next request one interval after
/// this one.
pub(super) struct Ticket {
    pauses: Arc<FeedPauses>,
    base: String,
    /// The one request at a pause's end.
    ending: bool,
    answered: bool,
    /// When the request was asked, and the interval to the next one if the
    /// pause stands.
    asked: (u64, u64),
}

/// What the header service's answer was, to the process's pauses.
pub(super) enum Heard {
    /// A page read whole: a 200.
    Page,
    /// A 429 or a 403: a pause until the first, its refusal the second.
    Refused(u64, String),
    /// Any other answer: a 5xx, a 408, another 4xx.
    Other,
}

impl FeedPauses {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Pause>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A pause stands at `base` at `now`: before its end, or its one
    /// request in flight.
    pub(super) fn stands(&self, base: &str, now: u64) -> bool {
        self.map()
            .get(base)
            .is_some_and(|p| now < p.until || p.asking)
    }

    /// Leave to make one request to `base` at `now`, or the pause that
    /// holds it (its end and its refusal). `interval`: the pass's, the
    /// least wait to the next request when a pause's end is not a 200.
    pub(super) fn ask(
        self: &Arc<Self>,
        base: &str,
        (now, interval): (u64, u64),
    ) -> Result<Ticket, (u64, String)> {
        let mut map = self.map();
        let ending = match map.get_mut(base) {
            None => false,
            Some(p) if now < p.until || p.asking => return Err((p.until, p.detail.clone())),
            Some(p) => {
                p.asking = true;
                true
            }
        };
        Ok(Ticket {
            pauses: Arc::clone(self),
            base: base.to_string(),
            ending,
            answered: false,
            asked: (now, interval),
        })
    }

    /// `status` as `GET /chain-feed` serves it: while a pause stands at its
    /// source, `paused` with the pause's one `pausedUntil` and refusal,
    /// whichever tenant met it. A stop is the tenant's own and is kept.
    #[must_use]
    pub fn served(&self, status: Option<FeedStatus>) -> Option<FeedStatus> {
        let mut status = status?;
        if status.state != "stopped" {
            if let Some(p) = self.map().get(&status.source) {
                status.state = "paused".into();
                status.paused_until = Some(p.until);
                status.last_error = Some(p.detail.clone());
            }
        }
        Some(status)
    }
}

impl Ticket {
    /// The header service answered: a page read whole ends the pause this
    /// ticket asked at; a refusal (a 429, a 403) is a pause's end and its
    /// refusal, every pull's; any other answer keeps a pause this ticket
    /// asked at, its next request an interval later.
    pub(super) fn answer(mut self, heard: Heard) {
        self.answered = true;
        let mut map = self.pauses.map();
        match heard {
            Heard::Refused(until, detail) => {
                let p = map.entry(self.base.clone()).or_insert(Pause {
                    until,
                    detail: detail.clone(),
                    asking: false,
                });
                // A request begun before another pull's pause leaves that
                // pause's one request to it.
                if self.ending || until >= p.until {
                    p.until = until;
                    p.detail = detail;
                }
                if self.ending {
                    p.asking = false;
                }
            }
            Heard::Page if self.ending => {
                map.remove(&self.base);
            }
            Heard::Other if self.ending => {
                if let Some(p) = map.get_mut(&self.base) {
                    self.keep(p);
                }
            }
            Heard::Page | Heard::Other => {}
        }
    }

    /// The pause this ticket asked at stands: one request an interval
    /// after this one.
    fn keep(&self, p: &mut Pause) {
        let (asked_at, interval) = self.asked;
        p.until = asked_at.saturating_add(interval);
        p.asking = false;
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if self.ending && !self.answered {
            if let Some(p) = self.pauses.map().get_mut(&self.base) {
                self.keep(p);
            }
        }
    }
}
