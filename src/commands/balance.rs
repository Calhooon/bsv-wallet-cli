// A sum, a height or an output number that does not fit is refused or read as nothing, never
// wrapped (#751).
#![deny(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use anyhow::Result;
use bsv_sdk::wallet::WalletOutput;
use bsv_wallet_toolbox::{ListOutputsArgs, WalletInterface, WalletServices};

use crate::context::WalletContext;
use crate::store::refusal_hold::beaten::Sums;
use crate::store::refusal_hold::beside::Beside;

/// `balance`: the default basket's spendable sum. A coin a hold keeps is not
/// in it, even where a library step set a held input's column back to
/// spendable, and a line names the held sum ([`held_lines`]): one line for
/// refused payments, one for beaten ones; with none every answer is as before.
/// A payment beaten since the last writer ran counts with the held
/// ([`Beside`]). It reads alone.
pub async fn run(ctx: &WalletContext) -> Result<()> {
    let kept = Beside::read(ctx.wallet.storage().pool()).await?;
    let balance = unheld(ctx, &kept).await?.iter().map(|o| o.satoshis).sum();
    println!("{}", answer(balance, kept.sums(), ctx.json_output));
    Ok(())
}

/// The outputs of the default basket the wallet lists and no hold of `kept`
/// keeps, in the listing's order: what `balance` adds up, and what `drain` and
/// `split` size a spend from.
///
/// # Errors
///
/// A failed listing.
pub async fn unheld<S: WalletServices + Send + Sync + 'static>(
    ctx: &WalletContext<S>,
    kept: &Beside,
) -> Result<Vec<WalletOutput>> {
    let mut unheld = Vec::new();
    let mut offset: i32 = 0;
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
        let listed = ctx
            .wallet
            .list_outputs(args, Some("bsv-wallet-cli"))
            .await?;
        offset += i32::try_from(listed.outputs.len())?;
        let last = listed.outputs.is_empty() || offset >= i32::try_from(listed.total_outputs)?;
        unheld.extend(
            listed
                .outputs
                .into_iter()
                .filter(|o| !kept.keeps(&o.outpoint.txid.to_string(), o.outpoint.vout)),
        );
        if last {
            return Ok(unheld);
        }
    }
}

/// What `balance` prints for `balance` sats beside `holds` (the open
/// holds' counts and sums): with none, `N satoshis` or `{"satoshis":N}` as
/// before; with one or more, the held lines after, or `--json`'s
/// `heldByRefusedPayments` and `heldByBeatenPayments`, the second with
/// `changeSatoshis` when what the beaten payments' families made is held (#790).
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
        if holds.change > 0 {
            value["heldByBeatenPayments"]["changeSatoshis"] = holds.change.into();
        }
        return value.to_string();
    }
    let mut lines = vec![format!("{balance} satoshis")];
    lines.extend(held_lines(holds));
    lines.join("\n")
}

/// The held lines, each only when a hold of its kind is open, and the change's
/// only when there is any.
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
    if holds.change > 0 {
        lines.push(format!(
            "change of beaten payment(s): {} satoshis, offered again only if the beaten payment \
             is proven",
            holds.change
        ));
    }
    lines
}

// The default basket's spendable sum, read from the store: the rows [`run`]
// counts.
pub(crate) use crate::store::refusal_hold::basket_beside_holds;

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
    let sats = u64::try_from(sats).unwrap_or(0);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::split::genesis_tests::wallet_with_proven;
    use crate::test_support::holds::{hold_open, refused_payment};
    use bsv_sdk::primitives::PrivateKey;
    use bsv_wallet_toolbox::WriteOne;

    /// A coin a hold keeps is left out by its own outpoint, even where a
    /// library step gave it back: the reversed txid would leave it in.
    #[tokio::test]
    async fn a_held_coin_the_library_gave_back_is_left_out() {
        let root = PrivateKey::from_hex(&"3c".repeat(32)).unwrap();
        let coins = [(899_000, 7_000), (899_001, 500)];
        let (ctx, txids) = wallet_with_proven(&root, &coins, bsv_wallet_toolbox::Chain::Main).await;
        let storage = ctx.wallet.storage();
        let user = crate::spend_gate::UserCoins::from_wallet(&ctx.wallet)
            .await
            .unwrap()
            .user_id();
        let refused = "cd".repeat(32);
        let row = refused_payment(storage, user, &refused, "held").await;
        let lock = "UPDATE outputs SET spendable = ?, spent_by = ? WHERE transaction_id = \
                    (SELECT transaction_id FROM transactions WHERE txid = ?)";
        let set = |spendable: i64, by: Option<i64>| {
            let coin = sqlx::query(lock).bind(spendable).bind(by).bind(&txids[0]);
            coin.write_on(storage)
        };
        set(0, Some(row)).await.unwrap();
        hold_open(storage, &refused).await;
        set(1, None).await.unwrap();

        let kept = Beside::read(storage.pool()).await.unwrap();
        let left = unheld(&ctx, &kept).await.unwrap();
        let left: Vec<_> = left
            .iter()
            .map(|o| (o.outpoint.txid.to_string(), o.satoshis))
            .collect();
        assert_eq!(left, [(txids[1].clone(), 500)]);
    }
}
