use anyhow::Result;
use bsv_wallet_toolbox::{ListActionsArgs, WalletInterface};

use crate::context::WalletContext;

/// What `actions` lists alone, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    /// Every action (the page), marked.
    All,
    /// `--prepared`: the prepared, unsent actions.
    Prepared,
    /// `--held`: the open refusal holds.
    Held,
}

/// The word a person reads for an action's status. `unproven` (sent, its
/// proof not stored yet, and again after a reorg took its proof away) reads
/// "confirming": ruling 7b (b) of 2026-10-20 20:1xZ (bsv-stack-lean
/// `docs/DECISIONS-2026-10-19.md` section 8c), a reorg never alarms. Every
/// other status reads as its wire word. The `--json` output keeps the wire
/// word (MetaNet Client's `listActions` shape).
pub fn status_word(wire: &str) -> &str {
    match wire {
        "unproven" => "confirming",
        other => other,
    }
}

/// `actions`: one page of the wallet's actions (100, the store's
/// oldest), each prepared, unsent one marked with its age, its txid, its
/// reference and the satoshis its inputs hold, then a line totalling every
/// prepared action the store holds (#673). Under `--json` the listing's
/// object is the door's, with two ADDED keys: `prepared` on a prepared
/// action's object, and `preparedTotal` beside `actions`; no key of the
/// door's moves ([`super::prepared::add_to_listing`]). `prepared_only`
/// (`--prepared`) lists the prepared actions alone, every one
/// ([`super::prepared::list`]). A held refused payment is marked with the
/// sats its hold keeps and the command that ends it, and a line totals the
/// holds; `--json` adds `held` and `heldTotal`, only when a hold is open
/// ([`super::held`]). `Only::Held` (`--held`) lists the open holds alone, and
/// the failed payments that lock coins with no hold of their own
/// ([`super::held::add_locked`]).
pub async fn run(ctx: &WalletContext, label: Option<&str>, only: Only) -> Result<()> {
    let prepared = super::prepared::read(ctx).await?;
    let pool = ctx.wallet.storage().pool();
    let now = super::prepared::now();
    let holds = crate::store::refusal_hold::beside::listed_holds(pool, now).await?;
    let holds = super::held::on_record(ctx.wallet.storage(), holds).await?;
    let (_, sats) = crate::store::refusal_hold::open_sum(pool).await?;
    let alone = match only {
        Only::Prepared => Some(super::prepared::list(&prepared, now, ctx.json_output)),
        Only::Held => {
            let held = super::held::list(&holds, sats, now, ctx.json_output);
            let locked = crate::retire_guard::locked_with_no_hold(ctx.wallet.storage()).await?;
            Some(super::held::add_locked(held, &locked, ctx.json_output))
        }
        Only::All => None,
    };
    if let Some(listing) = alone {
        println!("{listing}");
        return Ok(());
    }
    let args = ListActionsArgs {
        labels: label.map(|l| vec![l.to_string()]).unwrap_or_default(),
        label_query_mode: None,
        include_labels: Some(true),
        include_inputs: None,
        include_input_source_locking_scripts: None,
        include_input_unlocking_scripts: None,
        include_outputs: None,
        include_output_locking_scripts: None,
        limit: Some(100),
        offset: None,
        seek_permission: None,
    };

    let result = ctx
        .wallet
        .list_actions(args, Some("bsv-wallet-cli"))
        .await?;
    // The rule an action named at the door (R1 (d)), as `underRule`.
    let user = crate::spend_gate::UserCoins::from_wallet(&ctx.wallet).await?;
    let rules = crate::spend_gate::action_rules(ctx.wallet.storage(), user.user_id()).await?;

    if ctx.json_output {
        let mut shown = crate::server::handlers::with_rules(serde_json::to_value(&result)?, &rules);
        super::prepared::add_to_listing(&mut shown, &prepared, now);
        super::held::add_to_listing(&mut shown, &holds, sats, now);
        println!("{}", serde_json::to_string_pretty(&shown)?);
    } else {
        print_text(&result, &rules, &prepared, (&holds, sats), now)?;
    }

    Ok(())
}

