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
//!    `hasMore`, at most [`PAGE_CAP`] pages a pass. Nothing reads the feed
//!    between passes, and the daemon runs no timer of its own for it.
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
//!    (another 4xx, `refused`). The status code decides, never a body's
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
//!    next pass reads again from the stored cursor. No pull sleeps or waits
//!    on a `Retry-After`: the next pass is the retry.
//!
//! `serve` holds no puller and reads no feed; neither does a daemon with
//! `CHAINTRACKS_URL=off`. A daemon with the served pass turned off
//! (`BROADCAST_RECONCILE=0`) reads no page and stores the state `passOff`.
//!
//! # Load
//!
//! One page request per pass, plus one per further page while the journal
//! answers `hasMore`: at the default interval 1,440 a day. The header
//! service is read beyond the feed only when an envelope names a tracked
//! transaction: its tip and the heights of the named transactions' proofs.
//! With the feed pulled, the daemon's pass keeps no ring of tips and
//! rereads no mined row: a proof is fetched only for a word whose root the
//! event's recheck found gone.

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
    /// started (before the first pull, while a pull reads pages, or after a
    /// pull that reached the page cap with `hasMore`). `following`: the
    /// last pull read to `hasMore: false`, so the host is caught up as of
    /// `updatedAt`. `reconnecting`: the last pull could not look (its
    /// failure is `lastError`) and the next pass reads again. `stopped`: a
    /// stop fault (`fault`); no pull until the daemon restarts. `passOff`:
    /// the served pass the pull rides is turned off
    /// (`BROADCAST_RECONCILE=0`), so no page is read.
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

async fn write_status(storage: &StorageSqlx, status: &FeedStatus) {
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
        tracing::warn!(error = %e, "chain feed: the status was not stored");
    }
}

/// Why one pull ended short of the journal's end.
enum Leg {
    /// Stop here and report: no later pull until the daemon restarts.
    Stop(FeedFault),
    /// Could not look: this pull fails, the next pass reads again from the
    /// stored cursor.
    Transient(String),
}

/// What one pull did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullReport {
    /// Page requests made (0 once the feed has stopped).
    pub pages: usize,
    /// Envelopes delivered.
    pub delivered: u64,
}

/// The daemon's reader of the header service's feed: its base, its client
/// and the status it serves. The served pass calls [`FeedPuller::pull`]
/// before its tick; nothing else reads the feed, and nothing runs between
/// passes.
pub struct FeedPuller {
    base: String,
    client: reqwest::Client,
    status: FeedStatus,
    /// The last pull failed transiently: the next pull counts as a
    /// reconnect.
    retrying: bool,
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
    /// pulls; `passOff` when it is turned off (`BROADCAST_RECONCILE=0`), and
    /// then no page is read. Opening reads no page.
    pub async fn open<C: Clock>(
        base: &str,
        storage: &StorageSqlx,
        clock: &C,
        pass_runs: bool,
    ) -> Self {
        let base = base.trim_end_matches('/').to_string();
        let cursor = match tracker_host::feed_cursor(storage).await {
            Ok(c) => c.to_string(),
            Err(e) => {
                tracing::warn!(error = %e, "chain feed: the stored cursor was not read; the next pull reads it again");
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
            },
            base,
            client: page_client(PAGE_TIMEOUT),
            retrying: false,
        };
        write_status(storage, &puller.status).await;
        puller
    }

    /// The same puller with another whole-request timeout.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.client = page_client(timeout);
        self
    }

    /// The status as last stored.
    #[must_use]
    pub fn status(&self) -> &FeedStatus {
        &self.status
    }

    /// One pull: a page from the stored cursor, more only while the page
    /// says `hasMore`, up to [`PAGE_CAP`]. A stop fault ends every later
    /// pull with no request; a transient failure ends this one, and the
    /// next pull reads again from the stored cursor. The status is stored
    /// after every delivery and once at the end.
    pub async fn pull<V: WalletServices + ?Sized, C: Clock>(
        &mut self,
        storage: &StorageSqlx,
        services: &V,
        clock: &C,
        opts: &TickOptions,
    ) -> PullReport {
        let mut report = PullReport::default();
        if self.status.state == "stopped" {
            return report;
        }
        if self.retrying {
            self.status.reconnects += 1;
        }
        let ended = match tracker_host::feed_cursor(storage).await {
            Ok(cursor) => {
                self.status.cursor = cursor.to_string();
                self.status.state = "replaying".into();
                self.read_pages(storage, services, clock, opts, &mut report)
                    .await
            }
            Err(e) if crate::store::is_store_busy(&e) => {
                Err(Leg::Transient(format!("the stored cursor: {e}")))
            }
            Err(e) => Err(self.fault("decode", None, format!("the stored cursor: {e}"))),
        };
        match ended {
            Ok(true) => {
                self.status.state = "following".into();
                self.retrying = false;
            }
            Ok(false) => {
                self.status.state = "replaying".into();
                self.retrying = false;
            }
            Err(Leg::Transient(e)) => {
                tracing::warn!(
                    cursor = %self.status.cursor,
                    error = %e,
                    "chain feed: this pass's pull could not look; the next pass reads again from the stored cursor"
                );
                self.status.last_error = Some(e);
                self.status.state = "reconnecting".into();
                self.retrying = true;
            }
            Err(Leg::Stop(fault)) => {
                tracing::error!(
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
        self.status.updated_at = clock.now();
        write_status(storage, &self.status).await;
        report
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
    /// its body's words: 410 is a cursor below the service's floor, 409 one
    /// ahead of its tail, any other 4xx a refused request (a 429 among
    /// them: nothing on this route answers one); each stops. A 5xx or
    /// anything else could not look.
    async fn refusal(&self, resp: reqwest::Response) -> Leg {
        let code = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let detail = format!("HTTP {}: {}", code.as_u16(), body.trim());
        match code.as_u16() {
            410 => self.fault("cursorExpired", None, detail),
            409 => self.fault("cursorAhead", None, detail),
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
        write_status(storage, &self.status).await;
        for moved in &delivery.moved {
            tracing::info!(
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

    /// The pages from the stored cursor while `hasMore`, at most
    /// [`PAGE_CAP`]: `true` once a page said `hasMore: false`.
    async fn read_pages<V: WalletServices + ?Sized, C: Clock>(
        &mut self,
        storage: &StorageSqlx,
        services: &V,
        clock: &C,
        opts: &TickOptions,
        report: &mut PullReport,
    ) -> std::result::Result<bool, Leg> {
        while report.pages < PAGE_CAP {
            let since = self.status.cursor.clone();
            let url = format!("{}/events?since={since}", self.base);
            report.pages += 1;
            let resp = self
                .client
                .get(&url)
                .send()
                .await
                .map_err(|e| Leg::Transient(format!("GET /events: {e}")))?;
            if !resp.status().is_success() {
                return Err(self.refusal(resp).await);
            }
            let body = resp
                .bytes()
                .await
                .map_err(|e| Leg::Transient(format!("GET /events: the body: {e}")))?;
            let page: Page = match serde_json::from_slice(&body) {
                Ok(page) => page,
                Err(e) => return Err(self.fault("decode", None, format!("a page: {e}"))),
            };
            for item in &page.events {
                let before = self.status.delivered;
                self.deliver(storage, services, clock, opts, item).await?;
                report.delivered += self.status.delivered - before;
            }
            if !page.has_more {
                return Ok(true);
            }
            if page.events.is_empty() || self.status.cursor == since {
                return Err(Leg::Transient(format!(
                    "a page at {since} said hasMore and moved no cursor"
                )));
            }
        }
        Ok(false)
    }
}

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
