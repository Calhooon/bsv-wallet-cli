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
//!
//! The file is the working directory's, else the nearest above it
//! ([`EnvFile::given`]). A working directory that cannot be searched is
//! refused, since whether a file is there is not known; a directory above it
//! that cannot be searched ends the search, and the program starts on its
//! environment and says so ([`NotLookedAbove`]): a patch does not stop what
//! starts rightly, and never starts it silently on less.

use std::cell::Cell;
use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(test)]
mod tests;

/// The file's name, looked for in the working directory and then in each
/// directory above it.
const NAME: &str = ".env";

/// The reading this process started on ([`EnvFile::keep`]).
static STARTED_ON: OnceLock<EnvFile> = OnceLock::new();

/// A `.env` that was read whole.
pub struct EnvFile {
    path: PathBuf,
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
    /// The working directory cannot be searched, so whether a file is there
    /// is not known.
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

/// What a search for the `.env` ended in.
pub enum Found {
    /// The nearest one, read whole.
    File(EnvFile),
    /// None, to the top.
    None,
    /// None as far up as the search could go.
    NotLookedAbove(NotLookedAbove),
}

/// A directory above the working directory that could not be searched: no
/// `.env` was looked for in it or above it, and none is nearer. The start
/// goes on with the environment alone and says so ([`NotLookedAbove::warn`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotLookedAbove {
    /// The directory, as the search named it.
    pub dir: PathBuf,
    kind: io::ErrorKind,
}

impl NotLookedAbove {
    /// Say it at warn. The file is looked for before the log is up, so the
    /// program says this once the log is.
    pub fn warn(&self) {
        tracing::warn!(marker = "env_file_not_looked_for_above", "{self}");
    }
}

impl fmt::Display for NotLookedAbove {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} cannot be searched ({}): no `.env` was looked for in it or above it, and none \
             is nearer. The settings are the environment's alone.",
            self.dir.display(),
            self.kind
        )
    }
}

impl EnvFile {
    /// The `.env` of a program that stands in `working_dir`, as
    /// `std::env::current_dir` names it: that directory's own, else the
    /// nearest above it. A directory this process cannot name, or cannot
    /// reach by its name (one above it is closed to it), is looked in from
    /// where the process stands.
    ///
    /// # Errors
    ///
    /// One is there and cannot be read whole, or the working directory
    /// cannot be searched, so that whether one is there is not known.
    pub fn given(working_dir: io::Result<PathBuf>) -> Result<Found, EnvFileRefused> {
        match working_dir {
            Ok(dir) if dir.metadata().is_ok() => Self::nearest(&dir),
            _ => Self::nearest_unnamed(),
        }
    }

    /// The nearest `.env`: `from`'s own, else the first above it, as
    /// `dotenvy::dotenv` looks for it.
    fn nearest(from: &Path) -> Result<Found, EnvFileRefused> {
        Self::search(from.ancestors().map(|dir| Ok(dir.to_path_buf())))
    }

    /// The nearest `.env` from where the process stands, each directory
    /// named by the way up to it (`.`, `./..`), to the top. A step that
    /// cannot be told from the top is a directory that cannot be searched.
    fn nearest_unnamed() -> Result<Found, EnvFileRefused> {
        let mut dir = PathBuf::from(".");
        let own = std::iter::once(Ok(dir.clone()));
        let above = std::iter::from_fn(move || {
            let top = is_top(&dir);
            dir.push("..");
            match top {
                Ok(true) => None,
                Ok(false) => Some(Ok(dir.clone())),
                Err(e) => Some(Err((dir.clone(), e))),
            }
        });
        Self::search(own.chain(above))
    }

    /// The nearest `.env` on the way up `dirs`, the working directory
    /// first. At each one, by what stands at its `.env`:
    ///
    /// - a file, or a link to one: read whole, or refused by its path;
    /// - a link that cannot be followed: refused by its path;
    /// - nothing, or a thing that is no file: the search goes on above;
    /// - not known, the directory closed to the search: the working
    ///   directory's own is refused, and one above ends the search there
    ///   with nothing found, for the caller to say.
    fn search(
        dirs: impl Iterator<Item = Result<PathBuf, (PathBuf, io::Error)>>,
    ) -> Result<Found, EnvFileRefused> {
        for (level, dir) in dirs.enumerate() {
            let (dir, e) = match dir.and_then(|dir| at(dir.join(NAME)).map_err(|e| (dir, e))) {
                Ok(Some(path)) => return Self::read(&path?).map(Found::File),
                Ok(None) => continue,
                Err(closed) => closed,
            };
            let kind = e.kind();
            return if level == 0 {
                Err(EnvFileRefused {
                    path: dir.join(NAME),
                    why: Why::NotSeen(kind),
                })
            } else {
                Ok(Found::NotLookedAbove(NotLookedAbove { dir, kind }))
            };
        }
        Ok(Found::None)
    }

