//! The header service's chain-event feed, pulled by the daemon's served
//! pass (#618).
//!
//! The header service (`CHAINTRACKS_URL`, required, no default: P0-1c)
//! journals every tip move, fork, reorg, invalidation, freeze, tip age and
//! rung split as an envelope with a cursor (chaintracks-cloudflare v0.4.1
//! `docs/CHAIN-EVENTS.md`, "Delivery and cursors"). The daemon reads it by
//! the page endpoint alone, at the pace of a request it already makes:
//!
//! 1. Each served pass ([`crate::broadcast_reconcile::run_served_pass`],
//!    every `BROADCAST_RECONCILE_INTERVAL_SECS`, default 60) pulls before
//!    its tick, whose own tip read it rides: one `GET /events?since=<the
//!    stored cursor>` (`0` at birth), more only while the page says
//!    `hasMore`, at most [`PAGE_CAP`] pages a pass and within
//!    [`pull_bound`] (half the interval). Nothing reads the feed between
//!    passes, and the daemon runs no timer of its own for it. With the
//!    pass off (`BROADCAST_RECONCILE=0`) the feed is pulled at use
//!    ([`FeedAtUse`]): the served `createAction`'s spend gate begins one
//!    page read before its creators when the last pull at use began an
//!    interval ago or more, waits for it [`AT_USE_DEADLINE`] at most, and
//!    the read lands for the next act when it ends later; none while the
//!    host is idle.
//! 2. Each item's event `kind` is read before anything else. An item of
//!    kind `unreadable` (a row the header service could not read) stops
//!    the pull there. Every other goes through `bsv_tracker::decode_envelope`
//!    and `Tracker::on_chain` with the new branch's headers: the header
//!    service's answer, except a height where it still gives a header the
//!    reorg deactivated ([`tracker_host::deliver_chain_event`]; bsv-tracker
//!    0.7.0, ruling (5) of 2026-10-20); the cursor is stored after each
//!    delivery, in the same transaction as the rows it moved, in the
//!    database the tracker's rows live in (`tracker_meta`, key
//!    `feed_cursor`: one row, one column).
//! 3. A page is not stable: its cursors are strings that ascend and are not
//!    dense, and the same `since` can answer another page later. Nothing
//!    here counts rows by the cursors or keeps a page.
//! 4. A stop: an `unreadable` item (kind `unreadable`, the service's fault
//!    named), a page or envelope the decoder refuses (`decode`), a cursor
//!    below the service's floor (HTTP 410, `cursorExpired`), a cursor ahead
//!    of its tail (HTTP 409, `cursorAhead`) or any other refused request
//!    (another 4xx but 403, 408 and 429, `refused`). The status code decides, never a body's
//!    words. The fault is reported through the daemon's status
//!    ([`FeedStatus::fault`]: its kind, the cursor the pull stopped at, the
//!    offending envelope's cursor, the fault text) and its log, and no later
//!    pass makes a request: no skip, no acknowledgment, nothing read past it
//!    (the tracker's host rule, bsv-tracker 0.4.0 `docs/CHAIN-EVENTS.md`;
//!    the stack's ruling to stop at an unreadable row). A restart of the
//!    daemon starts again from the stored cursor.
//! 5. Could not look: no answer, a timeout ([`PAGE_TIMEOUT`] for the whole
//!    request), a 5xx, a body cut short, a page that says `hasMore` and
//!    moves no cursor, or a delivery the store did not take. That pass's
//!    pull fails, never an answer: the pass still runs its tick, and the
//!    next pass reads again from the stored cursor. A 408 is a timeout, on
//!    this road. No pull sleeps: the next pass is the retry. The opening
//!    failure of a run warns, then one an hour while it lasts.
//! 6. A pause (the stack's keeper, H5 as amended): a 429 waits its
//!    `Retry-After`, never under one pass's interval and never over
//!    [`LONGEST_PAUSE_SECS`]; a 429 without one, or a 403, waits that
//!    hour. The pause is the process's ([`FeedPauses`], #710): no tenant
//!    asks that header service before `pausedUntil`, then one request,
//!    whichever tenant is due; the same answer starts the same pause again
//!    for all, and a 200 (a page read whole) ends it for all. Any other
//!    answer, or none, keeps it: the next one request is one pass's
//!    interval later, by whichever tenant is due then; a tenant that answer
//!    stops is stopped alone.
//!
//! `serve` holds no puller and reads no feed; neither does a daemon with
//! `CHAINTRACKS_URL=off`. A daemon with the served pass turned off
//! (`BROADCAST_RECONCILE=0`) stores the state `passOff` and `pace` `use`
//! until the served `createAction` pulls a page.
//!
//! # Load
//!
//! One page request per pass, plus one per further page while the journal
//! answers `hasMore`: at the default interval 1,440 a day. The header
//! service is read beyond the feed only when an envelope names a tracked
//! transaction: its tip and the heights of the named transactions' proofs.
//! A pass whose own pull read to the journal's end keeps no ring of tips
//! and rereads no mined row: a proof is fetched only for a word whose root
//! the event's recheck found gone. A pass whose pull stopped, paused,
//! failed or stopped short of the end keeps its ring and rereads its mined
//! rows, as before there was a feed. With the pass off: at most one page
//! an interval while the host spends.

