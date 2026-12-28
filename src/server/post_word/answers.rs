//! What each broadcaster answered to each post of a payment of ours, read
//! from the notes the wallet library writes on the payment's request
//! history. Nothing is stored here and nothing is asked: the record is the
//! library's, and this is its one reader in this wallet.
//!
//! Who may still hold a payment is the wallet library's post record's to say
//! ([`may_hold_now`](crate::refusal_hold::release::may_hold_now)). These
//! notes give that judgment the times of the posts, which the record does not
//! keep; they are all there is for a payment posted before that record was
//! kept, and `abort-action` reads from them that such a payment was posted.
//!
//! Two notes record a post. `processActionPost` is the post `createAction`
//! and `signAction` make: its `words` are each broadcaster's result as the
//! library serializes it ([`PostBeefResult`]), and `serviceError` stands
//! beside them when the post itself failed and nobody answered.
//! `sendWaitingHint` is the library's later offer of a payment still waiting
//! (its pass under `daemon`, once under `tick`; `serve` makes none): its
//! `words` name each broadcaster as `provider` with its `txids`, or carry one
//! `error` when that post failed. A provider's `txids` list every
//! transaction of the bundle it answered for, an ancestor's among them, so
//! an entry is read as the payment's only when it names the payment's
//! `txid`; one that names none is silence about it.
//!
//! The releases of the library before `processActionPost` left another note of
//! that first post, and only where nobody took the payment:
//! `immediateBroadcastHint`, whose `outcome` is the one word of the whole post and
//! whose `words` are texts, `name: status [what it said]`. It is read as the post
//! ([`hinted`]) unless a `processActionPost` stands just before it, which is the
//! same post in full. `lostProofAnnounce` and `broadcasterRefusalHint` say that
//! the bytes were out and not what was answered: each is a post nobody answered,
//! where a history records no other.
//!
//! A broadcaster's answer is one of three ([`Answer`]). Only a definitive
//! refusal says it keeps nothing. A fault, a timeout, a word about another
//! transaction, an orphan word (it holds the bytes and waits for a parent)
//! and a note that does not read are all [`Answer::Silent`]: the bytes went
//! to it and no written answer says it let them go, so it may still hold the
//! payment. A reader that cannot tell answers silent, never refused.

use bsv_wallet_toolbox::services::{PostBeefResult, PostTxResultForTxid};
use serde_json::{json, Value};

/// The note of the post `createAction` and `signAction` make.
pub const PROCESS_POST: &str = "processActionPost";

/// The note of the library's later offer of a payment still waiting.
pub const SEND_WAITING: &str = "sendWaitingHint";

/// The notes that say a payment's bytes went out and hold no post's answers.
const BYTES_WERE_OUT: [&str; 2] = ["lostProofAnnounce", "broadcasterRefusalHint"];

/// The name a post nobody answered is kept under when no note names a
/// broadcaster at all.
pub const NOBODY: &str = "no broadcaster";

/// What one broadcaster answered to one post of the payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// It took the payment.
    Took,
    /// It refused the payment by a definitive word and keeps nothing (the
    /// library's `is_definitive_rejection`).
    Refused,
    /// The bytes went to it and it gave no written answer about the payment.
    Silent,
}

/// One post of the payment: when, and what each broadcaster that received
/// the bytes answered. No answer at all is a post nobody answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    /// When the note was written (unix seconds); `None` when the note
    /// carries no time that reads.
    pub at: Option<i64>,
    /// Each broadcaster that received the bytes, with its answer.
    pub answers: Vec<(String, Answer)>,
    /// Those of them whose answer reads as a word that they keep the payment:
    /// a double spend (it contends beside another transaction) or an orphan
    /// (it waits for a parent). An entry that names no transaction counts.
    pub holds: Vec<String>,
}

