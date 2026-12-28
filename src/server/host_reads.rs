//! Host responses as functions of their individual store reads. Tests can
//! reach a later read while all earlier reads succeed.

use std::future::Future;

use anyhow::Result;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bsv_wallet_toolbox::StorageSqlx;
use serde_json::{json, Value};

use crate::chain_feed::{FeedPauses, FeedStatus};
use crate::receive_door::Standing;

/// The stored tracker word, mined height and pending re-ask.
type StoredWord = (String, Option<bsv_tracker::Height>, Option<String>);
/// The stored proof's Merkle root and height.
type StoredProof = (String, i64);

/// The three reads that determine a chain-feed response.
pub(super) trait ChainFeedReads: Sync {
    /// The feed's last status, if it has run here.
    fn status(&self) -> impl Future<Output = Result<Option<FeedStatus>>> + Send;
    /// The last envelope delivered, or zero at birth.
    fn cursor(&self) -> impl Future<Output = Result<u64>> + Send;
    /// The number of frozen outpoints.
    fn frozen(&self) -> impl Future<Output = Result<u64>> + Send;
}

/// The three reads that determine a transaction-word response.
pub(super) trait TxReads: Sync {
    /// The last stored tracker word, if it holds one for this transaction.
    fn word(&self, txid: &str) -> impl Future<Output = Result<Option<StoredWord>>> + Send;
    /// The proof used as evidence for a mined word.
    fn proof(&self, txid: &str) -> impl Future<Output = Result<Option<StoredProof>>> + Send;
    /// The hint tier of a stale word, if present.
    fn tier(&self, txid: &str) -> impl Future<Output = Result<Option<&'static str>>> + Send;
    /// The open refusal hold of this transaction, if any.
    fn held(&self, txid: &str) -> impl Future<Output = Result<Option<HeldRow>>> + Send;
    /// Where a received payment no broadcaster took stands
    /// ([`crate::receive_door::standing`]).
    fn received(&self, txid: &str) -> impl Future<Output = Result<Option<Standing>>> + Send;
}

/// An open refusal hold: when it was opened (unix seconds), its road and
/// its reason.
type HeldRow = (i64, String, String);

/// Production reads from the wallet's existing storage handle.
pub(super) struct StoreReads<'a> {
    /// The same reader pool the host routes used before extracting the reads.
    pub(super) storage: &'a StorageSqlx,
}

impl ChainFeedReads for StoreReads<'_> {
    async fn status(&self) -> Result<Option<FeedStatus>> {
        crate::chain_feed::read_status(self.storage).await
    }

    async fn cursor(&self) -> Result<u64> {
        crate::tracker_host::feed_cursor(self.storage).await
    }

    async fn frozen(&self) -> Result<u64> {
        crate::tracker_host::frozen_count(self.storage).await
    }
}

impl TxReads for StoreReads<'_> {
    async fn word(&self, txid: &str) -> Result<Option<StoredWord>> {
        crate::tracker_host::stored_word(self.storage, txid).await
    }

    async fn proof(&self, txid: &str) -> Result<Option<StoredProof>> {
        crate::store::stored_proof(self.storage.pool(), txid).await
    }

    async fn tier(&self, txid: &str) -> Result<Option<&'static str>> {
        crate::tracker_host::stored_tier(self.storage, txid).await
    }

    async fn held(&self, txid: &str) -> Result<Option<HeldRow>> {
        crate::store::refusal_hold::open_hold_of(self.storage.pool(), txid).await
    }

    async fn received(&self, txid: &str) -> Result<Option<Standing>> {
        crate::receive_door::standing(self.storage, txid).await
    }
}

/// Read the feed fields in their original order, preserving every error
/// type; the status as the process's pauses serve it (`pauses`).
async fn read_feed(reads: &impl ChainFeedReads, pauses: Option<&FeedPauses>) -> Result<Value> {
    let status = reads.status().await?;
    let now = bsv_tracker::Clock::now(&crate::tracker_host::SystemClock);
    let status = crate::chain_feed::served(status, pauses, now);
    let cursor = reads.cursor().await?;
    let frozen = reads.frozen().await?;
    Ok(json!({
        "status": status,
        "cursor": cursor.to_string(),
        "frozenCount": frozen,
    }))
}