    /// The file at `path`, read whole.
    ///
    /// # Errors
    ///
    /// It cannot be opened, or a line of it cannot be parsed.
    pub fn read(path: &Path) -> Result<Self, EnvFileRefused> {
        // A pipe's open waits for its writer, and the log is not up yet:
        // the wait is said before it begins.
        if std::fs::metadata(path).is_ok_and(|found| is_pipe(found.file_type())) {
            eprintln!(
                "{} is a named pipe: the start waits until it is written",
                path.display()
            );
        }
        let mut bytes = std::fs::read(path).map_err(|e| not_opened(path, &e))?;
        // The byte-order mark some editors write, which `dotenvy::dotenv`
        // drops too.
        if bytes.first_chunk() == Some(b"\xEF\xBB\xBF") {
            bytes.drain(..3);
        }
        // A last line with no newline is read as any other line is.
        if !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        let path = path.to_path_buf();
        let file = Self { path, text: bytes };
        match file.lone_return().or_else(|| file.first_unread()) {
            None => Ok(file),
            Some(why) => Err(EnvFileRefused {
                path: file.path,
                why,
            }),
        }
    }

    /// Keep this reading as the one the process started on: its file is not
    /// opened again ([`EnvFile::variables_at`]).
    pub fn keep(self) {
        // One start a process: a later reading is not kept.
        let _ = STARTED_ON.set(self);
    }

    /// The variables the file at `path` sets: by the reading the process
    /// started on when `path` is that file, so that a file is opened once,
    /// else by a read of it.
    ///
    /// # Errors
    ///
    /// As [`EnvFile::read`].
    pub fn variables_at(path: &Path) -> Result<Vec<(String, String)>, EnvFileRefused> {
        let is_it = |kept: &&Self| same(&kept.path, path).unwrap_or(false);
        Ok(match STARTED_ON.get().filter(is_it) {
            Some(kept) => kept.variables().collect(),
            None => Self::read(path)?.variables().collect(),
        })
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

/// The file at `path`, when one is there to read: a file or, on unix, a
/// named pipe (a secret store may serve the file as one; it is opened once,
/// and the open waits for its writer), or a link to either. `None` for nothing there, and for a thing that is no
/// file: a directory of that name, or a device, as a link to `/dev/null` is.
/// A link that cannot be followed, one to nothing among them, is a file that
/// was given and is not there: a fault, by its path.
///
/// # Errors
///
/// Whether anything is there could not be seen: its directory is closed.
fn at(path: PathBuf) -> io::Result<Option<Result<PathBuf, EnvFileRefused>>> {
    let found = match std::fs::symlink_metadata(&path) {
        Ok(found) if found.is_symlink() => std::fs::metadata(&path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        found => Ok(found?),
    };
    Ok(match found.map(|found| found.file_type()) {
        Ok(kind) if kind.is_file() || is_pipe(kind) => Some(Ok(path)),
        Ok(_) => None,
        Err(e) => Some(Err(not_opened(&path, &e))),
    })
}

/// Whether `kind` is a named pipe.
#[cfg(unix)]
fn is_pipe(kind: std::fs::FileType) -> bool {
    std::os::unix::fs::FileTypeExt::is_fifo(&kind)
}

/// No named pipe stands at a path here.
#[cfg(not(unix))]
fn is_pipe(_: std::fs::FileType) -> bool {
    false
}

/// Whether no directory is above `dir`: the one above the top is the top.
fn is_top(dir: &Path) -> io::Result<bool> {
    same(dir, &dir.join(".."))
}

/// Whether `a` and `b` are one thing on disk, by whatever names.
#[cfg(unix)]
fn same(a: &Path, b: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (std::fs::metadata(a)?, std::fs::metadata(b)?);
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}

/// Not known here: nothing above an unnamed directory is looked for, and a
/// file is read by each that asks.
#[cfg(not(unix))]
fn same(_: &Path, _: &Path) -> io::Result<bool> {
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
