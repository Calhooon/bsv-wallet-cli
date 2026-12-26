//! Our own payment proven beside the kept proof of the transaction that beat
//! it, and then its block replaced in turn (#794). While the payment is
//! `mined` the proof stays on its row as evidence, its hold is ended and the
//! gate offers what is built on it. The write by which the row leaves `mined`,
//! a chain event's or a pass's without the feed, leaves it `conflicted` with
//! the hold open again, whatever is read of the competitor's block. On a store
//! in a file.

use std::sync::Arc;

use super::edges::{hold_of, set_words};
use super::two_writers::{finds_it_beaten, proof_kept, tracked_live};
use super::unread::Left;
use super::{clock, Family, BEATEN_AT};
use crate::spend_gate::tests::opts;
use crate::test_support::first_headers::{During, FirstHeaders};
use crate::test_support::slow_headers::SlowHeaders;
use crate::tracker_host::tests::{block_gone, header_with_hash, path_of, proof_answer};
use bsv_wallet_toolbox::services::mock::MockWalletServices;

mod left_as_it_was;

/// The block that holds our own payment, above its competitor's.
const OURS_AT: u32 = BEATEN_AT + 1;
/// The tip over both.
const TIP: u32 = BEATEN_AT + 4;
/// A day in minutes: past every pause of an ask.
const DAY: i64 = 60 * 24;

/// What the header service says of the competitor's block once ours is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Theirs {
    /// It stands: its header carries the root of the proof kept.
    Stands,
    /// Its header is not answered.
    Unread,
    /// It is gone too: another block's header.
    Replaced,
}

/// Who finds our block replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// The header service's feed: a chain event's delivery.
    Event,
    /// A pass without the feed, by its ring of tips, our block one of them.
    Pass,
    /// Such a pass whose ring holds the tip two blocks below ours and the one
    /// over it, none between (#799).
    PassAcrossAGap,
    /// The guard a spend runs on the payment itself.
    Guard,
}

/// The chain with our payment's block in it under a tip at `tip`, `nonce`
/// telling one such block from another, and our payment's proof for whoever
/// asks; the competitor's block is gone.
fn ours_in(family: &Family, tip: u32, nonce: u32) -> MockWalletServices {
    let own = proof_answer(Some(path_of(&family.parent, OURS_AT)));
    let services = family.services_with(tip, true, own);
    let ours = header_with_hash(OURS_AT, &family.parent, nonce);
    services.set_header_for_height(ours.clone());
    if tip == OURS_AT {
        services.set_tip_header(ours);
    }
    services
}

/// The chain with every block from ours up replaced by one without it.
fn ours_out(family: &Family, theirs: Theirs) -> MockWalletServices {
    let services = family.services(TIP, theirs == Theirs::Replaced);
    for height in OURS_AT..TIP {
        services.set_header_for_height(header_with_hash(height, &"1f".repeat(32), 0));
    }
    services.set_tip_header(header_with_hash(TIP, &"1f".repeat(32), 0));
    services
}

/// Our payment beaten while a pass asks for its proof, which that pass brings;
/// the wallet library records it, and a close step ends the hold by it. The
/// competitor's proof is still on the row.
async fn proven_beside_the_proof() -> (tempfile::TempDir, Arc<Family>) {
    let (dir, family) = tracked_live().await;
    proven_at(&family, OURS_AT).await;
    (dir, family)
}

/// [`proven_beside_the_proof`] for the family in hand, by a pass whose tip is
/// `tip`.
async fn proven_at(family: &Arc<Family>, tip: u32) {
    proven_while(family, tip, Box::pin(finds_it_beaten(family))).await;
    assert_eq!(ended_by(family).await.as_deref(), Some("proof"));
}

/// [`proven_at`], the competitor found and its proof kept by `other`, which
/// runs while that pass asks. Whatever road the hold is on, it is not read.
async fn proven_while(
    family: &Arc<Family>,
    tip: u32,
    other: impl std::future::Future<Output = ()> + Send + 'static,
) {
    let proven = ours_in(family, tip, 0);
    let pass = FirstHeaders::meanwhile(proven, During::Path, other);
    family.track(&pass, DAY).await;
    assert!(pass.other_ran());
    assert_eq!(family.word().await, "mined");
    set_words(family, &family.parent, "completed", "completed").await;
    family.close_in(&pass, DAY).await;
    // The ring of tips holds that pass's tip and this one.
    family.track(&ours_in(family, TIP, 0), DAY).await;
    assert!(proof_kept(family).await, "evidence, and it stays");
}

