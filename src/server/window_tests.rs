//! The brief reconnect's window over the served router (#534, the design's
//! L8 exit tests, section (2)): a page that closes its connection while its
//! call is held and asks again inside the window resumes the same row, from
//! another port of the host too; the owner's answer is refused 409 while the
//! row is abandoned; another origin asking the same power is held on its own
//! row throughout; a call still held on a marked row is denied at the
//! window's end and not before; a dead timer leaves the readers hiding the
//! row past the store's window; the cap counts an abandoned row's place, the
//! joining call takes it over and the window's end frees it. Each over a
//! real socket (`axum::serve` on a bound `TcpListener`), on a stopped clock,
//! each window ended by the test's word (#766); the served timer's own length
//! is one scene's.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::{
    at, at_the_windows_end, basket, held_listing, listed, open_rows, page_call, page_leaving,
    raw_listing, read, refusal, row_of, served_with, until, until_counted, until_joined,
    until_marked, until_open, window_served, Read, HANG, OTHER, PAGE,
};
use crate::server::owner_door::stopped;
use crate::server::powers::Held;
use crate::server::*;
use crate::store::origin_grants::{self as grants, when_exact, PendingRow};
use tokio::io::AsyncWriteExt;
use tokio::task::JoinHandle;

/// The owner's answer from the owner's route: the status and the body.
async fn owner_answer(addr: SocketAddr, id: i64, answer: &str) -> (u16, serde_json::Value) {
    let body = json!({"pendingId": id, "answer": answer});
    let request = reqwest::Client::new()
        .post(at(addr, "/origins/answer"))
        .json(&body);
    let read = read(request.send().await.unwrap()).await;
    (read.0, read.3)
}

/// The grant rows of `originator`'s key now.
async fn grants_of(wallet: &WalletState, originator: &str) -> usize {
    let listing = listed(wallet.storage(), true).await;
    listing
        .grants
        .iter()
        .filter(|g| g.originator == originator)
        .count()
}

/// The end of a scene: no grant row for `originator`, and page.example
/// holds no place.
async fn settled(wallet: &WalletState, held: &Held, originator: &str) {
    assert_eq!(grants_of(wallet, originator).await, 0, "no grant row");
    assert_eq!(held.counts("page.example"), (0, 0));
}

/// A held call's stream closed by the client, once its row is open: the
/// row's id and the last instant before the close.
async fn left(
    wallet: &WalletState,
    (addr, held): (SocketAddr, &Held),
    origin: &str,
    name: &str,
) -> (i64, Instant) {
    let key = origin.trim_start_matches("http://");
    let before = open_rows(wallet).await.len();
    let mut stream = raw_listing(addr, origin, name).await;
    let id = row_of(&until_open(wallet, before + 1).await, key);
    until_joined(held, id, 1).await;
    let closing = Instant::now();
    stream.shutdown().await.unwrap();
    drop(stream);
    (id, closing)
}

/// How many rows the store holds under `id`, hidden from the readers or
/// not: 0 once the row is deleted.
async fn stored(wallet: &WalletState, id: i64) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM origin_pending WHERE pending_id = ?")
        .bind(id)
        .fetch_one(wallet.storage().pool())
        .await
        .unwrap()
}

/// A served wallet and page.example's call on `name`, left: its directory,
/// the wallet, the address, the held calls and the call's marked row.
async fn left_alone(name: &str) -> (tempfile::TempDir, WalletState, SocketAddr, Held, PendingRow) {
    let (dir, wallet, addr, held) = window_served().await;
    let (id, _) = left(&wallet, (addr, &held), PAGE, name).await;
    let [row] = until_marked(&wallet, 1).await.try_into().unwrap();
    assert_eq!(row.pending_id, id);
    assert_eq!(held.kept(), [id], "the row holds its call's place");
    (dir, wallet, addr, held, row)
}

