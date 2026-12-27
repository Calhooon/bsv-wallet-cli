//! What became of a payment once it was posted, and what a person is told of
//! it (#746). It is in exactly one of three states ([`State`]), and every
//! sentence, exit code and `--json` word follows from that one:
//!
//! 1. sent: a broadcaster took it, or a node holds it, or it is mined;
//! 2. NOT sent: every broadcaster that received it answered that it keeps
//!    nothing, it was found absent, and the wallet has failed it. The one
//!    state in which it is safe to pay again. The wallet library gives a
//!    failed payment's coins back only once it has checked each again, a
//!    minute later at the soonest, and the sentence says so until then;
//! 3. not settled: everything else. It may still be mined, so it must not be
//!    paid again.
//!
//! The state is read from what the wallet recorded ([`read`]), and [`judge`]
//! is the one judgment. `send`, `split`, `drain` and `gift-send` reach it
//! through [`after_post`], the served `createAction` and `signAction` through
//! [`read`]. No command reads a provider's words for itself.

use bsv_wallet_toolbox::{StorageSqlx, WalletServices};
use serde_json::json;

use crate::broadcast_verify::{BroadcastVerification, PresenceReport};
use crate::refusal_hold::release::{kept_on_record, may_hold_now, open_hold, who_may_hold, Why};
use crate::server::broadcast_follow_up::apply_presence_report;
use crate::store::refusal_hold::{payment_words, still_spends};
use crate::tracker_host::TickOptions;

/// The exit code of a command whose payment is not settled: neither done (0)
/// nor failed (1), nor a usage error (2).
pub const EXIT_CODE: u8 = 3;

/// `code` under `--json`.
pub const CODE: &str = "NOT_SETTLED";

/// What the network said of the payment when it was asked right after the
/// post: the one thing the record does not keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// Not asked, or no answer that decides: the record alone does.
    Nothing,
    /// A broadcaster or a chain index has it. The record can say otherwise:
    /// another road (the daemon's pass, `cleanup-abandoned`) read it absent
    /// and retired it while this question was out.
    Held,
    /// The broadcaster asked and every chain index have no such transaction.
    Absent,
    /// The broadcaster asked keeps it beside another transaction that spends
    /// the same coin.
    Contended,
}

impl From<BroadcastVerification> for Asked {
    fn from(verification: BroadcastVerification) -> Self {
        match verification {
            BroadcastVerification::Rejected => Self::Absent,
            BroadcastVerification::Contended => Self::Contended,
            BroadcastVerification::Confirmed => Self::Held,
            BroadcastVerification::Inconclusive => Self::Nothing,
        }
    }
}

/// What the wallet recorded of a posted payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded<'a> {
    /// Its transaction's status; `None` where the store has no row.
    pub transaction: Option<&'a str>,
    /// Its proof request's status; `None` where there is none.
    pub request: Option<&'a str>,
    /// Its hold is open.
    pub held: bool,
    /// A broadcaster may still hold it ([`may_hold_now`]).
    pub may_be_held: bool,
    /// A broadcaster took it, or a node was seen to hold it
    /// ([`crate::retire_guard::broadcaster_took`]).
    pub taken: bool,
}

/// Where a posted payment stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Sent.
    Taken,
    /// Failed, with nobody left who may hold it: safe to pay again.
    NotSent,
    /// Neither: it may still be mined.
    NotSettled,
}

/// The one judgment. A take stands unless the network, asked since, has no
/// such transaction or contends it; a payment is not sent only where nothing
/// at all speaks for it any more. What is left is not settled, so a status
/// this does not know is not settled either.
#[must_use]
pub fn judge(recorded: Recorded<'_>, asked: Asked) -> State {
    let mined = recorded.transaction == Some("completed");
    let live = matches!(recorded.transaction, Some("sending" | "unproven"));
    // A request being looked at again reads as taken to the retire guard,
    // which keeps what it cannot rule out: no take is on record by it.
    let taken = recorded.taken && live && recorded.request != Some("unfail");
    if mined || (taken && matches!(asked, Asked::Nothing | Asked::Held)) {
        return State::Taken;
    }
    let failed = recorded.transaction == Some("failed") && recorded.request == Some("invalid");
    let has_it = matches!(asked, Asked::Held | Asked::Contended);
    let somebody = recorded.taken || recorded.may_be_held || has_it;
    if failed && !somebody && !recorded.held {
        return State::NotSent;
    }
    State::NotSettled
}

