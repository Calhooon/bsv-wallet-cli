//! What this host does with a re-ask, one act for each kind (#847).
//!
//! The tracker keeps one slot for the next re-ask and any step may replace
//! it. So a pass carries out what is pending before it feeds the next hint
//! and before its tick, and a competitor a hint named is known by the hint,
//! which the row keeps: it is read whatever took the slot since.
//!
//! | the re-ask | the act |
//! |---|---|
//! | `reorg`, `proof_failed`, `fork`, `recheck`, a kind this host does not name | our own proof, by the payment's id |
//! | `hint` | our own proof; and the proof of each competitor the hint names |
//! | `competitor_gone` ([`Acts::owed`]) | our own proof and every named competitor's; nothing is posted |
//! | `age` | our own proof; where no path that checks came and no monitor of the library's runs ([`TickOptions::posts_by_age`]), the payment posted once to each broadcaster |
//! | `spend` | the spend guard's recheck (`guard_state`) |
//!
//! Two paces, both the age threshold doubled up to 64 times. An ask that
//! brought nothing waits by the row's `asks` and `next_ask_at`. The age act
//! waits by its own ([`Acts`]), counted from its own last act, since the
//! tracker writes `age` again at every tick until the word moves; it has no
//! last one.
//!
//! What an answer decides is the tracker's and the wallet library's: a proof
//! is fed and checked, a broadcaster's words are fed as a hint and reported
//! to the library, and nothing here ends a payment or frees a coin.

use std::collections::BTreeSet;

use anyhow::Result;
use bsv_tracker::{
    Evidence, Headers, HintStatus, HostAction, Input, Params, ProofFetcher, Reask, State,
    Timestamp, TxId, Word,
};
use bsv_wallet_toolbox::{Error, StorageSqlx, WalletServices, WalletStorageProvider};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;

use super::{
    backoff, read_post, refusal_hint, stored_beef, writers, Courier, HeaderSnapshot, Hint,
    PostAnswer, StoredVerdict, TickOptions, TickReport, TrackedRow, DEFAULT_AGE_SECS,
    MAX_ASKS_PER_TX, MAX_BACKOFF_DOUBLINGS, REORG_ASKS_PER_PASS,
};
use crate::competitor_depth::{Judge, Named};

/// Where the age of an `announced` or `seen` word is counted from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum AgeClock {
    /// The hint that moved the word, as the replay reads it.
    #[default]
    Hints,
    /// The word came back from a conflict: the next tick starts the clock.
    Empty,
    /// The tick that started it. No replay finds that time, so it is kept.
    From(Timestamp),
}

/// What a row keeps of this host's acts (the `acts` column, JSON; absent on
/// a row with none).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Acts {
    clock: AgeClock,
    /// The word came back from a conflict and both proofs are still to be
    /// asked for again: the tracker's `competitor_gone`.
    owed: bool,
    /// The competitors a hint named that were asked for, and an answer came.
    read: Vec<TxId>,
    /// The age acts made since the word last moved.
    asks: u32,
    /// When this host last made one; the first pause counts from here
    /// ([`Self::hold_until`]).
    last: Option<Timestamp>,
}

impl Acts {
    /// The competitor that beat the payment lost its block and its proof was
    /// let go.
    pub(super) fn came_back(&mut self) {
        *self = Self {
            clock: AgeClock::Empty,
            owed: true,
            read: std::mem::take(&mut self.read),
            ..Self::default()
        };
    }

    /// A hint moved the word: its time is the clock, and the waits double
    /// from the first again. The last act stands: the broadcaster's own
    /// answer to a post may be what moved the word.
    pub(super) fn moved(&mut self) {
        self.clock = AgeClock::Hints;
        self.asks = 0;
    }

    /// No age act before `at`: another step hands the payment over, or it
    /// cannot be mined before its lock time.
    pub(super) fn hold_until(&mut self, at: Timestamp, age_threshold: Timestamp) {
        self.asks = 0;
        self.last = Some(at.saturating_sub(age_threshold));
    }

    /// Whether the pause after the last act has passed.
    fn age_is_due(&self, age_threshold: Timestamp, now: Timestamp) -> bool {
        let pause = backoff(age_threshold, self.asks.saturating_sub(1));
        self.last.is_none_or(|at| at.saturating_add(pause) <= now)
    }

    /// Whether the word came back meanwhile, by another task's write.
    pub(super) fn came_back_since(&self, base: &Self) -> bool {
        self.owed && !base.owed
    }

