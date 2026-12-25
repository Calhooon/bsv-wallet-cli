# HANDOFF: bsv-wallet-cli, with bsv-tracker's beta line

State as of 2026-12-25 12:00Z. This page is one screen of current state. It is replaced, never added to. The history is `docs/HANDOFF-LOG.md`.

**What is going on.** The owner opened this seat on 2026-12-24 for the tracker first (issue 45 of Calgooon/epoch): bsv-tracker's stable release 0.9.0, then this wallet's move to the three new lines below it, then this wallet's 0.19.0. The move has landed. The tracker's cut waits on the owner's hand.

**Where each line stands.**

- **bsv-wallet-cli `main`**: `c76892ea`, 0.18.14, on crates.io since 2026-12-25 (the lock alone; advisory GHSA-h287-727p-f2jj). Nothing in flight.
- **bsv-wallet-cli `beta`**: `e237fd15`. THE MOVE HAS LANDED (#744): `bsv-rs` 0.11.2 from the registry; the wallet library and the tracker by `branch = "beta"` with the commit in the lock. `respend` is refused; a held received payment is answered as the reference's review-actions error; a `sendWith` is answered for the origin that prepared the payment; a payment beaten by a competitor has a hold of its own until the competitor's proof is at `SPEND_DEPTH`. 1,371 tests, 37 hermetic scenes. No prerelease can be tagged while a lock holds a git source: the next one follows the wallet library's cut. The prereleases 0.19.0-beta.1 to beta.10 are named in the advisory; run none without `AUTH_TOKEN` beside a browser.
- **Drafts on `beta`**: 756 (the tracker's take door proven in this host by tests; needs a rebase onto the landed move); 736 (#692) and 690 (#659), parked, both need a rebase.
- **bsv-tracker `beta`**: `0712ca78`, the version commit of 0.9.0. Its cut is pull request 86 into `main`, green.

**Next, in this order.**

1. The lane on #746 (before a payment's coins come free: the guard and sentences at `release-held`, the served `createAction`'s inline retire).
2. bsv-tracker 0.9.0: the owner's one merge of its pull request 86, then the tag, not before 04:00Z on 2026-12-26.
3. The pin's move, when the wallet library names its commit: ten tests that put two users in one store on purpose, the words for a shared store at start, and this wallet's tests for what that library's cut carries (#745, #746's first box).
4. 756's rebase and landing; #752 and #753 (a body is read only after its caller is judged); #755; #757 (a number for the spend gate's read on a release build).
5. At the wallet library's cut: registry pins back, the first fixed prerelease, then 0.19.0.

**Waiting on the owner.**

- bsv-tracker issue 87: one merge commit on its `main` (the words: `merge the tracker cut`). With it 0.9.0 ships without stating which re-offers a host counts (its issue 80 stays open for his ruling).
- #751: the cut of this repository's own rules, on one page (`yes cut`).
- Before the next prerelease's tag: the hold's upgrade pass, a store change he reserved.

**What a captain opening this cold must know.**

- Nothing of ours lands resolving `bsv-rs` below 0.11.2. A note of that library for its consumers is read only through a hazard lane.
- Until the cut, a layer below is named by `branch = "beta"` with no `rev` and no `version`; the commit lives in the committed lock, and the package that names a git edge carries `publish = false` (bsv-stack-lean, `docs/DECISIONS-2026-10-19.md`, 31.15). A tag is refused while a lock holds a git source.
- This wallet builds no asker of its own for a released payment's proof; the wallet library's pass asks, under `daemon` alone. A competitor's proof for a beaten payment is asked for by this wallet's own close step, on a bound.
- The bearer never stands in for an origin: every served caller is judged by its own origin.
- Builders: one on the Studio. The box takes no lane while a LOW fleet loop runs. A launcher that is stopped can leave `builders/.slot` behind in the captain's folder; remove it.
- Code that can lose money, leak a secret or corrupt stored data is read twice before it lands, the second read on another model. A security defect is a private advisory, never an issue, until its release is out; its fix stays local until then.
- No public text of ours says what another implementation has not fixed.
- The stand-up prompt for this seat is `~/bsv/standup/bsv-wallet-cli.txt`. The captain's running record is its memory file `seat-opened-2026-12-24.md`. The plans are in the captain's folder on the lane volume (`trk-090/plan.md`, `cli-019/plan.md`, `cli-019/depth-source.md`, `cli-019/wayout-plan.md`, `cli-019/rules-cut.md`).