/// The posts of `txid` on `history`, oldest first.
#[must_use]
pub fn posts(history: &str, txid: &str) -> Vec<Post> {
    let Ok(history) = serde_json::from_str::<Value>(history) else {
        return Vec::new();
    };
    let Some(notes) = history.get("notes").and_then(Value::as_array) else {
        return Vec::new();
    };
    let what = |note: &Value| note.get("what").and_then(Value::as_str).map(str::to_string);
    let mut before = None;
    let mut posts = Vec::new();
    for note in notes {
        let kind = what(note);
        // The library writes both of one post, the hint last.
        let again = kind.as_deref() == Some(super::IMMEDIATE_HINT)
            && before.as_deref() == Some(PROCESS_POST);
        if !again {
            posts.extend(post_of(note, txid));
        }
        before = kind;
    }
    if posts.is_empty() {
        let out = |note: &&Value| what(note).is_some_and(|w| BYTES_WERE_OUT.contains(&w.as_str()));
        posts.extend(notes.iter().filter(out).map(|note| Post {
            at: written_at(note),
            answers: Vec::new(),
            holds: Vec::new(),
        }));
    }
    posts
}

/// When `note` was written (unix seconds).
fn written_at(note: &Value) -> Option<i64> {
    let when = note.get("when")?.as_str()?;
    let read = chrono::DateTime::parse_from_rfc3339(when).ok()?;
    Some(read.timestamp())
}

/// The post that an `immediateBroadcastHint` records. The library wrote one only
/// where no broadcaster took the payment, with one `outcome` for them all, so a
/// broadcaster refused where the outcome is a refusal and the text says so of it, or
/// it is the only one there; whose word it was among several cannot be told, and
/// each of those is silent. A double spend or an orphan word is a word that the
/// payment is kept.
fn hinted(note: &Value) -> Post {
    let outcome = note.get("outcome").and_then(Value::as_str).unwrap_or("");
    let entries: Vec<&str> = note
        .get("words")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut post = Post {
        at: written_at(note),
        answers: Vec::new(),
        holds: Vec::new(),
    };
    for entry in &entries {
        let Some((name, said)) = entry.split_once(": ") else {
            continue;
        };
        let status = said.split(" [").next().unwrap_or(said);
        let one = json!({"txid": "", "status": status, "service_error": false});
        let definitive = serde_json::from_value::<PostTxResultForTxid>(one)
            .is_ok_and(|one| bsv_wallet_toolbox::storage::is_definitive_rejection(&one));
        let refused = outcome == "invalidTx" && (definitive || entries.len() == 1);
        let answer = match refused {
            true => Answer::Refused,
            false => Answer::Silent,
        };
        post.answers.push((name.to_string(), answer));
        if matches!(outcome, "doubleSpend" | "orphanMempool") {
            post.holds.push(name.to_string());
        }
    }
    post
}

/// The post `note` records, if it records one that handed the bytes over.
fn post_of(note: &Value, txid: &str) -> Option<Post> {
    let results = match note.get("what")?.as_str()? {
        PROCESS_POST if note.get("serviceError").is_some() => None,
        PROCESS_POST => note
            .get("words")
            .and_then(|words| serde_json::from_value::<Vec<PostBeefResult>>(words.clone()).ok()),
        SEND_WAITING => note.get("words").and_then(offered),
        super::IMMEDIATE_HINT => return Some(hinted(note)),
        _ => return None,
    };
    let at = written_at(note);
    // A post that failed, or a note that does not read: nobody answered.
    let Some(results) = results else {
        return Some(Post {
            at,
            answers: Vec::new(),
            holds: Vec::new(),
        });
    };
    let handed: Vec<&PostBeefResult> = results.iter().filter(|r| !r.sent_nothing()).collect();
    if handed.is_empty() && !results.is_empty() {
        // Every broadcaster was left alone: the bytes went nowhere.
        return None;
    }
    let holds = handed
        .iter()
        .filter(|result| says_it_holds(result, txid))
        .map(|result| result.name.clone())
        .collect();
    let answers = handed
        .into_iter()
        .map(|result| (result.name.clone(), answer(result, txid)))
        .collect();
    Some(Post { at, answers, holds })
}

/// Whether `result` reads as a word that its broadcaster keeps `txid`
/// ([`Post::holds`]).
fn says_it_holds(result: &PostBeefResult, txid: &str) -> bool {
    result.txid_results.iter().any(|one| {
        (one.double_spend || one.orphan_mempool)
            && (one.txid.is_empty() || one.txid.eq_ignore_ascii_case(txid))
    })
}

