//! How deep the competitor of a beaten payment stands.
//!
//! A payment of ours is beaten when another transaction (its competitor)
//! spends one of its inputs and is mined. One block is not the end of it:
//! that block can still be replaced, and our payment can still be mined in
//! the next. Until the competitor is `SPEND_DEPTH` blocks deep, a hold of road
//! `beaten` keeps every coin the payment and all that is built on it spent
//! ([`crate::store::refusal_hold::beaten`]).
//!
//! [`Judge`] is the one place that says how deep: the competitor's checked
//! proof, kept on the payment's tracker row ([`crate::tracker_host::beaten`]),
//! against our own tip and header. It is run by the holds' close step, over
//! the payments an open hold concerns and no others. Where the row keeps no
//! proof it asks for one: each named competitor's path, and its bytes only
//! when a path came. An ask that brings no proof waits ten minutes
//! (`TRACKER_AGE_SECS`), then twice as long, up to 64 times it; after
//! [`MAX_ASKS_PER_TX`] of them (106 and a half hours at the default) it asks
//! no more. A read that failed is no answer and no ask: it is made again ten
//! minutes later.
//!
//! A hold that ended is not done with: [`watch`] reads our header at its
//! competitor's height again at every close step, the round before a spend
//! included, until that block is more than [`TIP_RING`] deep, the blocks a
//! reorganisation is looked for in without the feed. So a block that is gone
//! opens its hold again whoever ended it, and with no pass and no feed between.

use anyhow::Result;
use bsv_sdk::transaction::MerklePath;
use bsv_tracker::{Headers, Height, Timestamp};
use bsv_wallet_toolbox::services::traits::{GetMerklePathResult, ProviderVerdict};
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use crate::store::competitors::inputs_of;
use crate::store::refusal_hold::beaten as holds;
use crate::tracker_host::beaten::{self as kept, CompetitorProof};
use crate::tracker_host::{
    backoff, look_again, open_split_floor, ring_learns, HeaderSnapshot, TickOptions,
    DEFAULT_AGE_SECS, DEFAULT_SPEND_DEPTH, MAX_ASKS_PER_TX, TIP_RING,
};

/// What a payment's row keeps of its competitors, as a [`Stands`] carries it.
pub use crate::tracker_host::beaten::Beaten;

/// How many payments one pass asks about.
const ASKED_A_PASS: usize = 20;

/// Where the competitor of a beaten payment stands. A word that may end a hold
/// carries what the payment's row kept when it was judged: the write that ends
/// one asks that the row still keeps it
/// ([`crate::store::refusal_hold::end_by_competitor`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stands {
    /// Its checked proof is at the spend depth.
    AtDepth(Beaten),
    /// Its checked proof is short of the depth, or its header was not read.
    Short,
    /// No proof of it stands, and it is asked for again.
    Unproven,
    /// No proof of it stands, and the asking is over.
    NeverFound(Beaten),
}

/// A competitor whose checked proof is at the spend depth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Taker {
    /// The competitor's.
    pub txid: String,
    /// The outpoints its bytes spend.
    pub takes: Vec<(String, i64)>,
    /// What the payment's row kept when it was judged ([`Stands`]).
    pub judged: Beaten,
}

/// One pass's reads, shared by the payments it judges.
pub struct Judge<'a, V: ?Sized> {
    storage: &'a StorageSqlx,
    services: &'a V,
    opts: &'a TickOptions,
    now: Timestamp,
    floor: Option<Height>,
    headers: HeaderSnapshot,
    asks_left: usize,
}

/// Look again at the competitor's block of every hold a competitor ended, the
/// beaten payment's own or one of what is built on it, while a reorganisation
/// can reach it (the module's list), and open again each hold whose block is
/// gone: our tip is below it, or our header at its
/// height carries another root. A header that was not read says nothing. No
/// service is asked when no hold is watched.
///
/// # Errors
///
/// A failed read of the holds or of the open splits, or a failed write.
pub async fn watch<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    now: i64,
) -> Result<()> {
    let watched = holds::watched(storage.pool()).await?;
    if watched.is_empty() {
        return Ok(());
    }
    let at = u64::try_from(now).unwrap_or(0);
    let mut judge = Judge::begin(storage, services, opts, at).await?;
    let (now, look_at) = look_again(at)?;
    for payment in watched {
        match judge.still_there(&payment).await {
            Ok(true) => {}
            Ok(false) => {
                log_held_again(holds::open_replaced(storage, &payment, now, look_at).await?);
            }
            Err(e) => tracing::warn!(
                marker = "beaten_not_judged",
                txid = %payment,
                error = %e,
                "whether the block of the transaction that beat this payment still stands could not be read"
            ),
        }
    }
    Ok(())
}