use std::time::Duration;

use anyhow::Result;
use bsv_tracker::{decode_envelope, Clock};
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};
use serde::{Deserialize, Serialize};

use crate::tracker_host::{self, TickOptions};

/// The most pages one pull reads. A pull that reaches it with `hasMore`
/// leaves the state `replaying` and the next pass goes on from the stored
/// cursor.
pub const PAGE_CAP: usize = 20;

/// The whole of one page request, from connect to the last byte: a hung
/// read never holds the pass longer.
pub const PAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// The act's wait for its pull at use ([`FeedAtUse`]). A healthy page read
/// is one statement and answers in well under a second; past this the act
/// goes on with what the host holds and the pull finishes outside it
/// (within [`pull_bound`]), so a feed that is down delays an answer by this
/// at most.
pub const AT_USE_DEADLINE: Duration = Duration::from_secs(3);

/// The longest pause a refusal starts: a 429 without `Retry-After`, a
/// 403, or a `Retry-After` longer than this.
pub const LONGEST_PAUSE_SECS: u64 = 3600;

/// While the pulls cannot look, one warning in this many seconds; the
/// other failing pulls log at debug.
pub const WARN_EVERY_SECS: u64 = 3600;

/// The bound on one served pass's whole pull, every page and delivery:
/// half the pass's interval (at the default 60 s, 30 s), so at least the
/// other half is left for the tick and the sweep before the next pass. A
/// pull that reaches it with more to read leaves the state `replaying`,
/// and the next pass goes on from the stored cursor.
#[must_use]
pub fn pull_bound(interval_secs: u64) -> Duration {
    Duration::from_secs((interval_secs / 2).max(1))
}

/// Why the pull stopped. No later pull moves past it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedFault {
    /// `unreadable` (an item the header service could not read; its fault
    /// is `detail`), `decode` (an envelope or page the decoder refused),
    /// `cursorExpired` (HTTP 410: a cursor below the service's floor),
    /// `cursorAhead` (HTTP 409: a cursor ahead of its tail) or `refused`
    /// (any other 4xx: a malformed cursor, or no feed at this source). A
    /// status stored before the pull may also hold `feedUnavailable`, the
    /// stream's `event: error`, which the pull never writes.
    pub kind: String,
    /// The stored cursor: the last envelope delivered, where the pull
    /// stopped.
    pub cursor: String,
    /// The offending envelope's cursor, when it carried one.
    pub event_cursor: Option<String>,
    /// The fault, as the decoder or the header service gave it.
    pub detail: String,
}