/// The same, the ring of tips holding the block two below ours and [`TIP`],
/// five blocks apart, and none between.
async fn proven_across_a_gap() -> (tempfile::TempDir, Arc<Family>) {
    let (dir, family) = tracked_live().await;
    // Its ring begins with the pass two blocks below ours.
    let none = "DELETE FROM tracker_meta WHERE key = 'tips'";
    super::write(&family.storage, none, &[]).await;
    family.track(&ours_in(&family, OURS_AT - 2, 0), 1).await;
    proven_at(&family, TIP).await;
    let ring = crate::tracker_host::ring_heights(&family.storage).await;
    assert_eq!(ring, [OURS_AT - 2, TIP]);
    (dir, family)
}

/// What ended the payment's hold of the road `beaten`; `None` while it is open.
async fn ended_by(family: &Family) -> Option<String> {
    let (road, by) = hold_of(&family.storage, &family.parent).await;
    assert_eq!(road, "beaten");
    by
}

/// Our block is found replaced `by` this, over `services`.
async fn find_it_replaced(
    family: &Family,
    services: &dyn bsv_wallet_toolbox::WalletServices,
    by: By,
) {
    let tick = opts(2, true).tick();
    match by {
        By::Pass | By::PassAcrossAGap => family.track(services, DAY + 1).await,
        By::Guard => {
            let (storage, payment, at) = (&family.storage, &family.parent, clock(DAY + 1));
            let guard = crate::tracker_host::spend_guard(storage, services, &at, &tick, payment);
            assert_eq!(guard.await.unwrap(), Ok(false));
        }
        By::Event => {
            let event = block_gone(OURS_AT, &family.parent, (TIP, &"1f".repeat(32)));
            crate::tracker_host::deliver_chain_event(
                &family.storage,
                services,
                &clock(DAY + 1),
                &tick,
                7,
                event,
            )
            .await
            .unwrap();
        }
    }
}

/// While our payment is `mined` the change of the payment built on it is
/// offered, as before the competitor was known.
#[tokio::test]
async fn our_payment_proven_beside_a_kept_proof_reads_mined_and_what_is_built_on_it_is_offered() {
    let (_dir, family) = proven_beside_the_proof().await;
    let change = family.change_of_the_child().await;
    let now = family.word_and_offered(&ours_in(&family, TIP, 0)).await;
    assert_eq!(now, ("mined".into(), vec![change]));
    // Nothing of a later pass or close step moves it.
    family.track(&ours_in(&family, TIP, 0), DAY + 5).await;
    family.close_in(&ours_in(&family, TIP, 0), DAY + 5).await;
    let later = family.word_and_offered(&ours_in(&family, TIP, 0)).await;
    assert_eq!(later, ("mined".into(), vec![change]));
    assert_ne!(family.left().await, Left::Open);
    assert!(proof_kept(&family).await);
}

/// The row reads `conflicted` beside the kept proof, the hold is open and the
/// gate offers nothing.
async fn held_beside_the_proof(family: &Family, theirs: Theirs, case: &str) {
    let read = family.word_and_offered(&ours_out(family, theirs)).await;
    assert_eq!(read, ("conflicted".into(), vec![]), "{case}");
    assert_eq!(family.left().await, Left::Open, "{case}");
    assert!(proof_kept(family).await, "{case}");
}

/// Our block replaced: in that write the row reads `conflicted` and the hold is
/// open, and it stays so at the next close step, though the wallet library
/// still says the payment is `completed`. Then the look the hold waits for: a
/// block that stands ends the hold at the depth, one not read leaves it open,
/// and one that is gone lets the proof go and the word with it, and in that step
/// the hold ends by the library's word; our payment proven again then reads
/// `mined`.
async fn our_block_replaced(by: By, theirs: Theirs) {
    let case = format!("{by:?}, {theirs:?}");
    let (_dir, family) = match by {
        By::PassAcrossAGap => proven_across_a_gap().await,
        _ => proven_beside_the_proof().await,
    };
    let unread = (theirs == Theirs::Unread).then(|| vec![None; 64]);
    let services = FirstHeaders::new(
        ours_out(&family, theirs),
        BEATEN_AT,
        unread.into_iter().flatten(),
    );
    find_it_replaced(&family, &services, by).await;
    for minutes in [0, DAY + 2] {
        if minutes > 0 {
            family.close_in(&services, minutes).await;
        }
        held_beside_the_proof(&family, theirs, &format!("{case}, at {minutes}")).await;
    }

    family.close_in(&services, DAY + 12).await;
    let (word, left) = (family.word().await, family.left().await);
    assert_eq!(proof_kept(&family).await, theirs != Theirs::Replaced);
    match theirs {
        Theirs::Stands => assert_eq!((&*word, left), ("conflicted", Left::Watched), "{case}"),
        Theirs::Unread => assert_eq!((&*word, left), ("conflicted", Left::Open), "{case}"),
        Theirs::Replaced => {
            assert!(["announced", "stale"].contains(&&*word), "{case}: {word}");
            assert_eq!(ended_by(&family).await.as_deref(), Some("proof"));
            family.track(&ours_in(&family, TIP, 5), 2 * DAY).await;
            assert_eq!(family.word().await, "mined", "{case}: proven again");
        }
    }
}

