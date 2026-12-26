//! A payment of ours whose post a broadcaster did not answer (issue 746,
//! boxes 2 and 3): the served follow-up holds it where it once retired it,
//! and `release-held --execute` refuses it until an offer made alone has been
//! refused by every broadcaster that received the payment, by the wallet
//! library's post record. Each post is on the store as the library records it ([`crate::test_support::posts`]).
//! Real SQLite, the toolbox's `MockWalletServices`, and local HTTP fixtures
//! on `127.0.0.1:0` for the broadcaster and the chain index; nothing reaches
//! the network.

use bsv_wallet_toolbox::services::mock::MockWalletServices;
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{StorageSqlx, BROADCAST_STATUS_ACCEPTED, PROVIDER_ARCADE_V2};

use super::release_held::{held, held_unposted, release, run, snapshot, verifier, NOW};
use super::{
    absent_everywhere, assert_kept, ended_by, output_state, spent_coin_fixture, tx_status,
    NO_RECORD, REJECTED_WORD, RELEASE_COINS,
};
use crate::commands::release_held::Target;
use crate::refusal_hold::release::{PostHeld, Refusal, Verdict, RELEASE_ASKING};
use crate::refusal_hold::{Road, UNANSWERED_REASON};
use crate::test_support::posts::{left, posted, Said};
use crate::tracker_host::TickOptions;

/// The three broadcasters a post goes to in the default mode.
const ARCADE: &str = "ArcadeV2";
const BITAILS: &str = "Bitails";
const WOC: &str = "WhatsOnChain";

/// The default age threshold (`TRACKER_AGE_SECS`): no clock lifts the wait.
const AGE: i64 = 600;

/// `t`'s one post, every broadcaster answering a definitive refusal.
pub(super) async fn refused_by_all(storage: &StorageSqlx, t: &str) {
    let all = [
        (ARCADE, Said::Refused),
        (BITAILS, Said::Refused),
        (WOC, Said::Refused),
    ];
    posted(storage, t, NOW - 2 * AGE, &all).await;
}

/// The served follow-up over `t`, found absent everywhere, under `opts`.
pub(super) async fn follow_up(storage: &StorageSqlx, t: &str, opts: &TickOptions) {
    let services = MockWalletServices::new();
    crate::server::broadcast_follow_up::apply_presence_report(
        storage,
        &services,
        opts,
        t,
        &[],
        &absent_everywhere(),
    )
    .await;
}

/// The open holds' `(txid, road, reason)`.
async fn holds(storage: &StorageSqlx) -> Vec<(String, String, String)> {
    let open = crate::refusal_hold::open_holds(storage.pool()).await;
    let each = open.unwrap().into_iter();
    each.map(|h| (h.txid, h.road, h.reason)).collect()
}

/// Box 3, the case kept: every broadcaster that received the payment
/// refused it by a definitive word, so none holds it. Under the default
/// (`hold`) it is retired at once, as before, and no hold is opened.
#[tokio::test]
async fn what_every_broadcaster_refused_is_retired_at_once_and_not_held() {
    let t = "a1".repeat(32);
    let (storage, _, _) = spent_coin_fixture(&t, "sending", "unsent").await;
    refused_by_all(&storage, &t).await;
    follow_up(&storage, &t, &TickOptions::default()).await;
    assert_eq!(tx_status(&storage, &t).await, "failed");
    assert!(holds(&storage).await.is_empty(), "no hold on record");
}

