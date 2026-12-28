//! The store of the table: one a worker, each pair of states planted in it by
//! the writers that make such a state, kept beside it, and put back before each
//! road. A copy of the file and an open for each cell cost three times the road.

use super::state::{Hold, Place, Rival, State, Status, Word};
use super::*;
use crate::store::refusal_hold::beaten::BEATEN;

use sqlx::{ConnectOptions, SqliteConnection};

/// `tracker_host::MAX_ASKS_PER_TX`, which the library keeps to itself: a row
/// asked fewer times reads as asked for still, and its cells go red.
pub(super) const ASKED_OUT: i64 = 16;

/// The block of a child's competitor that stands at the depth or was replaced.
const CHILDS_RIVAL_AT: u32 = 940;

/// A transaction that takes a coin of a payment, and its block.
struct Taker {
    txid: String,
    raw: Vec<u8>,
    height: u32,
    replaced: bool,
}

/// The path of both of `takers`, the two transactions of one block.
fn in_one_block(takers: &[Taker; 2]) -> bsv_sdk::transaction::MerklePath {
    let leaves = [0, 1].map(|at: usize| {
        bsv_sdk::transaction::MerklePathLeaf::new_txid(at as u64, takers[at].txid.parse().unwrap())
    });
    bsv_sdk::transaction::MerklePath::new(takers[0].height, vec![leaves.into()]).unwrap()
}

/// A pair of states: the payment asked about, and what is built on it.
pub(super) type Pair = (State, Option<State>);

pub(super) struct Bench {
    pub(super) b: Beaten,
    /// The rows of the payment and of what is built on it.
    pub(super) parent_row: i64,
    pub(super) child_row: i64,
    /// A connection of its own, which keeps the snapshots.
    keeper: SqliteConnection,
    /// The snapshot the store was last put back to or kept as, and SQLite's
    /// count of what other connections have written since the keeper opened.
    stands: Option<(Kept, i64)>,
}

/// Which snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kept {
    /// The two payments signed and posted to nobody.
    Bare,
    /// The pair planted.
    Pair,
    /// The same, after a road that kept it.
    Driven,
}

pub(super) async fn write(storage: &StorageSqlx, sql: &'static str, txid: &str) {
    sqlx::query(sql).bind(txid).write_on(storage).await.unwrap();
}

/// `txid` failed, its request `invalid`.
pub(super) async fn failed(storage: &StorageSqlx, txid: &str) {
    for sql in [
        "UPDATE transactions SET status = 'failed' WHERE txid = ?",
        "UPDATE proven_tx_reqs SET status = 'invalid' WHERE txid = ? AND status <> 'doubleSpend'",
    ] {
        write(storage, sql, txid).await;
    }
}

/// The coins `txid` spends given back in their columns.
pub(super) async fn flipped(storage: &StorageSqlx, txid: &str) {
    write(
        storage,
        "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE spent_by = \
           (SELECT transaction_id FROM transactions WHERE txid = ?)",
        txid,
    )
    .await;
}

pub(super) async fn refused(storage: &StorageSqlx, txid: &str) {
    answered_on_record(storage, txid, ARCADE, "465", true).await;
}

/// The post record of `txid`: `answer` of the broadcaster, and a post since
/// that nobody reported.
async fn masked(storage: &StorageSqlx, txid: &str, answer: &str) {
    answered_on_record(storage, txid, ARCADE, answer, false).await;
    write(
        storage,
        "UPDATE proven_tx_reqs SET history = json_set(history, '$.posts.dirty', json('true')) \
         WHERE txid = ?",
        txid,
    )
    .await;
}

/// The post record of `txid`: `answer` of one broadcaster, and `other` of a
/// second, each with whether it keeps nothing.
async fn two_answered(
    storage: &StorageSqlx,
    txid: &str,
    answer: Option<&str>,
    other: Option<&str>,
) {
    let word = |answer: Option<&str>| serde_json::json!({"answer": answer, "keepsNothing": answer == Some("465")});
    let posts = serde_json::json!({"dirty": false,
        "words": {ARCADE: word(answer), "TAAL": word(other)}});
    sqlx::query(
        "UPDATE proven_tx_reqs SET history = json_set(history, '$.posts', json(?)) WHERE txid = ?",
    )
    .bind(posts.to_string())
    .bind(txid)
    .write_on(storage)
    .await
    .unwrap();
}

