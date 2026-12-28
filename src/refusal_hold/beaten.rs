//! The holds of beaten payments (road `beaten`) at the close step: opened when
//! a payment is found beaten, ended when [`crate::competitor_depth`] says the
//! transaction that beat it is deep enough.

use std::time::Duration;

use anyhow::Result;
use bsv_wallet_toolbox::{StorageSqlx, WalletServices};

use super::{open_holds, settle, CloseReport, EndedBy, OpenHold, Road};
use crate::competitor_depth::Judge;
use crate::config::RefusedPaymentCoins;
use crate::store::refusal_hold::beaten::which_judged_first;
use crate::tracker_host::TickOptions;

/// Open the hold of each payment found beaten that has none, and log it. A
/// payment beaten before this version first opened the store gets none.
///
/// # Errors
///
/// A failed read or write.
pub async fn open(storage: &StorageSqlx, now: i64) -> Result<()> {
    log(&crate::store::refusal_hold::beaten::open_beaten(storage, now).await?);
    Ok(())
}

/// One line at warn for each payment just held because it was beaten.
pub fn log(opened: &[crate::store::refusal_hold::beaten::Beaten]) {
    for held in opened {
        tracing::warn!(
            marker = "refusal_held",
            txid = %held.txid,
            road = Road::Beaten.as_str(),
            held_inputs = held.coins,
            held_satoshis = held.satoshis,
            "payment held: another transaction beat it and is not SPEND_DEPTH blocks deep yet; \
             its coins, those of what was built on it and what they made are not offered while its \
             hold is open"
        );
    }
}

/// The close step for the holds of beaten payments: each ends `competitor`
/// once its competitor's checked proof is at the spend depth. Where no proof
/// was found and the asking is over, it stays open for the operator, or under
/// `REFUSED_PAYMENT_COINS=release` it ends where neither the payment nor what
/// is built on it may still be mined ([`end_judged`]).
pub(super) async fn close<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
    now: i64,
    holds: Vec<OpenHold>,
    report: &mut CloseReport,
) -> Result<()> {
    if holds.is_empty() {
        return Ok(());
    }
    let payments: Vec<String> = holds.iter().map(|h| h.txid.clone()).collect();
    crate::store::refusal_hold::beaten::list_again(storage, &payments).await?;
    let at = u64::try_from(now).unwrap_or(0);
    let mut judge = Judge::begin(storage, services, opts, at).await?;
    // Those with a proof on record first: they need no answer of a provider,
    // which a spend may not wait for.
    let (mut proven, mut asked) = (Vec::new(), Vec::new());
    for hold in holds {
        let row = crate::tracker_host::beaten::read(storage, &hold.txid).await;
        if row.is_ok_and(|row| row.proof.is_some()) {
            proven.push(hold);
        } else {
            asked.push(hold);
        }
    }
    for hold in proven.into_iter().chain(asked) {
        let on = hold.txid.clone();
        end_judged(
            storage,
            judge.stands(&on).await,
            opts,
            (&hold, &on),
            now,
            report,
        )
        .await?;
    }
    Ok(())
}