/// [`our_block_replaced`] with every answer for the competitor's block.
async fn whatever_is_read_of_theirs(by: By) {
    for theirs in [Theirs::Stands, Theirs::Unread, Theirs::Replaced] {
        our_block_replaced(by, theirs).await;
    }
}

#[tokio::test]
async fn our_block_replaced_by_a_chain_event_leaves_conflicted_and_the_hold_open() {
    whatever_is_read_of_theirs(By::Event).await;
}

#[tokio::test]
async fn our_block_found_replaced_by_a_pass_leaves_conflicted_and_the_hold_open() {
    whatever_is_read_of_theirs(By::Pass).await;
}

#[tokio::test]
async fn our_block_replaced_between_two_ring_tips_leaves_conflicted_and_the_hold_open() {
    whatever_is_read_of_theirs(By::PassAcrossAGap).await;
}

/// The same gap, and the header at our own block is not answered: the row stays
/// `mined` beside the kept proof and its hold as it ended, and the next pass,
/// answered, finds our block replaced.
#[tokio::test]
async fn our_block_not_answered_after_a_gap_leaves_mined_and_the_hold_as_it_was() {
    let (_dir, family) = proven_across_a_gap().await;
    let gone = || ours_out(&family, Theirs::Stands);
    let silent = SlowHeaders::silent_at(gone(), &[OURS_AT]);
    for _ in 0..2 {
        find_it_replaced(&family, &silent, By::PassAcrossAGap).await;
        let now = (family.word().await, ended_by(&family).await);
        assert_eq!(now, ("mined".into(), Some("proof".into())));
        assert!(proof_kept(&family).await);
    }
    find_it_replaced(&family, &gone(), By::PassAcrossAGap).await;
    held_beside_the_proof(&family, Theirs::Stands, "answered").await;
}

#[tokio::test]
async fn our_block_found_replaced_by_the_spend_guard_leaves_conflicted_and_the_hold_open() {
    whatever_is_read_of_theirs(By::Guard).await;
}

/// Both blocks gone and the competitor's proof let go, the wallet library
/// saying the payment is live: the hold is left open. It ends by our own proof
/// once our payment is proven again; and where nothing is proven it stays open
/// while the competitor is asked for sixteen times, and after that.
#[tokio::test]
async fn a_hold_whose_proof_was_let_go_ends_by_our_own_or_stays_open_past_the_asks() {
    for proven_again in [true, false] {
        let (_dir, family) = proven_beside_the_proof().await;
        let gone = ours_out(&family, Theirs::Replaced);
        find_it_replaced(&family, &gone, By::Guard).await;
        set_words(&family, &family.parent, "unproven", "unmined").await;
        family.close_in(&gone, DAY + 12).await;
        assert!(!proof_kept(&family).await);
        assert_eq!(family.left().await, Left::Open);

        if proven_again {
            let back = ours_in(&family, TIP, 5);
            family.track(&back, 2 * DAY).await;
            family.close_in(&back, 2 * DAY).await;
            assert_eq!(ended_by(&family).await.as_deref(), Some("proof"));
            continue;
        }
        let (markers, _guard) = crate::test_support::Markers::capture();
        for step in 1..=20 {
            family.close_in(&gone, (step + 1) * DAY).await;
            assert_eq!(family.left().await, Left::Open, "step {step}");
        }
        assert_eq!(gone.call_count("get_merkle_path"), 16);
        assert_eq!(markers.named("beaten_competitor_never_found").len(), 1);
        family.open_the_columns().await;
        let (offered, owed) = (family.offered_at(&gone, 2).await, family.owed());
        assert!(owed.iter().all(|coin| !offered.contains(coin)));
    }
}

