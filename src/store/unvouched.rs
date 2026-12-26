//! The heights the tracker's ring of tips does not vouch for (#799), and the
//! blocks its `mined` rows are in.
//!
//! One key of `tracker_meta` holds a JSON array of heights, each once. A row's
//! word and its height's record are one write, and so are the ring and what it
//! vouches for. The array holds what was proven since the ring was last
//! written, so a wallet whose passes run keeps a height or two; and it is
//! never longer than [`MOST`], whatever runs.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use sqlx::{Executor, Sqlite, SqliteConnection};

/// The heights kept at most. An array this long has no room to name one more,
/// so its highest is a floor: every height at or above it is unvouched. A full
/// one is about 7 KB (six digits and a comma each), read and written where a
/// row turns `mined` at a height it does not hold, and it is what one pass
/// looks at, at most: 32 groups of 32 headers.
pub const MOST: usize = 1024;

const KEY: &str = "tips_unvouched";

/// The condition that a row of `tracker_states` is `mined` at one of the
/// heights bound as a JSON array.
pub const MINED_AT_ONE_OF: &str = "(word = 'mined' AND height IN (SELECT value FROM json_each(?)))";

/// A height the tracker's `mined` rows are at, with the hash of the header
/// they keep; none where two of them keep different ones, or one keeps none.
pub type MinedBlock = (u32, Option<String>);

/// The heights the ring does not vouch for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unvouched(BTreeSet<u32>);

impl Unvouched {
    /// The heights recorded; none on a store that never recorded one.
    ///
    /// # Errors
    ///
    /// A failed read, or a value that is no array of heights.
    pub async fn read<'e, E: Executor<'e, Database = Sqlite>>(executor: E) -> Result<Self> {
        let stored: Option<String> =
            sqlx::query_scalar("SELECT value FROM tracker_meta WHERE key = ?")
                .bind(KEY)
                .fetch_optional(executor)
                .await?;
        Ok(match stored {
            Some(stored) => Self(serde_json::from_str(&stored)?),
            None => Self::default(),
        })
    }

    async fn write(&self, conn: &mut SqliteConnection) -> Result<()> {
        sqlx::query(
            "INSERT INTO tracker_meta (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(KEY)
        .bind(serde_json::to_string(&self.0)?)
        .execute(conn)
        .await?;
        Ok(())
    }

    /// The height at and above which every one is unvouched, once the array is
    /// full.
    #[must_use]
    pub fn floor(&self) -> Option<u32> {
        self.0.last().copied().filter(|_| self.0.len() >= MOST)
    }

    /// Whether no height is recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the ring does not vouch for `height`.
    #[must_use]
    pub fn holds(&self, height: u32) -> bool {
        self.0.contains(&height) || self.floor().is_some_and(|floor| height >= floor)
    }

    /// Record `height`; `false` where it was held. In a full array it takes the
    /// place of the highest, and the floor comes down to the next one: more is
    /// unvouched than was, never less.
    fn add(&mut self, height: u32) -> bool {
        if self.holds(height) {
            return false;
        }
        self.0.insert(height);
        if self.0.len() > MOST {
            self.0.pop_last();
        }
        true
    }

    /// The blocks of the `mined` rows at these heights and at `more`, the
    /// lowest first.
    ///
    /// # Errors
    ///
    /// The executor's `sqlx::Error`.
    pub async fn blocks<'e, E: Executor<'e, Database = Sqlite>>(
        &self,
        executor: E,
        more: &[u32],
    ) -> Result<Vec<MinedBlock>> {
        let heights: BTreeSet<u32> = self.0.iter().chain(more).copied().collect();
        let which = format!("{MINED_AT_ONE_OF} OR (word = 'mined' AND height >= ?)");
        let sql = blocks_where(&which, "ASC");
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(serde_json::to_string(&heights)?)
            .bind(self.floor().map_or(i64::MAX, i64::from))
            .fetch_all(executor)
            .await?)
    }
}

/// The row of `txid` is being written `mined` in the block `hash` at `height`:
/// unless it reads so already, the ring does not vouch for that height. In the
/// caller's write, ahead of the row's.
///
/// # Errors
///
/// A failed read or write.
pub async fn record_on(
    conn: &mut SqliteConnection,
    txid: &str,
    height: u32,
    hash: &str,
) -> Result<()> {
    let reads_so: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM tracker_states \
                        WHERE txid = ? AND word = 'mined' AND height = ? AND header_hash = ?)",
    )
    .bind(txid)
    .bind(height)
    .bind(hash)
    .fetch_one(&mut *conn)
    .await?;
    if reads_so {
        return Ok(());
    }
    let mut recorded = Unvouched::read(&mut *conn).await?;
    if recorded.add(height) {
        recorded.write(conn).await?;
    }
    Ok(())
}

/// In the write of the ring: forget each recorded height no `mined` row is at
/// any more, and each whose rows all keep the hash `stand` found there. What
/// was not looked at, or another writer turned `mined` since that look, stays
/// recorded, by its height or its hash. A height of `replaced` a row still
/// reads `mined` at (one held as stored) is recorded.
///
/// # Errors
///
/// A failed read or write.
pub async fn vouch_on(
    conn: &mut SqliteConnection,
    stand: &[(u32, String)],
    replaced: &[u32],
) -> Result<()> {
    let recorded = Unvouched::read(&mut *conn).await?;
    if recorded.is_empty() && replaced.is_empty() {
        return Ok(());
    }
    let stand: BTreeMap<u32, &String> = stand.iter().map(|(at, hash)| (*at, hash)).collect();
    let blocks = recorded.blocks(&mut *conn, replaced).await?;
    let unseen = blocks
        .into_iter()
        .filter(|(height, kept)| kept.is_none() || kept.as_ref() != stand.get(height).copied());
    // The lowest of them: where there are more, the last kept is the floor.
    let left = Unvouched(unseen.map(|(height, _)| height).take(MOST).collect());
    if left != recorded {
        left.write(conn).await?;
    }
    Ok(())
}

/// The blocks of the `mined` rows above `floor` when one is given, the highest
/// first.
///
/// # Errors
///
/// The reader's `sqlx::Error`.
pub async fn mined_blocks_above<'e, E: Executor<'e, Database = Sqlite>>(
    executor: E,
    floor: Option<u32>,
) -> Result<Vec<MinedBlock>> {
    let sql = blocks_where("word = 'mined' AND height > ?", "DESC");
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(floor.map_or(-1, i64::from))
        .fetch_all(executor)
        .await?)
}

/// The read of a [`MinedBlock`] for each height the rows of `which` are at.
fn blocks_where(which: &str, order: &str) -> String {
    format!(
        "SELECT height, CASE WHEN COUNT(DISTINCT header_hash) = 1 \
                              AND COUNT(header_hash) = COUNT(*) THEN MIN(header_hash) END \
         FROM tracker_states WHERE {which} GROUP BY height ORDER BY height {order}"
    )
}