/// The daemon's view of its feed, stored in `tracker_meta` (key
/// `feed_status`) and served at `GET /chain-feed`. Written when the daemon
/// opens the feed, after every delivery and at the end of every pull, one
/// that delivers nothing among them: its fields are the stream's, kept
/// whole, with `state` and `reconnects` read as the pull's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedStatus {
    /// The header service (`CHAINTRACKS_URL`).
    pub source: String,
    /// `replaying`: not yet read to the journal's end since the daemon
    /// started (before any pull, while a pull reads pages, or after a
    /// pull that reached the page cap or its time bound with `hasMore`).
    /// `following`: the last pull read to `hasMore: false`, so the host is
    /// caught up as of `updatedAt`. `reconnecting`: the last pull could
    /// not look (its failure is `lastError`) and the next pull reads
    /// again. `paused`: the header service refused with a 429 or a 403
    /// (`lastError`), and no request is made before `pausedUntil`; then one,
    /// and the same answer pauses again. `stopped`: a stop fault (`fault`);
    /// no pull until the daemon restarts. `passOff`: the served pass is
    /// turned off (`BROADCAST_RECONCILE=0`) and no page has been read since
    /// the start: the page is pulled at use (`pace` `use`).
    pub state: String,
    /// The stored cursor.
    pub cursor: String,
    /// Envelopes delivered since the daemon started.
    pub delivered: u64,
    /// Pulls that read again after a pull that could not look: the pulled
    /// form of a reconnect. Zero on a healthy feed.
    pub reconnects: u64,
    /// Set when the pull stopped: what it stopped on.
    pub fault: Option<FeedFault>,
    /// The last failure a pull could not look past, read again by the next
    /// pass.
    pub last_error: Option<String>,
    /// Seconds since the epoch, at the last pull's end or delivery: the
    /// feed's lag is `now - updatedAt` plus the header service's own.
    pub updated_at: u64,
    /// What pulls the feed: `pass`, the served pass before its tick; `use`,
    /// with the pass off, the served `createAction` about to read its
    /// creators, once a pass's interval at most while the host acts and
    /// never while it is idle. A status stored before this field reads as
    /// `pass`.
    #[serde(default = "pace_pass")]
    pub pace: String,
    /// While `state` is `paused`: seconds since the epoch until which no
    /// request is made. `null` otherwise.
    #[serde(default)]
    pub paused_until: Option<u64>,
    /// Stored beside a `paused` row alone: the state the pull held before
    /// the pause (#710, lane F4), served in its stead once the process
    /// holds no standing pause ([`served`]). Never served; a row stored
    /// without it reads as `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_pause: Option<String>,
}

fn pace_pass() -> String {
    "pass".into()
}

/// The status the feed stored last, if it ever ran here.
pub async fn read_status(storage: &StorageSqlx) -> Result<Option<FeedStatus>> {
    tracker_host::ensure_tables(storage).await?;
    let value: Option<String> =
        sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = 'feed_status'")
            .fetch_optional(storage.pool())
            .await?;
    Ok(match value {
        Some(v) => Some(serde_json::from_str(&v)?),
        None => None,
    })
}