/// A later offer's `words` as the library's own results; `None` when they do
/// not read, or when the post failed (an entry that names no `provider`).
/// Each of a provider's `txids` keeps the `txid` it names, and none (the
/// empty text) where it names none: it may be about an ancestor.
fn offered(words: &Value) -> Option<Vec<PostBeefResult>> {
    let entries = words.as_array()?;
    let text = |of: &Value, key: &str| of.get(key).and_then(Value::as_str).map(str::to_string);
    let flag = |of: &Value, key: &str| of.get(key).and_then(Value::as_bool).unwrap_or(false);
    let mut results = Vec::with_capacity(entries.len());
    for entry in entries {
        let name = text(entry, "provider")?;
        let about: Vec<Value> = entry
            .get("txids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|one| {
                json!({
                    "txid": text(one, "txid").unwrap_or_default(),
                    "status": text(one, "status").unwrap_or_default(),
                    "double_spend": flag(one, "doubleSpend"),
                    "orphan_mempool": flag(one, "orphanMempool"),
                    "service_error": flag(one, "serviceError"),
                })
            })
            .collect();
        let result = json!({
            "name": name,
            "status": text(entry, "status").unwrap_or_default(),
            "txid_results": about,
        });
        results.push(serde_json::from_value(result).ok()?);
    }
    Some(results)
}

/// What `result`'s broadcaster answered about `txid`.
fn answer(result: &PostBeefResult, txid: &str) -> Answer {
    if result.txid_results.is_empty() {
        return if result.is_success() {
            Answer::Took
        } else {
            Answer::Silent
        };
    }
    let mine: Vec<&PostTxResultForTxid> = result
        .txid_results
        .iter()
        .filter(|one| one.txid.eq_ignore_ascii_case(txid))
        .collect();
    if mine.iter().any(|one| one.is_success()) {
        Answer::Took
    } else if !mine.is_empty()
        && mine
            .iter()
            .all(|one| bsv_wallet_toolbox::storage::is_definitive_rejection(one))
    {
        Answer::Refused
    } else {
        Answer::Silent
    }
}

/// Whether every broadcaster that received `txid`'s bytes at its last post
/// answered a definitive refusal, by the notes alone: asked only of a payment
/// with no post record of the library's
/// ([`may_hold_now`](crate::refusal_hold::release::may_hold_now)). False for a
/// post nobody answered, for one with a fault or a silence beside a refusal,
/// for one a broadcaster said it keeps ([`Post::holds`]: a double spend reads
/// as refused among the answers), and when the history records no post.
#[must_use]
pub fn every_broadcaster_refused(history: &str, txid: &str) -> bool {
    posts(history, txid).last().is_some_and(|post| {
        !post.answers.is_empty()
            && post.holds.is_empty()
            && post
                .answers
                .iter()
                .all(|(_, answer)| *answer == Answer::Refused)
    })
}

/// A broadcaster whose last answer about the payment is silence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unanswered {
    /// Its name as the library's notes give it ([`NOBODY`] where no note
    /// names one).
    pub broadcaster: String,
    /// The first post of the run of posts it has not answered since (unix
    /// seconds): the unanswered post.
    pub since: Option<i64>,
    /// The last post of that run: the latest offer it left unanswered.
    pub asked_again: Option<i64>,
}

impl Unanswered {
    /// Whether an offer made at least `age` seconds after the unanswered
    /// post went unanswered too. Never without both times.
    #[must_use]
    pub fn asked_again_after(&self, age: u64) -> bool {
        let age = i64::try_from(age).unwrap_or(i64::MAX);
        matches!(
            (self.since, self.asked_again),
            (Some(since), Some(again)) if again.saturating_sub(since) >= age
        )
    }
}

/// The broadcasters that received `txid`'s bytes and whose last answer is
/// silence, each with the run of posts it has been silent for. A post nobody
/// answered counts as silence from every broadcaster the history names.
#[must_use]
pub fn unanswered(history: &str, txid: &str) -> Vec<Unanswered> {
    silences(&posts(history, txid))
}

