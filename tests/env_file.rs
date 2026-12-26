//! The `.env` file as a person meets it: a file that is read
//! whole gives every setting, and one that is not is refused by its path and
//! the line, never by the line's text, before a command acts. Each run is in a fresh
//! temporary directory with no wallet: no store is opened, nothing is built
//! or posted, and any request a run would make goes to a closed local port.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

/// Where any request a run would make goes: a closed local port.
const CLOSED: &str = "http://127.0.0.1:9";

/// A value no output may hold a part of.
const VALUE: &str = "Zq7Xv";

/// The kinds of line the loader (dotenvy 0.15.7) does not read, by name.
fn unreadable() -> Vec<(&'static str, String)> {
    vec![
        (
            "a space in an unquoted value",
            format!("NOTE={VALUE} {VALUE}"),
        ),
        ("an unterminated single quote", format!("NOTE='{VALUE}")),
        ("an unterminated double quote", format!("NOTE=\"{VALUE}")),
        (
            "an apostrophe in an unquoted value",
            format!("NOTE={VALUE}'s"),
        ),
        ("a hyphen in the name", format!("MY-NOTE={VALUE}")),
        ("a digit first in the name", format!("1NOTE={VALUE}")),
        ("JSON unquoted", format!("NOTE={{\"a\": \"{VALUE}\"}}")),
        ("a line with only =", "=".to_string()),
        ("a name with no =", VALUE.to_string()),
        ("an escape it does not know", format!("NOTE=\"{VALUE}\\d\"")),
        ("an unfinished ${", format!("NOTE=${{{VALUE}")),
        (
            "words after a closing quote",
            format!("NOTE=\"{VALUE}\" {VALUE}"),
        ),
    ]
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `bsv-wallet` in `dir`, with only this test's settings in its
/// environment.
fn wallet(dir: &TempDir) -> Command {
    wallet_of(Command::new(env!("CARGO_BIN_EXE_bsv-wallet")), dir.path())
}

/// `cmd`, which runs the wallet, in `dir` with the same settings.
fn wallet_of(mut cmd: Command, dir: &Path) -> Command {
    cmd.current_dir(dir)
        .env_clear()
        .env("CHAINTRACKS_URL", "off")
        .env("HTTPS_PROXY", CLOSED)
        .env("HTTP_PROXY", CLOSED);
    cmd
}

/// How long a run may take: one still going then is ended and fails its
/// test, so a run that waits on a file never holds the suite.
const DEADLINE: Duration = Duration::from_secs(30);

/// A run whose output goes to files, read while it runs and after.
struct Run {
    child: Child,
    kept: TempDir,
}

impl Run {
    fn of(cmd: &mut Command) -> Self {
        let kept = TempDir::new().expect("temp dir");
        let to = |name| Stdio::from(std::fs::File::create(kept.path().join(name)).expect("file"));
        let child = cmd.stdin(Stdio::null()).stdout(to("out")).stderr(to("err"));
        let child = child.spawn().expect("run the command");
        Self { child, kept }
    }

    fn stderr(&self) -> String {
        text(&std::fs::read(self.kept.path().join("err")).expect("read"))
    }

    /// Wait until `done`, or end the run at the deadline and fail.
    fn until<T>(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> Option<T>) -> T {
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(done) = done(self) {
                return done;
            }
            if Instant::now() > deadline {
                self.child.kill().ok();
                self.child.wait().ok();
                panic!("{what}: not by its deadline: {}", self.stderr());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// How it ended and what it wrote.
    fn ends(mut self, what: &str) -> Output {
        let status = self.until(what, |run| run.child.try_wait().expect("wait"));
        Output {
            status,
            stdout: std::fs::read(self.kept.path().join("out")).expect("read"),
            stderr: self.stderr().into_bytes(),
        }
    }
}

/// A named pipe at `path` that nobody writes: an open of it waits.
#[cfg(unix)]
fn pipe_nobody_writes(path: &Path) {
    let made = Command::new("mkfifo").arg(path).status().expect("mkfifo");
    assert!(made.success());
}

/// A directory whose `.env` is such a pipe, and a directory below it.
#[cfg(unix)]
fn beside_a_pipe_nobody_writes() -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let below = dir.path().join("below");
    std::fs::create_dir(&below).expect("dir");
    pipe_nobody_writes(&dir.path().join(".env"));
    (dir, below)
}

/// `bsv-wallet serve` in `dir`, which no root key lets go further than its
/// start: the bind guard reads `BIND_ADDR` and `AUTH_TOKEN` first.
fn serve(dir: &TempDir) -> Output {
    wallet(dir)
        .args(["serve", "--port", "9"])
        .output()
        .expect("run the command")
}

/// No part of a line's text is in what the command wrote, and the refusal
/// names the file and the line.
fn refused_at(out: &Output, dir: &Path, line: usize, what: &str) {
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(1), "{what}: {stdout}{stderr}");
    let path = dir.canonicalize().expect("dir").join(".env");
    let refusal = format!(
        "{} cannot be read whole: line {line} cannot be parsed",
        path.display()
    );
    assert!(stderr.contains(&refusal), "{what}: {stderr}");
    for held in [VALUE, "NOTE"] {
        assert!(!stdout.contains(held), "{what}: {stdout}");
        assert!(!stderr.contains(held), "{what}: {stderr}");
    }
}

/// A file with a line of any of these kinds is refused by its path and the
/// line; no setting of it is taken, not those above the line either.
#[test]
fn a_file_with_a_line_the_loader_does_not_read_is_refused_whole() {
    let dir = TempDir::new().expect("temp dir");
    for (kind, line) in unreadable() {
        let text = format!("BIND_ADDR=0.0.0.0\n{line}\nAUTH_TOKEN={VALUE}\n");
        std::fs::write(dir.path().join(".env"), text).expect("write");
        refused_at(&serve(&dir), dir.path(), 2, kind);
    }
}

/// Every command but `init` is refused before it acts, the
/// command line's words (`--version`) are not, and `init` writes a new file.
#[test]
fn every_command_that_reads_a_setting_refuses_the_file() {
    let dir = TempDir::new().expect("temp dir");
    let file = dir.path().join(".env");
    let text = format!("NOTE={VALUE} {VALUE}\nAUTH_TOKEN={VALUE}\n");
    std::fs::write(&file, &text).expect("write");
    let commands: [&[&str]; 8] = [
        &["serve", "--port", "9"],
        &["daemon", "--port", "9"],
        &["serve-fleet", "--wallet", "seat:9"],
        &["balance"],
        &["services"],
        &["backup"],
        &["ui"],
        &["send", "x", "1"],
    ];
    for args in commands {
        let out = wallet(&dir).args(args).output().expect("run");
        refused_at(&out, dir.path(), 1, &format!("{args:?}"));
        assert!(!dir.path().join("wallet.db").exists(), "{args:?}");
    }
    let version = wallet(&dir).arg("--version").output().expect("run");
    assert!(version.status.success());
    let said = concat!("bsv-wallet ", env!("CARGO_PKG_VERSION"), "\n");
    assert_eq!(self::text(&version.stdout), said);
    // In a directory below, where the file is the nearest one too.
    let below = dir.path().join("below");
    std::fs::create_dir(&below).expect("dir");
    let out = wallet(&dir)
        .current_dir(&below)
        .arg("balance")
        .output()
        .expect("run");
    refused_at(&out, dir.path(), 1, "below");
    let out = wallet(&dir)
        .args(["init", "--force"])
        .output()
        .expect("run");
    assert!(out.status.success(), "{}", self::text(&out.stderr));
    let out = wallet(&dir).arg("identity").output().expect("run");
    assert!(out.status.success(), "{}", self::text(&out.stderr));
}

/// The command line's own words are answered before any `.env` is looked
/// for: none is opened for them, the working directory's or one above. With
/// a pipe nobody writes there, each is answered at once.
#[cfg(unix)]
#[test]
fn the_command_lines_own_words_open_no_file() {
    let (dir, below) = beside_a_pipe_nobody_writes();
    for from in [dir.path(), &below] {
        for word in ["--help", "--version"] {
            let out = Run::of(wallet(&dir).current_dir(from).arg(word)).ends(word);
            assert!(out.status.success(), "{word}: {}", text(&out.stderr));
            let version = concat!("bsv-wallet ", env!("CARGO_PKG_VERSION"), "\n");
            assert_eq!(text(&out.stdout) == version, word == "--version", "{word}");
        }
    }
}

/// `init` writes the working directory's `.env` and opens none. Beside a
/// pipe nobody writes it refuses the path at once, as it refuses anything
/// there; below one it runs. No setting of a file above is taken: a log
/// filter there is not `init`'s.
#[cfg(unix)]
#[test]
fn init_opens_no_file() {
    let (dir, below) = beside_a_pipe_nobody_writes();
    let above = dir.path().join(".env");
    let beside = Run::of(wallet(&dir).arg("init")).ends("beside the pipe");
    assert_eq!(beside.status.code(), Some(1));
    assert!(text(&beside.stderr).contains(".env already exists"));
    assert!(!dir.path().join("wallet.db").exists());
    let made = |what: &str| {
        let out = Run::of(wallet(&dir).current_dir(&below).arg("init")).ends(what);
        assert!(out.status.success(), "{what}: {}", text(&out.stderr));
        let written = std::fs::read_to_string(below.join(".env")).expect("the new file");
        assert!(written.starts_with("ROOT_KEY="), "{what}");
        for written in [".env", "wallet.db"] {
            std::fs::remove_file(below.join(written)).expect("remove");
        }
        text(&out.stderr)
    };
    made("below the pipe");
    std::fs::remove_file(&above).expect("remove");
    std::fs::write(&above, "RUST_LOG=trace\n").expect("write");
    let logged = made("below a file");
    assert!(!logged.contains("DEBUG"), "{logged}");
}

/// What `bsv-wallet <args>` writes to stderr, started in a directory whose
/// `.env` is a named pipe: it says that it waits, with the path alone and
/// while nobody has written, and is then given `written`, once.
#[cfg(unix)]
fn started_on_a_pipe(args: &[&str], written: &'static str) -> String {
    let dir = TempDir::new().expect("temp dir");
    let pipe = dir.path().canonicalize().expect("dir").join(".env");
    pipe_nobody_writes(&pipe);
    let mut run = Run::of(wallet(&dir).args(args));
    // Said before the open that waits.
    let said = format!(
        "{} is a named pipe: the start waits until it is written\n",
        pipe.display()
    );
    run.until("the line", |run| (run.stderr() == said).then_some(()));
    assert!(run.child.try_wait().expect("wait").is_none(), "it waits");
    // Left to itself: were the pipe not open to read, this would wait.
    std::thread::spawn(move || std::fs::write(pipe, written));
    let log = text(&run.ends("the start").stderr);
    // A second open would have waited, and said so.
    assert_eq!(log.matches("is a named pipe").count(), 1, "{log}");
    log
}

/// A start whose `.env` is a named pipe says that it waits before it opens
/// the pipe, then takes what is written.
#[cfg(unix)]
#[test]
fn a_start_says_it_waits_for_a_pipe_and_reads_it_once() {
    let log = started_on_a_pipe(&["serve", "--port", "9"], "BIND_ADDR=0.0.0.0\n");
    assert!(log.contains("refusing to bind 0.0.0.0"), "{log}");
}

/// A fleet started in a seat's own directory opens that seat's `.env` once:
/// the seat is judged by the reading the process started on.
#[cfg(unix)]
#[test]
fn a_fleet_started_in_a_seats_directory_opens_its_file_once() {
    let log = started_on_a_pipe(&["serve-fleet", "--wallet", ".:9"], "NOTE=x\n");
    assert!(log.contains("no ROOT_KEY in ./.env"), "{log}");
}

/// The relay reads the same file by the same rule, before it binds or opens
/// its queue.
#[test]
fn the_relay_refuses_the_file_by_its_path_and_the_line() {
    let dir = TempDir::new().expect("temp dir");
    let text = format!("RELAY_PORT=9\nNOTE={VALUE} {VALUE}\nRELAY_ADMIN_TOKEN={VALUE}\n");
    std::fs::write(dir.path().join(".env"), text).expect("write");
    let out = Command::new(env!("CARGO_BIN_EXE_bsv-wallet-relay"))
        .current_dir(dir.path())
        .env_clear()
        // Were the file taken in part, this refusal would be the word, and no
        // relay is left listening.
        .env("RELAY_MAX_TOKENS", "0")
        .output()
        .expect("run the relay");
    refused_at(&out, dir.path(), 2, "the relay");
    assert!(!dir.path().join("relay.db").exists());
}

/// A fleet with one seat whose file cannot be read whole does not start.
#[test]
fn a_fleet_refuses_a_seats_file_by_its_path_and_the_line() {
    let dir = TempDir::new().expect("temp dir");
    let key = "11".repeat(32);
    for (seat, note) in [
        ("one", "NOTE=x"),
        ("two", &*format!("NOTE={VALUE} {VALUE}")),
    ] {
        std::fs::create_dir(dir.path().join(seat)).expect("dir");
        let text = format!("ROOT_KEY={key}\n{note}\nMIN_UTXOS={VALUE}\n");
        std::fs::write(dir.path().join(seat).join(".env"), text).expect("write");
    }
    let two = dir.path().canonicalize().expect("dir").join("two");
    let out = wallet(&dir)
        .args(["serve-fleet", "--wallet", "one:9", "--wallet"])
        .arg(format!("{}:10", two.display()))
        .output()
        .expect("run");
    refused_at(&out, &two, 2, "the fleet");
    assert!(!text(&out.stderr).contains(&key));
    assert!(!dir.path().join("one").join("wallet.db").exists());
}

/// A program started where it cannot look above (the directory above its
/// own is closed to it) takes the `.env` that is there and refuses it by the
/// line when it cannot be read whole. With none there it starts on its
/// environment and says once, at warn, that no `.env` was looked for above:
/// the wallet and the relay alike. A link to nothing in the directory above
/// is refused by its own path, and so is a working directory that cannot be
/// searched.
#[cfg(unix)]
#[test]
fn where_no_file_can_be_looked_for_above_the_start_goes_on_and_says_so() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = TempDir::new().expect("temp dir");
    let top = dir.path().join("top");
    let above = top.join("above");
    let inside = above.join("inside");
    std::fs::create_dir_all(&inside).expect("dirs");
    let mode = |mode| std::fs::Permissions::from_mode(mode);
    // The shell stands in `inside`, closes `shut` and becomes the program,
    // which then has `set` in its environment.
    let run = |bin: &str, shut: &Path, set: Option<(&str, &str)>, args: &str| {
        let out = wallet_of(Command::new("/bin/sh"), &inside)
            .envs(set)
            .arg("-c")
            .arg(format!("/bin/chmod 0 \"$1\" && exec \"$2\" {args}"))
            .args(["sh".as_ref(), shut.as_os_str(), bin.as_ref()])
            .output()
            .expect("run");
        let superuser = std::fs::read_dir(shut).is_ok();
        std::fs::set_permissions(shut, mode(0o700)).expect("open it again");
        (!superuser).then(|| text(&out.stderr))
    };
    let wallet = env!("CARGO_BIN_EXE_bsv-wallet");
    let any = Some(("BIND_ADDR", "0.0.0.0"));
    let Some(none) = run(wallet, &above, any, "serve --port 9") else {
        eprintln!("skipped: no directory is closed to the superuser");
        return;
    };
    let event = "env_file_not_looked_for_above";
    let said = "./.. cannot be searched (permission denied): no `.env` was looked for in it or \
                above it, and none is nearer. The settings are the environment's alone.";
    let warned = |log: &str| {
        let lines: Vec<&str> = log.lines().filter(|l| l.contains(event)).collect();
        lines.len() == 1 && lines[0].contains("WARN") && lines[0].contains(said)
    };
    // It started: the environment's setting is the one the bind guard read.
    assert!(none.contains("refusing to bind 0.0.0.0"), "{none}");
    assert!(
        warned(&none) && !none.contains("cannot be read whole"),
        "{none}"
    );
    for quiet in ["init", "--version", "--help"] {
        let out = run(wallet, &above, None, quiet).expect("as before");
        assert!(!out.contains(event), "{quiet}: {out}");
    }
    // Whatever `init` wrote where a host lets it open a store: none here.
    for written in [".env", "wallet.db"] {
        std::fs::remove_file(inside.join(written)).ok();
    }
    // The relay too, which then ends at a queue it has no directory for.
    let queue = Some(("RELAY_DB", "none/relay.db"));
    let relay = env!("CARGO_BIN_EXE_bsv-wallet-relay");
    let relay = run(relay, &above, queue, "").expect("as before");
    assert!(warned(&relay), "{relay}");

    std::fs::write(inside.join(".env"), "BIND_ADDR=0.0.0.0\n").expect("write");
    let taken = run(wallet, &above, None, "serve --port 9").expect("as before");
    assert!(taken.contains("refusing to bind 0.0.0.0"), "{taken}");
    assert!(!taken.contains(event), "{taken}");
    std::fs::write(inside.join(".env"), format!("A=1\nNOTE={VALUE} x\n")).expect("write");
    let bad = run(wallet, &above, None, "balance").expect("as before");
    assert!(
        bad.contains("./.env cannot be read whole: line 2 cannot be parsed"),
        "{bad}"
    );
    assert!(!bad.contains(VALUE), "{bad}");
    std::fs::remove_file(inside.join(".env")).expect("remove");

    // A link to nothing one directory up, below a closed one: by its path.
    symlink("gone", above.join(".env")).expect("link");
    let link = run(wallet, &top, any, "serve --port 9").expect("as before");
    let refusal = "./../.env cannot be read whole: it cannot be opened (entity not found). No \
                   setting was taken from it.";
    assert!(link.contains(refusal) && !link.contains(event), "{link}");
    std::fs::remove_file(above.join(".env")).expect("remove");

    // The working directory itself closed: whether a file is there is not
    // known, and that is no start.
    let own = run(wallet, &inside, any, "serve --port 9").expect("as before");
    let refusal = ".env cannot be read whole: the working directory cannot be read (permission \
                   denied), so the wallet cannot tell whether a `.env` was meant. No setting was \
                   taken from it. Start it in a directory it can read";
    assert!(own.contains(refusal) && !own.contains(event), "{own}");
    assert!(!own.contains("refusing to bind"), "{own}");
}