/// Box 3: one broadcaster refuses and another faults, or says nothing of the
/// payment. That one may still hold it: under the default the payment is
/// held by the road `createAction`, it keeps its word and no coin is freed.
/// Under `release` the same store is retired as before.
#[tokio::test]
async fn a_fault_or_a_silence_beside_a_refusal_is_held_and_frees_no_coin() {
    for beside in [Said::Faulted, Said::Silent] {
        let t = "a2".repeat(32);
        let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
        let said = [(ARCADE, Said::Refused), (BITAILS, beside)];
        posted(&storage, &t, NOW - 2 * AGE, &said).await;
        follow_up(&storage, &t, &TickOptions::default()).await;
        assert_kept(&storage, &t, "sending", coin, t_row).await;
        let road = Road::CreateAction.as_str().to_string();
        assert_eq!(
            holds(&storage).await,
            vec![(t.clone(), road, UNANSWERED_REASON.to_string())],
            "{beside:?}"
        );

        let (storage, _, _) = spent_coin_fixture(&t, "sending", "unsent").await;
        posted(&storage, &t, NOW - 2 * AGE, &said).await;
        let release = TickOptions {
            refused_coins: RELEASE_COINS,
            ..Default::default()
        };
        follow_up(&storage, &t, &release).await;
        assert_eq!(tx_status(&storage, &t).await, "failed", "{beside:?}");
        assert!(holds(&storage).await.is_empty(), "{beside:?}: release");
    }
}

/// Nothing is retired on a guess: a payment whose request records no post
/// at all has no broadcaster's refusal on record, and is held.
#[tokio::test]
async fn a_payment_with_no_record_of_its_post_is_held() {
    let t = "a3".repeat(32);
    let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
    follow_up(&storage, &t, &TickOptions::default()).await;
    assert_kept(&storage, &t, "sending", coin, t_row).await;
    assert_eq!(holds(&storage).await.len(), 1);
}

/// A held `t` whose one post, twenty minutes ago, Arcade refused and
/// Bitails left unanswered: (storage, G's coin, T's row).
async fn held_unanswered(t: &str) -> (StorageSqlx, i64, i64) {
    let (storage, coin, t_row) = held_unposted(t, "sending", "unsent", Road::CreateAction).await;
    left_unanswered(&storage, t).await;
    (storage, coin, t_row)
}

/// `t`'s one post, twenty minutes ago: Arcade refused it and Bitails left it
/// unanswered.
async fn left_unanswered(storage: &StorageSqlx, t: &str) {
    let said = [(ARCADE, Said::Refused), (BITAILS, Said::Faulted)];
    posted(storage, t, NOW - 2 * AGE, &said).await;
}

/// `release-held --execute <t>` is refused `refusal`, and the store is as it
/// was: the hold, every coin, every word and history.
async fn refused_and_untouched(storage: &StorageSqlx, t: &str, refusal: &Refusal) {
    let before = snapshot(storage, false).await;
    let verdict = release(storage, t).await;
    assert_eq!(verdict, Verdict::Refused(refusal.clone()));
    assert_eq!(snapshot(storage, false).await, before, "nothing written");
}

/// `release-held --execute <t>` releases it.
async fn assert_lets_go(storage: &StorageSqlx, t: &str) {
    let verdict = release(storage, t).await;
    assert!(matches!(verdict, Verdict::Released(_)), "{verdict:?}");
}

/// The dry run of `release-held <t>`: its one answer.
async fn dry_run(storage: &StorageSqlx, t: &str) -> crate::commands::release_held::Answer {
    let absent = verifier(REJECTED_WORD, NO_RECORD).await;
    let target = Target::One(t.to_string());
    run(storage, &absent, &target, false).await.remove(0)
}

/// `post_unanswered`, naming `who` (nobody where the record names none).
fn may_be_held(who: &[&str]) -> Refusal {
    Refusal::PostUnanswered(PostHeld(who.iter().map(|w| (*w).to_string()).collect()))
}