/// The text listing: each action's line, its prepared and held marks, then
/// the totals.
fn print_text(
    result: &bsv_sdk::wallet::ListActionsResult,
    rules: &crate::spend_gate::ActionRules,
    prepared: &[crate::store::HeldBy],
    (holds, sats): (&[super::held::Marked], u64),
    now: i64,
) -> Result<()> {
    println!(
        "{} actions (total: {})",
        result.actions.len(),
        result.total_actions
    );
    for action in &result.actions {
        println!("{}", line(action, rules)?);
        let txid = action.txid.to_string();
        if let Some(p) = prepared.iter().find(|p| p.txid == txid) {
            println!("{}", super::prepared::mark(p, now));
        }
        if let Some(h) = holds.iter().find(|h| h.hold.txid == txid) {
            println!("{}", super::held::mark(h, now));
        }
    }
    if let Some(total) = super::prepared::total(prepared) {
        println!("{total}");
    }
    if let Some(total) = super::held::total(holds, sats) {
        println!("{total}");
    }
    Ok(())
}

/// An action's line: its direction, its txid's first four bytes, its
/// status's word, its net satoshis, its description, and the rule it was
/// made under.
fn line(
    action: &bsv_sdk::wallet::WalletAction,
    rules: &crate::spend_gate::ActionRules,
) -> Result<String> {
    let direction = if action.is_outgoing { "OUT" } else { "IN " };
    let status = serde_json::to_value(action.status)?;
    let status = status.as_str().unwrap_or_default();
    // A template not yet signed is listed with an all-zero txid.
    let rule = if action.txid.is_null() {
        rules.by_template.get(&crate::spend_gate::template_key(
            status,
            &action.description,
            action.satoshis,
        ))
    } else {
        rules.by_txid.get(&action.txid.to_string())
    }
    .map(|r| format!(" | under {r}"))
    .unwrap_or_default();
    Ok(format!(
        "  {} | {} | {} | {} sats | {}{}",
        direction,
        &action.txid.to_string()[..8],
        status_word(status),
        action.satoshis,
        action.description,
        rule
    ))
}

#[cfg(test)]
mod tests {
    use super::{line, status_word};
    use bsv_sdk::wallet::{ActionStatus, WalletAction};

    /// The rule an action was made under is found by its txid as the store
    /// writes it: the reversed byte order finds none.
    #[test]
    fn an_action_made_under_a_rule_names_it() {
        let txid = "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
        let action = WalletAction {
            txid: txid.parse().unwrap(),
            satoshis: -5,
            status: ActionStatus::Sending,
            is_outgoing: true,
            description: "a payment".to_string(),
            labels: None,
            version: 1,
            lock_time: 0,
            inputs: None,
            outputs: None,
        };
        let mut rules = crate::spend_gate::ActionRules::default();
        let bare = "  OUT | 01020304 | sending | -5 sats | a payment";
        assert_eq!(line(&action, &rules).unwrap(), bare);
        let rule = crate::spend_gate::RECEIVED_PENDING;
        rules.by_txid.insert(txid.to_string(), rule.to_string());
        let shown = line(&action, &rules).unwrap();
        assert_eq!(shown, format!("{bare} | under {rule}"));
    }

    /// Ruling 7b (b): an `unproven` action, demoted by a reorg or not yet
    /// proven, reads "confirming"; the other words are the wire's.
    #[test]
    fn an_unproven_action_reads_confirming() {
        let wire = |s: ActionStatus| {
            serde_json::to_value(s)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(status_word(&wire(ActionStatus::Unproven)), "confirming");
        assert_eq!(status_word(&wire(ActionStatus::Completed)), "completed");
        assert_eq!(status_word(&wire(ActionStatus::Sending)), "sending");
        assert_eq!(status_word(&wire(ActionStatus::Failed)), "failed");
    }
}
