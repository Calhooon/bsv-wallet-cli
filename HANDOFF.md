# HANDOFF: bsv-wallet-cli, with bsv-tracker's beta line

State as of 2026-12-25 04:20Z. This page is one screen of current state. It is replaced, never added to. The history is `docs/HANDOFF-LOG.md`.

**What is going on.** The owner opened this seat on 2026-12-24 for the tracker first (issue 45 of Calgooon/epoch): bsv-tracker's stable release 0.9.0, then this wallet's move to the three new lines below it, then this wallet's 0.19.0. On 2026-12-25 a stable security patch went out ahead of all of it.

**Where each line stands.**

- **bsv-wallet-cli `main`**: `c76892ea`, 0.18.14, on crates.io since 2026-12-25. It is the lock alone (`serde_json` 1.0.157, `ecdsa` 0.17.1, `pin-project-lite` 0.2.19); advisory GHSA-h287-727p-f2jj. Nothing in flight.
- **bsv-wallet-cli `beta`**: still pins three published prereleases. Its locks hold `serde_json` 1.0.157 and its manifests carry that floor (#749). The prereleases 0.19.0-beta.1 to beta.10 are named in the advisory; the fixed prerelease is the first one after the move (one cut from today's tip would ship `respend --cancel` and its store columns one prerelease before the move deletes them). Drafts parked: 736 (#692) and 690 (#659; it lands with the move).
- **The move**: draft pull request 744, branch `move/0.19`: `bsv-rs` 0.11.2 from the registry, the wallet library and the tracker by `branch = "beta"` with the commit in the lock. Lane 1 (the port; `respend` refused by name) has two clean reads. Lane 2 (the receive door and the money rows) is built; both reads said fix, and the fix round is running. One test is red on purpose and belongs to lane 3 (`sendWith`).
- **bsv-tracker `beta`**: `78d5d010`. It requires `bsv-rs` `"0.11.2"` and carries the door on a take (`Params::doors`), the rule that a verdict never names its own subject, the pace function, compact version 3, and its release pages. It is not published.

**Next, in this order.**

1. The fix round on lane 2, then its two reads.
2. The tracker's door proven in this host by tests (a draft stacked on 744), then bsv-tracker 0.9.0: the version commit, the cut, the tag. Not before 04:00Z on 2026-12-26.
3. Lane 3 of the move (`sendWith` answered, the deny template, the locks); the ratchet's three length counts dropped in a pull request of its own; then 744 lands as one pull request.
4. #746 (before a payment's coins come free), #752 and #753 (a body is read only after its caller is judged).
5. At the wallet library's cut: the pins return to the registry, this wallet's doors get their tests for what that cut carries (#745, #746), then 0.19.0.

**Waiting on the owner.**

- #751: the cut of this repository's own rules, on one page.
- bsv-tracker issue 80: whether a re-offer that drew no answer counts toward the end of a received payment's hold.
- Still to be filed, when its pull request is green: the one merge commit on bsv-tracker's `main` that its cut needs.
- Before the next prerelease's tag: the hold's upgrade pass, a store change he reserved, with a count on a copy of a real store.

**What a captain opening this cold must know.**

- Nothing of ours lands resolving `bsv-rs` below 0.11.2. A note of that library for its consumers is read only through a hazard lane.
- Until the cut, a layer below is named by `branch = "beta"` with no `rev` and no `version`; the commit lives in the committed lock, and the package that names a git edge carries `publish = false` (bsv-stack-lean, `docs/DECISIONS-2026-10-19.md`, 31.15). A tag is refused while a lock holds a git source.
- `respend` is refused and no command replaces it: a payment a broadcaster took is held until the wallet library can replace it. This wallet builds no asker of its own for a released payment's proof; the wallet library's pass asks, under `daemon` alone.
- Builders: one on the Studio. The box takes no lane while a LOW fleet loop runs. A launcher that is stopped can leave `builders/.slot` behind in the captain's folder; remove it.
- Code that can lose money, leak a secret or corrupt stored data is read twice before it lands, the second read on another model. A security defect is a private advisory, never an issue, until its release is out.
- The stand-up prompt for this seat is `~/bsv/standup/bsv-wallet-cli.txt`. The captain's running record is its memory file `seat-opened-2026-12-24.md`. The plans are in the captain's folder on the lane volume (`trk-090/plan.md`, `cli-019/plan.md`, `cli-019/wayout-plan.md`, `cli-019/rules-cut.md`).