/// What a look at a stored proof found.
enum Look {
    Deep,
    Short,
    /// The header or the tip was not read.
    Unread,
    /// Our header at its height carries another root.
    Replaced,
}

/// What reading the competitors a broadcaster named brought.
pub(crate) enum Named {
    /// A checked proof of one, kept on the payment's row.
    Kept(Beaten),
    /// Every one was answered, and none with a proof that stands.
    Nothing,
    /// A source could not look, or this pass may ask no more.
    CouldNotLook,
}

/// What asking for a competitor brought.
enum Asked {
    Found(CompetitorProof),
    /// Every name was answered, and none with a proof that stands.
    Nothing,
    /// A source could not look, or a header was not read.
    Fault,
}

impl<'a, V: WalletServices + ?Sized> Judge<'a, V> {
    /// A pass at `now`: the tip and the open splits are read once.
    ///
    /// # Errors
    ///
    /// A failed read of the open splits.
    pub async fn begin(
        storage: &'a StorageSqlx,
        services: &'a V,
        opts: &'a TickOptions,
        now: Timestamp,
    ) -> Result<Self> {
        Ok(Self {
            storage,
            services,
            opts,
            now,
            floor: open_split_floor(storage).await?,
            headers: HeaderSnapshot::take(services, []).await,
            asks_left: ASKED_A_PASS,
        })
    }

    /// Where the competitor of `payment` stands, asking for a proof where
    /// none does. A payment whose record could not be read or written is
    /// logged and reads [`Stands::Short`]: nothing is concluded of it.
    pub async fn stands(&mut self, payment: &str) -> Stands {
        match self.payment(payment).await {
            Ok(stands) => stands,
            Err(e) => {
                tracing::warn!(
                    marker = "beaten_not_judged",
                    txid = %payment,
                    error = %e,
                    "how deep the transaction that beat this payment is could not be read: its hold stands"
                );
                Stands::Short
            }
        }
    }

    /// The competitor of `payment` and what it takes, by the bytes of its
    /// checked proof, once that proof is at the depth and kept on the row;
    /// `None` while it is not ([`Self::stands`]).
    pub async fn takes_at_depth(&mut self, payment: &str) -> Option<Taker> {
        match self.stands(payment).await {
            Stands::AtDepth(row) => taker(row),
            _ => None,
        }
    }

    /// What [`Self::takes_at_depth`] would answer were `names` kept on the
    /// row: the same reads and the same asks, with nothing written (a dry
    /// run's).
    ///
    /// # Errors
    ///
    /// A failed read.
    pub async fn would_take_at_depth(
        &mut self,
        payment: &str,
        names: &[String],
    ) -> Result<Option<Taker>> {
        let mut row = kept::read(self.storage, payment).await?;
        add_names(&mut row, names);
        if row.next_at.is_some_and(|at| at > self.now) {
            return Ok(None);
        }
        let mut proof = row.proof.take();
        if let Some(kept) = &proof {
            if matches!(self.look(kept).await, Look::Replaced) {
                proof = None;
            }
        }
        if proof.is_none() {
            let (inputs, names) = self.asked_for(payment, &row).await?;
            proof = self.in_the_store(&names, &inputs).await?;
            if proof.is_none() && row.asks < MAX_ASKS_PER_TX && self.asks_left > 0 {
                self.asks_left -= 1;
                if let Asked::Found(found) = self.ask(&names, &inputs).await {
                    proof = Some(found);
                }
            }
        }
        let Some(proof) = proof else {
            return Ok(None);
        };
        if !matches!(self.look(&proof).await, Look::Deep) {
            return Ok(None);
        }
        row.proof = Some(proof);
        Ok(taker(row))
    }