/// Answer a chain-feed request through its one store-fault site.
pub(super) async fn answer_chain_feed(
    reads: &impl ChainFeedReads,
    pauses: Option<&FeedPauses>,
) -> Response {
    match read_feed(reads, pauses).await {
        Ok(body) => Json(body).into_response(),
        Err(e) => super::host_route_fault(&e, "ERR_CHAIN_FEED"),
    }
}

/// Read the last tick's stored word and, for `mined`, the proof's root and
/// height, preserving the absent-word short circuit. The next tick corrects
/// a dead row without a path when the toolbox holds a proof whose root
/// checks, within the shared adoption bound. The spend door's reading
/// replays that proof at each call (`tracker_host::read_creators`).
async fn read_word(reads: &impl TxReads, txid: &str) -> Result<Option<Value>> {
    let Some((word, height, reask)) = reads.word(txid).await? else {
        return Ok(None);
    };
    let evidence = if word == "mined" {
        reads
            .proof(txid)
            .await?
            .map(|(root, height)| json!({ "root": root, "height": height }))
    } else {
        None
    };
    let tier = reads.tier(txid).await?;
    let mut body = json!({
        "txid": txid,
        "word": word,
        "height": height,
        "reask": reask,
        "evidence": evidence,
    });
    if let Some(tier) = tier {
        body["tier"] = json!(tier);
    }
    if let Some((since, road, reason)) = reads.held(txid).await? {
        body["held"] = json!({ "since": since, "road": road, "reason": reason });
    }
    if let Some(stands) = reads.received(txid).await? {
        body["received"] = json!({ "state": stands.state(), "message": stands.message() });
    }
    Ok(Some(body))
}

/// Validate a transaction id and answer through the one store-fault site.
pub(super) async fn answer_tx_word(reads: &impl TxReads, txid: &str) -> Response {
    let txid = txid.trim().to_ascii_lowercase();
    if txid.len() != 64 || !txid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "code": "VALIDATION_ERROR", "message": "txid must be 64 hex characters" }),
            ),
        )
            .into_response();
    }
    match read_word(reads, &txid).await {
        Ok(Some(body)) => Json(body).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "code": "NOT_FOUND", "message": format!("no word stored for {txid}") })),
        )
            .into_response(),
        Err(e) => super::host_route_fault(&e, "ERR_TX_WORD"),
    }
}

/// The open refusal holds' fields of `GET /health`: how many, their sum,
/// the default basket as it stands (its spendable sum, less any coin an
/// open hold lists, plus the held sum)
/// and whether the held sum is at the error line's share
/// (`refusal_hold::past_share`). Zeros with no hold open: the basket is
/// then not read.
async fn read_health(storage: &StorageSqlx) -> Result<Value> {
    let sums = crate::store::refusal_hold::beaten::sums(storage.pool()).await?;
    let (open, held) = sums.all();
    let basket = if open == 0 {
        0
    } else {
        crate::store::refusal_hold::basket_beside_holds(storage.pool()).await? + held
    };
    let mut holds = json!({
        "open": open,
        "satoshis": held,
        "basketSatoshis": basket,
        "pastShare": crate::refusal_hold::past_share(held, basket),
    });
    if sums.change > 0 {
        holds["changeSatoshis"] = json!(sums.change);
    }
    if open > 0 {
        let now = chrono::Utc::now().timestamp();
        let rows = crate::store::refusal_hold::beside::listed_holds(storage.pool(), now).await?;
        holds["holds"] = rows
            .iter()
            .map(|h| {
                json!({
                    "txid": h.txid, "road": h.road, "since": h.opened_at,
                    "heldSatoshis": h.held_satoshis,
                })
            })
            .collect();
    }
    Ok(json!({"healthy": true, "service": "bsv-wallet", "refusalHolds": holds}))
}