/// The lines that look odd and are read: a bind beyond loopback passes the
/// guard by the file's token, and the start ends at the root key it lacks.
#[test]
fn a_file_the_loader_reads_whole_gives_every_setting() {
    let dir = TempDir::new().expect("temp dir");
    for (kind, text) in [
        ("plain", format!("BIND_ADDR=0.0.0.0\nAUTH_TOKEN={VALUE}\n")),
        (
            "a byte-order mark",
            format!("\u{feff}BIND_ADDR=0.0.0.0\nAUTH_TOKEN={VALUE}\n"),
        ),
        (
            "CRLF endings",
            format!("BIND_ADDR=0.0.0.0\r\nAUTH_TOKEN={VALUE}\r\n"),
        ),
        (
            "a trailing comment",
            format!("BIND_ADDR=0.0.0.0 # it's \"any\nAUTH_TOKEN={VALUE}\n"),
        ),
        (
            "blank lines, comments, export",
            format!("\n  \n# it's\nexport BIND_ADDR = 0.0.0.0\nAUTH_TOKEN={VALUE}"),
        ),
        (
            "quoted spaces",
            format!("A='b c'\nB=\"d e\"\nC=f\\ g\nBIND_ADDR=0.0.0.0\nAUTH_TOKEN={VALUE}\n"),
        ),
        (
            "a value over two lines",
            format!("A='b\nc'\nBIND_ADDR=0.0.0.0\nAUTH_TOKEN={VALUE}\n"),
        ),
    ] {
        std::fs::write(dir.path().join(".env"), text).expect("write");
        let said = self::text(&serve(&dir).stderr);
        assert!(said.contains("ROOT_KEY not set"), "{kind}: {said}");
    }
    std::fs::write(dir.path().join(".env"), "BIND_ADDR=0.0.0.0\n").expect("write");
    let said = self::text(&serve(&dir).stderr);
    assert!(said.contains("refusing to bind 0.0.0.0"), "{said}");
}