/// Store `status`; a write that fails warns, naming `tenant` under
/// `serve-fleet`.
async fn write_status(storage: &StorageSqlx, status: &FeedStatus, tenant: Option<u16>) {
    let written = sqlx::query(
        "INSERT INTO tracker_meta (key, value) VALUES ('feed_status', ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(serde_json::to_string(status).unwrap_or_default());
    let written = match crate::store::writer(storage).await {
        Ok(mut writer) => written
            .execute(&mut *writer)
            .await
            .map_err(anyhow::Error::from),
        Err(e) => Err(e),
    };
    if let Err(e) = written {
        tracing::warn!(tenant, error = %e, "chain feed: the status was not stored");
    }
}

/// Why one pull ended short of the journal's end.
enum Leg {
    /// Stop here and report: no later pull until the daemon restarts.
    Stop(FeedFault),
    /// Could not look: this pull fails, the next pass reads again from the
    /// stored cursor.
    Transient(String),
    /// A pause of the process ([`FeedPauses`]): the header service refused
    /// for now (a 429, a 403) and no request is made before `until`, then
    /// one. `ours`: this pull met the refusal; else another pull of the
    /// process did and this one made no request.
    Pause {
        until: u64,
        detail: String,
        ours: bool,
    },
}

/// A page request that brought no page.
enum Asked {
    /// No answer: the transport's fault.
    Failed(reqwest::Error),
    /// An answer that is not a success, read by its status.
    Refused(Leg),
}

/// How a pull that read without a fault ended.
enum Ended {
    /// A page said `hasMore: false`: caught up.
    Done,
    /// More to read: the page cap or the time bound, named.
    More(&'static str),
}

/// What one pull did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullReport {
    /// Page requests made (0 once the feed has stopped, or while it waits).
    pub pages: usize,
    /// Envelopes delivered.
    pub delivered: u64,
    /// The pull read to the journal's end without a fault: the feed is
    /// live at this pass, so the pass reads no ring of tips and no mined
    /// row again ([`TickOptions::feed_held`]).
    pub live: bool,
}

/// The daemon's reader of the header service's feed: its base, its client
/// and the status it serves. The served pass calls [`FeedPuller::pull`]
/// before its tick; nothing else reads the feed, and nothing runs between
/// passes.
pub struct FeedPuller {
    base: String,
    client: reqwest::Client,
    /// The whole of one page request.
    page_timeout: Duration,
    status: FeedStatus,
    /// The last pull failed transiently: the next pull counts as a
    /// reconnect.
    retrying: bool,
    /// The served pass's interval (`BROADCAST_RECONCILE_INTERVAL_SECS`):
    /// the least pause, a pass's whole pull bound, and the pace of a pull
    /// at use.
    interval_secs: u64,
    /// Pulls in a row that could not look.
    failing: u64,
    /// When the last of those warned.
    warned_at: Option<u64>,
    /// When the last pull at use began ([`FeedAtUse`]).
    used_at: Option<u64>,
    /// The process's pauses ([`FeedPauses`]): every tenant's puller holds
    /// the same, so a pause one meets holds them all.
    pauses: std::sync::Arc<FeedPauses>,
    /// The tenant, its port, under `serve-fleet`: named by every line the
    /// feed logs. `None` under `daemon`.
    tenant: Option<u16>,
    /// The test's hook: this many deliveries panic (never in a build that
    /// is not a test's).
    #[cfg(test)]
    panic_deliveries: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

fn page_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10).min(timeout))
        .timeout(timeout)
        .build()
        .unwrap_or_default()
}

impl FeedPuller {
    /// The puller for the feed at `base`, its status stored at once:
    /// `replaying` when the served pass runs (`pass_runs`), so the next pass
    /// pulls; `passOff` when it is turned off (`BROADCAST_RECONCILE=0`),
    /// and then the page is pulled at use ([`FeedAtUse`]). Opening reads no
    /// page.
    pub async fn open<C: Clock>(
        base: &str,
        storage: &StorageSqlx,
        clock: &C,
        pass_runs: bool,
    ) -> Self {
        Self::open_for(None, base, storage, clock, pass_runs).await
    }

    /// The same, for `tenant` (its port) under `serve-fleet`: every line
    /// the feed logs names it (a field `tenant`); `daemon` names none
    /// ([`FeedPuller::open`]).
    pub async fn open_for<C: Clock>(
        tenant: Option<u16>,
        base: &str,
        storage: &StorageSqlx,
        clock: &C,
        pass_runs: bool,
    ) -> Self {
        let base = base.trim_end_matches('/').to_string();
        let cursor = match tracker_host::feed_cursor(storage).await {
            Ok(c) => c.to_string(),
            Err(e) => {
                tracing::warn!(tenant, error = %e, "chain feed: the stored cursor was not read; the next pull reads it again");
                "?".into()
            }
        };
        let puller = Self {
            status: FeedStatus {
                source: base.clone(),
                state: if pass_runs { "replaying" } else { "passOff" }.into(),
                cursor,
                delivered: 0,
                reconnects: 0,
                fault: None,
                last_error: None,
                updated_at: clock.now(),
                pace: if pass_runs { "pass" } else { "use" }.into(),
                paused_until: None,
                before_pause: None,
            },
            base,
            client: page_client(PAGE_TIMEOUT),
            page_timeout: PAGE_TIMEOUT,
            retrying: false,
            interval_secs: crate::broadcast_reconcile::DEFAULT_INTERVAL_SECS,
            failing: 0,
            warned_at: None,
            used_at: None,
            pauses: std::sync::Arc::default(),
            tenant,
            #[cfg(test)]
            panic_deliveries: std::sync::Arc::default(),
        };
        write_status(storage, &puller.status, tenant).await;
        puller
    }