/// The same with a second call of the page held on the row, its marked row
/// and that call.
async fn left_beside_another() -> (
    (tempfile::TempDir, WalletState, SocketAddr, Held),
    PendingRow,
    JoinHandle<Read>,
) {
    let (dir, wallet, addr, held) = window_served().await;
    let (mut leaving, id) = page_leaving(&wallet, (addr, &held), "browser gate").await;
    let staying = held_listing(addr, PAGE, "browser gate");
    until_joined(&held, id, 2).await;
    assert_eq!(held.counts("page.example"), (2, 2));
    leaving.shutdown().await.unwrap();
    drop(leaving);
    let [row] = until_marked(&wallet, 1).await.try_into().unwrap();
    ((dir, wallet, addr, held), row, staying)
}

/// The owner's answer to the abandoned row `id`, refused 409 `CONFLICT` in
/// the store's words naming the window's end; no grant row written.
async fn refused_while_abandoned(
    wallet: &WalletState,
    addr: SocketAddr,
    id: i64,
    abandoned_at: i64,
) {
    let (status, body) = owner_answer(addr, id, "grant").await;
    let withdrawn = when_exact(abandoned_at + powers::ABANDON_WINDOW_SECS);
    let words = format!(
        "pending request #{id} is waiting for its page to reconnect; answer it when the page \
         asks again, or it is withdrawn at {withdrawn}"
    );
    assert_eq!(
        (status, body["code"].as_str(), body["message"].as_str()),
        (409, Some("CONFLICT"), Some(words.as_str()))
    );
    assert_eq!(grants_of(wallet, "page.example").await, 0, "no grant row");
}

/// The owner grants row `id` and the rejoined call `back` answers once:
/// the door's 200 with its echo, one grant row, the row answered `grant`.
async fn granted_once(wallet: &WalletState, addr: SocketAddr, id: i64, back: JoinHandle<Read>) {
    let (status, _) = owner_answer(addr, id, "grant").await;
    assert_eq!(status, 200);
    let back = back.await.unwrap();
    assert_eq!(back.0, 200);
    assert_eq!(back.1.as_deref(), Some("http://page.example:8080"));
    assert!(back.3["outputs"].is_array());
    assert_eq!(grants_of(wallet, "page.example").await, 1);
    let now = owner_door::now().unwrap();
    let answered = grants::pending(wallet.storage(), id, now).await.unwrap();
    assert_eq!(answered.unwrap().answer, Some(grants::Answer::Grant));
}

/// The design's L8 exit test: a held call's stream closed, the owner's
/// answer refused while the row waits, then a call of the same originator
/// from another port of the host inside the window held on the same row and
/// answered once by the owner's grant (the door's 200 with the echo, one
/// grant row, the row answered `grant`); another origin asking the same
/// power held on a row of its own throughout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_reconnects_from_another_port_inside_the_window_resumes_its_prompt() {
    let (_dir, wallet, addr, held, row) = left_alone("browser gate").await;
    let id = row.pending_id;
    let abandoned_at = row.abandoned_at.unwrap();
    assert_eq!(held.counts("page.example"), (1, 1));

    // The owner's answer is refused while the row is abandoned.
    refused_while_abandoned(&wallet, addr, id, abandoned_at).await;

    // Another origin asking the same power: a row of its own.
    let other = held_listing(addr, OTHER, "browser gate");
    let other_id = row_of(&until_open(&wallet, 2).await, "other.example");
    assert_ne!(other_id, id);
    assert_eq!(
        until_marked(&wallet, 1).await[0].pending_id,
        id,
        "still abandoned"
    );

    // The page asks again from another port of its host.
    let back = held_listing(addr, "http://page.example:8080", "browser gate");
    until_marked(&wallet, 0).await;
    let rows = open_rows(&wallet).await;
    assert_eq!(rows.len(), 2, "no new row: {rows:?}");
    assert_eq!(row_of(&rows, "page.example"), id, "the same pending_id");
    until_counted(&held, "page.example", (1, 2)).await;
    assert!(
        held.kept().is_empty(),
        "the joining call took the row's place"
    );

    granted_once(&wallet, addr, id, back).await;
    assert!(!other.is_finished(), "other.example's call is still held");

    let (status, _) = owner_answer(addr, other_id, "deny").await;
    assert_eq!(status, 200);
    assert_eq!(other.await.unwrap().0, 400);
    settled(&wallet, &held, "other.example").await;
}