/// End `hold` where the competitor of the beaten payment `beaten` (its own, or
/// the one it is built on) `stands` as lets it go. A checked proof at the depth
/// ends it `competitor`. Where none was found and the asking is over, the
/// setting may end it (`REFUSED_PAYMENT_COINS=release`), and no proof says that
/// the payment cannot be mined: the question of every road is asked of it and
/// of what is built on it first, and it ends `operator`, whose word the setting
/// is. Answers whether it ended.
pub(super) async fn end_judged(
    storage: &StorageSqlx,
    stands: crate::competitor_depth::Stands,
    opts: &TickOptions,
    (hold, beaten): (&OpenHold, &str),
    now: i64,
    report: &mut CloseReport,
) -> Result<bool> {
    use crate::competitor_depth::Stands;
    use crate::store::refusal_hold::{end_by_competitor, end_by_setting};
    let txid = hold.txid.as_str();
    let (by, why) = match &stands {
        Stands::AtDepth(judged) => {
            crate::retire_guard::door::before_its_hold_ends(storage, txid).await?;
            if !end_by_competitor(storage, txid, (beaten, judged), now).await? {
                return Ok(false);
            }
            let why = "the transaction that beat it is SPEND_DEPTH blocks deep";
            (EndedBy::Competitor, why)
        }
        Stands::NeverFound(judged) if opts.refused_coins == RefusedPaymentCoins::Release => {
            let kept = match crate::retire_guard::by_a_word(storage, txid).await? {
                Some(why) => Some((txid.to_string(), why)),
                None => crate::retire_guard::kept_above(storage, txid).await?,
            };
            if let Some((kept, why)) = kept {
                tracing::info!(txid = %txid, kept = %kept, "beaten payment's hold stays: {}", why.why());
                crate::retire_guard::hold_the_keeper(storage, &kept, now).await?;
                return Ok(false);
            }
            crate::retire_guard::door::before_its_hold_ends(storage, txid).await?;
            if !end_by_setting(storage, txid, (beaten, judged), now).await? {
                return Ok(false);
            }
            let why = "its proof was not found again (REFUSED_PAYMENT_COINS=release)";
            (EndedBy::Operator, why)
        }
        Stands::NeverFound(_) | Stands::Short | Stands::Unproven => return Ok(false),
    };
    crate::retire_guard::door::on_offer::after_a_road(storage).await;
    tracing::warn!(
        marker = "refusal_hold_ended",
        txid,
        road = %hold.road,
        ended_by = by.as_str(),
        root = beaten,
        "beaten payment's hold ended: {why}"
    );
    report.ended(hold, by);
    Ok(true)
}

/// The open holds a spending command's round looks at.
async fn for_the_round(reader: &sqlx::SqlitePool) -> Result<Vec<OpenHold>> {
    let on_the_road = |hold: &OpenHold| hold.road == Road::Beaten.as_str();
    let mut holds = open_holds(reader).await?;
    let others = holds.iter().filter(|h| !on_the_road(h));
    let others: Vec<&str> = others.map(|h| h.txid.as_str()).collect();
    if others.is_empty() {
        return Ok(holds);
    }
    let first = which_judged_first(reader, &others).await?;
    holds.retain(|h| on_the_road(h) || first.contains(&h.txid.to_ascii_lowercase()));
    Ok(holds)
}

/// How long a spending command waits for its round of the close step.
pub const BEFORE_SPEND: Duration = Duration::from_secs(5);

/// One round of the close step for the holds of beaten payments alone, ahead
/// of a spending command's gate (`send`, `split`, `drain`, `gift-send`): a
/// person who runs no daemon gets back what the chain has settled since. Every
/// open hold of the road is looked at, and every one of another road whose
/// payment is judged by its competitor first ([`which_judged_first`]), whatever
/// the wallet library says of the payment, and by the close step's own path
/// ([`settle`]). A store with no open hold of another road is asked nothing
/// more for those. Never
/// the command's error: what could not be looked at stays held, and so does
/// whatever is not settled within [`BEFORE_SPEND`]; each hold ended before
/// that stays ended.
pub async fn close_before_spend<V: WalletServices + ?Sized>(
    storage: &StorageSqlx,
    services: &V,
    opts: &TickOptions,
) {
    let round = async {
        let now = chrono::Utc::now().timestamp();
        crate::competitor_depth::watch(storage, services, opts, now).await?;
        open(storage, now).await?;
        let holds = for_the_round(storage.pool()).await?;
        let mut report = CloseReport::default();
        settle(storage, services, (opts, now), holds, &mut report).await?;
        // Where nothing ended, the gate that this round runs ahead of asks alone.
        if !report.ended.is_empty() {
            crate::retire_guard::door::on_offer::after_a_road(storage).await;
        }
        anyhow::Ok(())
    };
    match tokio::time::timeout(BEFORE_SPEND, round).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(
            error = %e,
            "the holds of beaten payments were not looked at before this spend; they stand"
        ),
        Err(_) => tracing::warn!(
            marker = "beaten_round_cut_short",
            seconds = BEFORE_SPEND.as_secs(),
            "the holds of beaten payments were not all looked at before this spend: a source did \
             not answer in time; the rest stand"
        ),
    }
}
