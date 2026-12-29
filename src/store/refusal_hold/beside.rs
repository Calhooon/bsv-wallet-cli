//! The one reading of what the holds keep, for everything that adds up
//! spendable coins: `balance`, the inspector, `GET /health` (and by it the
//! MCP's `wallet_balance`), the sizes of `drain` and `split`, the sums the
//! repair passes print and the error line at the share. A coin a hold keeps is
//! in none of them, whatever its `spendable` column reads.
//!
//! It is the open holds, and beside them those no writer has opened yet, by
//! the select each open uses: the beaten payments' ([`super::beaten`]) and the
//! released payments' found alive again ([`super::reopen_alive`]). A wallet
//! run by commands alone may be read before the next writer comes. A read
//! alone: it creates no table and writes no row.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use sqlx::SqlitePool;

use super::beaten::{self, Sums, BEATEN, BEATEN_REASON};
use super::{beaten_of, open_holds, open_now, readable, released, OpenHold};

/// The condition that the output `o` of the transaction `t` is kept by no
/// hold, `?1` bound to [`Beside::outpoints`].
pub const NOT_KEPT: &str = "(lower(COALESCE(t.txid, '')), o.vout) NOT IN \
     (SELECT value ->> 0, value ->> 1 FROM json_each(?1))";

/// What the holds keep: each holding payment, and each coin once.
#[derive(Debug, Clone, Default)]
pub struct Beside {
    /// The holding payments, each with whether it was beaten.
    payments: BTreeMap<String, bool>,
    /// Each coin: whether a beaten payment's hold keeps it, and its satoshis
    /// (the fewest any hold lists).
    coins: HashMap<(String, i64), (bool, i64)>,
    /// What the beaten payments' families made ([`beaten::Produced`]) that a
    /// sum would count: each coin, and its satoshis in the default basket.
    change: HashMap<(String, i64), i64>,
    /// The holds the operator ended that no writer has opened again yet.
    alive: Vec<OpenHold>,
    /// The beaten holds no writer has opened yet: `(payment, coins, satoshis)`.
    due: Vec<(String, i64, i64)>,
}

impl Beside {
    /// The holds of the store as they stand; none without the record's tables.
    ///
    /// # Errors
    ///
    /// A failed read.
    pub async fn read(reader: &SqlitePool) -> Result<Self> {
        let mut kept = Self::default();
        if !readable(reader).await? {
            return Ok(kept);
        }
        let alive = released::alive_again(reader).await?;
        kept.alive = alive.into_iter().map(|(hold, _)| hold).collect();
        let alive: Vec<String> = kept.alive.iter().map(|h| h.txid.clone()).collect();
        let conn = &mut *reader.acquire().await?;
        let open = open_now(conn, &alive).await?;
        let mut roots = beaten_of(&open);
        for row in open {
            if let Some((coin, satoshis)) = row.coin() {
                kept.keep(coin, row.beaten(), satoshis);
            }
            kept.payments.insert(row.payment.clone(), row.beaten());
        }
        let due = beaten::due_on(conn).await?;
        for payment in due.payments {
            if !roots.contains(&payment) {
                roots.push(payment.clone());
            }
            kept.payments.insert(payment.clone(), true);
            kept.due.push((payment, 0, 0));
        }
        for (payment, source, vout, satoshis) in due.coins {
            kept.keep((source, vout), true, satoshis);
            if let Some(hold) = kept.due.iter_mut().find(|(txid, ..)| *txid == payment) {
                (hold.1, hold.2) = (hold.1 + 1, hold.2 + satoshis);
            }
        }
        for made in beaten::produced_on(conn, &roots).await? {
            let output = (made.txid, made.vout);
            // One a hold counts already is counted there alone.
            let counted = kept.coins.get(&output).is_some_and(|(_, sats)| *sats > 0);
            if made.live && !counted {
                kept.change.insert(output, made.satoshis);
            }
        }
        Ok(kept)
    }

    fn keep(&mut self, (source, vout): (String, i64), beaten: bool, satoshis: i64) {
        let coin = self
            .coins
            .entry((source.to_ascii_lowercase(), vout))
            .or_insert((beaten, satoshis));
        *coin = (coin.0 || beaten, coin.1.min(satoshis));
    }