    /// Read the competitors `names`, which a broadcaster gave for `payment`,
    /// and with `on_record` those its request and its row name too. A proof
    /// that checks is kept on the row; nothing else is written, so the pace
    /// and the count of the close step's own asks stay as they are.
    ///
    /// # Errors
    ///
    /// A failed read or write.
    pub(crate) async fn read_named(
        &mut self,
        payment: &str,
        names: &[String],
        on_record: bool,
    ) -> Result<Named> {
        let was = kept::read(self.storage, payment).await?;
        if was.proof.is_some() {
            return Ok(Named::Kept(was));
        }
        let (inputs, mut all) = self.asked_for(payment, &was).await?;
        if !on_record {
            all.clear();
        }
        all.extend(names.iter().cloned());
        all.sort();
        all.dedup();
        if all.is_empty() {
            return Ok(Named::Nothing);
        }
        let proof = match self.in_the_store(&all, &inputs).await? {
            Some(proof) => proof,
            None if self.asks_left == 0 || self.services.get_chain_tracker().await.is_err() => {
                return Ok(Named::CouldNotLook);
            }
            None => {
                self.asks_left -= 1;
                match self.ask(&all, &inputs).await {
                    Asked::Found(proof) => proof,
                    Asked::Nothing => return Ok(Named::Nothing),
                    Asked::Fault => return Ok(Named::CouldNotLook),
                }
            }
        };
        let mut row = was.clone();
        add_names(&mut row, std::slice::from_ref(&proof.txid));
        // `tracker-tick` may be the first to need the holds' tables.
        crate::store::refusal_hold::ensure_schema(self.storage).await?;
        self.record(payment, &mut row, Asked::Found(proof)).await?;
        if !self.keep(payment, (&was, &row)).await? {
            // Another writer was here since the read: read again.
            return Ok(Named::CouldNotLook);
        }
        Ok(Named::Kept(row))
    }

    /// Keep `names`, which a chain index gave as mined spends of the inputs
    /// `taken` of `payment`, on its row beside the ones it is asked for by
    /// already. The asking starts over for a name not seen before.
    ///
    /// # Errors
    ///
    /// A failed read or write.
    pub async fn name(
        &mut self,
        payment: &str,
        (names, taken): (&[String], &[(String, i64)]),
    ) -> Result<()> {
        loop {
            let was = kept::read(self.storage, payment).await?;
            let mut row = was.clone();
            let new = add_names(&mut row, names);
            if row.proof.is_none() {
                row.taken.extend(taken.iter().cloned());
                row.taken.sort();
                row.taken.dedup();
            }
            if !new && row.taken.len() == was.taken.len() {
                return Ok(());
            }
            // Not kept: another writer was here since the read. Its row is
            // read, and the names are added to that.
            if self.keep(payment, (&was, &row)).await? {
                return Ok(());
            }
        }
    }

    /// The outpoints `payment` spends by its bytes, and every name its
    /// competitor is asked for by: those on its request and on its `row`.
    async fn asked_for(
        &self,
        payment: &str,
        row: &Beaten,
    ) -> Result<(Vec<(String, i64)>, Vec<String>)> {
        let (inputs, mut names) = holds::subject(self.storage.pool(), payment).await?;
        names.extend(row.competitors.iter().cloned());
        names.sort();
        names.dedup();
        Ok((inputs, names))
    }

    /// Whether the block the row of `txid` keeps for its competitor is still
    /// in our chain, as far as could be read. Past the reach of a
    /// reorganisation the row says so and is looked at no more.
    async fn still_there(&mut self, txid: &str) -> Result<bool> {
        let was = kept::read(self.storage, txid).await?;
        let mut row = was.clone();
        let Some(proof) = &row.proof else {
            return Ok(true);
        };
        let height = proof.height;
        match self.headers.tip() {
            None => return Ok(true),
            Some((tip, _)) if tip < height => return Ok(false),
            Some(_) => {}
        }
        match self.look(proof).await {
            Look::Replaced => return Ok(false),
            Look::Unread => return Ok(true),
            Look::Deep | Look::Short => {}
        }
        let settled = self.deeper_than(height, TIP_RING as u64);
        if self.take_the_hash(&mut row) || settled {
            row.settled = settled;
            // Not kept where another writer was here since the read: the next
            // step looks again.
            self.keep(txid, (&was, &row)).await?;
        }
        Ok(true)
    }

