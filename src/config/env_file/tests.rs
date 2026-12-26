//! The file's lines as the loader counts them: which line a refusal names,
//! and what a file that is read whole gives.

use super::*;

fn read(text: &[u8]) -> Result<Vec<(String, String)>, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    std::fs::write(&path, text).unwrap();
    match EnvFile::read(&path) {
        Ok(file) => Ok(file.variables().collect()),
        Err(e) => {
            assert_eq!(e.path, path);
            Err(e.why())
        }
    }
}

fn line(text: &str) -> String {
    read(text.as_bytes()).unwrap_err()
}

#[test]
fn a_refusal_names_the_line_the_value_begins_on() {
    let at = |n: usize| format!("line {n} cannot be parsed");
    assert_eq!(line("a b"), at(1));
    assert_eq!(line("A=1\n\n  # it's a note\n \t\nB=x y\nC=z w\n"), at(5));
    assert_eq!(
        line("A='1\n2\n3'\nB=x y\n"),
        at(4),
        "after a value of three lines"
    );
    assert_eq!(line("A=1\r\nB=x y\r\n"), at(2));
    // To the end of the file, a comment and a blank line in it.
    assert_eq!(line("A=1\n# n\nB='x\n\n# m\ny\n"), at(3));
    assert_eq!(line("A='x\ny' z\n"), at(1));
    // A line longer than the loader's buffer is one line.
    let long = "x".repeat(100_000);
    assert_eq!(line(&format!("A={long}\nB={long}\nC=x y\n")), at(3));
    // Bytes that are no text, and a byte no variable can hold.
    assert_eq!(read(b"A=1\nB=\xff\nC=3\n").unwrap_err(), at(2));
    assert_eq!(line("A=1\nB=x\0y\nC=3\n"), at(2));
    assert_eq!(
        read(b"\xff\xfeA\0=\x001\0\n\0").unwrap_err(),
        at(1),
        "UTF-16"
    );
}

#[test]
fn a_quote_that_runs_over_a_setting_is_refused_where_it_opens() {
    let over = |from: usize, over: usize| {
        format!(
            "line {from} cannot be parsed: a quote opened there runs over line {over}, \
             which sets a variable"
        )
    };
    assert_eq!(line("A=1\nNOTE=John's\n\nB=2\nC=it's\n"), over(2, 4));
    assert_eq!(line("N=\"x\n  export B = '2'\ny\"\n"), over(1, 2));
    // A value of several lines that sets nothing is one value.
    let json = "{\n  \"a\": 1,\n  \"b\": \"c=d\"\n}";
    let key = "-----BEGIN-----\nab+/\nQk9=\nQg==\n-----END-----";
    let text = format!("T='{json}'\nK=\"{key}\"\nE='x\nB='\n");
    let pair = |n: &str, v: &str| (n.to_string(), v.to_string());
    assert_eq!(
        read(text.as_bytes()).unwrap(),
        [pair("T", json), pair("K", key), pair("E", "x\nB=")]
    );
}

#[test]
fn a_carriage_return_that_ends_no_line_is_refused_by_its_line() {
    let at = |n: usize| {
        format!(
            "line {n} cannot be parsed: it holds a line ending this wallet does not read, a \
             carriage return (CR) with no line feed (LF) after it"
        )
    };
    assert_eq!(line("NOTE=a\rB=2\n"), at(1), "in a value");
    assert_eq!(line("A=1\n# note\rB=2\n"), at(2), "in a comment");
    assert_eq!(line("# n\rA='x y'\rB=2\r"), at(1), "every line's end");
    assert_eq!(line("A=1\r\nB='x\ry'\r\n"), at(2), "in quotes");
    assert_eq!(line("A=1\r\r\nB=2\r\r\n"), at(1), "before a line's end");
    let pair = |n: &str, v: &str| (n.to_string(), v.to_string());
    assert_eq!(
        read(b"# n\r\nA=1\r\n\r\nB='x y'\r\n").unwrap(),
        [pair("A", "1"), pair("B", "x y")],
        "CRLF"
    );
}

#[test]
fn a_refusal_says_how_the_file_is_mended() {
    let said = |text: &str| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        std::fs::write(&path, text).unwrap();
        EnvFile::read(&path).err().unwrap().to_string()
    };
    let lines = "Save the file with LF or CRLF line endings";
    let quote = "in single quotes (NAME='a value')";
    let span = "A value meant to span lines is written on one line, `\\n` for each line's end, \
                inside double quotes";
    let held = |text: &str| [lines, quote, span].map(|words| said(text).contains(words));
    assert_eq!(held("A=1\rB=2\n"), [true, false, false]);
    assert_eq!(held("A=1 2\n"), [false, true, false]);
    assert_eq!(held("A='1\nB=2'\n"), [false, true, true]);
    // The way out it names is read as that value.
    let b = ("A".to_string(), "1\nB=2".to_string());
    assert_eq!(read(b"A=\"1\\nB=2\"\n").unwrap(), [b]);
}

#[test]
fn a_last_line_is_read_with_or_without_its_newline() {
    let one = [("A".to_string(), "1".to_string())];
    for text in [
        "A=1",
        "A=1\n",
        "A=1 ",
        "A=1 \n",
        "A=1\n  ",
        "A=1 # n",
        "\u{feff}A=1",
    ] {
        assert_eq!(read(text.as_bytes()).unwrap(), one, "{text:?}");
    }
    assert_eq!(read(b"").unwrap(), []);
}