    /// The column's text; none for a row with no act to keep.
    pub(super) fn stored(&self) -> Result<Option<String>> {
        let none = *self == Self::default();
        Ok((!none).then(|| serde_json::to_string(self)).transpose()?)
    }
}

/// Add the `acts` column to a store of an older version. The pause an unproven
/// row waits out there is the age act's first one, so an upgrade does not
/// post every such payment at once. An older version names its columns, so it
/// leaves this one as it is.
pub(super) async fn ensure_column(conn: &mut SqliteConnection) -> Result<()> {
    let has: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('tracker_states') WHERE name = 'acts'",
    )
    .fetch_one(&mut *conn)
    .await?;
    if has > 0 {
        return Ok(());
    }
    sqlx::query("ALTER TABLE tracker_states ADD COLUMN acts TEXT")
        .execute(&mut *conn)
        .await?;
    // The ask before the pause that is stored, at the default threshold.
    sqlx::query(
        "UPDATE tracker_states SET acts = json_object('asks', asks, 'last', \
            max(0, next_ask_at - ?1 * (1 << min(asks - 1, ?2)))) \
         WHERE asks > 0 AND next_ask_at IS NOT NULL AND word IN ('announced', 'seen')",
    )
    .bind(i64::try_from(DEFAULT_AGE_SECS)?)
    .bind(MAX_BACKOFF_DOUBLINGS)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// `announced` or `seen`: the words an age stands beside.
fn has_an_age(state: &State) -> bool {
    matches!(state.word(), Word::Announced | Word::Seen)
}

/// The competitors `status` names, in lower case, never the payment itself.
fn named_by<'a>(status: &'a HintStatus, payment: &'a str) -> impl Iterator<Item = TxId> + 'a {
    let named: &[TxId] = match status {
        HintStatus::DoubleSpend { competitors } => competitors,
        _ => &[],
    };
    let named = named.iter().map(|name| name.to_ascii_lowercase());
    named.filter(move |name| name != payment)
}

impl TrackedRow {
    /// The competitors a hint named that no answer came for.
    fn unread_competitors(&self) -> BTreeSet<TxId> {
        let hints = self.hints.iter();
        let named = hints.flat_map(|h| named_by(&h.status, &self.txid));
        named
            .filter(|name| !self.acts.read.contains(name))
            .collect()
    }

    /// The competitors to read now: the unread ones, and those of the
    /// pending hint, asked for again.
    fn competitors_to_read(&self, state: &State) -> BTreeSet<TxId> {
        let mut names = self.unread_competitors();
        if let Some(Reask::Hint(hint)) = state.reask() {
            names.extend(named_by(&hint.status, &self.txid));
        }
        names
    }

    /// The pass's tick. One that finds the clock empty starts it and asks
    /// nothing, as the tracker's own does; until a clock so started is one
    /// threshold old there is no age to write.
    pub(super) fn tick<H: Headers>(
        &mut self,
        state: &mut State,
        params: &Params,
        headers: &H,
        now: Timestamp,
    ) {
        match self.acts.clock {
            AgeClock::Empty if has_an_age(state) => self.acts.clock = AgeClock::From(now),
            AgeClock::From(at) if at.saturating_add(params.age_threshold) > now => {}
            _ => {
                let _ = state.step(params, headers, Input::Host(HostAction::Tick(now)));
            }
        }
    }
}

/// One pass's acts, within what one pass may ask.
pub(super) struct Acting<'a, V: ?Sized> {
    storage: &'a StorageSqlx,
    services: &'a V,
    opts: &'a TickOptions,
    params: &'a Params,
    now: Timestamp,
    /// Payments this pass may still ask for, and those of a moved root.
    left: usize,
    reorgs_left: usize,
    /// Asked for in this pass, and no path that checks came: asked once.
    asked: BTreeSet<TxId>,
    judge: Option<Judge<'a, V>>,
}

impl<'a, V: WalletServices + ?Sized> Acting<'a, V> {
    pub(super) fn begin(
        storage: &'a StorageSqlx,
        services: &'a V,
        opts: &'a TickOptions,
        params: &'a Params,
        now: Timestamp,
    ) -> Self {
        Self {
            storage,
            services,
            opts,
            params,
            now,
            left: opts.max_asks,
            reorgs_left: REORG_ASKS_PER_PASS,
            asked: BTreeSet::new(),
            judge: None,
        }
    }

    fn may_ask(&self, txid: &str) -> bool {
        self.left > 0 || self.asked.contains(txid)
    }

