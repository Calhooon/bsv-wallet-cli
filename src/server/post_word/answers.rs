//! What each broadcaster answered to each post of a payment of ours, read
//! from the notes the wallet library writes on the payment's request
//! history. Nothing is stored here and nothing is asked: the record is the
//! library's, and this is its one reader in this wallet.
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
//! A broadcaster's answer is one of three ([`Answer`]). A definitive refusal
//! of a service the library's own record of the posts (`posts`, beside the
//! notes) holds a word of is read as one only where that word says it keeps
//! nothing (`keepsNothing`); a service the record does not name is read by its
//! notes alone. A fault, a timeout, a word about another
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

/// The name a post nobody answered is kept under when no note names a
/// broadcaster at all.
pub const NOBODY: &str = "no broadcaster";

/// What one broadcaster answered to one post of the payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// It took the payment.
    Took,
    /// It refused the payment by a definitive word (the library's
    /// `is_definitive_rejection`) and keeps nothing (the library's record).
    Refused,
    /// The bytes went to it and no answer on record says it let them go.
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
}

/// The posts of `txid` on `history`, oldest first.
#[must_use]
pub fn posts(history: &str, txid: &str) -> Vec<Post> {
    let Ok(history) = serde_json::from_str::<Value>(history) else {
        return Vec::new();
    };
    let notes = history.get("notes").and_then(Value::as_array);
    let mut posts: Vec<Post> = notes
        .into_iter()
        .flatten()
        .filter_map(|note| post_of(note, txid))
        .collect();
    // A history from before the record is read by its notes alone.
    if history["posts"].is_object() {
        heed_the_record(&mut posts, &history["posts"]);
    }
    posts
}

/// Whether `record`, what the library keeps of the posts, says that `name`
/// keeps nothing after the last of them. Not while a post has not reported,
/// nor where an earlier version wrote no such word, nor of a service whose
/// answer is no text (the library's own reading).
fn keeps_nothing(record: &Value, name: &str) -> bool {
    let word = &record["words"][name];
    record["dirty"] == false && word["answer"].is_string() && word["keepsNothing"] == true
}

/// A refusal of a service whose word on `record` does not say it keeps
/// nothing is [`Answer::Silent`]; one `record` holds no word of (only posts
/// from before the record went to it) is left as its notes read. The record
/// holds each service's last word alone, so the refusals right before that
/// word are read as it is; what stands before another answer is left as its
/// note reads.
fn heed_the_record(posts: &mut [Post], record: &Value) {
    let named = posts.iter().flat_map(|post| &post.answers);
    let names: std::collections::BTreeSet<String> = named.map(|(name, _)| name.clone()).collect();
    let has_a_word = |name: &str| record["words"].get(name).is_some();
    let may_hold = |name: &&String| has_a_word(name) && !keeps_nothing(record, name);
    for name in names.iter().filter(may_hold) {
        let answers = posts.iter_mut().rev().flat_map(|post| &mut post.answers);
        answers
            .filter(|(whose, _)| whose == name)
            .map(|(_, answer)| answer)
            .take_while(|answer| **answer == Answer::Refused)
            .for_each(|answer| *answer = Answer::Silent);
    }
}

