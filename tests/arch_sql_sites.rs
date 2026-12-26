//! The lists of the tracker's stored words in the shipped SQL (rule A2, #73).
//! A word missing from a list misreads a coin in silence. Which files may
//! write a coin table is `tests/coin_table_writers.rs`.

mod arch_support;

/// The tracker's word for bytes handed to a broadcaster that has not
/// answered. It stands beside `built` in every list of the stored words:
/// no row of this host reads it until the host feeds a hand-over, and a
/// list without it would read such a row in silence.
const HANDED: &str = "handed";

/// `(file, the list as written, why)`: a list of the stored words that
/// names `built` and not [`HANDED`], each with its reason. Empty today.
const BUILT_WITHOUT_HANDED: &[(&str, &str, &str)] = &[];

/// The labels the host writes for the tracker's words: `WORD_LABELS` as
/// `src/tracker_host.rs` declares it, the one list `word_label` is held to.
fn word_labels() -> Vec<String> {
    let text = std::fs::read_to_string(arch_support::root().join("src/tracker_host.rs"))
        .expect("the tracker host");
    let start = text
        .find("pub const WORD_LABELS")
        .expect("WORD_LABELS is declared in the tracker host");
    let body = &text[start..];
    let body = &body[body.find('=').expect("its value")..body.find("];").expect("its end")];
    body.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// The quoted words of each `word IN (` or `word NOT IN (` list in `strings`
/// (a line's string literals), as written.
fn word_lists(strings: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for opening in ["word IN (", "word NOT IN ("] {
        for (at, _) in strings.match_indices(opening) {
            let rest = &strings[at + opening.len()..];
            let list = rest.find(')').map_or(rest, |end| &rest[..end]);
            let words = list
                .split('\'')
                .skip(1)
                .step_by(2)
                .map(str::to_string)
                .collect();
            out.push((format!("{opening}{list})"), words));
        }
    }
    out
}

/// Every list of the tracker's stored words in the shipped code names only
/// the tracker's labels ([`word_labels`], and [`HANDED`]), on one line, and
/// a list that names `built` names `handed` too, unless
/// [`BUILT_WITHOUT_HANDED`] gives its reason.
#[test]
fn every_list_of_the_stored_words_holds_to_the_trackers_labels() {
    let labels = word_labels();
    assert!(labels.iter().any(|l| l == "built"), "{labels:?}");
    let faults = std::cell::RefCell::new(Vec::new());
    let found = arch_support::hits(|line| {
        let lists = word_lists(&line.strings());
        for (list, words) in &lists {
            let at = format!("{}:{}: {list}", line.source.file, line.number);
            let mut faults = faults.borrow_mut();
            if !list.ends_with("')") {
                faults.push(format!(
                    "{at}: a list of the stored words is read on one line"
                ));
            }
            for word in words {
                if word != HANDED && !labels.contains(word) {
                    faults.push(format!("{at}: `{word}` is no label of the tracker's words"));
                }
            }
            let built = words.iter().any(|w| w == "built");
            let handed = words.iter().any(|w| w == HANDED);
            let excused = BUILT_WITHOUT_HANDED
                .iter()
                .any(|(file, written, _)| *file == line.source.file && written == list);
            if built && !handed && !excused {
                faults.push(format!("{at}: names `built` and not `{HANDED}`"));
            }
        }
        lists.len()
    });
    let seen = found.len();
    let faults = faults.into_inner();
    assert!(seen > 0, "no list of the stored words was found");
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The scanner reads a list as written: a word outside the labels, a list
/// naming `built` without `handed`, and a list that does not close on its
/// line are each told apart from a list that holds.
#[test]
fn the_word_list_scanner_reads_each_list_as_written() {
    let lists = word_lists("WHERE s.word IN ('unknown', 'built') OR word NOT IN ('mined')");
    assert_eq!(
        lists,
        vec![
            (
                "word IN ('unknown', 'built')".to_string(),
                vec!["unknown".to_string(), "built".to_string()]
            ),
            (
                "word NOT IN ('mined')".to_string(),
                vec!["mined".to_string()]
            ),
        ]
    );
    let open = word_lists("WHERE word IN ('unknown', ");
    assert_eq!(open[0].0, "word IN ('unknown', )");
    assert!(!open[0].0.ends_with("')"));
    let labels = word_labels();
    for label in ["unknown", "built", "mined", "abandoned"] {
        assert!(labels.iter().any(|l| l == label), "{label}: {labels:?}");
    }
}