/// Answer a health request through the host routes' one store-fault site.
pub(super) async fn answer_health(storage: &StorageSqlx) -> Response {
    match read_health(storage).await {
        Ok(body) => Json(body).into_response(),
        Err(e) => super::host_route_fault(&e, "ERR_HEALTH"),
    }
}

// The host routes' handlers (not BRC-100): the router serves them.

/// GET /health (not BRC-100, beside `/chain-feed` and behind its auth):
/// the wallet's health and its open refusal holds
/// (`crate::refusal_hold`): `{healthy, service, refusalHolds: {open,
/// satoshis, basketSatoshis, pastShare}}`, `refusalHolds` always present. With
/// a hold open, `refusalHolds.holds` lists each one, `{txid, road, since,
/// heldSatoshis}`: a refused payment's, or a beaten one's (road `beaten`); and
/// `refusalHolds.changeSatoshis`, when there is any, is the change the beaten
/// ones' families made, in neither sum (#790).
/// Read on the reader without a write: a write lock held elsewhere leaves
/// it answering; a store busy for reads is 503 `STORE_BUSY`.
pub(super) async fn health(
    axum::extract::State(wallet): axum::extract::State<super::handlers::WalletState>,
) -> Response {
    answer_health(wallet.storage()).await
}

/// GET /permission-audit — every permissioned request since start or reset.
pub(super) async fn permission_audit() -> Json<serde_json::Value> {
    let entries = super::audit::snapshot();
    Json(json!({ "count": entries.len(), "entries": entries }))
}

/// GET /chain-feed — the feed's stored status and cursor (`chain_feed`).
/// `{"status": null}` where no feed ran (`serve`, or `CHAINTRACKS_URL=off`).
/// While a pause of the process stands, `paused` with its one
/// `pausedUntil`, whichever tenant met it (#710); once none stands, a
/// stored `paused` row is served as the state it held before the pause,
/// with no `pausedUntil` (#710, lane F4).
pub(super) async fn chain_feed_status(
    axum::extract::State(wallet): axum::extract::State<super::handlers::WalletState>,
    axum::Extension(config): axum::Extension<super::ServerConfig>,
) -> Response {
    answer_chain_feed(
        &StoreReads {
            storage: wallet.storage(),
        },
        config.feed.pauses.as_deref(),
    )
    .await
}

/// GET /tx/{txid} — the tracker's stored word for one transaction
/// (`tracker_host::stored_word`): `{txid, word, height, reask, evidence}`.
/// `evidence` is, for a `mined` word, the stored proof's root and height
/// (the toolbox's `proven_txs` row the spend gate reads), else `null`. A
/// `stale` word adds `tier`, the word its hints alone give (`announced`,
/// `seen`: the status before its proof, read as "confirming"), and its
/// `reask` carries the re-ask the reorg left (`reorg@<height>`, the word's own height). Ruling 7b (b) of 2026-10-20 20:1xZ
/// (bsv-stack-lean `docs/DECISIONS-2026-10-19.md` section 8c). A view for
/// a person or an agent; nothing is decided from it. A held refused payment
/// (its refusal hold open, `crate::refusal_hold`) adds `held`: `{since, road,
/// reason}`; absent otherwise. 404 when the tracker holds no word for the
/// txid.
pub(super) async fn tx_word(
    axum::extract::State(wallet): axum::extract::State<super::handlers::WalletState>,
    axum::extract::Path(txid): axum::extract::Path<String>,
) -> Response {
    answer_tx_word(
        &StoreReads {
            storage: wallet.storage(),
        },
        &txid,
    )
    .await
}

/// POST /permission-audit/reset — call immediately before the flow you measure.
pub(super) async fn permission_audit_reset() -> Json<serde_json::Value> {
    super::audit::reset();
    Json(json!({ "ok": true }))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod hold_doors_tests;