/// What a caller is told of a posted payment: its [`State`], in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Sent: the caller's own words.
    Taken,
    /// Not sent: safe to pay again.
    NotSent(NotSent),
    /// Not settled: not to be paid again.
    NotSettled(NotSettled),
}

/// Where the payment `txid` stands by the wallet's record, the network
/// having answered `asked`. A record that could not be read is "could not
/// look": not settled.
pub async fn read(storage: &StorageSqlx, txid: &str, asked: Asked) -> Outcome {
    match read_record(storage, txid, asked).await {
        Ok(outcome) => outcome,
        Err(fault) => {
            tracing::error!(txid, fault = %format!("{fault:#}"), "what became of a posted payment could not be read");
            let why = format!(
                "what became of it could not be read ({fault:#}), and it may still be mined"
            );
            Outcome::NotSettled(NotSettled::of(txid, false, why))
        }
    }
}

async fn read_record(storage: &StorageSqlx, txid: &str, asked: Asked) -> anyhow::Result<Outcome> {
    let pool = storage.pool();
    let hold = open_hold(storage, txid).await?;
    let waiting = may_hold_now(storage, txid, hold.as_ref()).await?;
    let taken = crate::retire_guard::broadcaster_took(pool, txid).await?;
    // Last, so that no word read before it is older than the status.
    let (transaction, request) = payment_words(pool, txid).await?;
    let recorded = Recorded {
        transaction: transaction.as_deref(),
        request: request.as_deref(),
        held: hold.is_some(),
        may_be_held: !waiting.is_empty(),
        taken,
    };
    match judge(recorded, asked) {
        State::Taken => return Ok(Outcome::Taken),
        State::NotSent => {
            let locked = still_spends(pool, txid).await?;
            let txid = txid.to_string();
            return Ok(Outcome::NotSent(NotSent { txid, locked }));
        }
        State::NotSettled => {}
    }
    let contended =
        asked == Asked::Contended || kept_on_record(storage, txid).await? == Some(Why::Contending);
    let why = if contended {
        CONTENDED.to_string()
    } else if taken {
        "a broadcaster took it, but nobody asked since has it: it may still be mined".to_string()
    } else if !waiting.is_empty() {
        format!("{}: it may still be mined", who_may_hold(&waiting, "it"))
    } else if asked == Asked::Held {
        "a broadcaster or a chain index has it: it may still be mined".to_string()
    } else {
        "every broadcaster refused it, but the wallet could not make sure that it is gone: it \
         may still be mined"
            .to_string()
    };
    let mut told = NotSettled::of(txid, hold.is_some(), why);
    told.failed = recorded.transaction == Some("failed");
    Ok(Outcome::NotSettled(told))
}

/// What became of the payment `txid` a command just posted, `report` the
/// network's answer: what the served `createAction` does with that answer is
/// done first ([`apply_presence_report`]: what was seen is recorded, a payment
/// nobody holds is retired, one somebody may hold is held), then the record
/// is [`read`].
pub async fn after_post(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    opts: &TickOptions,
    txid: &str,
    report: &PresenceReport,
) -> Outcome {
    let mut report = report.clone();
    if contended_on_record(storage, txid, &report).await {
        report.verification = BroadcastVerification::Contended;
    }
    // The ancestors are the served door's to credit: a command names none.
    apply_presence_report(storage, services, opts, txid, &[], &report).await;
    read(storage, txid, report.verification.into()).await
}

/// Whether a broadcaster contends `txid` by its last word on record, where
/// neither a take nor the network's answer in `report` stands against it.
async fn contended_on_record(storage: &StorageSqlx, txid: &str, report: &PresenceReport) -> bool {
    if report.evidence.is_some() || report.verification == BroadcastVerification::Rejected {
        return false;
    }
    let contends = kept_on_record(storage, txid).await;
    let took = crate::retire_guard::broadcaster_took(storage.pool(), txid).await;
    // A record that could not be read opens no hold; `read` says it.
    matches!((contends, took), (Ok(Some(Why::Contending)), Ok(false)))
}

/// A payment that was not sent: a command's error, exit code 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSent {
    txid: String,
    /// Its coins wait for the wallet library's check of them.
    locked: bool,
}