    /// Carry out what is pending on `row`, when it is due and this pass may
    /// still ask; else it stays pending and due. A row whose announce is due
    /// is the announce step's first.
    ///
    /// # Errors
    ///
    /// A failed read or write of the store.
    pub(super) async fn pending(
        &mut self,
        row: &mut TrackedRow,
        state: &mut State,
        snapshot: &mut HeaderSnapshot,
        report: &mut TickReport,
    ) -> Result<()> {
        let names = row.competitors_to_read(state);
        let reorg = matches!(state.reask(), Some(Reask::Reorg { .. }));
        let owes = state.reask().is_some() || row.acts.owed || !names.is_empty();
        let due = row.asks < MAX_ASKS_PER_TX && row.next_ask_at.is_none_or(|at| at <= self.now);
        let announces =
            row.reannounce_beef.is_some() && row.reannounce_at.is_some_and(|at| at <= self.now);
        if !owes
            || !due
            || announces
            || !self.may_ask(&row.txid)
            || (reorg && self.reorgs_left == 0)
        {
            return Ok(());
        }
        self.reorgs_left -= usize::from(reorg);
        if self.our_proof(row, state, snapshot, report).await? {
            return Ok(());
        }
        if row.acts.owed || !names.is_empty() {
            self.competitors(names, row, state, snapshot, report)
                .await?;
        }
        row.pause(self.opts.age_threshold, self.now);
        if row.acts.owed || !row.unread_competitors().is_empty() {
            // No source could look for a competitor: its read is still owed,
            // so the asking does not end here.
            row.asks = row.asks.min(MAX_ASKS_PER_TX - 1);
        }
        Ok(())
    }

    /// Ask for the proof of `row`'s payment by its id, once a pass, and feed
    /// what came to the tracker, which checks it. Whether the word is `mined`
    /// by it.
    async fn our_proof(
        &mut self,
        row: &mut TrackedRow,
        state: &mut State,
        snapshot: &mut HeaderSnapshot,
        report: &mut TickReport,
    ) -> Result<bool> {
        let txid = row.txid.clone();
        if !self.asked.insert(txid.clone()) {
            return Ok(false);
        }
        self.left = self.left.saturating_sub(1);
        report.asked += 1;
        let reask = state.reask().cloned().unwrap_or(Reask::Age);
        let asked = std::slice::from_ref(&txid);
        let mut courier = Courier::carry(self.storage, self.services, asked).await?;
        snapshot.extend(self.services, courier.heights()).await;
        if let Some(fault) = courier.refusal(&txid) {
            // A path carried for a subject bound to no path: no proof.
            report.faults.push(format!("{txid}: {fault}"));
            return Ok(false);
        }
        match courier.fetch(&txid, &reask) {
            Ok(Some(proof)) => {
                let hex = proof.path().to_hex()?;
                let proof = Input::Evidence(Evidence::Proof(proof));
                if let Err(fault) = state.step(self.params, &*snapshot, proof) {
                    report.faults.push(format!("{txid}: {fault}"));
                    return Ok(false);
                }
                row.bump = Some(hex);
                row.chain.clear();
                (row.asks, row.next_ask_at) = (0, None);
                row.acts.owed = false;
                row.acts.moved();
                report.mined.push(txid);
                Ok(true)
            }
            Ok(None) => {
                report.no_proof.push(txid);
                Ok(false)
            }
            Err(fault) => {
                let line = format!("{txid}: could not ask for a proof: {fault}");
                report.faults.push(line);
                Ok(false)
            }
        }
    }

    /// Read `names`, and on a return from a conflict every competitor on
    /// record. A proof that checks is kept on the row by the one door for it
    /// ([`super::beaten::keep`]) and fed to the tracker; one that could not
    /// be looked for is still to be read.
    async fn competitors(
        &mut self,
        names: BTreeSet<TxId>,
        row: &mut TrackedRow,
        state: &mut State,
        snapshot: &mut HeaderSnapshot,
        report: &mut TickReport,
    ) -> Result<()> {
        let judge = match &mut self.judge {
            Some(judge) => judge,
            none => {
                let (storage, services) = (self.storage, self.services);
                none.insert(Judge::begin(storage, services, self.opts, self.now).await?)
            }
        };
        let names: Vec<TxId> = names.into_iter().collect();
        let answer = judge.read_named(&row.txid, &names, row.acts.owed).await?;
        if !matches!(answer, Named::CouldNotLook) {
            report.competitors_read.push(row.txid.clone());
            row.acts.owed = false;
            row.acts.read.extend(names);
            row.acts.read.sort();
            row.acts.read.dedup();
        }
        if let Named::Kept(kept) = answer {
            if let Some(proof) = &kept.proof {
                snapshot.extend(self.services, [proof.height]).await;
                let proof = Evidence::Competitor(proof.proof()?);
                if let Err(fault) = state.step(self.params, &*snapshot, Input::Evidence(proof)) {
                    report.faults.push(format!("{}: {fault}", row.txid));
                }
            }
            row.verdict = Some(StoredVerdict::Beaten(kept));
        }
        Ok(())
    }

