//! The `.env` file, read whole before any of it is taken.
//!
//! A wallet never starts with less than it was given: a file that exists is
//! read to its end first ([`EnvFile::read`]), and one that cannot be read
//! whole is refused by its path and the line ([`EnvFileRefused`]), none of
//! its lines taken. A refusal never holds a line's text, which may be a
//! secret. The loader is `dotenvy`: what a line means is its word, and this
//! module adds the line's number, which the loader does not give, and two
//! refusals of its own, each where the loader reads a line as part of the
//! one before it: a quoted value that runs over a line which sets a variable
//! (a quote left open and closed by a later one's), and a carriage return
//! with no line feed after it, which ends no line for the loader.

use std::cell::Cell;
use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

/// The file's name, looked for in the working directory and then in each
/// directory above it.
const NAME: &str = ".env";

/// A `.env` that was read whole.
pub struct EnvFile {
    text: Vec<u8>,
}

/// A `.env` that exists and was not read whole: nothing of it was taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvFileRefused {
    /// The file.
    pub path: PathBuf,
    why: Why,
}

/// Why a file was not read whole. Lines count from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Why {
    /// It was not opened, or a read of it failed.
    NotOpened(io::ErrorKind),
    /// The working directory, or one above it, cannot be read, so whether a
    /// file is there is not known.
    NotSeen(io::ErrorKind),
    /// The first line the loader cannot parse.
    Line(usize),
    /// The first line that holds a carriage return with no line feed after
    /// it.
    LoneReturn(usize),
    /// A quote opened on `from` is still open on `over`, which sets a
    /// variable.
    Quote { from: usize, over: usize },
}

impl EnvFileRefused {
    /// Why, in words that hold nothing of the file's text.
    #[must_use]
    pub fn why(&self) -> String {
        match &self.why {
            Why::NotOpened(kind) => format!("it cannot be opened ({kind})"),
            Why::NotSeen(kind) => format!(
                "the working directory cannot be read ({kind}), so the wallet cannot tell \
                 whether a `.env` was meant"
            ),
            Why::Line(line) => format!("line {line} cannot be parsed"),
            Why::LoneReturn(line) => format!(
                "line {line} cannot be parsed: it holds a line ending this wallet does not \
                 read, a carriage return (CR) with no line feed (LF) after it"
            ),
            Why::Quote { from, over } => format!(
                "line {from} cannot be parsed: a quote opened there runs over line {over}, \
                 which sets a variable"
            ),
        }
    }
}

