# HANDOFF: bsv-wallet-cli, with bsv-tracker's beta line

State as of 2026-12-27 14:06Z. This page is one screen of current state. It is replaced, never added to. The history is `docs/HANDOFF-LOG.md`.

**What is going on.** The owner opened this seat on 2026-12-24 for the tracker first (issue 45 of Calgooon/epoch). That part is done: bsv-tracker 0.9.0 was released on 2026-12-26. What is left is this wallet's 0.19.0. On 2026-12-26 the owner froze the 0.19 line: until 0.19.0 is cut, nothing new lands on `beta` unless it loses money, leaks a secret or corrupts a store; the `hardening` milestone waits until after the cut. On 2026-12-27 the stable patch 0.18.17 was released, with its advisory.

**Where each line stands.**

- **bsv-wallet-cli `main`**: `9225ec8c`. The stable release is 0.18.17 (tag on `9225ec8c`, crates.io 2026-12-27: the wallet's server, `serve-fleet`, the inspector and the relay are served by one loop with bounds of its own on the connections it holds, and speak HTTP/1.1 alone; advisory GHSA-9fg2-9rmm-42jc; `CHANGELOG.md`'s "Upgrading" note is for whoever runs a proxy in front of the wallet). The gate ran once on the released tree before it was public: the connections' door run against the release build, the relay's door run, the mainnet e2e 23 of 23.
- **bsv-wallet-cli `beta`**: this page's own pull request (the link of 0.18.17) lands on `48c09989`; version 0.19.0-beta.10 in the manifest, the last prerelease on crates.io. Since the screen of 2026-12-27 00:48Z: the one serving loop (829; the stable line picked it). No prerelease carries it yet: the 0.19 prereleases through beta.10 are named in the advisory as affected, and a tag is refused while a lock holds a git source. 37 hermetic scenes.
- **In flight on `beta`**: draft pull request 787, the pin (the wallet library at the commit its captain named, still on `bsv-rs` 0.11.3). Its reads grew it into one rule on every road of this wallet that can end a payment or free a coin of it: nothing is ended or freed while the payment, or one built on it, may still be mined by a broadcaster's doing; and nothing is left that nobody can end. The rule is a table test (every road, by every state of a payment and of what is built on it) and a second table of exits. It is in its twelfth round; it lands on two clean reads in a row, the second on another model. Parked drafts: 736 (#692) and 690 (#659).
- **bsv-tracker**: `main` `9aa29ce8`, 0.9.0, on crates.io since 2026-12-26. `beta` `4fc0015`, 0.10.0-beta.1. Its issue 80 is open for one sentence in the Hosts list, ruled by the owner: a host counts a re-offer only when a broadcaster answered and did not take.

**Next, in this order.**

1. 787 to its two clean reads, then it lands. Its upgrade rule is fixed in its brief: an upgrade takes nothing from a person that they could spend the day before, and opens no hold on their history.
2. The stable patch 0.18.18: the stable line's share of 787's rule (picks of its commits, fitted to `main`, which has no holds), and this wallet's gate keeping a coin whose line has a failed ancestor off the offer. Where a release of the wallet library is pinned under it, the two are run together at this wallet's door before the tag.
3. The hold for a named competitor, brought to the stack's ruling of 2026-12-27 (its issue 264): its own pull request on `beta` after 787; it blocks the cut.
4. The wallet library's later commits as its captain names each (#746's remaining boxes, #745, #765). When the key library's next minor is published: the wallet library moves to it and names a commit; this wallet ports once, with that pin, and takes one posting pass at a time for a store; the tracker's `beta` moves to that minor too.
5. Registry pins back, the first prerelease of this line since 0.19.0-beta.10 (it carries the serving loop, so the advisory's second range gets its patched version), a soak, then 0.19.0 on the owner's word. Before the cut: the differential against `main` with its table in the cut's pull request (`RELEASING.md`), `tools/mutation-floors`, and the mainnet gate. #753 closes at that prerelease.
6. After the cut: the `hardening` milestone (the spend path's speed, throughput, many wallets in one process, the desktop app). Three things for it from the serving loop's rounds: a door that tells another connection when the one it told is slow to leave; a request's head judged by its own length once parsed; accepting ahead of the places.

**Waiting on the owner.** Nothing he must type today. Before the next prerelease's tag he is asked about what he reserved: the hold's upgrade pass (a store change), with the count of payments 787's rule would hold at a first pass on a copy of the production store (its rule says none); the count of wallets in the production store, since a store that ever met a second root key is refused by this line until #765 is closed; and a dry run of `reconcile-outputs` on a copy of that store. The cut of 0.19.0 is his.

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
- On a shared host a lane runs four test threads at the most, counting everything it runs, and keeps its scratch files in a folder of its own name; a container's storage goes on the lane volume, never the internal disk. The serving loop's scenes run one at a time (`.config/nextest.toml`, one group; one lock a test binary).
- The stand-up prompt for this seat is `~/bsv/standup/bsv-wallet-cli.txt`. The captain's running record is its memory file `seat-opened-2026-12-24.md`.