/// [`unanswered`] for a live payment held since `opened_at` (unix seconds):
/// it fails closed. A hold opens after a post, so a history that does not
/// read, or that records no post made by then, has lost what was answered:
/// that post reads as one nobody answered, made when the hold opened. Like
/// any other silence it ends by an offer made an age threshold later
/// ([`Unanswered::asked_again_after`]), whatever that offer was answered.
#[must_use]
pub fn unanswered_since_held(history: &str, txid: &str, opened_at: i64) -> Vec<Unanswered> {
    let mut posts = posts(history, txid);
    // A post whose note carries no time is on record all the same.
    let lost = posts
        .iter()
        .all(|post| post.at.is_some_and(|at| at > opened_at));
    if !lost {
        return silences(&posts);
    }
    let asked_again = posts.last().map_or(Some(opened_at), |post| post.at);
    let unrecorded = Post {
        at: Some(opened_at),
        answers: Vec::new(),
        holds: Vec::new(),
    };
    posts.insert(0, unrecorded);
    let mut silent = silences(&posts);
    if silent.is_empty() {
        // Every broadcaster a later offer names refused it; who received the
        // unrecorded post is not known.
        silent.push(Unanswered {
            broadcaster: NOBODY.to_string(),
            since: Some(opened_at),
            asked_again,
        });
    }
    silent
}

/// Every broadcaster `posts` name, in the order they are first named.
#[must_use]
pub fn named(posts: &[Post]) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for (name, _) in posts.iter().flat_map(|post| &post.answers) {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    names
}

/// How long `name` has been silent over `posts` (oldest first) as a release
/// counts it: from the latest moment the payment's bytes may have reached it,
/// to the last offer it left unanswered. That moment is the first silence
/// after its last refusal, or, where one is later, the last post nobody
/// reported or the last answer by which it said that it keeps the payment:
/// no silence from before either counts. `None` when its last answer on the
/// notes is a refusal or a take, or they never name it.
#[must_use]
pub fn silence_of(posts: &[Post], name: &str) -> Option<Unanswered> {
    let mut run: Option<Unanswered> = None;
    for post in posts.iter().rev() {
        let holds = post.holds.iter().any(|one| one == name);
        let restarts = post.answers.is_empty() || holds;
        if !restarts {
            match post.answers.iter().find(|(one, _)| one == name) {
                None => continue,
                Some((_, Answer::Silent)) => {}
                Some((_, Answer::Refused | Answer::Took)) => break,
            }
        }
        let asked_again = run.map_or(post.at, |run| run.asked_again);
        run = Some(Unanswered {
            broadcaster: name.to_string(),
            since: post.at,
            asked_again,
        });
        if restarts {
            break;
        }
    }
    run
}

