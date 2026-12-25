# HANDOFF: bsv-wallet-cli, with bsv-tracker's beta line

State as of 2026-12-25 17:04Z. This page is one screen of current state. It is replaced, never added to. The history is `docs/HANDOFF-LOG.md`.

**What is going on.** The owner opened this seat on 2026-12-24 for the tracker first (issue 45 of Calgooon/epoch): bsv-tracker's stable release 0.9.0, then this wallet's move to the three new lines below it, then this wallet's 0.19.0. The move has landed and the pin has moved once since. The tracker's cut waits on the owner's hand.

**Where each line stands.**

- **bsv-wallet-cli `main`**: `c76892ea`, 0.18.14, on crates.io since 2026-12-25 (the lock alone; advisory GHSA-h287-727p-f2jj). Nothing in flight.
- **bsv-wallet-cli `beta`**: `4dda4e96`. On it since the move (#744): the tracker's take door proven in this host by tests (#756); `release-held` waits for a broadcaster that received a payment and never answered, and the served `createAction` retires a refused payment at once only when every broadcaster refused it (#763, four of #746's six boxes); THE PIN MOVED (#764): the wallet library at `ce9d53cd`, `bsv-rs` 0.11.3. With that library a store holds one wallet: a store of several is not opened, a root key that is not the store's is refused before a row or setting is changed, and a served door that meets either answers 409 `CONFLICT`. 37 hermetic scenes. No prerelease can be tagged while a lock holds a git source: the next one follows the wallet library's cut.
- **In flight on `beta`**: a lane on #755 (a coin `reconcile-outputs` turned off comes back when its spend left the chain); its pull request is a draft when it reports. Parked drafts: 736 (#692) and 690 (#659), both need a rebase.
- **bsv-tracker `beta`**: `0712ca78`, the version commit of 0.9.0. Its cut is pull request 86 into `main`, green.

**Next, in this order.**

1. bsv-tracker 0.9.0: the owner's one merge of its pull request 86, then the tag, not before 04:00Z on 2026-12-26.
2. #755's two reads and landing; then #752 and #753 (a body is read only after its caller is judged); #757 (a number for the spend gate's read on a release build).
3. The pin's later moves, as the wallet library names each commit, with this wallet's tests for what it carries: its fee function; its post record (#746's first box, and `release-held`'s guard then reads it in place of history notes); a received payment presented again after its hold ended (#745); a second row that holds nothing (#765); the proof of a payment released earlier (#746's fifth box).
4. 690 and 736 rebased and landed; #767 (seventeen direct writes do not pass the one-wallet count); #766 (a flake).
5. At the wallet library's cut: registry pins back, the first prerelease of this line since 0.19.0-beta.10, then 0.19.0.

**Waiting on the owner.**

- bsv-tracker issue 87: one merge commit on its `main` (the words: `merge the tracker cut`). With it 0.9.0 ships without stating which re-offers a host counts (its issue 80 stays open for his ruling).
- #751: the cut of this repository's own rules, on one page (`yes cut`).
- Before the next prerelease's tag: the hold's upgrade pass, a store change he reserved; and the count of wallets in his production store, since a store that ever met a second root key is refused by this line until #765 is closed.

**What a captain opening this cold must know.**

- Run no build of `beta` on a store that ever met a second root key: it is refused as a store of several wallets, by design, and #765 is the road for its owner.
- Nothing of ours lands resolving `bsv-rs` below 0.11.2. A note of that library for its consumers is read only through a hazard lane.
- Until the cut, a layer below is named by `branch = "beta"` with no `rev` and no `version`; the commit lives in the committed lock, and the package that names a git edge carries `publish = false` (bsv-stack-lean, `docs/DECISIONS-2026-10-19.md`, 31.15). A tag is refused while a lock holds a git source.
- This wallet builds no asker of its own for a released payment's proof; the wallet library's pass asks, under `daemon` alone. A competitor's proof for a beaten payment is asked for by this wallet's own close step, on a bound.
- The bearer never stands in for an origin: every served caller is judged by its own origin.
- Builders: one on the Studio. The box takes no lane while a LOW fleet loop runs. A launcher that is stopped can leave `builders/.slot` behind in the captain's folder; remove it.
- Code that can lose money, leak a secret or corrupt stored data is read twice before it lands, the second read on another model. A security defect is a private advisory, never an issue, until its release is out; its fix stays local until then.
- No public text of ours says what another implementation has not fixed.
- The stand-up prompt for this seat is `~/bsv/standup/bsv-wallet-cli.txt`. The captain's running record is its memory file `seat-opened-2026-12-24.md`. The plans are in the captain's folder on the lane volume (`trk-090/plan.md`, `cli-019/plan.md`, `cli-019/depth-source.md`, `cli-019/wayout-plan.md`, `cli-019/rules-cut.md`).
