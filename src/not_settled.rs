//! What a person is told of a payment that was handed over and that a
//! broadcaster keeps without having taken it: that it is not settled, and
//! must not be paid again. The commonest is one it contends: another
//! transaction spends the same coin, and one of the two will be mined, ours
//! perhaps. The judgment is not made here: it is the verdict's
//! ([`BroadcastVerification::Contended`]) and the post record's
//! ([`kept_on_record`]).

use bsv_wallet_toolbox::{StorageSqlx, WalletServices};
use serde_json::json;

use crate::broadcast_verify::{BroadcastVerification, PresenceReport};
use crate::refusal_hold::release::{kept_on_record, Why};
use crate::refusal_hold::{hold_contended, hold_on_absence, AtAbsence, Holding, Road};
use crate::tracker_host::TickOptions;

/// The exit code of a command whose payment is not settled: neither done (0)
/// nor failed (1), nor a usage error (2).
pub const EXIT_CODE: u8 = 3;

/// `code` under `--json`.
pub const CODE: &str = "NOT_SETTLED";

/// What was handed over, which decides what is not to be done again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    /// A payment of this wallet's; `held` when its hold is open.
    Payment { held: bool },
    /// The claim of a gift.
    Claim,
}

/// A payment, or a claim, handed over and not settled. A command's error,
/// which [`exit_code`] tells apart from a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSettled {
    txid: String,
    act: Act,
    /// Kept beside another transaction of the same coin; otherwise kept by
    /// another word (a parent the broadcaster waits for).
    contended: bool,
}

impl NotSettled {
    /// The payment `txid`, contended; `held` when its hold is open.
    #[must_use]
    pub fn payment(txid: &str, held: bool) -> Self {
        Self {
            txid: txid.to_string(),
            act: Act::Payment { held },
            contended: true,
        }
    }

    /// The gift's claim `txid`, contended.
    #[must_use]
    pub fn claim(txid: &str) -> Self {
        Self {
            txid: txid.to_string(),
            act: Act::Claim,
            contended: true,
        }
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
        let txid = &self.txid;
        let kept = if self.contended {
            "a broadcaster holds it beside another transaction that spends the same coin: one of \
             the two will be mined, and it may be this one"
        } else {
            "a broadcaster says that it keeps it, and it may still be mined"
        };
        let (again, see) = match self.act {
            Act::Payment { held: true } => ("DO NOT PAY AGAIN", "`bsv-wallet actions --held` and "),
            Act::Payment { held: false } => ("DO NOT PAY AGAIN", "`bsv-wallet actions` and "),
            Act::Claim => ("DO NOT CLAIM IT AGAIN", ""),
        };
        write!(
            f,
            "not settled: {txid} was handed over, and {kept}. {again}. To see what became of it: \
             {see}`GET /tx/{txid}` on the wallet's server"
        )
    }
}

impl std::error::Error for NotSettled {}

/// Whether the payment `txid`, just posted, is one a broadcaster keeps
/// without having taken it: by `report`, or by its own last word on record
/// where no network evidence and no broadcaster's take stands against it. Its
/// hold is opened then, as every road opens it
/// ([`hold_contended`], under `opts`' `REFUSED_PAYMENT_COINS`).
///
/// # Errors
///
/// A failed read or write. The payment was handed over all the same, and the
/// error says so.
pub async fn of_payment(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    opts: &TickOptions,
    txid: &str,
    report: &PresenceReport,
) -> anyhow::Result<Option<NotSettled>> {
    let read = read(storage, services, opts, txid, report).await;
    read.map_err(|fault| {
        fault.context(format!(
            "{txid} was handed over, and what became of it could not be read: do not pay again \
             before `GET /tx/{txid}` or `bsv-wallet actions` says that it is gone"
        ))
    })
}

async fn read(
    storage: &StorageSqlx,
    services: &dyn WalletServices,
    opts: &TickOptions,
    txid: &str,
    report: &PresenceReport,
) -> anyhow::Result<Option<NotSettled>> {
    let asked = report.verification;
    let took = crate::retire_guard::broadcaster_took(storage.pool(), txid).await?;
    let kept = if asked == BroadcastVerification::Contended {
        Some(Why::Contending)
    } else if took || report.evidence.is_some() {
        None
    } else {
        kept_on_record(storage, txid).await?
    };
    // Another word that keeps it is told of only where the payment would be
    // called absent.
    let contended = kept == Some(Why::Contending);
    if !contended && (kept.is_none() || asked != BroadcastVerification::Rejected) {
        return Ok(None);
    }
    let held = if took {
        false
    } else {
        let holding = Holding::new(opts.refused_coins, Road::CreateAction);
        let now = chrono::Utc::now().timestamp();
        let proof = Some((services, opts));
        let at = if contended {
            hold_contended(storage, txid, holding, true, now, proof).await?
        } else {
            hold_on_absence(storage, txid, holding, true, now, proof).await?
        };
        matches!(at, AtAbsence::Held | AtAbsence::Open)
    };
    Ok(Some(NotSettled {
        txid: txid.to_string(),
        act: Act::Payment { held },
        contended,
    }))
}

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