    /// The same puller with another whole-request timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.client = page_client(timeout);
        self.page_timeout = timeout;
        self
    }

    /// The same puller at the served pass's interval
    /// (`BROADCAST_RECONCILE_INTERVAL_SECS`; the default 60 otherwise).
    #[must_use]
    pub fn with_interval(mut self, interval_secs: u64) -> Self {
        self.interval_secs = interval_secs.max(1);
        self
    }

    /// The same puller under the process's pauses (`daemon` and
    /// `serve-fleet --daemon` make one at start and hand it to every
    /// tenant); a puller opened alone holds a pause of its own.
    #[must_use]
    pub fn with_pauses(mut self, pauses: std::sync::Arc<FeedPauses>) -> Self {
        self.pauses = pauses;
        self
    }

    /// The status as last stored.
    #[must_use]
    pub fn status(&self) -> &FeedStatus {
        &self.status
    }

    /// One served pass's pull: a page from the stored cursor, more only
    /// while the page says `hasMore`, up to [`PAGE_CAP`] and within
    /// [`pull_bound`] of the interval. A stop fault ends every later pull
    /// with no request; a pause ends every pull before `pausedUntil`; a
    /// transient failure ends this one, and the next pull reads again
    /// from the stored cursor. The status is stored after every delivery
    /// and once at the end.
    pub async fn pull<V: WalletServices + ?Sized, C: Clock>(
        &mut self,
        storage: &StorageSqlx,
        services: &V,
        clock: &C,
        opts: &TickOptions,
    ) -> PullReport {
        let bound = pull_bound(self.interval_secs);
        self.pull_within((PAGE_CAP, bound), (storage, services), clock, opts)
            .await
    }

    /// A pull of at most `cap` pages within `bound`.
    async fn pull_within<V: WalletServices + ?Sized, C: Clock>(
        &mut self,
        (cap, bound): (usize, Duration),
        (storage, services): (&StorageSqlx, &V),
        clock: &C,
        opts: &TickOptions,
    ) -> PullReport {
        let mut report = PullReport::default();
        let now = clock.now();
        if self.status.state == "stopped" || self.pauses.stands(&self.base, now) {
            return report;
        }
        let before = self.status.state.clone();
        if self.retrying {
            self.status.reconnects += 1;
        }
        let deadline = tokio::time::Instant::now() + bound;
        let ended = match tracker_host::feed_cursor(storage).await {
            Ok(cursor) => {
                self.status.cursor = cursor.to_string();
                self.status.state = "replaying".into();
                self.read_pages(storage, services, clock, opts, (cap, deadline), &mut report)
                    .await
            }
            Err(e) if crate::store::is_store_busy(&e) => {
                Err(Leg::Transient(format!("the stored cursor: {e}")))
            }
            Err(e) => Err(self.fault("decode", None, format!("the stored cursor: {e}"))),
        };
        self.settle((now, before), ended, &mut report);
        self.status.updated_at = clock.now();
        write_status(storage, &self.status, self.tenant).await;
        report
    }

    /// The status after a pull that reached the service at `now`, its state
    /// `before` the pull.
    fn settle(
        &mut self,
        (now, before): (u64, String),
        ended: std::result::Result<Ended, Leg>,
        report: &mut PullReport,
    ) {
        self.status.paused_until = None;
        let before_pause = self.status.before_pause.take();
        match ended {
            Ok(Ended::Done) => {
                self.status.state = "following".into();
                report.live = true;
                self.looked();
            }
            Ok(Ended::More(why)) => {
                self.status.state = "replaying".into();
                self.looked();
                tracing::info!(
                    tenant = self.tenant,
                    marker = "chain_feed_more_to_read",
                    pages = report.pages,
                    cursor = %self.status.cursor,
                    why,
                    "chain feed: this pull stopped with more to read; the next pull goes on from the stored cursor"
                );
            }
            Err(Leg::Transient(e)) => self.could_not_look(now, e),
            Err(Leg::Pause {
                until,
                detail,
                ours,
            }) => {
                if ours {
                    tracing::warn!(
                        tenant = self.tenant,
                        marker = "chain_feed_paused",
                        cursor = %self.status.cursor,
                        secs = until.saturating_sub(now),
                        paused_until = until,
                        detail = %detail,
                        "chain feed: the header service refused for now; no request of this process until the pause ends, then one"
                    );
                    self.retrying = true;
                }
                self.status.last_error = Some(detail);
                self.status.state = "paused".into();
                self.status.paused_until = Some(until);
                // A pull inside the same pause keeps the state before it.
                self.status.before_pause = if before == "paused" {
                    before_pause
                } else {
                    Some(before)
                };
            }
            Err(Leg::Stop(fault)) => {
                tracing::error!(
                    tenant = self.tenant,
                    kind = %fault.kind,
                    cursor = %fault.cursor,
                    event_cursor = ?fault.event_cursor,
                    detail = %fault.detail,
                    "chain feed stopped at its cursor; nothing past it is delivered until the daemon restarts"
                );
                self.status.fault = Some(fault);
                self.status.state = "stopped".into();
            }
        }
    }

    /// A pull read without a fault: a run of pulls that could not look,
    /// if one was open, ends in one line naming its length.
    fn looked(&mut self) {
        if self.failing > 0 {
            tracing::info!(
                tenant = self.tenant,
                marker = "chain_feed_back",
                failed_passes = self.failing,
                cursor = %self.status.cursor,
                "chain feed: read again after pulls that could not look"
            );
        }
        self.failing = 0;
        self.warned_at = None;
        self.retrying = false;
    }

    /// This pull could not look. The opening failure of a run warns, and
    /// then one an hour while the run lasts ([`WARN_EVERY_SECS`]: 24 a day
    /// with the header service down, against a pass's 1,440); the others
    /// log at debug.
    fn could_not_look(&mut self, now: u64, e: String) {
        self.failing += 1;
        let warn = self
            .warned_at
            .is_none_or(|at| now.saturating_sub(at) >= WARN_EVERY_SECS);
        if warn {
            self.warned_at = Some(now);
            tracing::warn!(
                tenant = self.tenant,
                marker = "chain_feed_could_not_look",
                cursor = %self.status.cursor,
                failed_passes = self.failing,
                error = %e,
                "chain feed: this pull could not look; the next pull reads again from the stored cursor (one warning an hour while this lasts)"
            );
        } else {
            tracing::debug!(tenant = self.tenant, marker = "chain_feed_could_not_look", failed_passes = self.failing, error = %e, "chain feed: still could not look");
        }
        self.status.last_error = Some(e);
        self.status.state = "reconnecting".into();
        self.retrying = true;
    }

    fn fault(&self, kind: &str, event_cursor: Option<&str>, detail: impl Into<String>) -> Leg {
        Leg::Stop(FeedFault {
            kind: kind.into(),
            cursor: self.status.cursor.clone(),
            event_cursor: event_cursor.map(str::to_string),
            detail: detail.into(),
        })
    }

    /// Read an HTTP answer that is not a success by its status alone, never
    /// its body's words (the stack's keeper, H5 as amended). A 408 is a
    /// timeout and a 5xx could not look: this pull fails. A 429 waits its
    /// `Retry-After` (whole seconds), never under one pass's interval and
    /// never over [`LONGEST_PAUSE_SECS`]; a 429 without one, or a 403,
    /// waits that hour. 410 is a cursor below the service's floor, 409 one
    /// ahead of its tail, any other 4xx a refused request: each stops,
    /// since a retry of the same request cannot mend it. A pause ends
    /// `now` plus its wait.
    async fn refusal(&self, resp: reqwest::Response, now: u64) -> Leg {
        let code = resp.status();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let body = resp.text().await.unwrap_or_default();
        let detail = format!("HTTP {}: {}", code.as_u16(), body.trim());
        match code.as_u16() {
            410 => self.fault("cursorExpired", None, detail),
            409 => self.fault("cursorAhead", None, detail),
            408 => Leg::Transient(detail),
            429 => Leg::Pause {
                until: now
                    + retry_after.map_or(LONGEST_PAUSE_SECS, |secs| {
                        secs.max(self.interval_secs).min(LONGEST_PAUSE_SECS)
                    }),
                detail,
                ours: true,
            },
            403 => Leg::Pause {
                until: now + LONGEST_PAUSE_SECS,
                detail,
                ours: true,
            },
            400..=499 => self.fault("refused", None, detail),
            _ => Leg::Transient(detail),
        }
    }

    /// Deliver one page item. The event's `kind` is read before anything
    /// else: an `unreadable` item (a row the service could not read) stops
    /// the pull at the stored cursor with the service's fault named; any
    /// other goes through the decoder and the tracker, its cursor stored in
    /// the same transaction as the rows it moved. A decoder fault stops; a
    /// storage failure could not look.
    async fn deliver<V: WalletServices + ?Sized, C: Clock>(
        &mut self,
        storage: &StorageSqlx,
        services: &V,
        clock: &C,
        opts: &TickOptions,
        item: &PageItem,
    ) -> std::result::Result<(), Leg> {
        let cursor = item.cursor.as_str();
        #[cfg(test)]
        self.panic_if_hooked();
        if item.event.get("kind").and_then(serde_json::Value::as_str) == Some("unreadable") {
            let fault = item
                .event
                .get("fault")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("an unreadable row with no fault named");
            return Err(self.fault("unreadable", Some(cursor), fault));
        }
        let Ok(at) = cursor.trim().parse::<u64>() else {
            return Err(self.fault("decode", Some(cursor), "a cursor that is not a decimal"));
        };
        let bytes = serde_json::to_vec(&item.event).unwrap_or_default();
        let event = match decode_envelope(&bytes) {
            Ok(event) => event,
            Err(fault) => return Err(self.fault("decode", Some(cursor), fault.to_string())),
        };
        let delivery = tracker_host::deliver_chain_event(storage, services, clock, opts, at, event)
            .await
            .map_err(|e| Leg::Transient(format!("the delivery at {cursor} was not stored: {e}")))?;
        if at > self.status.cursor.parse().unwrap_or(0) {
            self.status.cursor = at.to_string();
            self.status.delivered += 1;
        }
        // The status is rewritten after every delivery (N = 1), so its
        // cursor is the stored cursor once this write lands.
        self.status.updated_at = clock.now();
        write_status(storage, &self.status, self.tenant).await;
        for moved in &delivery.moved {
            tracing::info!(
                tenant = self.tenant,
                cursor = at,
                kind = delivery.kind,
                txid = %moved.txid,
                word = %moved.word,
                reask = ?moved.reask,
                suspect = moved.suspect,
                "chain feed: a chain event moved a tracked transaction"
            );
        }
        Ok(())
    }

    /// A page read whole ended the process's pause, which stood `stood`
    /// seconds: said once, by this pull.
    fn pause_ended(&self, stood: u64) {
        tracing::info!(
            tenant = self.tenant,
            marker = "chain_feed_pause_ended",
            source = %self.base,
            stood_secs = stood,
            cursor = %self.status.cursor,
            "chain feed: the header service answered at the pause's end; the pause is over for every tenant of this process"
        );
    }

    /// The test's hook: a delivery panics while it holds one.
    #[cfg(test)]
    fn panic_if_hooked(&self) {
        use std::sync::atomic::Ordering;
        let hooked = self
            .panic_deliveries
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1));
        assert!(hooked.is_err(), "a delivery panicked (the test's hook)");
    }

    /// One request to `url` on `ticket`, the process's leave
    /// ([`FeedPauses`]): a 429 or a 403 is recorded as the pause of every
    /// pull of the process; any other answer that is not a success keeps a
    /// pause this request was the end of. A success hands the ticket back:
    /// only a page read whole ends a pause ([`pause::Heard::Page`]). No
    /// answer (a timeout) drops the ticket, which keeps the pause.
    async fn request<C: Clock>(
        &self,
        ticket: pause::Ticket,
        url: &str,
        timeout: Duration,
        clock: &C,
    ) -> std::result::Result<(reqwest::Response, pause::Ticket), Asked> {
        let resp = self
            .client
            .get(url)
            .timeout(timeout)
            .send()
            .await
            .map_err(Asked::Failed)?;
        if resp.status().is_success() {
            return Ok((resp, ticket));
        }
        let leg = self.refusal(resp, clock.now()).await;
        ticket.answer(
            match &leg {
                Leg::Pause { until, detail, .. } => pause::Heard::Refused(*until, detail.clone()),
                _ => pause::Heard::Other,
            },
            clock.now(),
        );
        Err(Asked::Refused(leg))
    }

    /// The pages from the stored cursor while `hasMore`, at most `cap` and
    /// none begun past `deadline`; each request's timeout is the page's,
    /// or what is left before `deadline` when that is less.
    async fn read_pages<V: WalletServices + ?Sized, C: Clock>(
        &mut self,
        storage: &StorageSqlx,
        services: &V,
        clock: &C,
        opts: &TickOptions,
        (cap, deadline): (usize, tokio::time::Instant),
        report: &mut PullReport,
    ) -> std::result::Result<Ended, Leg> {
        while report.pages < cap {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return Ok(Ended::More("the pull's time bound"));
            }
            let since = self.status.cursor.clone();
            let url = format!("{}/events?since={since}", self.base);
            let ticket = self
                .pauses
                .ask(&self.base, (clock.now(), self.interval_secs))
                .map_err(|(until, detail)| Leg::Pause {
                    until,
                    detail,
                    ours: false,
                })?;
            report.pages += 1;
            // A later page cut short by the bound is more to read: this
            // pull's opening page was answered. The opening page cut short
            // could not look.
            let bounded = left < self.page_timeout && report.pages > 1;
            let failed = |what: &str, e: reqwest::Error| {
                if bounded && e.is_timeout() {
                    Ok(Ended::More("the pull's time bound"))
                } else {
                    Err(Leg::Transient(format!("GET /events{what}: {e}")))
                }
            };
            let (resp, ticket) = match self
                .request(ticket, &url, self.page_timeout.min(left), clock)
                .await
            {
                Ok(answered) => answered,
                Err(Asked::Failed(e)) => return failed("", e),
                Err(Asked::Refused(leg)) => return Err(leg),
            };
            let body = match resp.bytes().await {
                Ok(body) => body,
                Err(e) => return failed(": the body", e),
            };
            let page: Page = match serde_json::from_slice(&body) {
                Ok(page) => page,
                Err(e) => return Err(self.fault("decode", None, format!("a page: {e}"))),
            };
            if let Some(stood) = ticket.answer(pause::Heard::Page, clock.now()) {
                self.pause_ended(stood);
            }
            for item in &page.events {
                let before = self.status.delivered;
                self.deliver(storage, services, clock, opts, item).await?;
                report.delivered += self.status.delivered - before;
            }
            if !page.has_more {
                return Ok(Ended::Done);
            }
            if page.events.is_empty() || self.status.cursor == since {
                return Err(Leg::Transient(format!(
                    "a page at {since} said hasMore and moved no cursor"
                )));
            }
        }
        Ok(Ended::More("the page cap"))
    }
}

#[path = "chain_feed_at_use.rs"]
mod at_use;
pub use at_use::{serve_beside, AtUseTask, AtUseWorker, FeedAtUse};

#[path = "chain_feed_pause.rs"]
mod pause;
pub use pause::{served, FeedPauses, ServedFeed};

/// `GET /events` (the page carrier, version 1).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    events: Vec<PageItem>,
    has_more: bool,
}

#[derive(Debug, Deserialize)]
struct PageItem {
    cursor: String,
    event: serde_json::Value,
}

#[cfg(test)]
#[path = "chain_feed_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "chain_feed_pull_tests.rs"]
mod pull_tests;

#[cfg(test)]
#[path = "chain_feed_h5_tests.rs"]
mod h5_tests;

#[cfg(test)]
#[path = "chain_feed_f3_tests.rs"]
mod f3_tests;

#[cfg(test)]
#[path = "chain_feed_f4_tests.rs"]
mod f4_tests;