/// The post `note` records, if it records one that handed the bytes over.
fn post_of(note: &Value, txid: &str) -> Option<Post> {
    let results = match note.get("what")?.as_str()? {
        PROCESS_POST if note.get("serviceError").is_some() => None,
        PROCESS_POST => note
            .get("words")
            .and_then(|words| serde_json::from_value::<Vec<PostBeefResult>>(words.clone()).ok()),
        SEND_WAITING => note.get("words").and_then(offered),
        _ => return None,
    };
    let at = note
        .get("when")
        .and_then(Value::as_str)
        .and_then(|when| chrono::DateTime::parse_from_rfc3339(when).ok())
        .map(|when| when.timestamp());
    // A post that failed, or a note that does not read: nobody answered.
    let Some(results) = results else {
        return Some(Post {
            at,
            answers: Vec::new(),
        });
    };
    let handed: Vec<&PostBeefResult> = results.iter().filter(|r| !r.sent_nothing()).collect();
    if handed.is_empty() && !results.is_empty() {
        // Every broadcaster was left alone: the bytes went nowhere.
        return None;
    }
    let answers = handed
        .into_iter()
        .map(|result| (result.name.clone(), answer(result, txid)))
        .collect();
    Some(Post { at, answers })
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
/// answered a definitive refusal and has a word on the library's record, and
/// every one on that record keeps nothing, one an earlier post alone went to
/// among them: the one state in which nobody holds a payment no broadcaster took. False for a post nobody
/// answered, for one with a fault or a silence beside a refusal, when the
/// history records no post, and where the library's record is absent or a post
/// on it has not reported.
#[must_use]
pub fn every_broadcaster_refused(history: &str, txid: &str) -> bool {
    let read = serde_json::from_str::<Value>(history).unwrap_or_default();
    let record = &read["posts"];
    let mut on_record = record["words"].as_object().into_iter().flatten();
    if record["dirty"] != false || !on_record.all(|(name, _)| keeps_nothing(record, name)) {
        return false;
    }
    posts(history, txid).last().is_some_and(|post| {
        !post.answers.is_empty()
            && post
                .answers
                .iter()
                .all(|(name, answer)| *answer == Answer::Refused && keeps_nothing(record, name))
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

/// The silences over `posts` (oldest first), one for each broadcaster whose
/// last answer is silence.
fn silences(posts: &[Post]) -> Vec<Unanswered> {
    let mut names: Vec<&str> = Vec::new();
    for (name, _) in posts.iter().flat_map(|post| &post.answers) {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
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

    /// The notes beside the library's record, every service keeping nothing.
    fn history(notes: &[Value]) -> String {
        let every = ["arcade", "bitails", "woc", "taal", "orphan"];
        recorded(notes, &every.map(|name| (name, "465", true)))
    }

    /// The notes beside the library's record of each service's last word:
    /// what it answered and whether it keeps nothing.
    fn recorded(notes: &[Value], words: &[(&str, &str, bool)]) -> String {
        let words: serde_json::Map<String, Value> = words
            .iter()
            .map(|(name, answer, nothing)| {
                let word = json!({"answer": answer, "keepsNothing": nothing});
                ((*name).to_string(), word)
            })
            .collect();
        json!({"notes": notes, "posts": {"dirty": false, "words": words}}).to_string()
    }

    /// The second half of the library's rule, from its own record: a
    /// definitive word ends nothing where the service may keep the payment.
    #[test]
    fn a_refusal_counts_only_where_the_record_says_the_service_keeps_nothing() {
        let both = [process_post(0, &[refused("arcade"), refused("taal")])];
        let nothing = ("arcade", "465", true);
        for (taal, all) in [
            (("taal", "465", true), true),
            (("taal", "469", false), false),
        ] {
            let read = recorded(&both, &[nothing, taal]);
            assert_eq!(every_broadcaster_refused(&read, T), all, "{read}");
            let answers = &posts(&read, T)[0].answers;
            assert_eq!(answers[0].1, Answer::Refused, "{read}");
            assert_eq!(answers[1].1 == Answer::Refused, all, "{read}");
        }
        // Not known of either.
        let neither = [("arcade", "469", false), ("taal", "469", false)];
        assert!(!every_broadcaster_refused(&recorded(&both, &neither), T));
        // A service only an earlier post went to may hold it still.
        let earlier = recorded(
            &both,
            &[nothing, ("taal", "465", true), ("woc", "503", false)],
        );
        assert!(!every_broadcaster_refused(&earlier, T));
        // A post that left and has not reported.
        let out = recorded(&both, &[nothing, ("taal", "465", true)]);
        assert!(!every_broadcaster_refused(&out.replace("false", "true"), T));
    }

    /// A record of an earlier version: the notes and no `posts` (read as they
    /// stand: nobody is silent), or words with no `keepsNothing`, or with one
    /// beside no answer. Nobody is known to have let the payment go.
    #[test]
    fn a_record_that_does_not_say_who_keeps_nothing_ends_nothing() {
        let notes = [process_post(0, &[refused("arcade")])];
        let none = json!({"notes": notes}).to_string();
        assert!(!every_broadcaster_refused(&none, T), "{none}");
        assert_eq!(unanswered(&none, T), [], "{none}");
        for word in [
            json!({"answer": "465"}),
            json!({"answer": null, "keepsNothing": true}),
        ] {
            let record = json!({"dirty": false, "words": {"arcade": word}});
            assert!(!keeps_nothing(&record, "arcade"), "{record}");
            let old = json!({"notes": notes, "posts": record}).to_string();
            assert!(!every_broadcaster_refused(&old, T), "{old}");
            let silent = unanswered(&old, T);
            assert_eq!((silent.len(), silent[0].since), (1, at(0)), "{old}");
        }
    }

    /// A payment an earlier version posted to `taal`, posted again since the
    /// record began: a service the record holds no word of is read by its
    /// notes, and ends nothing at once where the last post went to it.
    #[test]
    fn a_service_the_record_does_not_name_is_read_by_its_notes() {
        let old = process_post(0, &[refused("taal"), refused("woc")]);
        let again = |names: &[&str]| {
            let words: Vec<_> = names.iter().map(|name| (*name, "465", false)).collect();
            [old.clone(), offer_naming(11, &words)]
        };
        let three = ["arcade", "woc", "bitails"];
        let nothing = three.map(|name| (name, "465", true));
        // Yes, as the library's own record says: clean, and every service on it
        // keeps nothing (it never names `taal`, which the last post left out).
        let mixed = recorded(&again(&three), &nothing);
        assert_eq!(unanswered(&mixed, T), [], "{mixed}");
        assert!(every_broadcaster_refused(&mixed, T), "{mixed}");
        // The last post went to `taal` too, and the record has no word of it.
        let beside = recorded(&again(&["arcade", "woc", "bitails", "taal"]), &nothing);
        assert_eq!(unanswered(&beside, T), [], "{beside}");
        assert!(!every_broadcaster_refused(&beside, T), "{beside}");
        // A record with no word at all.
        let empty = recorded(std::slice::from_ref(&old), &[]);
        assert_eq!(unanswered(&empty, T), [], "{empty}");
        assert!(!every_broadcaster_refused(&empty, T), "{empty}");
        // A word that does not keep nothing, and a post that has not reported:
        // `woc` alone is silent, from the first of its run.
        let kept = recorded(&again(&["woc"]), &[("woc", "465", false)]);
        let dirty = recorded(std::slice::from_ref(&old), &[("woc", "465", true)])
            .replace(r#""dirty":false"#, r#""dirty":true"#);
        for read in [kept, dirty] {
            let silent = unanswered(&read, T);
            assert_eq!(silent.len(), 1, "{read}");
            assert_eq!(silent[0].broadcaster, "woc", "{read}");
            assert_eq!(silent[0].since, at(0), "{read}");
            assert!(!every_broadcaster_refused(&read, T), "{read}");
        }
    }

    /// The same word again and again is one silence, from the first of them;
    /// a fault after a refusal that kept nothing starts at the fault.
    #[test]
    fn a_refusal_that_may_be_kept_is_silent_from_the_first_of_its_run() {
        let twice = |last: &str, fault| {
            [
                process_post(0, &[refused("arcade")]),
                offer_naming(11, &[("arcade", last, fault)]),
            ]
        };
        let kept = recorded(&twice("465", false), &[("arcade", "465", false)]);
        assert_eq!(unanswered(&kept, T)[0].since, at(0));
        let fault = recorded(&twice("error", true), &[("arcade", "serviceError", false)]);
        assert_eq!(unanswered(&fault, T)[0].since, at(11));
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
            json!({"what": "immediateBroadcastHint", "when": when(0), "outcome": "invalidTx"}),
            json!({"what": "doorPost", "user": 1, "instance": "arcade", "word": "465"}),
        ];
        assert!(posts(&history(&notes), T).is_empty());
        assert!(unanswered(&history(&notes), T).is_empty());
    }

    /// What is heard outside a post is on the library's own record
    /// (`heard`), and a pushed refusal leaves a note beside the posts. This
    /// reader reads the posts alone: whatever joined them since, the last
    /// post's answers are what they were.
    #[test]
    fn a_word_heard_outside_a_post_changes_no_posts_answer() {
        let word = |kind: &str| json!({"kind": kind, "at": when(9)});
        let hint = |double: bool| {
            json!({"what": "broadcasterRefusalHint", "when": when(9),
                "provider": "arcade", "doubleSpend": double})
        };
        let heard = [
            (
                json!({"last": word("seenByANode"), "lastTake": word("seenByANode")}),
                None,
            ),
            (json!({"last": word("refused")}), Some(hint(false))),
            (json!({"last": word("doubleSpend")}), Some(hint(true))),
            (json!({"last": word("unclear"), "moreCame": true}), None),
            (
                json!({"last": word("notHere"), "lastTake": word("taken")}),
                None,
            ),
        ];
        let answers = [
            [refused("ArcadeV2"), refused("Bitails")],
            [faulted("ArcadeV2"), refused("Bitails")],
        ];
        for words in answers {
            let post = process_post(0, &words);
            let alone = history(std::slice::from_ref(&post));
            for (service, note) in &heard {
                let notes: Vec<Value> = std::iter::once(post.clone()).chain(note.clone()).collect();
                let mut joined: Value = serde_json::from_str(&history(&notes)).unwrap();
                joined["heard"] = json!({"Arcade": service});
                let joined = joined.to_string();
                assert_eq!(posts(&joined, T), posts(&alone, T), "{joined}");
                assert_eq!(unanswered(&joined, T), unanswered(&alone, T), "{joined}");
                assert_eq!(
                    every_broadcaster_refused(&joined, T),
                    every_broadcaster_refused(&alone, T),
                    "{joined}"
                );
            }
        }
    }
}