/// Box 2: `release-held --execute` of a payment a broadcaster has not refused
/// is refused `post_unanswered`, the hold and every coin as they were,
/// however long ago the post and however often it is offered with the same
/// answers. Once every broadcaster refused an offer made alone, it runs.
#[tokio::test]
async fn release_held_waits_for_an_offer_every_broadcaster_refused() {
    for beside in [Said::Faulted, Said::Silent] {
        let t = "a4".repeat(32);
        let (storage, coin, t_row) =
            held_unposted(&t, "sending", "unsent", Road::CreateAction).await;
        let still = [(ARCADE, Said::Refused), (BITAILS, beside)];
        let refusal = may_be_held(&[BITAILS]);
        assert_eq!(refusal.code(), "post_unanswered");
        for at in [NOW - 100 * AGE, NOW - 2 * AGE, NOW] {
            posted(&storage, &t, at, &still).await;
            refused_and_untouched(&storage, &t, &refusal).await;
        }
        assert_kept(&storage, &t, "sending", coin, t_row).await;

        let now_refused = [(ARCADE, Said::Refused), (BITAILS, Said::Refused)];
        posted(&storage, &t, NOW, &now_refused).await;
        assert_lets_go(&storage, &t).await;
        assert_eq!(ended_by(&storage, &t).await.as_deref(), Some("operator"));
        assert_eq!(tx_status(&storage, &t).await, "failed");
    }
}

/// What the refusal says: who, that they may still hold it, that the hold
/// stays, and the one thing that ends the wait: a pass's offer, never an age.
#[test]
fn the_refusal_names_who_may_hold_it_and_the_pass_that_ends_the_wait() {
    let t = "a4".repeat(32);
    let named = may_be_held(&[BITAILS, WOC]).message(&t);
    let who =
        format!("Bitails, WhatsOnChain received {t} and did not refuse it, and may still hold it");
    let nobody = may_be_held(&[]).message(&t);
    let none = format!(
        "this wallet has no answer on record to the last post of {t}, and a broadcaster may \
         still hold it"
    );
    for (words, why) in [(named, who), (nobody, none)] {
        for said in [
            why.as_str(),
            "Its hold stays",
            "one pass of the wallet has offered the payment again by itself and every \
             broadcaster that received it has refused it",
            "`bsv-wallet daemon` makes the pass on its schedule",
            "`bsv-wallet tick` makes one",
            "`serve` never offers it",
        ] {
            assert!(words.contains(said), "{said}: {words}");
        }
        assert!(!words.contains("seconds"), "no age: {words}");
    }
}

/// A post whose words never came back keeps the payment, even where every
/// broadcaster refused an earlier one: the last post is not answered for.
/// The next one made alone, refused by all, settles it.
#[tokio::test]
async fn release_held_of_a_post_that_never_reported_is_refused() {
    let t = "a9".repeat(32);
    let (storage, coin, t_row) = held(&t, "sending", "unsent", Road::CreateAction).await;
    left(&storage, &t, NOW - 100 * AGE).await;
    refused_and_untouched(&storage, &t, &may_be_held(&[])).await;
    assert_kept(&storage, &t, "sending", coin, t_row).await;
    refused_by_all(&storage, &t).await;
    assert_lets_go(&storage, &t).await;
}

/// The guard fails closed: a live held payment whose request is gone, whose
/// history does not read, or holds no post record (an older version's post,
/// its notes alone) may be held by a broadcaster. The dry run says so too.
#[tokio::test]
async fn release_held_of_a_live_payment_with_no_post_on_record_is_refused() {
    let t = "b1".repeat(32);
    let refusal = may_be_held(&[]);
    let older =
        r#"{"notes":[{"what":"processActionPost","when":"2027-01-15T07:40:00Z","words":[]}]}"#;
    let records = [Some("{}"), Some("not json"), Some(older), None];
    for road in [Road::CreateAction, Road::ReconcileBroadcasts] {
        for record in records {
            let (storage, coin, t_row) = held_unposted(&t, "sending", "unsent", road).await;
            let write = match record {
                Some(history) => {
                    sqlx::query("UPDATE proven_tx_reqs SET history = ? WHERE txid = ?")
                        .bind(history)
                }
                None => sqlx::query("DELETE FROM proven_tx_reqs WHERE txid = ?"),
            };
            write.bind(&t).write_on(&storage).await.unwrap();
            refused_and_untouched(&storage, &t, &refusal).await;
            assert_kept_coin(&storage, coin, t_row).await;
            let got = dry_run(&storage, &t).await;
            let said = "This wallet has no answer on record to the last post of this payment, \
                        and a broadcaster may still hold it. If it is mined";
            assert!(got.text.contains(said), "{record:?}: {}", got.text);
            assert_eq!(got.json["neverAnswered"], serde_json::json!([]));
        }
    }
}