/// The same with the call after the window: the row deleted at its end,
/// the call a new prompt with a new `pending_id`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_after_the_window_opens_a_new_prompt() {
    let (_dir, wallet, addr, held, row) = left_alone("browser gate").await;
    let id = row.pending_id;
    held.end_windows();
    // Deleted at the window's end, and its place freed.
    until_open(&wallet, 0).await;
    until_counted(&held, "page.example", (0, 0)).await;
    assert!(held.kept().is_empty(), "its place freed");

    let again = held_listing(addr, PAGE, "browser gate");
    let again_id = row_of(&until_open(&wallet, 1).await, "page.example");

    assert_ne!(again_id, id, "a new pending_id");
    super::powers_tests::answer(&wallet, again_id, grants::Answer::Deny).await;
    assert_eq!(again.await.unwrap().0, 400);
}

/// The served timer (the other scenes' windows end by the test's
/// word): a page gone, its row stays through the window's whole length and
/// is deleted from the store after it, by no one's word. The readers' clock
/// is stopped, so none of them hides or deletes the row: a timer that never
/// fires leaves it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_served_timer_deletes_the_row_after_the_windows_length_and_not_before() {
    let window = Duration::from_millis(800);
    stopped::stop();
    let (_dir, wallet) = super::wallet().await;
    let (addr, held) = served_with(&wallet, &[], Held::with_window(window)).await;
    let (id, closing) = left(&wallet, (addr, &held), PAGE, "browser gate").await;
    until("the row's deletion", async || {
        let rows = stored(&wallet, id).await;
        (rows == 0).then_some(()).ok_or(rows)
    })
    .await;
    let after = closing.elapsed();
    assert!(after >= window, "deleted {after:?} after the close");
    until_counted(&held, "page.example", (0, 0)).await;
}

/// A call joined on the row of a call that leaves is still held on the
/// marked row through the window and answered 400 `Permission denied.` at
/// its end, not before; the owner's answer meanwhile is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_still_held_on_a_marked_row_is_denied_at_the_windows_end_not_before() {
    let ((_dir, wallet, addr, held), row, staying) = left_beside_another().await;
    let id = row.pending_id;
    // The joined call still holds the row: no place passed to it.
    assert_eq!(held.calls_on(id), 1);
    until_counted(&held, "page.example", (1, 1)).await;
    assert!(held.kept().is_empty());
    assert_eq!(owner_answer(addr, id, "deny").await.0, 409);

    let staying = at_the_windows_end(&held, staying).await;
    assert_eq!(
        refusal(&staying),
        (
            400,
            Some("ERR_PERMISSION_DENIED"),
            Some(powers::PERMISSION_DENIED)
        )
    );
    assert_eq!(staying.1.as_deref(), Some(PAGE));
    assert!(open_rows(&wallet).await.is_empty());
    settled(&wallet, &held, "page.example").await;
}

/// A dead timer (the window's task never ends): past the store's window
/// the readers hide the row, the call still held on it reads it gone and is
/// answered 400, and the page's next call opens a new prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_readers_hide_a_row_past_its_window_when_the_timer_never_runs() {
    let ((_dir, wallet, addr, _held), row, staying) = left_beside_another().await;
    let id = row.pending_id;
    let end = row.abandoned_at.unwrap() + powers::ABANDON_WINDOW_SECS;

    stopped::advance(powers::ABANDON_WINDOW_SECS - 1);
    tokio::time::sleep(powers::READ_EVERY * 2).await;
    assert!(!staying.is_finished(), "hidden before the window's end");
    stopped::advance(1);
    let staying = tokio::time::timeout(HANG, staying)
        .await
        .expect("the held call outlived the window")
        .unwrap();

    assert!(owner_door::now().unwrap() >= end);
    assert_eq!(staying.0, 400);
    assert!(open_rows(&wallet).await.is_empty(), "the listing hides it");
    let listed = get_owner(addr).await;
    assert_eq!(listed["pending"], json!([]), "GET /origins hides it");
    let again = held_listing(addr, PAGE, "browser gate");
    let again_id = row_of(&until_open(&wallet, 1).await, "page.example");
    assert_ne!(again_id, id);
    assert_eq!(stored(&wallet, id).await, 0, "the next call deleted it");
    super::powers_tests::answer(&wallet, again_id, grants::Answer::Deny).await;
    assert_eq!(again.await.unwrap().0, 400);
}

