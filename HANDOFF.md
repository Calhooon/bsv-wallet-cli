# HANDOFF: bsv-wallet-cli, with bsv-tracker's beta line

State as of 2026-12-27 00:48Z. This page is one screen of current state. It is replaced, never added to. The history is `docs/HANDOFF-LOG.md`.

**What is going on.** The owner opened this seat on 2026-12-24 for the tracker first (issue 45 of Calgooon/epoch). That part is done: bsv-tracker 0.9.0 was released on 2026-12-26. What is left is this wallet's 0.19.0. On 2026-12-26 the owner froze the 0.19 line: until 0.19.0 is cut, nothing new lands on `beta` unless it loses money, leaks a secret or corrupts a store; the `hardening` milestone waits until after the cut. The same day he said yes to the cut of this repository's own rules (#751), which landed in three pull requests (825, 826, 828).

**Where each line stands.**

- **bsv-wallet-cli `main`**: `47c65185`. The stable release is 0.18.16 (tag on `6d815359`, crates.io 2026-12-26: a `.env` is read whole or the start is refused naming the file and the line; advisory GHSA-82m5-fwhx-pmmv). The two commits after the tag carry `main`'s copy of `cache-beta.yml` and nothing the wallet does.
- **bsv-wallet-cli `beta`**: `c4b40e06` (this page's own pull request, 828, lands on top of it), version 0.19.0-beta.10 in the manifest, the last prerelease on crates.io. Since the screen of 2026-12-26 19:05Z: a refused child's hold opens again with its beaten parent's (#818); while a payment's `beaten` hold is open, what the payment and everything built on it made is out of the offer (#790, the owner's ruling; #819 closed with it); the rules cut: thirteen guards and a table of denied lints added (825), then the scoreboard, the ratchet, the separate `wire` and `vectors` jobs and the mutation machinery removed (826; `beta` has five required checks: `Build (ubuntu-latest)`, `Test`, `e2e-hermetic`, `lint`, `main-in-beta`), then the guide and the pages (828: `CLAUDE.md` is one screen). 37 hermetic scenes.
- **In flight on `beta`**: the pin's next move, on draft pull request 787: the wallet library at the commit its captain named (its post record: what the store knows of a payment's posts; and its one judgment of who holds a store), still on `bsv-rs` 0.11.3; then two reads. Parked drafts: 736 (#692) and 690 (#659), which need a rebase.
- **bsv-tracker**: `main` `9aa29ce8`, 0.9.0, on crates.io since 2026-12-26 (the cut landed as one merge commit, on the owner's word). `beta` `4fc0015`, 0.10.0-beta.1. Its issue 80 is open for one sentence in the Hosts list, ruled by the owner: a host counts a re-offer only when a broadcaster answered and did not take.

**Next, in this order.**

1. The pin (787), then the wallet library's later commits as its captain names each (#746's remaining boxes, #745, #765).
2. When the key library's next minor is published: the wallet library moves to it and names a commit; this wallet ports once, with that pin, and takes one posting pass at a time for a store; the tracker's `beta` moves to that minor too.
3. Registry pins back, the first prerelease of this line since 0.19.0-beta.10, a soak, then 0.19.0 on the owner's word. Before the cut: the differential against `main` with its table in the cut's pull request (`RELEASING.md`), `tools/mutation-floors`, and the mainnet gate. #753 closes at that prerelease.
4. After the cut: the `hardening` milestone (the spend path's speed, throughput, many wallets in one process, the desktop app).

**Waiting on the owner.** Nothing he must type today. Before the next prerelease's tag he is asked about three things he reserved: the hold's upgrade pass (a store change); the count of wallets in the production store, since a store that ever met a second root key is refused by this line until #765 is closed; and a dry run of `reconcile-outputs` on a copy of that store. The cut of 0.19.0 is his.

**What a captain opening this cold must know.**

- `CLAUDE.md` is the rules, one screen. This page is the state. Read both, then the captain's memory file.
- Few GitHub events: one pull request a piece of work, one handoff update a day inside a pull request that lands anyway, no issue for a thing found and fixed the same day. What needs the owner is an issue labelled `needs-john`.
- Run no build of `beta` on a store that ever met a second root key: it is refused as a store of several wallets, by design, and #765 is the road for its owner.
- Nothing of ours lands resolving `bsv-rs` below 0.11.2. A note of that library for its consumers is read only through a hazard lane.
- Until the cut, a layer below is named by `branch = "beta"` with no `rev` and no `version`; the commit lives in the committed locks (two: a change that names a dependency moves `fuzz/Cargo.lock` too). A tag is refused while a lock holds a git source.
- The beta merge queue lands by rebase: a branch behind `beta` is rebased onto it, never merged with it. A merge to `beta` closes no issue: close it by hand, with its exit.
- `main`'s copy of `cache-beta.yml` runs against `beta`'s tree: a change to `beta`'s `lint` job needs that file picked to `main`. `beta-born` can be run by hand before a push (`.github/ci/lines.sh`).
- Every brief says: commit after each part. A lane whose login ends has its commits in its worktree and is continued from there. Builders: one on the Studio, one of this seat's on the box.
- A security defect is a private advisory, never an issue, until its release is out; its fix stays local until then. No public text of ours says what another implementation has not fixed.
- The stand-up prompt for this seat is `~/bsv/standup/bsv-wallet-cli.txt`. The captain's running record is its memory file `seat-opened-2026-12-24.md`.