/// A value that is no text is refused by its variable's name, never read as
/// unset and never replaced by the file's line; one of a variable that is
/// none of ours is ignored.
#[cfg(unix)]
#[test]
fn a_value_that_is_no_text_is_refused_by_name() {
    use std::os::unix::ffi::OsStringExt;
    let no_text = || std::ffi::OsString::from_vec([VALUE.as_bytes(), b"\xe9"].concat());
    let dir = TempDir::new().expect("temp dir");
    std::fs::write(
        dir.path().join(".env"),
        "ROOT_KEY=11\nAUTH_TOKEN=x\nSPEND_DEPTH=6\n",
    )
    .expect("write");
    for name in ["AUTH_TOKEN", "SPEND_DEPTH"] {
        for args in [&["balance"][..], &["serve", "--port", "9"]] {
            let out = wallet(&dir)
                .env(name, no_text())
                .args(args)
                .output()
                .expect("run");
            let written = text(&out.stdout) + &text(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{name} {args:?}: {written}");
            let refusal = format!("{name} is \"<set>\", which is not valid UTF-8 text");
            assert!(written.contains(&refusal), "{name} {args:?}: {written}");
            assert!(!written.contains(VALUE), "{name} {args:?}: {written}");
        }
    }
    // One that is another program's, and `init`, which asks no setting.
    let out = wallet(&dir)
        .env("LS_COLORS", no_text())
        .arg("balance")
        .output()
        .expect("run");
    assert!(!text(&out.stderr).contains("UTF-8"));
    let out = wallet(&dir)
        .env("AUTH_TOKEN", no_text())
        .args(["init", "--force"])
        .output()
        .expect("run");
    assert!(out.status.success(), "{}", text(&out.stderr));
}

/// The relay's own variables, by the same rule, before it opens its queue.
#[cfg(unix)]
#[test]
fn a_relay_value_that_is_no_text_is_refused_by_name() {
    use std::os::unix::ffi::OsStringExt;
    let dir = TempDir::new().expect("temp dir");
    for name in ["RELAY_ADMIN_TOKEN", "BIND_ADDR", "RELAY_REQUIRE_REGISTER"] {
        let out = Command::new(env!("CARGO_BIN_EXE_bsv-wallet-relay"))
            .current_dir(dir.path())
            .env_clear()
            .env(name, std::ffi::OsString::from_vec(b"Zq7Xv\xe9".to_vec()))
            // Refused by its shape after them, so that no run of this goes on.
            .env("RELAY_MAX_TOKENS", "0")
            .output()
            .expect("run the relay");
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{name}: {said}");
        let refusal = format!("{name} is \"<set>\", which is not valid UTF-8 text");
        assert!(said.contains(&refusal), "{name}: {said}");
        assert!(!said.contains(VALUE), "{name}: {said}");
    }
    assert!(!dir.path().join("relay.db").exists());
}

/// `init` writes no key over, or through, anything that is at the file's
/// path.
#[cfg(unix)]
#[test]
fn init_refuses_anything_at_the_files_path() {
    let dir = TempDir::new().expect("temp dir");
    let (file, gone) = (dir.path().join(".env"), dir.path().join("gone"));
    std::os::unix::fs::symlink(&gone, &file).expect("link");
    let out = wallet(&dir).arg("init").output().expect("run");
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains(".env already exists"), "{said}");
    assert!(!gone.exists() && !dir.path().join("wallet.db").exists());
}