/// The silences over `posts` (oldest first), one for each broadcaster whose
/// last answer is silence.
fn silences(posts: &[Post]) -> Vec<Unanswered> {
    let mut names = named(posts);
    if names.is_empty() && !posts.is_empty() {
        names.push(NOBODY);
    }
    names
        .into_iter()
        .filter_map(|name| {
            // This broadcaster's answers, newest first.
            let mut mine = posts.iter().rev().filter_map(|post| {
                if post.answers.is_empty() {
                    return Some((post.at, Answer::Silent));
                }
                let found = post.answers.iter().find(|(n, _)| n == name);
                found.map(|(_, answer)| (post.at, *answer))
            });
            let (asked_again, Answer::Silent) = mine.next()? else {
                return None;
            };
            let since = mine
                .take_while(|(_, answer)| *answer == Answer::Silent)
                .last()
                .map_or(asked_again, |(at, _)| at);
            Some(Unanswered {
                broadcaster: name.to_string(),
                since,
                asked_again,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11aa11";
    const OTHER: &str = "bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22bb22";

    /// One broadcaster's result as the library builds and serializes it.
    fn result(name: &str, about: &[(&str, &str, bool)]) -> PostBeefResult {
        let status = if about.iter().any(|(_, status, _)| *status == "success") {
            "success"
        } else {
            "error"
        };
        let txid_results: Vec<Value> = about
            .iter()
            .map(|(txid, status, fault)| {
                json!({"txid": txid, "status": status, "service_error": fault})
            })
            .collect();
        serde_json::from_value(json!({
            "name": name, "status": status, "txid_results": txid_results,
        }))
        .unwrap()
    }

    fn refused(name: &str) -> PostBeefResult {
        result(name, &[(T, "465", false)])
    }

    fn faulted(name: &str) -> PostBeefResult {
        result(name, &[(T, "error", true)])
    }

    /// A `processActionPost` note at `minute`, as the library writes it.
    fn process_post(minute: u32, words: &[PostBeefResult]) -> Value {
        json!({"what": PROCESS_POST, "when": when(minute), "words": words})
    }

    fn when(minute: u32) -> String {
        format!("2026-12-25T10:{minute:02}:00+00:00")
    }

    fn at(minute: u32) -> Option<i64> {
        let read = chrono::DateTime::parse_from_rfc3339(&when(minute));
        read.ok().map(|at| at.timestamp())
    }

    /// A `sendWaitingHint` note at `minute` whose entries name the payment.
    fn offer_naming(minute: u32, words: &[(&str, &str, bool)]) -> Value {
        let mut note = offer(minute, words);
        for word in note["words"].as_array_mut().unwrap() {
            word["txids"][0]["txid"] = json!(T);
        }
        note
    }

    /// A `sendWaitingHint` note at `minute`: the library's second form, whose
    /// entries name no transaction.
    fn offer(minute: u32, words: &[(&str, &str, bool)]) -> Value {
        let words: Vec<Value> = words
            .iter()
            .map(|(provider, status, fault)| {
                json!({"provider": provider, "status": "error", "error": null,
                    "txids": [{"status": status, "data": null, "serviceError": fault,
                        "orphanMempool": false, "doubleSpend": false, "competingTxs": null}]})
            })
            .collect();
        json!({"what": SEND_WAITING, "when": when(minute), "attempts": 2, "words": words,
            "nextReaskMinutes": 2})
    }

    fn history(notes: &[Value]) -> String {
        json!({ "notes": notes }).to_string()
    }

    #[test]
    fn each_broadcasters_answer_is_read_for_the_payment_alone() {
        let words = [
            refused("arcade"),
            faulted("bitails"),
            result("woc", &[(OTHER, "465", false)]),
            result("taal", &[(T, "success", false)]),
            result("orphan", &[(T, "error", false)]),
        ];
        let read = posts(&history(&[process_post(0, &words)]), T);
        assert_eq!(
            read,
            vec![Post {
                at: at(0),
                answers: vec![
                    ("arcade".into(), Answer::Refused),
                    ("bitails".into(), Answer::Silent),
                    ("woc".into(), Answer::Silent),
                    ("taal".into(), Answer::Took),
                    ("orphan".into(), Answer::Silent),
                ],
                holds: Vec::new(),
            }]
        );
    }

    #[test]
    fn a_post_is_refused_by_all_only_when_each_broadcaster_refused() {
        let all = history(&[process_post(0, &[refused("arcade"), refused("bitails")])]);
        assert!(every_broadcaster_refused(&all, T));
        for beside in [
            faulted("bitails"),
            result("bitails", &[(OTHER, "465", false)]),
            result("bitails", &[(T, "success", false)]),
        ] {
            let mixed = history(&[process_post(0, &[refused("arcade"), beside])]);
            assert!(!every_broadcaster_refused(&mixed, T), "{mixed}");
        }
        // A double spend is a refusal by its status, and the broadcaster
        // keeps the payment contending.
        let mut contends = refused("arcade");
        contends.txid_results[0].double_spend = true;
        let kept = history(&[process_post(0, &[contends])]);
        assert_eq!(posts(&kept, T)[0].answers[0].1, Answer::Refused);
        assert!(!every_broadcaster_refused(&kept, T));
        // No record of a post, a post that failed, a note that does not read.
        assert!(!every_broadcaster_refused("{}", T));
        assert!(!every_broadcaster_refused("not json", T));
        let failed = json!({"what": PROCESS_POST, "when": when(0), "words": [],
            "serviceError": "timed out"});
        assert!(!every_broadcaster_refused(&history(&[failed]), T));
        let unread = json!({"what": PROCESS_POST, "when": when(0), "words": "garbled"});
        assert!(!every_broadcaster_refused(&history(&[unread]), T));
        // The last post decides: an earlier clean refusal does not stand
        // for a later offer one broadcaster left unanswered.
        let later = history(&[
            process_post(0, &[refused("arcade"), refused("bitails")]),
            offer_naming(5, &[("arcade", "465", false), ("bitails", "error", true)]),
        ]);
        assert!(!every_broadcaster_refused(&later, T));
    }

    #[test]
    fn a_broadcaster_left_alone_received_nothing() {
        let alone: PostBeefResult =
            serde_json::from_value(json!({"name": "bitails", "status": "nothingSent"})).unwrap();
        let read = posts(
            &history(&[process_post(0, &[refused("arcade"), alone.clone()])]),
            T,
        );
        assert_eq!(read[0].answers, vec![("arcade".into(), Answer::Refused)]);
        assert!(posts(&history(&[process_post(0, &[alone])]), T).is_empty());
    }

    #[test]
    fn silence_runs_from_the_first_unanswered_post_to_the_last_offer() {
        // One refused and one faulted, and nothing offered since.
        let once = history(&[process_post(0, &[refused("arcade"), faulted("bitails")])]);
        let silent = unanswered(&once, T);
        assert_eq!(
            silent,
            vec![Unanswered {
                broadcaster: "bitails".into(),
                since: at(0),
                asked_again: at(0),
            }]
        );
        assert!(!silent[0].asked_again_after(600));

        // Offered again nine minutes on, then eleven: only the second is an
        // offer one age threshold after the unanswered post.
        for (minute, enough) in [(9, false), (11, true)] {
            let again = history(&[
                process_post(0, &[refused("arcade"), faulted("bitails")]),
                offer_naming(
                    minute,
                    &[("arcade", "465", false), ("bitails", "error", true)],
                ),
            ]);
            let silent = unanswered(&again, T);
            assert_eq!(silent.len(), 1, "{again}");
            assert_eq!(
                (silent[0].since, silent[0].asked_again),
                (at(0), at(minute))
            );
            assert_eq!(silent[0].asked_again_after(600), enough, "minute {minute}");
        }
    }

    #[test]
    fn an_answer_ends_the_silence_and_a_new_silence_starts_its_own_run() {
        // Bitails answered a refusal at the later offer: nobody is silent.
        let answered = history(&[
            process_post(0, &[refused("arcade"), faulted("bitails")]),
            offer_naming(11, &[("arcade", "465", false), ("bitails", "465", false)]),
        ]);
        assert!(unanswered(&answered, T).is_empty());
        assert!(every_broadcaster_refused(&answered, T));

        // Arcade, which refused at first, is silent at the later offer: its
        // run starts there, however long bitails has been silent.
        let fresh = history(&[
            process_post(0, &[refused("arcade"), faulted("bitails")]),
            offer(11, &[("arcade", "error", true), ("bitails", "error", true)]),
        ]);
        let silent = unanswered(&fresh, T);
        assert_eq!(silent.len(), 2);
        assert_eq!(silent[0].broadcaster, "arcade");
        assert_eq!((silent[0].since, silent[0].asked_again), (at(11), at(11)));
        assert!(!silent[0].asked_again_after(600));
        assert!(silent[1].asked_again_after(600));
    }

    #[test]
    fn a_post_nobody_answered_is_silence_from_every_broadcaster() {
        let failed = |minute: u32| {
            json!({"what": PROCESS_POST, "when": when(minute), "words": [],
                "serviceError": "timed out"})
        };
        // No broadcaster is named anywhere: the silence is kept under one name.
        let silent = unanswered(&history(&[failed(0)]), T);
        assert_eq!(silent.len(), 1);
        assert_eq!(silent[0].broadcaster, NOBODY);
        assert!(!silent[0].asked_again_after(600));

        // A later offer whose post failed too (the second form's one error).
        let again = json!({"what": SEND_WAITING, "when": when(12),
            "words": [{"error": "connection reset"}]});
        let silent = unanswered(&history(&[failed(0), again]), T);
        assert_eq!((silent[0].since, silent[0].asked_again), (at(0), at(12)));
        assert!(silent[0].asked_again_after(600));

        // Named later: bitails was silent at the failed post too.
        let named = history(&[
            failed(0),
            offer_naming(12, &[("arcade", "465", false), ("bitails", "error", true)]),
        ]);
        let silent = unanswered(&named, T);
        assert_eq!(silent.len(), 1);
        assert_eq!(silent[0].broadcaster, "bitails");
        assert_eq!((silent[0].since, silent[0].asked_again), (at(0), at(12)));
    }

    #[test]
    fn a_later_offers_entry_that_names_no_transaction_is_silence() {
        // An ancestor's refusal reads as every entry of the form does: with
        // no txid. Bitails is as silent as it was, and arcade's later word
        // is not known to be about the payment either.
        let refusals = [("arcade", "465", false), ("bitails", "465", false)];
        let first = process_post(0, &[refused("arcade"), faulted("bitails")]);
        let once = history(&[first.clone(), offer(9, &refusals)]);
        assert!(!every_broadcaster_refused(&once, T));
        let silent = unanswered(&once, T);
        assert_eq!(silent.len(), 2, "{silent:?}");
        assert_eq!((silent[1].since, silent[1].asked_again), (at(0), at(9)));
        assert!(silent.iter().all(|s| !s.asked_again_after(600)));
        // It counts as an offer that went unanswered.
        let later = history(&[first, offer(9, &refusals), offer(20, &refusals)]);
        let silent = unanswered(&later, T);
        assert!(silent.iter().all(|s| s.asked_again_after(600)));
        // An entry that names another transaction says no more.
        let mut other = offer_naming(9, &[("bitails", "465", false)]);
        other["words"][0]["txids"][0]["txid"] = json!(OTHER);
        let read = posts(&history(&[other]), T);
        assert_eq!(read[0].answers, vec![("bitails".into(), Answer::Silent)]);
    }

    #[test]
    fn a_held_payment_with_no_post_on_record_is_unanswered_since_the_hold_opened() {
        let opened = at(10).unwrap();
        let renamed = json!({"what": "aLaterName", "when": when(9), "words": []});
        for lost in [
            String::new(),
            "not json".into(),
            "{}".into(),
            history(&[renamed]),
        ] {
            let silent = unanswered_since_held(&lost, T, opened);
            let nobody = Unanswered {
                broadcaster: NOBODY.into(),
                since: at(10),
                asked_again: at(10),
            };
            assert_eq!(silent, vec![nobody], "{lost}");
        }
        // The first post gone and a later offer on record, unanswered or
        // refused: it counts from the hold's opening, one age on.
        for (status, fault) in [("error", true), ("465", false)] {
            for (minute, enough) in [(19, false), (20, true)] {
                let offered = history(&[offer_naming(minute, &[("bitails", status, fault)])]);
                let silent = unanswered_since_held(&offered, T, opened);
                assert_eq!(silent.len(), 1, "{offered}");
                assert_eq!(
                    (silent[0].since, silent[0].asked_again),
                    (at(10), at(minute))
                );
                assert_eq!(silent[0].asked_again_after(600), enough, "{offered}");
            }
        }
        // A post made before the hold is the record, and is read as it is.
        let refused_all = history(&[process_post(9, &[refused("arcade")])]);
        assert!(unanswered_since_held(&refused_all, T, opened).is_empty());
        let mut timeless = process_post(9, &[faulted("bitails")]);
        timeless.as_object_mut().unwrap().remove("when");
        let silent = unanswered_since_held(&history(&[timeless]), T, opened);
        assert_eq!((silent.len(), silent[0].since), (1, None));
    }

    #[test]
    fn a_note_without_a_time_never_passes_the_age() {
        let mut note = process_post(0, &[faulted("bitails")]);
        note.as_object_mut().unwrap().remove("when");
        let again = offer(30, &[("bitails", "error", true)]);
        let silent = unanswered(&history(&[note, again]), T);
        assert_eq!((silent[0].since, silent[0].asked_again), (None, at(30)));
        assert!(!silent[0].asked_again_after(600));
    }

    #[test]
    fn other_notes_record_no_post() {
        let notes = [
            json!({"what": "doorPost", "user": 1, "instance": "arcade", "word": "465"}),
            json!({"what": "aLaterName", "when": when(0)}),
        ];
        assert!(posts(&history(&notes), T).is_empty());
        assert!(unanswered(&history(&notes), T).is_empty());
    }

    /// An `immediateBroadcastHint` at minute 0, as the releases 0.13.1 to 0.13.10
    /// of the library wrote it.
    fn hint(outcome: &str, words: Value) -> Value {
        json!({"what": "immediateBroadcastHint", "when": when(0), "outcome": outcome,
            "attempts": 1, "words": words, "nextReaskMinutes": 2})
    }

    /// The first post of an earlier release, which left no other note of it.
    #[test]
    fn the_hint_of_an_earlier_release_is_the_post_it_tells_of() {
        let one = |outcome: &str, words: Value| {
            let read = posts(&history(&[hint(outcome, words)]), T);
            assert_eq!(read.len(), 1, "{outcome}");
            assert_eq!(read[0].at, at(0), "{outcome}");
            read.into_iter().next().unwrap()
        };
        let named = |name: &str, answer| (name.to_string(), answer);

        let silent = one("serviceError", json!(["ArcadeV2: error [timed out]"]));
        assert_eq!(silent.answers, [named("ArcadeV2", Answer::Silent)]);
        // The post itself failed, in either form the library wrote.
        assert!(one("serviceError", json!([])).answers.is_empty());
        let failed = one("serviceError", json!([{"error": "connection reset"}]));
        assert!(failed.answers.is_empty());

        // One broadcaster was asked, and refused; or each text says so of its own.
        let refused = one(
            "invalidTx",
            json!(["ArcadeV2: error [REJECTED: fee too low]"]),
        );
        assert_eq!(refused.answers, [named("ArcadeV2", Answer::Refused)]);
        assert!(refused.holds.is_empty());
        let each = one(
            "invalidTx",
            json!(["TAAL: 465 [fee]", "ArcadeV2: error [timed out]"]),
        );
        let expected = [
            named("TAAL", Answer::Refused),
            named("ArcadeV2", Answer::Silent),
        ];
        assert_eq!(each.answers, expected);
        // Which of two refused is not written: neither is known to have.
        let two = one(
            "invalidTx",
            json!(["TAAL: error [fee]", "ArcadeV2: error [timed out]"]),
        );
        assert!(two
            .answers
            .iter()
            .all(|(_, answer)| *answer == Answer::Silent));

        for keeps in ["doubleSpend", "orphanMempool"] {
            let kept = one(keeps, json!(["ArcadeV2: error [x]"]));
            assert_eq!(kept.answers, [named("ArcadeV2", Answer::Silent)], "{keeps}");
            assert_eq!(kept.holds, ["ArcadeV2"], "{keeps}");
        }
    }

    /// Beside the note that holds the whole post, the hint is that post again, and
    /// changes nothing that is read; after a later offer it is one of its own.
    #[test]
    fn a_hint_beside_the_whole_post_is_that_post_and_no_other() {
        let whole = process_post(0, &[refused("arcade"), refused("bitails")]);
        let hinted = hint(
            "invalidTx",
            json!(["arcade: error [x]", "bitails: error [y]"]),
        );
        let both = history(&[whole.clone(), hinted.clone()]);
        assert_eq!(
            posts(&both, T),
            posts(&history(std::slice::from_ref(&whole)), T)
        );
        assert!(every_broadcaster_refused(&both, T));
        let offer = offer_naming(5, &[("arcade", "465", false)]);
        assert_eq!(posts(&history(&[whole, offer, hinted]), T).len(), 3);
    }

    /// The notes that say the bytes were out, and nothing of an answer, are posts
    /// nobody answered; beside a post's own note they say nothing new.
    #[test]
    fn a_note_that_the_bytes_were_out_is_a_post_where_there_is_no_other() {
        for what in BYTES_WERE_OUT {
            let note = json!({"what": what, "when": when(0)});
            let read = posts(&history(std::slice::from_ref(&note)), T);
            assert_eq!((read.len(), read[0].at), (1, at(0)), "{what}");
            assert!(read[0].answers.is_empty(), "{what}");
            let whole = process_post(0, &[refused("arcade")]);
            assert!(every_broadcaster_refused(&history(&[whole, note]), T));
        }
    }
}
