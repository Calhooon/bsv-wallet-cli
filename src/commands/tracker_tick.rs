//! `tracker-tick`: one pass of the transaction tracker (see `tracker_host`).

use anyhow::{Context, Result};

use crate::context::WalletContext;
use crate::served_tasks;
use crate::services_env;
use crate::tracker_host::{self, SystemClock, TickOptions};

pub async fn run(ctx: &WalletContext) -> Result<()> {
    // With no header service no proof can be checked, so no word can move
    // to `mined`: a pass that proves nothing exits non-zero.
    services_env::require_chain_tracker_to_prove(
        "tracker-tick",
        ctx.wallet.services().chaintracks.is_some(),
    )?;
    // Not beside the library's tasks, a running `serve`'s or a `tick`'s: this
    // turn is skipped.
    let turn = served_tasks::take_turn(&ctx.db_path);
    let Some(_turn) = turn.context("the tasks' lock file")? else {
        served_tasks::say_turn_taken(ctx.json_output);
        return Ok(());
    };
    let opts = TickOptions::from_config(&ctx.config);
    let (storage, services) = (ctx.wallet.storage(), ctx.wallet.services());
    let mut report = tracker_host::tick(storage, services, &SystemClock, &opts).await?;
    // The holds' close step reads the words the pass just wrote, as the
    // daemon's does.
    let now = chrono::Utc::now().timestamp();
    let holds = crate::refusal_hold::close_ended(storage, services, &opts, now).await?;
    tracker_host::record_accepted(ctx.wallet.storage(), &ctx.wallet, &mut report).await;
    if ctx.json_output {
        println!("{}", serde_json::to_string(&report)?);
        return Ok(());
    }
    println!("{}{}", report.summary(), holds.clause(0));
    for txid in &report.mined {
        println!("  mined:     {txid}");
    }
    for txid in &report.reannounced {
        println!("  announced: {txid} (accepted on a re-announce)");
    }
    for txid in &report.not_final {
        println!("  not final: {txid} (announced again after a pause)");
    }
    for txid in &report.no_proof {
        println!("  no proof:  {txid} (asked again after its pause)");
    }
    for txid in &report.moved {
        println!("  moved:     {txid} (its stored path left the active chain)");
    }
    for line in &report.stored {
        println!("  storage:   {line}");
    }
    for line in &report.owed {
        println!("  owed:      {line}");
    }
    for line in &report.faults {
        println!("  fault:     {line}");
    }
    Ok(())
}
