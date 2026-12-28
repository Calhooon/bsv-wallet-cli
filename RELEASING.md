# Releasing bsv-wallet-cli

Two lines. Every change is born on `beta`. `main` is the stable line and takes only picks from `beta`. Both are protected, admins included. Nothing publishes from a laptop: a pushed tag runs `.github/workflows/release.yml`, and no crates.io token is stored anywhere.

## The two lines and the direction rule

**The rule in force (the owner's ruling of 2026-11-29).** A stable release is an emergency's, and nothing else. An emergency is a fault by which a stranger can, cheaply and today, take money from a user or a host, or end a service that runs in production; it is sized by a count and agreed before it is built, and its patch is the smallest fix and carries nothing else. Every other fix, however real, lands on `beta` and ships in the next minor's cut. There are no roll-ups. A class below says what a pick is; it never says that a pick may go.

- **Into `beta`**: a pull request, through the merge queue (a rebase: `gh pr merge <n>`, never `--admin`), once `Build (ubuntu-latest)`, `Test`, `e2e-hermetic`, `lint` and `main-in-beta` are green.
- **Into `main`**: every commit is a `git cherry-pick -x` of a `beta` commit, with its test. The `-x` line, `(cherry picked from commit <sha>)`, is what the checks read, so the pull request lands by rebase merge, never by squash. Its required checks: `Build (ubuntu-latest)`, `Test`, `vectors`, `Rustfmt`, `Clippy`, `deny`, `locks` and `beta-born`.
- **What `main` takes**: a pick of one of six classes, named in one line of the pull request's body: `Class: security advisory`, `panic on input`, `wrong verdict` (a wrong consensus or BEEF verdict, or a coin credited, offered or spent wrongly), `break in a live dependent`, `front pages` (`README.md`, cut to what `main`'s tree proves) or `toolchain mend` (what a required check demands after a new toolchain, with no change in behaviour).
- **Two shapes of commit are born on `main`**, because no `beta` commit can hold them. A *hop commit*: the `bsv-*` lines of `Cargo.toml` and `Cargo.lock`, nothing else. A *version commit*: `version` in `Cargo.toml` and `Cargo.lock`, the new section of `CHANGELOG.md`, and the `changelog.d/` fragments it assembled, deleted; nothing else. It may add lines to `CHANGELOG.md` and lose none.
- **The two checks** (`.github/workflows/lines.yml` and `.github/ci/lines.sh` on each line; `lines.sh` runs by hand too; `beta` also runs the script's own test, `lines-selftest.yml`, which `main` takes at the cut). A commit is on a line by its sha, by its patch, or by a cherry-pick line in either direction. `beta-born`, on a pull request into `main`: each commit is on `beta`, or is a hop or a version commit. `main-in-beta`, on a pull request into `beta`, a queue group and a push to `beta`: each commit of `main` after `MAIN_BASELINE` (in `lines.yml`) is on `beta`, or is a hop commit.
- `main` never pins a prerelease of our own crates. A pin move on `main` that changes an answer gets an issue against `beta` the same day.
- **Whose tag.** A stable patch's and a prerelease's are the captain's, under the owner's standing word of 2026-11-28: every required check, the reads and the mainnet gate green on the exact commit, then one line to him (what, version, commit, how to undo). The cut is the owner's own.
- **When the queue cannot land a fix** that a published advisory or a live break needs: a hop and a version commit need nothing from `beta`. For a code fix, the owner alone may take `beta-born` off `main`'s required list for that one pull request and put it back in the same sitting; the fix then lands on `beta` carrying the `main` commit's cherry-pick line, and the day's record names the hour of each write.

## A stable patch

One emergency, one fix, one release.

1. The fix lands on `beta`, with its test and its changelog fragment.
2. On a branch from `origin/main`: `git cherry-pick -x <beta sha>` for each commit of that fix, in `beta`'s order. Run its test.
3. If the fix is in a crate below and moves a pin, one hop commit a crate: the `=X.Y.Z` requirement and `cargo update -p <crate> --precise X.Y.Z`. No other change of that crate's rides along.
4. The version commit. `main` has no `tools/`, so borrow the assembler: `mkdir -p tools && git show origin/beta:tools/changelog > tools/changelog && python3 -B tools/changelog --assemble X.Y.Z && rm tools/changelog && rmdir tools`. With no fragment (a hop alone), write `## [X.Y.Z] - YYYY-MM-DD` and its sentences by hand under `## [Unreleased]`.
5. The pull request into `main`: its body carries the class line, the emergency's count and the `beta` sha of each pick.
6. The mainnet e2e gate, once, on the landed commit (below).
7. The tag, on the landed version commit: `git tag vX.Y.Z <sha> && git push origin vX.Y.Z`.
8. The link, in the same sitting. A version commit has no source on `beta`, so `main-in-beta` holds `beta` until a `beta` commit carries its cherry-pick line. That commit is one docs-only pull request into `beta`: `CHANGELOG.md` gains the released section as `main` words it, above the previous stable section. Its subject: `link: X.Y.Z into beta: the version commit linked; the released section added above <previous>'s`. An empty commit is not a link: the queue's rebase drops it. Until it lands, nothing else joins `beta`'s queue.
9. `beta`'s users get the fix by the next prerelease; when a published advisory names the fix, cut it in the same sitting.

## A prerelease

1. A pull request into `beta` like any other: `version` in `Cargo.toml` to `X.Y.Z-beta.N`, with `Cargo.lock` and `fuzz/Cargo.lock` (it records this crate's version: `cargo update --manifest-path fuzz/Cargo.toml -w`, or `Build` refuses the stale lock); `python3 -B tools/changelog --assemble X.Y.Z-beta.N`; `CHANGELOG.md` and the emptied `changelog.d/` (its `README.md` stays) in the same commit.
2. Land it green and tag the landed commit on `beta`. A prerelease carries everything `beta`'s tip holds, and is never moved to `main`.
3. Before any consumer takes it, tell each one in `docs/DEPENDENTS.md`: the tag, and that consumer's fixtures' diff since the last minor (`git diff vX.Y.0 vX.Y.Z-beta.N -- tests/wire_consumers/<consumer>`), or a line saying none changed. The stack's witness wallet and LOW's fleet stay on the previous version until the release has soaked a day. `docs/DEPENDENTS.md`'s version column is brought up to date with the next fixture change.

Today (2026-12-27) no prerelease can be tagged: `beta` names the libraries below it by git branch, so its locks hold git sources and its `Cargo.toml` says `publish = false`. Both leave when the registry pins are back.

## The cut: `beta` into `main`, once a minor

Behind the bar: the milestone's issues closed, and what runs before a minor's tag (below) read green.

1. The last pull request into `beta` is the version commit `X.Y.0`, assembled as a prerelease's is.
2. `main-in-beta` is green on `beta`'s tip, and `beta`'s `CHANGELOG.md` holds every `## [...]` heading `main`'s holds.
3. A branch `cut/X.Y.0` from `origin/beta` takes `git merge -s ours origin/main`: its tree is `beta`'s and its history holds both lines. That merge drops, with no conflict, any fix `main` has and `beta` lacks: step 2 is what stands before it.
4. Its pull request into `main` is the one that lands as a merge commit, by the owner's hand. He lifts `main`'s linear-history rule for that merge and restores it, and brings `main`'s required checks to those `beta`'s `ci.yml` reports. Its body carries the differential's table (below).
5. The tag `vX.Y.0` on that merge commit.
6. On `beta`, the next pull request sets the next prerelease's version and moves `MAIN_BASELINE` to the cut's merge commit.

## What runs before a tag

- **Every tag, by itself.** A tag runs the `release.yml` of the line it is on. Both refuse a tag that is not `Cargo.toml`'s version and a commit that is not on its line (a plain `vX.Y.Z` on `main`, a `vX.Y.Z-beta.N` on `beta`), run CI's jobs again (cargo-deny with all four checks, advisories among them) and build the binaries for Linux and both Macs. `beta`'s also refuses a committed lock that holds a git source, fuzzes the five targets ten minutes each, and publishes only when the build and the fuzz jobs are green. `main`'s copy has none of those three until the cut (or until `release.yml` is picked to it, without the fuzz step while `main` has no `fuzz/`): a stable patch's tag publishes on `version` and `ci` alone.
- **Once a release, by hand: the mainnet e2e gate.** Real satoshis, the funder on port 3320, on the landed commit (`tests/e2e/README.md`).
- **Once a release, by hand: the whole table of what ends a payment** (#746), on its commit, nothing red: `EVERY_ROAD=0/1 cargo nextest run --locked --bin bsv-wallet the_table_part` (hours; `EVERY_ROAD=0/8` to `7/8` are its eighths). `rule-table` in CI drives every state, not every pair.
- **Before a minor's tag, by hand:**
  - `tools/mutation-floors`: `cargo mutants` on the five files that decide what is offered, each at its floor (cargo-mutants must be installed). A surviving mutant becomes a test; a floor is never lowered to pass (the owner, 2026-11-01).
  - The differential against `main`: `gh workflow run differential.yml --ref beta -f base=main`. It names the scenarios `main` lacks (NEW), those `main` fails (FAILED) and each differing field (COMPARED); see `docs/DIFFERENTIAL.md`, "A base older than the suite". The cut's pull request carries a table: a row for each FAILED scenario and each differing field, with the line as the tool printed it and the changelog entry that states it. A difference with no entry gets one, or it is a regression and is cured first.
  - The bench: `gh workflow run bench.yml --ref beta -f base=main` (`docs/BENCHES.md`).
- **When wanted:** the fuzz hour, `gh workflow run nightly.yml --ref beta` (`-f bench=true` adds the bench's candidate baseline). A run's new corpus entries are its artifacts `corpus-<target>`: `gh run download <run> -p 'corpus-*'`, copy each into `fuzz/corpus/<target>/`, one pull request.

## Advisories, caches and `main`'s copy of a workflow

- `advisories.yml` reads the RustSec advisories once a day for both lines and keeps one issue a line, titled `advisories: <line>`. An open one is settled before a tag, by a lock move, a dependency change or an entry in the stack's template, never by an ignore written here alone.
- A scheduled workflow runs from `main`'s copy of its file, and a dispatched one must be on `main` to be started. So `main` carries a copy of `advisories.yml`, `cache-beta.yml` and `nightly.yml`. A change to one is born on `beta` and picked to `main` in a pull request that touches workflow files alone, its body saying `Class: none; the default branch's copy of a workflow`. A mend on `beta` alone does nothing.
- `cache-beta.yml` runs from `main`'s copy against `beta`'s tree. A queue group may read `main`'s caches and never `beta`'s, so it builds `beta`'s head and saves CI's three cache keys (`test`, `lint`, `release`) where a group finds them. Its first step refuses, by name, a key input that differs from `beta`'s `ci.yml`: a change to `beta`'s `lint` job needs `main`'s copy picked. Start it after a manifest or lock change lands on `beta`, or a new stable Rust: `gh workflow run cache-beta.yml --ref main` (`-f key=lint` for one key).

## Publishing, and the way back

- crates.io trusted publishing: the crate's setting names owner `Calhooon`, repository `bsv-wallet-cli`, workflow `release.yml`, no environment. Without that setting the publish step fails closed; the binaries still build.
- A failed release job publishes nothing: fix it through a pull request, then move the tag to the fixed commit or tag the next patch.
- A published version is never published again. The way back from a bad release is a yank on crates.io and the next patch.
- A security fix is built in private, under a GitHub security advisory, and is public only with its release.
