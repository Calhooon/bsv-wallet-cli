use anyhow::Result;
use bsv_wallet_toolbox::{ListOutputsArgs, WalletInterface};

use crate::context::WalletContext;
use crate::store::refusal_hold::beaten::Sums;

/// `balance`: the default basket's spendable sum. With an open refusal
/// hold the sats an open hold lists are not in it, even where a library
/// step set a held input's column back to spendable, and a line names them
/// ([`held_lines`]): one line for refused payments, one for beaten ones; with
/// none every answer is as before.
pub async fn run(ctx: &WalletContext) -> Result<()> {
    let mut balance: u64 = 0;
    let mut offset: i32 = 0;
    let storage = ctx.wallet.storage();
    crate::refusal_hold::beaten::open(storage, chrono::Utc::now().timestamp()).await?;
    let pool = storage.pool();
    let held: std::collections::HashSet<(String, u32)> = crate::refusal_hold::held_outpoints(pool)
        .await?
        .into_iter()
        .collect();
    let holds = crate::store::refusal_hold::beaten::sums(pool).await?;

    loop {
        let args = ListOutputsArgs {
            basket: "default".to_string(),
            tags: None,
            tag_query_mode: None,
            include: None,
            include_custom_instructions: None,
            include_tags: None,
            include_labels: None,
            limit: Some(100),
            offset: Some(offset),
            seek_permission: None,
        };

        let result = ctx
            .wallet
            .list_outputs(args, Some("bsv-wallet-cli"))
            .await?;

        balance += counted(
            result.outputs.iter().map(|o| {
                let at = (o.outpoint.txid.to_string(), o.outpoint.vout);
                (at, o.satoshis)
            }),
            &held,
        );

        offset += result.outputs.len() as i32;
        if result.outputs.is_empty() || offset >= result.total_outputs as i32 {
            break;
        }
    }

    println!("{}", answer(balance, holds, ctx.json_output));
    Ok(())
}

/// The sats of `listed` (each output's outpoint and sats) that no open
/// hold lists: a held input a library step set back to spendable is never
/// counted.
#[must_use]
pub fn counted(
    listed: impl Iterator<Item = ((String, u32), u64)>,
    held: &std::collections::HashSet<(String, u32)>,
) -> u64 {
    listed
        .filter(|(at, _)| !held.contains(at))
        .map(|(_, sats)| sats)
        .sum()
}

/// What `balance` prints for `balance` sats beside `holds` (the open
/// holds' counts and sums): with none, `N satoshis` or `{"satoshis":N}` as
/// before; with one or more, the held lines after, or `--json`'s
/// `heldByRefusedPayments` and `heldByBeatenPayments`.
#[must_use]
pub fn answer(balance: u64, holds: Sums, json_output: bool) -> String {
    if json_output {
        let mut value = serde_json::json!({ "satoshis": balance });
        for (key, (count, sats)) in [
            ("heldByRefusedPayments", holds.refused),
            ("heldByBeatenPayments", holds.beaten),
        ] {
            if count > 0 {
                value[key] = serde_json::json!({"count": count, "satoshis": sats});
            }
        }
        return value.to_string();
    }
    let mut lines = vec![format!("{balance} satoshis")];
    lines.extend(held_lines(holds));
    lines.join("\n")
}

/// The held lines, each only when a hold of its kind is open.
#[must_use]
pub fn held_lines(holds: Sums) -> Vec<String> {
    let mut lines = Vec::new();
    let (count, sats) = holds.refused;
    if count > 0 {
        lines.push(format!(
            "held by {count} refused payment(s): {sats} satoshis (bsv-wallet actions --held)"
        ));
    }
    let (count, sats) = holds.beaten;
    if count > 0 {
        lines.push(format!(
            "held by {count} beaten payment(s): {sats} satoshis, until the transaction that beat \
             each is SPEND_DEPTH blocks deep (bsv-wallet actions --held)"
        ));
    }
    lines
}

// The default basket's spendable sum, read from the store: the rows
// [`run`] counts (`store::refusal_hold::default_basket_sats`).
pub(crate) use crate::store::refusal_hold::default_basket_sats;

/// The basket name a repair pass reports a row under; a row in no basket
/// reads `(no basket)`.
pub(crate) const BASKET_NAME_SQL: &str = "COALESCE(\
     (SELECT b.name FROM output_baskets b WHERE b.basket_id = o.basket_id), '(no basket)')";

/// Rows a repair pass moved, per basket: `rows` outputs, `sats` satoshis.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct BasketTally {
    pub basket: String,
    pub rows: u64,
    pub sats: u64,
}

/// Add one row of `sats` in `basket` to `tallies` (first-seen order).
pub(crate) fn tally(tallies: &mut Vec<BasketTally>, basket: &str, sats: i64) {
    let sats = sats.max(0) as u64;
    match tallies.iter_mut().find(|t| t.basket == basket) {
        Some(t) => {
            t.rows += 1;
            t.sats += sats;
        }
        None => tallies.push(BasketTally {
            basket: basket.to_string(),
            rows: 1,
            sats,
        }),
    }
}

/// The measured line: `Balance (default basket): B1 -> B2 (delta)`, or on a
/// dry run (`after` = `None`) the one read.
pub(crate) fn balance_line(before: u64, after: Option<u64>) -> String {
    match after {
        Some(after) => format!(
            "Balance (default basket): {} -> {} ({:+} sats)",
            before,
            after,
            after as i64 - before as i64
        ),
        None => format!(
            "Balance (default basket): {} sats (dry run: nothing written)",
            before
        ),
    }
}

/// One `<verb>: N rows, S sats in <basket>` line per basket.
pub(crate) fn tally_lines(verb: &str, tallies: &[BasketTally]) -> Vec<String> {
    tallies
        .iter()
        .map(|t| format!("{}: {} rows, {} sats in {}", verb, t.rows, t.sats, t.basket))
        .collect()
}