    /// The age act, when the tick wrote `age` and its own pace has passed:
    /// ask for our proof, then post the payment once to each broadcaster,
    /// unless the ask brought a path that checks. Only a payment its user
    /// told this wallet to send is posted, and only where this host is the
    /// one that posts ([`TickOptions::posts_by_age`]); else the act only asks.
    ///
    /// # Errors
    ///
    /// A failed read or write of the store.
    pub(super) async fn age(
        &mut self,
        row: &mut TrackedRow,
        state: &mut State,
        snapshot: &mut HeaderSnapshot,
        report: &mut TickReport,
    ) -> Result<()> {
        // A payment to be announced at a time of its own waits for that.
        let due =
            row.acts.age_is_due(self.opts.age_threshold, self.now) && row.reannounce_at.is_none();
        if state.reask() != Some(&Reask::Age) || !due || !self.may_ask(&row.txid) {
            return Ok(());
        }
        if self.our_proof(row, state, snapshot, report).await? {
            return Ok(());
        }
        row.acts.asks = row.acts.asks.saturating_add(1);
        row.acts.last = Some(self.now);
        if !self.opts.posts_by_age()
            || !crate::store::told_to_send(self.storage.pool(), &row.txid).await?
        {
            return Ok(());
        }
        // The pace is stored before the bytes leave: whatever stops this pass
        // after the post, the next one does not post again.
        let view = (self.params, &*snapshot);
        let readable = writers::store_and_take(self.storage, row, state, self.now, view).await?;
        if readable && has_an_age(state) && row.bump.is_none() {
            self.post(row, state, snapshot, report).await?;
        }
        Ok(())
    }

    /// Post `row`'s payment, on the wallet library's record: its start is
    /// written before the bytes leave and the broadcasters' words after. What
    /// they said is a hint.
    pub(super) async fn post(
        &mut self,
        row: &mut TrackedRow,
        state: &mut State,
        snapshot: &HeaderSnapshot,
        report: &mut TickReport,
    ) -> Result<()> {
        let txid = row.txid.clone();
        let mut fault = |what: String| report.faults.push(format!("{txid}: {what}"));
        let beef = match stored_beef(self.storage, &txid).await {
            Ok(Some(beef)) => beef,
            Ok(None) => {
                fault("not posted again: no stored transaction".to_string());
                return Ok(());
            }
            Err(e) => {
                fault(format!(
                    "not posted again: the stored BEEF did not read: {e}"
                ));
                return Ok(());
            }
        };
        let txids = std::slice::from_ref(&txid);
        let post = match self.storage.host_post(&beef, txids).await {
            Ok(post) => post,
            Err(Error::FailedAncestor { txid: ended }) => {
                fault(format!("not posted again: {ended} has ended"));
                return Ok(());
            }
            Err(e) => {
                fault(format!("not posted again: its start was not written: {e}"));
                return Ok(());
            }
        };
        let words = match self.services.post_beef(&beef, txids).await {
            Ok(words) => words,
            Err(e) => {
                fault(format!("could not post again: {e}"));
                return Ok(());
            }
        };
        if let Err(e) = post.report(&words).await {
            fault(format!(
                "posted again, and its answer was not recorded: {e}"
            ));
        }
        let said = match (refusal_hint(&words, &txid), read_post(&words)) {
            (Some(refused), _) => Some(refused),
            (None, PostAnswer::Accepted { provider }) => Some((provider, HintStatus::Accepted)),
            (None, PostAnswer::NotFinal { said, .. } | PostAnswer::Refused { said }) => {
                fault(format!("posted again and not taken: {said}"));
                None
            }
        };
        if let Some((provider, status)) = said {
            let source = format!("{provider}|{}", status.label());
            if !row.hints.iter().any(|h| h.source == source) {
                let hint = Hint::new(source, status, self.now);
                row.hear_now(state, self.params, snapshot, hint);
            }
        }
        report.posted.push(txid);
        Ok(())
    }
}