    /// Whether a hold keeps the coin at `txid`.`vout`, as one it lists or as
    /// one a beaten payment's family made.
    #[must_use]
    pub fn keeps(&self, txid: &str, vout: u32) -> bool {
        let coin = (txid.to_ascii_lowercase(), i64::from(vout));
        self.coins.contains_key(&coin) || self.change.contains_key(&coin)
    }

    /// Every coin kept, as the JSON text [`NOT_KEPT`] binds.
    ///
    /// # Errors
    ///
    /// None in practice: the outpoints are text and numbers.
    pub fn outpoints(&self) -> Result<String> {
        let kept: Vec<_> = self.coins.keys().chain(self.change.keys()).collect();
        Ok(serde_json::to_string(&kept)?)
    }

    /// The payments held and the satoshis kept, by kind, each coin once.
    #[must_use]
    pub fn sums(&self) -> Sums {
        let of = |kind: bool| {
            let sats: i64 = self
                .coins
                .values()
                .filter(|(beaten, _)| *beaten == kind)
                .map(|(_, sats)| *sats)
                .sum();
            (
                self.payments.values().filter(|b| **b == kind).count(),
                u64::try_from(sats).unwrap_or(0),
            )
        };
        Sums {
            refused: of(false),
            beaten: of(true),
            change: u64::try_from(self.change.values().sum::<i64>()).unwrap_or(0),
        }
    }

    /// The default basket's spendable sum beside the holds: the rows
    /// `bsv-wallet balance` counts. The toolbox's `list_outputs` lists an
    /// output when `spendable = 1` and its creating transaction is
    /// `completed`, `unproven`, `nosend` or `sending`, in the named basket
    /// (`is_deleted = 0`), but leaves out a received payment no broadcaster
    /// has taken (`sending`, not ours); it asks nothing of `spent_by`, so
    /// neither does this. The repair passes read it before and after they
    /// write, so the line they print is the balance's own move, never a sum
    /// of the rows they touched (#53).
    ///
    /// # Errors
    ///
    /// A failed read.
    pub async fn basket_sats(&self, reader: &SqlitePool) -> Result<u64> {
        let sats: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COALESCE(SUM(o.satoshis), 0) FROM outputs o \
             JOIN transactions t ON t.transaction_id = o.transaction_id \
             JOIN output_baskets b ON b.basket_id = o.basket_id \
             WHERE o.spendable = 1 \
               AND t.status IN ('completed', 'unproven', 'nosend', 'sending') \
               AND NOT (t.status = 'sending' AND t.is_outgoing = 0) \
               AND b.name = 'default' AND b.is_deleted = 0 AND {NOT_KEPT}"
        )))
        .bind(self.outpoints()?)
        .fetch_one(reader)
        .await?;
        Ok(u64::try_from(sats).unwrap_or(0))
    }
}

/// Every hold as a reader lists them, the oldest first: the open ones, and at
/// `now` those a writer has yet to open. `actions` and `GET /health` list by
/// this, so what they list and what they add up are the same holds.
///
/// # Errors
///
/// A failed read.
pub async fn listed_holds(reader: &SqlitePool, now: i64) -> Result<Vec<OpenHold>> {
    let mut holds = open_holds(reader).await?;
    let kept = Beside::read(reader).await?;
    for hold in kept.alive {
        // One a writer opened between the two reads is listed already.
        if holds.iter().all(|h| h.txid != hold.txid) {
            let opened_at = now;
            holds.push(OpenHold { opened_at, ..hold });
        }
    }
    for (txid, held_inputs, held_satoshis) in kept.due {
        // A refused payment's hold that the road is about to take over.
        holds.retain(|h| h.txid != txid);
        holds.push(OpenHold {
            txid,
            opened_at: now,
            road: BEATEN.to_string(),
            reason: BEATEN_REASON.to_string(),
            held_inputs,
            held_satoshis,
            tx_status: Some("failed".to_string()),
            req_status: Some("doubleSpend".to_string()),
        });
    }
    Ok(holds)
}