impl fmt::Display for EnvFileRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} cannot be read whole: {}. No setting was taken from it.",
            self.path.display(),
            self.why()
        )?;
        let cure = match self.why {
            Why::NotOpened(_) => return Ok(()),
            Why::NotSeen(_) => " Start it in a directory it can read",
            Why::LoneReturn(_) => " Save the file with LF or CRLF line endings",
            Why::Line(_) | Why::Quote { .. } => {
                " Write a value that holds a space, `\"`, `$` or `#` in single quotes \
                 (NAME='a value') and one that holds `'` in double quotes, start a note \
                 with `#`, or remove the line"
            }
        };
        f.write_str(cure)?;
        if matches!(self.why, Why::Quote { .. }) {
            f.write_str(
                ". A value meant to span lines is written on one line, `\\n` for each line's \
                 end, inside double quotes",
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for EnvFileRefused {}

impl EnvFile {
    /// The `.env` of a program that stands in `working_dir`, as
    /// `std::env::current_dir` names it: that directory's own, else the
    /// nearest above it; `None` when there is none. A directory this process
    /// cannot name, or cannot reach by its name (one above it is closed to
    /// it), is looked in from where the process stands.
    ///
    /// # Errors
    ///
    /// One is there and cannot be read whole, or whether one is there could
    /// not be seen.
    pub fn given(working_dir: io::Result<PathBuf>) -> Result<Option<Self>, EnvFileRefused> {
        match working_dir {
            Ok(dir) if dir.metadata().is_ok() => Self::nearest(&dir),
            _ => Self::nearest_unnamed(),
        }
    }

    /// The nearest `.env`: `from`'s own, else the first above it, as
    /// `dotenvy::dotenv` looks for it.
    fn nearest(from: &Path) -> Result<Option<Self>, EnvFileRefused> {
        for dir in from.ancestors() {
            let path = dir.join(NAME);
            if is_there(&path).map_err(|e| not_opened(&path, &e))? {
                return Self::read(&path).map(Some);
            }
        }
        Ok(None)
    }

    /// The nearest `.env` from where the process stands, each directory
    /// named by the way up to it (`.`, `./..`).
    fn nearest_unnamed() -> Result<Option<Self>, EnvFileRefused> {
        let own = Path::new(".").join(NAME);
        if is_there(&own).map_err(|e| not_opened(&own, &e))? {
            return Self::read(&own).map(Some);
        }
        let not_seen = |e: io::Error| EnvFileRefused {
            path: own.clone(),
            why: Why::NotSeen(e.kind()),
        };
        let mut dir = PathBuf::from(".");
        while !is_top(&dir).map_err(not_seen)? {
            dir.push("..");
            let path = dir.join(NAME);
            if is_there(&path).map_err(not_seen)? {
                return Self::read(&path).map(Some);
            }
        }
        Ok(None)
    }

    /// The file at `path`, read whole.
    ///
    /// # Errors
    ///
    /// It cannot be opened, or a line of it cannot be parsed.
    pub fn read(path: &Path) -> Result<Self, EnvFileRefused> {
        let mut text = std::fs::read(path).map_err(|e| not_opened(path, &e))?;
        // The byte-order mark some editors write, which `dotenvy::dotenv`
        // drops too.
        if text.first_chunk() == Some(b"\xEF\xBB\xBF") {
            text.drain(..3);
        }
        // A last line with no newline is read as any other line is.
        if !text.ends_with(b"\n") {
            text.push(b'\n');
        }
        let file = Self { text };
        match file.lone_return().or_else(|| file.first_unread()) {
            None => Ok(file),
            Some(why) => Err(EnvFileRefused {
                path: path.to_path_buf(),
                why,
            }),
        }
    }

    /// The variables the file sets, in its order, a `$NAME` in a value read
    /// from the process's environment at that moment, else from the lines
    /// above it. Every line parses: the file was read whole.
    pub fn variables(&self) -> impl Iterator<Item = (String, String)> + '_ {
        dotenvy::from_read_iter(self.text.as_slice()).flatten()
    }

    /// The first line that holds a carriage return which ends no line: text
    /// after it stands on a line of its own to its writer and not to the
    /// loader. A file that is no text is the loader's to refuse.
    fn lone_return(&self) -> Option<Why> {
        let text = std::str::from_utf8(&self.text).ok()?;
        let line = text
            .split('\n')
            .position(|line| line.strip_suffix('\r').unwrap_or(line).contains('\r'))?;
        Some(Why::LoneReturn(line + 1))
    }

    /// The first line that is not read, and why.
    fn first_unread(&self) -> Option<Why> {
        let lines: Vec<&[u8]> = self.text.split_inclusive(|b| *b == b'\n').collect();
        let given = Cell::new(0);
        let mut read = 0;
        for item in dotenvy::from_read_iter(LineByLine::new(&lines, &given)) {
            // The variable's first line: the loader skips a blank line and a
            // comment. Its last is the last line the loader was given.
            let skipped = lines[read..].iter().take_while(|l| says_nothing(l));
            let from = read + skipped.count() + 1;
            read = given.get();
            match item {
                Err(dotenvy::Error::Io(_)) => return Some(Why::Line(read)),
                Err(_) => return Some(Why::Line(from)),
                // No variable of a process holds one.
                Ok((_, value)) if value.contains('\0') => return Some(Why::Line(from)),
                Ok(_) => {}
            }
            if let Some(over) = (from..read).find(|&at| sets_a_variable(lines[at])) {
                return Some(Why::Quote {
                    from,
                    over: over + 1,
                });
            }
        }
        None
    }
}

/// Whether a file is at `path`. A directory is none; a link to nothing is a
/// file that was given and is not there, a fault.
fn is_there(path: &Path) -> io::Result<bool> {
    match std::fs::metadata(path) {
        Ok(found) => Ok(found.is_file()),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether no directory is above `dir`: the one above the top is the top.
#[cfg(unix)]
fn is_top(dir: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (here, above) = (std::fs::metadata(dir)?, std::fs::metadata(dir.join(".."))?);
    Ok((here.dev(), here.ino()) == (above.dev(), above.ino()))
}

/// Not known here, so nothing above an unnamed directory is taken as absent.
#[cfg(not(unix))]
fn is_top(_: &Path) -> io::Result<bool> {
    Err(io::ErrorKind::Unsupported.into())
}

fn not_opened(path: &Path, e: &io::Error) -> EnvFileRefused {
    EnvFileRefused {
        path: path.to_path_buf(),
        why: Why::NotOpened(e.kind()),
    }
}

/// A blank line or a comment.
fn says_nothing(line: &[u8]) -> bool {
    let line = String::from_utf8_lossy(line);
    line.trim_start().chars().next().is_none_or(|c| c == '#')
}

/// `NAME=value` with a value, `export` before it or not: a line that gives
/// a setting. Base64's last line (`Qk9=`) gives none.
fn sets_a_variable(line: &[u8]) -> bool {
    let line = String::from_utf8_lossy(line);
    let Some((name, value)) = line.split_once('=') else {
        return false;
    };
    let words: Vec<&str> = name.split_whitespace().collect();
    let ([name] | ["export", name]) = words[..] else {
        return false;
    };
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && letters.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && value.contains(|c: char| !c.is_whitespace() && !matches!(c, '\'' | '"' | '='))
}

/// The file's lines given to the loader one to a read, so that `given` is
/// the number of the line it is at.
struct LineByLine<'a> {
    lines: std::slice::Iter<'a, &'a [u8]>,
    line: &'a [u8],
    given: &'a Cell<usize>,
}

impl<'a> LineByLine<'a> {
    fn new(lines: &'a [&'a [u8]], given: &'a Cell<usize>) -> Self {
        Self {
            lines: lines.iter(),
            line: &[],
            given,
        }
    }
}

impl Read for LineByLine<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.line.is_empty() {
            let Some(line) = self.lines.next() else {
                return Ok(0);
            };
            self.line = line;
            self.given.set(self.given.get() + 1);
        }
        self.line.read(buf)
    }
}