    /// Whether a block at `height` has `blocks` blocks or more on it, under no
    /// open split.
    fn deeper_than(&self, height: Height, blocks: u64) -> bool {
        self.floor.is_none_or(|floor| floor > height) && depth(&self.headers, height) > blocks
    }

    /// The hash of our header at the height of the row's proof, whose root it
    /// was just found to carry, kept in place of the one of a block that was
    /// replaced by another with the same root: a later word that this block is
    /// gone names it by its own hash. Answers whether it moved.
    fn take_the_hash(&self, row: &mut Beaten) -> bool {
        let Some(proof) = &mut row.proof else {
            return false;
        };
        match self.headers.header_at(proof.height) {
            Ok(Some(ours)) if ours.hash != proof.header_hash => {
                proof.header_hash = ours.hash;
                true
            }
            _ => false,
        }
    }

    async fn payment(&mut self, txid: &str) -> Result<Stands> {
        let was = kept::read(self.storage, txid).await?;
        let mut row = was.clone();
        if row.next_at.is_some_and(|at| at > self.now) {
            return Ok(match row.proof {
                Some(_) => Stands::Short,
                None => Stands::Unproven,
            });
        }
        if let Some(proof) = &was.proof {
            match self.look(proof).await {
                // Nothing was read, so nothing was looked at: a wait that has
                // passed stays as stored, and the next step looks.
                Look::Unread => return Ok(Stands::Short),
                deep @ (Look::Deep | Look::Short) => {
                    // The look ends the wait it waited out, in the write it
                    // makes or in one of its own: a replaced block named again
                    // starts a wait only where none is stored
                    // ([`holds::open_again_on`]), so between any two waits the
                    // proof is looked at.
                    let waited = row.next_at.take().is_some();
                    let moved = self.take_the_hash(&mut row);
                    let kept = !(moved || waited) || self.keep(txid, (&was, &row)).await?;
                    if !kept || matches!(deep, Look::Short) {
                        return Ok(Stands::Short);
                    }
                    ring_learns(self.storage, self.services, &mut self.headers).await?;
                    return Ok(Stands::AtDepth(row));
                }
                Look::Replaced => {
                    // Each hold this proof ended is opened again now, ahead of any
                    // ask, and the proof kept for the next look: the watch may
                    // have read nothing this step. One that ends from here on
                    // is opened by the write that lets the proof go.
                    let (now, look_at) = look_again(self.now)?;
                    let opened = holds::open_replaced(self.storage, txid, now, look_at).await?;
                    if !opened.is_empty() {
                        log_held_again(opened);
                        return Ok(Stands::Short);
                    }
                    log_replaced(txid, proof);
                    row = Beaten {
                        competitors: row.competitors,
                        ..Beaten::default()
                    };
                }
            }
        }
        let (inputs, names) = self.asked_for(txid, &row).await?;
        let asked = match self.in_the_store(&names, &inputs).await? {
            Some(proof) => Asked::Found(proof),
            None if row.asks >= MAX_ASKS_PER_TX => return Ok(Stands::NeverFound(row)),
            None if self.asks_left == 0 => {
                if row != was {
                    self.keep(txid, (&was, &row)).await?;
                }
                return Ok(Stands::Unproven);
            }
            None => {
                self.asks_left -= 1;
                self.ask(&names, &inputs).await
            }
        };
        let stands = self.record(txid, &mut row, asked).await?;
        if !self.keep(txid, (&was, &row)).await? {
            // Another writer was here since the read: what it wrote stands,
            // and the next look judges by that.
            return Ok(Stands::Short);
        }
        if matches!(stands, Stands::AtDepth(_)) {
            ring_learns(self.storage, self.services, &mut self.headers).await?;
        }
        Ok(stands)
    }