/// One step asks for the competitor's proof under a tip below our block;
/// meanwhile a pass proves our payment and a close step ends the hold by it.
/// The first step then keeps the competitor's proof, the first the row holds,
/// and its headers do not replay `mined`: the write that leaves `conflicted`
/// opens the hold our proof ended, and the gate offers neither the change of
/// the payment built on ours nor any coin of the family.
#[tokio::test]
async fn a_first_proof_kept_after_our_own_ended_the_hold_opens_it() {
    let (_dir, family) = tracked_live().await;
    family.hold_as_seen().await;
    let other = family.clone();
    let proves_it = async move {
        let proven = ours_in(&other, OURS_AT, 0);
        other.track(&proven, DAY).await;
        assert_eq!(other.word().await, "mined");
        set_words(&other, &other.parent, "completed", "completed").await;
        other.close_in(&proven, DAY).await;
        assert_eq!(ended_by(&other).await.as_deref(), Some("proof"));
        assert!(!proof_kept(&other).await);
    };
    let behind = family.services(BEATEN_AT, false);
    let services = FirstHeaders::meanwhile(behind, During::Path, proves_it);
    family.close_in(&services, 0).await;
    assert!(services.other_ran());

    assert!(proof_kept(&family).await, "the first step kept it");
    assert_eq!(family.left().await, Left::Open);
    family.open_the_columns().await;
    let behind = family.services(BEATEN_AT, false);
    let now = family.word_and_offered(&behind).await;
    assert_eq!(now, ("conflicted".into(), vec![]));
}

/// The round of a spending command (`send`, `split`, `drain`, `gift-send`).
pub(super) async fn before_a_spend(
    family: &Family,
    services: &dyn bsv_wallet_toolbox::WalletServices,
) {
    crate::spend_gate::heal_before_spend(&family.storage, services, &opts(2, true).tick()).await;
}

/// The wait after a block was replaced is over.
pub(super) async fn the_wait_is_over(family: &Family) {
    let sql = "UPDATE tracker_states SET verdict = json_remove(verdict, '$.nextAt') WHERE txid = ?";
    super::write(&family.storage, sql, &[&family.parent]).await;
}

/// A store no `daemon` and no `serve` ever opened: the guard of a spend found
/// our block replaced, and the hold is open again though the wallet library
/// still says `completed`. The round before a later spend looks at the
/// competitor's proof all the same. At the depth it ends the hold; short of it
/// or unread, the hold stands.
#[tokio::test]
async fn a_spending_command_ends_a_reopened_hold_once_the_competitor_is_at_the_depth() {
    let (_dir, family) = proven_beside_the_proof().await;
    find_it_replaced(&family, &ours_out(&family, Theirs::Stands), By::Guard).await;
    before_a_spend(&family, &ours_out(&family, Theirs::Stands)).await;
    assert_eq!(family.left().await, Left::Open, "it waits");

    the_wait_is_over(&family).await;
    before_a_spend(&family, &family.services(BEATEN_AT, false)).await;
    assert_eq!(family.left().await, Left::Open, "short of the depth");
    before_a_spend(&family, &ours_out(&family, Theirs::Stands)).await;
    assert_eq!(ended_by(&family).await.as_deref(), Some("competitor"));
    assert_eq!(family.left().await, Left::Watched);
}

/// The same store, and the competitor's block is gone too: one round before a
/// spend lets its proof go and ends the hold by our payment's own, whether the
/// wallet library says `completed` or only the tracker's row reads `mined`.
#[tokio::test]
async fn a_spending_command_lets_a_replaced_proof_go_and_ends_the_hold_by_our_own() {
    for library in ["completed", "unproven"] {
        let (_dir, family) = proven_beside_the_proof().await;
        find_it_replaced(&family, &ours_out(&family, Theirs::Replaced), By::Guard).await;
        set_words(&family, &family.parent, library, "completed").await;
        the_wait_is_over(&family).await;
        // Our payment is back in a block, the competitor's in none.
        before_a_spend(&family, &ours_in(&family, TIP, 5)).await;
        assert!(!proof_kept(&family).await, "{library}");
        assert_eq!(family.word().await, "mined", "{library}");
        assert_eq!(ended_by(&family).await.as_deref(), Some("proof"));
    }
}

/// The coins the hold of the payment lists.
pub(super) async fn listed(family: &Family) -> Vec<(String, i64)> {
    sqlx::query_as("SELECT source_txid, vout FROM refusal_hold_inputs WHERE txid = ? ORDER BY 1, 2")
        .bind(&family.parent)
        .fetch_all(family.storage.pool())
        .await
        .unwrap()
}

