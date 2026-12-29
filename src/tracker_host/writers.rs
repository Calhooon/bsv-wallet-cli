//! Two writers of one row. The feed's delivery, the tick, the door, `heard`
//! and `beaten::keep` each load a row, step its state and store it, from
//! different tasks. A row therefore keeps what it was loaded as, and the one
//! writer of a row reads it again inside its own write: where another task
//! wrote since, both writes are joined and the state is the replay of the
//! joined row, so neither loses the other's.

use anyhow::Result;
use bsv_tracker::{CheckError, Headers, Params, State, Timestamp, Word};
use bsv_wallet_toolbox::StorageSqlx;
use sqlx::SqliteConnection;

use super::{load_row, row_of, store_row, TrackedRow, ROW_COLUMNS};

/// The row a [`TrackedRow`] was loaded as; none on a new one. Two rows are
/// equal by what they hold, whatever they were loaded as.
#[derive(Debug, Clone, Default)]
pub(super) struct Loaded(Option<Box<TrackedRow>>);

impl Loaded {
    pub(super) fn of(row: &TrackedRow) -> Self {
        Self(Some(Box::new(row.clone())))
    }
}

impl PartialEq for Loaded {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Loaded {}

/// The row of `txid` as `conn` reads it now; `None` with no row.
///
/// # Errors
///
/// A failed read, or a row whose hints do not read: it is held as stored.
pub(super) async fn read_now(
    conn: &mut SqliteConnection,
    txid: &str,
) -> Result<Option<TrackedRow>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ROW_COLUMNS} FROM tracker_states WHERE txid = ?"
    )))
    .bind(txid)
    .fetch_optional(conn)
    .await?;
    row.map(|row| row_of(&row).map_err(|held| anyhow::anyhow!(held.fault_line())))
        .transpose()
}

/// A row another task wrote to since it was loaded, with what both wrote.
pub(super) struct Joined {
    pub(super) row: TrackedRow,
    /// The replay of `row`.
    pub(super) state: State,
    /// The word the other task stored.
    pub(super) word: Option<String>,
    /// The path the other task stored was not checked by the headers this one
    /// read: they do not reach it, or hold another block at its height. That
    /// task's word, height and header stand, and only what this one heard is
    /// written.
    pub(super) unread: bool,
}

/// `row` joined with what another task stored since it was loaded; `None`
/// where none did, and `row` is written as it is.
///
/// # Errors
///
/// [`read_now`]'s, or a failed read of the transaction's bytes.
pub(super) async fn joined<H: Headers>(
    storage: &StorageSqlx,
    conn: &mut SqliteConnection,
    (row, state): (&TrackedRow, &State),
    (params, headers): (&Params, &H),
) -> Result<Option<Joined>> {
    let Some(theirs) = read_now(conn, &row.txid).await? else {
        return Ok(None);
    };
    let fresh = TrackedRow::new(&row.txid);
    let base = row.loaded.0.as_deref().unwrap_or(&fresh);
    if same_inputs(&theirs, base) {
        return Ok(None);
    }
    let word = theirs.stored_word.clone();
    let (mut row, their_path) = join(base, row, theirs, state);
    row.read_subject(storage).await?;
    let (state, fault) = row.replay(params, headers);
    let unread = match fault {
        Some(CheckError::Headers(_) | CheckError::Unavailable(_)) => true,
        // The task that stored the path checked it, on headers of its own.
        Some(_) => their_path,
        None => false,
    };
    Ok(Some(Joined {
        row,
        state,
        word,
        unread,
    }))
}

/// Whether two rows as stored replay alike: all but the word last written.
fn same_inputs(one: &TrackedRow, other: &TrackedRow) -> bool {
    let inputs = |row: &TrackedRow| TrackedRow {
        stored_word: None,
        subject: None,
        ..row.clone()
    };
    inputs(one) == inputs(other)
}

/// Write what this task heard, did and kept on `row`, whose word another task's
/// proof gave ([`Joined::unread`]). A chain event it delivers is among them:
/// the feed's cursor moves past it in this same write, so it is judged from
/// the row, at the next load that reads the path's header.
pub(super) async fn store_heard(conn: &mut SqliteConnection, row: &TrackedRow) -> Result<()> {
    sqlx::query(
        "UPDATE tracker_states SET hints = ?, reannounce_beef = ?, reannounce_at = ?, \
            on_accept = ?, chain = ?, acts = ? WHERE txid = ?",
    )
    .bind(serde_json::to_string(&row.hints)?)
    .bind(&row.reannounce_beef)
    .bind(row.reannounce_at.map(i64::try_from).transpose()?)
    .bind(&row.on_accept)
    .bind(serde_json::to_string(&row.chain)?)
    .bind(row.acts.stored()?)
    .bind(&row.txid)
    .execute(conn)
    .await?;
    Ok(())
}

