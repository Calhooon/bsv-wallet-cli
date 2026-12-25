# HANDOFF: bsv-wallet-cli, with bsv-tracker's beta line

State as of 2026-12-25 00:40Z. This page is one screen of current state. It is replaced, never added to. The history is `docs/HANDOFF-LOG.md`.

**What is going on.** The owner opened this seat on 2026-12-24 for the tracker first (issue 45 of Calgooon/epoch): bsv-tracker's stable release 0.9.0, then this wallet's move to the three new lines below it, then this wallet's 0.19.0.

**Where each line stands.**

- **bsv-wallet-cli `main`**: `ee0382f0`, 0.18.13, on crates.io. Nothing in flight.
- **bsv-wallet-cli `beta`**: still pins three published prereleases (`bsv-wallet-toolbox-rs =0.14.0-beta.10`, `bsv-rs =0.9.0-beta.10`, `bsv-tracker =0.9.0-beta.10`). Two pull requests are parked as drafts: 736 (#692; one more round is briefed) and 690 (#659; it lands with the move).
- **bsv-tracker `beta`**: `8536a667`. It requires `bsv-rs` `"0.11.2"` and carries the door on a take (`Params::doors`, `State::retaken()`), the rule that a verdict never names its own subject, the pace function with its 53 rows, and compact version 3. It is not published: until its 0.9.0, a consumer pins it by `rev`.

**Next, in this order.**

1. A trial build of this wallet on the three new lines (`bsv-rs` `"0.11.2"`; the wallet library's beta by `rev`; the tracker's beta by `rev`), which sizes the move from the compiler and writes its plan.
2. This wallet's move, in the lanes of that plan. What the tracker's tag needs from it comes ahead of the rest: the pace's rows and the door's rows replayed at this host, and the scenario of a payment ended by count, presented again and taken, against a stubbed broadcaster.
3. bsv-tracker 0.9.0: its pages (a north star, one short guide, a security page), an exit written on each open issue, then the tag.
4. This wallet's 0.19.0.

**Waiting on the owner.** One ruling: whether a re-offer that drew no answer counts toward the end of a received payment's hold (bsv-tracker issue 80; the wallet library's issue 1007). The tracker's texts state neither count until he answers, and that issue closes before its 0.9.0.

**What a captain opening this cold must know.**

- Nothing of ours lands resolving `bsv-rs` below 0.11.2. A note of that library for its consumers is read only through a hazard lane.
- The wallet library publishes no prerelease before its cut: its beta is pinned by `rev`, and the pin moves once more. On that line `respend` is refused by name before its first write; a person's ways out of a stuck payment are `abortAction` and a retire once every status source says it does not know the payment.
- A layer below is pinned by commit, never by a published prerelease, until the cut (bsv-stack-lean, `docs/DECISIONS-2026-10-19.md`, 31.15).
- Builders: one on the Studio, three on the box, two of this captain's at once. A launcher that is stopped can leave `builders/.slot` behind in the captain's folder; remove it.
- Code that can lose money, leak a secret or corrupt stored data is read twice before it lands, the second read on another model.
- The stand-up prompt for this seat is `~/bsv/standup/bsv-wallet-cli.txt`. The captain's running record is its memory file `seat-opened-2026-12-24.md`. The tracker's plan and this wallet's are in the captain's folder on the lane volume (`trk-090/plan.md`, `cli-019/plan.md`).