/// The values the nearest file from `from` gives; `None` with no file.
fn nearest(from: &Path) -> Option<Vec<String>> {
    match EnvFile::nearest(from).unwrap() {
        Found::File(file) => Some(file.variables().map(|(_, v)| v).collect()),
        Found::None | Found::NotLookedAbove(_) => None,
    }
}

#[test]
fn the_nearest_file_is_the_one_read() {
    let dir = tempfile::tempdir().unwrap();
    let below = dir.path().join("a").join("b");
    std::fs::create_dir_all(&below).unwrap();
    assert_eq!(nearest(&below), None, "none to the top");
    std::fs::write(dir.path().join(NAME), "A=above").unwrap();
    // A directory of that name is no file, and the search goes on above it.
    std::fs::create_dir(dir.path().join("a").join(NAME)).unwrap();
    assert_eq!(nearest(&below).unwrap(), ["above"]);
    // Nor is a device, which a link to `/dev/null` is.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/dev/null", below.join(NAME)).unwrap();
        assert_eq!(nearest(&below).unwrap(), ["above"]);
        std::fs::remove_file(below.join(NAME)).unwrap();
    }
    std::fs::write(below.join(NAME), "A=own").unwrap();
    assert_eq!(nearest(&below).unwrap(), ["own"]);
    std::fs::write(below.join(NAME), "x y").unwrap();
    assert!(EnvFile::nearest(&below).is_err(), "never the one above it");
}

/// A named pipe is the file it stands for, opened once: a second open
/// would wait for a writer that does not come.
#[cfg(unix)]
#[test]
fn a_named_pipe_is_read_as_the_file_it_stands_for() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    let made = std::process::Command::new("mkfifo").arg(&path).status();
    assert!(made.unwrap().success());
    let writer = std::thread::spawn({
        let path = path.clone();
        move || std::fs::write(path, "A=1\nB='x y'\n").unwrap()
    });
    let below = dir.path().join("below");
    std::fs::create_dir(&below).unwrap();
    // Judged before the writer is waited for: skipped, it has no reader.
    assert_eq!(nearest(&below).unwrap(), ["1", "x y"]);
    writer.join().unwrap();
}

/// The file a process started on is not opened again: asked for by any of
/// its names, it gives the reading that was kept, and another file its own.
#[test]
fn the_file_a_process_started_on_is_opened_once() {
    let dir = tempfile::tempdir().unwrap();
    let (path, other) = (dir.path().join(NAME), dir.path().join("other"));
    std::fs::write(&path, "A=kept").unwrap();
    EnvFile::read(&path).unwrap().keep();
    // Written again in place: a second open would read this.
    for file in [&path, &other] {
        std::fs::write(file, "A=read").unwrap();
    }
    let value = |path: &Path| EnvFile::variables_at(path).unwrap()[0].1.clone();
    assert_eq!(value(&other), "read");
    assert!(EnvFile::variables_at(&dir.path().join("none")).is_err());
    #[cfg(unix)]
    {
        assert_eq!(value(&path), "kept");
        assert_eq!(value(&dir.path().join(".").join(NAME)), "kept");
    }
}

/// A directory that cannot be searched: the working directory's own is
/// refused, and one above it ends the search with nothing found.
#[test]
fn a_closed_directory_above_ends_the_search_and_the_own_one_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let closed = || io::Error::from(io::ErrorKind::PermissionDenied);
    let own = || Ok(dir.path().to_path_buf());
    let above = || Err((dir.path().join(".."), closed()));
    let Ok(Found::NotLookedAbove(said)) = EnvFile::search([own(), above(), own()].into_iter())
    else {
        panic!("the search ends above");
    };
    assert_eq!(said.dir, dir.path().join(".."));
    assert_eq!(
        said.to_string(),
        format!(
            "{} cannot be searched (permission denied): no `.env` was looked for in it or \
             above it, and none is nearer. The settings are the environment's alone.",
            said.dir.display()
        )
    );
    let refused = EnvFile::search([above(), own()].into_iter()).err().unwrap();
    assert_eq!(refused.path, dir.path().join("..").join(NAME));
    assert_eq!(
        refused.why(),
        "the working directory cannot be read (permission denied), so the wallet cannot tell \
         whether a `.env` was meant"
    );
    // The file that is nearer is the one read, the closed one never asked.
    std::fs::write(dir.path().join(NAME), "A=own").unwrap();
    let found = EnvFile::search([own(), above()].into_iter());
    assert!(matches!(found, Ok(Found::File(_))));
}

#[cfg(unix)]
#[test]
fn the_way_up_ends_at_the_top() {
    assert!(is_top(Path::new("/")).unwrap());
    assert!(!is_top(tempfile::tempdir().unwrap().path()).unwrap());
    assert!(is_top(Path::new("/no such directory")).is_err());
}

#[cfg(unix)]
#[test]
fn a_file_that_is_there_and_cannot_be_opened_is_refused_by_name() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(NAME);
    symlink(dir.path().join("gone"), &path).unwrap();
    let refused = |dir: &Path| EnvFile::nearest(dir).err().unwrap();
    assert_eq!(refused(dir.path()).path, path);
    assert_eq!(
        refused(dir.path()).why(),
        "it cannot be opened (entity not found)"
    );
    // From a directory below it too: by its own path.
    let below = dir.path().join("below");
    std::fs::create_dir(&below).unwrap();
    assert_eq!(refused(&below), refused(dir.path()));
    std::fs::remove_file(&path).unwrap();
    std::fs::write(&path, "A=1").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    // The superuser opens any file.
    if std::fs::read(&path).is_err() {
        assert_eq!(refused(dir.path()).path, path);
        assert_eq!(
            refused(dir.path()).why(),
            "it cannot be opened (permission denied)"
        );
    }
}