impl std::fmt::Display for NotSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let coins = if self.locked {
            "Its coins come back once the wallet has checked them again, a minute or more from \
             now (`bsv-wallet daemon` and `serve` do it by themselves)"
        } else {
            "Its coins are back"
        };
        write!(
            f,
            "broadcast rejected: every broadcaster that received transaction {} refused it, and \
             it was found nowhere. The funds were NOT sent: the wallet has failed the payment, \
             and it is safe to pay again. {coins}. The commonest cause is error 465 \"fee too \
             low\": the wallet presented a chain of unconfirmed transactions, and the fee was \
             charged for all of them. Fetch merkle proofs for the confirmed ancestors (run \
             `bsv-wallet tick` with CHAINTRACKS_URL set) or fund from a confirmed UTXO, then \
             retry.",
            self.txid
        )
    }
}

impl std::error::Error for NotSent {}

/// Why a contended payment is not settled.
const CONTENDED: &str = "a broadcaster holds it beside another transaction that spends the same \
     coin: one of the two will be mined, and it may be this one";

/// What was handed over, which decides what is not to be done again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    /// A payment of this wallet's; `held` when its hold is open.
    Payment { held: bool },
    /// The claim of a gift; `offered_again` when the wallet keeps it to offer
    /// it again itself.
    Claim { offered_again: bool },
}

/// A payment, or a claim, handed over and not settled. A command's error,
/// which [`exit_code`] tells apart from a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSettled {
    txid: String,
    act: Act,
    /// Why, as the sentence says it.
    why: String,
    /// The wallet has failed it (`REFUSED_PAYMENT_COINS=release`).
    failed: bool,
}

impl NotSettled {
    fn of(txid: &str, held: bool, why: String) -> Self {
        Self {
            txid: txid.to_string(),
            act: Act::Payment { held },
            why,
            failed: false,
        }
    }

    /// The payment `txid`, contended; `held` when its hold is open.
    #[must_use]
    pub fn payment(txid: &str, held: bool) -> Self {
        Self::of(txid, held, CONTENDED.to_string())
    }

    /// The gift's claim `txid`, contended.
    #[must_use]
    pub fn claim(txid: &str) -> Self {
        Self {
            act: Act::Claim {
                offered_again: false,
            },
            ..Self::payment(txid, false)
        }
    }

    /// The gift's claim `txid`, which a broadcaster received and did not say
    /// it let go: `said` is what came back, by name. The wallet offers it again.
    #[must_use]
    pub fn claim_unanswered(txid: &str, said: &str) -> Self {
        let why = format!(
            "a broadcaster that received it did not say that it let it go ({said}), so it may \
             still be mined"
        );
        Self {
            act: Act::Claim {
                offered_again: true,
            },
            ..Self::of(txid, false, why)
        }
    }

    /// Whether the wallet has failed the payment all the same, and gives its
    /// coins back: then nothing more of it is to be recorded.
    #[must_use]
    pub const fn failed(&self) -> bool {
        self.failed
    }

    /// The answer under `--json`.
    #[must_use]
    pub fn json(&self) -> serde_json::Value {
        json!({
            "code": CODE,
            "status": "not settled",
            "txid": self.txid,
            "message": self.to_string(),
        })
    }
}

impl std::fmt::Display for NotSettled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { txid, why, .. } = self;
        let (again, see) = match self.act {
            Act::Payment { held: true } => ("DO NOT PAY AGAIN", "`bsv-wallet actions --held` and "),
            Act::Payment { held: false } => ("DO NOT PAY AGAIN", "`bsv-wallet actions` and "),
            Act::Claim {
                offered_again: false,
            } => ("DO NOT CLAIM IT AGAIN", ""),
            Act::Claim {
                offered_again: true,
            } => (
                "DO NOT CLAIM IT AGAIN: the wallet offers it again itself, by `daemon`, `serve` \
                 or `bsv-wallet tracker-tick`, until a broadcaster answers",
                "",
            ),
        };
        write!(
            f,
            "not settled: {txid} was handed over, and {why}. {again}. To see what became of it: \
             {see}`GET /tx/{txid}` on the wallet's server"
        )
    }
}

impl std::error::Error for NotSettled {}

/// The exit code of a command that ended in `fault`, said here: a
/// [`NotSettled`] on stderr, and under `json` as one object on stdout.
///
/// # Errors
///
/// `fault` itself when it is any other.
pub fn exit_code(fault: anyhow::Error, json: bool) -> anyhow::Result<u8> {
    let Some(told) = fault.downcast_ref::<NotSettled>() else {
        return Err(fault);
    };
    if json {
        println!("{}", told.json());
    }
    eprintln!("{told}");
    Ok(EXIT_CODE)
}

#[cfg(test)]
mod tests;