/// `GET /origins` from the owner's side: the body.
async fn get_owner(addr: SocketAddr) -> serde_json::Value {
    reqwest::Client::new()
        .get(at(addr, "/origins"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

/// The cap (W14) with an abandoned row: a page with one abandoned row and
/// one held call is refused 429 on a third; the call that rejoins the row
/// takes its place, so the count stays 2; when it leaves again the place
/// passes back, and the window's end frees it with the held call's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cap_counts_an_abandoned_rows_place_and_the_joining_call_takes_it_over() {
    let (_dir, wallet, addr, held, row) = left_alone("one").await;
    let id = row.pending_id;
    let two = held_listing(addr, PAGE, "two");
    let rows = until_open(&wallet, 2).await;
    let two_id = rows.iter().find(|r| r.pending_id != id).unwrap().pending_id;
    until_joined(&held, two_id, 1).await;
    assert_eq!(held.counts("page.example"), (2, 2));

    let third = page_call(addr, PAGE, "/listOutputs", basket("three")).await;
    assert_eq!(
        refusal(&third),
        (
            429,
            Some("ERR_PERMISSION_PENDING_LIMIT"),
            Some(powers::PENDING_LIMIT)
        )
    );
    assert_eq!(
        open_rows(&wallet).await.len(),
        2,
        "the refused call wrote no row"
    );

    // At its 2 places, the page rejoins its abandoned row.
    let mut back = raw_listing(addr, PAGE, "one").await;
    until_marked(&wallet, 0).await;
    until_joined(&held, id, 1).await;
    assert_eq!(held.counts("page.example"), (2, 2));
    assert!(
        held.kept().is_empty(),
        "the joining call took the row's place"
    );
    let rows = open_rows(&wallet).await;
    assert!(
        rows.iter().any(|r| r.pending_id == id),
        "the same row: {rows:?}"
    );

    // It leaves again: the place passes back to the row, and its snapshot
    // marks the page's other row too (W4 (a): every open prompt of the
    // originator); the window's end deletes both, denies the call held on
    // the second and frees every place.
    back.shutdown().await.unwrap();
    drop(back);
    until_marked(&wallet, 2).await;
    assert_eq!(held.kept(), [id]);
    assert_eq!(held.counts("page.example"), (2, 2));
    held.end_windows();
    let two = two.await.unwrap();
    assert_eq!(two.0, 400, "denied at the window's end");
    until_counted(&held, "page.example", (0, 0)).await;
    assert!(held.kept().is_empty(), "freed at the window's end");
    let rows = open_rows(&wallet).await;
    assert!(rows.is_empty(), "the abandoned rows deleted: {rows:?}");
}

/// A kept place is tied to its row's window: under a dead timer (the
/// window's task never ends), once `now >= abandoned_at + W` the row is gone
/// to every reader and its place is too, so the page's next call holds one
/// place and a second is held beside it, never refused 429.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kept_place_ends_with_its_rows_window_when_the_timer_never_runs() {
    let (_dir, wallet, addr, held, row) = left_alone("one").await;
    let end = row.abandoned_at.unwrap() + powers::ABANDON_WINDOW_SECS;
    stopped::advance(powers::ABANDON_WINDOW_SECS);
    assert_eq!(owner_door::now().unwrap(), end);

    let two = held_listing(addr, PAGE, "two");
    let two_id = until_open(&wallet, 1).await[0].pending_id;
    until_joined(&held, two_id, 1).await;
    assert_eq!(
        held.counts("page.example"),
        (1, 1),
        "kept {:?}",
        held.kept()
    );
    let three = held_listing(addr, PAGE, "three");
    until_counted(&held, "page.example", (2, 2)).await;
    assert!(held.kept().is_empty(), "kept {:?}", held.kept());
    let rows = until_open(&wallet, 2).await;
    for row in rows {
        super::powers_tests::answer(&wallet, row.pending_id, grants::Answer::Deny).await;
    }
    assert_eq!(two.await.unwrap().0, 400);
    assert_eq!(three.await.unwrap().0, 400);
    settled(&wallet, &held, "page.example").await;
}

/// A place passed to a row marked before its last call left ends with the
/// row's earlier window, not the later disconnect's: under a dead timer,
/// page.example's call on "one" leaves and its snapshot marks "two" with
/// it while "two"'s call is still held; that call leaves 3 s later, and
/// once `now >= abandoned_at + W` of the first mark no place is counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_place_passed_to_a_row_marked_earlier_ends_with_that_rows_window() {
    let (_dir, wallet, addr, held) = window_served().await;
    let (mut two, two_id) = page_leaving(&wallet, (addr, &held), "two").await;
    left(&wallet, (addr, &held), PAGE, "one").await;
    let marked = until_marked(&wallet, 2).await;
    let end = marked[0].abandoned_at.unwrap() + powers::ABANDON_WINDOW_SECS;
    assert!(marked
        .iter()
        .all(|r| r.abandoned_at == marked[0].abandoned_at));
    stopped::advance(3);
    two.shutdown().await.unwrap();
    drop(two);
    // The place passed to "two" ends with its row's window, once the later
    // disconnect has read the row's earlier mark.
    until("the place's end", async || {
        let kept = held.kept_until(two_id);
        (kept == Some(end)).then_some(()).ok_or(kept)
    })
    .await;
    assert_eq!(held.kept().len(), 2);
    assert_eq!(held.counts("page.example"), (2, 2));

    // Inside the later disconnect's window, which would end 3 s after.
    stopped::advance(powers::ABANDON_WINDOW_SECS - 3);
    assert_eq!(owner_door::now().unwrap(), end);
    assert_eq!(
        held.counts("page.example"),
        (0, 0),
        "kept {:?}",
        held.kept()
    );
    assert!(held.kept().is_empty());
}

