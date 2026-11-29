//! The feed's status, as the daemon stores it in `tracker_meta` and
//! `GET /chain-feed` serves it (#618), and the fault a pull stopped on.

use anyhow::Result;
use bsv_wallet_toolbox::StorageSqlx;
use serde::{Deserialize, Serialize};

use crate::tracker_host;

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
pub(super) async fn write_status(storage: &StorageSqlx, status: &FeedStatus, tenant: Option<u16>) {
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