/// The note of the one post of `txid`, answered `word`, on a request with no
/// post record: a payment of a version from before the library kept one.
async fn noted(storage: &StorageSqlx, txid: &str, word: Word) {
    use crate::test_support::posts::{result, Said};
    let said = match word {
        Word::Unanswered => Said::Silent,
        _ => Said::Refused,
    };
    let mut answer = result(ARCADE, txid, said);
    let one = &mut answer.txid_results[0];
    match word {
        Word::Took => {
            one.status = "success".to_string();
            answer.status = "success".to_string();
        }
        Word::Contends => (one.status, one.double_spend) = ("doubleSpend".to_string(), true),
        Word::Orphan => (one.status, one.orphan_mempool) = ("error".to_string(), true),
        _ => {}
    }
    let note = serde_json::json!({"what": "processActionPost", "when": two_hours_ago(),
        "reqStatus": "sending", "attempts": 0, "words": [answer]});
    only_note(storage, txid, &note).await;
}

/// The tracker's row of `txid`: `word`, and the take it was told of at `at`.
async fn tracked(storage: &StorageSqlx, txid: &str, word: &str, at: i64) {
    let hint = serde_json::json!([{"source": "arcade", "status": "accepted", "observed": at}]);
    sqlx::query(
        "INSERT INTO tracker_states (txid, word, hints) VALUES (?1, ?2, ?3) \
         ON CONFLICT(txid) DO UPDATE SET word = excluded.word, hints = excluded.hints",
    )
    .bind(txid)
    .bind(word)
    .bind(hint.to_string())
    .write_on(storage)
    .await
    .unwrap();
}