/// M16, the race of a resume `abandoned`'s read missed: a second call of
/// the page on the same power reads no abandoned row (the first call is
/// still held on it) and takes a place of its own; a planted pause holds it
/// there while the first call leaves, its place passing to the row as it is
/// marked; then the second call's open resumes the row, and the row's kept
/// place is released as the call enters (one place counted, none kept),
/// never two places held for one prompt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_the_read_missed_releases_the_rows_kept_place_as_it_enters() {
    let (_dir, wallet, addr, held) = window_served().await;
    let (mut first, id) = page_leaving(&wallet, (addr, &held), "one").await;
    let pause = held.pause_after_read();
    let second = held_listing(addr, PAGE, "one");
    pause.reached.notified().await;
    assert_eq!(held.counts("page.example"), (2, 2), "two calls, two places");

    first.shutdown().await.unwrap();
    drop(first);
    until_marked(&wallet, 1).await;
    assert_eq!(
        held.kept(),
        [id],
        "the first call's place passed to the row"
    );
    assert_eq!(held.counts("page.example"), (2, 2));
    pause.release.notify_one();
    until_marked(&wallet, 0).await;
    until_counted(&held, "page.example", (1, 1)).await;
    assert!(held.kept().is_empty(), "kept {:?}", held.kept());
    assert_eq!(row_of(&open_rows(&wallet).await, "page.example"), id);

    super::powers_tests::answer(&wallet, id, grants::Answer::Deny).await;
    assert_eq!(second.await.unwrap().0, 400);
    settled(&wallet, &held, "page.example").await;
}