    /// Write on `row` what asking brought, and where the competitor stands
    /// by it.
    async fn record(&mut self, txid: &str, row: &mut Beaten, asked: Asked) -> Result<Stands> {
        match asked {
            Asked::Found(proof) => {
                let deep = matches!(self.look(&proof).await, Look::Deep);
                holds::taken(self.storage, txid, &takes(&proof)).await?;
                *row = Beaten {
                    competitors: std::mem::take(&mut row.competitors),
                    proof: Some(proof),
                    ..Beaten::default()
                };
                return Ok(if deep {
                    Stands::AtDepth(row.clone())
                } else {
                    Stands::Short
                });
            }
            Asked::Fault => row.next_at = Some(self.now.saturating_add(DEFAULT_AGE_SECS)),
            Asked::Nothing => {
                let pause = backoff(self.opts.age_threshold, row.asks);
                row.asks = row.asks.saturating_add(1);
                row.next_at = Some(self.now.saturating_add(pause));
            }
        }
        if row.asks < MAX_ASKS_PER_TX {
            return Ok(Stands::Unproven);
        }
        row.next_at = None;
        tracing::warn!(
            marker = "beaten_competitor_never_found",
            txid,
            asks = row.asks,
            "the transaction that beat this payment was asked for {MAX_ASKS_PER_TX} times and no proof of it was found; it is asked for no more"
        );
        Ok(Stands::NeverFound(row.clone()))
    }

    /// Keep the second of `rows` on the row of `txid` in place of the first,
    /// what was read there; `false`, and nothing written, where another writer
    /// was here since ([`kept::keep`]).
    async fn keep(&mut self, txid: &str, rows: (&Beaten, &Beaten)) -> Result<bool> {
        let (storage, services, opts) = (self.storage, self.services, self.opts);
        let headers = &mut self.headers;
        kept::keep(storage, services, headers, opts, txid, rows, self.now).await
    }

    /// Where `proof` stands against our tip and our header at its height.
    async fn look(&mut self, proof: &CompetitorProof) -> Look {
        let Some(root) = root_of(proof) else {
            return Look::Replaced;
        };
        self.headers.extend(self.services, [proof.height]).await;
        match self.headers.header_at(proof.height) {
            Ok(Some(header)) if header.merkle_root.eq_ignore_ascii_case(&root) => {
                if self.headers.tip().is_none() {
                    Look::Unread
                } else if at_depth(&self.headers, proof.height, self.floor, self.opts) {
                    Look::Deep
                } else {
                    Look::Short
                }
            }
            Ok(Some(_)) => Look::Replaced,
            Ok(None) | Err(_) => Look::Unread,
        }
    }

    /// The proof of one of `names` the wallet library holds, when it stands:
    /// a read of the store and of one header, never an ask.
    async fn in_the_store(
        &mut self,
        names: &[String],
        inputs: &[(String, i64)],
    ) -> Result<Option<CompetitorProof>> {
        for name in names {
            let Some((raw, path)) = holds::proven(self.storage.pool(), name).await? else {
                continue;
            };
            if let Ok(path) = MerklePath::from_binary(&path) {
                if let Asked::Found(proof) = self.check(name, &raw, path, inputs).await {
                    return Ok(Some(proof));
                }
            }
        }
        Ok(None)
    }

    /// Ask for each of `names`: its path, then its bytes when a path came.
    /// With no header service nothing can be checked, so nothing is asked.
    async fn ask(&mut self, names: &[String], inputs: &[(String, i64)]) -> Asked {
        if self.services.get_chain_tracker().await.is_err() {
            return Asked::Nothing;
        }
        let mut answer = Asked::Nothing;
        for name in names {
            match self.ask_one(name, inputs).await {
                Asked::Nothing => {}
                Asked::Fault => answer = Asked::Fault,
                found @ Asked::Found(_) => return found,
            }
        }
        answer
    }

    async fn ask_one(&mut self, name: &str, inputs: &[(String, i64)]) -> Asked {
        let path = match self.services.get_merkle_path(name, false).await {
            Err(_) => return Asked::Fault,
            Ok(said) => match &said.merkle_path {
                Some(hex) => match MerklePath::from_hex(hex) {
                    Ok(path) => path,
                    Err(_) => return Asked::Nothing,
                },
                None if nobody_looked(&said) => return Asked::Fault,
                None => return Asked::Nothing,
            },
        };
        match self.services.get_raw_tx(name, false).await {
            Err(_) => Asked::Fault,
            Ok(said) => match &said.raw_tx {
                Some(raw) => self.check(name, raw, path, inputs).await,
                None if said.could_not_look => Asked::Fault,
                None => Asked::Nothing,
            },
        }
    }