fn two_hours_ago() -> String {
    (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339()
}

/// The same as the releases 0.13.1 to 0.13.10 of the library left it.
async fn hinted(storage: &StorageSqlx, txid: &str, word: Word) {
    let outcome = match word {
        Word::Refused => "invalidTx",
        Word::Contends => "doubleSpend",
        Word::Orphan => "orphanMempool",
        _ => "serviceError",
    };
    let note = serde_json::json!({"what": "immediateBroadcastHint", "when": two_hours_ago(),
        "outcome": outcome, "attempts": 1, "words": [format!("{ARCADE}: error [{outcome}]")],
        "nextReaskMinutes": 2});
    only_note(storage, txid, &note).await;
}

/// `note` alone on the request of `txid`, with no post record.
async fn only_note(storage: &StorageSqlx, txid: &str, note: &serde_json::Value) {
    sqlx::query(
        "UPDATE proven_tx_reqs SET history = json_set(json_remove(history, '$.posts'), \
           '$.notes', json_array(json(?))) WHERE txid = ?",
    )
    .bind(note.to_string())
    .bind(txid)
    .write_on(storage)
    .await
    .unwrap();
}

/// As a retire of this wallet's under `release` leaves the record.
async fn marked_retired(storage: &StorageSqlx, txid: &str) {
    write(
        storage,
        "UPDATE proven_tx_reqs SET history = json_set(history, \
           CASE WHEN json_type(history, '$.posts') = 'object' THEN '$.posts.retired' \
             ELSE '$.retired' END, json('true')) \
         WHERE txid = ?",
        txid,
    )
    .await;
}

impl Bench {
    pub(super) async fn new() -> Self {
        let b = Beaten::owned_by(&key().public_key().to_hex(), false, 1).await;
        b.storage.index_inputs_again().await.unwrap();
        // The tables the roads make as they need them.
        b.storage.adopt_locked_inputs().await.unwrap();
        crate::tracker_host::feed_cursor(&b.storage).await.unwrap();
        let row = |txid: String| {
            let pool = b.storage.pool().clone();
            async move {
                let row =
                    sqlx::query_scalar("SELECT transaction_id FROM transactions WHERE txid = ?");
                row.bind(txid).fetch_one(&pool).await.unwrap()
            }
        };
        let (parent_row, child_row) = (row(b.parent.clone()).await, row(b.child.clone()).await);
        let file: String =
            sqlx::query_scalar("SELECT file FROM pragma_database_list WHERE seq = 0")
                .fetch_one(b.storage.pool())
                .await
                .unwrap();
        let keeper = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(file)
            .foreign_keys(false)
            .pragma("synchronous", "OFF")
            .pragma("temp_store", "MEMORY");
        let keeper = keeper.connect().await.unwrap();
        let mut bench = Self {
            b,
            parent_row,
            child_row,
            keeper,
            stands: None,
        };
        bench.keep(Kept::Bare).await;
        bench
    }

    async fn run(&mut self, sql: String) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut self.keeper)
            .await
            .unwrap();
    }

    async fn tables(&mut self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT name FROM main.sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .fetch_all(&mut self.keeper)
        .await
        .unwrap()
    }

    /// Keep the store as it stands.
    pub(super) async fn keep(&mut self, kept: Kept) {
        let mut sql = String::from("BEGIN;");
        for table in self.tables().await {
            let copy = format!("temp.\"{kept:?}_{table}\"");
            sql += &format!(
                "DROP TABLE IF EXISTS {copy}; CREATE TABLE {copy} AS SELECT * FROM main.\"{table}\";"
            );
        }
        self.run(sql + "COMMIT;").await;
        self.stands = Some((kept, self.written().await));
    }

    /// SQLite's count of the writes of every connection but the keeper.
    async fn written(&mut self) -> i64 {
        sqlx::query_scalar("PRAGMA main.data_version")
            .fetch_one(&mut self.keeper)
            .await
            .unwrap()
    }

    /// Put the store back as it was kept; nothing to do where nobody wrote.
    pub(super) async fn put_back(&mut self, kept: Kept) {
        let now = Some((kept, self.written().await));
        if self.stands == now {
            return;
        }
        let copies: Vec<String> =
            sqlx::query_scalar("SELECT name FROM temp.sqlite_master WHERE type = 'table'")
                .fetch_all(&mut self.keeper)
                .await
                .unwrap();
        let mut sql = String::from("BEGIN IMMEDIATE;");
        for table in self.tables().await {
            sql += &format!("DELETE FROM main.\"{table}\";");
            let copy = format!("{kept:?}_{table}");
            if copies.contains(&copy) {
                sql += &format!("INSERT INTO main.\"{table}\" SELECT * FROM temp.\"{copy}\";");
            }
        }
        self.run(sql + "COMMIT;").await;
        self.stands = Some((kept, self.written().await));
    }

    /// What decides a walk from here: the words, holds, coins and post records
    /// of the store, without its clocks.
    pub(super) async fn digest(&mut self) -> String {
        let parts = [
            "SELECT group_concat(transaction_id || status, ';') FROM transactions",
            "SELECT group_concat(txid || status || COALESCE(history ->> '$.posts', '') \
               || COALESCE(history ->> '$.retired', ''), ';') FROM proven_tx_reqs",
            "SELECT group_concat(output_id || ',' || spendable || COALESCE(spent_by, '-'), ';') \
             FROM outputs",
            "SELECT group_concat(txid || road || COALESCE(ended_by, '-'), ';') FROM refusal_holds",
            "SELECT group_concat(txid || word, ';') FROM tracker_states",
        ];
        let mut out = String::new();
        for part in parts {
            let found: Option<String> = sqlx::query_scalar(part)
                .fetch_one(&mut self.keeper)
                .await
                .unwrap();
            out += &found.unwrap_or_default();
            out.push('|');
        }
        out
    }

    /// The store of `pair`, planted and kept.
    pub(super) async fn plant(&mut self, (parent, child): Pair) {
        self.put_back(Kept::Bare).await;
        let (p, c) = (self.b.parent.clone(), self.b.child.clone());
        if child.is_none() {
            flipped(&self.b.storage, &c).await;
            for sql in [
                "DELETE FROM outputs WHERE txid = ?",
                "DELETE FROM proven_tx_reqs WHERE txid = ?",
                "DELETE FROM tx_inputs WHERE txid = ?",
                "DELETE FROM transactions WHERE txid = ?",
            ] {
                write(&self.b.storage, sql, &c).await;
            }
        }
        self.state(&p, self.parent_row, parent, (parent, child))
            .await;
        if let Some(child) = child {
            self.state(&c, self.child_row, child, (parent, Some(child)))
                .await;
            if child.status == Status::Failed && child.hold != Hold::EndedCompetitor {
                // Only its bytes say what it is built on; its own coin it keeps locked.
                let sql = "UPDATE outputs SET spendable = 1, spent_by = NULL WHERE spent_by = \
                             (SELECT transaction_id FROM transactions WHERE txid = ?) \
                             AND output_id <> ?";
                let write = sqlx::query(sql).bind(&c).bind(self.b.coins[2].1);
                write.write_on(&self.b.storage).await.unwrap();
            }
        }
        self.first_opened_now().await;
        self.keep(Kept::Pair).await;
    }

    /// The store as the first open of this version finds it: what is on offer now was
    /// given back before it.
    pub(super) async fn first_opened_now(&self) {
        let s = &self.b.storage;
        crate::store::refusal_hold::ensure_schema(s).await.unwrap();
        sqlx::query(
            "DELETE FROM refusal_hold_meta WHERE key = 'offered_from' OR key LIKE 'given_back:%'",
        )
        .write_on(s)
        .await
        .unwrap();
        assert!(crate::store::on_offer::mark_first_open(s).await.unwrap());
    }

    /// `txid` in `state`, each fact by the writer that makes it.
    async fn state(&self, txid: &str, row: i64, state: State, pair: Pair) {
        let s = &self.b.storage;
        let now = chrono::Utc::now().timestamp();
        let words: Option<(&'static str, &'static str)> = match state.status {
            Status::Unsigned => {
                for sql in [
                    "DELETE FROM proven_tx_reqs WHERE txid = ?",
                    "DELETE FROM tx_inputs WHERE txid = ?",
                    "UPDATE outputs SET txid = NULL WHERE txid = ?",
                    "UPDATE transactions SET status = 'unsigned', txid = NULL, raw_tx = NULL \
                     WHERE txid = ?",
                ] {
                    write(s, sql, txid).await;
                }
                return;
            }
            Status::Unprocessed => Some(("unprocessed", "unprocessed")),
            Status::NoSend => Some(("nosend", "nosend")),
            Status::Unproven if state.place == Place::Request => Some(("unproven", "unmined")),
            Status::Unproven => Some(("unproven", "unsent")),
            Status::NonFinal => Some(("nonfinal", "nonfinal")),
            Status::Unfail => Some(("unfail", "unfail")),
            Status::Completed => Some(("completed", "completed")),
            Status::Sending | Status::Failed => None,
        };
        // A beaten one is found while it stands, and `completed` is written last.
        let set = |(tx, req): (&'static str, &'static str)| async move {
            for (sql, word) in [
                ("UPDATE transactions SET status = ? WHERE txid = ?", tx),
                ("UPDATE proven_tx_reqs SET status = ? WHERE txid = ?", req),
            ] {
                let write = sqlx::query(sql).bind(word).bind(txid);
                write.write_on(s).await.unwrap();
            }
        };
        let last = state.status == Status::Completed;
        if let Some(words) = words.filter(|_| !last) {
            set(words).await;
        }
        let held = !matches!(state.hold, Hold::None | Hold::Retired | Hold::EndedUnproven);
        match state.rival {
            _ if state.rival == Rival::None || state.unopened() => {
                if held {
                    hold_open(s, txid).await;
                }
            }
            Rival::Named => {
                self.recorded_beaten(txid).await;
                crate::refusal_hold::beaten::open(s, now).await.unwrap();
            }
            Rival::LetGoHeldBefore => {
                hold_open(s, txid).await;
                self.beaten_before(txid).await;
            }
            _ => self.beaten(txid, state, pair).await,
        }
        if state.status == Status::Failed {
            failed(s, txid).await;
        }
        match state.rival {
            Rival::LetGo | Rival::LetGoHeldBefore => self.let_go(txid, pair, ASKED_OUT).await,
            Rival::Asked => self.let_go(txid, pair, 3).await,
            _ => {}
        }
        self.word(txid, state).await;
        let ended = match state.hold {
            Hold::EndedOperator => Some(EndedBy::Operator),
            Hold::EndedProof => Some(EndedBy::Proof),
            // With the payment it is built on (`end_under_root`).
            Hold::EndedCompetitor if state.rival == Rival::None => Some(EndedBy::Competitor),
            _ => None,
        };
        if (state.hold, state.rival) == (Hold::EndedProof, Rival::Replaced) {
            // Beside a competitor's proof the tracker's checked word alone ends it.
            let sql = "UPDATE tracker_states SET word = 'mined' WHERE txid = ?";
            write(s, sql, txid).await;
        }
        if let Some(by) = ended {
            assert!(crate::refusal_hold::end_hold(s, txid, by, now)
                .await
                .unwrap());
        }
        if state.place.since_the_release() {
            self.taken_after(txid, state.place, now).await;
        }
        if state.hold == Hold::Retired {
            marked_retired(s, txid).await;
        }
        if state.unopened() {
            self.recorded_beaten(txid).await;
        }
        if state.hold == Hold::EndedUnproven {
            if state.rival == Rival::None {
                // Found beaten by a version that kept no name.
                let sql = "UPDATE proven_tx_reqs SET status = 'doubleSpend' WHERE txid = ?";
                write(s, sql, txid).await;
            }
            write(
                s,
                "INSERT INTO refusal_holds (txid, opened_at, road, reason, held_inputs, \
                   held_satoshis, ended_at, ended_by) VALUES (?, 1, 'beaten', \
                   'beaten under an earlier version: left as it was', 0, 0, 1, 'competitor')",
                txid,
            )
            .await;
        }
        if let Some(words) = words {
            set(words).await;
        } else if (state.word, state.place) == (Word::Took, Place::Request) {
            let sql = "UPDATE proven_tx_reqs SET status = 'unmined' WHERE txid = ?";
            write(s, sql, txid).await;
        }
        if state.place == Place::Purged {
            self.purged(txid).await;
        }
        self.as_planned(txid, row, state).await;
    }

    /// The hourly purge of the library's monitor, `txid` failed two months ago.
    async fn purged(&self, txid: &str) {
        let s = &self.b.storage;
        write(
            s,
            "UPDATE transactions SET created_at = datetime('now', '-60 days') WHERE txid = ?",
            txid,
        )
        .await;
        write(
            s,
            // Of the two payments the other failed today.
            "UPDATE proven_tx_reqs SET updated_at = \
               datetime('now', CASE txid WHEN ? THEN '-60 days' ELSE '-1 hour' END)",
            txid,
        )
        .await;
        let old = bsv_wallet_toolbox::storage::PurgeParams {
            max_age_days: 30,
            purge_completed: true,
            purge_failed: true,
        };
        let purge = bsv_wallet_toolbox::MonitorStorage::purge_data(s, old);
        purge.await.unwrap();
        let left = crate::store::history_of(s.pool(), txid).await.unwrap();
        assert_eq!(left, None, "{txid}: its request stands");
    }

    /// The broadcasters' word of `txid`, where it is known.
    async fn word(&self, txid: &str, state: State) {
        let s = &self.b.storage;
        match (state.word, state.place) {
            (Word::None, _) => {}
            // What was said before the release: the take comes after it.
            (_, Place::SinceRecord | Place::SinceSeen | Place::SinceTracker) => {
                refused(s, txid).await;
            }
            (_, Place::Purged) | (Word::Took, Place::Request) => {
                unanswered_on_record(s, txid).await;
            }
            (word, Place::Notes) => noted(s, txid, word).await,
            (word, Place::Hint) => hinted(s, txid, word).await,
            (word, Place::BesideRefusal | Place::BesideSilence) => {
                let answer = match word {
                    Word::Took => Some("success"),
                    Word::Contends => Some("doubleSpend"),
                    Word::Orphan => Some("orphanMempool"),
                    _ => None,
                };
                let refuses = state.place == Place::BesideRefusal;
                two_answered(s, txid, answer, refuses.then_some("465")).await;
            }
            (Word::Took, Place::Record) => {
                answered_on_record(s, txid, ARCADE, "success", false).await;
            }
            // As the library's `report_carried_on` leaves an ancestor too.
            (Word::Took, Place::Masked) => masked(s, txid, "success").await,
            (Word::Took, Place::Tracker) => {
                let word = match state.hold {
                    Hold::EndedProof => "stale",
                    _ => "announced",
                };
                // The word is replayed from the hints at each pass.
                let at = chrono::Utc::now().timestamp() - 7_200;
                tracked(s, txid, word, at).await;
                // Beside a post that nobody answered.
                unanswered_on_record(s, txid).await;
            }
            (Word::Took, Place::TrackerBehind) => {
                let at = chrono::Utc::now().timestamp() - 7_200;
                tracked(s, txid, "conflicted", at).await;
                refused(s, txid).await;
            }
            (Word::Took, Place::Seen | Place::SeenRefused) => {
                let took = s.record_broadcast_status(txid, "arcade", "accepted");
                took.await.unwrap();
                write(
                    s,
                    "UPDATE broadcast_seen SET seen_at = datetime('now', '-2 hours') \
                     WHERE txid = ?",
                    txid,
                )
                .await;
                match state.place {
                    Place::Seen => unanswered_on_record(s, txid).await,
                    _ => refused(s, txid).await,
                }
            }
            (Word::Contends, Place::Record) => contends_on_record(s, txid, ARCADE).await,
            (Word::Contends, _) => masked(s, txid, "doubleSpend").await,
            (Word::Orphan, Place::Record) => {
                answered_on_record(s, txid, ARCADE, "orphanMempool", false).await;
            }
            (Word::Orphan, _) => masked(s, txid, "orphanMempool").await,
            (Word::InFlight | Word::Unanswered, _) => unanswered_on_record(s, txid).await,
            (Word::Refused, _) => refused(s, txid).await,
        }
    }

    /// A broadcaster's take of `txid` said at `at`, its hold let go before it.
    async fn taken_after(&self, txid: &str, place: Place, at: i64) {
        let s = &self.b.storage;
        match place {
            Place::SinceSeen => {
                let took = s.record_broadcast_status(txid, "arcade", "accepted");
                took.await.unwrap();
            }
            Place::SinceTracker => tracked(s, txid, "announced", at).await,
            _ => masked(s, txid, "success").await,
        }
    }

    /// That the plantings made the state they are named for.
    async fn as_planned(&self, txid: &str, row: i64, state: State) {
        let pool = self.b.storage.pool();
        let status: String =
            sqlx::query_scalar("SELECT status FROM transactions WHERE transaction_id = ?")
                .bind(row)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(
            status,
            format!("{:?}", state.status).to_lowercase(),
            "{state:?}"
        );
        let hold: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT road, ended_by FROM refusal_holds WHERE txid = ?")
                .bind(txid)
                .fetch_optional(pool)
                .await
                .unwrap();
        let ended = match state.hold {
            Hold::None | Hold::Retired => {
                assert_eq!(hold, None, "{state:?}");
                return;
            }
            Hold::Open => None,
            Hold::EndedOperator => Some("operator"),
            Hold::EndedCompetitor | Hold::EndedUnproven => Some("competitor"),
            Hold::EndedProof => Some("proof"),
        };
        let (road, by) = hold.unwrap_or_else(|| panic!("{state:?}: no hold"));
        assert_eq!(by.as_deref(), ended, "{state:?}");
        let refused_first = matches!(state.rival, Rival::None | Rival::LetGoHeldBefore);
        let beaten = state.hold == Hold::EndedUnproven || !refused_first && !state.unopened();
        assert_eq!(road == BEATEN, beaten, "{state:?}: {road}");
        let kept: Option<(bool, i64)> = sqlx::query_as(
            "SELECT verdict ->> '$.proof' IS NOT NULL, COALESCE(verdict ->> '$.asks', 0) \
             FROM tracker_states WHERE txid = ? AND json_valid(verdict)",
        )
        .bind(txid)
        .fetch_optional(self.b.storage.pool())
        .await
        .unwrap();
        let (proof, asks) = kept.unwrap_or_default();
        assert_eq!(
            proof,
            matches!(state.rival, Rival::Short | Rival::Deep | Rival::Replaced)
                && !state.unopened(),
            "{state:?}"
        );
        let over = matches!(state.rival, Rival::LetGo | Rival::LetGoHeldBefore);
        assert_eq!(asks == ASKED_OUT, over, "{state:?}");
    }

    /// Whether no proof of such a competitor stands on the cell's chain.
    fn not_found(rival: Rival) -> bool {
        !matches!(rival, Rival::None | Rival::Short | Rival::Deep)
    }

    /// The tip a cell of `parent` is driven at.
    fn tip(parent: State) -> u32 {
        match parent.rival {
            Rival::Short => BEATEN_AT,
            Rival::None | Rival::Deep => BEATEN_AT + 1,
            _ => BEATEN_AT + 60,
        }
    }

    /// The competitor of the pair's payment `txid`.
    fn taker(&self, txid: &str, (parent, child): Pair) -> Taker {
        if txid == self.b.parent {
            return Taker {
                txid: self.b.competitor.clone(),
                raw: self.b.competitor_raw.clone(),
                height: BEATEN_AT,
                replaced: Self::not_found(parent.rival),
            };
        }
        let raw = raw_tx(&[(&self.b.coins[2].0, 0)], &[(600, p2pkh([4; 20]))]);
        let rival = child.map_or(Rival::None, |child| child.rival);
        Taker {
            txid: txid_of(&raw),
            raw,
            height: match rival {
                Rival::Short => Self::tip(parent),
                _ => CHILDS_RIVAL_AT,
            },
            replaced: Self::not_found(rival),
        }
    }

    /// The chain at `tip` with the competitors of the pair in it, each whose
    /// block was replaced gone from it (where `gone` says so, the payment's and
    /// that of what is built on it), and the bytes and proof of the
    /// one of `asked`.
    fn chain(&self, tip: u32, pair: Pair, asked: &str, gone: [bool; 2]) -> MockWalletServices {
        let of = self.taker(asked, pair);
        let takers = [
            self.taker(&self.b.parent, pair),
            self.taker(&self.b.child, pair),
        ];
        // Two that are in one block are its two transactions.
        let path = match takers[0].height == takers[1].height {
            true => in_one_block(&takers),
            false => bsv_sdk::transaction::MerklePath::from_coinbase_txid(
                of.txid.parse().unwrap(),
                of.height,
            ),
        };
        let path = bsv_wallet_toolbox::services::mock::MockResponse::Success(
            bsv_wallet_toolbox::GetMerklePathResult {
                name: Some("mock".to_string()),
                merkle_path: Some(path.to_hex().unwrap()),
                header: None,
                error: None,
                notes: vec![],
            },
        );
        let services = competitor_known(&of.txid, &of.raw, path);
        for ((txid, _), height) in self.b.coins.iter().zip(COINS_AT) {
            services.set_header_for_height(header(height, txid));
        }
        let gone = [0, 1].map(|at: usize| gone[at] && takers[at].replaced);
        let root = |height: u32| {
            let at = takers.iter().position(|one| one.height == height);
            match at {
                Some(_) if takers[0].height == takers[1].height => match !gone[0] && !gone[1] {
                    true => in_one_block(&takers)
                        .compute_root(None)
                        .unwrap()
                        .to_string(),
                    false => "0d".repeat(32),
                },
                Some(at) if !gone[at] => takers[at].txid.clone(),
                Some(_) => "0d".repeat(32),
                None => "0c".repeat(32),
            }
        };
        for height in (CHILDS_RIVAL_AT..=BEATEN_AT + 1).chain([tip]) {
            if height <= tip {
                services.set_header_for_height(header(height, &root(height)));
            }
        }
        services.set_tip_header(header(tip, &root(tip)));
        services
    }

    /// The services a cell of `pair` is driven with.
    pub(super) fn services(&self, pair: Pair) -> MockWalletServices {
        self.chain(Self::tip(pair.0), pair, &self.b.parent, [true, true])
    }

    /// The chain once each competitor is deep, the one of `asked` answered for.
    pub(super) fn deep(&self, pair: Pair, asked: &str) -> MockWalletServices {
        let whole = (
            State {
                rival: Rival::Deep,
                ..pair.0
            },
            pair.1.map(|child| State {
                rival: Rival::Deep,
                ..child
            }),
        );
        self.chain(BEATEN_AT + 1, whole, asked, [false, false])
    }

    /// The chain sixty blocks on, each competitor where it stood.
    pub(super) fn much_later(&self, pair: Pair, asked: &str) -> MockWalletServices {
        self.chain(BEATEN_AT + 60, pair, asked, [false, false])
    }

    /// `txid` found beaten by `cleanup-abandoned`, its competitor's proof kept
    /// and its hold open; for [`Hold::EndedCompetitor`] ended at the depth.
    async fn beaten(&self, txid: &str, state: State, pair: Pair) {
        let height = self.taker(txid, pair).height;
        let ended = state.hold == Hold::EndedCompetitor;
        let at_the_depth = ended && state.status == Status::Failed;
        let tip = height + u32::from(at_the_depth);
        self.found_beaten(txid, pair, &self.chain(tip, pair, txid, [false, false]))
            .await;
        if ended && !at_the_depth {
            // The payment's own competitor stands where it did.
            let (tip, gone) = match txid == self.b.parent {
                true => (height + 1, [false, false]),
                false => (Self::tip(pair.0), [true, false]),
            };
            let services = self.chain(tip, pair, txid, gone);
            let now = chrono::Utc::now().timestamp() + 9_000;
            crate::refusal_hold::close_ended(&self.b.storage, &services, &tick(), now)
                .await
                .unwrap();
        }
    }

    /// The command's pass, a chain index naming the competitor of `txid`.
    pub(super) async fn found_beaten(&self, txid: &str, pair: Pair, services: &MockWalletServices) {
        let coin = match txid == self.b.parent {
            true => &self.b.coins[0].0,
            false => &self.b.coins[2].0,
        };
        let taker = self.taker(txid, pair).txid;
        let tick = tick();
        let holding = Holding::new(RefusedPaymentCoins::Hold, Road::CleanupAbandoned);
        reconcile_with(
            &self.b.storage,
            HoldingAt(holding, Some((services, &tick))),
            0,
            30,
            true,
            |_txid| async {
                PresenceReport::from_verification(BroadcastVerification::Inconclusive)
            },
            |source, _vout| {
                let answer = match &source == coin {
                    true => InputSpend::SpentBy {
                        txid: taker.clone(),
                        confirmed: true,
                    },
                    false => InputSpend::Unspent,
                };
                async move { answer }
            },
        )
        .await
        .unwrap();
    }

    /// A payment held as refused before its competitor was recorded.
    async fn beaten_before(&self, txid: &str) {
        let s = &self.b.storage;
        sqlx::query("INSERT INTO refusal_hold_meta (key, value) VALUES (?, '1')")
            .bind(format!("beaten_before:{txid}"))
            .write_on(s)
            .await
            .unwrap();
        self.recorded_beaten(txid).await;
    }

    /// `txid` recorded beaten, as the library leaves one a competitor beat.
    pub(super) async fn recorded_beaten(&self, txid: &str) {
        let s = &self.b.storage;
        failed(s, txid).await;
        let named = self.taker(txid, (LIVE, Some(LIVE))).txid;
        sqlx::query(
            "UPDATE proven_tx_reqs SET status = 'doubleSpend', \
               history = json_set(history, '$.competitorsQueued', json(?)) WHERE txid = ?",
        )
        .bind(serde_json::json!([named]).to_string())
        .bind(txid)
        .write_on(s)
        .await
        .unwrap();
    }

    /// The competitor's block replaced, its proof let go, and the asks since
    /// answered with none, `asked` times.
    async fn let_go(&self, txid: &str, pair: Pair, asked: i64) {
        let s = &self.b.storage;
        let tip = match txid == self.b.parent {
            true => BEATEN_AT + 60,
            false => Self::tip(pair.0),
        };
        let replaced = self.chain(tip, pair, txid, [true, true]);
        let now = chrono::Utc::now().timestamp();
        for at in [now, now + 1_300, now + 9_000] {
            crate::refusal_hold::close_ended(s, &replaced, &tick(), at)
                .await
                .unwrap();
        }
        let asks: Option<i64> = sqlx::query_scalar(
            "SELECT verdict ->> '$.asks' FROM tracker_states \
             WHERE txid = ? AND verdict ->> '$.proof' IS NULL",
        )
        .bind(txid)
        .fetch_optional(s.pool())
        .await
        .unwrap();
        assert!(asks > Some(0), "{txid}: {asks:?}");
        sqlx::query(
            "UPDATE tracker_states SET verdict = \
               json_set(verdict, '$.asks', ?, '$.nextAt', NULL) WHERE txid = ?",
        )
        .bind(asked)
        .bind(txid)
        .write_on(s)
        .await
        .unwrap();
    }
}