/// `coin` is still spent by the payment of row `t_row`.
async fn assert_kept_coin(storage: &StorageSqlx, coin: i64, t_row: i64) {
    assert_eq!(output_state(storage, coin).await, (0, Some(t_row)));
}

/// The guard is for a live payment: one already failed is never offered
/// again, so a silent broadcaster on its record, or no record, does not keep
/// it from the operator for ever.
#[tokio::test]
async fn release_held_of_a_payment_already_failed_waits_for_no_offer() {
    let t = "b3".repeat(32);
    for road in [Road::Upgrade, Road::CreateAction] {
        for silent in [true, false] {
            let (storage, _, _) = held_unposted(&t, "failed", "invalid", road).await;
            if silent {
                left_unanswered(&storage, &t).await;
            }
            assert_lets_go(&storage, &t).await;
        }
    }
}

/// Never with a take on record: a broadcaster that took the payment is the
/// refusal `taken`, ahead of the wait and whatever the offers say.
#[tokio::test]
async fn release_held_of_an_unanswered_post_is_refused_taken_once_a_broadcaster_took_it() {
    let t = "a6".repeat(32);
    let (storage, coin, t_row) = held_unanswered(&t).await;
    storage
        .record_broadcast_status(&t, PROVIDER_ARCADE_V2, BROADCAST_STATUS_ACCEPTED)
        .await
        .unwrap();
    let verdict = release(&storage, &t).await;
    assert!(
        matches!(verdict, Verdict::Refused(Refusal::Taken(_))),
        "{verdict:?}"
    );
    assert_kept(&storage, &t, "sending", coin, t_row).await;
}

/// Box 2 and box 6, before the act: the dry run of a payment a broadcaster
/// has not refused names it, says it may still hold the payment and what
/// follows if it is mined after the release, and says who asks afterwards.
/// A hold whose post every broadcaster answered gets the last sentence
/// alone. The dry run writes nothing.
#[tokio::test]
async fn the_dry_run_says_who_never_answered_and_who_asks_afterwards() {
    let t = "a7".repeat(32);
    let (storage, _, _) = held_unanswered(&t).await;
    let before = snapshot(&storage, true).await;
    let got = dry_run(&storage, &t).await;
    let text = &got.text;
    for said in [
        "Bitails received this payment and did not refuse it, and may still hold it.",
        "If it is mined after the release, the wallet takes it back, and a payment made \
         meanwhile with a freed coin is beaten.",
        "If you pay the same person again with other coins and this one is mined too, they \
         have been paid twice.",
        RELEASE_ASKING,
    ] {
        assert!(text.contains(said), "{said}: {text}");
    }
    assert_eq!(got.json["neverAnswered"], serde_json::json!([BITAILS]));
    assert!(got.json["neverAnsweredWarning"].is_string());
    assert_eq!(snapshot(&storage, true).await, before, "nothing written");

    let u = "a8".repeat(32);
    let (storage, _, _) = held(&u, "sending", "unsent", Road::ReconcileBroadcasts).await;
    let got = dry_run(&storage, &u).await;
    assert!(!got.text.contains("may still hold it"), "{}", got.text);
    assert!(got.text.contains(RELEASE_ASKING), "{}", got.text);
    assert!(got.json.get("neverAnswered").is_none());

    // The coin of the first is where it was.
    let coin: i64 = sqlx::query_scalar("SELECT MIN(output_id) FROM outputs")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(output_state(&storage, coin).await.0, 0);
}