/// The open hold of a payment refused, or retired before the hold setting, and
/// its row comes to keep a competitor's proof: that write moves the hold to the
/// road `beaten`, every coin it listed still held, its former road and reason
/// on the line it logs. The close step then looks at that proof, and ends the
/// hold at the depth.
#[tokio::test]
async fn an_open_hold_of_another_road_is_moved_by_the_write_that_keeps_the_proof() {
    use crate::refusal_hold::Road;
    for (road, words) in [
        (Road::Upgrade, ("failed", "invalid")),
        (Road::Daemon, ("sending", "unsent")),
    ] {
        let (_dir, family) = super::unread::file_family().await;
        let (storage, payment, road_word) = (&family.storage, &family.parent, road.as_str());
        let now = chrono::Utc::now().timestamp();
        let opened = crate::refusal_hold::open(storage, payment, road, "its reason", now).await;
        assert!(opened.unwrap().is_some());
        set_words(&family, payment, words.0, words.1).await;
        let before = listed(&family).await;
        assert_eq!(before.len(), 2);

        let (markers, _guard) = crate::test_support::Markers::capture();
        let short = family.services(BEATEN_AT, false);
        family.named_beaten(&short, &family.competitor).await;
        assert!(proof_kept(&family).await);
        let moved = ("beaten".to_string(), None);
        assert_eq!(hold_of(storage, payment).await, moved, "{road_word}");
        let after = listed(&family).await;
        assert!(before.iter().all(|coin| after.contains(coin)), "{after:?}");
        let lines = markers.named("refusal_held");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].fields["was_road"], road_word);
        assert_eq!(lines[0].fields["was_reason"], "its reason");
        family.open_the_columns().await;
        assert_eq!(family.offered_at(&short, 2).await, Vec::<i64>::new());

        family.close_in(&short, 0).await;
        assert_eq!(hold_of(storage, payment).await, moved, "{road_word}");
        family
            .close_in(&family.services(BEATEN_AT + 1, false), 0)
            .await;
        let ended = ("beaten".to_string(), Some("competitor".to_string()));
        assert_eq!(hold_of(storage, payment).await, ended, "{road_word}");
    }
}

/// The stored word of the payment, and what ended its hold.
async fn word_and_end(family: &Family) -> (String, Option<String>) {
    (family.word().await, ended_by(family).await)
}

/// A row an older version left reading `stale` beside the kept proof, its hold
/// ended by the operator's release or by the competitor at the depth. A write
/// of the row says `conflicted` and opens neither: whatever ended the hold is
/// not overtaken. After our payment was `mined` again and left it, the write
/// that leaves `mined` opens the hold, once, whoever ended it.
#[tokio::test]
async fn a_row_left_stale_beside_the_proof_does_not_open_what_was_ended() {
    for by in ["operator", "competitor"] {
        let (_dir, family) = proven_beside_the_proof().await;
        let (storage, payment) = (&family.storage, &family.parent);
        let end = "UPDATE refusal_holds SET ended_by = ?1 WHERE txid = ?2";
        super::write(storage, end, &[by, payment]).await;
        let left = "UPDATE tracker_states SET word = 'stale' WHERE txid = ?";
        super::write(storage, left, &[payment]).await;

        let (markers, _guard) = crate::test_support::Markers::capture();
        let out = ours_out(&family, Theirs::Stands);
        find_it_replaced(&family, &out, By::Guard).await;
        let still = |word: &str| (word.to_string(), Some(by.to_string()));
        assert_eq!(word_and_end(&family).await, still("conflicted"));
        assert_eq!(markers.named("refusal_held").len(), 0, "{by}");

        // Our block is back: the guard replays the path the row still has.
        let (back, at) = (ours_in(&family, TIP, 0), clock(2 * DAY));
        let tick = opts(2, true).tick();
        let guard = crate::tracker_host::spend_guard(storage, &back, &at, &tick, payment);
        guard.await.unwrap().unwrap();
        assert_eq!(word_and_end(&family).await, still("mined"));
        for _ in 0..2 {
            find_it_replaced(&family, &out, By::Guard).await;
            let open = ("conflicted".to_string(), None);
            assert_eq!(word_and_end(&family).await, open, "{by}");
            assert_eq!(markers.named("refusal_held").len(), 1, "{by}");
        }
    }
}
