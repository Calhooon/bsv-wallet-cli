//! A payment of ours whose post a broadcaster did not answer (issue 746,
//! boxes 2 and 3): the served follow-up holds it where it once retired it,
//! and `release-held --execute` refuses it until an offer made one age
//! threshold after that post has gone unanswered too. Each post is on the
//! store as the wallet library records it ([`crate::test_support::posts`]).
//! Real SQLite, the toolbox's `MockWalletServices`, and local HTTP fixtures
//! on `127.0.0.1:0` for the broadcaster and the chain index; nothing reaches
//! the network.

use bsv_wallet_toolbox::services::mock::{MockResponse, MockWalletServices};
use bsv_wallet_toolbox::services::{providers::Arcade, Arc, Holding, PostBeefResult};
use bsv_wallet_toolbox::WriteOne;
use bsv_wallet_toolbox::{StorageSqlx, BROADCAST_STATUS_ACCEPTED, PROVIDER_ARCADE_V2};

use super::release_held::{held, held_unposted, release, run, snapshot, verifier, NOW};
use super::{
    absent_everywhere, assert_kept, ended_by, output_state, spent_coin_fixture, tx_status,
    NO_RECORD, REJECTED_WORD, RELEASE_COINS,
};
use crate::commands::release_held::Target;
use crate::refusal_hold::release::{Refusal, Verdict, RELEASE_ASKING};
use crate::refusal_hold::{Road, UNANSWERED_REASON};
use crate::server::post_word::answers::NOBODY;
use crate::test_support::posts::{
    offered_again, offered_again_naming, posted, posted_as, result, Said,
};
use crate::test_support::{p2pkh, raw_tx, txid_of};
use crate::tracker_host::TickOptions;

/// The three broadcasters a post goes to in the default mode.
const ARCADE: &str = "ArcadeV2";
const BITAILS: &str = "Bitails";
const WOC: &str = "WhatsOnChain";

/// The default age threshold (`TRACKER_AGE_SECS`).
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
/// Under `release` no hold is opened, and the wallet library ends nothing
/// that a service may still have: the payment and its coin stay as they are.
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

        let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
        posted(&storage, &t, NOW - 2 * AGE, &said).await;
        let release = TickOptions {
            refused_coins: RELEASE_COINS,
            ..Default::default()
        };
        follow_up(&storage, &t, &release).await;
        assert_kept(&storage, &t, "sending", coin, t_row).await;
        assert!(holds(&storage).await.is_empty(), "{beside:?}: release");
    }
}

/// What the wallet library's client makes of the answer `http` `body` to the
/// post of a payment, `{txid}` in it the payment's: the payment's txid and
/// the result.
async fn heard_by(arc: bool, http: u16, body: &str) -> (String, PostBeefResult) {
    let parent = raw_tx(&[(&"0f".repeat(32), 0)], &[(2_000, p2pkh([1; 20]))]);
    let coin = txid_of(&parent);
    let payment = raw_tx(&[(&coin, 0)], &[(1_000, p2pkh([2; 20]))]);
    let txid = txid_of(&payment);
    let http = axum::http::StatusCode::from_u16(http).unwrap();
    let body = body.replace("{txid}", &txid);
    let refuse = move || async move {
        let json = [(axum::http::header::CONTENT_TYPE, "application/json")];
        (http, json, body)
    };
    let path = if arc { "/v1/tx" } else { "/tx" };
    let app = axum::Router::new().route(path, axum::routing::post(refuse));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, app).await.ok() });
    let mut beef = bsv_sdk::transaction::Beef::new();
    let path = bsv_sdk::transaction::MerklePath::from_coinbase_txid(coin.parse().unwrap(), 870_800);
    let bump = beef.merge_bump(path);
    beef.merge_raw_tx(parent, Some(bump)).unwrap();
    beef.merge_raw_tx(payment, None).unwrap();
    let beef = beef.to_binary().unwrap();
    let sent = std::slice::from_ref(&txid);
    let posted = if arc {
        let client = Arc::new(base, None, Some("TaalArcBeef")).unwrap();
        client.post_beef(&beef, sent).await
    } else {
        let client = Arcade::new(base, None, Some(ARCADE)).unwrap();
        client.post_beef(&beef, sent).await
    };
    let result = posted.unwrap();
    (txid, result)
}

