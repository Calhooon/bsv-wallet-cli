# NORTH STAR: bsv-wallet-cli

**Born 2026-10-23 (#77, under the epic #106); cut to its why on 2026-12-27 (#751).** Why this wallet is built the way it is, and what it is measured against. The rules for every task are `CLAUDE.md`; how a release is made is `RELEASING.md`.

## Why

The wallet is one of the stack's nine machines; its definition is the stack's wallet charter with its Lean specification (`~/bsv/bsv-stack-lean/docs/charters/wallet.md`, `lean/Wallet.lean`), and this binary is a host of that machine. The programme (#106, the owner's word of 2026-10-23: "sky is the limit") makes the host fast, large and self-improving: a spend in milliseconds from a wallet of a hundred thousand coins, a thousand tenants in one process, proven-coin spends that never stall when every outside service is down, while it changes hosts and speed and never the machine. Speed without proof is how a wallet loses money, so nothing autonomous is safe before the oracle (Phase 0): the gate that proves, on every change, that nothing broke. Every design choice is held to the stack's six tests, T1 to T6 (`~/bsv/bsv-stack-lean/docs/BSV-NORTH-STAR.md` lines 25 to 36; the wallet's own weighing in `docs/charters/wallet.md` section 8, line 165; a lane names the tests its choices pass, `~/bsv/bsv-stack-lean/docs/lanes/l2-README.md` line 6 at d6dd2bf). They are cited here, not restated.

## The bar

- The bar is the owner's, six points in this order when they pull apart: right and safe; the person using it; simple; fast; cared for; cheap to run.
- Until 0.19.0 is cut (the owner, 2026-12-26): nothing new lands on `beta` unless it loses money, leaks a secret or corrupts a store.
- What comes after the cut is the `hardening` milestone on GitHub: that milestone is the queue, and the epic is #106.

*Update rule (the stack's): delete the sentence you falsify, re-stamp the date, never a banner over a wrong line.*