    /// `raw` under `path` as the proof of a competitor: the bytes hash to
    /// `name`, are not 64 long, spend one of `inputs` (what our payment
    /// spends, by our bytes), and our header at the path's height carries its
    /// root.
    async fn check(
        &mut self,
        name: &str,
        raw: &[u8],
        path: MerklePath,
        inputs: &[(String, i64)],
    ) -> Asked {
        let Ok(proof) = bsv_tracker::Proof::new(raw, path) else {
            return Asked::Nothing;
        };
        let theirs = inputs_of(raw).unwrap_or_default();
        if !proof.txid().eq_ignore_ascii_case(name) || !theirs.iter().any(|at| inputs.contains(at))
        {
            return Asked::Nothing;
        }
        let height = proof.height();
        self.headers.extend(self.services, [height]).await;
        let Ok(Some(header)) = self.headers.header_at(height) else {
            return Asked::Fault;
        };
        let Ok(path) = proof.path().to_hex() else {
            return Asked::Nothing;
        };
        let found = CompetitorProof {
            txid: proof.txid().to_string(),
            raw: hex::encode(raw),
            path,
            height,
            header_hash: header.hash,
        };
        match root_of(&found) {
            Some(root) if root.eq_ignore_ascii_case(&header.merkle_root) => Asked::Found(found),
            _ => Asked::Nothing,
        }
    }
}

/// One line for a kept proof whose block is gone.
fn log_replaced(payment: &str, proof: &CompetitorProof) {
    tracing::warn!(
        marker = "beaten_competitor_replaced",
        txid = payment,
        competitor = %proof.txid,
        height = proof.height,
        "the block that held the transaction that beat this payment was replaced; it is asked for again"
    );
}

/// The root `proof`'s path gives its transaction.
fn root_of(proof: &CompetitorProof) -> Option<String> {
    let path = MerklePath::from_hex(&proof.path).ok()?;
    let root = path.compute_root(Some(proof.txid.parse().ok()?)).ok()?;
    Some(root.to_string())
}

/// No source answered the ask for a path: each one faulted, or the ask itself
/// did. A source's clean "no proof" is an answer whatever the others said.
fn nobody_looked(said: &GetMerklePathResult) -> bool {
    let verdicts = said.provider_verdicts();
    let answered = verdicts.iter().any(|v| {
        matches!(
            v,
            ProviderVerdict::NotMined { .. } | ProviderVerdict::Refuted { .. }
        )
    });
    let faulted = verdicts
        .iter()
        .any(|v| matches!(v, ProviderVerdict::Fault { .. }));
    !answered && (faulted || said.error.is_some())
}

/// How deep a block at `height` is under our tip, itself counted; 0 with no
/// tip read, or one below it.
fn depth(headers: &HeaderSnapshot, height: Height) -> u64 {
    headers.tip().map_or(0, |(tip, _)| {
        (u64::from(tip) + 1).saturating_sub(u64::from(height))
    })
}

/// Whether a block at `height` is `SPEND_DEPTH` deep under our tip, below no
/// open split.
fn at_depth(
    headers: &HeaderSnapshot,
    height: Height,
    floor: Option<Height>,
    opts: &TickOptions,
) -> bool {
    floor.is_none_or(|floor| floor > height)
        && depth(headers, height) >= u64::from(opts.spend_depth.max(DEFAULT_SPEND_DEPTH))
}

/// Add `names` to those the competitor of `row`'s payment is asked for by.
/// Answers whether one is new; the asking then starts over where no proof is
/// kept, since what was asked before was asked of others.
fn add_names(row: &mut Beaten, names: &[String]) -> bool {
    let known = row.competitors.len();
    row.competitors.extend(names.iter().cloned());
    row.competitors.sort();
    row.competitors.dedup();
    let new = row.competitors.len() > known;
    if new && row.proof.is_none() {
        row.asks = 0;
        row.next_at = None;
    }
    new
}

/// The outpoints the competitor of `proof` takes, by its bytes.
fn takes(proof: &CompetitorProof) -> Vec<(String, i64)> {
    let raw = hex::decode(&proof.raw).ok();
    raw.and_then(|raw| inputs_of(&raw)).unwrap_or_default()
}

/// The competitor whose proof `judged` keeps.
fn taker(judged: Beaten) -> Option<Taker> {
    let proof = judged.proof.as_ref()?;
    Some(Taker {
        txid: proof.txid.clone(),
        takes: takes(proof),
        judged,
    })
}