/// A broadcaster's answers beside a refusal of each of the two others: of
/// ARC (`true`) or Arcade, its HTTP status and body, and whether the payment
/// ends at once, with no hold, its coin reserved in that write. One that does
/// not end is held, and no coin of it is offered; `release-held --execute`
/// ends it, once a later offer drew the same answer, where nobody keeps it.
const ANSWERS: [(bool, u16, &str, bool); 16] = [
    (false, 400, "", false),
    (false, 400, "upstream said PLAINWORDS", false),
    (false, 400, r#"{"status":400}"#, false),
    (
        false,
        400,
        r#"{"status":465,"detail":"validation timed out"}"#,
        false,
    ),
    (
        false,
        400,
        r#"{"status":469,"detail":"validation timed out"}"#,
        false,
    ),
    (
        false,
        400,
        r#"{"status":476,"detail":"STATEDREASON"}"#,
        false,
    ),
    (
        false,
        422,
        r#"{"status":465,"detail":"STATEDREASON"}"#,
        false,
    ),
    (
        false,
        465,
        r#"{"status":465,"detail":"STATEDREASON"}"#,
        false,
    ),
    (false, 200, OF_ANOTHER, false),
    (
        false,
        400,
        r#"{"status":465,"detail":"STATEDREASON"}"#,
        true,
    ),
    (
        false,
        200,
        r#"{"txid":"{txid}","txStatus":"REJECTED"}"#,
        true,
    ),
    (
        true,
        465,
        r#"{"status":465,"detail":"validation timed out"}"#,
        false,
    ),
    (
        true,
        469,
        r#"{"status":469,"detail":"validation timed out"}"#,
        false,
    ),
    (
        true,
        469,
        r#"{"status":469,"detail":"lock time out of range"}"#,
        false,
    ),
    (true, 200, OF_ANOTHER, false),
    (true, 465, r#"{"status":465,"detail":"STATEDREASON"}"#, true),
];
/// A refusing word that names another transaction.
const OF_ANOTHER: &str = r#"{"txid":"bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22","txStatus":"REJECTED"}"#;

#[tokio::test]
async fn only_a_stated_refusal_beside_two_refusals_ends_the_payment_at_once() {
    crate::test_support::seal_network();
    let mut wrong = Vec::new();
    // The hold opens at the clock's own time, so the posts are made by it.
    let now = chrono::Utc::now().timestamp();
    for (arc, http, body, ends) in ANSWERS {
        let (t, heard) = heard_by(arc, http, body).await;
        let others = [BITAILS, WOC].map(|name| result(name, &t, Said::Refused));
        let words: Vec<_> = std::iter::once(heard).chain(others).collect();
        let (storage, coin, t_row) = spent_coin_fixture(&t, "sending", "unsent").await;
        posted_as(&storage, &t, now - 2 * AGE, &words).await;
        let vouching = MockWalletServices::builder()
            .is_utxo_response(MockResponse::Success(true))
            .build();
        crate::server::broadcast_follow_up::apply_presence_report(
            &storage,
            &vouching,
            &TickOptions::default(),
            &t,
            &[],
            &absent_everywhere(),
        )
        .await;
        let status = tx_status(&storage, &t).await;
        let held = holds(&storage).await.len();
        let coin = output_state(&storage, coin).await;
        let name = if arc { "ARC" } else { "Arcade" };
        println!("ROW {name} {http} {body:?}: payment {status}, holds {held}, coin {coin:?}");
        let (word, open) = if ends { ("failed", 0) } else { ("sending", 1) };
        if (status.as_str(), held, coin) != (word, open, (0, Some(t_row))) {
            wrong.push(format!(
                "{name} {http} {body}: ends {ends}, read {status} {held}"
            ));
        }
        if !ends {
            // A person's door: it waits for an offer an age threshold later,
            // then lets go only where the record says that nobody keeps it.
            let first = release(&storage, &t).await;
            posted_as(&storage, &t, now - AGE, &words).await;
            let later = release(&storage, &t).await;
            let nobody = words.iter().all(|word| {
                let mut about = word.txid_results.iter();
                about.all(|one| one.txid == t && one.holding == Holding::DoesNotHold)
            });
            println!("ROW {name} {http} {body:?}: release-held, one age later: {later:?}");
            let waits = matches!(first, Verdict::Refused(Refusal::PostUnanswered(..)));
            let as_recorded = match &later {
                Verdict::Released(_) => nobody,
                Verdict::Refused(Refusal::Taken(why)) => !nobody && why == LIBRARY_HOLDS,
                _ => false,
            };
            if !waits || !as_recorded {
                wrong.push(format!("{name} {http} {body}: {first:?}, later {later:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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

/// `release-held --execute <t>` is refused by the wallet library: a service's
/// last word leaves it open that it has the payment. The hold stays.
async fn assert_the_library_holds(storage: &StorageSqlx, t: &str) {
    let refusal = Refusal::Taken(LIBRARY_HOLDS.to_string());
    refused_and_untouched(storage, t, &refusal).await;
}
/// The library's refusal in the words of `release-held`.
const LIBRARY_HOLDS: &str = "the wallet library holds it: a broadcaster may hold it";

/// The dry run of `release-held <t>`: its one answer.
async fn dry_run(storage: &StorageSqlx, t: &str) -> crate::commands::release_held::Answer {
    let absent = verifier(REJECTED_WORD, NO_RECORD).await;
    let target = Target::One(t.to_string());
    run(storage, &absent, &target, false).await.remove(0)
}

/// Box 2: `release-held --execute` of a payment whose post a broadcaster
/// never answered is refused `post_unanswered`, the hold and every coin as
/// they were: with no later offer on record, and with one made a second
/// short of the age threshold after that post. An offer made a full
/// threshold after it, unanswered too, ends that wait, and the wallet library
/// refuses while that broadcaster may have the payment: the release runs once
/// it has answered that it keeps nothing.
#[tokio::test]
async fn release_held_waits_for_an_unanswered_offer_one_age_after_the_unanswered_post() {
    let t = "a4".repeat(32);
    let (storage, coin, t_row) = held_unanswered(&t).await;
    let refusal = Refusal::PostUnanswered(BITAILS.to_string(), Some(NOW - 2 * AGE), 600);
    assert_eq!(refusal.code(), "post_unanswered");
    let still = [(ARCADE, Said::Refused), (BITAILS, Said::Faulted)];

    refused_and_untouched(&storage, &t, &refusal).await;

    // An offer a second short of the age threshold after the post.
    offered_again_naming(&storage, &t, NOW - AGE - 1, &still).await;
    refused_and_untouched(&storage, &t, &refusal).await;
    assert_kept(&storage, &t, "sending", coin, t_row).await;

    offered_again_naming(&storage, &t, NOW - AGE, &still).await;
    assert_the_library_holds(&storage, &t).await;
    let now_refused = [(ARCADE, Said::Refused), (BITAILS, Said::Refused)];
    offered_again_naming(&storage, &t, NOW - 1, &now_refused).await;
    assert_lets_go(&storage, &t).await;
    assert_eq!(ended_by(&storage, &t).await.as_deref(), Some("operator"));
    assert_eq!(tx_status(&storage, &t).await, "failed");

    let words = refusal.message(&t);
    for said in [
        "Bitails received",
        "at 2027-01-15T07:40:00Z and never answered, and may still hold it",
        "Its hold stays",
        "at least 600 seconds after that post",
        "`bsv-wallet daemon` offers it again",
        "`serve` never offers it",
    ] {
        assert!(words.contains(said), "{said}: {words}");
    }
}

/// The silence ends with an answer: once the broadcaster that never
/// answered refuses a later offer, nobody is silent and the release runs on
/// the absence alone, however soon after the post.
#[tokio::test]
async fn release_held_runs_once_the_silent_broadcaster_has_refused() {
    let t = "a5".repeat(32);
    let (storage, _, _) = held_unanswered(&t).await;
    let now_refused = [(ARCADE, Said::Refused), (BITAILS, Said::Refused)];
    offered_again_naming(&storage, &t, NOW - 2 * AGE + 60, &now_refused).await;
    assert_lets_go(&storage, &t).await;
}

/// A later offer's refusal that names no transaction may be about an
/// ancestor of the payment: it ends nobody's silence. It is an offer that
/// went unanswered, and counts as one.
#[tokio::test]
async fn release_held_does_not_read_an_unnamed_refusal_as_the_payments() {
    let t = "a9".repeat(32);
    let (storage, _, _) = held_unanswered(&t).await;
    let refusals = [(BITAILS, Said::Refused)];
    offered_again(&storage, &t, NOW - 2 * AGE + 60, &refusals).await;
    let refusal = Refusal::PostUnanswered(BITAILS.to_string(), Some(NOW - 2 * AGE), 600);
    refused_and_untouched(&storage, &t, &refusal).await;
    offered_again(&storage, &t, NOW - AGE, &refusals).await;
    assert_lets_go(&storage, &t).await;
}

/// The guard fails closed: a live held payment whose request is gone, whose
/// history does not read, or records no post under a name this wallet knows,
/// is a post nobody answered since the hold opened. The dry run says so too.
#[tokio::test]
async fn release_held_of_a_live_payment_with_no_post_on_record_is_refused() {
    let t = "b1".repeat(32);
    let opened = NOW - AGE;
    let refusal = Refusal::PostUnanswered(NOBODY.to_string(), Some(opened), 600);
    let renamed = r#"{"notes":[{"what":"aLaterName","when":"2027-01-15T07:40:00Z","words":[]}]}"#;
    let records = [Some("{}"), Some("not json"), Some(renamed), None];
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
            let said = "This wallet has no record of what a broadcaster answered when this \
                        payment was posted, and one may still hold it. If it is mined";
            assert!(got.text.contains(said), "{record:?}: {}", got.text);
        }
    }
    let words = refusal.message(&t);
    for said in [
        "this wallet has no record of what a broadcaster answered",
        "at least 600 seconds after 2027-01-15T07:50:00Z: `bsv-wallet daemon` offers it again",
        "`bsv-wallet tick` once when an offer is due",
    ] {
        assert!(words.contains(said), "{said}: {words}");
    }
}

/// `coin` is still spent by the payment of row `t_row`.
async fn assert_kept_coin(storage: &StorageSqlx, coin: i64, t_row: i64) {
    assert_eq!(output_state(storage, coin).await, (0, Some(t_row)));
}

/// That wait is lifted like any other: by an offer made one age threshold
/// after the hold opened, left unanswered or refused, and by none before.
/// One left unanswered leaves the wallet library's refusal.
#[tokio::test]
async fn an_offer_one_age_after_the_hold_opened_lifts_the_wait_of_an_unrecorded_post() {
    let t = "b2".repeat(32);
    let opened = NOW - AGE;
    for said in [Said::Faulted, Said::Refused] {
        for (at, who) in [(NOW - 1, true), (NOW, false)] {
            let (storage, _, _) = held_unposted(&t, "sending", "unsent", Road::CreateAction).await;
            offered_again_naming(&storage, &t, at, &[(BITAILS, said)]).await;
            if who {
                let name = if said == Said::Refused {
                    NOBODY
                } else {
                    BITAILS
                };
                let refusal = Refusal::PostUnanswered(name.to_string(), Some(opened), 600);
                refused_and_untouched(&storage, &t, &refusal).await;
            } else if said == Said::Refused {
                assert_lets_go(&storage, &t).await;
            } else {
                assert_the_library_holds(&storage, &t).await;
            }
        }
    }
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
    let still = [(ARCADE, Said::Refused), (BITAILS, Said::Faulted)];
    offered_again(&storage, &t, NOW - AGE, &still).await;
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
/// never answered names it, says it may still hold the payment and what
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
        "Bitails received this payment and never answered, and may still hold it.",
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
    assert!(!got.text.contains("never answered"), "{}", got.text);
    assert!(got.text.contains(RELEASE_ASKING), "{}", got.text);
    assert!(got.json.get("neverAnswered").is_none());

    // The coin of the first is where it was.
    let coin: i64 = sqlx::query_scalar("SELECT MIN(output_id) FROM outputs")
        .fetch_one(storage.pool())
        .await
        .unwrap();
    assert_eq!(output_state(&storage, coin).await.0, 0);
}