/// Store `row` in the middle of a task's work and take what the store holds
/// after it: `row` and `state` are the joined ones where another task wrote.
/// Answers `false` where `headers` cannot check the path stored by now: `row`
/// then stays as it was loaded, so its next store is joined again and leaves
/// that path its word ([`Joined::unread`]).
///
/// # Errors
///
/// A failed read or write of the store.
pub(super) async fn store_and_take<H: Headers>(
    storage: &StorageSqlx,
    row: &mut TrackedRow,
    state: &mut State,
    now: Timestamp,
    (params, headers): (&Params, &H),
) -> Result<bool> {
    store_row(storage, row, state, now, (params, headers)).await?;
    if let Some(kept) = load_row(storage, &row.txid).await? {
        if same_inputs(&kept, row) {
            row.loaded = kept.loaded;
        } else {
            let (replayed, fault) = kept.replay(params, headers);
            if fault.is_some() {
                return Ok(false);
            }
            *state = replayed;
            *row = kept;
        }
    }
    Ok(true)
}

/// `mine` where this task changed it since `base`, else `theirs`.
fn pick<T: PartialEq + Clone>(base: &T, mine: &T, theirs: T) -> T {
    if mine == base {
        theirs
    } else {
        mine.clone()
    }
}

/// What of `all` is not in `known`.
fn beyond<T: PartialEq>(all: Vec<T>, known: &[T]) -> impl Iterator<Item = T> + use<'_, T> {
    all.into_iter().filter(|one| !known.contains(one))
}

/// The joined row, and whether its path is one the other task stored since.
fn join(
    base: &TrackedRow,
    mine: &TrackedRow,
    theirs: TrackedRow,
    state: &State,
) -> (TrackedRow, bool) {
    // The hints of both, theirs first: they were stored first.
    let mut hints = theirs.hints;
    for hint in &mine.hints {
        if !hints.iter().any(|h| h.source == hint.source) {
            hints.push(hint.clone());
        }
    }
    // A path goes with the header it was checked against.
    let checked = match state.word() {
        Word::Mined(mined) => Some(mined.checked().header().hash.clone()),
        _ => None,
    };
    // One this task dropped, or kept though its root check failed, gives way
    // to the one the other task stored meanwhile.
    let gives_way = mine.bump == base.bump || (checked.is_none() && theirs.bump.is_some());
    let their_path = gives_way
        && (theirs.bump != base.bump
            || (theirs.header_hash.is_some() && theirs.header_hash != base.header_hash));
    let (bump, header_hash) = if mine.bump == base.bump || their_path {
        (theirs.bump, theirs.header_hash)
    } else {
        (mine.bump.clone(), checked)
    };
    // An event delivered meanwhile is still to be judged, by a new path too;
    // and what this task judged of its own path clears none kept beside
    // another.
    let chain = if mine.chain == base.chain {
        theirs.chain
    } else if their_path {
        let mut chain = theirs.chain;
        chain.extend(beyond(mine.chain.clone(), &base.chain));
        chain
    } else {
        let mut chain = mine.chain.clone();
        chain.extend(beyond(theirs.chain, &base.chain));
        chain
    };
    // A path's pace goes with it, and a re-ask made due at once meanwhile
    // stays due.
    let pace = |row: &TrackedRow| (row.asks, row.next_ask_at);
    let theirs_pace = (theirs.asks, theirs.next_ask_at);
    let proved = their_path && bump.is_some();
    let due_again = theirs_pace == (0, None) && theirs_pace != pace(base);
    let (asks, next_ask_at) = if proved || due_again {
        theirs_pace
    } else {
        pick(&pace(base), &pace(mine), theirs_pace)
    };
    let again = |row: &TrackedRow| (row.reannounce_beef.clone(), row.reannounce_at);
    let (reannounce_beef, reannounce_at) = pick(
        &again(base),
        &again(mine),
        (theirs.reannounce_beef, theirs.reannounce_at),
    );
    let row = TrackedRow {
        txid: mine.txid.clone(),
        built: pick(&base.built, &mine.built, theirs.built),
        stored_word: mine.stored_word.clone(),
        hints,
        bump,
        header_hash,
        asks,
        next_ask_at,
        reannounce_beef,
        reannounce_at,
        on_accept: pick(&base.on_accept, &mine.on_accept, theirs.on_accept),
        chain,
        verdict: pick(&base.verdict, &mine.verdict, theirs.verdict),
        follow_up: pick(&base.follow_up, &mine.follow_up, theirs.follow_up),
        // A return from a conflict written meanwhile is not lost to a pass
        // that had not seen it.
        acts: if theirs.acts.came_back_since(&base.acts) {
            theirs.acts
        } else {
            pick(&base.acts, &mine.acts, theirs.acts)
        },
        subject: None,
        loaded: Loaded::default(),
    };
    (row, their_path)
}
