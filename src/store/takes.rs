//! A TAKE ONCE ON RECORD STAYS ON RECORD (#746). The wallet library writes every row
//! of its broadcast memory (`broadcast_seen`) but a mined one as `rejected` for each
//! payment that a retire or an abort of its own ends, one that had failed before
//! too, and `invalid` over its request's word: where that a broadcaster took the
//! payment stood there alone, nothing would say it any more. The door
//! ([`crate::retire_guard::door`]) and a release write it down here first, in this wallet's own table (`refusal_hold_meta`,
//! `taken:<txid>`, the time of the take), which no road deletes from.

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WriteOne};
use sqlx::SqlitePool;

/// Broadcast-memory rows that are an accepting word (`accepted`) or more
/// (`seen`, `mined`), from any provider or the chain index. `handed` counts
/// too: the wallet library renames every `accepted` row an older version
/// wrote to `handed` the first time it opens the store, so for a payment
/// made before the upgrade `handed` may be the only record of the take.
/// Since then it says a broadcaster took the post without naming this
/// transaction. Either way the bytes are out there, and retiring the payment
/// could spend its coins twice.
pub const MEMORY: [&str; 4] = ["accepted", "handed", "seen", "mined"];

/// Request statuses the toolbox writes only once a broadcaster accepted the
/// transaction or a status source held it (`unmined`; the legacy `callback`
/// and `unconfirmed`), or a proof landed (`completed`).
/// `unfail` is a request the library is looking at again. That was once
/// always a proof in hand; it no longer is (a payment presented again, a
/// coin's re-check). It stays listed: a guard keeps what it cannot rule out,
/// so a payment being looked at again is never retired under the look.
pub const REQUEST: [&str; 5] = ["unmined", "callback", "unconfirmed", "completed", "unfail"];

/// Write down when each payment of `txids` was last taken, by what the call to come
/// writes over: the broadcast memory's rows, and the word of its request, which says
/// no time and is taken for as late as it can be, a second ago. Nothing where neither
/// says a take.
///
/// # Errors
///
/// A failed read or write: the call that would erase them is not to be made then.
pub async fn save(storage: &StorageSqlx, txids: &[String]) -> Result<()> {
    let (pool, asked) = (storage.pool(), serde_json::to_string(txids)?);
    let mut taken: Vec<(String, i64)> = sqlx::query_as(
        "SELECT txid, unixepoch('now') - 1 FROM proven_tx_reqs \
         WHERE txid IN (SELECT value FROM json_each(?1)) \
           AND status IN (SELECT value FROM json_each(?2))",
    )
    .bind(&asked)
    .bind(serde_json::to_string(&REQUEST)?)
    .fetch_all(pool)
    .await?;
    if super::has_column(pool, "broadcast_seen", "seen_at").await? {
        let memory: Vec<(String, i64)> = sqlx::query_as(
            "SELECT txid, COALESCE(MAX(unixepoch(seen_at)), 0) FROM broadcast_seen \
             WHERE txid IN (SELECT value FROM json_each(?1)) \
               AND status IN (SELECT value FROM json_each(?2)) GROUP BY txid",
        )
        .bind(&asked)
        .bind(serde_json::to_string(&MEMORY)?)
        .fetch_all(pool)
        .await?;
        taken.extend(memory);
    }
    if taken.is_empty() {
        return Ok(());
    }
    super::refusal_hold::ensure_schema(storage).await?;
    for (txid, at) in taken {
        sqlx::query(
            "INSERT INTO refusal_hold_meta (key, value) VALUES ('taken:' || ?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value \
             WHERE CAST(excluded.value AS INTEGER) > CAST(value AS INTEGER)",
        )
        .bind(txid)
        .bind(at.to_string())
        .write_on(storage)
        .await?;
    }
    Ok(())
}

/// When `txid` was last taken, where that was written down ([`save`]): a store with
/// no such table says nothing.
///
/// # Errors
///
/// A failed read.
pub async fn saved(reader: &SqlitePool, txid: &str) -> Result<Option<i64>> {
    if !super::has_column(reader, "refusal_hold_meta", "key").await? {
        return Ok(None);
    }
    Ok(sqlx::query_scalar(
        "SELECT CAST(value AS INTEGER) FROM refusal_hold_meta WHERE key = 'taken:' || ?",
    )
    .bind(txid)
    .fetch_optional(reader)
    .await?)
}
