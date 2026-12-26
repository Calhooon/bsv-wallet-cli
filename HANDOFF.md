# HANDOFF: bsv-wallet-cli, with bsv-tracker's beta line

State as of 2026-12-26 07:35Z. This page is one screen of current state. It is replaced, never added to. The history is `docs/HANDOFF-LOG.md`.

**What is going on.** The owner opened this seat on 2026-12-24 for the tracker first (issue 45 of Calgooon/epoch): bsv-tracker's stable release 0.9.0, then this wallet's move to the three new lines below it, then this wallet's 0.19.0. The move has landed and the pin has moved twice since. Stable 0.18.15 went out on 2026-12-26. The tracker's cut waits on the owner's hand.

**Where each line stands.**

- **bsv-wallet-cli `main`**: `21f72c41`, 0.18.15, on crates.io since 2026-12-26: `bsv-wallet-relay` judges a token before it reads a body and bounds what a token, a request and a connection cost it (advisory GHSA-j6fx-3xx6-wmw9; the release's notes open with what a relay's first start after the upgrade does). Nothing in flight. The undo of a bad release is a yank and the next patch.
- **bsv-wallet-cli `beta`**: `1323078b`. On it since the move (#744): the tracker's take door proven in this host by tests (#756); `release-held` waits for a broadcaster that received a payment and never answered (#763, four of #746's six boxes); the pin moved twice (#764, #772): the wallet library at `0e6f2cce`, `bsv-rs` 0.11.3; a store holds one wallet, and every write this wallet makes reads that rule as it begins (no raw writer is named anywhere in the crate; rule A10); the relay's order and bounds (#769, #778), as stable has them; a coin `reconcile-outputs` turned off on a spend that left the chain is offered again, on two providers' clean answers (#770); the spending tests serve a file, as a wallet is served (#775); the link of 0.18.15 (#780); `reconcile-outputs` takes up where its last pass stopped (#771); one order of events in the holds' close step (#773); the spend gate reads only the rows a spend needs (#757: on a store of 100,000 transactions its read went from about 450 ms to about 26 ms, a release build on an Apple M1 Max) and asks the header service for a read's headers together, holding in the process one it was answered (#788: with a header stub 50 ms away, 1,804 ms and 33 requests became 140 ms for a first read and 88 ms with one request for the next in the block); a row that keeps a competitor's proof reads `conflicted` unless our own payment is `mined` (#785); a caller its headers refuse is answered before its body is read, and no body is built before its nesting is counted (#792, a part of #753). 37 hermetic scenes. No prerelease can be tagged while a lock holds a git source: the next one follows the wallet library's cut.
- **In flight on `beta`**: #794 (another writer of a beaten payment's word comes under #785's rule) and the two test issues #766 and #776, each a lane. Parked drafts: 787 (#746's first box: it lands with the pin's next move), 736 (#692) and 690 (#659), which need a rebase and their tests' writes moved to the counted roads.
- **bsv-tracker `beta`**: `0712ca78`, the version commit of 0.9.0. Its cut is pull request 86 into `main`, green.

**Next, in this order.**

1. bsv-tracker 0.9.0: the owner's one merge of its pull request 86, then the tag (from 04:00Z on 2026-12-26).
2. The pin's later moves, as the wallet library names each commit, with this wallet's tests for what it carries: its post record (#746's first box, and `release-held`'s guard then reads it in place of history notes); a user that holds nothing is no wallet (#765: this wallet's wrong-key tests then plant a stranger that holds a transaction); its fee function; a received payment presented again after its hold ended (#745); the proof of a payment released earlier (#746's fifth box).
3. #794; #766 and #776 (tests); #782 (the relay's follow-ups); #793 (the header memory and a header service whose copies disagree); 690 and 736 rebased and landed. #753 closes at the next prerelease. #790 waits on the owner's ruling and nothing is built on it before.
4. At the wallet library's cut: registry pins back, the first prerelease of this line since 0.19.0-beta.10, then 0.19.0.

**Waiting on the owner.**

- bsv-tracker issue 87: one merge commit on its `main` (the words: `merge the tracker cut`). With it 0.9.0 ships without stating which re-offers a host counts (its issue 80 stays open for his ruling).
- #751: the cut of this repository's own rules, on one page (`yes cut`).
- #790: whether a competitor that is named but not yet proven holds the change of the payments built on the beaten one. With no answer the program stays as built, and the README then says so in a sentence.
- The lane pool's logins: several ended on 2026-12-25 and 12-26 and only he can sign them in again (`cca login <account>`); a lane placed on an ended login stops mid-work.
- Before the next prerelease's tag: the hold's upgrade pass, a store change he reserved; the count of wallets in his production store, since a store that ever met a second root key is refused by this line until #765 is closed; and a dry run of `reconcile-outputs` on a copy of that store, for the coins its new phase would offer again.

**What a captain opening this cold must know.**

- Run no build of `beta` on a store that ever met a second root key: it is refused as a store of several wallets, by design, and #765 is the road for its owner.
- Nothing of ours lands resolving `bsv-rs` below 0.11.2. A note of that library for its consumers is read only through a hazard lane.
- Until the cut, a layer below is named by `branch = "beta"` with no `rev` and no `version`; the commit lives in the committed lock, and the package that names a git edge carries `publish = false` (bsv-stack-lean, `docs/DECISIONS-2026-10-19.md`, 31.15). A tag is refused while a lock holds a git source.
- This wallet builds no asker of its own for a released payment's proof; the wallet library's pass asks, under `daemon` alone. A competitor's proof for a beaten payment is asked for by this wallet's own close step, on a bound.
- The bearer never stands in for an origin: every served caller is judged by its own origin.
- The beta merge queue lands by rebase: a branch behind `beta` is rebased onto it, never merged with it. A merge to `beta` closes no issue: close it by hand, with its exit. The ratchet counts duplicated tokens across the crate, so a branch under the record alone can be over it once a neighbour lands: rebase the next in line and run `tools/ratchet --check` before it is queued. The record is lowered once, at a quiet point with nothing in flight, never inside a pull request that others wait behind (the tree stood 259 tokens under it on 2026-12-26).
- `beta` has two committed locks: a change that names a dependency in `Cargo.toml` moves `fuzz/Cargo.lock` too (`cargo metadata --manifest-path fuzz/Cargo.toml --format-version 1 --offline --locked` is the check).
- On `main`, a version commit may add lines to `CHANGELOG.md` and lose none: a correction of an entry rides the pick whose `beta` commit made it. `beta-born` can be run by hand before a push (`.github/ci/lines.sh`).
- Every brief says: commit after each part. A lane whose login ends has its commits in its worktree and is continued from there.
- Builders: one on the Studio. The box takes no lane while a LOW fleet loop runs. A launcher that is stopped can leave `builders/.slot` behind in the captain's folder; remove it.
- Code that can lose money, leak a secret or corrupt stored data is read twice before it lands, the second read on another model. A security defect is a private advisory, never an issue, until its release is out; its fix stays local until then.
- No public text of ours says what another implementation has not fixed.
- The stand-up prompt for this seat is `~/bsv/standup/bsv-wallet-cli.txt`. The captain's running record is its memory file `seat-opened-2026-12-24.md`. The plans are in the captain's folder on the lane volume (`trk-090/plan.md`, `cli-019/plan.md`, `cli-019/depth-source.md`, `cli-019/wayout-plan.md`, `cli-019/rules-cut.md`).