/// Log each payment held again because its competitor's block was replaced,
/// with the road its hold is on.
pub(crate) fn log_held_again(held: impl IntoIterator<Item = holds::HeldAgain>) {
    for holds::HeldAgain { payment, road } in held {
        tracing::warn!(
            marker = "refusal_held",
            txid = %payment,
            road,
            reopened = true,
            "payment held again: the block of the transaction that beat it, or beat one it is \
             built on, was replaced; the coins its hold lists wait until that transaction is \
             mined again and SPEND_DEPTH blocks deep, or this payment is"
        );
    }
}

/// Log each payment held as beaten because it is not proven and its row keeps
/// the proof of the transaction that beat it, with the hold it had: the line
/// is where a former road and reason stay readable.
pub(crate) fn log_held_unproven(held: impl IntoIterator<Item = holds::HeldUnproven>) {
    for holds::HeldUnproven { payment, was } in held {
        let (road, reason, ended_by) = was.unwrap_or_default();
        tracing::warn!(
            marker = "refusal_held",
            txid = %payment,
            road = holds::BEATEN,
            was_road = road,
            was_reason = reason,
            was_ended_by = ended_by.unwrap_or_default(),
            "payment held as beaten: it is not mined, and the proof of the transaction that beat \
             it is kept; its coins, and those of what was built on it, wait until that \
             transaction is SPEND_DEPTH blocks deep, or this payment is mined again"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{p2pkh, raw_tx, txid_of};
    use crate::tracker_host::tests as host;
    use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
    use bsv_wallet_toolbox::services::GetRawTxResult;
    use bsv_wallet_toolbox::WriteOne;

    /// The asking for one competitor was over (sixteen asks, none answered),
    /// and a chain index names another: that one is asked for, so the payment
    /// does not wait for the operator. The same name again asks nothing anew.
    #[tokio::test]
    async fn a_new_name_starts_the_asking_over() {
        let (storage, user) = host::wallet_storage().await;
        crate::store::refusal_hold::ensure_schema(&storage)
            .await
            .unwrap();
        let coin = "11".repeat(32);
        let ours = raw_tx(&[(&coin, 0)], &[(900, p2pkh([1; 20]))]);
        let theirs = raw_tx(&[(&coin, 0)], &[(700, p2pkh([2; 20]))]);
        let (payment, competitor) = (txid_of(&ours), txid_of(&theirs));
        sqlx::query(
            "INSERT INTO transactions (user_id, status, reference, is_outgoing, satoshis, version, lock_time, description, txid, raw_tx, created_at, updated_at) \
             VALUES (?, 'sending', 'ours', 1, 0, 1, 0, 'ours', ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .bind(user)
        .bind(&payment)
        .bind(&ours)
        .write_on(&storage)
        .await
        .unwrap();
        let services = MockWalletServices::builder()
            .get_merkle_path_response(host::proof_answer(Some(host::path_of(&competitor, 900))))
            .get_raw_tx_response(MockResponse::Success(GetRawTxResult {
                name: "mock".to_string(),
                txid: competitor.clone(),
                raw_tx: Some(theirs),
                error: None,
                could_not_look: false,
            }))
            .build();
        services.set_header_for_height(host::header(900, &competitor, 0));
        services.set_tip_header(host::header(901, &"0c".repeat(32), 0));
        let opts = TickOptions {
            spend_depth: 2,
            ..host::opts()
        };
        let mut judge = Judge::begin(&storage, &services, &opts, 1).await.unwrap();
        let over = Beaten {
            competitors: vec!["98".repeat(32)],
            asks: MAX_ASKS_PER_TX,
            ..Beaten::default()
        };
        assert!(judge
            .keep(&payment, (&Beaten::default(), &over))
            .await
            .unwrap());
        for (named, found) in [("98".repeat(32), false), (competitor, true)] {
            judge.name(&payment, (&[named], &[])).await.unwrap();
            let kept = kept::read(&storage, &payment).await.unwrap();
            let stands = judge.stands(&payment).await;
            if found {
                assert!(matches!(stands, Stands::AtDepth(_)), "{stands:?}");
            } else {
                assert_eq!(stands, Stands::NeverFound(kept));
            }
        }
        let taken = judge.takes_at_depth(&payment).await;
        assert_eq!(taken.unwrap().takes, [(coin, 0)]);
    }
}
