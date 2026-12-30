> The captain's log through 2026-11-29, kept as written, with later entries added at its end; the current state is `HANDOFF.md` at the repository's root.
# HANDOFF

The captain's record of the wave in flight. Re-orient from this file and
`cca runs --project bsv-wallet-cli --open` after any restart.

## Wave of 2026-10-21: #44, the store's single writer

**The issue.** Calhooon/bsv-wallet-cli #44: a seat daemon's served
`/createAction` answered 400 `database is locked (code 517)`
(SQLITE_BUSY_SNAPSHOT). The toolbox's store opens one sqlx pool over the WAL
file; every write transaction opens with a deferred `BEGIN`, reads under a
snapshot, then writes after another pooled connection (the monitor's proof
task) committed. `busy_timeout` never applies to 517. The `SpendingLock`
serialises createAction against createAction only.

**The design (the owner's go of 2026-10-21).** Five layers, each a rule the
code enforces:

1. One writer by construction: the store owns a writer pool of one
   connection (every transaction `BEGIN IMMEDIATE`) and a reader pool under
   `PRAGMA query_only=ON`. In-process writers queue on the pool's fair async
   acquire. `busy_timeout` stays as the wall against out-of-process writers.
   The `SpendingLock` stays (it spans the guard's hold plus createAction).
2. The rule is lint: `StorageSqlx::write_tx()` and `writer()` are the only
   write paths; `Pool::begin` is a clippy disallowed method in both repos.
3. No network await under the write lock: createAction's BEEF verification
   moves before `BEGIN`; every other transaction audited.
4. The belt, typed: the toolbox's `Error::StoreBusy { code }` (Display
   `Store busy: sqlite code N`) for SQLite 5/6/517; the CLI answers 503
   `STORE_BUSY` with `Retry-After: 1`, never 400. An IMMEDIATE transaction
   fails only at `BEGIN`, so a 503 means nothing was written.
5. Proof: a deterministic 517 reproduction in the toolbox, a monitor-vs-
   createAction soak test in the CLI (fails on toolbox 0.10.0, passes after),
   the full suites, clippy `-D warnings`, cargo deny, e2e once.

**The owner's word of 2026-10-21, later:** bsv-rs is ours, so the typed error
goes end to end: the toolbox's `WalletInterface` impl erases every error into
`bsv_rs::Error::WalletError(String)` today (toolbox `wallet.rs` ~1020-1077);
bsv-rs gains `Error::WalletBusy`, the toolbox maps `StoreBusy` to it in a
`From` impl, the CLI matches the variant (no string match), and the SDK's
HTTP client maps a 503 back to it. A new variant on the exhaustive `Error`
enum is breaking: bsv-rs 0.8.0, so bsv-tracker and the toolbox repin too (the
lock rule: one bsv-rs per lock).

**Sequence.** bsv-rs 0.8.0 first; then bsv-tracker repin (0.8.0) and toolbox
0.11.0 (the writer plus the `From` impl, bsv-rs 0.8.0) together; then the CLI
0.16.0 pinning all three. The CLI's nine transaction sites need the toolbox's
API. LOW gets the belt after the CLI
release; LOW re-runs its FLEET-REPIN hand on the new binary.

### The stack's rules that bind this wave (read 2026-10-21 from ~/bsv/bsv-stack-lean)

- **The SDK reads the status word, never the HTTP code** (`docs/BSV-NORTH-STAR.md`
  section 5). So bsv-rs's http_json client must map the BODY's code
  (`STORE_BUSY`, or whatever word the wallet charter names) to `WalletBusy`;
  the 503 and `Retry-After` are the transport's courtesy, not the signal. The
  lane's commit 8be73fb maps on the 503 alone: a fix after its review.
- **Every incident becomes a scenario in the corpus before it becomes a fix**
  (`docs/WHAT-THIS-IS.md` section 3, the handoff loop); a fix that does not
  change a matrix cell is not a fix. #44 needs a witness scenario under
  `corpus/scenarios` and a row in the wallet or storage charter (the stack
  captain lands it; this captain drafts the scenario and the ask).
- **A claim without a run is labeled as such**; evidence is a log at a path.
- **Releases**: a PR per change with the required checks green on its head,
  linear history, zero approvals, publish from the tag by trusted publishing
  (each repo's RELEASING.md); the stack keeper records pins in `stack.toml`
  and the dependabot loop carries the repin.
- **Exhaustive enums** (`docs/RULINGS-2026-10-09.md:32-36`): a variant added to
  an exhaustive public enum is one minor through the gate AND the enum made
  `#[non_exhaustive]`. bsv-rs's `Error` and the toolbox's `Error` are both
  exhaustive today; the fix lanes add the attribute with the variant.
- **Caret in libraries, exact in deployables** (`docs/RULINGS-2026-10-12.md:58`):
  the toolbox and the tracker declare bsv-rs by caret (a new line is a
  minor), the CLI pins exact with a committed lock. Who lands bsv-rs: the
  stack runs the lane and lands end to end, the bump and the CHANGELOG
  heading in the PR, the tag equals the manifest (`:453,457`). The stack
  keeper stamps `stack.toml` (stale at L1 today; the re-stamp is owed).
- **The door is one step** (`lean/Wallet.lean:105-108,339-350`): a refusal
  changes no state; `onCreate` locks every input, appends the action and adds
  the coins in one step. `ReleaseOnlyOnEvidence` (`:568-577`): a coin goes
  from `locked(t)` to free only when `t`'s word became abandoned, rejected or
  conflicted. So the toolbox lane's undo must be indistinguishable from a
  refused create (nothing visible remains), and the crash window's leftover
  (an `unsigned` row with locked inputs and no BEEF) is the model's `unknown`
  action, abortable, with no rule on who finds it. **Option B, preferred if
  the review bears it out:** keep the BEEF build inside the lock but make it
  local by construction (stored proofs and the host's headers only; the
  provider fetch leaves createAction, it is the backstop's job and already a
  finding, #39), so the door stays one step and there is no undo and no
  window. Decide on the review's answer to its questions 1 and 5.
- **Nearest precedents for the answer's shape**: 503 when the server could
  not decide and a retry may clear it (`conformance/README.md:77-88`); the
  payment middleware's 503 `ERR_PAYMENT_UNAVAILABLE` when its store throws
  (`docs/RULINGS-2026-10-12.md:453`); the SDK's typed 429 carrying the wait
  (`lean/Sdk.lean:102-112`, `rateLimited_carries_wait`). No rule names
  `STORE_BUSY` or a wallet door's status map: the wallet charter gains the
  row with this wave.
- **No scenario covers store contention** (`maps/events.json` has no such
  event; nearest cells `storage_split`, `race`). The witness exists as the
  CLI's soak test (fails on toolbox 0.10.0); the corpus scenario and the
  charter row are drafted for the stack captain after the reviews.
- **The six tests** (T1 scale to T6 executable) hold for this design: no
  scan, no explorer, no operator switch; the rule is in the store's
  construction and a replayed test.

**Attribution note (the tracker lane's finding):** lane commits were briefed to carry `Co-Authored-By: Claude Fable 5.1` while the lanes ran on Opus 5.5; from here a lane's brief says to name the model that ran it. The captain's own commits keep the Fable line.

**The owner's word of 2026-10-21 on models:** review and design lanes of this
wave run on Opus 5.5 (`--model opus`); the launcher's Fable default is not
needed. Code lanes already landed on Opus.

**Two gaps the scenario's Boundary found in toolbox 02727dd (for the toolbox
fix lane, with the review's findings):**

- **A busy after the commit is a false promise.** At 02727dd createAction
  commits the allocation, then assembles the BEEF unlocked; a failed assembly
  is undone in a second transaction. If the assembly's own error is a store
  busy (another process past busy_timeout), the daemon would answer 503
  "nothing was written" over a committed allocation. Either the door is one
  step again (option B) or busy is classified only for a failure at BEGIN,
  never after a commit.
- **The writer pool's acquire ceiling.** sqlx's pool acquire timeout (30 s by
  default) yields a pool error that is not StoreBusy and that the belt does
  not name. A writer not acquired is a busy that wrote nothing: classify it
  so, and bound the wait on purpose (the acquire timeout is the store's
  ceiling, set and documented).

**LOW's word of 2026-10-21 18:0xZ (captain-bsv-low, cross-session):** #44 hit
LOW three times today on three different 0.15.0 seats, each within seconds of
a monitor tick, none with a concurrent createAction (the evidence is LOW's
comment on the issue). The owner's word to LOW: no workaround on their side;
the fleet re-pins the day a release carries the fix. Replied: nothing
pinnable yet, the belt branch is not the fix, the CLI 0.16.0 is the pin, the
version and sha go to LOW the minute the tag publishes, and a fleet hand the
same hour is the field proof.

**The contract word (LOW's second message, bsv-low #828):** LOW's stake driver
keeps its in-flight guard on every 5xx (other wallets answer 5xx after a
broadcast), so the body word `STORE_BUSY`, exact, is the whole contract: on
it LOW takes the promise, clears the intent and retries after Retry-After,
bounded. The CLI writer lane and the 0.16.0 release notes carry the word
exact, the shape `503`, `Retry-After: 1`, `{"code":"STORE_BUSY","message"}`,
and cite bsv-low #828 beside #44.

**Two gaps the captain found in his own F1 brief (2026-10-21), for the
re-review and a follow-up lane if cli44-toolbox-fix2 misses them:**

- A dry run uncovered only because other callers' in-flight reservations hold
  the coins is not insufficient funds: the call waits a bounded time for
  those reservations to release (they release on return), re-picks, and if
  still uncovered refuses StoreBusy (MovedUnderUs or a reason of its own),
  never InsufficientFunds. A test: eight coins, nine concurrent callers, the
  ninth answers busy or done, never insufficient funds.
- The BEEF built from stored bytes down to a stored proof is uncapped (the
  reviewer: bounded only by how often the backstop stores proofs). Either a
  documented bound with a refusal naming the depth, or the monitor's
  guarantee that every held coin's ancestry reaches a stored proof within N
  blocks (the backstop's charter), stated and tested; not silence.

**LOW's land condition (third message, 2026-10-21; FIX-828 not sound until it
holds):** the CLI's spend gate runs `restore` AFTER the toolbox's createAction
has posted (`src/spend_gate.rs` run_held: hold, the door, restore), so a busy
there would be a STORE_BUSY that follows a broadcast, and LOW would re-stake.
Condition: STORE_BUSY only when nothing was posted or written; any fault after
the post keeps its own word; expose Retry-After in CORS; the word in no 4xx.

**The captain's decision (read: spend_gate.rs 834-916; the toolbox branch's
`ChangePick::Within { allowed }` at create_action.rs 2369-2372 already
restricts the allocation to a named id set):** the hold-and-restore is itself
a shortcut and is retired, not re-coded.
- Toolbox (a third lane on `lane/cli44-toolbox`, after fix2): an OFFER: an
  inherent `Wallet::create_action_offering(args, originator, offer: &[i64])`
  (the WalletInterface method unchanged) threading the host's offered output
  ids into create_action_internal, where the dry-run pick and the locked
  `Within` set are intersected with the offer; an empty offer with a required
  change input refuses insufficient funds (the host's listing stays the
  refusal's source); a test that a coin outside the offer is never allocated
  under concurrency.
- CLI (the writer lane): `run_held` becomes one call with the offer; `hold`,
  `restore`, `spend_gate_holds` and STALE_HOLD_SECS go; a one-time
  `restore(None)` at daemon start clears holds a 0.15 daemon left, then the
  table is unused (a note in the CHANGELOG). The rule record
  (`spend_gate_actions`, the allowPending word) rides as an action LABEL the
  toolbox writes inside its one transaction; `underRule` is read from the
  label; no CLI write after the door. STORE_BUSY only on the door's
  `WalletBusy` or a pre-door busy of the gate's own read or write; every other
  fault keeps its word and status; `Access-Control-Expose-Headers: Retry-After`;
  the word in no 4xx body; the belt's string match replaced by the typed match.

**E2E prep for the 0.16.0 release (2026-10-21):** the e2e harness deps and
Playwright's chromium installed under tests/e2e; no daemon on :3320 or :3322
right now; the funder wallet (`e2e-funder/`, 0.15.0 binary at
`~/bsv/targets/bsv-wallet-cli-0150/release/bsv-wallet`) holds 14,227 sats, a
run funds 50,000 by default (FUND_AMOUNT) and must come back but for fees: a
top-up from the main wallet is the owner's call (asked). The run happens ONCE,
on the repinned release binary. The funder daemon runs on :3320 on the 0.16.0
binary (pid 91957, log /Volumes/Lanes/out/bsv-wallet-cli/cli44-e2e/funder-daemon.log)
with CHAINTRACKS_URL=https://rust-chaintracks.dev-a3e.workers.dev, the
production header service the other daemons use (api.calhouninfra.com answered
521 on 2026-10-21; the memory corrected). The harness's spawned wallets inherit
the environment: export CHAINTRACKS_URL before `node tests/e2e/run.js`.

**The funder top-up, blocked on the wallet (2026-10-21, owner's green light
given):** the owner said go; the "main wallet" the memory names (deposit
address 19Xh3PH7exNnBC5mmYVfrBKQnjLyya93vm, identity 034aa446..., the worm's
wallet) holds 19,816,671 sats on chain in 34 UTXOs, but no wallet database on
this Mac or on /Volumes/Lanes carries that identity (every wallet.db scanned by
users.identity_key and by spendable outputs at its hash160), and no .env on the
machine derives it; the checkout's own ROOT_KEY derives
1699U2kLDdU1tyr8DEEYqms5xK9XgscB2K (7,207 sats on chain, the checkout's
wallet.db is empty). The desktop MetaNet wallet on :3321 is the owner's
(registry: never used by tests) and lists no spendable default output. The
bsv-dd wallets in the vault (x402 15.6M, return 38.5M, gifts 4.6M) belong to
that project's captain and were written today. `~/bsv/bob-wallet` is April's
e2e wallet-A (its db says 550,034 spendable; its deposit address holds
5,000,000 on chain the db does not know). The minimum fund amount is 50,000:
scenario 22 (rapid-internalize-spend) needs 10 x 5,000 and scenario 03 sends
15,000, so FUND_AMOUNT cannot be lowered. The ask to the owner: either send
~100,000 sats to the funder's address 1DgDKDU4cxMekmj8ZrQKmXEVutPuHjybpX from
wherever the main wallet lives now (the funder imports it with `fund <beef>` or
the courier `receive <txid>`), or name a wallet on this machine the captain may
spend from. No spend made.

**The top-up made (2026-10-22 01:36 UTC, on the owner's word "you do it" and
"port 3321 works too"):** the owner's desktop MetaNet wallet on :3321 paid
100,000 sats to the funder's deposit address by a plain `/createAction`
(txid 4617addc6a9ee7264ca3c8b749bc7856079f663c32b3e1f7225f2ff85ea8bec8, vout 0,
broadcast by the desktop wallet, GorillaPool ARC accepted the funder's
re-announce; TAAL answered an error on the same bytes). The funder daemon was
stopped, `fund <atomic beef> --vout 0` internalized it on the 0.16.0 binary,
the daemon restarted (pid 30944, same log). Funder balance 114,227 sats, the
100,000 unmined; the gate offers a received coin only at `mined`, depth 1, so
the e2e run waits for the funder's own proof record (proven_txs) of that txid,
not the explorer's word. bob-wallet was reconciled in dry-run only (13 of its
22 rows unknown to the chain; nothing applied, nothing spent from it).

**The e2e runs of 2026-10-22 (the harness was stale, not the wallet):**
run 1 (01:49Z, log e2e-run-20261022T014948Z.log): 9/22; every spending
scenario answered 402 "no offerable coin ... offered under allowPending:
received": the test wallet's only coin is the funder's received, unmined
payment, which the 0.15 gate (R1 (d)) holds from a plain spend; the harness
had not run since the gate landed (its last change 2026-04-02). Also `address`
prints two lines now and the harness took both. The harness deleted wallet A
with 50,000 sats in it (teardown removed the dir, key included): LOST.
Fix f2d6fc4: the test wallets' client names allowPending: received on every
createAction, the CLI scenarios pass --allow-pending received, the address is
one line, a failed sweep keeps the dir. Run 2 (01:52Z, log
e2e-run-20261022T015259Z.log): 17/22; from scenario 14 on A's HTTP answers
hung 180 s after each action went through: serve was spawned with stderr on a
pipe nobody read, and the log (bsv_wallet=info,tower_http=info) filled it.
Scenario 15's nosend locked A's 7,563 and the abort never ran; A (0 at the
read) and B (5,000 paid to it, never internalized) were deleted: LOST ~12,563
more. Fix 56b4e2b: the wallet's log goes to serve.log in its dir, the funder's
funding transfer names the word (its coins after a run are the sweeps,
received and unmined), a failed run keeps both dirs. Fix c029d4e: a full run
funds 100,000 (scenario 22 needs 50,000 in A at its start and the earlier
scenarios move ~40,000 out of A; the April runs funded ~300,000), and the run
refuses when the funder cannot cover it; CLAUDE.md updated. Losses in all:
~62,563 sats of the owner's, named here. LOW told STOP after run 1; nothing
tagged.

**The second top-up (02:03Z) is UNSIGNED on the desktop wallet:** the
request for another 100,000 exceeded the MetaNet client's per-origin spending
allowance (its "Renew spending permission" actions), the client waits on a
prompt on the owner's screen, the HTTP request timed out at 120 s. No second
request was sent (approving the prompt would sign the first). A watcher polls
the funder's address for the payment; on arrival: stop the funder daemon,
`receive <txid>`, restart. The funder holds 50,772 (all three coins offerable
under the word); run 3 needs 101,000.

**The top-up prompt overnight (02:03Z to 10:10Z, 2026-10-22):** no approval
came. Learned: the MetaNet client holds an unsigned action only while the HTTP
request that asked for it stays connected; when the request times out
client-side the action drops off `listActions` (the count fell 8027 to 8026
each time), so the two "disappearances" of the top-up were the captain's own
timeouts, not a dismissal by the owner. A held-open request spends nothing
until the owner clicks the client's spending-permission prompt; the captain
re-posted it three times (30 min, 6 h, 6 h), one pending at a time, never two.
The chain watcher on the funder's address saw nothing over 150 minutes; the
funder's address holds 10,000 (old) and 36,658 (B's sweep, height 972119), its
4,114 own change sits on a derived address: 50,772. At 10:10Z one request is
pending on the desktop wallet, held to 16:10Z; LOW on the stop (record 1041);
run 3 not started.

**Run 3 (2026-10-22 10:55:57Z, log e2e-run-20261022T105557Z.log under
/Volumes/Lanes/out/bsv-wallet-cli/cli44-e2e/): 22 of 22 PASS.** The owner
approved the desktop wallet's prompt at 10:55Z (a "Renew spending permission"
action signed; the held-open top-up errored on a stale reference in the
client, a fresh request then signed at once: ee7423ed…, 100,000 to the funder,
couriered in by `fund`, funder 150,772). The run exited 1 on its budget line
only: wallet B's full sweep (70,405 of 70,705) was refused "need 70724, have
70705" (the 300-sat fee margin was 19 short for a 13-input sweep), the halving
retry swept 35,202 and left 35,360 in B's kept dir. The 13 "coins held back"
in that refusal are B's own spent inputs (locked by its earlier txids), not
gate holds: all of B's balance was offered. The captain drained B back to the
funder (5d355f65…, 34,985 after a 375 fee, `--allow-pending received`) and
the funder received it: 148,830. Spent by the run: 1,942 sats, within the
5,000 budget. Harness fix (this commit): the sweep retry reads the refusal's
"need N, have M" and retries short by exactly that; the budget judges spent
sats apart from stranded ones and names stranded sats as their own failure.
No Rust changed; the e2e gate is met.

**Tagged and published (2026-10-22 11:1xZ to 11:3xZ):** PR 46 rebase-merged
(main 5e3264b, the branch deleted); `v0.16.0` annotated on that commit and
pushed; release run 39768248997 success; crates.io bsv-wallet-cli 0.16.0;
the GitHub release carries the three binaries. LOW got the tag message with
items 1 to 4 and the green light (msg 0ce601ad…); #44 (already closed by the
merge) got the evidence comment. The local main had 54 unpushed HANDOFF-only
commits (the captain's journal, every line of it present in the release
branch's HANDOFF but three superseded ones): saved on branch
`handoff-journal-local` (7512a45), local main reset to origin/main.

**The stack's scenario landed (the stack captain, 11:1xZ):** lane/cli44-scenario
acc2d10 is on the stack's main as 07180d1 (picked as 806338e); the two red
generated-doc legs were drift, re-rendered at the pick; 32 PASS at the
landing; the worktree and branch removed. The four asks (S9, the busy hosting
row, R8 (a)/(i), the events row (a)) are with the owner as options; the word
comes through the stack captain. A second bsv-rs finding from the scenario's
Boundary, beside the BEEF-order one above: bsv-rs 0.8.0 keys WalletBusy on
the HTTP 503 alone (http_json.rs, the SERVICE_UNAVAILABLE branch), so a
proxy's 503 in front of a wallet that never ran reads as the wallet's promise
that nothing was written; the proposed rule reads the body's word STORE_BUSY
(and ERR_SERVER_BUSY). Both findings belong to a bsv-rs 0.8.1, which would
move this crate's pin.

## The bsv-rs 0.8.1 wave and CLI 0.16.1 (2026-10-22, 11:4xZ to 15:1xZ)

**The defect and the ruling.** bsv-rs 0.8.0 judged the atomic BEEF rule by wire
position (the Lean's NL-1 Tip: the subject the last raw transaction, every other
entry spent by a later one) in both readers; BRC-95 states a graph rule; the
TypeScript SDK 2.x writer emits a raw unproven ancestor after the proven
transaction that spends it (the bsv-dd x402 refunds wallet C refused, P0-65).
The owner ruled, on the stack's DECISIONS-2026-10-19.md section 10 and epoch
channel line 1044 (12:03Z, "yes to all 3"): (a) the graph rule, BRC-62's
ordering clause kept; (c) example_atomic_parent reads unrelatedTransaction;
(d) BRC-95 vectors upstream. A second question from the review: the current
TypeScript reference (ts-stack 4d0ea63, sdk 3.x) cuts the graph at each
proof, refusing the shape the ruled rule accepts; the owner kept the rule
(13:23Z, line 1046, "I agree with your recommendation"): readers follow every
raw ancestor, the writer emits the closure cut at proofs as TS 3 and Go do.
Settled on the ruled text's letter with the stack keeper: the refusal names
the earliest entry, by the trie order, the walk from the subject does not
reach (the Lean's walk).

**bsv-rs 0.8.1.** Lane lane/atomic-graph (code, Opus): PR 72, four commits
(c1837d1 the graph rule in both readers, one predicate; eda49f5 the review's
folds: TS 3's cut stated, the two TS-3-refused vectors `intended`, the
edge set only under a subject, a BSC2 cursor read as BSC3; 55404b6 the atomic
writer emits the BRC-95 closure; bf46677 the refusal names the earliest
unreached entry, the edges kept per raw entry under a subject, spec_size and
work pins moved to the Lean's own numbers at 3bb286e). Review lane (Opus):
RELEASE WITH FIXES, 6 findings, all folded; its proof that 0.8.1 accepts a
superset of 0.8.0 (0.8.0's stream tests pass but for the moved words).
Verified downstream before the tag against the PR's head: this crate's suite
446/0 (the CLI pins bsv-rs exactly, so the patch needed the pin moved to
0.8.1 in the throwaway), the toolbox 0.11.0 suite 1,191/0 (CI's commands).
Merged (rebase), tagged v0.8.1 at bf46677, release run 39795082316 success,
crates.io 0.8.1 at 14:40Z. The stack's BEEF door runner re-ran on it: every
structural verdict agrees, the three ruled words included (wrong_subject
278, unrelated 278, example_atomic_parent 521). Downstream to re-check when
they move to 0.8.x: bsv-messagebox-cloudflare-public's beef_door.rs tip_of
hard-checks the cursor magic (BSC3 now carries the input count and the
edges); pinned =0.7.0 so nothing broke.

**CLI 0.16.1.** PR 48 (one commit bf0634f: the pin =0.8.1, CHANGELOG, README,
lock; no code), rebase-merged, tagged v0.16.1, release run 39799648326
success, crates.io 0.16.1 at 15:08Z, three binaries. LOW and the stack keeper
have the tag messages; the bsv-dd captain told wallet C moves off 0.15.0.
The e2e harness binary link moved to ~/bsv/targets/bsv-wallet-cli-0161.

**Upstream, on the owner's green light ("you have the green light for that"),
from the Calgooon account:** bsv-blockchain/BRCs#350 (BRC-95's two readings,
a wording proposed: membership through every raw ancestor, sufficiency up to
the proofs); ts-stack#1320 (the 3.x reader refuses the 2.x writer's bytes;
2.x accepts and writes unrelated entries; mergeRawTx's reversed txid; no
corpus vectors) since bsv-blockchain/ts-sdk is archived; go-sdk#384 (no
unrelated rule at all); the corpus PR ts-stack#1321 (vectors/sdk/transactions/
atomic-beef.json, 8 vectors registered in META.json under BRC-95 and BRC-62,
validator 78 files / 6,714 vectors clean; PARITY_MATRIX.json is generated and
untouched).

**LOW's loop 43 question (13:5xZ), resolved by LOW with no defect:** two fleet
seats answered 402 while holding a fat pool; every coin was unproven after a
69-minute block gap, their payouts received without the word and their own
hops chained, so the only offerable coin was the last hop's change, under the
stake. The gate's rule is 0.15.0's unchanged (hold_reason: own made change
offered under SPEND_OWN_CHANGE=1 with no ancestry condition; a received
pending coin needs the word; a headers fault holds every coin). The fleet's
RUST_LOG excluded bsv_wallet, which is why the 402's held list (WARN
"request error" at bsv_wallet::server::handlers, one line per held coin; the
body's `held`) was not in its logs; LOW adds bsv_wallet=info and records the
body. The toolbox's "stored ancestry is incomplete; picking again without it"
is a different door, answered 409 UNSPENDABLE_COIN, never 402.

**LOW's four asks at the tag (bsv-low record 1037, 2026-10-21):** items 2 and 4
answered in the interim (lock figures 0.11.0 / 0.8.0 / 0.8.0; the upgrade rule
verified: no migration between toolbox 0.10.0 and 0.11.0, the CLI's tables
unchanged since 0.15.0, the one first-open write is `heal_holds` when
spend_gate_holds has rows, rollback to 0.15 clean but for underRule on
0.16-made allowPending actions); items 1 (tag, sha, crates.io) and 3 (tests
added since 30bb1f060, expected none) go the minute the tag exists.

**A bsv-rs finding relayed by the owner (2026-10-21, from the bsv-dd x402
captain):** the in-memory BEEF structure check in bsv-rs refuses the TypeScript
SDK's order (proven transactions first, unproven ancestors after) as
UnrelatedTransaction while the streaming reader accepts the same bytes; the fix
belongs in bsv-rs (judge the atomic rule on the graph, not wire position). That
captain carries the fix in their queue; recorded here because 0.16.0 pins
bsv-rs 0.8.0, which has the defect, and a 0.8.1 would move the pin.

### Lanes

| lane | repo | class | state | brief |
|---|---|---|---|---|
| cli44-toolbox | bsv-wallet-toolbox-rs (`~/bsv/bsv-wallet-toolbox-rs`, worktree cli44-toolbox, on the box) | code | DONE: `box/lane/cli44-toolbox` at 02727dd (second attempt; the first ended with no commit) | pool() is the reader (10 conns, query_only), writer() one conn, write_tx() BEGIN IMMEDIATE, Pool::begin a clippy disallowed method; 15 transaction sites and ~186 single-statement writes moved; Error::StoreBusy { code } for SQLite 5/6; create_action now checks BEEF roots before BEGIN, commits the allocation, builds the BEEF unlocked, undoes on failure (a half state: an unsigned row without input_beef between commit and build; the review must weigh it); tests/store_write_lock_tests.rs (6) + 4 lock-ordering tests; cargo test 1136 pass 35 ignored; clippy, fmt, deny green; log at /Volumes/Lanes/out/bsv-wallet-toolbox-rs/cli44/cargo-test.log |
| cli44-toolbox-review | bsv-wallet-toolbox-rs (on the box, Opus) | review | DONE 2026-10-21: merge with fixes F1 to F3; a design call on createAction | the store-wide part is right and fixes #44. F1 `#[non_exhaustive]`. F2 the undo's failure returned StoreBusy over a committed allocation (false promise). F3 the undo is not a refused create: labels, tags, baskets survive; inputs restored to spendable=1 regardless; the sequence moves. F4 code 6 is never transient: StoreBusy should be 5 only; sqlx PoolTimedOut (30 s default) is not StoreBusy. F5 a test checks Display only. F6 (predates) find_or_insert_output_basket reads on the reader inside the write tx: two outputs to one new basket fail. F7 (predates) the public allocate_change_input has no guard. F8 the CLI's tests write through pool() and set busy_timeout on one reader: the CLI writer lane moves them. Q1: the crash leftover is recovered by FailAbandonedTask/abort_abandoned after 5 min (counts as abandoned), but the undo path itself cannot be read as a machine step. Q2: option B is not local by construction (the CLI's FallbackChainTracker caches 1000 positive heights in memory; a miss is HTTPS), so the reviewer recommends option B with a bound: fetches out, tracker cache-first with a 2 s deadline, a timeout a refusal. Q3 all 280 writes on the writer. Q6 no non-DB await under any lock. 7 mutations each caught; 517 repro 20/20. fmt, clippy, tests 1136/0/35, deny green. Logs /Volumes/Lanes/out/bsv-wallet-toolbox-rs/cli44-review/ |
| cli44-toolbox-fix | bsv-wallet-toolbox-rs (worktree cli44-toolbox, on the box) | code | DONE: four commits over 02727dd, tip 87d3d43 on `lane/cli44-toolbox` | 49a90bf F1 non_exhaustive, F4 StoreBusy = code 5 only + the writer's acquire ceiling 5 s (STORE_BUSY_CEILING_MS), F5; 5147df6 F6 the basket read on the transaction; 89184eb F7 the guarded claim (the race test fails 3/3 without it); 87d3d43 OPTION B, the preferred shape: candidates picked and their proofs checked against the tracker before the lock, one BEGIN IMMEDIATE allocating only the checked set, a moved store rolls back and re-checks once then refuses, no undo, no provider fetch in createAction (a missing ancestor refuses naming the txid), the success response equal to main's in a masked scratch comparison; 7 tests added, the undo test replaced by a_beef_failure_refuses_with_nothing_written; mutations caught; cargo test 1144/0/35, clippy, fmt, deny green; two literal /tmp dumps moved to temp_dir. Caveat it raised: a reader-pool timeout also reads as StoreBusy (fixed by the follow-up). Logs /Volumes/Lanes/out/bsv-wallet-toolbox-rs/cli44/ |
| cli44-toolbox-sdk | bsv-wallet-toolbox-rs (the studio worktree `/Volumes/Lanes/worktrees/bsv-wallet-toolbox-rs/cli44-toolbox`) | code | DONE: four commits, tip bef4d43 on `lane/cli44-toolbox` (bba6130 bsv-rs 0.8.0 caret, one in the lock; 576ed44 the typed path, From impl, the erasure sites replaced; 1a8aede the writer-only timeout rule; bef4d43 CHANGELOG for 0.11.0) | its note to read: 'signAction no longer aborting on a busy store' (the second review judges it) |
| cli44-toolbox-review2 | bsv-wallet-toolbox-rs (on the box, Opus) | review | DONE 2026-10-21: DO NOT RELEASE, two reasons | (1) the box saw only 02727dd..87d3d43: the SDK lane's four commits lived only in the studio worktree (the captain pushed `lane/cli44-toolbox` to origin after; every lane now fetches origin first). (2) F1 HIGH: concurrent createActions pick the same best coin in the dry run; losers retry once then refuse InsufficientFunds (402) on a funded wallet: 2 of 4 refused at 87d3d43, 4 of 4 succeed at 02727dd, 1 of 4 on main (the #44 bug). F2 MED a pre-checked coin with incomplete ancestry refuses the whole action, text blames inputBEEF (400). F3 MED PoolTimedOut from any pool was busy at 87d3d43 (1a8aede claims the fix; unseen). F4 begin/commit non-busy text moved to 'SQLx error' (host 500 to 400). F5 at 87d3d43 signAction wrapped and aborted on busy (576ed44 claims the fix; unseen). F6 pre-check writes (root-check records, demotion, default basket) survive a refusal: legal evidence steps, wording 'the action writes nothing'. F7 listOutputs also still fetches. Option B otherwise one step: one write_tx, the pick bounded to the pre-checked set, moved-store detection complete but for a header move (main's window too), two pre-checks at most; the masked response diff identical; the longer raw chain is valid BRC-62, uncapped. Mutations: each caught by one test; none catches F1. Checks at 87d3d43 green. Evidence /Volumes/Lanes/out/bsv-wallet-toolbox-rs/cli44-review2/ |
| cli44-toolbox-fix2 | bsv-wallet-toolbox-rs (on the box) | code | DONE: six commits, tip c443eff pushed to origin (90e07a5 StoreBusy { reason }; 610225e the in-flight reservation + MovedUnderUs; 9c10e69 the pre-check skips an unbuildable coin, 'Unspendable coin:' refusal (host 409 recommended); b827bda begin/commit prefixes; 516195e createAction's processAction busy not aborted; c443eff CHANGELOG) | 1165/0 and 1270/0 with full; clippy, fmt, doc, deny green; six mutations red. THE CAPTAIN'S FINDING: 516195e breaks the contract for createAction (WalletBusy with the create step committed and coins locked); 610225e sends an unread root to MovedUnderUs (not honest: the header service did not answer). Both go to fix3. The lane's open question (the reference in the busy message) is moot once the door is one transaction |
| cli44-toolbox-fix3 | bsv-wallet-toolbox-rs (on the box) | code | DONE: five commits, tip d0efed5 pushed (54090b5 the one-transaction door via create_action_at_door + a local signer closure, process_action_writes on the open connection; 4080d44 the post-broadcast rule, marker post_broadcast_status_write_failed, SendWaitingTask heals; 37c455f an unread root refuses 'Service error: ... at height h'; 108335a the offer create_action_offering; d0efed5 docs) | 1173/0 and 1278/0; clippy, fmt, deny, doc clean; ten mutations caught. Unverified by the lane: the internalizeAction post-broadcast site has no injected-busy test; the StorageClient (remote storage) fallback uses separate steps with an abort (busy there is 'Storage error:', never WalletBusy) |
| cli44-toolbox-review3 | bsv-wallet-toolbox-rs (second attempt on the box, Opus) | review | DONE 2026-10-21: RELEASE WITH FIXES (F1 required) | F1 HIGH abort_action.rs:233: after the root's abort commits, retire_poisoned_descendants acquires the writer; a busy there is WalletBusy after a committed write (a repeat then fails, descendants half-retired). F2 MED the ninth caller: a dry run short only because of others' in-flight reservations answers InsufficientFunds (the captain's own flagged gap, confirmed by probe). F3 internalize's post-broadcast site untested (mutation m14 survives). F4 the locked-set offer check never decides (m15 survives; defense in depth). F5 the door's commit non-busy text now 'Database error:' (CHANGELOG). F6 the raw ancestry runs through unmined own change (SPEND_OWN_CHANGE=1) to the first stored proof: a stated guarantee + a filed follow-up, not a blocker. The door holds (Q1), the post-broadcast rule holds at all three sites (Q2), outcomes honest but F2 (Q3), texts unchanged but F5 (Q5), 15 mutations 13 caught. Checks all green. Report /Volumes/Lanes/out/bsv-wallet-toolbox-rs/cli44-review3/REPORT.md |
| cli44-toolbox-fix4 | bsv-wallet-toolbox-rs (the studio) | code | DONE: four commits, tip 24db2ad pushed (e1ae38e F1: a busy retirement after the root's abort commit is the abort's success, marker post_commit_retire_failed, ReviewStatusTask retires the descendants, retire_one_poisoned writes the request status first; d1d7cea F3 the internalize test + hook; 26761ff F2 StoreBusy { InFlight }, immediate, never InsufficientFunds, nine-on-eight 8/8; 24db2ad CHANGELOG/docs) | 1179/0 and 1284/0; clippy, fmt, deny, doc green; three mutations caught. The audit: every other door clean. The F6 follow-up FILED: Calhooon/bsv-wallet-toolbox-rs #40 (the monitor guarantee, measured) |
| cli44-toolbox-review4 | bsv-wallet-toolbox-rs (on the box, Opus) | review | DONE 2026-10-21: RELEASE WITH FIXES | F1, F2, F3, F5, F6 hold; the audit redone: every door OK but one. G1 MED (contract): acquireCertificate commits the certificate row then writes each field separately (wallet.rs:2451/2472; certificate_issuance.rs:760/777, the latter after the HTTP exchange with the certifier): a busy at a field insert answers WalletBusy with the row committed and no fields; the repeat hits UNIQUE; the certificate is stuck. Fix: one write_tx for the certificate and its fields (preferred) or not_busy at the sites. G2 LOW-MED: review_status check 4 reads chain evidence for the root only: a spender carrying a mined word is retired (the unfail canary recovers it later); skip the root when any descendant has evidence. G3 a proven descendant repeats a log line every pass. G4 the req-before-status reorder has no test (m4 survived). G5 'wrote nothing' is absolute while the pre-check's idempotent read-check/proof-cache writes exist. G6 doubleSpend roots acceptable. Checks green; nine-on-eight 30/30; 6 of 7 mutations caught. Evidence /Volumes/Lanes/out/bsv-wallet-toolbox-rs/cli44-review4/ |
| cli44-cli-writer | bsv-wallet-cli (on the box) | code | DONE: nine commits + a DEV ONLY patch commit, tip 6a05e73 pushed to `origin/lane/cli44-cli-belt` (476aa34 every write on the writer: 11 transactions, 19 production writes, 67 test seeds, clippy bans Pool::begin; abe7f1a the offer, hold/restore gone, heal_holds once in server::run; fdec089 the label spend-gate:received-pending, record_rule/fill_txid gone; a3f5d1e the typed 503/409/CORS, the substring belt deleted; e01ed16 the soak live, 300 rounds zero errors x4; 7b5d6cc --json busy; 65e003d README/CHANGELOG; 49cb1ff a NULL-reference fix; 6a05e73 the patch) | workspace 431/0, integration 57/57, clippy, fmt, deny green. Waits for toolbox 0.11.0 on the index (never appeared in 30 min, as expected). Its notes to check: the broadcast follow-up still writes after the door (a fault there must never be the call's error: the review checks); 503 at every door on the typed busy; reconcile_outputs.rs keeps its own pool (autocommit only) |
| cli44-cli-review | bsv-wallet-cli (on the box, Opus) | review | DONE 2026-10-21: RELEASE WITH FIXES | F1 the pin must carry fix4 (abort's post-commit busy, InFlight). F2 MED split's post-broadcast internalize `?` loses the txid. F3 MED respend's post-post `?`s lose the replacement txid. F4 LOW-MED the rule label is forgeable by a caller (underRule, respend allow_received). F5 follow-up writes lack a marker. F6 heal_holds only in serve/daemon. F7 the lazy offer never retries on Unspendable coin. F8 docs (counts, scope, #828, the post-broadcast half). F9 info: PoolTimedOut from the reader counts as busy; THE DAEMON OPENS TWO STORES ON ONE FILE (its writers queue on SQLite's busy handler, not one fair pool); an offer above ~32k coins exceeds SQLite's variable limit. The CLI's own paths keep the contract (Q1: the follow-up's failures never the call's error; Q2 the typed rule's origin exact). Soak 3/3 (68k to 91k writer commits, 0 failed); the old witness fails 3/3 at round 1 on 0.10.0. Checks green. Report /Volumes/Lanes/out/bsv-wallet-cli/cli44-cli-review/REPORT.md (the box) |
| cli44-cli-fix | bsv-wallet-cli (the box) | code | DONE (second attempt): ten commits ee24e67..fcec3c8 + the patch 9eec737 (now at toolbox c5c341d), pushed with --force-with-lease | F2 to F7, F9a (writer-only PoolTimedOut), F9c (OFFER_CAP 16384 largest), F9b REDONE: store::open_shared opens the file once, the Wallet gets the store, the Monitor and the chain feed Arc::new(store.clone()), the test fails with two opens; the old two-stores commit dropped. workspace 445/0, integration 57/57, clippy, fmt, deny green, soak 104,727 commits 0 failed, all on c5c341d. Logs /Volumes/Lanes/out/bsv-wallet-cli/cli44-cli-belt/ (the box) |
| cli44-cli-review2 | bsv-wallet-cli (on the box, Opus) | review | DONE 2026-10-21: RELEASE AS IS on a =0.11.0 pin carrying c5c341d; three LOW | D1 a test gap (the daemon's second open for the Wallet is caught by nothing); D2 reconcile_outputs still opens the file a second time; D3 coins past the 16384 cap are neither offered nor listed in a refusal. INFO: the Monitor and the Wallet share one services slot (the Wallet's wins); mixed versions on one file unsupported (the heal); two println in tests. The ten fix commits each answer their finding; workspace 445/0, integration 57/0, clippy, fmt, deny; soak 59,213 commits 0 failed; the label strip, the double open in open_shared and the widened PoolTimedOut mutations caught. Report /Volumes/Lanes/out/bsv-wallet-cli/cli44-cli-review/delta/REPORT.md (the box) |
| cli44-cli-fix2 | bsv-wallet-cli (on the box) | code | DONE: four commits 13cf006, f401c0e, 625bf71, 3c3d9bb + the patch d9e3ad1 (at toolbox c5c341d), pushed | D1 the include_str! tests (daemon_tenant one open_shared; no command opens the file beside its store; init/tick/ui once each); D2 reconcile-outputs on the store's writer; D3 the refusal names the capped coins (AppError's refusal boxed for clippy); the mixed-versions note; workspace 448/0, integration 57/57, clippy, fmt, deny; both mutations fail their tests. THE CLI BRANCH IS COMPLETE pending the =0.11.0 repin; the release PR's review covers these four commits and the repin |
| cli44-cli-belt | bsv-wallet-cli (worktree cli44-cli-belt) | code | DONE: `lane/cli44-cli-belt` at e0ff758 | the soak reproduction fails on toolbox 0.10.0 by round 4 in every run (517 in half the runs, code 5 in the rest, both from the deferred BEGIN), committed `#[ignore]`; 503 STORE_BUSY + Retry-After 1 in `AppError::classify`; integration 57/57, clippy clean |
| cli44-bsv-rs | bsv-rs (`~/bsv/bsv-rs`, worktree cli44-bsv-rs off origin/main 00a7bf4 v0.7.2) | code | DONE: `box/lane/cli44-bsv-rs` at 8be73fb, not pushed; NO CHANGELOG entry in the commit (the release PR must add it) | `Error::WalletBusy { detail, retry_after_ms }` (Display `wallet busy: {detail}`), http_json client maps 503 to it (delta-seconds to ms, HTTP-date None); 5 integration + 3 unit tests; wire has no busy code (TS 5/6/7, Go none) so unchanged; fmt, clippy, doc, wasm32, wallet-only green; `cargo deny` fails on origin/main too (no deny.toml there, a separate PR) |
| cli44-bsv-rs-review | bsv-rs (on the box, Opus, trifinlabs) | review | DONE 2026-10-21: merge with fixes F1 to F4 | F1 HIGH the client keyed on the 503 alone and cannot parse the daemon's real body (`code` is `Option<u8>`, a string code falls through); fix: the body's word (STORE_BUSY, ERR_SERVER_BUSY) decides at any status, a 503 without it stays WalletError. F2 HIGH `#[non_exhaustive]` on Error (the 10-09 ruling). F3 the doc states the server's promise, not a fact. F4 the CHANGELOG's breaking paragraph and two false parity claims (the TS client does not carry the text; the TS toolbox edge does answer ERR_SERVER_BUSY). F5 LOW doc the unbounded Retry-After. The wire has no busy code (TS 5/6/7, Go none): unchanged. fmt, clippy, doc, wallet-only, wasm32 green; full suite not run by the review |
| cli44-bsv-rs-fix | bsv-rs (worktree cli44-bsv-rs, `--reuse`) | code | DONE: 546f2ae on `lane/cli44-bsv-rs` | F1 to F5 applied; the 10 busy tests: 5 fail with the branch disabled, 8 of 10 fail on 8be73fb; fmt, clippy, doc, wallet-only, wasm32, full suite 3,335/0/131 green; no downstream exhaustive match on the SDK's Error (grepped by the captain) |
| release bsv-rs 0.8.0 | bsv-rs | captain | PR #71 green on every check (6 test suites, clippy, fmt, docs, msrv, vectors, secrets, unused deps), MERGED (rebase) and tagged `v0.8.0` 2026-10-21; the release workflow (run 39645450451) completed success; crates.io carries 0.8.0 (the index read 17:5xZ) | the consumers repin to `"0.8"` (toolbox, tracker) and `=0.8.0` (CLI) once the index carries it |
| cli44-scenario | bsv-stack-lean (worktree `/Volumes/Lanes/worktrees/bsv-stack-lean/cli44-scenario`, Opus) | design | DONE in substance: `lane/cli44-scenario` at acc2d10 (the lane exited while `make check` still ran, no REPORT; the commit stands) | the scenario (md + json), the README row, storage charter S9 proposed, the wallet hosting row proposed, R8 asked with the recommendation (a) busy as a host answer outside the machine, (i) the body word is the busy, ERR_SERVER_BUSY read as busy too; the events ask: option (a) a new wallet-group event row. FOR THE STACK CAPTAIN TO LAND: its `make check` in the worktree (record `docs/records/20261021-170414-make-check.txt`, still running at 17:4xZ) has the Lean leg green and 40 PASS, with two generated-doc legs red (the divergence report and the public audit re-render: the funnel rule, re-render and land together; whether the lane's rows or drift from origin/main caused them is the stack captain's read). Its Boundary section found two gaps in the fix under review, folded below |
| cli44-tracker-repin | bsv-tracker (on the box) | code | DONE: ee22107 on `lane/cli44-tracker-repin` | bsv-rs "0.8.0" caret, the lock's one bsv-rs; no match on bsv_rs::Error anywhere; test --locked, the vectors, clippy, fmt, doc, wasm32, +1.88 check, deny all green; CHANGELOG Unreleased, README header on ^0.8 |
| release bsv-tracker 0.8.0 | bsv-tracker | captain | PR #25 green on the five checks (+ msrv, secrets), MERGED (rebase) 3cb9e40, tagged `v0.8.0`; release run 39647546150 success; crates.io carries bsv-tracker 0.8.0 (2026-10-21) | |
| cli44-toolbox-fix5 | bsv-wallet-toolbox-rs (the studio) | code | DONE: 5d62af8 pushed | StorageSqlx is Clone: the pools cloned, every other field one shared Arc (field table in its report); five tests incl. a Wallet and a Monitor over one store 300 rounds no busy, and opened-twice (two writers, SqliteBusy after the timeout) vs shared (one writer, the second waits); 1289/0 with full; clippy, fmt, deny, doc green. Its own finding: the settings/identity/name getters hand out references from inside locks through pre-existing unsafe; mitigated by replace-if-changed; fix6 makes it safe. Next in the CLI: daemon_tenant.rs opens one store and gives the monitor a clone |
| cli44-toolbox-fix6 | bsv-wallet-toolbox-rs (on the box) | code | DONE: six commits, tip c5c341d pushed (1f51041 G1 the certificate and its fields in one transaction, a busy after the certifier's exchange a storage error; 69d88d1 G2; c71f89a G3; a899c44 G4 the reorder's test; 9dab6af G5 wording; c5c341d G7 the getters return owned copies, the unsafe gone) | the lane's report text was not captured (its results monitor timed out after the work); review 5 runs every check |
| cli44-toolbox-review5 | bsv-wallet-toolbox-rs (on the box, Opus) | review | DONE 2026-10-21: RELEASE AS IS | all 16 fields of StorageSqlx shared, nothing assumes uniqueness, no unsafe left in the crate, the trait changed with its 3 implementors; the certificate door one transaction (P3 through a second handle: WalletBusy, nothing stored, the repeat succeeds; matches the TS reference's insertCertificate); check 4 exact (P1, P2, P5). H1 docs: insert_certificate_with_fields is a required trait method (the minor's trait break) unstated. H2 optional: a bounded retry on StoreBusy at the post-exchange insert and the serial in the message. Notes: into_error missing from the CHANGELOG; destroy() through any clone. 1190/0 and 1295/0; fmt, clippy, doc, deny; 9 of 9 mutations caught; repeats 20/20 |
| cli44-toolbox-fix7 | bsv-wallet-toolbox-rs (on the box) | code | DONE: three commits, tip ba9c9be pushed (fb9f856 H1; 0a6ffe5 H2 three tries 250/500 ms, the serial and certifier named; ba9c9be notes) | 1191/0 and 1296/0; fmt, clippy, doc, deny green; the mutation (tries 1) fails the test |
| cli44-toolbox-review6 | bsv-wallet-toolbox-rs (the studio, Opus) | review | DONE 2026-10-21: TAG WITH THESE FIXES | J1 MED the final issuance error doubles 'Storage error:' (not_busy wrapped again at certificate_issuance.rs:815; fix: e); J2 LOW the true worst case is ~16 s in one process, ~31 s across (each try waits the 5 s acquire ceiling): acceptable, reword; J3 LOW the tries assertion compares against the constant (pin 'tried 3 times'). The retry sound (StoreBusy only, after the exchange, around the one transaction), the CHANGELOG complete but J1/J2's words; 1191/0, 1296/0, clippy, fmt, doc, deny |
| cli44-toolbox-fix8 | bsv-wallet-toolbox-rs (on the box) | code | DONE: three commits, tip f60771d pushed (J1, J2, J3 exactly); 1191/0, 1296/0, clippy, fmt, deny, doc; tries=1 fails both tests | THE TOOLBOX BRANCH IS COMPLETE: 31 commits, six reviews |
| release toolbox 0.11.0 | bsv-wallet-toolbox-rs | captain | PR #41: the five required checks green after the captain's one-line CI fix (the deprecated `fetch_update` in a test hook, now a compare-exchange loop); MERGED (rebase) 2026-10-21 at ebcfe43, tagged `v0.11.0`; release run 39682136729 success; crates.io carries bsv-wallet-toolbox-rs 0.11.0 | the lesson in every lane brief from here: clippy under RUSTFLAGS=-Dwarnings on the newest stable, as CI does |
| cli44-cli-repin | bsv-wallet-cli (the studio) | code | DONE (second attempt, foreground): d178465 pushed = 3c3d9bb + the repin; the dev patch gone | the registry's 0.11.0 src identical to tag v0.11.0 in all 96 files; the lock: toolbox 0.11.0, one bsv-rs 0.8.0, tracker 0.8.0, no patch (the base lock had been stale at bsv-rs 0.7.0 against the =0.8.0 pin); workspace tests, integration 57, clippy, clippy under RUSTFLAGS=-Dwarnings, fmt, deny, the soak (55,696 commits, 0 failed) all green. THE CLI BRANCH IS RELEASE-READY: the captain's release commit (0.16.0, the heading, HANDOFF.md) and PR next; e2e once before the tag |
| release CLI 0.16.0 | bsv-wallet-cli | captain | DONE 2026-10-22: PR #46 rebase-merged, main 5e3264b, tagged `v0.16.0` (tag object 42f0894); release run 39768248997 success (tag check, nine CI jobs, three binaries on the GitHub release, publish); crates.io carries bsv-wallet-cli 0.16.0 at 11:3xZ | the e2e gate: run 3 22/22 on the 0.16.0 binary; LOW sent the tag message (items 1 to 4) and the green light; #44 commented with the evidence |

**HANDOFF.md lives only on the local main (origin main is protected; every change lands by PR): the 0.16.0 release PR carries it.**

Still to launch, in order:

- after review 5: the 0.11.0 release (the PR with the bump and the heading, the tag publishes).

- review of cli44-bsv-rs; release bsv-rs 0.8.0 through its PR flow.
- review of cli44-toolbox once it reports; a follow-up toolbox lane adds
  `impl From<Error> for bsv_rs::Error` (StoreBusy to WalletBusy with
  retry_after_ms 1000, the rest WalletError as today), replaces the erasure
  sites in wallet.rs, repins bsv-rs 0.8.0; then release toolbox 0.11.0.
- cli44-cli-writer (class code): migrate the CLI's nine `pool().begin()` sites
  (respend.rs x2, spend_gate.rs x2, spend_guard.rs x2, tracker_host.rs,
  chain_feed.rs, cleanup_abandoned.rs) and every single-statement write to
  the toolbox's `write_tx()` / `writer()`; clippy disallowed-methods here too;
  un-ignore the soak test; pin toolbox `=0.11.0`, bsv-rs `=0.8.0`, tracker
  `=0.8.0`; replace the belt's string classification with a match on
  `bsv_sdk::Error::WalletBusy` (and on the sqlx error code for the CLI's own
  pool sites); keep the belt's tests on the typed path.
- review of the CLI lane; the full suite; e2e ONCE (funder on :3320); release
  CLI 0.16.0; close #44 with the evidence; tell LOW.

### State of the repos at launch

- bsv-wallet-cli: main at d26a501 (v0.15.0), toolbox pinned `=0.10.0`.
- bsv-wallet-toolbox-rs: main at 83b38d3 (v0.10.0).

## The explorer ladder wave: toolbox 0.12.0 and CLI 0.17.0 (2026-10-22, 17:0xZ to 22:3xZ)

**The rule (the owner's, 2026-10-22, "each has like rate limits so if one
fails we just go to the next").** Every chain check is a ladder: WhatsOnChain,
BananaBlocks and Bitails are each other's fallbacks; a fault moves to the next
rung at once; a negative ("unspent", "not listed", "absent") needs a second
provider's clean answer; "could not look" is an error, never "nothing there".
The captain's decided readings, proven by exhaustive tests in the toolbox:
the UTXO ladder (an unspent needs two clean answers, a not-listed needs two, a
bound spender stands on one, the verdict independent of the rotation start:
the 64-combination test from every start) and the status ladder (an absence
needs two chain indexes, WhatsOnChain and Bitails; BananaBlocks' 404 is a
gap; two unknowns turn a broadcaster's known to unknown; one chain index's
unknown never stands alone: the 81-row test from both starts). FaultKind
Transient/Deterministic/RateLimited, only Transient retried. RateGate::shared
per host and key: BananaBlocks burst 30 then 0.5/s (60 the first minute, 30 a
minute sustained under its 80 limit); WhatsOnChain's key as the `woc-api-key`
header, no 429 sleeps anywhere.

**BananaBlocks (no key).** base https://bananablocks.com/api/v1 (testnet
test.bananablocks.com/api/v1): `/tx/{txid}/hex`, `/tx/{txid}`,
`/txo/{txid}/{vout}` (script_pubkey, spent, spent_txid; no script_hash),
`/tx/{txid}/proof` (TSC, target = block root), `/address/{addr}/utxos`
(?limit= up to 1000, cursor paging, hasMore; by address only, every
script-hash route 404). A mempool gap exists (the review's live counterexample
659e6e1d…/826718bf…:0).

**Toolbox 0.12.0 (PR 43, seven commits over 0.11.2, five reviews folded;
main 1d0fec2, tag v0.12.0, crates.io 0.12.0 at 21:5xZ).** The lane's first
run was placed on the box by the load picker and died with the box's SSH
(exit 255, nothing committed); relaunched `--host studio`. Rebased onto the
stack's 0.11.2 (= 0.11.1's content: #42 points 1, 2, 4, 5; 0.11.1's tag fired
no release run): Cargo.toml ours (0.12.0), CHANGELOG 0.12.0 above 0.11.2 and
0.11.1, error.rs keeps RateLimited and FailedAncestor. Reconciled: Arcade's
holding words (RECEIVED, SENT_TO_NETWORK, ACCEPTED_BY_NETWORK) come out
unknown and a broadcaster's unknown is a gap, never an absence vote (witness
`arcades_holding_word_is_a_gap_in_the_status_ladder` with the row holding
word + WhatsOnChain unknown + Bitails fault = None); nothing in the branch
hands an explorer's word to a release path (the boundary is `is_utxo`,
services.rs, which 0.12.0 makes stricter; main's release paths through it:
un_fail, locked_inputs.rs:351, poisoned_chain.rs:721, 0.11.1's changelog
lists the locked-input one as open); a retire on a competitor's checked proof
never asks a status source. `get_utxo_leads(script_hash, format) ->
UtxoLeads { leads: [UtxoLead { txid, vout, satoshis, listed_by }], answered,
faults, partial }`: discovery, never a verdict; the union of every explorer's
unspent list keyed by outpoint (txid lowercased); every page read through the
gate (WhatsOnChain nextPageToken, Bitails limit/from with a probe past the
cap, BananaBlocks cursor; LEAD_PAGES_MAX 10 pages of 1000); a list cut short
(the cap, or a later page unreadable or 429) keeps its leads and is named in
`partial`; a malformed page, or any txid not 64 hex, is that explorer's
deterministic fault and none of its leads are kept; BananaBlocks asked only
for the exact 25-byte P2PKH template in the Script format (0x00 main, 0x6f
test); Err(NoExplorerAnswered) only when none answered. The mock has
`get_utxo_leads_response` (unset: built from the status response without
moving its count). Test infrastructure: the lead tests deadlocked at 16 or
more test threads on macOS (mockito's shared pool of 20 servers, scenes
taking theirs one at a time; passes at 10, hangs at 16, CI's Linux pool is
50); fixed by `services::mock_server()` (src/services/mod.rs): servers built
outside the pool, recycled through a free list; proven at 24 and 64 threads;
the cost is file descriptors growing with concurrent tests (the parent
already failed at a 256 limit). A Bitails list of exactly 10,000 is complete
(one more request, limit=1&from=10000). The structs stay plain (no
non_exhaustive; the CLI builds them with ..Default::default()).

**CLI 0.17.0 (PR 51, twelve commits; main e1a6758, tag v0.17.0).**
`src/explorers.rs`: the CLI's own rungs (WhatsOnChain with the toolbox
provider's gate, `shared_woc_gate`, so a 429 either side meets closes both;
`Explorers::at` keeps a private gate for tests); every explorer call logs
marker `explorer_call`. `receive`: WhatsOnChain /beef, then BananaBlocks /hex
with the services' checked proof, then `get_beef`. The spend probe
(`probe_input_spend`): step 1 WhatsOnChain /spent and BananaBlocks /txo (its
script_pubkey must hash to the asked script; another script, the empty one
included, is a fault) with a rotating start, a name bound by the spender's
bytes and proof; step 2 `is_utxo` over three explorers (two clean answers
each way). `broadcast_verify`: BananaBlocks /tx as a third chain index read
through the toolbox's provider; its 404 a gap; its `known` a presence word
like a broadcaster's SEEN, never chain evidence, a mined from any index
outranks it; `chain_index_by` names the index; `ask_chain_indexes` returns a
`ChainIndexReply`. `sync`: `get_utxo_leads` with the deposit script in the
Script format (BananaBlocks by address); a cut-short list is still a lead
list; `--json` adds `unspent_listed_by`, `unspent_could_not_look`,
`unspent_leads` (each lead's listed_by), `unspent_partial`; the summary line
says "N explorers answered (M cut short)" and, when every list was cut short,
that it was not a full look; `--reconcile-spent`: an outpoint missing from
the leads is a question for the spend probe only. Fixtures hold their test
server's port for the process (`hold_port`, src/test_support.rs) so a gate
keyed by a fixture's base never carries a 429 into another test. The
deliberate respend witnessed under 0.12.0 (tests/respend_witness.rs): a
phantom permits only once Arcade stops SEEN; a single gap refuses and
releases nothing. Environment (src/services_env.rs): WOC_API_KEY,
BITAILS_API_KEY, BANANABLOCKS_BASE (unset the chain's default, empty off, a
URL moves it). The repin: the temporary [patch.crates-io] path to the
toolbox worktree replaced by the registry lock (the lock gained the source
and checksum lines only; `cargo update -p` refuses a package that was a
patch, `cargo fetch` rewrote the entry). Gates green against crates.io
0.12.0: fmt, clippy, workspace 501 tests, doc. CI on PR 51 was red while the
path patch stood (GitHub's runners cannot see the worktree) and green at the
repin.

**The e2e gate.** The release build in ~/bsv/targets/bsv-wallet-cli-0170
(the harness links target/release/bsv-wallet and target/release/bsv-wallet-mcp
point there; the October-17 MCP file moved to
~/bsv/targets/bsv-wallet-cli-0161/release/bsv-wallet-mcp.old-oct17). One run:
22/22, funder 148,830 to 147,040, net 1,790 sats, leak 1,049, nothing kept
(log /Volumes/Lanes/out/bsv-wallet-cli/cli44-e2e/e2e-run-20261022T220326Z.log).

**Told.** LOW (items 1 to 4: the ladder, sync's leads, the environment, the
0.11.1 rules underneath) and the stack keeper (0.12.0's content, the
reconcile, the mockito fix) at 22:2xZ; #50 commented with the evidence and
closed.

**The release.** Run 39862565333 success at 22:4xZ: the tag check, the nine CI jobs, publish, three binaries (x86_64 and aarch64 darwin, x86_64 linux) on the GitHub release; crates.io carries bsv-wallet-cli 0.17.0.

| lane | repo | class | result | notes |
|---|---|---|---|---|
| bananablocks-leads (first) | toolbox (the box) | code | DIED: SSH to box.local timed out (exit 255), nothing committed | relaunched --host studio |
| bananablocks-rebase-leads | toolbox (studio, Opus) | code | DONE: rebased onto 41da5da, 10a653f reconcile, 8f0b4ae get_utxo_leads; all gates | the BananaBlocks probe: by address only |
| bananablocks-leads-review | toolbox (studio, Opus) | review | FOLD: M1 a bad txid emitted; M2 a list cut short reported full; L1 non-minimal push; L2 the mock's default; L3 the witness row | |
| bananablocks-fold4 | toolbox (studio, Opus, worktree bananablocks-fold) | code | DONE 6f958f3: every page read, partial, bad txid a fault, the P2PKH template, the mock, the witness row | probes: WoC pages by nextPageToken, Bitails by limit/from, BananaBlocks by cursor |
| bananablocks-review5 | toolbox (studio, Opus) | review | FOLD: M1 the mockito pool hang at 16+ threads (already in the parent); L1 exactly 10,000; L2 the limit assumption; L3 the mock's side effects; four test gaps | 216/216 twice at 10 threads |
| bananablocks-fold5 | toolbox (studio, Opus) | code | DONE 06b5212: mock_server() outside the pool, 24 and 64 threads 49/49 in 4.4 s; the rest | the captain read the hunks; the CLI workspace green against it |
| release toolbox 0.12.0 | toolbox | captain | PR 43 rebase-merged at 1d0fec2, tag v0.12.0, release run 39859774259 success, crates.io 0.12.0 | |
| bananablocks-fold (CLI) | CLI (studio, Opus) | code | DONE 80db50f: M1 sync leads, M2 the shared gate, L2-L5, the respend witnesses | |
| bananablocks-partial (CLI) | CLI (studio, Opus) | code | DONE c970426: partial in sync, the trait end to end, the allow's reason | |
| release CLI 0.17.0 | CLI | captain | the repin cbb99b0 (captain, foreground), PR 51 ready, rebase-merged at e1a6758, e2e 22/22, tag v0.17.0 | |

**2026-10-23, LOW's fleet audit (#53, PR 54, main 31ce13e, unreleased).**
LOW's seats p3, p7, p35 (0.16.1) saw `reconcile-outputs --execute` print
"Net balance delta: -365540 sats" while `balance --json` read the same
satoshis before and after. The line was a sum over the rows the pass turned
off in every basket, never a measurement, and `balance` reads the default
basket only (protocol outputs in another basket, spent on chain by the
counterparty, are relinquished and counted); phase (a) also counted rows
already off. Fixed: both repair commands read the default basket's spendable
sum (the toolbox's list_outputs filter) before and after and print the
balance's own move, then the rows turned off (and on) per basket; phase (a)
counts only rows that were on. LOW's second question ("a seat's own change
locked by <txid> for six minutes after SEEN") was a misreading: the gate's
"locked by" names an input a live unproven action of ours consumed, spent for
good, listed until the spender is proven; renamed "spent by <txid>
(unproven)". LOW's harness counted it in its pool (LOW's #853).

**2026-10-23, 0.17.1 released (15:1xZ to 16:2xZ; the owner's word: "Go for
the 0.17.1 tag and publish when the gate's funder is topped; LOW re-pins on
the published version").** Tag v0.17.1 at 63566d2 on main; crates.io
0.17.1; the GitHub release with the three binaries (run 39981582764, every
job green). Three PRs: 56 (the bump: Cargo.toml, Cargo.lock, the README's
release of record, the CHANGELOG heading; then tokio 1.51.0 to 1.54.1 in the
lock for RUSTSEC-2026-0386, an unsound advisory on tokio's AsyncFd published
after 0.17.0, which turned the required `deny` check red under `unsound =
"all"` with no code change; `cargo deny --locked check advisories` passes
locally, cargo-deny 0.19.0), 57 (the harness: a failure before the scenarios
is FATAL and exits 1), and this. Pins unchanged (toolbox =0.12.0, bsv-rs
=0.8.1, bsv-tracker =0.8.0); the toolbox and bsv-rs track no lock, so their
deny checks resolve fresh. The gate ran to completion once: 22/22, net 1,771
sats, funder 147,040 to 145,269 (run 20261023T154459Z under
`/Volumes/Lanes/out/bsv-wallet-cli/cli44-e2e/`), the harness on the release
build in `~/bsv/targets/bsv-wallet-cli-0171` (symlinks `target/release/{bsv-wallet,bsv-wallet-mcp}`).
A first attempt (run 20261023T153739Z, nothing spent) ended at the funding:
the funder daemon (still the 0.16.1 binary started 2026-10-22 11:10, PID
25052, CHAINTRACKS_URL set) held all six coins "headers unavailable:
Headers(HeaderError("Service error: get_header_for_height: no header service
configured"))" at 15:37:41Z, two seconds after its new_header tick missed the
same way; the worker answered 200 in 0.2 s before and after. Five such misses
in forty hours of minute ticks (00:35, 07:07, 14:48, 15:06 on 10-22; 15:37
on 10-23); only the last met a run. The hold is the gate's rule ("could not
look" is never "offerable"); the reason is a toolbox defect: the header
ladder's two header calls log each rung at debug and return "no header
service configured" when every rung fails (get_height beside them keeps
last_error). Filed as toolbox #47; the stack keeper verified it at 1d0fec2
and runs a fix lane for 0.12.1, sha and version to follow; the CLI's pin to
0.12.1 is a 0.17.2 whose gate spends the funder, so it waits on the owner's
word. The harness had exited 0 on that failed run ("Passed: 0/0", the
funder's 402 unprinted): the funding threw inside the try and the finally
block's process.exit ran with zero results; PR 57 names it FATAL, exits 1,
and compares the results against what the run was asked for (a dry run or
a single scenario no longer keeps the wallet directories as a failed run).
LOW told (re-pin on 0.17.1; its own tracked locks under deny's unsound rule
to check); the stack keeper told (#47, the RUSTSEC note). Scratch worktree
under $TMPDIR removed; the merged branches deleted.

**2026-10-23, 0.17.2 released (16:5xZ to 17:3xZ; the owner's two yeses:
the funder restarted onto 0.17.1, and 0.17.2 pinning toolbox 0.12.1).**
Toolbox 0.12.1 (tag v0.12.1 at 7b874ee, PR 48, the #47 fix: the header
ladders answer "<call>: no header service answered (chaintracks: <error>;
bhs: <error>)", "not configured" only when neither client is configured,
rung failures at warn) reached crates.io at 16:49Z. CLI PR 60: the pin
=0.12.0 to =0.12.1, version 0.17.2 (Cargo.toml, Cargo.lock, README,
CLAUDE.md's pin mention, CHANGELOG); no CLI code change. The gate (run
20261023T165643Z, net 1,771 sats): 21/22, scenario 14 failed in its audit
step, not in the wallet: wallet B's return payment was accepted by ARC at
16:58:40Z, at 16:58:46Z WoC answered 404 while Bitails answered 200 and the
wallet's own ladder recorded it seen; the harness's `verifyOnChain` polled
WoC alone eight times over 88 s and gave up; both transactions on chain.
PR 61: the auditor is the explorer ladder (WoC, Bitails, BananaBlocks on
every poll, the first 200 the answer with `listedBy`, a 404 "not yet there",
a fault moved past, the throw names every rung's last answer; no caller read
the output list it used to return). The owner chose a rerun of scenario 14
alone under the fixed auditor (`--scenario 14`, run
20261023T170801Z-scenario14, PASS in 38 s, net 746 sats) over a full rerun
or a tag on the evidence. Tag v0.17.2 at a8a2759 (PR 60 cf2623b plus PR
61); crates.io 0.17.2; release run 39992762692 green with the three
binaries. The funder daemon: restarted onto the 0.17.1 binary at 16:17Z
(PID 44352, same directory, log and two environment variables; recipe in
memory `e2e-funder-setup`); balance 142,752 sats after the two runs. The
harness runs the release build in `~/bsv/targets/bsv-wallet-cli-0172`.
LOW told (0.17.2; its pin move after its loop 46 may go straight to it);
the stack keeper told (tag and sha; it moves the witness spend's binary).
Also this hour: the stack keeper reported the owner's ruling on #44's four
asks (storage charter S9, the busy hosting row, R8 (a)/(i), an events row)
and a finding that bsv-rs keys busy on any 503; checked and corrected: bsv-rs
0.8.0 and 0.8.1 already read WalletBusy from the body code only (3e96c52),
the keeper's premise was its lane branch; the residual (a bare 503 as a
typed transport fault a caller may retry without the busy promise, not a
plain WalletError) is bsv-rs #73, no date. CLI #59 (the gate's answer on a
header-service transport fault: one retry, then 503 HEADERS_UNAVAILABLE
with Retry-After, never 402 INSUFFICIENT_FUNDS) stays open for a later
minor, from LOW's ask.

Later the same hour: LOW's move to 0.17.1 landed on its four hosts at
17:0xZ (record 1136; 0.17.2 goes in by the same recipe before its loop 47),
and LOW asked for a scoped allowPending (its loop 46, pair 32: the one word
offers every received unproven coin, so a funder that cannot vouch for a
seat's other received coin withholds it and its own top-up lands held);
filed as CLI #63 (`--allow-pending received --coin txid:vout`, repeatable;
`allowPending: {"received": ["txid:vout"]}` on the served /createAction;
only the named received coins offered, the rest held), a later minor.

Open after this wave: CLI #59 (the gate's answer on a header-service
transport fault); CLI #63 (the scoped allowPending word); bsv-rs #73 (a
bare 503 as a typed transport fault);
toolbox #44 (is_utxo returns the bound spender);
0.11.1's open point 3 and the locked-input release path through is_utxo
(the stack's); whether BananaBlocks lists mempool or non-P2PKH outputs under
an address (unverified); no live run of get_utxo_leads against the real
routes beyond the probes.

2026-10-23, later: 0.18.0 released (John's word "love it all go" on #59
and #63). PR 65 (db2f32b): #59, a coin held because the header service did
not answer is marked as held on the service (`CreatorReading.headers_fault`,
`HeldCoin.headers_fault`), its reason the service's own error; the gate
reads those creators once more after two seconds, once per call; when the
coins still held on the fault could have covered the action (or every named
input is held on it) the answer is `503 HEADERS_UNAVAILABLE` with
`Retry-After: 2` and the refusal's body, never `402 INSUFFICIENT_FUNDS`.
#63, `AllowPending { Off, Received, ReceivedOnly }`: the served body takes
`{"received": ["txid:vout", ...]}`, the commands `--coin TXID:VOUT` with
`--allow-pending received`; only the named received coins are offered, the
rest held "not named under allowPending: received"; a named coin that is not
a received coin the wallet could spend under the word is a 400 before the
door. Ten new tests; CI green; `cargo deny` green. PR 66 (901703a): the
harness's ports and guard (below). Tag v0.18.0 at 901703a; release run
40016864586 green, crates.io 0.18.0, three binaries. The funder daemon stays on
the 0.17.1 binary (PID 44352; John's call to move it). The harness runs
`~/bsv/targets/bsv-wallet-cli-0180`.

The incident of the gate's first run (20261023T195137Z, 19/23): the
harness's default port for wallet A, 3323, is the port
`~/bsv/prod-test-wallets/REGISTRY.md` reserves for its `recipient` seat
(identity 035593a9, "soak funder", in use by captain-zanaadu since
19:40Z), and that seat's daemon (pid 12037, `~/.cargo/bin/bsv-wallet daemon
--port 3323`, started 15:40Z) was serving. The harness's own `serve` died
"Address already in use", its health check answered from the seat's daemon,
and the run funded the seat 100,000 (a02cf56f...), drove the scenarios
through it (its four CLI scenarios failed: the CLI read the directory's key,
the HTTP answers were the seat's) and swept 105,174 from it to the e2e
funder (e8636a66...): about 60,331 of the seat's own sats (60,413 before,
82 after) sit in the e2e funder, the run's fees from the seat's side about
1,755. Nothing lost; the seat's daemon untouched. Captain-zanaadu told at
once (the txids; it noted the seat's registry row) and asked for the return
as a BRC-29 wallet payment of 60,331 to the seat's identity, the AtomicBEEF
and remittance left in `~/bsv/prod-test-wallets/recipient/inbox/`; the
return is a spend from John's funder and waits on his word (the prepared
script: this session's scratchpad `return-recipient-seat.js`). The fix (PR
66): `startWallet` refuses a port that already answers and checks the
server's identity against the directory's key; defaults 3370 (A), 3371 (B),
3372 (C), off every registry port; the second run (20261023T195902Z) 23/23,
net cost 2,140. Seven leftover `/tmp/bsv-wallet-wallet-*` directories from
today's earlier runs (dust: 97, 47, 172, 23 sats, three at 0) were removed.

Also today: John's MCP config (both `.claude.json` files) reduced to one
`bsv-wallet` entry on the checkout's `target/release/bsv-wallet-mcp`
symlink, port 3322; the worm-era entry removed (memory `mcp-config-entry`).
bsv-rs #73 and toolbox #44 handed to the stack keeper on John's word (#44
confirmed: fewer explorer calls for the same answer, nothing near
break-glass); the CLI re-pins when they publish.

Later the same hour, John's word ("of course green light") on both: the
return went, txid e6c4751859ba44e16db60da6da79603fb93da1aff2e2a89c8cc03f268dfcc3c9,
60,331 sats, a BRC-29 wallet payment from the e2e funder to the seat's
identity (outputIndex 0; the AtomicBEEF and remittance in the seat's
inbox; captain-zanaadu internalizes it on the seat and updates the row);
the funder daemon restarted onto the 0.18.0 binary at 20:42Z (pid 24508,
same directory, log and two environment variables; the old 44352 stopped
clean), balance 138,834 after the return. The stack keeper has bsv-rs #73
(0.8.2) and toolbox #44 (0.13.0) in lanes and sends the versions when they
are on the index; the witness wallet stays on 0.17.2 until the re-pin.

Open after this wave: bsv-rs #73 and toolbox #44 (the stack keeper's; the
CLI re-pins when they publish); the seat's internalize of the return
(zanaadu's); 0.11.1's open point 3 and the locked-input release path through
is_utxo (the stack's); whether BananaBlocks lists mempool or non-P2PKH
outputs under an address (unverified); no live run of get_utxo_leads
against the real routes beyond the probes.

## Other open issues (not in this wave)

#39 backstop fetches proofs from an explorer (rule 21); #38 self-send
relinquishes sats; #23 reconcile asks an explorer; #7 Arcade consumer; #4
install docs. Seven local branches are not in main and have not been triaged.

2026-10-23 (the evening into the night of the 24th UTC): THE NORTH-STAR
PROGRAMME OPENED, AND PHASE 0 (THE ORACLE) LANDED ON BETA. John's word:
"I love it all go", "sky is the limit", "god tier north star on all
fronts", "keep going and going", "beta branches for all these". The
programme is epic #106: a measured scoreboard, seven milestones (Phase 0
the oracle to Phase 6 the engine API and the desktop app), issues #69 to
#156 by now, a `beta` line for the programme with `main` the stable line
(#107, PR 108), the loop (a lane returns the change, the proof and the
nothing-changed evidence; a cold review on another model; one PR per
concern; cold paths on green, hot paths with full proof), the never-without-
the-owner list, BRC-100 at the line's pin ed1b015 with upstream 5119a9b
cited where it differs. The same programme on the two libraries (toolbox
epic #80, bsv-rs epic #101) and on the Cloudflare layer (epics in the six
workers and bsv-middleware-rs), the dependents mapped to the apps. John
started captain-bsv-rs and captain-bsv-wallet-toolbox-rs; the keeper keeps
the stack, the line, the pins, the matrix, the gate vectors (stack #184:
conformance/wallet-gate-vectors.json, 490 rows) and the Cloudflare repos;
the division is on the stack's rulings page. The localhost page
http://127.0.0.1:8790/ (from /Volumes/Lanes/out/bsv-wallet-cli/north-star)
draws the layers, the repos on the stack's machines, the dependents and the
loop, with three nano-banana-2.1 images paid through the x402 skill (3 x
239,446 sats from the MetaNet desktop wallet on 3321).

0.18.1 (main 3858d21, PR 128): the two pin moves only, toolbox =0.13.0 and
bsv-rs =0.8.2; the probe's move onto is_utxo_with_spender was built,
reviewed and held back (the review found two ladder gaps the move would
expose: toolbox #96, its fix toolbox PR 101; the probe moves in the patch
that pins 0.13.1). The gate 23/23 (run 20261024T001317Z), net 2,200; the
tag v0.18.1 is John's word. main into beta went the same night, late (PR
150: the pins, fuzz/ following them, one nightly.yml for both lines): a
lane noticed beta still pinned 0.12.1 and 0.8.1 a day after the patch; the
rule is now in the captain's memory: the main-into-beta PR opens the night
the patch lands.

THE ORACLE WAVE on beta, each PR by cold review (eight reviews caught real
defects; the counts are the reviews' findings closed before landing):
- the lane rules and briefs (docs/lanes/README.md: foreground only, the
  26.5 SDK, the references at pins, rule 11 the differential line);
- the architecture rules as tests: six rules on one Rule runner, allowlists
  of (file, count, reason) tuples that only shrink, test code read as the
  ratchet reads it (#73, PR 111);
- the ratchets: seven numbers that may only fall, the record under the
  pinned toolchain 1.98.1, compared against the base ref; `ratchet` a
  required check (#72, PRs 112, 134, 135, 137; follow-ups #126 #127 #132
  #133);
- the wire fixtures: 106 recorded calls and refusals with a manifest,
  replayed by the required `wire` job; the known server defects table
  (#69, PR 121);
- the consumers' recorded calls: 48 over seven dependents, in
  tests/wire_consumers/ with docs/DEPENDENTS.md; one tests/wire_support
  for both replays (#110, PR 116);
- the fuzz targets and the mutation nightly (#75, #76, PR 123; the
  registration on main PR 139 then PR 151, since the first copy had two
  `with:` per step and could not parse; the first dispatched night was
  cancelled at 03:05Z because its 25 jobs took the whole runner pool and
  every PR check sat queued: #144 caps it; five shards finished at about
  45 minutes each);
- the architecture document (#83, PR 114) and the unwraps judged (#85, PR
  115; 33 to 7 in shipped code);
- the hermetic e2e: the 23 scenarios on a local stub of the header
  service, the explorers and the broadcaster, a wall that fails the run on
  any attempt to leave the machine, 23/23 in ten seconds on the runner;
  the knobs WOC_BASE, BITAILS_BASE, ARC_GORILLAPOOL_URL follow
  BANANABLOCKS_BASE's and ARC_URL's pattern and are open to John's change
  before the next minor (#74, PR 131; toolbox #98 asks the providers'
  knobs; #136 the OS-level egress block);
- the benches with the CI runner's baseline as the gate: the reference is
  always the base's entry, an appended run above the margin over it is an
  error, a pin-move re-record is a warning, the bench job pinned to the
  toolchain, warn-only until an entry carries five runs (#71, PR 125, five
  reviews; #142 the nightly bench run that fills the entries);
- BRC-100 at the pin: docs/brc100/fields.json (313 fields at ed1b015,
  each with its line), docs/BRC-100-EXTENSIONS.md (41 extensions with
  reasons, 68 gaps, the host routes apart, the deviations section empty
  with its rule), tests/brc100.rs fails naming a served key that is
  neither the BRC's nor listed, and a dead or malformed row (#100, PR 143);
  the gaps became #145 (privileged dropped on getPublicKey and the crypto
  calls: a privileged request quietly got the everyday key), #146
  (hashToDirectlyVerify ignored), #147 (createAction's sendWith,
  noSendChange, knownTxids, returnTXIDOnly, version unread), #148
  (createSignature requires counterparty), #149 (the refusal body's shape
  against the BRC's), and #122 item 8 (the certificate shapes, bsv-rs's);
- the differential harness: tools/differential runs the base build and
  the head on the hermetic suite with the same keys and stub, records
  every call, command and the stub's per-provider counts, and diffs byte
  for byte with an explicit exclusion list; signatures compared push by
  push; no recording holds a key; an incomplete recording its own exit;
  the CI job reports on every PR and fails a `refactor` PR once toolbox
  #105 is pinned (#70, PR 152, three reviews; follow-ups #156). Head
  against beta: 0 differences over 335 calls and 35 commands. The floor
  (the same binary twice) is nonzero from scenario 22 on: the toolbox's
  change pick tied on LENGTH(input_beef), which signature length moves
  (toolbox #105, in a lane the same night), and its RNG cannot be seeded
  (toolbox #106, John's word on the constructor shape);
- docs/NORTH-STAR.md with tools/scoreboard (the table rendered from the
  records in the tree, --check against the base so no count falls and no
  key vanishes, the arch rows counted from the tests' allowlist literals)
  and tools/check-links, two steps in the ratchet job; the ranked research
  queue every brief cites (#77, PR 141, three reviews; landed last with
  one re-render).

THE ADVISORY: at about 03:30Z RUSTSEC-2026-0387 (crypto-bigint 0.5.5,
timing variability, through k256 0.13.4 through bsv-rs) turned the
required `deny` job red on every line of every stack repo on k256 0.13;
the fix is crypto-bigint 0.7.6, which means k256 0.14. The keeper ruled
the ignore entry with its reason into the stack template within the hour;
PRs 153 (main) and 154 (beta) adopted deny.toml and the stamp byte for
byte; the bsv-rs captain has the k256 0.14 move as bsv-rs PR 127 (#125;
no public type moves; the RFC 6979 high-digest seeding moved to the
reference's) for a 0.8.3 John tags, after which the CLI's pin moves and
the entry leaves.

What the reviews caught before landing, this night: a fail-open scanner,
a gameable bench baseline (four times, four ways), a record under the
wrong toolchain, a missing-fixture pass, the hermetic wall failing open, a
workflow file that did not parse, a stranger's payment fixture that
verified nothing, a differential recording that held the root keys in
plain text, a scriptSig renamed as one atom so a wrong sighash byte on
every input passed as zero differences, a table a blank line ended
silently, a CI step whose exit mapping never ran under bash -e. And the
one that matters for money, from the fixtures: the internalize door
accepts an unproven payment whose unlocking script does not verify (#140;
toolbox #103 codes the verifier's verdict).

The lessons (memory lane-landing-lessons): lanes in the foreground only;
private target dirs; zsh modifiers in refspecs (twice more tonight); the
ratchet's toolchain; serial landing with a lock, a waiter that cannot
match its own command line; a required check must exist on the base; the
nightly starves the PRs; main into beta the same night; a RustSec
advisory reddens deny everywhere at once and only the template may answer.

Open after the wave: John's words (v0.18.1 tag; toolbox #66 questions 5
to 9; toolbox #106's constructor shape under toolbox #80; the 0.13.1 and
bsv-rs 0.8.3 tags when their captains ask; pool logins on the box); the
ratchet re-record on beta (two numbers fell under the record); the first
full night on beta and the three mutation floors from it; Phase 1 next by
the queue in docs/NORTH-STAR.md: #78 one spend function (the differential
line holds its proof), #79 the evidence layer, #80 typed config, #81 typed
errors, #84 observability; #130 the stack's gate vectors; #133 the harness
files; #145 to #149 the BRC-100 gaps (hot path: #145 first).

2026-10-24 (the day after the oracle wave): PHASE 1 UNDER WAY ON BETA, the
first full night measured, the gate's first two money findings closed. From
midnight UTC beta took the oracle wave's last landings and then, by the queue
in docs/NORTH-STAR.md, one PR per concern, each through a cold review on
another model, a fix lane for its findings and a re-check:
- #81 typed errors (PR 167; src/server/error.rs Kind, one status and code per
  refusal by variant; A8 keeps error words out of the served layer);
- #80 typed config (PR 169, three reviews: credentials redacted in URLs, an
  empty secret shown as empty, a malformed knob no longer blocking `config`),
  and its loose ends #172 (PR 188: --json nulls and booleans, services_env.rs
  parses nothing, CHAINTRACKS_URL=off stays the string off by the captain's
  word, the webhook token the one effective value that moved and why it is
  safe);
- #133 the harness files split into directory modules (PR 160, rebased twice
  as beta moved under it; a split is a move, a module prefix is a path);
- #130 the stack's 490 wallet-gate vectors replayed on every PR (PR 161; the
  divergences file exact, 302 over 64 rows in five clusters; the keeper read
  each: four ours, one the replay's label);
- #165 the gate reads the store's coin word (PR 189: a coin the store marks
  not spendable is held as `lost` before the creator is read and before the
  toolbox's allocation; the money finding: under acceptDelayedBroadcast the
  toolbox did not check spendable, so a lost coin the gate offered could be
  spent; now tested at the door; 24 rows left);
- #166 a named coin the wallet does not hold refused at the gate on every
  path (PR 200; the keeper's reading: a caller-carried inputBEEF input is not
  the gate's question, the exception holds only when the carried transaction
  verifies and the input is the caller's to sign; 14 rows left);
- #164 the spend guard no longer clears a fork's suspect mark (PR 205, three
  rounds: the guard refuses a suspect creator as it stands and feeds the
  tracker nothing, the keeper's reading; the fix uncovered three door rows the
  replay had read from the gate's whole hold, mark included, where the Lean
  checks the mark apart from the door: the captain's word made it the
  replay's projection, not a finding, and CreatorReading carries the door
  with the mark set aside; the ratchet's pedantic lint then made the gate's
  answer a method; 129 over 24 rows remain for #162 and #163; the re-check's
  hazard on the invalidated-block path is #206);
- #145 privileged read on the nine key, crypto and key-linkage calls and
  refused with 501 PRIVILEGED_NOT_SUPPORTED until a privileged key exists
  (PR 190, two reviews and two re-checks: refused before the audit, a
  non-boolean 422, the array bodies beta accepted still 200; the certificate
  calls' silent downgrade is the toolbox's: toolbox #142, CLI #194);
- hardening: #170 RELAY_POLL_SECS=0 refused at load (PR 180), #120 the daemon
  observes its server task (PR 181, three reviews), #182 the fleet's monitors
  stop under the grace (PR 185), #168 abortAction's busy answer (PR 202, one arm and
  a busy-read fixture; its rebase after PR 200 raised duplicated_tokens with
  no conflict, a fix lane shared the shape; its review found the two host routes serving a busy
  store as 500, #203, and that no hermetic busy scenario exists, #204), the
  version line beta was missing (PR 183);
- the ratchet record follows the day (PR 207, merged 6cac3be past midnight
  UTC: duplicated_tokens 32786 to 32759, missing_docs 154 to 150, the six
  others equal; its first record, taken at 150a8d5, read 42 under the tree
  once PR 205 landed under it, so the record was measured again on 45e0e48
  by a fix lane and re-checked number for number: a re-record PR is measured
  on the head it lands on, last in its queue);
- the nightly: the first full night (run 40074725488) measured spend_gate
  87.1, explorers 74.2, broadcast_verify 75.5, handlers 74.2, tracker_host
  72.6; the floors moved to the measured values (PR 176, six reviews: a floor
  only rises, only in the commit whose tests earn it, its score must equal
  the formula from its counts; #178 ties the record to the run); the matrix
  capped at six shards in one group on beta and on main (PR 179; the schedule
  runs main's file); the raises are #173 #174 #175.

The differential floor: against toolbox 0.13.0 the same binary twice read 0,
0, 13 and 34 over the day, every nonzero run starting at scenario 22's coin
tie; against the toolbox's beta tip 40cabb9 (toolbox #105, the change pick
ending on output_id) two pairs read 0 over 335 calls and 35 commands, and again two pairs of
0 at the toolbox's later tip 00c2e94 (every toolbox oracle PR landed; asked by
its captain, evidence under /Volumes/Lanes/out/bsv-wallet-cli/diff-00c2e94). The
`refactor` label's hard fail turns on in the patch that pins the release
carrying it (#196, with toolbox #96's probe move and #157's CLI half).

The keeper's words today, recorded on the issues: the vectors move only with
a scenario draft and a landing sha, a newly differing row is a finding on its
own side; the BRC pin of record moves ed1b015 to 5119a9b (#199, next
release, never ahead of the line); bsv-rs #149's varints never cross the
CLI's JSON wire, the bound does (#198); and, relayed by the toolbox captain,
the bsv-rs pin's one word is 0.9.0-beta.1 on the index, not a 0.8.3 tag (#198
and #199 are reread against that when John tags).

The landing lessons of the day (memory lane-landing-lessons): a landing
script must test the rebase itself, not a pipeline ending in tail (PR 160
sat two hours in a stuck checkout); a rebase without conflicts can still not
compile (PR 161 after the config merge: grep the open branches for a moved
name); the scheduled nightly runs main's workflow file; every pair of
landings conflicts on CHANGELOG's Unreleased top (#195, fragments); a merge
into beta never closes its issue (hand close, every time).

Issues filed from the reviews: #178 #184 #186 #187 #191 #192 #193 #194 #195
#196 #197 #198 #199 #201 #203 #204 #206 (an invalidated block's own recheck reads
the invalidated header: the mark can clear at delivery); toolbox #141 (the BEEF dump writer) and #142.
Closed: #75 #120 #130 #133 #144 #145 #164 #165 #166 #168 #170 #172 #182.

Open after the day: John's words (v0.18.1; the toolbox 0.13.1 and bsv-rs
0.8.3 tags; toolbox #106's constructor shape; toolbox #66 Q5-Q9; the model
rule to the two captains directly); #162 (its lane running at the close,
the keeper's reading already on the issue: a stale creator ranks as seen at
the door) then #163 by the sequence; #79 the evidence layer and #84 observability next by the queue;
#78 one spend function once toolbox #105 is pinned.

2026-10-25 (the night after the Phase 1 day, from midnight UTC): THE GATE'S
LAST TWO CLUSTERS, by the sequence, each a lane, a cold review on Opus, a
landing behind the one before:
- #162 a stale creator ranks as seen at the door (PR 209, 08df657; the
  keeper's reading on the issue: the owner's ruling 7a (b) of 2026-10-20, the
  Lean's doorWord; the gate read `stale` beside the dead words and held it
  "never offered"; now the pending tier's reading: our own change under
  SPEND_OWN_CHANGE, a received coin under the action's plain or scoped word,
  the hold naming the word, `stale: its block left the chain; ...`; the dead
  words byte for byte; HEADERS_UNAVAILABLE untouched; 57 differences over 12
  rows left the list, 129/24 to 72/12; the review's minor findings filed:
  #210 the stale wording's doc gaps and ARCHITECTURE's drifted line numbers,
  #211 the suspect mark read before the word for every word (hardening, not
  reachable with bsv-tracker 0.8.0), #212 the `built` label on a stale
  creator held under a header-service fault; the review's own finding on the
  store: the toolbox keeps a creator whose proof a reorg took as `unproven`
  with the proof row gone under the daemon and `completed` with its old
  proof under serve, and allocates the demoted shape then refuses it as
  "stored ancestry incomplete": the gate offers it, the toolbox's word is the
  toolbox's);
- #163 the lineage rule (PR 213, two rounds: the walk over our own store,
  outputs.spent_by forward from the dead actions, one recursive read for the
  whole call, nothing written, a cycle ends the walk; the replay builds the
  conflicted parent P from the row's flag; the list ends empty, 0 over 0
  rows, and the dead_lineage column is answered; the toolbox at 0.13.0 reads
  no lineage at allocation and refuses a child only at its BEEF walk when the
  parent is `failed` in its own store, never on the tracker's `conflicted`:
  the walk is the CLI's until toolbox #42's; the review on Opus found the
  walk and the door reading one creator two ways: a stored dead tracker word
  beside a proof the toolbox holds is dead for the walk and mined for the
  door, which checks the proof against the headers and lets it outrank the
  verdict, so P was offered while its child was held for P; the Lean's
  Tracker.onProof_of_rootChecks (a checked proof outranks every word;
  dead_onChain is chain events only) and State.skel (the lineage reads the
  same a.tracker.word the door reads) make the door's reading the charter's,
  and the fix lane gives the walk one reading with the door: a dead
  candidate with no proof is dead as stored, one with a proof is read
  through read_creators and dead only when that reading is not mined; also
  the joins on lower(txid), "an action of this wallet, made or received",
  the stored abandoned word named; the second re-check found the two
  readings still split on the header-service retry: the walk read a
  candidate under its own snapshot and the door re-read the creator after
  the pause, so P's coin was offered after the retry while D stayed held for
  P; round three moves the candidates' read into the gate's own readings
  map, one call with the first batch of creators, the one retry re-reading
  both, the dead set derived after it, and lineage.rs reads no headers; the
  fix lane's read-only finding, that a stored dead word beside a toolbox
  proof is never corrected in tracker_states while the door reads it mined
  each call, is #215; the third re-check found the named createAction
  door's older outer retry re-called assess_named only for a coin held on
  headers_fault, which a lineage hold never carries, so under one outage the
  allocation offered D after its retry and the named door refused it naming
  P; round four moves the retry into assess_named through the one helper,
  creators and candidates in one call, and the outer re-call goes; respend's
  exact inputs never retried and stay so; cognitive_complexity fell 20 to
  19 along the way, a record for its own PR; the fourth re-check said merge
  and PR 213 landed at 1c82737, 04:43Z: 641 tests, 20 lineage tests, the
  differential inside the floor; its minors are #216 (the silent-throughout
  test does not prove the retry ran; "each door" covers respend, which reads
  once; a long doc line) and #217 (a candidate holding a proof costs the
  pause on every door call even when it is no ancestor of the coins judged:
  filter the candidates to the judged coins' ancestors), and ARCHITECTURE's
  other stale spend_gate.rs pointers are noted on #210; the lane worktrees
  and targets removed, 39 GB);
- #197 the scoped word's check reads a named coin's transaction status
  before lost (PR 218; the lane put the status first of all, before spent by
  and frozen, and claimed the Lean's coinWord read backwards; the review on
  Opus caught the claim and asked the owner for the order; the captain's
  ruling on the issue: the Lean's coinWord order, frozen, the lock (spent
  by, lost), the creator's word, with `lost` qualified to a completed or
  unproven transaction as the offer path reads it, since a failed
  transaction's spendable = 0 is the toolbox's own write at the failure; the
  fix lane took the ruled order with the lost qualifier written once; the
  second re-check found the docs skipping own change, which the code reads
  before frozen beside not-ours (ruled: the scoped word's domain, read before
  the coin's word begins), two promised outcomes with no row (a spent coin of
  a failed transaction, a nosend coin with spendable = 0) and a test helper
  copying the toolbox's failure write instead of calling it; round three
  took those, and the third re-check asked for a row at every boundary of
  the order (a frozen own-change coin, a spent coin with spendable = 0, a
  spent and frozen coin, whose word moved from beta's "spent by" to frozen,
  the Lean's first read, now said in the CHANGELOG); round four, on Codex
  gpt-6.1-sol, added the rows (14, every adjacent swap failing a row; the
  re-check ran nine orders and planted twelve coins, all as ruled) and its
  only finding was the trailer `GPT-6`, which the captain reworded to the
  exact model with the tree unchanged (46aea0c); landed 81d31b5, 07:27Z;
  one word moved from beta, a spent and frozen coin reads frozen; the same
  gap on the named door is #219; the lane worktrees and targets removed);
- #201 every gate lookup scoped to the authenticated user (PR 220, the lane
  on Codex gpt-6.1-sol by cca's pick, run on the box: one helper
  UserCoins::query with WHERE o.user_id = ? for the named inputs, the scoped
  word, the offers, the spent and lost listings and respend's lookup, the id
  from the wallet as the toolbox finds it; two-user tests, four, each
  failing with the filter removed five ways; the toolbox's own allocation
  checks the owner (create_action.rs:1483 find_output_by_outpoint(user_id),
  storage_sqlx.rs:897), so nothing to file there; the review on Opus found
  the CHANGELOG claiming "every spend-gate output read" while the lineage
  walk and the rule labels still read the whole store: the wording narrowed
  in a fix round (on Codex again; the trailers reworded to the exact
  model, the tree unchanged), the two reads filed as #221 with
  frozen_outpoints noted there; the second re-check's one finding, the PR
  body's opening sentence, the captain edited; landed c462da4, 08:27Z);
- the ratchet record (cognitive 20 to 19 and duplicated_tokens 32759 to
  32643 by the night's PRs, the six others equal): its lane, routed to
  the box by cca's load rule, blocked at once, no pool account has a login
  on the box for Opus (John's pending item); two reruns went to the box
  again because zsh passed the chain script's `--host studio` as one word;
  the third, with cca's CCA_NO_PEER=1, runs on the studio on Codex
  gpt-6.1-sol (lane p1-ratchet-record3): PR 222, measured on c462da4,
  cognitive 20 to 19 and duplicated_tokens 32759 to 32643, the six others
  equal; the review re-measured it number for number and its one finding
  was the Codex trailer against the review brief's two-model list, which is
  not the rule (the trailer names the model the lane ran on): landed on the
  captain's word, 462ff67, 08:4xZ; beta's record after the night:
  duplicated_tokens 32643, missing_docs 150, clippy_pedantic 834,
  unwrap_expect_outside_tests 6, files_over_800_lines 10,
  tests_files_over_800_lines 3, functions_over_60_lines 89,
  cognitive_complexity_over_25 19;
- the HANDOFF addendum for the 24th into main (PR 208, 03e7af3).

The night's lessons (memory lane-landing-lessons, gate-vectors-pin-protocol):
one word per creator, the door's: any gate rule that reads a creator's word
goes through read_creators' replay when a proof is held, never the stored
tracker word alone (the Lean's State.skel and the door read the same word;
a checked proof outranks every word; dead_onChain is chain events only); a
review of an order change asks for a row at every adjacent boundary, the
test helper calling the real store write, and every moved word named in the
CHANGELOG, so brief it that way up front (#197 took four rounds for one
function's order); cca may place a lane on Codex, so every brief and review
brief names the three trailer forms (Claude Opus 5.5, Claude Fable 5.1,
GPT-6.1 Sol (gpt-6.1-sol)), and a trailer-only reword on an identical tree
is the captain's; cca routes a loaded studio's lanes to the box, where no
pool account is logged in for Claude, so a Claude chain sets CCA_NO_PEER=1
(and in zsh an unquoted ${VAR:+--host $VAR} is one word).

Filed: #210 #211 #212 #214 (README:282 still hands a named absent outpoint
to the toolbox, #166 made it the gate's 400) #215 (a stored dead word beside
a toolbox proof is never corrected in tracker_states) #216 #217 #219 (the
named door reads a failed input as lost) #221 (the lineage walk, the rule
labels and frozen_outpoints read the whole store). Closed: #162 #163 #197
#201.

Open after the night: John's words (v0.18.1; the toolbox 0.13.1 and bsv-rs
0.9.0-beta.1 tags, #198 and #199 reread against the index then; toolbox
#106's constructor shape; toolbox #66 Q5-Q9; the pool logins on the box;
the model rule to the two captains directly). The gate's divergence list
against the stack's 490 vectors is EMPTY; a newly differing row is a finding
on its own side (the pin protocol). Next by the queue: #203 #204 #206 (the
hardening and the host routes' busy answer), #210 to #212, #214 to #217,
#219, #221 (the gate's follow-ups), #186 #187 #184 #191 #193 #192 #195, #196
on 0.13.1, #194 (toolbox #142) and #155 (toolbox #141) at their pins, #157
with 0.13.1; the programme: #79 the evidence layer, #84 observability, #78
one spend function once toolbox #105 is pinned, #173 to #175 the mutation
floors, #171.

2026-10-26 (the second day of Phase 1 on beta): THE PIN LANDED, THE CI BALANCE,
THE NIGHTLY'S FIX, 0.18.2 ON MAIN UNTAGGED. The owner's words of the morning,
on a decision brief of seven items: 0.18.1 is never published and the next
patch is 0.18.2 (bsv-rs =0.8.3 for k256 0.14, toolbox =0.13.1, the probe's one
ladder pass, #157's bound); tag toolbox 0.13.1; one pin PR on beta moving the
prereleases together, then v0.19.0-beta.1 from beta after a green night; the
model rule written into cca's RULES.md (Fable on the account expiring soonest
within a day, else Opus 5.5 on the week-soonest account; a lane names a model
only on that rule or his word); "the reference" explained (the BRC first, the
TypeScript reference at a pinned commit only where the BRC is silent, codes
over words, divergences recorded). The keeper then relayed his "love it... yes
to all" on five process rulings: record landings batched, a documentation-only
fold lands on the standing MERGE without a re-check, a reference-shape change
needs no new word, one message an hour per captain, decisions through the
keeper's daily brief.

Landed on beta today, each through a cold review on Opus and a fix round where
the review asked (beta from caf72ac to f4bdab3): PR 253 (the three
version-agnostic tests, after beta's ratchet refused a doc comment main's CI
never checked); #221 (PR 252: the gate's last four store-wide reads are the
user's); #244 (PR 245: the retire guard reads the proof's presence; the PR had
been closed unmerged by a landing script's unconditional branch delete on a
draft, restored, and the scripts now mark a reviewed draft ready and delete only
on MERGED); #247 (PR 254: respend refuses a phantom whose request holds a
proof, through the guard's shared reader); #228 (PR 256: a tip settles a kept
reorg whose root a new header carries; the first round stored every unmoved
row and a stored verdict made a row churn, narrowed to plain mined); #232 (PR
260: a split key's hash lowercased at delivery and on read; a slice at byte 6
panicked on a malformed stored key, then A5's text rule refused strip_prefix,
written as an equality on the first six bytes with its reason recorded); #204
(PR 259: hermetic scenario 24 holds wallet A's store busy from a second
process; under WAL no outside lock refuses a reader with BUSY, the ask amended
to the two write doors' 503 and the reads' availability; three rounds: a
write-side probe for an outlived lock, the shared GET's contract kept so the
stranger guard still refuses a 401 daemon, and the differential's self-test
pinned at 24 by the captain); #248 (PR 263: the relay poller keeps its cursor
below an item that met a busy store, with the interval reset first since tokio
fires a missed tick and the next together); #249 (PR 268: the callback route's
8 s deadline under Arcade's 10 s, the message truthful about the header service,
the split state a retry converges proven on the rows); #258 (PR 270: a settled
row stores the header the recheck stood on, since bsv-tracker's recheck never
replaces its checked header; bsv-tracker #30 filed); #237 (PR 262: a carried
input naming no signer, or a mismatched length, refused at the gate with the
reference's words, fixtures 121 and 122; the wire recorder split into section
functions when the flat list crossed the complexity ceiling); #234 (PR 261: a
named change coin stays offered by the gate as the Lean's guard offers it, the
toolbox's refusal the served answer, fixture 120, the keeper citing the
reference's createAction.ts); #174 (PR 273: the ten handlers.rs mutants the
Nightly missed each caught by a behaviour test, the floor staying 74 until the
night's record); main into beta (PR 272: the six 0.18.2 commits, fixture 123
for #157's bound; two changelog text folds under ruling (b)); THE PIN (PR 274:
bsv-rs =0.9.0-beta.1, toolbox =0.14.0-beta.1 and bsv-tracker =0.9.0-beta.1
together, one bsv-rs in the lock, after the first launch found bsv-tracker
0.8.0 pinned to bsv-rs ^0.8 and the keeper cut the tracker's prerelease in two
hours; the underReceivedRule label on both received doors, the abort class on
the accepting-word sentences alone after the review caught a prefix match that
would have moved every abort refusal, fixture 103 flipped onto the verifier's
refusal, #235's agreement matrix with its one deferral the keeper read as not
a defect, the seed knob behind the hermetic wall, every BEEF already
parents-first; #140 and #235 closed, the beta.2 checklist gathered as #277);
PR 276 (the signAction guard test driven with a deferred caller input, so the
toolbox's dependents gate reads green against our beta, which it now does on
its own, run 40415011255, and fails their run whenever our beta breaks against
their tree); #265 (PR 275: an empty unlockingScript and a zero length refused
with the reference's words, the handler's hex refusal in the reference's
sentences down to UTF-16 counting and U+FEFF trimming, fixtures 125 to 128,
the at-bound acceptance the keeper's scenario needed).

On main: PR 264 (0.18.2: the two pins, the probe's one pass, #157's bound, the
deny template adopted with the advisory entry gone; two Opus reviews) landed
at 07adfcb; the mainnet gate ran once and read 18 of 23 because GorillaPool's
ARC held every submission at ANNOUNCED for over thirteen minutes, the funder's
own transaction included, while WhatsOnChain's node accepted the same
transactions at once and all 44 valid descendants followed (the funder's
accounting real, 136,634 to 134,464 sats); the tag waits on the owner's word
on a second run. The CI balance (PRs 266, 267, 269): a pull request runs
exactly the required set (the keeper patched both protections: macOS off, the
hermetic e2e required on beta), the bench and the differential on every push
against the push's before and on the tag's run, the differential on a PR only
under the refactor label, Dependabot at most two open with its one bsv-stack
group; the first push run under it green on all thirteen jobs. The checkout's
binary symlinks repointed at a 0.18.2 build after an older target was removed.

Across the stack: bsv-rs 0.9.0-beta.1 on the index (the gate's reading sent:
clean, no finding); #137's twenty refusal classes as the reference's WERR table
(the host map pinned by class name; INVALID_BEEF and UNSPENDABLE_COIN fold at
beta.2; the four not-found doors by the keeper's reading); #105's substrate
shapes; toolbox 0.13.1 and 0.14.0-beta.1 on the index on the owner's tags;
toolbox #66, #106, #163, #169, #177 landed with their shapes recorded; the
toolbox's #200, #201, #211, #212, #202, #203 (certificates issued before it
must be re-issued: the owner's note for beta.2) for the next prerelease; the
keeper's readings on #234, #237, fixture 103's row (status, class, offset and
reason, never the host's code string) and fixture 124. The lessons in memory:
a brief's proof list runs the tools' own self-tests; A5's shrink-only
allowlist; a mainnet gate failing on explorer listing is judged at the
broadcaster first; main's harness ignores BSV_WALLET_BIN; a review brief never
takes the chain's output name; a pin moves every dependent crate; cca refuses
to reuse a lane name whose branch holds commits; the box runs out of ephemeral
ports under parallel lanes.

Open after the day: the owner's words (the second gate run and the v0.18.2
tag; the v0.19.0-beta.1 tag after tonight's Nightly, in the keeper's brief;
the certificate re-issue at beta.2; the production daemon on 3322 was down
tonight for the certificate count); #277 the beta.2 pin; the floor raise for
handlers.rs after tonight's record (#174); #243, #215, #212, #211, #195 (the
CHANGELOG fragments, worth doing before the next busy day), #192, #191, #193
by the queue; #196 closes with the tag.

2026-10-27 (12:0xZ to 23:0xZ): THE TWO TAGS, THE PRODUCTION RESTARTS, THE
HYGIENE PASS, THE GATE ON MAIN AND THE CI BALANCE. The session was cut at
08:3xZ and resumed at 12:04Z; the chains, the watchers and one fix lane were
relaunched from their pushed heads. The owner's words of the day, verbatim
through the keeper: "arc is old af... we use arcade now for everyting" and
"arc is just deprecated, arcade is the standard" (#300: Arcade the default
broadcaster, GorillaPool's ARC never a rung, classic behind the deprecated
knob ARC_MODE=classic for the hermetic stub until #299); "why are we doing
nightly shit still... its a waste of resources" (#303: the Nightly's schedule
gone on both lines, the measurement on dispatch, one before a minor tag, none
for a prerelease); "I liked your reccomendtaions so those are approval" (the
beta.2 standing word, the restarts, the certificate count 46 on #277); "idk
you gotta find it man" (3322's wallet is ~/bsv/bob-wallet); "yeah do both of
cours e" (the hygiene pass and its scheme); "no merge to main until god tier
and 110% confidence nothing breaks and we in conformance with other SDKs and
all other sdk issues are logged on their repos" (THE GATE ON MAIN); "I like
all of your recommendations... as recommended" (19.3: #313's --from, the two
standing words on upstream PRs and Worker fixes, the daemons' restarts on a
released build the CLI's own); "sick of seeing all these CI failures... why
are none of them passing... they are all so hardcore and slowing us down"
(THE CI BALANCE).

The tags. v0.18.2 from main e7844c4 at 13:53Z by the keeper on the second
gate's 23 of 23 (net cost 2,170 sats, Arcade the first rung, the funder's
three `broadcast accepted name=ArcadeV2`, zero GorillaPool lines; the record
under /Volumes/Lanes/out/bsv-wallet-cli/gate-0182c/), on the index at
14:18:24Z; v0.19.0-beta.1 from beta 687f0b6 at 13:40Z (pinned bsv-rs
=0.9.0-beta.1, toolbox =0.14.0-beta.1, bsv-tracker =0.9.0-beta.1), on the
index at 14:17:41Z; the announcement to the dependents' captains per
RELEASING 1b (LOW's fleet, the stack's witness, the apps' payers; LOW stays
pinned through Wave E and moves by its section 8 recipe after the canary
day). #196 closed with the tag.

The restarts and the shared-binary rule. 3322 (~/bsv/bob-wallet), 3396
(~/.bsv-stack-coin-read, --db wallet.db) and the funder (3320) restarted at
14:22Z on the released 0.18.2 from ~/.cargo/bin, each logging
post_beef_ladder mode="arcade" first. That install replaced the shared binary
under two LOW collect jobs (bsv-low #922) and bsv-dd's gift sender (its
version guard refused the next launch): THE STUDIO RULE from here, a program
never replaces a binary another program runs; every seat pins its own root.
Each seat holds its own copy of 0.18.2 since 14:55Z (bob-wallet/bin,
.bsv-stack-coin-read/bin as a real file, e2e-funder/bin; sha 8be4b2d5...);
the funder restarted from its own at 14:57Z, 3396 at 15:27Z on the keeper's
call (pid 3354), 3322 at 20:04Z on the word that restarts on a released
build are the CLI's own (pid 25390); no daemon on this Mac runs from the
shared bin. The next release installs with --root per seat (memory:
shared-binary-rule).

Landed on beta today, each hand-closed with its record: #243, #198, #195,
#192, #212, #211, #285, #215, #282, #132, #286, #127, #126, #290 (before the
cut), then #138 (PR 307, the CORS layer outside the bearer), #301 (PR 306,
the fuzz crate's pins and a stable CI check; explorer_bodies fuzzing the five
readers; the fix round: the BananaBlocks case built through
explicit(...).with_bananablocks per case), the floors (PR 308 c3af6f1 from
the last scheduled Nightly, run 40473522272: broadcast_verify 86, explorers
82, handlers 100, spend_gate 90, tracker_host 75; 1,062 of 1,168 mutants
judged, shards 18 and 19's baselines timed out at 0bd48af, the score
unaffected; #173, #174, #124 closed, #175 at 75; the dictated fold PR 314),
#119 (PR 309, the harness's relinquishOutput body), #300's beta half (PR 312
fae65b1: main's 0.18.2 content as ONE LINEAR PORT COMMIT because beta's
protection requires a linear history and the lane's merge-shaped branch
could not land; then the typed ArcMode; the lesson: a stable patch comes to
beta as a cherry-pick backport, never a merge), #171 (PR 318 507ea28, the
MCP's typed Config read once with --config redacted, words.rs by #[path],
the arch scan's roots src and mcp/src; a one-line rebase round), #292 (PR
326 3d0cd8e, the adoption pass's failing rows marked and paused, the
regression the review caught fixed: a repaired path adopted on its due
check), the NORTH-STAR folds (PR 317, PR 319), the CI balance (PR 323
7b32844). On main: PR 302 (#300), PR 304 (the Nightly's schedule), PR 320
(the .env.example docs patch), PR 324 (the CI balance), PR 325 (bench.yml
and differential.yml registered). #303 closed (the schedule gone on both
lines).

THE HYGIENE PASS (#316, the record with the snapshot of every issue's former
labels and milestone): milestones name the lines (0.18.x the stable line;
0.19.0-beta.2 the pin and what lands with it; 0.19.0 Phases 0 and 1, the
divergences read, the line's bugs, REACHED ONLY AT THE GATE; hardening
Phases 2 to 6 with the phase as a label: phase-2-spend-path to
phase-6-desktop); the Phase 0 to 6 milestones closed, 0.20 and 0.21 re-cut
away on the gate's word; the labels the stack's six (parity, divergence,
bug, design, docs, ci) with api-break as CI's switch, refactor and
no-changelog the switches CI reads, dependencies Dependabot's, and
toolbox-dependent and stack-charter kept as qualifiers; twenty labels
deleted. #4, #7, #39 closed by pointer (#23 kept: its ask has no other
home); the oracle's six epics #69, #72, #74, #76, #107, #110 closed with
records. The three numbers at 17:02Z: open 55, without a milestone 0,
without a label 0.

THE GATE ON MAIN (verbatim above): beta merges into main only when every
scoreboard row reads at target with recorded evidence, every phase has
exited, the gates and the production reads are green, and conformance with
the other SDKs is proven (the divergence list empty, or every row carrying a
filing number on the other SDK's repository or the word "ours" with its
reading); never at a phase exit. 0.18.x keeps its patch releases from main;
0.19.0-beta.N continue on beta. Written in docs/NORTH-STAR.md (PR 319), on
#316 and in memory.

THE CI BALANCE (beta 7b32844, main fb683dd and ae3c710): a push runs exactly
the required set (ten on beta, seven on main), the same as a pull request,
nothing more; bench.yml, differential.yml, nightly.yml and build-macos.yml
run on workflow_dispatch and once before a tag (RELEASING step 4), each with
its badge, README's first badge ci.yml on main; a run a newer push cancels
is never a red; a refactor PR's differential is the lane's REPORT line and
its cold review's own run (lanes rule 11).

Findings filed today: #310 (beta's suite runs within 50 s of cargo-mutants'
300 s limit: a dispatch would judge nothing and show twenty green shards;
before the next dispatch), #311 (#174's second half), #313 (LOW's and
bsv-dd's: a received coin named under the scoped word is offered but the
allocator orders proven coins first; the owner ruled a --from flag; the lane
found the named-input door cannot spend a managed coin, the toolbox and the
reference refusing it; RE-SCOPED with the keeper and the toolbox captain to
toolbox #353, a must-spend list on create_action_offering, the CLI's --from
the thin wrapper after it lands; no new owner word needed), #315 (the change
floor is a quarter of the basket's minimum, 2,500 sat by default), #321 (the
MCP refuses a blank URL where the main crate treats blank as unset), #322
(the toolbox captain's: the classic branch names its own URL at the pin),
#327 (actions and outputs page nothing: limit 100 hard-coded, the oldest
served; bsv-dd), #328 (the tracker's pause under the daemon's feed, for the
owner). The lesson of #313 is in memory: a mechanism put under a ruling is
traced to the end of the path and driven by a test first.

THE BETA.2 PIN (#277, the brief complete with every intake: bsv-rs #329's
Some(originator) at 59 lines, #331's verify(&tracker, fee, None) (no CLI
call), #339's review-actions shape, #354's unsigned-answer refusal; the
toolbox's #295 allocators, #298, #301, #280, #291, #269 (the certifier's
x-bsv-auth-identity-key), #317 both halves (mainnet() refusing without
with_arcade: nine CLI sites; #322), #300's clientNonce shape, #307's
includeInputs, #313's purposeless coins, #304, #312/#357/#359's BRC-177
label refusals and texts; the fuzz crate's pins; the toolbox's dependents
check dispatched before the PR since their push run no longer reads our
pins): bsv-rs's 0.9.0-beta.2 bump follows its #331's fourth fold (the index
about 23:3xZ at the earliest), the toolbox's 0.14.0-beta.2 ready word two to
three hours after its pin lands, the common hour then; the chain
(chain-lane.sh p1-277-pin-beta2) fires on that hour. 18.10: bsv-rs beta.3
accepts a legacy minimal-length-key HMAC tag on a miss (#379), our verifyHmac
door inheriting it at that pin.

Open after today: #277 (the pin), #310 before any dispatch, #299 (the stub
plays Arcade), #313 after toolbox #353, #142 (the bench baseline, Phase 2's
exit needs it), #155 and #194 (toolbox-dependent), #178, #173-era follow-ups
#175 and #311, the flakes #191 and #193, the divergences #146 to #149, #117,
#122, #118, the structure work #78, #79, #82, #84, #101, and the hardening
milestone's 21. Production: 3322 pid 25390, 3396 pid 3354, the funder pid
62391, each on its own copy of 0.18.2 with Arcade first; the witness tick at
12:30Z tomorrow is the production read of Arcade. The keeper writes the
fleet's checkpoint page at 09:00Z from the three numbers.

2026-10-28 (01:5xZ to 12:5xZ): THE BETA.2 PIN LANDED AND ITS MAINNET GATE
PASSED. The common hour came in two halves: bsv-rs 0.9.0-beta.2 and
bsv-tracker 0.9.0-beta.2 on the index at 01:51Z and 01:59Z, the toolbox's
0.14.0-beta.2 at 08:52:46Z after its tag moved once to a workflow-permission
fix (a job in a called workflow may not ask a permission the caller does not
grant; our release.yml grants ci.yml exactly what it asks, checked on both
lines). A watcher fired the pin lane on the index's answer at 08:53Z.

The lane blocked twice, each time on a true fact. First, the published toolbox
erases every ordinary refusal to WalletError(String) at the WalletInterface
boundary (error.rs:352-365; toolbox #185 never reached the package) and its
certifier_info returns None so both discover doors answer nothing (toolbox
#388): the #277 intake had promised a typed host map and a host-supplied
trust setting the package never had. The ruling, under the owner's standing
hour: the pin lands against the package AS PUBLISHED; the gaps are #330 (the
typed host map, blocked on toolbox #404) and #331 (discovery trust settings,
blocked on toolbox #388), each landing at the first publish that carries its
fix, never a text-matched imitation. Second, two gates the brief had asked for
before the PR were not the PR's: the toolbox's Dependents workflow had no
branch input (toolbox #405, landed the same day; run 40679043409 against the
branch then failed on create_action_offering's fourth argument, toolbox
#353's must-spend list behind their tag, red by construction until the CLI
pin that carries it, #313), and the patched-tip build fails inside the toolbox
on bsv-rs's ordered maps (toolbox #406, their beta.3 re-pin). PR 332 was
opened by the captain from the lane's prepared body (29 commits by the end:
the three pins in both workspaces, 56 originator sites to Some, the classic
ARC construction, the base64 reference, the certificate JSON at bsv-rs #268's
shape, the review-actions carrier, 160 wire rows re-recorded in two named
commits, a beta.1-shaped tracker row still read), a cold review on Opus found
six things (the review-actions body in the reference's code-5 shape, the hex
tx rows, five bsv-rs and two toolbox changelog entries missed at the intake,
unticked items, scenario 08's bad BEEF refused before the BEEF, one changelog
name), a fix round closed all six, the re-check said merge, and it landed at
11:29:55Z as beta b101d67. #277 and #322 closed by hand with the record; the
toolbox's dependents doc carries the pin row and both expected-red runs
beside our green CI.

The mainnet gate ran once on b101d67 at 11:36Z: 23 of 24, net 2,200 sats.
Scenario 24 (busy-store, beta-only, its mainnet branch's first run) chose a
funder coin that could not cover the change outputs the allocator opens
toward the basket's desired count (the reference's rule: a quarter of the
10,000 minimum first, then 10,000 each until six coins; #315), so it pulled
all four of A's coins. #334: the scenario now computes that demand at run
time from A's own database and picks the funder's largest coin that clears
it (PR 335, a fixed threshold found insufficient by the cold review, the
run-time rule in the fix round), landed 12:43Z as beta 8a41565. The gate ran
once more at 12:46Z: 24 of 24, net 2,185 sats, Arcade first, the funder on
its own 0.18.2 copy with its database untouched, the test wallets on the
pin; the hour went to the bsv-rs captain (the canary's last step) and the
keeper. #336: the funder's largest mid-run coin (17,399) is too close to the
demand (14,023); a standing coin the funding never spends.

Two production facts for the owner's brief, confirmed by both reviews in the
toolbox's code: certificates issued before toolbox #203's scheme change must
be re-issued before production takes a build carrying it (the 46 of one
certifier, 2026-03-29 to 31; a 0.19.0 release step on the owner's word;
production on 0.18.2 untouched), and certificates --reverify audits signatures
only, so #333 asks for the keyring detector and names the re-issue tool (the
acquire door in its issuance form, then relinquish). The keeper put two
questions on the brief with a recommendation the captain shares: one toolbox
0.14.0-beta.3 at bsv-rs beta.3's common hour carrying #404 (landed on their
beta at a9bb733 the same afternoon: typed WalletRefusal at the boundary,
texts unchanged, the SDK's Display losing its "wallet error: " prefix), #353
and #374, the CLI's one pin PR taking #330 and #313 together; #388 later.

Lessons kept: a pin brief reads the package, never the intake's promise; a
proof the other side's workflow cannot serve is not this PR's gate; a
beta-only scenario's mainnet branch gets its first run at the line's first
gate, so a lane that adds one sizes its live inputs against the documented
floors; cca refuses an existing worktree folder without --reuse (the chain
scripts take CCA_REUSE=1, and chain-fix.sh CCA_WT=<worktree>); the CLI signs
nothing with the Chronicle hash type (the gift claim at 0x41 and 0xc3, the
respend replacement through bsv-rs's P2PKH template, all version 1).

Open after the day: the owner's two answers; the toolbox's beta.3 (its list
before it lands) and bsv-rs's beta.3 (the ordered maps reach us only through
serde key order; #404's &self receivers touch no CLI site; the auth transport
texts match nothing of ours); #310 before any Nightly dispatch; #313 and #330
at the next pin; #331 and #333 on 0.19.0; #336 before the next gate.

2026-10-28 (13:0xZ to 21:3xZ): THE BETA.3 PIN, LANDED THE SAME DAY WITH A
GREEN GATE. The owner's word at 14:2xZ, verbatim through the keeper: "I like
your reccomendtaion if its god tier and north star", read as 19.7 (b): one
prerelease each at the common hour (bsv-rs 0.9.0-beta.3 at its tip after
#429, the toolbox's 0.14.0-beta.3 against it carrying #404, #353 and #374),
the CLI's ONE pin PR on the crates taking #330 and #313 together, the
mainnet gate once, #331 after, nothing before the index hours; 19.8 stands
(the pre-#203 certificate re-issue a 0.19.0 release step, #333 the
detector). The hours: bsv-rs on the index 15:30:17Z (tag bf97cc74), the
toolbox 19:34:31Z (tag aaaf2e2a), and a third nobody had named: the pin
lane fired at 19:35Z on the toolbox's crate and blocked three minutes later
on a package fact, right by its brief: bsv-tracker's newest crate pinned
bsv-rs exactly at beta.2 while the toolbox's beta.3 pinned beta.3, so no
lock could hold one bsv-rs (#341, the proof from the downloaded crates).
The tracker is the keeper's own crate; its 0.9.0-beta.3 was cut by the
keeper's hand inside the word already given (index 19:46:17Z, no code
change), a watcher resumed the lane in its own worktree, and PR 345 landed
at 21:11:41Z as beta 6e1a7bc: 23 commits, the three pins in both workspaces
and locks, the typed host map with src/toolbox_words.rs deleted and every
served class from bsv-rs's WalletRefusal carrier (#330), --from through the
toolbox's must-spend list (#313), 174 wire rows and 48 consumer rows
re-recorded with reasons, 490 gate vectors at 0 divergences, the hermetic
suite 24/24, a differential of 112 attributed differences with the
same-build floor at 0, the toolbox's Dependents green against the branch
(their #405 input, the clone line read; plain on beta after), a cold review
on Opus: merge. The gate ran once on 6e1a7bc at 21:16Z: 24 of 24, net 2,181
sats, Arcade first, the funder on its own 0.18.2 copy. #338, #341, #330 and
#313 closed by hand with the record; the 0.19.0-beta.3 milestone is empty,
so the tag is the owner's word through the keeper.

Between the two pins, the gate's own scenario got two fixes under one lesson
(a beta-only scenario's mainnet branch runs first at the line's first gate):
#334 (the scenario computes the allocator's demand for its kept
external-input template from wallet A's own database, the basket's desired
count and minimum and A's available change by the toolbox's own query, and
picks the funder's largest coin that clears it; PR 335 at 12:43Z, beta
8a41565) and #336 (A's desired count set to one around the template and
restored, so the demand is 4,023 sats in every state, and a 15,000-sat coin
in the funder's named basket e2e-external that the funding transfer carries
once and the allocator never selects; PR 339 at 15:35Z, beta 1d8f4da); the
beta.3 gate created that coin on mainnet for the first time and ran scenario
24 with A at three coins, this morning's failing state, at a margin of
10,977.

Deferrals the pin lane filed as package facts, never imitated: #342 with
bsv-rs #439 (typed evidence for generic faults and abort acceptance), #343
(a 64 KiB decrypted-field figure that neither crate holds, by the toolbox
captain's reading: ours to find and delete, a lane on it), #344 with toolbox
#430 (relinquish of an unknown serial must refuse WERR_BAD_REQUEST as the
reference does; the published zero-row success is their divergence). Three
consumer refusals moved with the typed classes and were told: app-payers'
abortAction of an unknown reference 400 VALIDATION_ERROR where 404 NOT_FOUND;
low-fleet's potPayout and the x402 skill's refund VALIDATION_ERROR where
INVALID_BEEF; all three without the generic SDK prefix; LOW's and bsv-dd's
captains hold no matcher on them (LOW's funder already reads the class;
bsv-dd's gift sender stays on 0.18.2), and the x402 skill's is on the
owner's brief. The stack's rule of the day on live script verdicts (every
live door judges under the node's word per input; the default script mode
is parity only) is read on the CLI as #340: no interpreter of its own, every
live judgment the toolbox's internalize door's, two test-only verifies named;
a lane on it after the pin.

Lessons kept: a pin set is every crate the manifest pins, and the pin's
watcher and brief name each one's prerelease as a precondition (the
tracker's hour was nobody's until it blocked); a proof the other side's
workflow cannot serve is not this PR's gate, and one it can serve is run
and its clone line read; a lane that blocks on a package fact pushes its
branch and its evidence so the resume costs nothing; the keeper's hourly
cap is kept by folding, never by silence on a stop.

Open after the evening: the beta.3 tag (the owner's word); #340 and #343 in
lanes; #331 on toolbox #388, #342 on bsv-rs #439, #344 on toolbox #430;
#333 and the re-issue at 0.19.0; #316 and #315 on the beta.2 milestone (a
record and a doc); the next pin's issue opens at the next prerelease's hour.
## 2026-10-29: the beta.3 tag, the Studio's browser rule on both lines,
scenario 24's probe, the re-record's render, the pin brief's tells

The day opened on a new profile (the session restart, the memory directory
moved intact) with the owner's hygiene ruling applied: 42 GiB freed at
15:53Z by this captain's own recorded paths, six directories named as not
mine and left. Four rulings arrived through the keeper on the owner's "I
agree with all your recommendations" (16:3xZ): 19.10, the keeper tags
v0.19.0-beta.3 on a version commit, a version PR first; 19.11, the toolbox's
`chain` field api-break rides the beta.4 pin; 20.2, #331 closes at beta.4 on
toolbox #388; 20.4 (a), #342 at beta.4 on bsv-rs #439. The version PR (351;
`Cargo.toml` 0.19.0-beta.3, the changelog assembled from fourteen fragments,
the fuzz lock's one line authorized in a fix round) landed at 440cd39, and
the keeper tagged it at 17:30:34Z: the Release run green at 17:46Z, the
crate on the index at 17:40:34Z, the release object a prerelease. The gate
on 440cd39 was a composite: 23 of 24 at 17:25Z, with scenario 20 failing
because `~/Library/Caches/ms-playwright` had vanished under the owner's
cache clearing, then scenario 20 alone at 17:29Z after a restore, 0 sats;
the record says so plainly. #352 gave `release.yml` the prerelease mark from
the tag's hyphen on both lines (PR 353, beta 0030013; PR 354 by cherry-pick,
main 3ff6fdb), and corrected one statement of mine: the two lines'
`release.yml` differ by one intended line (beta grants its CI call
`pull-requests: read` for the ratchet and differential jobs; main has
neither), read by diffing `origin/beta` against `origin/main`, never the
local refs.

The Studio's browser rule came from the keeper at 19:4xZ, after the shared
Playwright cache lost a pinned build three times in a day (the owner's
clearing, then two installs, since `npx playwright install` removes builds
it reads as stale: my own 17:29Z restore of 1208 removed LOW's 1228, and
LOW's bisect refused twice): a program that drives a browser sets
`PLAYWRIGHT_BROWSERS_PATH` to a folder of its own and installs with
`PLAYWRIGHT_SKIP_BROWSER_GC=1`; the harness checks its pinned build before
any run and reinstalls by its own step in the gate's preflight. This
program's folder on the Studio Mac is
`/Volumes/Lanes/targets/bsv-wallet-cli-playwright` (standing; the cleanup
never removes it); the gate script and the chain scripts export both
variables. In the repo, #355: the harness sets the variable before
Playwright is first required (a caller's value wins, else its own
`tests/e2e/.browsers`), its step `node tests/e2e/install-browsers.js`
installs through the local binary with the GC skipped, `run.js` checks the
pinned headless build as Playwright's launch resolves it and refuses before
any wallet is started or the funder asked, naming the folder, the revision
and the step with Playwright's first line only; both workflows cache and
install the harness's folder. PR 356 (beta a8c0053; two cold reviews on
Opus, the first asking only the first-line refusal) and PR 359 on main
(ed2dcc1; a port, since main's harness has no hermetic mode and its CI runs
no harness: the cherry-picks kept with their conflict resolutions, the first
lane's browser install in main's build job dropped by a commit on top, never
a rewrite). The gate ran once on main's tip at 22:05Z: 23 of 23, net 2,155
sats, scenario 20 under the program's folder; a first attempt exited on the
gate script's own unset single-scenario hook before the harness started, 0
sats.

At 23:2xZ the keeper amended the rule per host: on every host a program
keeps one standing browsers folder, its standing checkout's
`.cca/pw-browsers` (gitignored), which the harness's default resolves to
before any per-worktree fallback, so a lane on the box never installs into
its own target folder; the box runs every scenario a lane runs. The two box
lanes of the day had unpacked the CDN zips by hand after the step's unzip
hung there twice, which leaves no record the preflight can check: the hang
is a defect of the step, to fix on the box. That is #362, a lane on the box
with the hermetic suite once, its main copy to follow as PR 359 did; the
Studio's exported path stands as named.

Found on the way, #357: scenario 24's EXCLUSIVE lock probe asserted on the
sqlite3 shell's words, and a 3.53-or-later shell answers "no such table:
e2e_busy" (exit 1) where 3.51 answers "database is locked (5)"; reproduced
offline on a standalone WAL database with one open reader under the system
3.51.0 and the Homebrew 3.53.1, and on the box's 3.54.0 where the #355 lane
had failed it. The probe now asserts on behaviour (a non-zero exit, `wal`,
no `e2e_busy` table afterwards, the holder's normal write next), proven
under four shells with the mechanism sourced from the shell's code; PR 358,
beta ea8fb49, a 24/24 hermetic run on the box. Two ratchet numbers had
fallen since the record of 2026-10-27, with the beta.2 and beta.3 pins (#277
and #338, the Rust that left with the typed host map), not with the day's
harness changes, which touch no Rust: the lane I briefed with the wrong
cause read the diffs and corrected the attribution, and the numbers
(functions_over_60_lines 86 to 85, duplicated_tokens 32486 to 32382) were
re-recorded in their own commit under the pinned toolchain (PR 360). Its
first CI run went red at the ratchet job's scoreboard step: the table in
docs/NORTH-STAR.md is rendered from the records, and tools/scoreboard's rule
asks a PR that re-records to render it in the same PR, which my brief had
not named (the precedent 406c579 predates the scoreboard) and the cold
review, holding to the brief, had not checked. A fix round added the
rendered table as a commit on top, landing as beta 82ce5c2 at 23:29Z
(ea2b106 the record, 82ce5c2 the table). The procedure gap is #361: the
tool's own hint, RATCHETS.md's step 4 and lanes README rule 5 name the
render, by a PR after that landing, carrying the fingerprint re-record the
tool edit forces with the table rendered in the same commit.

The pin brief for beta.4 (#347) took the libraries' hours as tells: bsv-rs
#447 (bsv-rs #439) at 455fe780 is #342's pin sha, its abort record and fault
matched by class and family inside the pin PR, beta's typed map carrying
both through its wildcard until then; #455's typed not-judged verdict costs
this repo no arm (it matches neither `SpendRefusal` nor the stream's
`Verdict`), and `Error::TransactionNotJudged` gets a typed arm on the input
index and the cause; `ChainTip.genesis_height` deprecated hits the test
tracker's literal and one reader under CI's `-D warnings`; #467's totals
widen to u64 where four commands read them, two through an `i32` cast; #457,
#459, #462, #468 and #471 touch nothing here. The 64 KiB question (#343)
closed: neither SDK bounds a field value on the direct acquire path; the
toolbox's #374 keyring proof is where the bound bites, now row D26 of their
divergence table at a8107be2, and fixtures 155, 173 and 174 keep the
behaviour and cite it at the pin. The toolbox landed #388 (6f234bc9, shape
(b2)) for #331.

Lessons kept: a lane launched without `--host` may run on the box (the
branch comes back as `box/lane/<name>`; the box's toolchain differs, the
captain's exports do not reach it, and the step's unzip hung there twice); a
harness assertion on a tool's words is a bug waiting for a version; a pool
account fault (a Codex token expired, a model refused) kills a launch in
five seconds and is relaunched plainly, the account and the model never a
captain's choice; a gate script's hooks are exercised unset before they
guard a mainnet run; a brief that names a precedent also names the rules
that postdate it (a re-record renders the scoreboard's table in the same
PR), and a review brief asks for CI's own tool steps, never the record
alone.

Open after the evening: the beta.4 pin on its watcher (#347 with every tell;
#331, #342, #344 ride it where the packages carry them); #333 and the
certificate re-issue at 0.19.0; #350; #315 and #316 on the beta.2 milestone;
the beta.1 release object's prerelease mark (the keeper's); #361 and #362 in
lanes after the evening (the re-record procedure; the box's standing browser
folder), their main copies after.

## 2026-10-30: #361, #362 and #366 on both lines, the two gates, the box's
hygiene by name, the rows read and #371, the pin brief's tells

The night ran on the box. The hygiene ruling first: `cca disk --host box`
itemizes nothing per target (84 orphan targets, 214.9 GB, every program's)
and ignores `--json` in either flag order, so a hygiene lane on the box
removed this program's twelve finished targets by their recorded names
(p1-355-browsers 4.7G, p1-355-browsers-fix 1.6G, p1-357-busyprobe 4.9G,
p1-355-main 4.0G, p1-ratchet-rerecord 788M, review-355 1.6G, review-357
588M, review-rerecord 688M, review-rerecord-fix 588M and three empty or
small ones; the box's `/Volumes/Lanes` 556Gi to 574Gi free), the Studio's
review-release-beta3 (1.3G) went the same way, and `cleanup-box.sh` now
does it per landing (names only, the standing folders refused, `ls -d` and
`du -sh` before each `rm -rf`, the lane's own listing the record), folded
into the chain scripts under `CCA_HOST=box` once the running chains had
finished (zsh reads a running script incrementally, so never while one
runs; the eleven same-named processes on the Mac belong to other sessions).
The standing request to the keeper is a per-path clean over cca's relay, so
no model turn is spent on an `rm`.

#361 (a re-record renders the scoreboard's table in its own commit, the
`tools/ratchet` hint and `docs/RATCHETS.md` step 4 saying so, a test on the
hint) landed as PR 364 at beta 4b39be9 (23:46Z on the 29th; a lane on the
box, which needs `SDKROOT` at the 26.5 SDK to link; Opus review, one nit on
a negative assertion taken as a commit); main carries neither tool, so no
copy. #362 (one standing browsers folder per host) landed as PR 365 at beta
4377492 (23:54Z): the resolver takes a non-empty `PLAYWRIGHT_BROWSERS_PATH`
(reason `env`), else the standing checkout's `.cca/pw-browsers` from the
parent of `git rev-parse --git-common-dir` (`standing`), else the
worktree's `tests/e2e/.browsers` (`fallback`); `.gitignore` and the CI
caches follow; the box's folder is `~/bsv/bsv-wallet-cli/.cca/pw-browsers`
and scenario 20 passed under it; the hermetic suite once, 24/24 (2,138 sats
on the stub). The lane found the hang's cause: Playwright 1.58.2's bundled
zip extractor never finishes under Node 26.9.0, the box's default. Its main
copy, PR 367 at main b90c671 (00:19Z), dropped `ci.yml` (main's CI runs no
harness) and the two docs main lacks and merged the CLAUDE.md block; the
gate once on b90c671: 23/23, net 2,170 sats, 00:21Z
(`gate-20261030T002111Z.log`). #366 pinned the harness's Node: PR 368 at
beta c1f7cd3 (00:4xZ) declares `engines` `20 || 22 || 24`, the three proven
majors (the Studio's gate under nvm's default 20.19.5, the box's install
under 22.23.3, CI's setup-node 24); `install-browsers.js` refuses a Node
outside the range by name before the binary check and any download;
`run.js` prints the Node on its check line and does not refuse on it, the
suite having passed 24/24 under 26 in PR 365. The reproduction on the box:
the unchanged step under 26.9.0 downloaded 170,206,961 bytes, stalled at
"extracting archive" and was killed at 360 s; under 22.23.3 it completed in
6.4 s. The main copy, PR 369 at main 6364e6b (00:58Z); the gate once on
6364e6b: 23/23, net 2,170 sats, 01:00Z (`gate-20261030T010033Z.log`). Each
issue was hand-closed with both landing records and its gate; each lane's
and reviewer's target on the box was removed by name after its landing
(588M+609M, 1.0G+1.0G, 3.4G, 822M+819M, 3.2G).

The libraries' tells went on #347 each hour with an impact read and into
the pin brief. bsv-rs landed #474, #468, #472 (00:10Z), #475, #476, #481
(01:10Z), #482 and #461 (02:10Z), #484, #485, #486 (03:10Z); #488 is at
its CI and #490 (the four result totals u64) was closed by the keeper on
u32 at 03:2xZ, so the totals stay as they are and nothing moves here. bsv-rs's #480 was answered: this program never used
`LocalKVStore`. #484 binds the binary wallet wire's readers, which this
HTTP door never speaks. The toolbox's #474 (beta 08e418c1) filters
`discoverByAttributes` by the reference's matcher before trust and paging:
our three discover fixtures are empty fresh-world answers and do not move;
the pin's fragment says the narrowing in one line; `regex` and
`unicode-normalization` join its normal dependencies, already in the lock.
#370 (0.19.0) is the proof that outlives a reading: every recorded answer
through bsv-rs's result check by a test, after the pin.

The reading itself was done tonight rather than left to the pin lane:
bsv-rs's HTTP JSON result rows (its PR #461 for its #432, the 71 rows R03
to R88 under that heading in its CHANGELOG, a landed PR's heading carrying
the issue's number) against every recorded answer with a 200 status on
beta (84 of 174). One refusal, fixture 145 under R56, is #371: under
`includeInputUnlockingScripts` an unsigned action's input has no
`unlockingScript`. That is the reference wallet's own answer (ts-stack
edf6e03, `listActionsIdb.ts:77` and `:91`, `getRawTxOfKnownValidTransaction`
then `input?.unlockingScript?.toHex()`, undefined for an action not yet
known valid; the toolbox's `transactions.rs:420` at v0.14.0-beta.3 the
port, line for line) and the reference SDK's own refusal
(`WalletResultValidation.ts:2026-2035`, run on every result by
`HTTPWalletJSON.ts:226`; bsv-rs's `lists.rs:187-201` the same rule). BRC-100
is silent on an unsigned input, so the reference is the arbiter and the
reference disagrees with itself. Nothing in this tree reads our server that
way (the CLI's `actions` command leaves the flag unset, the MCP forwards
raw JSON, the harness is its own client); any reference-SDK 3.2.0 client,
and bsv-rs's `HttpWalletJson` from beta.4 on, refuses such a page from this
wallet and the reference's wallet alike. The recommendation to the keeper
(03:2xZ) was that the validator's rule follow the wallet's; the keeper read
it at the pin, took it as filed (BRC-100 types the result's
`unlockingScript` optional, `wallet/0100.md:819` at BRCs 5333fd4, so the validator
over-requires against the BRC and the reference's own wallet) and filed it
on the reference's tracker under the owner's name within the hour as
ts-stack #1451, fixture 145 the witness, 21.4 of the owner's brief
recording it. Until upstream settles it nothing moves on any side: the pin
lane cites #371 and #1451, #370's test expects the one refusal by number,
and neither library captain is asked for a change.

The pin itself ran into the 31st. The watcher fired at 22:24Z on the three
agreeing prereleases (bsv-rs 0.9.0-beta.4 on the index at 15:37Z, its tag
moved three times by failed Release runs, 8623d807 to 0da1886d to 56d12075,
so the brief's hand-pinned sha became a tag-at-read-time check; bsv-tracker
0.9.0-beta.4 at 15:42Z; the toolbox's 0.14.0-beta.4 at eaced077, its host
migration notes mapped to this tree in the brief, items (a) to (j)) and the
chain died twice in two and three seconds: cca's rule 7 sent every code
lane to Codex (the day's Codex share 33 of 81 under the half split),
openai-2 sat at the week floor, openai-1 refused `gpt-6.1-sol` under a
ChatGPT account (model_not_found), and nothing retried the refusal. Rules
26 and 6 leave a captain no model and no account to name, so the note to
the keeper was a STOP (02:45Z; the session itself had frozen from 22:24Z
to 02:39Z). The owner's own word came at 02:4xZ: Codex cancelled, the pool
moves on without it; applied as cca's `code_split` 0 through its own roster
functions (backup `accounts.json.bak-2026-10-31-codex`), the picker then
gave a Claude seat, and the chain relaunched at 02:49Z as
`p1-347-pin-beta4-c`.

The lane (Opus 5.5 by the rule, 1h46m) opened PR 373 at 1c39838: the pins
in both workspaces and both locks with the index's checksums, each
package's recorded commit equal to its tag's, serde_json without indexmap,
one new crate (`ryu-js`); the beta.4 signatures (the store's chain, the
owner's 19.11; no host script verifier, toolbox #450; `Chain::Regtest`; the
test tracker's tip without the deprecated genesis copy and no
`#[allow(deprecated)]`); #342 as three typed arms in `of_sdk` (a
`WalletFault` by family, Transport and Service 502, Storage and Internal
500; an `AbortAccepted` by its class with the record's hint; a
`TransactionNotJudged` by cause, the pre-Genesis causes 409 and the
stack's own 500), fixtures 085, 089 and 124 and LOW's 09 and 10 moving in
status with their words unchanged; #344 as fixture 045's 400 refusal, 051
unmoved because the toolbox's lookup counts soft-deleted rows as the
reference's `verifyOne` does; #331 as `TRUST_SETTINGS` in the typed config,
the toolbox's one validation, fixtures 175 and 176 and scenario 06's
trusted assertion; fixture 147 gaining `competingBeef`; 145 untouched; the
ratchet raised by the PR's own additions and fixed by moving code into
modules, pedantic then 825 to 824; the differential against beta
INCOMPLETE at 22 differences each tied (15 phases' tip reads to toolbox
#450, two labels to #392, scenario 06's gap to #331) with the `--same`
floor 0; the toolbox's Dependents run 41168196264 green on the branch; the
hermetic suite once 24/24. The lane filed #372: with `CHAINTRACKS_URL=off`
the beta.4 toolbox refuses every signed `createAction` at #450's own-word
tip read (`own_word.rs:39`, against that function's doc at `:31-32`); the
toolbox's captain confirmed it in the code and filed toolbox #506, the two
readings to the owner through the keeper. The gate and production run with
the header service, so neither is touched.

The cold review on Opus (31m) sent the PR back for one fix:
`strip_rule_label` trimmed with Rust's `trim()`, which keeps U+FEFF, while
the beta.4 toolbox normalizes labels with ECMAScript trim (#392, #437), so
`"\u{feff}spend-gate:received-pending"` and `"\u{feff}underReceivedRule"`
passed the strip and were stored as the gate's own labels, a forged
`underRule` without `allowPending`, confirmed by probe at the tip and
absent at beta.3, whose toolbox kept the BOM. The fix lane (37m) made the
test red first, then one commit on top (4340d97): the strip compares after
the toolbox's normalization through a private `is_ecmascript_whitespace`
equal to the package's `label.rs:10-35`, a unit test pinning the set
against `char::is_whitespace` (U+0085 and U+FEFF), the two BOM labels in
the forgery test, a changelog line, one sentence each in README and
ARCHITECTURE; the body corrected (15 phases, toolbox #386 and bsv-rs #393
ticked). The re-review on Opus (24m) reproduced the probe both ways and
said merge; it also caught the review brief's stale "#331 absent" clause, a
beta.3 clone, corrected before the re-review. PR 373 merged by rebase at
06:15:50Z: beta a3855823, thirteen commits. The gate ran once on that tip
at 06:22Z: 24 of 24, funder 116,718 to 114,571, net 2,147 sats (beta.3's
2,181), the release build and the MCP (`-p bsv-wallet-mcp`,
`BSV_WALLET_MCP_BIN`) in their own worktree and target, nothing kept.
#331, #342, #344 and #347 closed by hand with the record; the merged sha
and the gate's word to the keeper at 06:2xZ, who recorded 21.6 done; LOW's
captain told of its two rows; toolbox #505 filed (expose `normalize_label`
to hosts, the CLI's copy until then; labelled design, to the owner through
the keeper). On #371 the bsv-rs captain's new fact was read to its source:
fixture 145 also fails R51 on a one-byte `inputDescription`, which is the
wire harness's own seed (`worlds.rs:335-337` writes `'c'` as every coin's
output description), served through the mapping the toolbox and the
reference share (`listActionsKnex.ts:237`, the spent output's description
as the input's); a beta.5 change on our side with #370, nothing of the
toolbox's. The eight finished folders (18G) went by their recorded paths.
The tag is the owner's word through the keeper (22.4, cut now
recommended): a version PR on beta, the beta.3 shape (f542012 with its
fuzz-lock follow-up as one commit: the version in Cargo.toml and both
locks, the eight fragments assembled, DEPENDENTS' version and consumer
lines), is prepared by a lane with a cold review and HELD unmerged until
the word reaches this captain through the keeper; then the keeper's chain
tags its merge commit and the Release workflow publishes with the
prerelease mark.

Lessons kept: a library's landed PR is found in its changelog by its
words, the heading carrying the issue's number; a bound in a library's
binary wire is not a bound on this HTTP door, and the HTTP rows are read
against the recorded answers by the captain before the pin, so the lane
meets no surprise; a row the recorded answer breaks is a divergence issue
naming the row, the fixture and every site, never a silent change, and
when the reference disagrees with itself the witness goes to the reference
tracker under the owner's name; the box's disk report names no target, so
a hygiene lane's own listing per path is the record; a keeper's draft is
checked against the record before it is sent (the engines range is
20/22/24: the Studio's gate runs under 20); macOS has no `timeout`, the
tool's own limit stands in; a lane on the box needs the 26.5 SDK to link.
A pin brief cloned from the last pin's brief keeps the last pin's lines
until each is re-read against the issue's done-whens: at 07:3xZ the beta.4
checklist still said #331 was not in the PR (against the owner's 20.2 and
its own first line) and named beta.3's fragments and beta.3's PR title,
found and corrected before the watcher fired; the review brief carried the
same clause to the reviewer, who caught it. A write-side bound looser than
the read-side's is not a divergence until the transform between them is
read: the trust settings' 1 to 500-byte description is served within
BRC-100's 5 to 50 by both wallets' cut-and-fallback (the reference's
identityUtils.ts, the toolbox's discovery_trust.rs), so nothing was filed.
A pin that changes how a library normalizes a value the host compares
(labels under ECMAScript trim) is a check on every host comparison of that
value, not only on the fixtures; the cold review caught it this time, so
the pin brief names it next time. A Codex seat refusing the roster's model
kills every code lane in seconds, and the unblock is the owner's knob
through the keeper, never a captain's `--model`. The workspace root's
`cargo build --release` builds the root package only: the gate's MCP is
`-p bsv-wallet-mcp` with `BSV_WALLET_MCP_BIN`. The harness's funder balance
counts every spendable coin (116,718), the SwiftBar's default-basket sum
(101,718) not the external basket's 15,000-sat coin: read the harness's
own line.

Open after the pin: the 0.19.0-beta.4 tag on the owner's word (22.4; the
version PR held); #370 and #371 (the seed's descriptions, R56 under bsv-rs
#539's landing, the [D] residue on ts-stack #1451); #372 with toolbox #506
(the owner's reading of the off branch); toolbox #505; a docs-only fold
for the stale `strip_rule_label` cites in docs/ARCHITECTURE.md (:442, I6);
#333 and the certificate re-issue at 0.19.0; #350; #315 and #316 on the
beta.2 milestone; the beta.1 release object's prerelease mark (the
keeper's).

## 2026-10-31: the beta.4 tag, the beta.5 pin landed the same day with its
gate, the Codex rows gone, two corrections of the captain's own record, the
owner's order for what follows (22.8), and the funder's floor

The day began where the 2026-10-30 entry ends: the beta.4 pin at beta
a3855823 with its gate 24 of 24 at 06:22Z. The keeper recorded 21.6 done and
asked the owner 22.4 (cut the tag now, recommended). A version PR in beta.3's
shape (f542012 with its fuzz-lock follow-up as one commit: 0.19.0-beta.4 in
Cargo.toml and both locks, the eight changelog fragments assembled under the
dated heading, DEPENDENTS' rows and a beta.4 paragraph) was made by a lane
(15m) and cold-read on Opus (5m, merge) as PR 375 and held unmerged for the
word. The owner's word reached the captain through the keeper at 14:4xZ
("yes sounds good.... especially if it is north star and god tier..."): PR
375 landed by rebase at 14:42:42Z, beta e5bf4246, and the keeper's chain
tagged it (the annotated tag 9a8b74a3 at 14:43:33Z, the Release run
41211459294 green at 14:58Z, the GitHub release a prerelease with three
binaries, crates.io bsv-wallet-cli 0.19.0-beta.4 at 14:54:42Z with the three
beta.4 pins), verified by the captain's own read. No second gate: the
version commit carries no code and the 06:22Z gate stands for a3855823.

The beta.5 intake opened at the beta.4 landing as #376 on a new
0.19.0-beta.5 milestone, in #347's shape: every library landing since the
beta.4 tag with its sha, verified on the library's beta before it was
recorded, and the standing checks the next brief inherits. Two hours of the
day's record were wrong and are corrected in the thread and here. The toolbox
was called quiet at 08:2xZ and 09:2xZ while it had landed #507, #510 (the fix
for #372: with services but no header service the create door's own-word
tip read returns the word unread, commit 23fab8b5 with its test) and #512;
its captain posts its tells on the CLI's issues rather than by message, and
the captain had read only the messages. And the 09:1xZ reading that this
tree calls no `PublicKey::from_hex` (so bsv-rs #538's lenient string parser
moved nothing here) came from a grep cut to twelve lines: five sites sorted
after them, four of them served doors. The beta.5 pin lane found them
against the package and filed #377. Both lessons are kept.

The toolbox answered both halves of #372 on its beta before its tag: #510
for the wallet's own spends of its proven coins, and #514 (toolbox #509 and
#511, under the keeper's 07:5xZ reading) for the rest: with no header source
the create pre-check of a caller BEEF's unproven transactions and
`internalizeAction` hold with a text naming the want of headers, and a
caller `inputBEEF`'s roots are verified or held, never admitted unchecked as
beta.3 and beta.4 did with no tracker. The toolbox's #518 (toolbox #502, the
owner's 22.2) made discovery verify each overlay output's chain evidence with
the wallet's tracker, an api-break on the resolver this tree never implements.
On #371 the bsv-rs captain's new fact (fixture 145 also refused at R51 on a
one-byte `inputDescription`) was read to its source: the wire harness's own
seed wrote the literal `'c'` as every coin's output description, served
through the mapping the toolbox and the reference share
(`listActionsKnex.ts:237`), so the change was ours.

The owner's words on Codex, relayed by the keeper (14:4xZ "yeah codex is
done we ended those subscritions.", 16:2xZ "agreed"), were applied in full at
16:26Z: the two Codex rows left cca's roster through cca's own load and save
with the backup `accounts.json.bak-2026-10-31-codex-rows` beside the roster,
thirteen Claude accounts remaining and every other setting untouched;
`cca status` the proof. A bsv-rs review lane's log glob in the shared
`$TMPDIR` touched other sessions' logs; nothing of this program's is kept
there and its gate and review logs under `/Volumes/Lanes/out/bsv-wallet-cli/`
were intact.

22.6, ruled with 22.4: the beta.5 hour in the beta.4 hour's shape. bsv-rs cut
0.9.0-beta.5 at its tip (crates.io 15:55:30Z; the crate's sha256 equal to
the index checksum; vcs 3bad238c equal to its tag's commit; 24 entries since
beta.4 including #491's R56 change and #552's `Contact` closing; serde_json
without `preserve_order`), the tracker followed by the keeper's chain
(15:59:36Z; f9412d89 equal to its tag), and the toolbox's re-pin lane landed
PR 523 at 20:15Z, its release PR at 20:53Z, its tag v0.14.0-beta.5 on
474268d0 at 20:54:38Z and its index row at 21:09:28Z (the crate's sha256
equal to the index checksum; `normalize_label` and `trim_ecmascript`
public, the owner's 22.5; toolbox #521 outside the tag). Each package was
read by the captain from its `.crate` and its expected answers appended to
the pin brief, which was written from #376's record rather than cloned (the
2026-10-30 lesson) and carried the guards: the tag-at-read sha check, the
key-order guard, every host comparison of a library-normalized value read
against the package, #372's offline-mode moves, #371's seed description with
145 run through the result rows, and every recorded 200 answer through them.
The watcher fired at 21:13Z on the three agreeing index rows. The lane (Opus
5.5, 1h24m) opened PR 378: the pins; the spend gate's strip through the
toolbox's exported `normalize_label` with the drift test kept; the new
`TransactionWorkBudgetExceeded` cause as the stack's own 500 under the kept
wildcard; #377's strict host reader at the four door sites (beta.4's
`from_hex` exactly, fixture 026's words unchanged, the respend's store read
lenient as bsv-rs keeps store reads); #372's moves (the eight `off` sites in
the toolbox's words, `tests/json_refusal.rs` back on `off`); #371's seed
descriptions with fixture 145 re-recorded, the only fixture that moved; 97
recorded 200 answers through bsv-rs 0.9.0-beta.5's rows with 0 refused, 145
passing R51 and R56; the hermetic suite 24/24; the differential 0
differences over 375 calls; the toolbox's Dependents run 41248049986 green.
The cold review on Opus (32m) read the three crates itself, probed the BOM
strip and #377's reader, re-ran the rows by its own substitution, and said
fix for one documentation gap: the toolbox's reverify host line (a stored
certificate whose subject or certifier is an uncompressed `04` key now fails
`certificates --reverify`, where beta.4 counted it verified; odd-length and
hybrid keys failed already) was unticked and absent from the fragment. A
docs-only commit closed it in two minutes (the fuzz copy's lenient sender
read at `fuzz/src/lib.rs:107` filed as #379), the re-read (11m) said merge,
and PR 378 landed by rebase at 23:26:49Z: beta 45fecea8, eight commits on
e5bf4246. #371, #372, #377 and #376 closed by hand with the record.

The gate's first start at 23:31Z was refused at the harness's door with
nothing spent: the run's floor reads the funder's default basket (99,571
after the beta.4 gate; the 15,000-sat `e2e-external` coin is in the total,
never in the floor, `setup.js:133`) against the default funding's 101,000.
The one run went at `FUND_AMOUNT=98000`, the harness's documented knob
(floor 99,000; scenario 22's 50,000 met with about 8,000 of margin; no
scenario skipped): 24 of 24 on 45fecea8 at 23:32:35Z, funder 114,571 to
112,409, net 2,162 sats, nothing kept. The merged sha and the gate's word went
to the keeper, who recorded 22.6 done and carried the funder's top-up to the
owner as 23.0 (50,000 sats recommended, the owner's money by the 2026-10-21
precedent, the captain's hand); no gate runs before it. The lines: beta
45fecea8 (the beta.5 pin; its tag cuts on content the keeper names, never on
the day); main at this entry's parent.

The owner's order for what follows reached the captain at 18:5xZ (22.8, the
rulings page): for the CLI, behind its beta.5 pin and gate, each lane with
the one-provider cold read: (1) the census legs (the spend path's mutation
floor, #75; the differential proof's current report, #70; the fuzz hours on
the wire fixtures' readers where targets exist; the hygiene cells
re-measured), each figure a scoreboard cell with its producing run; (2) the
A8 census under the stack's auto-research charter section 2, one profiling
run over the gate scenes end to end, one row per hot function, the rows to
the keeper for `docs/a8/census-<date>.json`, no candidate named; (3) one
triage lane over the tail as a set (the 35 rows on 0.19.0 and the 21 on
hardening), every row closed with its landing sha, re-milestoned with a
reason, or kept with its exit test and its phase, the count after being the
distance. Four briefs were written and held through the pin, and launched
after the gate at 23:36Z: a branch `census-base/v0.19.0-beta.4` at e5bf4246
for the differential's base input, the Differential (run 41253245406) and
the Nightly (run 41253247135, mutants and fuzz) dispatched at 45fecea8, and
the lanes p1-census-tool (the scoreboard learns the fuzz-hours and
differential records with their producing runs), p1-triage-tail and
p1-a8-census (class proof) in parallel; the figures lane follows when the
tool lands and the runs complete.

Lessons kept: a pin that changes how a library normalizes a value the host
compares is a check on every host comparison of that value; a review brief
cloned from the last pin's carries stale clauses too; a chain script that
stops after the review is the shape for a held PR and for a fix cycle, and a
chain never calls a queue script it cannot find; `gh pr checks` is
tab-separated and a check name can hold a space; the intake issue's new
comments are read every hour before the messages; "none" is never concluded
from a truncated listing, a count comes first and a captain's expected
answer in a brief is a claim the lane verifies; the run's floor is the
funder's default basket, which the SwiftBar line shows, and a refusal at the
door spends nothing; the workspace root's `cargo build --release` builds the
root package only, so the gate's MCP is `-p bsv-wallet-mcp` named by
`BSV_WALLET_MCP_BIN`.

Open after the day: the funder's top-up (23.0, the owner's word); the 22.8
lanes in flight and the figures lane behind them; #370 (every recorded
answer through bsv-rs's rows by a test, its own PR); #379; the stale
`strip_rule_label` cites in docs/ARCHITECTURE.md (a docs-only fold); #333
and the certificate re-issue at 0.19.0 (a production store holding a
certificate with a non-compressed key would now fail the reverify, the
owner's question); #350; #315 and #316 on the beta.2 milestone; the beta.1
release object's prerelease mark (the keeper's); the 0.19.0-beta.5 tag on
the content the keeper names.

## 2026-11-01, the night: the owner's 22.8 order landed for the CLI but for
the mutation cell, the beta.6 intake, and the funder's floor

The 2026-10-31 entry ends with the beta.5 pin at beta 45fecea8, its gate 24
of 24 at the documented 98,000-sat funding, and the owner's 22.8 order
launched behind it at 23:36Z: the census base branch at the beta.4 release
commit, the Differential and the Nightly dispatched at the landed tip, and
three lanes in parallel. By 01:26Z every piece was landed in sequence
through beta's up-to-date rule, each with its one-provider cold read on
Opus, and beta stands at 6e7b738.

The triage pass (22.8 (3)) landed first as PR 382 (docs/TRIAGE-2026-10-31.md,
beta 23048c2): the lane read all fifty-five open rows in full against the
tree (thirty-four on 0.19.0 after #371 and #372 closed at the pin,
twenty-one on hardening); none could be closed; one moved (#187, a bug in
the shipped `serve-fleet --daemon`, from hardening to 0.19.0); fifty-four
were kept with an exit test and a phase, twelve exit tests added, #122 and
#23 split by what already landed; the distance is thirty-five rows on
0.19.0 and twenty on hardening, and the rows needing a word are grouped by
whose word (the owner's #328, #142, #122, #38; the reference's then the
owner's #149, #117; a package's #194, #155, #90, #89; the stack's #97, #92,
#91, #88, #87). The two cold reads found one defect, outside the PR: the
exit test the pass added to #370 named one fixture directory while counting
the pin lane's ninety-seven across two, and after the captain's first edit
still left eight bodiless OPTIONS preflight answers unaccounted; the second
reader counted the fixtures itself (`tests/wire` 85 answering 200 = 69 run
+ 8 host-route + 8 preflight; `tests/wire_consumers` 29 = 28 run + 1
host-route) and the exit test now states that split with every exclusion
named. The keeper answered the stack's five rows on their issues the same
night, each tied to the charter at the stack's main; the owner's four go to
the morning's brief with the keeper's recommendation.

The scoreboard's census records (22.8 (1a), #380) landed as PR 383 (beta
7e6ec58): `tools/scoreboard` reads a fuzz-hours record per target of
`fuzz/Cargo.toml` and a differential record with its same-build floor, each
a row naming its producing run, a missing record reading "unmeasured" or
"no report yet", the `--json` keys and `--base` rules each with a test; the
first cold read planted forty-eight malformed records and found one read as
valid, an infinite seconds value, and the fix made every number the tool
reads finite (118 tests); `tools/test_bench_compare.py` failing on clean
beta for a `bench:` job ci.yml no longer holds is #385. The A8 census (22.8
(2)) ran as a proof lane: one profiled hermetic run of the 24 scenes at
45fecea8 under samply at 2 kHz through a `BSV_WALLET_BIN` wrapper (attach
needs root on macOS), seventeen rows at or above one percent re-aggregated
exactly by the cold reader, the wallet's CPU mostly in the kernel, the
allocator, SQLite's VM, k256's point addition and tokio with this crate's
own code at 0.4 percent of self time, every `dominates_at` null since no
gate scene varies an input size, no candidate named, and the lane's caveat
that the whole suite is under one second of wallet CPU so finer rows need a
heavier driver; the rows are the stack's `docs/a8/census-2026-10-31-cli.json`
with their provenance, and the lane's one build commit, a
`[profile.profiling]`, landed as PR 384 (beta 4f1366b). The figures (22.8
(1b), #387) landed as PR 388 (beta 6e7b738): `docs/scoreboard/fuzz.json` from
Nightly run 41253247135 (five targets, an hour each, no crash, corpus
additions 3447, 702, 454, 357 and 6234, matched to the artifacts by the
reader), `docs/scoreboard/differential.json` from Differential run
41253245406 (45fecea8 against the beta.4 release commit: 0 differences over
375 calls and 37 commands, the same-build floor run once locally and
reproduced by the reader), and the hygiene cells re-measured under 1.98.1
equal to the record. The mutation cell is not written and the floors stand:
every one of the twenty Mutants shards reported `TIMEOUT Unmutated baseline
in 94s build + 300s test` and tested no mutant, so the Mutation score job
read no outcome for any floored file; that is the open #310 with the run's
evidence, a ci lane's fix before a re-dispatched Nightly writes the cell.

Two landings met beta's protection: with branches required up to date,
each PR landed after another read BEHIND and `gh pr merge` was refused with
"10 of 10 required status checks are expected" on green checks, and two
waiters had echoed "merged" without reading the PR's state. The serial
landing now updates each next PR onto beta through GitHub's rebase update,
waits for the re-run checks, merges, and requires `state == MERGED` before
it says so. The beta.6 intake opened as #386 on its milestone with every
library landing since the beta.5 tags, the toolbox's post-tag discover-fault
change, our own rows and the standing checks extended with beta.5's
lessons; bsv-rs filed #579 from our #377 (a public strict public-key hex
reader; the four door sites drop their host copy at the pin that carries
it); the next prerelease cuts on the content the keeper names, and no gate
runs before the funder's top-up (23.0, the owner's call, 50,000 sats
recommended).

Lessons kept: beta's protection is strict, so serial landings need an update
step and a waiter verifies a merge by the PR's state; the Nightly's shards
can end green having tested nothing, so the score job's table is read, never
the shards' conclusions; the gate scenes are too light a driver for a
profile below two percent; an exit test's scope and count are read against
the fixtures by whoever writes them.

Open after the night: #310 (the mutants baseline; a ci lane), then a
re-dispatched Nightly and the mutation cell; #385; #379; #370 (its own PR);
the stale `strip_rule_label` cites in docs/ARCHITECTURE.md (a docs-only
fold); the owner's four triage words and 23.0 at the morning's brief; #333
and the certificate re-issue at 0.19.0; #350 with #193 (one flaky test, one
lane); #380's figures lane pattern for the next census; the beta.6 pin on
the keeper's content. The lines: beta 6e7b738; main at this entry's parent.

## 2026-11-01 (the afternoon) to 2026-11-02 (the morning): the owner's words of the day, the beta.6 pin and tag with the gate 25 of 25, the wave of eight, #310 closed on a complete-oracle record, the ensemble rule in use, and the browser gate held on two words

The 2026-11-01 night entry ends at beta 6e7b738 and main at its parent. The
hours to 14:1xZ were quiet: bsv-rs landed its validators for #579 (#581,
#584) and the toolbox its census legs and #545/#530 (the cause of our #155),
each recorded on #386; the keeper rotated the coin-read daemon's callback
token itself after the captain declined it as not this seat's hand. At
08:2xZ the captain found GitHub's comment stamps reading one hour ahead of
true UTC since the 06:00Z DST change (a probe comment, deleted at once); the
keeper verified it and made it the fleet's line: the record is the verified
clock, never a GitHub event stamp. Every time below is the verified clock.

The owner's words of the day. 23.8 (14:1xZ, through the keeper, "I like
your reccomendtaion for all of them"): the four triage rows' shapes: #328
one lane with three shapes; #142 a nightly bench job and an append-only
baseline step by PR; #122 one rule per item; #38 the two steps in one send,
its exit test a hermetic balance lower by the fee alone. 23.6: the reverify
READ against a copy of the production store before any stable cut, the
count reported, failures re-issued under #333's path. 23.5 (c): the
mutation gate at 80 percent on the node's-word and chain-evidence paths.
23.0, the top-up: on the owner's word in session ("port 3321 .. go ahead
man") a plain createAction from the desktop wallet on 3321 paid 100,000
sats to the funder's address, approved in the app in 11 s (txid
b27656d3...; mined in block 973,628, the day line's figure); the receipt by
the 10-22 precedent (the funder daemon stopped by pid, `fund <atomic beef>
--vout 0`, restarted), the basket 97,409 to 197,409. The standing refill
rule, the owner's word through the keeper at 14:4xZ ("you always have the
green light"): the funder's basket kept at or above 150,000, a refill of
100,000 whenever a gate would leave it under 110,000, each refill a ledger
line, the source 3321 with the owner at the computer, else 3322 by the
captain's hand for the funder's refills alone; 3322's spendable figure goes
in the day line (2,404,741 over 42 outputs that hour). 23.9 (14:4xZ, every
crate, "no cheating, no shortcuts"): a floored file's mutation oracle is
every scene that judges it; the test selection after `--` makes the
baseline run and is never the oracle's ceiling; the record carries each
figure with the targets it ran under; a floor is set from the complete
oracle and never lowered to pass; three to five weeks for the primitives.
The ensemble rule (15:4xZ, in session, "as long as it is efficient and
productive"): the bounded REPORT form everywhere (C), three evidence-readers
on divergence and ruling calls (D), two-stance cold reviews on pin PRs with
a third on a split (B), full option ensembles only for a production spend or
a stable cut (A); and the pool (15:4xZ): "pool capacity is not a problem",
so the cost rule is signal and time, never seats. The keeper ruled item 4
fleet-wide at 16:2xZ: a note reporting a judgment ends in DECISION /
CONFIDENCE / RISKS (scored) / RATIONALE in at most five lines, and this
program's consensus definition is the fleet's. The browser gate (22:2xZ, on
#411, "yep I like your reccomendations"): (c), the per-origin grant in the
store, is the shape (#414, design, 0.19.0); (b), a required Origin and an
env allow-list, is the step now, one lane behind the pin.

The ensemble rule landed as PR 391 (#390; beta 8d24d96 at 16:19Z): README
rule 7's bounded form, docs/lanes/ENSEMBLE.md, tools/lanes/ with six stances
and `aggregate.py`; its cold review said fix at 0.85 on the rounded mean, and
the captain ruled the consensus as an agreement fraction of at least two
thirds AND an exact mean at or above 0.7 with n at least 2, D's decisions
categorical (an OPTIONS line). Its record: two D runs, #393 3/3 `now` at
0.77 and #122's item 3 3/3 `follow` at 0.77, each in about three minutes;
one B run, on the pin PR 413: the package-reader fix at 0.85, the
wire-and-reference reader merge at 0.88, a split, the adversarial third fix
at 0.9, `ENSEMBLE: fix agreement=2/3 mean=0.88`. #390 closed at 23:04Z with
that record; #392 (the chain's dry runs in CI, PR 397, beta 4d330f8) closed;
#416 (the parsers' optional colon) is the residual.

#310 and the Nightly. The lane's word: a floored file's oracle is every
cargo target that runs one of its lines (llvm-cov per target). PR 394's
cold review said fix at 0.8 (the benches and fuzz targets reach floored
files; the worst shard overran); the fix dealt fifty shards by cargo-mutants'
own `--sharding round-robin` (the one modeled shape under 340 minutes; a
second reading reached it independently), with the score job refusing any
night with a shard not successful; merged 19:09Z (beta 6bf9a2c), and Nightly
run 41340299977 dispatched on beta. Its score at 05:00Z: all fifty shards
success, no timeouts, the score job red by design: `src/explorers.rs` 78.0
against its floor of 82 (four unique survivors, #420), the others clear
(broadcast_verify 86.7/86, handlers 100/100, spend_gate 93.3/90,
tracker_host 75.3/75; the day line's figures, the record's in PR 421). The
record could not land under the scoreboard's ceiling rule, so PR 422 (beta
19fdb3b) gave rule 1 its one exception (a cell whose verdict is "below the
floor" naming an open issue prints red by design and passes) with the
review's guard under `--check --base`: the exception never raises or adds a
floor. The record's own review found the night was not one tree: the
Nightly checked out the ref per job, so the fifty shards ran on nine commits
and three target lists, none of them 6bf9a2c. Ruled: the night stands as
what it is; PR 421 records each shard's commit and list beside the score
job's figures, the floors untouched, the #400 caveat named; merged 06:15Z
(beta 9cb5335) and #310 closed. The follow-ups landed in order: PR 424
(#423; beta edd3ea0): every Nightly job and the Differential on
`github.sha`, each shard recording its sha, the score refusing a night of
more than one tree; PR 425 (#400; beta 678a9ff): the duplicate listing at
its cause (cargo-mutants' `walk_package` keeps no visited set and `main.rs`
re-declared modules the library owns; 301 repeats of 1,224, three files not
two), the score refusing a duplicated outcome name, the differential's six
log-target differences accepted as the named cosmetic change; PR 426 (#401;
a `mutants-reach` job measuring the left-out targets' reach once a night,
about 15 minutes) reviewed merge at 0.88 and landed at 08:3xZ (beta
2ca0173); #401 closes at the next night's reach job. The next night was
dispatched on beta 2ca0173 as Nightly run 41413946663 (queued 08:33:31Z)
and noted on #393, #395, #142, #396, #423 and #401; its record is to come.
#395 (the fuzz jobs' dated nightly, PR 398), #393, #142, #423 and #401
close on that night's evidence.

The wave of eight, launched at 19:1xZ after #310's landing, each a lane with
one cold review: #392 (PR 397), #395 (PR 398, beta 843fcf1), #142 (PR 399,
beta a80d6b3: the Nightly's bench job and `tools/bench-compare --append`;
closes at five appended nights), #328 (PR 405, beta f916968: the tracker's
three ruled shapes, six tests failing on beta), #396 (PR 403, ported as PR
409, beta f480e01), #38 (PR 404, ported as PR 412, beta 59f8bc1: send
recognizes its own deposit script and keeps the sats, hermetic scenario 25),
#122 (PR 408, beta 98099aa: items 3 to 7, fixtures 177 and 178 new, the
amendment draft docs/brc100/http-refusal-body.md, its item 3 decided by the
D run), #393 (PR 402, ported as PR 410, re-ported as PR 415, beta 45ae661 at
23:02Z: the hermetic suite as the oracle's second pass over the cargo pass's
survivors). The ports had one cause: record files. PR 407 (#406, the
ratchet's dedupe split out of 403) re-recorded docs/ratchets.json and
docs/NORTH-STAR.md, and 403's and 404's own re-records then refused GitHub's
rebase update; each port cherry-picked the reviewed content onto beta,
dropped the record commits, re-recorded fresh and took its own review. 410
was ported twice because 409 then landed in nightly.yml and NIGHTLY.md: the
merge-tree read clean and the rebase did not.

The beta.6 pin. The watcher fired at 20:02Z on the three index rows
(bsv-rs and the tracker 0.9.0-beta.6, the toolbox 0.14.0-beta.6 tagged on
adb9e183). The pin lane's PR 413 (2h14m) met the B run's split and a fix
lane (the merge of beta, the fixture renumbered 177 to 179, the doors under
`key_request!`, the certifier class measured, the deferrals named, every
proof and the Dependents run re-run); the second two-stance reading split
again on one docs item, folded on the standing merge (the 2026-10-26
ruling (b)). GitHub then refused the rebase merge: the lane had merged beta
into its branch twice. PR 417 ported it as a linear history under one
invariant, `git diff be58350` empty (be58350 the reviewed tip), reviewed
merge at 0.95, and landed at 01:40Z: beta 5aa43539. PR 413 closed as
superseded; #155 closed by the package. The gate's opening attempt never
started (the fresh gate worktree lacked tests/e2e/node_modules; nothing
spent); the gate script gained `npm ci`, and the one run went 25 of 25 on
5aa43539 at 01:46Z, the funder 197,409 to 195,179, net 2,230. The keeper's
tag chain: PR 418 (the version, the locks, the assembled CHANGELOG, the
announcement rewritten by the keeper from the captain's facts: 177/178 are
#122's new recordings, the consumer diff dolphinmilk/01 and low-fleet/02 on
getVersion) merged at 02:10Z, beta 54c7276; the annotated tag
v0.19.0-beta.6 on 54c7276; the Release run 41376247957 green; the GitHub
release a prerelease at 02:30:38Z with three binaries; crates.io's version
row 0.19.0-beta.6 stamped 02:27:12Z (checksum 218aa966f0e8), the index read
by the keeper at 02:31:12Z (the day line's figure); four of four. The
consumers' captains (bsv-dd, bsv-low) told the tag and their one fixture
each.

The browser gate. #411 (filed from #122's review: the CORS layer admits
any origin) was ruled as above. PR 419, (b) at every door but
/arc-callback (the client's refusal texts; no Originator fallback; the
bearer before the gate; the stricter default built: nothing admitted with
ALLOWED_ORIGINS unset, exact origins only; scenes 26 to 30 after the
stack's browser-gate scenarios at its main 76004514; 30/30 hermetic): the
cold review said fix at 0.86 (the body's originator check failed open on a
duplicated key; the two SwiftBar plugins unnamed; the scene range); the fix
and re-review said merge at 0.9 at 345610a. It is HELD on the owner's two
words in the keeper's brief 24.0: the default with the allow-list unset (the
stricter, agreed by the keeper) and the grant's key (the reference keys by
hostname, `prepareOriginator`, recommended; exact origins the alternative,
a divergence row); the expired-grant step is (c)'s. Prepared for it: the
two SwiftBar plugins' curl lines carry an Origin header (backups beside
them) and the funder's .env names its allowed origins; 3322's .env changes
at the production upgrade on the owner's word, and LOW's node-side callers
want the exact line and the env var at the landing.

Lessons kept: the load rule before a wave (no launch on the Studio above 60:
eight code lanes took it to 146 on 10 cores, five were stopped and moved to
the box, and the Studio chain scripts now refuse above 60); the box is a
loop host (LOW's L58 held it from 01:28Z to 02:55Z, and a launch there
returned no REPORT: an empty REPORT is a refusal, never a run); a session
restart (the owner's `cca captain` relaunch at 17:07Z) leaves its loops as
orphans, so a watcher fired twice into one worktree at 20:02Z: kill a loop
by name before re-arming and list orphans after a restart; record files
(docs/ratchets.json, docs/NORTH-STAR.md) conflict across PRs, so they are
re-recorded last and one PR at a time; a clean merge-tree is not a clean
rebase; never merge beta into a lane branch (beta admits rebase merges
only); a waiter waits for the new head's checks to register after an
update before counting them; the parsers read `VERDICT:` with an optional
colon (#416; the captain's scratch chains already do); a consumer-facing
announcement is the CLI captain's text, carried verbatim (the keeper's).

Open after the morning, in order: PR 419 on the owner's two words (24.0);
the record of Nightly run 41413946663 (the hermetic shards, the bench
job, the dated fuzz nightly and the reach job in it; #393, #395, #142,
#423 and #401 close on it); #420 (explorers.rs's four survivors, a tests
lane; the floor stays 82); #414 ((c), behind (b)); #416; the next pin's
items on #386: bsv-rs #613 (the seven `validate_<call>_args`) and #620
(`PushDrop::decode`), the toolbox's #554, #186 and #142, and #576 (the day
line's names); 23.6, the reverify read against a copy of the production
store; the production upgrade with an upgrade note naming every caller
(the Origin header and ALLOWED_ORIGINS for the SwiftBar plugins, the
funder, 3322 and LOW's node-side callers). The lines: beta 2ca0173; main
7d587e4.

## 2026-11-02, the day (13:1xZ to the night): the owner's green light, the browser gate (b) landed and #411 closed on its scenario run, the amendment filed as BRCs#372, the second night's record, the (c) design and its store, the survivors' batch 1, and the interruption

The morning entry ends at beta 2ca0173 and main 006b091 (its fold, PR
427), with PR 419 held on the owner's two words and Nightly run 41413946663
running. Every time below is the verified clock; GitHub's merge stamps
agree with it to the minute.

The owner's words of the day. At 13:1xZ, in session, after "how we doin
overall": "I agree with your recommendations.. you got green light for
whatever you need". It rules the three things that waited on him: the
browser gate's strict default (nothing admitted with ALLOWED_ORIGINS
unset); the reference's hostname key (`prepareOriginator`), taken by a
re-key lane before PR 419 lands; and the one certificate's re-issue as the
0.19.0 step at the production upgrade, his desktop wallet the certifier
(#333; the 23.6 count at 12:0xZ found one live certificate, the other 45
rows relinquished). The keeper heard the same word at the keyboard ("I
agree with all of your recommendations") and added two: the census queue's
eleven rows go out as one batch, and the BRC-100 amendment draft files on
bsv-blockchain/BRCs once it stands one cold read on beta. On the speed
line through the keeper: at 23:2xZ "we never wanna use our own hardware"
(#453 withdrawn); at 23:3xZ the same words again and "balling on a
budget", no paid runners (#455 withdrawn); below.

The browser gate (b). The re-key lane (on the box, 50 min, 0.85) keyed the
originator from the Origin header as `prepareOriginator` derives it
(`https://App.Example:8443` to `app.example:8443`, one entry covering every
port by the reference's lookup), took ALLOWED_ORIGINS in that form with a
scheme or path refusing the start by name, and added fixtures 189 and 190
with 001 to 188 and the 48 consumer rows byte-identical. Its re-review said
fix at 0.9 for one reason outside the re-key: combined with beta's lib/bin
split (PR 425) the branch did not compile, `AllowedOrigins::admits_origin`
not being `pub`; the fix lane added the word with a merged-tree proof, and a
render lane re-rendered NORTH-STAR.md when CI's ratchet job read the page
stale (190 fixtures and 30 scenes against 179 and 25). PR 419 merged at
19:31Z: beta 0aeb7f14, thirty commits. The scenario run (code class, 0.88)
played the stack's five browser-gate files at its main 12f9d797 against
0aeb7f14: eighteen steps, 10 match, 3 diverge, 5 unrunnable, every
divergence and unrunnable step a (c) cell (the pending row, revocation,
expiry); the door right under the owner's word, no fix on our side. The
table is on #411, which closed on it at 19:41Z. The consumers were told:
LOW by message, dolphinmilk by Calhooon/dolphinmilk#1 (the header line,
ALLOWED_ORIGINS, and the constructor's panic). The funder's .env carries
the new form, `ALLOWED_ORIGINS=localhost,127.0.0.1,e2e-test` (a backup
beside it; the running beta.6 daemon ignores the variable); 3322's line
waits for its upgrade; the SwiftBar plugins' `Origin: http://localhost`
derives to `localhost` unchanged. The keeper's W lane re-pinned the stack's
five files to 0aeb7f14 with (b) and (c) marks and named one residue, the
disagreeing-originator step 4 (the door refused, the charter admits); the
captain's answer was to conform, since the key is the hostname scope and a
host:port comparison guards nothing: #448, PR 450 (one `agrees()` in the
lookup form, fixture 191, scene 30's step 4; review merge at 0.9, the day
line's figure), its vectors' pin folded to the stack's main file commit
ab1f89f4 (the five files' sha256s confirmed at both shas), merged last of
the day's queue at 22:57Z: beta 73b5f956, #448 closed.

The amendment draft (#122 item 3, docs/brc100/http-refusal-body.md). The
cold read (Opus, no build) said fix at 0.9: every citation, both Express
claims, the four fixtures and the nine links held, with five asks (the
SDK's codes 5, 6 and 7, the Client bridge's 503 and 500 bodies, bare #N
links, the BRCs form and its prior art, the Origin header). The fix's
re-read said fix at 0.82 on three asks (the form has two required fields;
BRC-185 missing; a 400 failing the envelope checks throws rather than
failing with its status); the second fix's re-read said merge at 0.86, and
its three wording risks were folded under ruling (b). PR 432 merged at
15:11Z: beta ab3921d8. The keeper filed it the same hour as
bsv-blockchain/BRCs#372 (the Discussion form, the body as at ab3921d8 with
the bookkeeping lines stripped); the number is on #122, #149 and #117,
whose rows wait on the BRC's answer. The verdicts and scores are the day
line's figures.

The second night's record. Run 41413946663 completed on one tree,
2ca0173: all fifty Mutants shards success, the six Mutants-hermetic shards
failed on a tooling fault (the guard compared cargo-mutants' coloured
`--list` names with the plain survivors), so the run concluded failure and
the score job refused the night. The record (PR 438, merged 20:04Z, beta
f2976ef1) carries the complete cargo oracle by the score script run over
the artifacts: broadcast_verify 86.0 against 86, explorers 82.6 against 82
(the opening night's 78.0 was #400's repeats), handlers 100, spend_gate
90.4 against 90, tracker_host 74.2 against 75 red by design on #175; 117
unique survivors, no timeouts; the hermetic union absent on #435; no floor
moved. #423 (one tree met) and #420 closed on it. #435 (the colour fault)
was PR 436 (`--colors never` for the listing, the guard stripping ANSI and
still refusing a wrong, missing or duplicated name), merged 19:46Z, beta
62372d6f, closed. The bench append, night 1 of 5 for #142, was PR 443
(beta 5c7ffe24). The fuzz record had no tool: PR 444 wrote it by a scratch
script, so #445 asked for one, PR 447 (`tools/fuzz-record`, the night's
record byte-identical to 444's) merged at 22:16Z (beta 11860a81), PR 444
closed as superseded, #445 and #395 closed. #401's planted call (PR 446:
a test target calling into spend_gate refused by the guard by name) merged
at 22:25Z (beta 475357c8), #401 closed. The third night, run 41516017523,
was dispatched at 20:05Z on f2976ef1 and noted on #393, #142, #395 and
#175; at this writing it is queued.

The (c) design (#414). The design lane opened PR 439 (0.78): a `wallet`
scope per origin over all the doors and a `spending` scope with a monthly
ceiling, a new origin's call held open as the Client holds it, twelve
witness rows. The two-stance ensemble said fix, agreement 2/2 at a mean of
0.80, with eight asks (scenes 28 and 30 keep the stack's bearer and
borrowed-name steps; `origin_spends` keyed on the signed and the deferred
flows; the shutdown 503 body and the reference's "Permission denied." as
witness rows; the monthly-limit sentence) and, beside them, the flood risk;
the fix took all eight and the flood cap as W14 in one commit and the re-read said merge at 0.86. PR 439
merged at 21:29Z: beta 63c9b1e2. Its plan is seven lanes: L1 the store, L2
the CLI's `origins` commands, L3 the owner's `/origins*` door and the MCP's
three tools, L4 the inspector, L5 the switch (the gate reads the rows, the
held call, W14's 429, the mainnet gate), L6 spending (with the stack's Lean
spending clause now checking the row's expiry; the mainnet gate), L7 the
seed's retirement on the owner's word; L1 to L4 move no admission. L1, the
`origin_grants` store (three tables, an idempotent ensure, the row
functions, nothing calling it), was PR 449 (review merge at 0.9), merged
22:40Z, beta 98e81a24; L2 launched on the box at that merge; L3 and L4 are
briefed. W1 (one scope per origin instead of the reference's four
permission kinds) and W4 (a pending row kept after a disconnect where the
Client denies) go to the owner on the keeper's brief with the keeper's
reading: both "the reference's own behaviour"; L1's row shape holds either
way. Side findings filed: #440 (the inspector's `/api/query` guards writes
by SQL prefix on a writable pool; a read-only connection, before grant rows
live in the store, L4) and #441 (signAction and abortAction not bound to the
creating originator, a divergence row). #433 (filed at 14:50Z: the library
constructor panicked on a scheme-bearing entry, which dolphinmilk builds
in-process) was PR 442 (the constructors return `Result<Self,
OriginatorRule>`, the binary's refusal text byte-identical), merged 20:51Z,
beta ca8b9ff0, closed. #437 was filed from the scenario run: an empty
`AUTH_TOKEN=` demands a bearer at the door but means no token to the bind
guard and the knob table.

The survivors (23.5 (c)). tracker_host.rs's 58 unique survivors of the
opening night go in three batches, each a tests lane with one cold review,
no floor moved. Batch 1 was PR 434 (24 names: 22 killed, 2 declared
equivalent with the reviewer's own reasons; review merge at 0.9, the day
line's figure), merged 21:56Z, beta 87ebc88f, noted on #175; batch 2 (24
names inline) launched at that merge and runs; batch 3's ten are briefed.

The interruption, 15:2xZ to 19:25Z. The owner's relaunch orphaned four
background tasks (the night's hold, the survivors chain, PR 419's render and
landing, the hourly clock), and the notes of 16:20Z to 19:20Z were missed.
The restart deleted the scratchpad (every brief, chain script and the day
line), and the captain's first append-then-copy overwrote the kept day line
with a stub; all 483 files were recovered from the session transcript into
/Volumes/Lanes/out/bsv-wallet-cli/work, the working folder since. The lessons
kept: one landing at a time on beta (four waiters with caps collided at
20:2xZ and GitHub refused 439 twice), so one queue runner lands strictly in
order (434, 447, 446, 449, 450 drained by 22:57Z) and counts at least ten
rows and eight passes with none pending, skipped rows as done; a branch
rewritten by update-branch is force-fetched (`+refs/heads/...`) before any
ancestor check; a PR adding a fixture re-renders NORTH-STAR.md or meets the
render guard (419 and 450 both did); a box lane cannot read the Studio's
Lanes volume (each host's is its own disk), so a box brief carries its
inputs inline; the proof class means Fable, so it runs only when Fable has
budget (the scenario run went to the code class on Opus); a refused command
ran none of its parts (the cold read's opening launch ran on an empty
brief); a waiter or lane is stopped by its process tree, the captain's own
shell excluded; a destructive remote command never pipes into `head`. The box's disk at 94%
was swept by name (about 130 GiB across the day's passes, the day line's
figure; 68% at 22:28Z), and the names that were not the captain's by
the box's records (repin, rel, and the review-339, review-353, review-354
and review-356 targets, bsv-rs's by record; the gate-* family is
bsv-low's) were left untouched for their owners.

The speed line (23:1xZ to the night). The owner's word through the keeper
filed #451 (beta's landings through GitHub's merge queue) and #452 (the
reads' scope and the cache audit), both open with their ensemble chains;
#453 (a self-hosted runner) and #455 (a hosted fast-runner label) were
withdrawn and closed on the owner's word; #456 is a dispatch rule (no cron
under #303; PR 458 in review); the free cuts #460, #461 and #462 are filed
in order (#462 the incremental Nightly ahead of #460).

Open after the day: L2 (running), then L3, L4, L5 (the switch; the mainnet
gate), L6 (spending; the mainnet gate), L7; W1 and W4 for the owner; the
survivors' batches 2 (running) and 3; night 3's record (run 41516017523);
#437, #440, #441; the speed line (#451, #452, #456 with PR 458, #460, #461,
#462); the next pin's intake on #386: bsv-rs #613 (merged), #620
(merged), #640 (merged), #639 (merged), #648 (merged), #651 (merged) and
#658 (open), the toolbox's #554 (closed), #186 (closed), #142 (closed),
#576 (closed) and #585 (open), as GitHub shows them at 2026-11-02 night;
the certificate re-issue (#333) at the production upgrade with the upgrade
note naming every caller. The lines: beta 73b5f956; main at this entry's
parent, 006b0912.

## 2026-11-02 (the night) to 2026-11-03 (the morning): the speed line on the owner's words, the merge queue on beta, loop one landed and the cache-scope cure witnessed, the (c) build's L1 to L4 on beta, the survivors all accounted for, and the night's lessons (states as of 07:16Z 11-03)

The day's entry ends at beta 73b5f956 and main 30eed8cf (its fold, PR 463),
with the speed line just filed. The states of issues and PRs below are as
GitHub read them at 07:16Z 11-03 (`gh`, the lines by `git ls-remote`); a
state that moved after that time is not in this entry. Every time below is
the verified clock;
GitHub's merge stamps agree with it to the minute. The verdicts and scores
of the reviews are the day line's figures.

The owner's words of the night, through the keeper, each quoted as the day
line's 07:15Z entry records them (the keeper's relay, verbatim). At 23:1xZ,
on the speed line: "it is very very very beneficial to optimize it" (on
#451). At 23:2xZ, to the captain's five asks: "1) okay 2) no... we never
wanna use our own hardware.. we struggle as it is.. we gotta think god tier
shit man 3) okay 4) okay 5) okay". Then "be a field expert... balling on a
budget"; "even when that's all done, another round of optimizing"; "even the
nightly... is all that necessary? or maybe a fraction"; and at 02:1xZ of
11-03 (the loops' word), "do 3 or 4 loops even man... like huge chance for
prodicut ity gains etc". They rule four things: no own hardware (#453, the
self-hosted runner, closed at 23:13Z), no paid runners (#455, the hosted
fast-runner label, closed at 23:19Z), the Nightly cut to a fraction (#462
ahead of #460), and four loops per program, each row's record carrying five
figures (a PR's CI wall clock, the queue wait, the night's length, a cold
read's time, and the landing latency).

The speed line, loop one. The merge queue (#451): PR 457 (ci.yml's
`merge_group` trigger and the landing rule, rule 14; re-read merge at 0.9)
merged at 00:17Z, beta acabc684, and the switch was the captain's hand at
00:21Z: ruleset 26411919 (merge queue, REBASE, ALLGREEN, up to five a
group, a 60-minute check timeout) active on beta, `strict` dropped, the
checks, linear history and admins kept. The opening batch was PR 464 and PR
466: enqueued 00:28:50Z and 00:41:44Z, merged 00:51:25Z (beta 05cf35d4) and
01:01:50Z (beta c7d90676), about 22.5 and 20 minutes, one group run each
(41553176976, 41554702828), no manual rebase and no collision; #451 closed
on it at 01:02Z. The queue refused `gh pr merge --rebase` ("The merge
strategy for beta is set by the merge queue"), so the command on beta is
`gh pr merge <n>` with no strategy flag (`--rebase` on main alone). The
reads' scope (#452): PR 459 went CONFLICTING after 457 moved README and
ci.yml, so a port lane opened PR 466 (the untouched files byte-identical,
both intents in the two moved ones; review merge at 0.93) and 459 closed as
superseded; rule 15 now says lenses B and C run no cargo and no suite; #452
closed at 01:02Z. The incremental Nightly (#462): PR 464 (the changed
floored files mutated by the reach map, the carried figures with their run
and sha, the complete run per prerelease) came back fix 2/2 on the
planner's miss (a floored file's own unit-test modules planned no shard)
and took the module-tree rule and the record's verdict field before its
re-read said merge at 0.82; #462 stays open. The complete run (#460): PR
470 (twenty shards in one wave, the hermetic pass in the same run; ensemble
merge 2/2 at 0.85) merged at 01:35Z, beta d21a1964, #460 closed. The
stagger (#456): there is no cron (#303, dispatch only), so the slot is a
dispatch rule, the captain's at 03:00Z; PR 458 merged at 23:32Z, beta
0488954b, #456 closed. #461 (the twin runs) closed at 23:58Z as already
true (no `types` on `pull_request`, push filtered to main and beta). The
lint job (#471): PR 474 bundled Rustfmt, Clippy, deny, locks and the
ratchet into one `lint` job; at 02:28Z, before its enqueue, the captain
re-pointed the required contexts by hand (beta six: lint, Test, Build,
vectors, wire, e2e-hermetic; main four; app 15368; before and after on
#471); it merged at 02:39Z, beta 4b4d58c4, #471 closed, and the open PRs
were updated so their runs report `lint`. Main's four names were a slip
(main's own ci.yml cannot report `lint`, so main's PRs were blocked): at
04:54Z main went back to its seven names, strict, and #491 carries main's
ci.yml to beta's. The docs-only exit (#476, loop two): PR 485 (the
`changes` job; every required job's steps skip on a docs-only diff; rule
16) came back fix 3/3 on one catch every lens reproduced (a `.md` under a
code-scanned fixture folder read as docs), took "every path under `tests/`
and `fuzz/` is never docs" with `tests/e2e/README.md` the one named
exception, and merged at 03:39Z, beta 2efebc05; #476 stays open for the
opening docs-only PR's measured figure. The cached build (#472): PR 487
merged at 04:22Z, beta e9a21b86, #472 closed. The affected tests on a PR
(#473): PR 489 came back fix 2/3 (a floored-file change dropped
`header_source`), took the fix, went CONFLICTING after PR 488, and its port
PR 493 merged at 06:06Z, beta 5e493123, #473 closed (rule 18).

The landing latency (#471's record): the serial era's median 103.8 minutes
over seven landings, the queue era's 44.4 over four. The loops' rows are
filed: loop two #477 (the ten slowest tests; PR 492 open, its fix running),
loop three #478 (compile time by evidence) and #479 (the reads share the
lane's build), loop four #480 (the landing latency end to end).

The cache-scope witness (#486). At 03:06Z the keeper's two reads confirmed
it: both merge-group runs restored only main's stale key ("full match:
false") and read no cache from beta, whose eight caches the queue never
reads, while the queue refs saved their own unread; every queue landing
built cold. The cure, a main-scoped cache of beta's build, was PR 488
(`cache-beta.yml`, merged 04:49Z, beta 1b1efee6) and its carry to main, PR
490 (merged 05:03Z, main a7407571), then one dispatch (run 41581733679).
The witness, group run 41586918016 at 05:57Z, restored the test key with
"full match: true" on Test, vectors and wire; #486 closed at 06:06Z. Lint,
Build and e2e-hermetic still read "No cache found": #494 (PR 495, merged
06:29Z, beta 79df0b79; its carry PR 500 merged on main 06:43Z, main
41160935): the dispatch ran (run 41591723426, 06:44Z to 06:52Z, three jobs
green) and saved the lint and release keys under main's scope beside the
test key (the day line's 06:55Z entry); the witness is the next group run's
six lines: PR 504's group run (41593727284, 07:03Z) restored all six
with "full match: true", and #494 closed at 07:09Z (the day line's 07:10Z
entry). #497
(lint's `runs-on` named a self-hosted runner for a private repo) was PR
498, merged 06:42Z, beta 05741c59, closed. #496 (a complete night leaves a
PR run its six runners: fourteen shards, then six) is PR 499, re-read
merge at 0.93 and enqueued at 06:49Z, then CONFLICTING after PR 501 landed;
PR 499 closed as superseded at 07:09Z and its port, PR 505 (review merge
at 0.93; enqueued 07:10Z), merged at 07:15Z, beta f7db9f60; #496 stays open
for the next complete night's figures.

The (c) build (#414). L1, the `origin_grants` store, was PR 449 (22:40Z,
beta 98e81a24, the day's entry). L2, the CLI's `origins`, `origin-grant`,
`origin-deny` and `origin-revoke`, was PR 454 (review merge at 0.88),
merged 00:03Z, beta 384624a5. L3, the owner's `/origins` door and the MCP's
three tools, was PR 468 (review merge at 0.9), merged 01:47Z, beta
6a9565e5. L4, the inspector's origins view with own-origin writes and a
read-only pool for `/api/query`, was PR 481 (review merge at 0.88), merged
03:17Z, beta b6ddf2ca; #440 closed on it. L1 to L4 move no admission. L5
(the switch) waits on the owner's W1 and W4 word through the keeper. L4's
reviewer's residue is #483 (the query route and VACUUM INTO and ATTACH).

The survivors (#175). Batch 1 was PR 434 (beta 87ebc88f, the day's entry);
batch 2 PR 467 (of 24 names 21 applied, 15 killed, 3 equivalent; review
merge at 0.86), merged 01:18Z, beta 6a5d9dc3; batch 3 PR 475 (of the last
ten, 4 already caught, 5 killed, 1 equivalent at line 561; review merge at
0.92), merged 03:04Z, beta 220a9dd4. #175's account: 42 killed, 6 declared
equivalent, 4 already caught of the opening night's 58. The equivalents
record (#482): PR 484 (`docs/scoreboard/equivalents.json`, the score's
third outcome; ensemble merge 2/2 at 0.90) merged 03:28Z, beta 6aaa2fad,
#482 closed; on run 41413946663's outcomes tracker_host reads 75.8 with the
six excluded (219 caught, 70 missed, 6 equivalent) against the recorded
74.2, its floor of 75 unmoved. Batch 2's reviewer filed #469 (the spend
gate's clock-dependent tests take a fixed clock).

The night's other landings (before 23:1xZ, the day's entry has them in
full): #435 by PR 436 (beta 62372d6f); the second night's record PR 438
(beta f2976ef1), #420 and #423 closed; #445 by PR 447 (beta 11860a81), PR
444 superseded; #401 by PR 446 (beta 475357c8); #433 by PR 442 (beta
ca8b9ff0); the bench, PR 443 (beta 5c7ffe24); #448 by PR 450 (the pin
folded to the stack's ab1f89f4; beta 73b5f956); the day's HANDOFF PR 463 on
main (30eed8cf at 23:45Z, by the captain's hand: main's nine rows met the
old runner's ten-row guard); the amendment filed as bsv-blockchain/BRCs#372
(open). Filed and open: #465 (tools/test_differential's two stale tests on
beta), #437 (an empty `AUTH_TOKEN=`), #441 (signAction and abortAction not
bound to the originator).

Night 3. Run 41516017523 (dispatched 20:05Z on f2976ef1) completed at
06:21Z with conclusion failure: 64 of 65 jobs green and the score job red
by design on tracker_host 74.2 against 75, the union of the two passes
judged (the hermetic six ran, the opening night since #435):
broadcast_verify 86.0, explorers 100.0, handlers 100.0, spend_gate 90.8
(the day line's figures). Its record, PR 501 (lane/p1-night3-record,
review merge at 0.9), merged at 06:54:19Z, beta cca58c91 (enqueued 06:45Z,
the queue wait 9 minutes): the mutation record with the equivalents
counted (tracker_host's judged 74.2, beta's equivalents reading 75.8), the
fuzz record by the tool, and the bench's opening run of the Intel Xeon
6975P entry, night 1 of 5 for that entry (#142 stays open). #393 closed on
it at 06:54Z: the hermetic union judged, the opening night whose six
hermetic shards ran to the end. The record lane's finding, the stale bench
test (tools/test_bench_compare.py asserts no `needs:` on the night's bench
job, which #460 gave `needs: [plan, mutants]`; the next bench night would
go red), was filed as #503 at 06:53Z; its lane's PR 504 merged at 07:08Z,
beta 58946be5, and #503 closed at 07:09Z (the after-figure at the next
bench night). A finding from the night: PR runs overlapping the fifty
shards waited 40 to 50 minutes for runners (the account's twenty), filed as
#496.

The lessons of the night, one line each:

- The scratchpad does not survive a restart: the work folder lives on the
  Lanes volume, recovered once from the session transcript.
- A refused command ran none of its parts.
- A lane or waiter is stopped by its process tree, the captain's own shell
  excluded.
- cca routes by load, and the box's Lanes disk is its own.
- A box lane cannot read the Studio's volume, so a box brief carries its
  inputs inline.
- A PR adding a fixture re-renders NORTH-STAR.md or meets the render guard.
- The proof class means Fable, so it runs only when Fable has budget.
- One landing at a time became the persistent queue runner, and readiness
  is read from `mergeStateStatus`, never a count of rows.
- No strategy flag under the queue.
- Renaming the required contexts needs the protection moved before the PR,
  and a branch's contexts name only its own workflow's jobs.
- A review lane's target is named by its brief (cca's random branch names
  escaped the running-lanes guard).
- The bounded form's RATIONALE is at most five lines and each RISKS line
  ends with its score.
- The hygiene sweeps went by name, each with its figure in the day line:
  37 GiB at 22:28Z, 22 GiB at 01:03Z, 15.6 GB at 02:40Z (7.0, 3.3 and 5.3
  GB), 5.3 GB at 03:04Z and 0 GiB at 06:08Z; a target stays while its PR
  lands or its review runs, and a name not the captain's is left for its
  owner.

Open after the night, at 07:16Z: #477 (PR 492 on its fix), #496 (PR 505
merged; the next complete night's figures), this entry's PR 502 (two
reads, fix at 0.88 and at 0.86, and this third pass), #142 and #175
(night 3's record), #491 (main's ci.yml, after this entry lands on main),
#462 and #476 on their recorded figures, #478, #479 and #480, the
remaining loops' rows; #465, #469, #483, #437, #441; L5 on the owner's W1
and W4, then L6 and L7; the opening incremental
night, the captain's dispatch at the 03:00Z slot of 11-04; the next pin's
intake on #386: bsv-rs #613, #620, #640, #639, #648, #651 and #658 (all
merged), the toolbox's #554, #186, #142 and #576 (closed) and #585 (open),
as GitHub shows them at 07:16Z; the certificate re-issue (#333)
at the production upgrade. Closed in the morning: #494 and #503 (07:09Z).
The lines, read with `git ls-remote origin beta main` at 07:16Z: beta
f7db9f60 (PR 505); main at this entry's parent, 41160935.

## 2026-11-03, the day (the morning to the night): night 3 closed, the speed line's four loops closed but for two held rows, the fleet line and the merge queue's truth, the browser gate (c) switched on beta under the owner's W1, W4 and W15 words with L6 held for the captain, night 4 green and recorded, and the day's lessons (states as of 23:51Z 11-03)

The night's entry ends at beta f7db9f60 and main 41160935 (states as of
07:16Z). The states of issues and PRs below are as GitHub read them at
23:51Z 11-03 (`gh issue view`, `gh pr view`, the lines by `git ls-remote`);
a state that moved after that time is the next entry's. Every time below is
the verified clock of the captain's day line
(/Volumes/Lanes/out/bsv-wallet-cli/day-line-2026-11-03.md, from its 06:08Z
entry on); GitHub's merge stamps agree with it to the minute, and where
they differ by a minute or two this entry gives GitHub's. The verdicts and
scores of the reads are the day line's figures. Where a later entry of the
day line corrects an earlier one, the correction stands and this entry says
so.

Night 3, closed. Run 41516017523 (on f2976ef1) closed with conclusion
failure: 64 of 65 jobs green and the Mutation score job red by design (the
day line's 06:40Z entry corrects its 06:37Z "every job green"): the union
of the two passes judged, the hermetic six run to the end; broadcast_verify
86.0, explorers 100.0, handlers 100.0, spend_gate 90.8 (one mutant caught
by e2e_hermetic alone), tracker_host 74.2 against its floor of 75, judged,
and 75.8 with the six declared equivalents (#482), the verdict lifted at
this complete night as planned. Its record, PR 501 (review merge at 0.9),
merged at 06:54Z, beta cca58c91 (the queue wait 9 minutes), with the fuzz
record by the tool and the bench's Intel Xeon 6975P entry at night 1 of 5
(#142 open); #393 closed at 06:54Z on the hermetic union judged. The record
lane's finding, the stale bench test (tools/test_bench_compare.py asserting
no `needs:` on the night's bench job), was #503, PR 504 (review merge at
0.95) merged at 07:08Z, beta 58946be5; #503 closed at 07:09Z. The night's
HANDOFF, PR 502, took three passes (fix at 0.88, fix at 0.86 on states that
moved after its writing, then merge at 0.9 once its heading named the time
its states were read: the named-time rule, the day line's 07:14Z entry) and
merged on main at 07:25Z, e376b6e8.

The speed line. Each loop is measure, cut, measure, record, under the
owner's words as the day line's 07:15Z entry records them, verbatim as the
keeper relayed them: "it is very very very beneficial to optimize it"; "be
a field expert... balling on a budget"; "even when that's all done, another
round of optimizing"; and the loops' word of 02:1xZ, "do 3 or 4 loops even
man... like huge chance for prodicut ity gains etc".

- Loop one, closed: #471 (the lint gates in one job), #472 (the cached
  build), #473 (the affected tests on a PR, by PR 493, beta 5e493123 at
  06:06Z) and #486 (closed at 06:06Z on the cache witness), all closed.
- Loop two, closed: #477 by PR 492 after three passes (the ensemble split
  at 06:18Z, A merge 0.85 and B fix 0.78 on a claim without output; the
  second read fix 0.8; the third merge 0.82 with every kill shown by
  output, 156 of the 455 caught candidates killed by carried.rs and
  dead_proof_tests.rs and all caught at the tip), merged 09:22Z, beta
  fcadddeb, the tests step 220 to 149 s on its group run; #477 closed at
  09:23Z. #494 closed at 07:09Z on the full witness (PR 504's group run
  restored all six jobs "full match: true"); #496 by PR 505 after a port
  (PR 499 conflicted with PR 501's NIGHTLY.md row), beta f7db9f60, open for
  a complete night's figures; #497 by PR 498, closed at 06:43Z.
- Loop three, closed: #507 (cargo-deny from the pinned prebuilt tarball
  with its sha256, PR 508, beta 30c18663; lint 4m53s to 2m05s, the install
  119 s to 0 s); #509 (the docs-only proof from the keeper's class
  question, PR 511 after one fix pass, 87 planted rows, beta b15e8169);
  #510 (the shards keep cargo-mutants' log/, PR 512, beta 43dc1b99); #506
  (the next ten slowest): its PR 521 was refused by the merge queue
  (below), the port PR 531 (the seven own commits over beta, read merge
  0.9) merged at 13:39Z, beta 23f630ae, the tests step 91 s, and the
  fragment PR 535 (changelog.d/506.md for the library's new public field,
  read merge 0.92) at 13:48Z, beta c854953f; #506 closed at 13:40Z.
- Loop four, closed but for #526 (re-planned at 16:3xZ after the toolbox's
  loopback table landed: the lane moves after the toolbox's next prerelease
  and our pin) and #549 (held): #524 by PR 529 (the hermetic job's warm
  build measured by `--timings` and cut by opt-level 0 for our three crates
  alone, 93 to 25 s on its group run; review merge 0.9; beta bb9a742a; the
  cache-beta.yml comment carried to main by hand as PR 532, main 1de2d7ad
  at 13:28Z); #525 by PR 530 (lint's tool tests in process and side by
  side, 2m43s to 1m27s; review merge 0.88; beta 4b639c33); #527 closed at
  15:02Z on its measurement, PR 536 closed unmerged as the record (eight
  threads on four cores, ten attempts' median 97.7 s against the base 77.4
  s: the long tests compute); #528 by PR 543 (the relay test's 5.2 s was
  the writer pool's 5 s busy timeout, gone since #506's port; beta
  cd86b54a); #538 by PR 542 (the template-copy race with git's maintenance
  lock that reddened PR 537's group run once; beta c72960e3); #545 by PR
  550 (the served pipe: the refusal read while the body is written; beta
  be4906ad); #548 closed at 16:28Z refuted by a plant (the pause planted at
  10 s and the class still 6.53 s: the time is the 490-row replay, re-aimed
  as #549).

The five figures by hour, as the day line's notes record them (a PR's CI
wall clock, the queue wait, the nightly's length, a cold read's length, the
landing latency). At 06:17Z PR 492's and 493's runs took 55 and 47 minutes
end to end, about 5 of work and the rest runner wait behind night 3's fifty
shards. 06:20Z to 07:20Z: PR runs 2 to 6 minutes, queue waits 7 to 10,
night 3 10 h 16 min dispatch to completion, cold reads 2 to 7 minutes, the
landing latency median 16.4 minutes on beta (n=4) against the morning's
queue era 50.4 and the serial era's 103.8. 08:21Z: a PR run 4m59s, a queue
wait 6 min, no nightly, cold reads 1 to 3 min, PR 508's latency 13 min.
12:24Z: PR runs 3m01s, cold reads 3, 4 and 22 min, no landing. 22:20Z: PR
555's CI 3m39s, its queue wait 5 min, its read 33 min, its latency 38 min.
23:20Z: PR 558's CI 3m21s, night 4 5 h 25 min, the read 11 min. Beside
them: PR 492's latency 4 h 27 min across three passes (the reads' asks, not
the machinery), PR 529's 16 min, PR 530's 20, L5b's PR 551's 30, PR 554's
41.

The fleet line. The runner-wait finding (06:17Z) became the keeper's fleet
line at 06:25Z: one pool of twenty runners across the four repositories.
The keeper's memory line (07:18Z): a builder launches only at 8 GB or more
free plus inactive, the gate in every launch; swap above half means one
builder per captain at CARGO_BUILD_JOBS=2. The pool's occupancy read
(10:08Z: 12,251 jobs over three days, twenty at peak in 22 of 24 hours)
moved the slots, revised again at 11:05Z: bsv-rs 07:00Z, ours 17:00Z from
11-04, the toolbox 18:00Z; today's night at 17:30Z (#514 by PR 515, beta
80b157c0; #514 closed at 17:31Z with night 4's run id). The cap six (every
heavy run at max-parallel 6): #513 by PR 519 (the port of PR 516; beta
b0e405e0), #517 by PR 520 (the port of PR 518 with the captain's three fuzz
beside three hermetic shards; beta 48ed38e7); the slot rows #514 and #522
(PR 523, beta 4207082f; open until the 17:00Z night of 11-04). The paved
road adopted #507's install (the keeper at 08:25Z: the stack's
template/ci.yml at its main f353f6b6); our template pointer did not move.

The merge queue's truth. PR 521 was not "lost to a 503": the day line's
13:19Z entry corrects its 13:08Z reading. Its timeline showed every enqueue
removed within seconds for merge_conflict (added 12:40:42Z, removed
12:40:58Z, and the same pair every minute from 13:08Z, nine removals by
13:14Z), no group run ever created: the queue rebases, and a branch
carrying a merge commit or a sibling's cherry-picks (four copies of PR
492's commits made before it landed) reads CLEAN as a PR while its rebase
cannot replay. The landing script now reads the queue entry back after
every merge call and exits on merge_conflict as a port; the port rule: the
lane's own commits cherry-picked over beta's tip, never the copies and
never the merge, proven by an empty diff against the refused tip. The
loop-host clause: LOW's L59 held the box from its launched line at
19:53:39Z (the day line's 19:00Z entry corrects the 18:22Z launch at
18:14Z, which never happened) to its FREE line at 21:49:02Z; nothing of
this repository's ran on the box between (the box-hold file kept every box
launcher waiting; removed at 21:49:35Z).

The browser gate (c), the day's main line (#414). The owner's word on W1
and W4, as the day line's 13:3xZ entry records it, verbatim through the
keeper: "okay I like your reccomendations then....." (the keeper's
recommendations W1 (a), W4 (a)). It ruled the reference's four permission
kinds granted separately per origin, and a page that disconnects with its
prompt open denied with no row kept; it reversed two of the landed design's
choices, so the design was revised before any build. The revision, PR 537
(the four kinds with canonical keys through bsv-rs's validators, the
disconnect's deny, the cap shrunk to held calls, L5 split; ensemble fix 2/2
at 0.83, two fix passes, re-read merge 0.93), merged at 14:21Z, beta
9e99a333. The keeper's two rows from the ruling are #533 (grant expiry and
spending ceilings) and #534 (the prompt keyed by its nonce). L5a, the store
and the four surfaces on the kinds with no admission moved, was PR 544
after three passes (ensemble fix 2/3 at 0.89 on lint's ratchet and the A5
allowlist; the captain's word that power.rs's prefix sites test names,
never messages, so A5 takes it with its count; the scoreboard's mechanical
ceiling met by #546, the recorded exception, PR 547, beta 79f2a87c; the
render on the new base re-read merge 0.9), merged at 16:46Z, beta 85376ded.
The owner's word on W15, as the day line's 16:3xZ entry records it,
verbatim through the keeper: "okay go with (i) for W15 if its god tier and
ndorth star". RULED (i): the level-0 doors answer an admitted origin with
no grant row, inside the allow-list; the condition read as binding by the
keeper's reading at 14:3xZ, met by three refinement rows: #539 (every
level-0 answer a row of record), #540 (the version door's shape) and #541
(the open doors bounded). L5b, the switch, was PR 551 (ensemble merge 2/2
at 0.84, held for the captain's hand; the A6 row by the captain's word;
scene 30 step 4's draft corrected as a docs-only fold under ruling (b); the
residual rows #552 and #553), merged at 18:42Z, beta 626e901e: every served
door now admits a page by the owner's grant per power from the store. #539
was PR 554 (read merge 0.86), merged 20:17Z, beta c2b20f9f; #540 was met
inside PR 551 and closed at 21:22Z; #541 was PR 555 (read merge 0.88; the
residual row #556), merged 22:07Z, beta fa1e28f9. The W15 condition is met
in full. L6, the spending power, launched on the box at 22:09Z with its
ensemble, its chain holding a merge consensus for the captain's hand. The
mainnet gate runs once, on the release carrying L5b and L6; L7 (the seed's
retirement) after. #533, #534 and #557 are held.

Night 4. Run 41684822793 on be4906ad, dispatched at 17:30:02Z, the
incremental mode: the changed set was the whole five floored files in fifty
shards, six at once. It completed at 22:54:41Z, success, 5 h 25 min (the
shards 4 h 43 min, none failed; the stage after the matrix 33 min, the fuzz
at 600 s each, the day line's 23:2xZ entry correcting its 22:20Z "an
hour"). Every floored file at or above its floor: broadcast_verify 86.0,
explorers 100, handlers 100, spend_gate 91.2, tracker_host 97.6; no floor
moved. The speed is loop three's and loop four's (the suite 220 to 91 s),
not the plan's. The record, PR 558 (read fix 0.9 on two asks; the fix
pass's re-read fix 0.85 on a second red, a test asserting a complete base,
settled by the captain's ruling as the invariant per mode; re-read merge
0.88), merged at 23:49Z, beta 974bc6df. The record lane's finding filed two
plan rows: #559 (a whole incremental night re-bases the record) and #560
(the plan's reach by the module graph). The 11-04 night at 17:00Z is
incremental by the rule.

#491 is held for the 0.19.0 cut (07:29Z): main is the 0.18.2 tree, and
beta's ci.yml needs files main lacks, so main keeps its own workflow and
its seven contexts, restored by hand at 07:28Z. The keeper's class question
of 22:2xZ (which CLI release carries the header fault's class to the seats)
was answered in the 23:20Z note (the day line's 22:3xZ and 23:2xZ entries):
every prerelease since v0.19.0-beta.1 answers the header fault 502
SERVICE_ERROR by type; the stable line answers 400; #557 (the fault as
HEADERS_UNAVAILABLE 503 with Retry-After) is held until the toolbox names
it by type.

The lessons of the day, one line each:

- The merge queue's entry is the truth: a PR's CLEAN is not the queue's,
  and a removal for merge_conflict is a port (13:19Z).
- The ENSEMBLE line is read from the chain's stdout captured to a file,
  never a folder that holds none (12:20Z).
- The bounded form's DECISION is one line; an aggregate refuses a
  multi-line one (14:0xZ).
- A brief carries the standing clause "For #N" and never the closing
  keyword, so a merge leaves its issue open for its closer (16:23Z).
- A cloned brief keeps the stale lines of the brief it came from; every
  brief is re-read against the day before its launch (23:4xZ).
- A chain script is never patched while it runs; a fix is a new file or a
  patch with none alive (13:08Z, 13:19Z).
- An entry names the time its states were read; a state that moves after it
  is the next entry's (07:14Z).
- The funder's floor is the default basket as the harness reads it, never
  every row (22:3xZ: 195,179 sats, not 3,904,450).

Open after the day, at 23:51Z: L6 (running on the box, held for the
captain's hand), L7, the mainnet gate once at the release carrying L5b and
L6; #414; #491 at the 0.19.0 cut; #526 after the toolbox's next prerelease
and our pin; #549 held; #533, #534, #552, #553, #556, #557; #559 and #560;
#496 for a complete night's figures; #522 closing on 11-04's 17:00Z run;
#175 and #142; the certificate re-issue (#333) at the production upgrade;
the next pin's intake on #386. The lines, read with `git ls-remote origin
beta main` at 23:51Z: beta 974bc6df (PR 558); main at this entry's parent,
1de2d7ad.

## 2026-11-03 (the night) to 2026-11-04 (the early morning): the duplicate-lane fault and its cure, L6 the spending power on beta, the L7 correction, v0.19.0-beta.7 cut on the keeper's word with the mainnet gate 33 of 33, the 12:00Z pin chain, the north-star finding #564, and night 5 armed (states as of 03:32Z 11-04)

The day's entry ends at beta 974bc6df and main 1de2d7ad (states as of
23:51Z 11-03). The states of issues, PRs, runs and the tag below are as
GitHub read them at 03:32Z 11-04 (`gh issue view`, `gh pr view`, `gh run
view`, `gh release view`, the lines and the tag by `git ls-remote`); a state
that moves after that time is the next entry's. Every time below is the
verified clock of the captain's day line
(/Volumes/Lanes/out/bsv-wallet-cli/day-line-2026-11-03.md, from its 23:5xZ
entry to its end), save #564's filing, which is GitHub's; every GitHub stamp
named below agrees with it to the minute. The verdicts
and scores of the reads are the day line's figures. This night holds no new
owner quote: the words quoted below are the keeper's, under the owner's
standing rulings 19.7 and 19.10.

The duplicate-lane fault (23:5xZ) and its cure. PR 558 (night 4's record)
landed through the queue at 23:49:43Z, beta 974bc6df, and the captain's
chain launched the day's HANDOFF lane with the re-read day2 brief. The
captain's old night chain (the fault the captain's) had not stopped at its
"the captain reads it" verdict: its inner
chain's exit was piped through `tail -5` and lost, so it kept polling PR 558
and at the merge launched a second HANDOFF lane with the stale morning brief
on the same branch and worktree. Two entries landed on one branch: 387bb32
(the day2 brief's, states as of 23:51Z) and 1a2b4e2 on top (the duplicate,
states as of 23:52Z). The captain's lane stopped blocked by name; the old
chain was killed, and its lane's wrapper on the box by hand. The cure: keep
387bb32 and revert 1a2b4e2 in a lane, never a force-push (2870a1f, the diff
against main byte-identical to 387bb32's); PR 562's cold read merge 0.9
(RISK 0.3: the pair rides into main's history under a rebase landing); the
captain's call to land by the standing rule with the pair in history as the
truthful record of the fault. PR 562 merged at 00:12:03Z, main 33649b0f (on
main the three are 44b34bc, ba403eb and 33649b0f).

L6, the spending power (#414). The lane on the box (22:09Z to 23:57Z) opened
PR 561 with eleven commits: the store's spend rows per flow, the spending
power in createAction under the SpendingLock, fixtures 217 to 220, scene 31
on wallet D, the fragment and docs, the ratchet held and re-recorded, the
kill tests. The ensemble read (A the package, B the wire) was fix 2/2 at a
mean 0.72: A, a broadcast refused and retired (502 BROADCAST_REJECTED) left
its spend in the month's tally against the design's "a failed call writes
none"; B, two divergences a page can see were unnamed (a grant below the
held spend held again as a renewal, and a ceiling of 0 held as a renewal,
where the reference admits the held call and reads 0 as no token). The
captain's ask C: the tally row is the call's precondition under the
SpendingLock, a refused write refuses the call by the store's class, any
failure of the toolbox's deletes the row. The fix pass on the box (00:15Z to
01:0xZ): 93a95b3 (the row opens under the lock before the toolbox's call; a
refused write answers 503 STORE_BUSY with Retry-After, else 500, nothing
built; any failure deletes the row), 37555c5 (W18, the held spend after the
owner's answer, with the fragment), 49807d9 (the broadcast witnesses on one
helper, the ratchet held); 941 tests, no fixture moved, the vectors 490 at
0, the suite once 33/33. The re-read (24 min, with a planted mutant on the
delete path) was merge 0.86. PR 561 merged at 01:15:14Z, beta d725f040; the
L6 record is on #414 (issuecomment-6619840382). The switch and the spending
power are on beta; of the (c) gate only L7 remains.

The correction on L7 (01:2xZ). The design's L4 table at d725f040
(docs/design/origin-grants.md, row L7) reads "a release after L5b's and the
next, on the owner's word". The captain's notes' "L7 after the release" read
too early; the 02:20Z note carries the correction, and it stands: L7 waits
two releases and the owner's word.

The keeper's word of the hour (01:2xZ, as the day line's 01:3xZ entry
records it, the keeper's line under the owner's rulings 19.7 and 19.10):
"cut the release carrying L5b and L6 NOW on the CLI's own changes, as 19.10:
the version PR on beta (v0.19.0-beta.7), the mainnet gate once on it with
the funder at 195,179 sats, your tag on the version commit, the index; no
toolbox pin in it (the toolbox's next prerelease is not at hand)".

- The release lane on the Studio (01:24Z): PR 563 on d725f04, f6a12ec (the
  release commit: the version in Cargo.toml and Cargo.lock, the fifteen
  fragments assembled into CHANGELOG.md), 20cbd69 (the DEPENDENTS.md
  announcement with the consumers' fixture diff since v0.19.0-beta.6, the
  pins unchanged), 01652c3 (fuzz/Cargo.lock's own line, which Build's locked
  fuzz check requires, as beta.6's 1b6cd81 did). The cold read merge 0.9.
  Merged at 01:56:21Z, beta d0d8d7ee.
- The mainnet gate once on d0d8d7ee, by the captain's hand (gate-beta7.sh):
  the release binaries in a private target at jobs 2; the funder on 3320
  was down and the script started it on its own 0.18.2 copy; Node 20.19.5
  and the Studio's Chromium. 33 of 33 PASS from 02:02Z to 02:04Z, net cost
  2,223 sats; the funder's default basket 192,956 sats after (195,179
  before). The record: /Volumes/Lanes/out/bsv-wallet-cli/gate-beta7/gate-20261104T020425Z.log
  on the Studio.
- The tag v0.19.0-beta.7 (annotated, object 35dcbcd) on d0d8d7ee at 02:04Z;
  the tag ruleset's creation restriction was bypassed by the admin role, as
  the keeper's tags were (release.yml's own checks hold the line). Release
  run 41758355687 all green, 02:04:51Z to 02:14:29Z (the tag against the
  manifest, CI's seven jobs, the three binaries, the publish, the GitHub
  Release); crates.io carries 0.19.0-beta.7 at 02:10:57Z; the GitHub
  prerelease at 02:14:23Z with the three tarballs. The cut end to end in 50
  min (the lane at 01:24Z to the prerelease; 46 min to the index, the 02:20Z
  note).
- What it carries: L5a, L5b, #539, #540, #541, L6, #546, the speed line's
  cuts and night 4's record; no pin moves (bsv-rs =0.9.0-beta.6, the toolbox
  =0.14.0-beta.6, bsv-tracker =0.9.0-beta.6). The records are on #414; the
  consumers' captains learn it through the keeper's brief and DEPENDENTS.md.

The 12:00Z chain, as the keeper set it (the day line's 01:3xZ entry):
bsv-rs's prerelease on its content with its complete run's record (run
41753882105, dispatched 01:24:50Z on six of the pool's twenty slots; at
03:32Z one job completed, six in progress, seventeen queued), the toolbox's
0.14.0-beta.7 about two and a half hours after (its content frozen on beta
at 10:00Z), then this crate's beta.8 with both pins and the mainnet gate
once. The beta.8 pin brief is drafted on the versions; the intake is #565
(milestone 0.19.0-beta.8, opened 03:30Z). #526 moves after the pin. #557
stays held: toolbox PR 773 (merged 00:35Z) is no behaviour change, the three
ChainTracker causes witnessed with the CLI's mapping and the unknown-height
hold their divergence AD1 pending the owner's ruling.

The north-star finding, #564 (filed at 02:23Z; the day line's 02:4xZ entry
records it). The pinned toolbox carries a port of
the reference's WalletPermissionsManager (src/managers/permissions_manager.rs,
1,978 lines at 0.14.0-beta.6), fixed against the reference by the toolbox's
parity chain, beside the CLI's (c) gate, which implements the same reference
rules a second time by hand; the design never mentions the manager. The
three shapes: (a) the gate on the manager with the CLI's store as its token
source and the surfaces as its handler; (b) the two apart with the parity
re-read at each pin; (c) the reference's on-chain tokens. The captain's
recommendation: a docs-only read lane after beta.8's pin lands, then the
owner's word through the keeper's brief; the lean (a). The keeper's line of
03:2xZ (the day line's 03:2xZ entry, taken as written): "#564 taken and on
the owner's brief as of this minute: the three shapes, your recommendation
of a docs-only read lane after beta.8's pin lands (no word needed for a
read; launch it on the pin's landing), then his word; the keeper's lean the
same as yours, (a) the gate on the manager under the sixth test (one rule
engine, fewer trusted words) with your store, surfaces, bound, probe record
and seed window kept, and (a) joined to (c) if the stored grants' step 2 on
the same brief is a yes, since (c) is that step at the toolbox layer (the
manager's tokens the grant source, your store the record). Nothing of the
gate moves before his word." The CLI constructs no WalletPermissionsManager
at d0d8d7ee, so the manager's chain has no reach at the pin.

The keeper's class question (22:3xZ 11-03), answered in the 23:20Z note
(the day line's 23:2xZ entry): every prerelease since v0.19.0-beta.1 answers
the header fault 502 SERVICE_ERROR by type; the stable 0.18.2 seat answers
400. #557 is held.

Night 5 is armed: the dispatch at this repository's 17:00Z slot on 11-04,
incremental by the rule; #522 closes on the dispatch record. The record
chain behind it runs the record lane on the box with one read, reads the
verdict from the captured output, enqueues on merge and stops on fix; no
HANDOFF step inside.

The five figures of the night, as the notes record them (a PR's CI wall
clock, the queue wait, the nightly, a cold read's length, the landing
latency). 00:20Z: PR 561's CI 3m26s, PR 562's 1m56s; queue waits 4 and 1
min (the group run 3m23s); reads 16, 6, 12, 12 and 8 min; latencies 41 and
21 min. 01:20Z: PR 561's queue wait 5 min (the group run 3m07s); the re-read
24 min; the latency 78 min from the lane's done at 23:57Z. 02:20Z: PR 563's
CI 17m53s, its vectors job's 17m40s runner wait beside bsv-rs's complete
run; the Release run 9m38s; the queue wait 4 min (the group run 2m46s); the
read 8 min; the latency 12 min. 03:20Z: none (the 02:20Z row stands). No
nightly ran in the window. Each note's memory line reads the Studio and the
box (free plus inactive, swap, and the third figure) and names the
captain's one builder: none of the captain's from 01:20Z.

The lessons of the night, one line each:

- An outer chain reads the inner chain's verdict from its captured output,
  never through `tail` (23:5xZ).
- A hand takeover stops the chain before anything else (23:5xZ).
- A box lane cannot read the Studio's work folder (`/Volumes/Lanes` is per
  host): every brief is self-contained (23:3xZ, 23:5xZ).
- The funder's floor is the default basket as the harness reads it (22:3xZ;
  192,956 sats after the gate).
- A correction stands where it is made and the record says so (01:2xZ, L7).

Open at 03:32Z 11-04: L7, two releases out on the owner's word; #414; #491
at the 0.19.0 cut; #526 after the beta.8 pin; #549 held; #533, #534, #552,
#553, #556 (ready after L6); #557 held; #559, #560; #564 on the owner's
brief; #496 for a complete night's figures; #522 closing at 17:00Z; #175,
#142 and the certificate re-issue (#333) at the production upgrade; #370;
the beta.8 intake on #565. The lines, read with `git ls-remote origin beta
main` at 03:32Z: beta d0d8d7ee (PR 563, the tag v0.19.0-beta.7); main
33649b0f (PR 562).

## 2026-11-04 (the early morning): the idle hours before the beta.8 pin: the intake #565, #564 on the owner's brief, night 5's mode at the pin, twelve landings and eight rows closed, the keeper's host line and the captain's fault, and the hours' lessons (states as of 09:23Z 11-04)

The night's entry ends at beta d0d8d7ee and main 33649b0f (states as of
03:32Z 11-04). The states of issues, PRs and the lines below are as GitHub
read them at 09:23Z 11-04 (`gh issue view`, `gh pr view`, the lines by
`git ls-remote`); a state that moves after that time is the next entry's.
Every time below is the verified clock of the captain's day line
(/Volumes/Lanes/out/bsv-wallet-cli/day-line-2026-11-03.md, from its 03:2xZ
entry to its end), and every merge and close stamp named below is
GitHub's. The verdicts and scores of the reads are the day line's figures.
These hours hold no new owner word: the words quoted below are the
keeper's, under the owner's standing rulings 19.7 and 19.10.

The beta.8 intake, #565 (03:3xZ). Milestone 18 "0.19.0-beta.8" (created
03:29:32Z) and #565 (opened 03:30:15Z) in #386's shape: the 12:00Z chain as
the keeper set it, the standing checks, bsv-rs's 81 commits past
v0.9.0-beta.6 and the toolbox's 506 past v0.14.0-beta.6 each grouped with
its CLI check, the tracker unchanged. #386 points at #565
(issuecomment-6621790434, 03:31:47Z) and stays open: the libraries' host
notes name it by number. The reads for the pin, on the CLI tree at
d0d8d7ee: this crate constructs no WalletPermissionsManager (the eight hits
are citations of the reference's file), so the toolbox's manager chain has
no reach at the pin; the toolbox's list doors (#678 the limit refusal,
#687/#696 the totals) are the pin's named wire checks, against
tests/wire_harness/cases_page_bounds.rs and every recorded total; toolbox
PR 773 is no behaviour change, and #557 stays held on their divergence AD1;
our sqlx line keeps its default features, so the Cargo trims leave the
build unchanged. The pin's briefs (the lane's and the two review stances)
and `pin-launch-beta8.sh` are complete but for the versions (@RS@, @TB@,
@TR@): the script waits on the index for exactly those versions, then runs
the lane and its two reads and stops for the captain's hand. The keeper's
projection of 04:1xZ (the day line's 04:0xZ entry, taken as written):
"bsv-rs's complete run's first shard ended at 168 minutes (2 of 24 jobs
done, six running, sixteen queued), so by that rate the run ends about
12:1xZ and its record with the docs pass about 13:00Z; the chain's start
moves from 12:00Z to about 13:00Z unless the later shards run shorter, the
toolbox's 0.14.0-beta.7 about two and a half hours after bsv-rs's index
time (nearer 15:30Z), and your beta.8 with both pins after its tag."

#564 on the owner's brief. The keeper's line of 03:2xZ (the day line's
03:2xZ entry, taken as written): "#564 taken and on the owner's brief as of
this minute: the three shapes, your recommendation of a docs-only read lane
after beta.8's pin lands (no word needed for a read; launch it on the pin's
landing), then his word; the keeper's lean the same as yours, (a) the gate
on the manager under the sixth test (one rule engine, fewer trusted words)
with your store, surfaces, bound, probe record and seed window kept, and
(a) joined to (c) if the stored grants' step 2 on the same brief is a yes,
since (c) is that step at the toolbox layer (the manager's tokens the grant
source, your store the record). Nothing of the gate moves before his
word." So the read lane launches on the pin's landing without a word, and
the shape waits for the owner's.

Night 5 and the pin. The nightly's rule (docs/NIGHTLY.md): the complete
night is "the night of record, dispatched at each pin at the 17:00Z slot".
With beta.8 projected near that slot, the armed incremental dispatch was
stopped and re-armed mode-aware (`night5-dispatch.sh`, 04:2xZ): at 17:00Z
it reads beta's tip; the toolbox pin moved off =0.14.0-beta.6 →
`-f mode=complete`, else incremental; #522 closes on the dispatch record
naming the mode. The complete night's record briefs are written, and a
swapper puts them over the record chain's briefs if the mode is complete.
The keeper's word of 04:2xZ (the day line's 04:2xZ entry, taken as
written): "hold to your recommendation. No complete run off-slot beside the
toolbox's 18:00Z start (twelve of twenty slots at once starves the others
and LOW's overlay, the pool rule the occupancy read wrote); the mode-aware
dispatch reads beta's tip at 17:00Z: the pin on beta by then, complete (the
pin's night of record); else incremental on the pre-pin tip, and the pin's
complete night takes the first 17:00Z slot after its landing (11-05) even
if beta.8 lands at 17:0xZ, with no cancel of the incremental once
dispatched. #522 closes on the dispatch either way."

The idle hours' lanes (the owner's standing green light within the rules),
each by a lane with one Opus read (the ensemble rule's single cold read for
a one-concern change) and the enqueue on merge, in order:

- The night's HANDOFF, PR 566 → main 7535a9a2 at 03:52:47Z: the read fix
  0.8 on two wordings, one fix pass (cb2d924), the re-read merge 0.9.
- #553, PR 567 → beta 43af31d1 at 04:08:09Z. THE FINDING: not the shutdown
  timing; tracing-core 0.1.36's callsite cache (with one registered
  dispatcher a callsite's interest is computed on the registering thread's
  default), so a capture-less sibling test reaching the `daemon_fault`
  callsite before the capturing test caches it as never and the line is
  dropped. The cut: the hung-monitor test logs under a capture. The read
  0.9 (base 13/300 failed, tip 0/300 twice); lint red only for the missing
  `no-changelog` label, added by the captain's hand. #568 filed for the
  structural cure. A later entry corrects the lane's host: the lane and its
  read ran on the box, not "the 18-core Studio".
- #556, PR 569 → 799c4cff at 04:32:57Z: the router's 405 neither counted
  nor charged, the level-0 call charged once when every power admits. The
  read merge 0.9, with the reviewer's own probe: 636 wrong-method calls,
  all 405, the probe record at 0.
- #534's design, PR 570 → e0cadd4b at 04:52:35Z: Shape A, the row's own
  (originator, kind, key) with a 10 s ABANDON_WINDOW. The captain's word on
  the lane's question: the owner's answer is refused by name while a row is
  abandoned. The read fix 0.85 on four text defects, one fix pass
  (05761af), the re-read merge 0.88.
- #552, PR 571 → b483dc66 at 05:03:54Z: the open_or_join commit window
  closed by one spawned task handing the armed guard back over a oneshot.
  The read 0.88.
- #533, PR 572 → 71635fd5 at 05:45:32Z: one reading of a grant row
  (`GrantShown::read`) for the four surfaces (the CLI, GET /origins, the
  MCP, the inspector); the JSON gains `state` and `ceilingReached`; five
  wire fixtures re-recorded (193, 194, 195, 213, 220). The read 0.86 with
  one ask, a scene-number clash with the design's 34; the PR was already in
  the queue's group and landed as read. Its renumbering, PR 573 → a156787d
  at 06:11:25Z (the read 0.93): #533's scene is 35, the design's 34 kept for
  #534.
- #568, PR 575 → 1729c7b1 at 06:58:44Z: test_support's global
  always-interested subscriber per test binary; the class proven under
  load (the cure's absence 2 of 100 red, the reviewer's 8 of 300). The read
  0.9.
- #559, PR 576 → 20d526c0 at 07:16:18Z: a whole incremental night
  re-bases the record; night 4's committed record changed in `base` alone;
  landed before the 17:00Z dispatch. The read 0.9.
- L8 (#534's build), PR 574: the read fix 0.85 (a kept cap place outlives
  its row's window, a 429 reproduced 3 of 3) and the branch behind beta
  with conflicts. PORTED by the rule as PR 577 → 10770f04 at 07:48:02Z, the
  eleven commits cherry-picked onto beta's tip, then the read's fixes; the
  port's read merge 0.86; PR 574 closed as superseded at 07:14:17Z; #534
  closed at 07:48:06Z: the window built as designed and measured on a real
  reload (warm 2.5 to 4.0 ms, the six-connection shuffle 3.1 to 4.2 ms,
  loopback, debug), nothing near 10 s.
- The residues fold, PR 579 → 0e39f17c at 08:12:19Z: five residues of four
  reads (#559's, #568's, #556's and PR 570's); the read 0.92. The day line
  counts six commits; GitHub shows eight, the last two setting the respend
  witness's mounts and init in rustfmt's order, all before the PR opened.
- #578, PR 580 → 3be14013 at 08:35:06Z: the spend gate's refusal-text
  test seeded its coin exactly four minutes old, and the served query's
  integer floor read any millisecond of delay as 3; the seed at 4 min 30 s.
  The read 0.93. Filed (07:44:05Z) and closed (08:35:49Z) in these hours.

The rows closed: #553, #556, #552, #533, #534, #568, #559, #578.

The five figures of each hour, as the notes record them (a PR's CI wall
clock, the queue wait, the nightly, a cold read's length, the landing
latency). 03:20Z: none. 04:20Z: CI 2m31s and 2m14s (PR 566), 15m42s (PR
567 to its lint re-run); the queue 1 and 3 min; reads 4, 5, 3 and 11 min;
latencies 15 and 18 min. 05:20Z: CI 3m33s, 33 s and 34 s, 3m32s; the queue
5, 2 and 5 min; reads 17, 3+5+2 and 10 min; latencies 22, 12 and 14 min.
06:20Z: CI 3m18s and 3m30s; the queue 5 and 6 min; reads 22 and 7 min;
latencies 27 and 13 min. 07:20Z: CI 2m55s and 3m16s; the queue 4 and 5
min; reads 20, 15 and 3 min; latencies 19 and 8 min. 08:20Z: CI 3m19s and
3m37s; the queue 6 and 4 min; reads 26 and 8 min; latencies 32 (88 from PR
574's lane-done) and 12 min. 09:20Z: CI 3m40s; the queue 5 min; the read 13
min; the latency 19 min. No nightly ran in the window.

The keeper's host line (07:5xZ, the day line's 08:0xZ entry, taken as
written): "my lane p1-578-spend-gate-minute (cca run 22355c604d99, launched
07:44Z on the Studio) ran TWENTY-FOUR `yes` processes at about half a core
each (pids 30486 to 30509 under its shell 30138) for fourteen minutes; the
Studio's one-minute load 44 against 2 to 9 before, shared with the
toolbox's #330 read, LOW's lanes and the memory line; a load plant is mine
to run but must be bounded to my own builder's share (one builder per
captain at two jobs while the swap sits above half) and stopped at the
plant's end, never left burning a host's cores for the other captains;
stop or bound it now by the lane's pid tree; say in the lane's brief how a
flake-under-load witness loads only its own test binary." The fault is the
captain's: #578's brief copied PR 567's method (24 burners, "bounded in
time") from a night lane on the box's 18 cores onto the shared 10-core
Studio by day. The burners were killed at 08:00Z by the pid tree (an
unquoted `kill $kids` did nothing, since zsh does not word-split it, the
lesson of 11-03 again; `pgrep | xargs kill` did); the lane stopped before
any PR or branch existed; the relaunch was refused by cca on the stale
worktree, which was then removed, and the lane relaunched under THE RULE: a
flake-under-load witness loads only its own test binary (at most two extra
instances of it), never host-wide burners, never above the builder's two
jobs, stopped before the tally is read; a minute-boundary flake needs no
load. The lesson is in memory; the relaunched lane and its read ran under
the rule, and the Studio's load fell back to 2.9.

The lessons of these hours, one line each:

- The port rule exercised: a conflicting PR is ported on a new branch with
  a cold read, never rebased in place (06:4xZ, L8).
- A lane labels its own tests-only PR `no-changelog` at its opening
  (04:0xZ, 07:4xZ).
- The harness numbers scenes by their position in the file list (05:5xZ,
  PR 573).
- A load plant is bounded to the lane's own share and stopped before the
  tally (08:0xZ).
- A whole incremental night re-bases the record; a subset night keeps its
  base (07:1xZ, #559).

Open at 09:23Z 11-04: L7, two releases out on the owner's word; #414; #491
at the 0.19.0 cut; #526 after the beta.8 pin; #549 after #526; #557 held on
the toolbox's AD1 ruling; #560 after L7; #564, the read lane after the pin
and then the owner's word; #565, the intake (with #386 pointing at it);
#522 closing on the 17:00Z dispatch; #496 for a complete night's figures;
#175, #142 and #333 at the production upgrade; #370; the next pin's
complete night. No PR open and no lane running at 09:20Z. The lines, read
with `git ls-remote origin beta main` at 09:23Z: beta 3be14013 (PR 580);
main 7535a9a2 (PR 566).

## 2026-11-04, the pause: the owner's checkpoint word at 19:0xZ, states as of 19:01Z 11-04

**The owner's word, verbatim through the keeper (19:0xZ), four messages:**
"We need to come to a clean checkpoint pause on all of htis everyehrwe........." /
"besdies bsv-low" / "and bsv-dd" / "wrap up whats in progress... so we can
cleanly pause everywher and reusme later....". The keeper's pause protocol,
ruled: what is in flight wraps (#585's fix through its read); nothing else
starts (no lane, read or dispatch; the pin launcher stopped; night 5 not
re-dispatched by hand; night 6's dispatch disarmed); this record in the
repository, one channel line, then the cadence stops; nothing deleted, moved
or re-pinned at the pause.

**The lines.** beta `6dc14ef5` (PR 589, #585's fix, merged 18:47Z);
main `b7ffdb87` (PR 588, #586, merged 17:50Z). Open PRs: none. The
checkout on the Studio is clean on main; every lane branch of the day is
pushed and landed (p1-582-rule19 PR 583, p1-584-night-cap PR 587,
p1-585-night5-red PR 589, p1-586-runner PR 588); the worktrees on both hosts
hold nothing uncommitted of mine. Open rows: 76.

**The wrap.** PR 589 landed through the queue at 18:47Z and #585 closed by
hand on its record: the open-doors bound is GCRA (a burst of ten, then one a
second) on the real clock; CI's Test job runs each test in its own process
while cargo-mutants' baseline runs all 616 lib tests in one, so the eleventh
of eleven calls lands past the second there and the bound rightly allows it;
the served tests now judge the bound on a stopped clock (test builds only);
reproduced by pausing the test process, no load. Night 5's first run
41873138569 was cancelled on the keeper's stop at 17:42Z (red at the
baseline, measuring nothing more); its re-run 41890559957 on beta 6dc14ef5
(incremental, six slots) was dispatched at 18:47:16Z by the armed shell on
the fix's landing, eleven minutes before the pause word reached the captain:
it runs unattended on the hosted runners (queued: 1 done, 6 running, 44 queued, 0 red at this writing) and
needs no captain; its record lane is a resume step; a cancel is the keeper's
to ask.

**Stopped by name at 18:59Z to 19:0xZ** (every launcher, shell, record chain
and timer of this captain): the beta.8 pin launcher
`pin-launch-beta8.sh 0.9.0-beta.7 0.14.0-beta.7 0.9.0-beta.7` (no lane had
started: the toolbox's version was not on the index); night 5's re-dispatch
shell `night5b-dispatch.sh` (after its dispatch, while holding for the run;
the record chain inside it did not run); night 6's dispatch
`night6-dispatch.sh` (the 2026-11-05 17:00Z dispatch is DISARMED: it does not
fire at the pause) and its record chain `night6-chain.sh`; the hourly
keeper-note clock; the landing queue runner `land-queue2.sh` (stopped after
this record lands; its queue file empty). The box hold file
(`/Volumes/Lanes/out/bsv-wallet-cli/work/box-hold`, LOW's L61 since
16:01:19Z) stays until LOW's FREE line through the keeper; nothing of this
captain's launches on either host.

**The funder daemon** (port 3320, its own copy `e2e-funder/bin/bsv-wallet`
0.18.2, pid 46141, up 16:59:45): left running at the pause; the default
basket 192956 sats; the standing refill rule unchanged (basket at or above
150,000; the refill of 100,000 under 110,000). The production wallet on
3322 and the registry's ports untouched.

**The blocking set of 25** (the keeper's triage rule of 2026-11-04: the
0.19.0 milestone is the blocking set alone; the full classification of the
open rows in the captain's `triage-1104.txt`): #565 the beta.8 pin; #564 the
one rule engine (ruled (a) joined to (c): the browser gate on the toolbox's
permissions manager, the on-chain tokens the source, the per-origin rows the
record); #414 the gate's W rows (L7 two releases out); #557 the header fault
as the gate's 503 (on the toolbox's typed fault); #430 --reverify stops at the
first failure; #333 the re-issue step's detector; #491 main's ci.yml at the
cut; #311 and #175 the nightly's floors; #379 and #194 parity gaps (the
toolbox's); #149, #148, #147 and #146 BRC-100 parity gaps; #117 the @bsv/sdk
client's refusal shape; #441 the originator binding of signAction and
abortAction; #118 the MCP's scoped allowPending; #327 the actions and outputs
paging; #321 the MCP's blank-URL reading; #187 and #186 the fleet's and the
daemon's exit defects; #437 the empty AUTH_TOKEN read two ways; #483 the
inspector's VACUUM INTO; and #585 closed today. Four rows closable on a
witness or a read, not blind: #193 and #350 (the class #568 cured), #191
(#545 landed), #386 (the beta.6 intake; #565 carries the intake).

**The first three steps on resume.**
1. The beta.8 pin (#565): bsv-rs 0.9.0-beta.7 is on the index (18:28:50Z;
   the tag 7b0254d9 on 22f03d84), bsv-tracker 0.9.0-beta.7 is on the index
   (18:32:56Z; the tag on 3cfba16, its bsv-rs pin =0.9.0-beta.7); the
   toolbox's 0.14.0-beta.7 was expected about 21:00Z 11-04 (its content: the
   keeper's freeze at 545aa38b plus the pin and release commits; #751's step
   2 rides the toolbox's beta.8). Run
   `zsh pin-launch-beta8.sh 0.9.0-beta.7 0.14.0-beta.7 0.9.0-beta.7` in
   the background (it waits on the index for all three with the bsv-rs pins
   equal, fills the briefs, runs the lane with two reads on two hosts, the
   host by the hold file); on the merge consensus: the landing through the
   queue by hand, the release PR 0.19.0-beta.8 in PR 563's shape, the mainnet
   gate once (gate-beta7.sh's shape with a new target name; the owner's
   standing word for a prerelease cut), the tag (tag-beta7.sh's shape).
2. Night 5's record: run 41890559957's artifacts (kept ninety days) through
   the record lane (`brief-night5-record.txt` with RUN_ID filled, one read
   on the box, the enqueue on merge), or a re-dispatch if the keeper says;
   then #514, #510, #513, #517, #175, #142 and #560 fed or closed per the
   record.
3. #564's read lane after the pin (`launch-564-read.sh 0.14.0-beta.7`: the
   function map against beta.7's manager, the parity class per rule with
   BRC-116 at 5119a9b, the rows that start on this pin and those that wait
   for the toolbox's beta.8 with step 2), its rows filed by hand; then night
   6 as the pin's complete night at the next 17:00Z slot the keeper gives
   (re-arm `night6-dispatch.sh`; `night6-cap.txt` reads `cap=14` on the
   keeper's word, the overrun into the toolbox's window accepted for that
   night alone); then #590 (the two-matrix plan from night 7, copied from
   bsv-rs's #794 fold) and the triage bucket #591's fold.

**The day's landings before the pause** (all on beta unless named): PR 583
(#582, rule 19 the load of a witness), PR 587 (#584, the night's cap as a
dispatch input with the keeper's windows table: the CLI's night 17:00Z to
20:00Z at fourteen, the toolbox's 20:00Z to 01:00Z, bsv-rs's and the pin
chain's 01:00Z to 09:00Z, the day at six), PR 588 on main (#586, the deny
job's dormant conditional self-hosted runner line from the stack's template,
never live on this public repository, now ubuntu-latest: the owner's word,
no CI runner of any program on our hardware), PR 589 (#585). The SSD clean
of the owner's word: 125 GB freed on the Studio's Lanes volume and 155 GB
on the box's, by exact name, ownership proven per folder, every removal
logged. #564's citation corrected to BRC-116 at the BRCs' pin 5119a9b (the
four permission tokens are a BRC's, not the reference's alone) and ruled
(a) joined to (c) on the owner's word of first principles. The day's full
line is the captain's `handoff-phase1-day2.md`.

### The pause's addendum, 19:1xZ 11-04: the owner's word "i dont want any of that running when its pasued..."

Two stops on that word, through the keeper: (1) the funder daemon (pid 46141,
`e2e-funder/bin/bsv-wallet` 0.18.2) stopped by SIGTERM at 19:10:17Z, a clean
exit, port 3320 free, the wallet's files closed; nothing drew on it (no client
connected, LOW's harness names 3320 nowhere, no gate witness running, its
last actions all completed). The restart, a resume step before any gate:
`cd ~/bsv/bsv-wallet-cli/e2e-funder && ./bin/bsv-wallet daemon --port 3320 &`
(its env read in place from the folder's .env, never copied; the basket read
with the harness's dry run). (2) Night 5's re-run 41890559957 cancelled on
GitHub (the API cancel 19:10:43Z, the force-cancel 19:11:04Z; completed cancelled with
50 cancelled, 0 running, 1 done at 19:13Z); its re-dispatch is resume step 2 in place of
the record from its artifacts. Nothing of the CLI's runs on this machine, the
box or GitHub at the pause; the one named process, pid 87158
`bsv-wallet-mcp`, is the captain session's own MCP tool server (Claude
Code's, it ends with the session), not a wallet service; the registry's 3396
daemon and the owner's production wallet on 3322 are untouched.

## 2026-11-16 to 2026-11-17: the resume on the owner's brief, 0.18.3 (the bsv-rs security patch) landed, gated and published, the lock's other advisories and the one deny entry, the beta.8 intake and the armed pin, states as of 03:55Z 11-17

**The owner's brief (2026-11-16, in the captain's session; the resume after the
pause of 2026-11-04).** Seven items, done before the paused programme: (1) the
stable line most urgent: main pinned bsv-rs `=0.8.3`, bsv-rs published 19
security advisories since 2026-11-10, 0.8.11 patches 18: move the pin, run the
whole suite, release a patch; a test that changes its answer is read against
the release note before it is touched; say whether GHSA-82g9-h6jw-r99f (no
patched version) reaches the CLI; (2) where to read: #386, #594, bsv-rs's
CHANGELOG and its Security tab, which alone carries the advisories published
after 2026-11-13; (3) beta follows the toolbox onto bsv-rs 0.9.0-beta.8, both
pins together; (4) nothing is prepared for bsv-rs 0.9.0-beta.9 before it is
published; (5) when beta is green on beta.8, one comment on Calhooon/bsv-rs
#101 with what broke and how long; (6) builders on the box, two at most;
(7) what the CLI needs from bsv-rs is an issue there, and a security defect is
never an issue: a private advisory on the repository it belongs to.

**0.18.3, landed, gated and published.** PR 595 landed on main as `694a63b8`
at 03:32Z 11-17, seven commits: `dbd5c7ea` the pin `bsv-rs` `=0.8.11` and the
lock, `a4dbe34e` README's version and pin lines, `19da6c47` the version and
CHANGELOG.md's 0.18.3 section (the three fragments 355, 362 and 366
assembled), `c3e630c2` and `2802a06b` the lock's other advisories (#596) and
their changelog bullet, `d0478fe9` the deny entry (below), `694a63b8` the fold
of the security read. No CLI code moved; 544 of 544 tests, no answer changed.
Three cold reads: the package (merge, 0.9), the security read (fix, 0.82, on
three changelog corrections: `/acquireCertificate` by issuance missing from
"What now refuses", the deny entry unnamed, and a sentence on `from_ef` that
was false for the toolbox's tests; each checked in the published sources and
folded), and a read of the deny entry's claims and the lock's three hand-set
lines (merge, 0.9). GHSA-82g9-h6jw-r99f does not reach this CLI: nothing in
it, in the toolbox 0.13.1 outside its tests, or in the tracker 0.8.0 parses
Extended Format bytes (the lane's, the security read's and the captain's
greps agree). The mainnet gate ran once on `694a63b8`: 23 of 23, net cost
2,170 sats, the funder 192,956 before and 190,786 after (the record
`gate-20261117T034010Z.log` in the captain's gate folder; the test wallets on
binaries built on the box at the commit and copied to the Studio, sha256 read
on both hosts). The tag `v0.18.3` on `694a63b8`; release run 44011876918
green; crates.io `0.18.3` at 2026-11-17T03:44:59Z; the GitHub release with its
three binaries at 03:49:36Z. #594 closed by hand on its record.

**The lock's other advisories and the one deny entry (#596).** The pin PR's
`deny` was red on ten RustSec ids of three other crates that entered the
database after 2026-11-04: `openssl` 0.10.76 (eight), `rustix` 1.1.4 (one),
`libsqlite3-sys` 0.30.1 (RUSTSEC-2026-0459). The lock moves to `openssl`
0.10.82 (with `openssl-sys` 0.9.118) and `rustix` 1.1.6 close nine; cargo also
moved three Windows-only `windows-sys` lines (errno, rustix, tempfile) down to
0.52.0, which the lane set back to v0.18.2's 0.61.2 (inside each crate's own
requirement; `cargo metadata --locked` accepts the lock; the third read
checked it). RUSTSEC-2026-0459 has no version to move to: no published
`sqlx-sqlite` takes `libsqlite3-sys` 0.39 (0.8.6 asks `^0.30.1`, 0.9.0 asks
`>=0.30.1, <0.38.0`). The owner ruled on it in session on 2026-11-17: one
entry in this repository's `deny.toml`, in the shape RUSTSEC-2026-0387 had in
the stack's template in October, with its reason (the wallet opens only the
database files its operator names: `--db`, a fleet seat's `wallet.db`, the
relay's `RELAY_DB`; every open site read by the third reviewer) and its exit
(it leaves when `sqlx` takes `libsqlite3-sys` 0.39 or later), with
`template/stack.toml` re-stamped (`54315a39`). The entry is this repository's
alone and ahead of the stack's template: the keeper copies it or rules
otherwise. #596 stays open until the entry leaves; the index is read at every
pin.

**Corrections of record.** main's branch protection requires `deny` and
`locks` beside Test, Rustfmt, Clippy, vectors and the one Build check:
RELEASING.md's step 2 named five and "the two Build checks", and is corrected
in this PR; #596's body said `deny` was not required on main and is corrected
there by a comment. main's e2e harness has no hermetic mode (a beta feature):
on main the only e2e is the mainnet gate.

**Beta: the intake and the armed pin (#565).** The intake re-read for bsv-rs
0.9.0-beta.8 is on #565 (the comment of 2026-11-17): of the ten breaking
changes two reach beta's tree (#817 the Beef and MerklePath writers return
`Result`, 94 sites, 17 in production; #843 `Transaction`'s four fields behind
accessors, 33 lines), the other eight reach no site; three tests the package
moves are named with their lines; GHSA-82g9 does not reach beta either. Beta's
`deny` is red today on the same ten ids AND on six bsv-rs ids
(RUSTSEC-2026-0497 to 0501 and 0529) that only the pin clears (RustSec's
patched range for each opens past 0.9.0-beta.7), and beta's queue runs `deny`
in `lint`: no code PR lands on beta before the pin PR, which therefore carries
the two lock moves, `deny.toml` and `template/stack.toml` byte for byte from
main, and the fragment `596.md`. A lane that tried #596 on beta alone stopped
before pushing for that reason. The pin waits on the index for the toolbox's
`0.14.0-beta.8` (its captain's naming; `0.14.0-beta.7` was never published)
and a `bsv-tracker` prerelease on bsv-rs `=0.9.0-beta.8` (the tracker's newest,
`0.9.0-beta.7`, pins beta.7). The captain's launcher is armed: it fills the
revised pin brief and the two revised read briefs and runs the lane and the
reads on the box when the three are on the index, and stops with the PR held.
After it: the landing through the queue, the release PR 0.19.0-beta.8 in PR
563's shape, the mainnet gate once, the tag, and the comment on bsv-rs #101.
main merges into beta after the pin (RELEASING.md 1a), not before.

**The day's lessons.**
- `cargo deny`, `cargo audit` and Dependabot are silent on every bsv-rs
  advisory published after 2026-11-13 (bsv-rs files none with RustSec since
  that day): a green `deny` says nothing about bsv-rs, and its Security tab
  is the list a pin brief reads.
- The advisories API of a repository the reader administers returns draft,
  triage and closed rows beside the published ones: a brief that reads it
  says "state published only", and the captain greps a PR for the unpublished
  ids before anything else (PR 595 was clean).
- The Studio's standing browsers folder was gone at the gate's hour; the
  harness refused at its check line before any wallet started, and the gate's
  script now runs the harness's own install step as its preflight.
- A host's binaries can be built on the box and run on the Studio: the gate
  compares their sha256 on both hosts and runs `--version` before the run.
- A captain's commit pushed while cold reads are starting changes what they
  judge: push before the reads launch, or after they end with a read of its
  own, never between.

**Open, in order.** (1) The beta.8 pin when the packages arrive (armed).
(2) The next stable patch: a newer bsv-rs 0.8 patch (its note on #386)
and the toolbox's 0.13.2 once its captain names
it on #386, taken together if they arrive together. (3) The resume steps the
pause left: night 5's re-dispatch, #564's read lane after the pin, night 6,
#590 and the bucket #591. (4) #596's entry leaves when `sqlx` moves.
(5) The certificate re-issue before 0.19.0 (unchanged). The funder daemon is
up on 3320 since the gate (its basket 190,786; the refill rule unchanged).

## 2026-11-17, the day: 0.18.4 (the toolbox's internalizeAction fix) landed, gated and published, bsv-tracker's beta line taken and its 0.9.0-beta.8 cut, the chrono notice ruled, the advisories check split from the pull request, and beta's Test under rustc 1.100.0 (#600), states as of 14:45Z

**0.18.4, landed, gated and published.** PR 598 landed on main as `06967d5e`
at 14:17Z: `bsv-wallet-toolbox-rs` `=0.13.1` to `=0.13.2` (its package's vcs
sha equal to its tag's, `c7fc2539`), `bsv-rs` `=0.8.11` and `bsv-tracker`
`=0.8.0` unchanged. The toolbox's 0.13.2 fixes `Wallet::internalize_action`'s
payment check (its changelog's two Fixed entries); every door of this CLI
goes through it (the handler, the MCP tool, `fund`, `receive`, the gift
commands, `split`, the tracker host), and `tests/served_internalize_payment.rs`
reads each of the toolbox's Hosts answers through the served handler, nothing
stored on a refusal, with a control for a subject past bsv-rs's link budget
that does pay the derived key. The one code change: three text arms in the
handler's `classify`, so the two unreadable-subject refusals keep the code
words 0.18.3 served (`INVALID_BEEF`, `VALIDATION_ERROR`) and the new BRC-29
refusal is `VALIDATION_ERROR`. The lock also moves `rustls` to 0.23.46 and
`rustls-webpki` to 0.103.16: eight RustSec ids behind the optional `tls`
feature, which `deny` had never read (it reads default features, and no CI
job builds that feature); RUSTSEC-2025-0134 (`rustls-pemfile`, an unmaintained
notice) remains with `axum-server` 0.7 and leaves with 0.8 or later. 554
tests; the feature built, linted and tested with `--features tls` by the
lane. Three cold reads (the package, the security read, the template and the
`tls` lock), each a fix on the release note or a test and none on the pin,
all folded. The mainnet gate once on `06967d5e`: 23 of 23, net cost 2,170
sats (the funder 190,786 before, 188,616 after; `gate-20261117T142150Z.log`).
Tag `v0.18.4`; release run 44102342150 green; crates.io `0.18.4` at
2026-11-17T14:26:18Z; the GitHub release at 14:31:45Z. The changelog's
0.18.4 section carries the remedy for a store that ran 0.18.3 or earlier and
how to find such an output with `listOutputs`.

**The deny template, twice ruled.** The stack's template took the entry for
RUSTSEC-2026-0459 at 03:41Z (this repository had written its own ahead of it
on the owner's word; 0.18.4 re-stamps to the template's bytes). Its condition
is a standing rule here: the entry holds only while no code of this
repository opens a database file it did not create; a change that adds a
restore or an import of a database file takes the entry out before it lands.
At 10:14Z RustSec gained RUSTSEC-2026-0543 (chrono, an unmaintained notice:
no vulnerability, no patched version), which turned main's required `deny`
red again and held 0.18.4. The owner ruled a second entry (13:4xZ, through
the keeper): the template at the stack's 3630c0ec, sha256 `fddd5bb6…a637e6`,
`unmaintained = "all"` standing; its exit is the locks without chrono (the
toolbox's sqlx feature and both crates' own uses to `time`; `rmcp`, which the
MCP server builds on, requires chrono outright, so that part is upstream's).
#596 stays open for both entries.

**The advisories check is split from the pull request (the owner's ruling of
13:4xZ, PR 601 on main as `bddb7dcb`).** A pull request's `deny` reads bans,
licenses and sources, the functions of its tree; `.github/workflows/advisories.yml`
(the stack's template, byte for byte) reads the advisories once a day for
main and beta and keeps one issue per line titled `advisories: <line>`; a
tag's run still reads all four checks through release.yml's call of ci.yml,
so nothing is released with an untriaged advisory. Twice on this day a new
RustSec row, no change of ours, had turned every pull request red, the
second time holding a security fix. PR 601's own `deny` read
`bans ok, licenses ok, sources ok`; the one dispatch of the daily workflow
(run 44104674898) printed `clean: no issue open` for main and opened #602,
`advisories: beta`, with beta's seventeen ids. Not yet seen: the schedule
event (06:23Z daily), the rewrite and the close of an issue, the four-check
path on a tag under the new step. Beta's copy of the split is PR 599.

**bsv-tracker's beta line is this captain's (the owner's "yes" in session,
13:4xZ, after the keeper's relay).** Its main is not: Dependabot moves it.
The captain works in a clone of its own on the box, never the shared
checkout. `bsv-tracker` 0.9.0-beta.8 is on crates.io (2026-11-17T13:43:02Z;
Calhooon/bsv-tracker#43 on its beta as `3adda346`, six required checks, tag
`v0.9.0-beta.8`): the pin to `bsv-rs` `=0.9.0-beta.8` with no source line
changed. Its cold read and its re-read each found an answer that moves with
the pin through bsv-rs #817's merkle walk, both now in its changelog and
pinned in its tests: a path pairing a hash that is not hex is refused at
`Proof::new` (it was built and failed at the header check, with
`Reask::ProofFailed`), and a hex sibling of odd length is paired with a
leading `0` where it was dropped, so `Proof::root` answers another root. No
word moves. For this crate's pin: every site that builds a tracker `Proof`
from a provider's path is read for what an `InvalidProof` at the constructor
does there. The tracker's design row is bsv-tracker#44.

**Beta.** The pin (#565) waits on the toolbox's `0.14.0-beta.8` alone; the
launcher is armed on the index (36 hours from 03:4xZ; re-arm it if it ends).
The pin PR carries #596 for beta: the lock moves, the template's bytes at
3630c0ec, the fragment. Beta's `Test` job fails under stable rustc 1.100.0
(2026-11-09): #600, a diagnostic step that reads `target/debug/deps`, a
folder the new cargo layout does not make; main has no such step. Its fix
rides PR 599 with the split, and until PR 599 lands no pull request into
beta is green.

**The day's lessons.**
- A pin that needs no code change can still move an answer: read the pinned
  library's entries for every call the crate makes, not its breaking list
  alone (the tracker's two answers; 0.18.4's two code words).
- A required check that reads an outside clock is not a function of the
  pull request: the split is the cure, and the tag is the gate.
- `deny` reads default features: an optional feature's dependencies were
  never read, built or tested. The `tls` feature needs its CI job and
  `--all-features` in the advisories run.
- A new stable toolchain reaches a line only when its CI next runs: beta had
  not run since the pause, and the pin would have met #600 at its hour.
- A daemon started by another captain is restarted by that captain: its
  binary is staged beside it and the swap is asked for (the keeper's seat on
  3396; the funder's own restart needs `CHAINTRACKS_URL` in its environment).
- A brief that names a version for an exit is read against the index before
  it is written (`axum-server` 0.8, not 0.9, drops `rustls-pemfile`).

**Open, in order.** (1) PR 599 on beta (the split and #600), then the pin
when the toolbox's prerelease arrives, the release PR 0.19.0-beta.8, the gate
once, the tag, and the comment on Calhooon/bsv-rs #101. (2) The next stable
patch: a newer bsv-rs 0.8 patch and any toolbox stable its captain names on #386.
(3) Rows to file: a command that finds default-basket outputs whose script is
not the P2PKH of their stored derivation; the `tls` feature in CI with
`axum-server` 0.8 or later; the move from chrono to `time` on the 0.19.0
line. (4) The resume steps the pause left (night 5's re-dispatch, #564's read
lane, night 6, #590, #591), after the pin. The funder runs the published
0.18.4 (basket 188,616).

## 2026-11-17 (14:45Z) to 2026-11-18 (00:30Z): 0.18.5 to 0.18.8 landed, gated and published, the beta.8 pin and 0.19.0-beta.8 with the two ports, bsv-tracker's make-room and its 0.9.0-beta.9, the owner's rulings of the day, the beta.9 pin in its lane, states as of 00:30Z 11-18

**The owner's brief of 2026-11-16 is done, all seven items.** The stable
security pin and its patches (0.18.3 to 0.18.8); where to read; beta on bsv-rs
`=0.9.0-beta.8` with the toolbox, both pins in one PR (613); nothing prepared
for bsv-rs 0.9.0-beta.9 before it was published; the one comment on
Calhooon/bsv-rs #101 (green on beta.8, what broke, 1 h 49 min from the
packages on the index to the pin landed); builders on the box, two at most;
needs from bsv-rs as issues.

**The stable line: four more patches, each gated once on mainnet and
published.**

| Release | PR, main | The pin that moved | Tests | The gate (net cost) | crates.io |
|---|---|---|---|---|---|
| 0.18.5 | 610, `de5a4a9d` | `bsv-wallet-toolbox-rs` `=0.13.3` | 564 | 23 of 23 (2,170 sats) | 2026-11-17T16:43:50Z |
| 0.18.6 | 617, `5a37b7a3` | `bsv-wallet-toolbox-rs` `=0.13.4` | 594 | 23 of 23 (2,170 sats) | 2026-11-17T19:52:10Z |
| 0.18.7 | 625, `6c382678` | `bsv-rs` `=0.8.12` | 594 | 23 of 23 (2,200 sats) | 2026-11-17T22:58:55Z |
| 0.18.8 | 626, `fd2891b8` | `bsv-wallet-toolbox-rs` `=0.13.5` | 606 | 23 of 23 (2,174 sats) | 2026-11-18T00:23:51Z |

Each release's changelog section has every served answer; #386 carries one
note per release. What each was:

- **0.18.5** (the toolbox's basket insertion rules at `internalizeAction`): an
  insertion cannot name the default basket, reclassify the wallet's own
  change, or move an output between application baskets. Eight served tests
  with a control per rule (`tests/served_internalize_insertion.rs`; the shared
  helpers moved to `tests/support/served_internalize.rs`) and one `classify`
  arm, so the default-basket refusal is `VALIDATION_ERROR`. Four cold reads,
  two of which changed the release note: the restore of a reclassified
  received payment needs the sender identity key the row held, and no restore
  was stated for the wallet's own change until one had been run through a
  spend (0.18.6 states it, from the toolbox's run). Read A asked for the
  helper move to be undone; the captain's reading on the PR is that it stays
  (the brief asked for shared helpers, no assertion moved, a pushed commit
  stays).
- **0.18.6** (the toolbox's `internalizeAction` door): the door always checks
  the roots a BEEF claims and refuses when the wallet has no header source; a
  stored empty sender key is read as the wallet itself; one `outputIndex`
  named twice is refused. The host's half is the mode with no header service
  (`CHAINTRACKS_URL=off`): `fund`, `receive`, `sync`, `split` and `gift-claim`
  refuse by name before anything is posted (`split` and `gift-claim` would
  have broadcast and then met the door's refusal), and the tracker pass holds
  a claim it could not record (`CLAIM_HELD_WITHOUT_A_TRACKER`: both cold reads
  found that gap, and the fix lane's three tests pin it). One `classify` arm
  for an empty `outputs`. `tests/served_internalize_door.rs` runs each restore
  the release note states to a signed spend.
- **0.18.7** (the security patch): `bsv-rs` 0.8.12 counts the heap a linked
  BEEF re-materializes (GHSA-33fm-jcm5-4m3m). The audit: 0.18.6 was affected
  through `POST /discoverByIdentityKey` and `POST /discoverByAttributes`, the
  two doors where another party's BEEF is linked; `internalizeAction`,
  `createAction`'s input BEEF, the couriers and the gift commands never link.
  No answer changed at the pin (594 of 594). What now refuses there is read,
  not run (there is no hermetic overlay host): an overlay answer past the heap
  budget is skipped as an invalid output and the door still answers 200. The
  spent-merge test of 0.18.6 was rewritten to reach the line it names (#623,
  done).
- **0.18.8** (the toolbox's received-coin rule): the toolbox's selection
  passes a pending received coin over unless the action carries the label
  `underReceivedRule`, which a host passes where its gate admits one. The
  spend gate passes it under `allowPending` (plain or scoped) beside its own
  `spend-gate:received-pending`, and strips a caller's own copy in any
  spelling the toolbox reads as it, so the label never passes the gate's hold.
  The cold read of the gate found one more road by reading: the gate also
  admits a received coin with no word once the tracker's checked proof reads
  its creator as mined at depth, while the toolbox has not yet completed that
  transaction (it defers a handed proof until its monitor raises its proof
  gate: about a minute under `daemon`, never under `serve`). The fix lane
  wrote the deciding test before any fix and the road was real: 402
  `INSUFFICIENT_FUNDS` for a spend 0.18.7 signed. Fixed before the landing: an
  offer holding such a coin carries the toolbox's label alone, with the
  toolbox's selection shown bounded by the gate's offer on every road. At the
  pin eleven of 0.18.6's door tests failed as the toolbox's notes say they
  should (seven on a parent carried by txid alone, four restores for want of
  the label); their assertions are kept. An AtomicBEEF that carries an
  ancestor by txid alone beside a BUMP proving it, admitted through 0.18.7, is
  refused at `POST /internalizeAction`. The toolbox's 0.13.6 (the floor to
  `bsv-rs` 0.8.12 alone) rides the next stable patch.

GitHub's hosted macOS runners dropped a Binaries job three times in the day
(0.18.5's arm64 twice, 0.18.6's x86_64 once: "The job was not acquired by
Runner of type hosted"). The crate was already published each time; `gh run
rerun <id> --failed` re-runs the dropped job and the release page, and the tag
scripts now loop on it. An asset is never built by hand. PR 614 (main
`5c349e0e`) reworded two lines of this file.

**Beta: the beta.8 pin, two ports, and 0.19.0-beta.8.**

- PR 608 (beta `f9ae7aff`): the four lock moves of #596 and the stack's deny
  template. PR 609 (beta `108f80e6`): #607's fix (`same_build`, an ancestor
  rule by path component); #607 stays open for its proof on a hosted runner,
  which is night 6's hermetic pass.
- **The pin, PR 613 (beta `12f74a3a`, 17:58Z, #565):** `bsv-rs`
  `=0.9.0-beta.8`, `bsv-wallet-toolbox-rs` `=0.14.0-beta.6` to
  `=0.14.0-beta.8`, `bsv-tracker` `=0.9.0-beta.8`. 979 tests, the wire corpus
  221, the consumers' fixtures 48, the hermetic harness 35 of 35. Two cold
  reads, both records only. #611 is the one answer the pin left open (a coin
  whose stored bytes are not one transaction answers a BEEF error, in the
  fixtures' world of stub bytes).
- **The port of 0.18.3 to 0.18.5, PR 615 (beta `0810d00f`):** the three stable
  changelog sections word for word, and the served proof in beta's way: wire
  rows 222 to 254 through `tests/wire_harness`, with the two lines' answers
  side by side in `docs/WIRE.md`. On this repository "main merges into beta"
  is a port lane, never a merge commit (the lines diverged, and the queue
  replays by rebase).
- **The toolbox `=0.14.0-beta.8.1` with the port of 0.18.6, PR 622 (beta
  `d0460872`):** beta had the stable line's hazard in the mode with no header
  service (`split` and `gift-claim` posted and then met the door); the
  commands now refuse by name with a typed `NoChainTracker`, the tracker pass
  holds a claim it could not record, wire rows 255 to 271, 1003 tests.
- **The release, PR 624 (beta `2f2726c5`):** 0.19.0-beta.8, nine fragments
  assembled. The cold read found one sentence the release made false (a
  fragment written before the pin said the bsv-rs advisory ids stay); the
  captain corrected it in a commit of its own on the PR. The mainnet gate once
  on the release commit: 35 of 35, net cost 2,637 sats. Tag `v0.19.0-beta.8`;
  crates.io 2026-11-17T23:03:00Z; release run 44194243730 green.
- **The announcement (RELEASING 1b):** the paragraph for the tag in
  `docs/DEPENDENTS.md`, and for LOW's fleet, which no session captains today,
  an issue on its own tracker (Calgooon/bsv-low#1196) with its three fixtures'
  old and new answers (rows 09 and 10: 500 to 400 in the fixtures' world; row
  11: the text). Nothing changes for a real fleet today.
- **Beta.9.** `bsv-rs` 0.9.0-beta.9 (the same fix as 0.8.12), `bsv-tracker`
  0.9.0-beta.9 and the toolbox's 0.14.0-beta.9 are on the index. The CLI's one
  pin PR of the three, with #612, is in its lane since 23:47Z. 0.19.0-beta.8
  is on `bsv-rs` `=0.9.0-beta.8`, which the advisory names; the toolbox on
  this line reads a looked-up BEEF's subject and does not link it.
- **#627 (0.19.0, blocks the cut):** by reading, beta has the road 0.18.8
  fixed at the spend gate, and 0.19.0-beta.8 shipped with it. The port of
  0.18.7 and 0.18.8 into beta carries the fix, after the beta.9 pin lands and
  before the 0.19.0-beta.9 release.

**bsv-tracker (its beta line is this captain's; its main is not).**

- **Make-room, Calhooon/bsv-tracker#49 (its beta `7bbce4fc`), on the owner's
  ruling of 16:1xZ:** one behaviour-free PR before the crate's 0.9.0.
  `HostAction`, `Reask`, `HintStatus`, `Verdict` and `VerdictError` are
  non-exhaustive; `Verdict::new(status)`; `label()` and `LABELS` on
  `HintStatus` and `Reask`, the words equal to the strings this CLI stores and
  shows; serde on `HintStatus` alone, tagged by the label, so the CLI's stored
  rows read as they are. Two design lanes split on the both-ways form (serde
  against compact bytes); the captain decided serde, for no migration of
  stored rows. The CLI's half is #612 (0.19.0, blocks the cut): the two hand
  maps give way to the crate's labels, and a stored hint that cannot be read
  is surfaced, where `row_of` today empties every hint of the row in silence.
- **0.9.0-beta.9, Calhooon/bsv-tracker#52 (its beta `cbc179cc`):** the pin to
  `bsv-rs` `=0.9.0-beta.9`, a drop-in for the crate (it links no BEEF), and
  the prerelease that carries make-room. crates.io 2026-11-17T22:37:10Z.
- **Design rows, no build word:** bsv-tracker #45, #46 and #47 carry the day's
  rulings as comments (built after the cut, on a later word); #51 is the
  mirror of the stack's `lean/Headers/Doubts.lean` (the doubts a fork opens,
  the effective depth, the guard under two tips), with the final shapes of its
  definitions written on it.

**The owner's rulings of the day** (each through the keeper and read on the
stack's record before anything was built on it):

- 16:1xZ, "yes to all..": the tracker's make-room before its 0.9.0, with #45
  to #47 built after the cut on a later word.
- 16:4xZ, "I love it all.. bu talso udnerstand we dont wanna ddos ourselves or
  our infra etc...": the rules for proofs and BEEFs while a fork is open, and
  the load clause that binds each build of them (the stack's DECISIONS 28.11).
  Design only.
- 18:5xZ: every host reads the header feed by a road that adds no request; no
  host opens a held stream until one is priced.
- 19:2xZ, "I love all o fyour reccomendtaions....": **a build word**: the
  CLI's daemon moves from its held stream to the feed's page read, `GET
  /events?since=<cursor>`, at the pace of a request it already makes, in the
  next release on each line (read with the keeper as the next that is not a
  security patch in flight); never a pull on a timer of its own. #618. The
  shipped daemon holds the stream on both lines today (`src/chain_feed.rs`).
- 19:5xZ: four reorg rows for the CLI, filed as #621 (design, not built).
- 18:3xZ, to this captain: "what everyou reccomed.... god teir rnoth star",
  read to cover the recommendations then before him: make-room with five
  marks, 0.18.6 ahead of the port's reads, beta's order to the tag, #616 as
  its own PR, no yank of an earlier patch.

**The funder.** It runs only inside a gate since 18:56Z (it was left up and
held a stream for nothing): a gate starts it and stops it, so two gates never
overlap. Its copy is the published 0.18.8, each swap verified against the
release's digest; the basket is 177,265 sats after the five gates of this
stretch.

**Rows filed.** #611 (the stub-bytes answer at the pin), #612 (make-room at
the CLI's pin), #616 (the published crate packages every tracked file, this
one included: an include or exclude list, its own PR), #618 (the daemon's feed
by the page read), #619 (the served loop logs a pass's faults as a count),
#620 (a claim's pending record leaves its row before the wallet has recorded
it), #621 (the reorg rows), #623 (done in 0.18.7), #627 (beta's road at the
gate).

**The day's lessons.**

- The host's "mined" and the toolbox's "completed" are two records. A rule of
  the toolbox that reads its own record needs the host to say what its gate
  admitted, on every road the gate admits by, not only under the caller's
  word.
- A finding made by reading is decided by a test written before the fix. The
  test stays as the pin either way.
- A command that posts and then records must refuse before it posts when the
  record cannot be made (the mode with no header service, on both lines).
- A brief armed hours ahead goes stale where other lanes land in between. The
  review briefs are re-read against the line's state while the lane runs.
- A release's fragments are read for sentences the release itself makes false,
  before the assembly.
- A public summary is written from the lanes' reports as they stand, each
  number checked against its report before it is posted.
- A version that is not on the index is not named by number or date in a
  public text of this repository when its owner asks so; this file is public,
  and until #616 it is in the published crate.
- One funder and one set of test ports: a gate waits for any other gate to
  exit fully.
- In zsh a git ref and path are written `"${ref}:path"`: `"$ref:path"` applies
  a modifier to the variable.

**Open, in order.** (1) Beta: the beta.9 pin's reads and its landing by the
queue; the port of 0.18.7 and 0.18.8 (#627 with it); the release PR
0.19.0-beta.9, the gate once, the tag. (2) Night 6 at the 17:00Z slot of
2026-11-18 on the pinned commit (RELEASING 4a; it proves #607). (3) Stable:
each stable toolbox release its captain names on #386 is a patch here, pinned
the day it is on the index. (4) #618: a design read, then a lane, in the next
release on each line that is not a security patch. (5) Rows with no build
word: #604, #605, #606, #616, #619, #620, #621; bsv-tracker #45, #46, #47,
#51. (6) What the pause left: night 5's re-dispatch, #564's read lane, #590,
#591. (7) The one certificate's re-issue before 0.19.0. The keeper's seat on
3396 stays on 0.18.4 until the owner says.

## 2026-11-18 (00:30Z to 06:00Z): 0.18.9 landed, gated and published (bsv-rs =0.8.13, the toolbox =0.13.7, and the commands that post and then record), 0.19.0-beta.9 and 0.19.0-beta.10, both stable ports to 0.18.8 on beta, bsv-tracker 0.9.0-beta.10, one wrong claim of the captain's corrected, states as of 06:00Z

**Released in these hours.**

| Release | PR, commit | What it is | The gate (net cost) | crates.io |
|---|---|---|---|---|
| 0.19.0-beta.9 | 632, beta `e3290c45` | the beta.9 pins (PR 629) with #612 | 35 of 35 (2,622 sats) | 2026-11-18T01:54:35Z |
| 0.18.9 | 636, main `65ae90f1` | `bsv-rs` `=0.8.13`, `bsv-wallet-toolbox-rs` `=0.13.7` | 23 of 23 (2,185 sats) | 2026-11-18T03:41:49Z |
| 0.19.0-beta.10 | 643, beta `07d939e6` | the beta.10 pins (PR 642), the port of 0.18.7 and 0.18.8 (PR 633) | 35 of 35 (2,626 sats) | 2026-11-18T05:53:52Z |
| bsv-tracker 0.9.0-beta.10 | Calhooon/bsv-tracker#53, its beta `98397892` | the pin to `bsv-rs` `=0.9.0-beta.10`, nothing else | (its six checks) | 2026-11-18T02:59:18Z |

The run since the resume: stable 0.18.3 to 0.18.9, beta 0.19.0-beta.8 to
0.19.0-beta.10, bsv-tracker 0.9.0-beta.8 to 0.9.0-beta.10. #386 carries one
note per release.

**The beta.9 hop (PR 629, beta `e058eab3`; #612 done).** The three pins, and
the tracker's words in place of the host's two hand maps: a stored hint is the
crate's own serde form, a re-ask is shown by the crate's label, rows already
stored read as they are, and a row whose stored hints do not read is held and
reported where it was emptied in silence. Three stored shapes this host's
writer never wrote are refused (`mined` with no height, `mempool_present` with
no courier, `rejected` with no reason). Follow-ups: #630 (a held row named by
a chain event is logged and not reported), #631 (the `verdict` column is still
dropped). The audit for GHSA-33fm-jcm5-4m3m on this line: the one linking read
is `send` to the wallet's own address, now under the heap bound. The release
was cut from the pin, ahead of the port: a security hop does not wait on a
port.

**0.18.9, one patch with two pins in separate commits.** `bsv-rs` `=0.8.13`
(GHSA-j4w5-4g84-q3f4, Medium, in the key-value store's selector reads: this
CLI compiles that store in and calls none of its reads; no test changed its
answer). `bsv-wallet-toolbox-rs` `=0.13.7`: `internalizeAction` runs the
unlocking script of every input of every transaction of a received AtomicBEEF
that the BEEF does not prove, and refuses with nothing written when one does
not pass; a payment spending a coin mined before Genesis is refused as not
judged. At that pin twenty tests were refused, each by the toolbox's published
line on test fixtures; their fixtures moved to the shape it names with every
assertion kept. `tests/served_internalize_scripts.rs` serves the four refusals
and two passing shapes.

**The commands that post and then record (the captain's ruling inside 0.18.9,
in the shape of 0.18.6's).** The lane stopped, as briefed, on one finding:
`split` posts and then takes its own outputs back in through that door, so for
a coin mined before Genesis the split was posted and its record refused;
`gift-claim` has the same order. The ruling: a command that posts and then
records refuses by name before anything is posted when the record cannot be
made. `split` does not spend such a coin (nor the unmined change of a spend of
one): the hold has a reason of its own, and the other coins are spent when
they cover it. `gift-claim` checks its BEEF for that one rule before the post.
A plain `send` is untouched. Mainnet's height is bsv-rs's public constant, the
one the door reads; a boundary test through the door pins the pair. A cold
read then found that this CLI builds every wallet with `Wallet::new`, which
the toolbox gives its default chain, mainnet, so on a `--testnet` wallet the
door and the new checks judged by different heights: both checks now read the
wallet's own chain, and the release note says which chain a `--testnet` wallet
is judged by. Rows: #639 (build the wallet on the context's chain; it moves
what `getNetwork` answers on testnet), #640 (the hold's residuals, and its end
when the toolbox's door can be asked without writing).

**Beta's ports.** PR 633 (beta `5f343c43`) ported 0.18.7 and 0.18.8: its own
deciding test showed #627's road real on beta (a received coin the gate reads
as mined, spent with no word, answered 402), the fix is in beta's shape on
both of its roads, wire rows 272 to 283; #627 is closed and shipped in
0.19.0-beta.10. PR 641 ports 0.18.9: its deciding tests showed #634 real on
beta for `split` and `gift-claim`, and its cold read found a third road that
is beta's alone, `send` to the wallet's own address; all three hold now; on
beta the door judges by the store's chain word and bsv-rs publishes every
chain's height, so beta's hold carries no number of its own. PR 641 conflicted
with beta in `docs/WIRE.md` (the pin had added a section at the same anchor);
the captain rebased it onto `07d939e6` keeping both sections, and it waits on
its checks and one re-read. It rides the next prerelease.

**One claim of the captain's that was wrong, and its correction (#638).** A
lane read, and did not run, that `gift-claim` of a gift whose deposit is not
mined yet is posted and then not recorded; a peer read from tags that such a
refusal began with one toolbox release. The captain wrote on the issue, and
told the owner, that it began with 0.18.6. A read-only lane then ran the same
test on the trees of `v0.18.5`, `v0.18.6` and 0.18.9: the same answer on all
three; by its read the order is as old as this CLI's pin of the toolbox
`=0.7.6`. And the coin is not lost: both outputs of a claim pay the wallet's
own deposit key, so once the claim is mined `receive <claim txid>` and
`receive <claim txid> --vout 1` take it in (run on the 0.18.9 tree); the
command's text output already says so without the second command, and its JSON
output says nothing. #638, #620 and #386 are corrected. The Known line in
0.18.9's changelog is true and omits that recovery. The cure is the owner's to
name and nothing is started: a refusal before the post would make a claimer
wait a block, where today the claim is at least posted; the captain's
recommendation is the hint made right in text and JSON, a test of a claim of
an unmined deposit that asserts the coin is recorded (every gift test that
records uses a mined deposit; the mainnet gate has no gift scenario), then the
record held and made by the tracker pass once the claim is mined.

**Rows filed.** #630, #631 (the held row's two gaps); #634 (beta's
post-then-record roads; PR 641); #635 (the stable test of the label's strip is
answered by the hold); #637 (a test helper builds a wallet over real mainnet
services: one lane's scratch run offered a synthetic transaction, spending a
coin that never existed, to mainnet broadcasters once); #638; #639; #640.
Closed: #612, #623, #627.

**The lessons of these hours.**

- A start date for a fault comes from a run on the release before it, never
  from a read. Before saying a coin is not recorded, read where its output
  pays and try the commands that take a coin in.
- A finding made by reading is decided by a test written before the fix, on
  each line by itself: three times the stable line's road was shown real on
  beta by beta's own test, and once a third road was found that the stable
  line does not have.
- A host that builds its wallet with a constructor that takes no chain gets
  the library's default chain. One chain word per wallet, the one its door
  judges by.
- A changelog fragment never states the line's pin as a present fact ("its own
  pin of X", "no pin moves here"): a later release assembles it beside that
  release's own pin move. The release lane now reads the fragments before the
  assembly and stops on such a sentence.
- A brief that tells a lane what an issue states is checked against the issue
  before it is written.
- A test or scratch wallet never reaches a real broadcaster or explorer; every
  brief that asks for a spend in a test says so by name.
- A conflicting pull request waits for everything ahead of it and is then
  rebased once; the rebased tree is checked against the old tip by a diff of
  the two diffs.
- Free text passed through a quoted remote command carries no apostrophe; a
  chain is never started with `&` inside a foreground call; one fetch takes
  one ref into a named ref; a lease takes the full old sha.
- Two builders at most on the box, and one per captain while its swap sits
  above half: the chains read the memory gate's limit on every poll.

**Open, in order.** (1) PR 641: its checks on the rebased head, one re-read,
the queue; then #634 is closed by hand; it rides the next prerelease. (2)
Night 6 at the 17:00Z slot of 2026-11-18 on the pinned commit (RELEASING 4a;
it proves #607). (3) Waiting on the owner's word: the cure of #638, and #639.
(4) Stable: each stable toolbox release its captain names on #386 is a patch
here; its 0.13.8 (the floor to `bsv-rs` 0.8.13 alone) rides the next one, with
#635's test. (5) #618: the daemon's feed by the page read, in the next release
on each line that is not a security patch. (6) Rows with no build word: #604,
#605, #606, #616, #619, #620, #621, #630, #631, #637, #640; bsv-tracker #45,
#46, #47, #51. (7) What the pause left: night 5's re-dispatch, #564's read
lane, #590, #591. (8) The one certificate's re-issue before 0.19.0. The funder
runs the published 0.18.9 and only inside a gate (basket 169,832). The
keeper's seat on 3396 stays on 0.18.4 until the owner says.

## 2026-11-18 (06:00Z to 13:30Z): the checkpoint before the Studio's restart: nothing running, the port of 0.18.9 on beta, the stack's gate vectors read (#645), the stable gate and the store's flag (#646), where the project stands, what is next, what is left and the estimates

**The restart.** The owner restarts the Studio Mac (his word of 13:2xZ
2026-11-18: commit, push, a handoff the captains start again from, and where
the project stands overall). At 13:30Z nothing of this captain's runs: no
lane, no chain, no gate, no timer. The funder on 3320 is stopped. No pull
request is open on this repository or on bsv-tracker. The standing checkout is
clean and fast-forwarded to `origin/main` with this section. The restart loses
nothing of this captain's. What dies with it and is another's to start: the
keeper's witness seat on 3396 (the keeper's to relaunch; it stays on 0.18.4
until the owner says) and the owner's own daemons.

**Starting the captain again, in this order.**

1. Read `CLAUDE.md`, the last three sections of this file, and `cca runs
   --project bsv-wallet-cli --open` (none is expected).
2. Check that `/Volumes/Lanes` is mounted and that the box answers:
   `/Volumes/Lanes/out/bsv-wallet-cli/work/mem-gate.sh box` prints the
   builders' limit (two at most on the box, one for each captain while its
   swap sits above half; it read 0.52 at this checkpoint). The work folder
   `/Volumes/Lanes/out/bsv-wallet-cli/work` holds every brief, chain, gate and
   tag script of the run; the newest of each kind is the template for the next
   (`brief-0189*.txt`, `gate-0189.sh`, `tag-0189.sh` for a stable patch;
   `tracker/*090b10*`, `*pin-beta10*`, `*release-beta10*`, `gate-beta10.sh`,
   `tag-beta10.sh` for a hop; `brief-port-0189.txt` and `chain-port-0189b.sh`
   for a port; every new chain reads the limit on each poll as
   `chain-port-0189b.sh` does).
3. `git fetch origin main beta --tags`: main is this section's commit over
   `5ac83d93`; beta is `fd9fc949`; the newest tags are `v0.18.9` (main
   `65ae90f1`) and `v0.19.0-beta.10` (beta `07d939e6`).
4. Read #386 from its last notes. A release the bsv-rs captain or the toolbox
   captain named there after this checkpoint is the next work: a hop on beta,
   or a patch on the stable line.
5. The funder stays stopped. A gate starts it and stops it, and two gates
   never overlap. It runs the published 0.18.9; its basket holds 169,832.
6. The owner names the work. The rows that wait on his word are listed below,
   each with the captain's recommendation.

**Landed and filed in these hours.**

- PR 641 landed through the queue at 06:19Z, beta `fd9fc949`: the port of
  0.18.9. `split`, `gift-claim` and `send` to the wallet's own address refuse
  by name before the post for a coin mined before Genesis; wire rows 284 to
  290. #634 is closed by hand. It is in no published prerelease yet and rides
  the next one. Beta's tip carries everything the stable line has through
  0.18.9.
- The stack's wallet gate vectors moved (Calgooon/bsv-stack-lean `590ca1a5`,
  490 rows to 560). A read-only lane replayed the new file against beta
  `fd9fc949` in a scratch worktree: 560 rows, 554 expressed, 525 equal, 29
  differ (234 fields), 6 cannot be built. Two causes: under `allowPending:
  received` the gate offers a received coin whose creator no broadcaster has
  taken (15 rows; the stable line reads the same way), and there is no held
  door (14 rows). A gap the replay cannot see: `internalizeAction` writes no
  tracker row for a received body, so in production such a coin's creator
  reads `unknown` until it is mined; the replay plants the row each vector
  names. Filed as #645 with the order of the build: P1 the door's word and the
  take, P2 the received rule with the re-pin in the same pull request, P3 the
  held door after #621's third row. If the rule alone changed, every immediate
  spend of a received payment under the word would be refused, the mainnet
  harness's own flows among them. The pin stands at the 490-row file; a re-pin
  before the build would record 234 entries.
- #646, found while answering the toolbox captain's question (which of this
  host's flows spend a coin the store marks not spendable by accepting delayed
  broadcast: none does). On the stable line the gate's candidate read does not
  read `outputs.spendable`; #165's `lost` hold landed on beta alone. Three
  writers of this host mark a coin not spendable with no spender, each meaning
  never select: the spend guard, `reconcile-outputs --execute`,
  `cleanup-abandoned --execute`. For an action posted at once the toolbox's
  selection passes over such a coin. Under `acceptDelayedBroadcast` nothing in
  the host holds it. Reach: the served `/createAction` alone (`send`, `drain`,
  `gift-send` and `split` always post at once). READ and not run: the test
  that decides rides the next stable patch, written and run at its base before
  any pin moves.
- Read in the same hours, for the record: the served `/createAction` reads
  neither `sendWith` nor `noSendChange` (#147); the served `/signAction` takes
  the SDK's arguments whole; the host reads `sendWithResults` for the action's
  own txid alone; no test, wire fixture or mainnet scenario of this repository
  sends a batch.

**Where the project stands: completed since the resume of 2026-11-16.**

| Line | From, to | What it carried |
|---|---|---|
| stable (`main`) | 0.18.3 to 0.18.9, seven patches | each security pin of `bsv-rs` and of the toolbox on the day it was named; the gate's own findings (#627, the commands that post and then record); each gated on mainnet (23 of 23) and published |
| beta | 0.19.0-beta.8 to 0.19.0-beta.10, three prereleases | the three hops with the tracker and the toolbox; the port of every stable patch (the port of 0.18.9 is on beta's tip, after beta.10); #612; each gated on mainnet (35 of 35) |
| bsv-tracker's beta line | 0.9.0-beta.8 to 0.9.0-beta.10 | the pin to each `bsv-rs` prerelease, and the room made for the host's four types |

The owner's seven-item brief of 2026-11-16 is done. Both lines carry every
security fix published to this checkpoint. No release is half made.

**What is next, each on its trigger; nothing is started.**

| Work | Trigger | Estimate |
|---|---|---|
| The complete night on beta (the night of record at the pin; it proves #607 on a hosted runner) | a 17:00Z slot: `gh workflow run nightly.yml --ref beta -f mode=complete -f cap=14 -f window_end=20:00Z` | about three hours of hosted runners, none of ours; then one read of its scores |
| The next stable patch: the toolbox's next stable release, #635's test, #646's deciding test at the base | its captain names it on #386 | 3 to 4 hours: one builder lane, two or three reads, one gate (about 2,200 sats), the tag |
| The next hop on beta: the tracker's pin and tag, the pin lane, the release lane (it carries PR 641), the gate, the tag | `bsv-rs` publishes its next prerelease, then the toolbox follows | the tracker about 1 hour; then 3 to 4 hours after the toolbox's prerelease is on the index; one gate (about 2,600 sats) |
| The port of that stable patch into beta | the patch is published | 2 to 3 hours, one lane and its reads |
| #618: the daemon reads the feed by its page endpoint (the owner's build word of 2026-11-17) | the next release on each line that is not a security patch | 1 to 2 days: a design read, then one lane on each line |

**Waiting on the owner's word, each with the captain's recommendation.**

| Row | Recommendation | Estimate |
|---|---|---|
| #645 (the gate vectors: the received rule and the take) | build P1, then P2 with the re-pin, so that the divergences list never holds them; P3 after #621's third row | P1 about 2 days, P2 about 1 day |
| #638 (`gift-claim` of an unmined deposit posts and is not recorded at once; old; recoverable by `receive`) | the hint made right in text and JSON and the missing test on both lines; then the record held and made by the tracker pass, on beta and ported | half a day, then 1 to 2 days |
| #639 (a `--testnet` wallet is built on mainnet's chain) | build the wallet on the context's chain on both lines, with a release note (it moves what `getNetwork` answers on testnet) | half a day to 1 day |
| #646 (the stable gate does not read the store's flag) | port #165's hold to the stable line, whatever a library's selection reads | half a day, one lane |
| #621's rows | with #645's P3 | not sized |

**What is left to 0.19.0.**

- The 0.19.0 milestone holds 28 open rows (42 closed). By a read of their
  titles, not sized row by row: about 26 lane-days of building. The largest:
  #414 (the per-origin grant in the store with its prompt, about 5 days), #564
  (the browser gate beside the toolbox's permissions manager, about 3 days),
  #147, #175 and #618 (1 to 2 days each). Eight BRC-100 divergence rows take
  half a day to a day each (#117, #146, #147, #148, #149, #194, #321, #441);
  eight bugs take a quarter of a day to a day each (#118, #186, #187, #327,
  #430, #437, #483, #611); four wait on the toolbox (#194, #430, #606, #611).
- The wall clock is set by the builders on the box, not by the pool: about two
  and a half to three weeks at two builders, five to six weeks at one. Each
  hop or stable patch in between takes a builder for about three hours.
- Outside this repository: the stable releases of the three libraries beta
  pins as prereleases (their captains' estimates, not this one's).
- Before the tag (RELEASING 4): the complete night, `build-macos`, `bench` and
  `differential` read green; the one live certificate re-issued; the reverify
  read against a copy of the production store; main's `ci.yml` follows beta's
  at the cut (#491); the advisories issue of each line settled.
- After the cut: the hardening milestone holds 57 open rows (#645, #621, #640,
  #630, #631, #605, #590 and #591 among them). The stable line's milestone
  holds 9 (#604, #616, #619, #620, #635, #637, #638, #639, #646). bsv-tracker
  holds 10 open rows; the ones this captain's beta line would build, with no
  build word: #45, #46, #47, #51.
- What the pause of 2026-11-04 left and is not picked up: #564's read lane,
  #590, #591.

**The lessons of these hours.**

- A question about this host's flows is answered on both lines, each by
  itself: the lines differ where a fix landed on one alone (#165).
- A record that means never select is held by the host's own gate, by name,
  and not by what a library's selection happens to read in one mode.
- The standing checkout is fast-forwarded when a HANDOFF section lands: a
  captain's start reads this file from the working tree, and the tree was 50
  commits behind.
- A night is dispatched by hand at its slot. A restart in the afternoon moves
  it to the next day's slot and loses nothing.

## 2026-11-27 (19:50Z) to 2026-11-28 (04:10Z): the lines' rule and its two checks landed on beta, HANDOFF.md moved to beta, the hermetic job's runner pinned, #638 built and landed, #645's door built and held for a fix, #646 decided by a run, the stable roll-up 0.18.10 in preparation, the tracker's #51 begun, the line plan, states as of 04:10Z

**Where this file lives now.** From PR 651 (beta `cfd1979c`) HANDOFF.md lives
on `beta` and lands there as a docs-only pull request through the queue
(RELEASING.md, point 19). A captain's start reads `git show
origin/beta:HANDOFF.md`, its last sections, and `cca runs --project
bsv-wallet-cli --open`. The standing checkouts sit on `beta`. `main`'s copy
stops at the entry of 2026-11-18 and is replaced at the cut.

**The owner's words of these hours** (each is on the stack's rulings page,
`docs/RULINGS-2026-10-12.md` of Calgooon/bsv-stack-lean, under its date).

- 2026-11-18, the lines: "the whole point of beta is so we can go fast.. and
  then only merge into main once.. it seems like we doin this back and forth
  all th etime". The rule that follows is RELEASING.md's section "The
  direction rule": every change is born on beta; main takes a quick fix of six
  classes by `git cherry-pick -x`; quick fixes travel in roll-ups; a
  prerelease is cut from beta's tip; beta merges into main once, at the cut,
  on his tag.
- 2026-11-27, the resume after nine days: his yes on #645 (the door's word and
  the take, then the received rule with the re-pin), on #638 and on #639, all
  on beta; #646's class to be said by a run; the tracker's rows ahead of this
  repository's own (its #51 against the header service's journals, its #47
  before 0.9.0).
- 2026-11-27, the pace: "we wanna make the most of whta we have.. but we dont
  wanna overlaod the system ya know.. like steady work". One builder and at
  most three other lanes for each captain, one launch at a time, a builder
  only when the host's memory and load allow it.
- 2026-11-27, the standard for a decision: "understand what god tier north
  star is.. understand whta the refence does.. and understadn this is bsv.. we
  love zero conf.. we love proudcts.. and users.. and pseed.. and efficinety
  and reliablity .. and maintainblity". And on 2026-11-28: "we dont alayws
  have to match the reference.. [...] think of like trade and alice and bob":
  a decision says what the reference does at its head that day, and whether
  this stack matches it (a primitive two stacks must share to trade) or
  differs on purpose, with a witness.
- 2026-11-28, "yes to all": beta merges into main by ONE merge commit at the
  cut (main as parent 1 of that commit, prepared on a cut branch from beta's
  tip); and a received payment a broadcaster took is spendable at once by
  default at the cut: `allowPending: received` is no longer what a caller must
  ask, and the hold becomes the host's setting (#659).
- 2026-11-28, the night: the stack's keeper rules for the captains through the
  night and logs each ruling (`docs/handoff/night-rulings-2026-11-28.md`
  there). Not the keeper's to decide: a publication, a tag, a machine setting,
  money, a change to a ruling the owner gave himself.

**Landed.**

| Pull request | Commit | What |
|---|---|---|
| 655 | beta `1d5536ee` | `e2e-hermetic` runs on `ubuntu-24.04` until the Playwright bump (#654). Since `ubuntu-latest` became ubuntu-26.04 the job failed at its browser install on every pull request, and it is a required check |
| 658 | beta `88843dca` | the tests of the hold on a coin the store marks not spendable (#646): the signed form under delayed broadcast, the action posted at once, the spend guard's hold, the served road; wire row 291 |
| 657 | beta `52977cbc` | `url` 2.5.9 in both locks (RUSTSEC-2026-0592; #648) |
| 652 | beta `eee632ef` | #638: `gift-claim` of a gift whose deposit is not mined yet says what happened in text and in JSON, and the claim's record is held from the post and made by the tracker pass once the claim is mined. #638 is closed; the read's rows are #662 |
| 651 | beta `8dcf8efe` | the debt of the direction rule: HANDOFF.md whole and `advisories.yml` brought to beta once |
| 653 | beta `1475e371` | the direction rule: `.github/workflows/lines.yml`, `.github/ci/lines.sh`, `.github/ci/test_lines.py` (the checks `main-in-beta` and `beta-born`), RELEASING.md, the documents |
| bsv-tracker 55 | its beta `e59ce3c3` | #51, lane 1 of its plan: `src/doubts.rs`, the state and the reducer of a host's doubts, 53 cases from the stack's own rows; its rows are bsv-tracker #57 |

**#646, decided by a run on the tree of v0.18.9: a wrong coin verdict.** A
coin the store marks not spendable with no spender is offered by the stable
gate. Under `acceptDelayedBroadcast` it is allocated, a signed transaction
spends it, and the monitor's send pass posts it; posted at once it is refused
for funds and the refusal does not name it. The road is `POST /createAction`
on `daemon`; `send`, `drain`, `gift-send` and `split` post at once and do not
reach it. `reconcile-outputs --execute`, `cleanup-abandoned --execute` and the
spend guard write that record. The stable line takes beta's hold (#165, beta
commit `496a245`) by `git cherry-pick -x`, with the tests of PR 658.

**The stable roll-up 0.18.10, in preparation** (a lane on the box since
03:38Z; nothing is pushed before every check has run on the prepared tree):
the hop to `bsv-rs` `=0.8.14` (ten advisories; the note is on #386); the hop
to `bsv-wallet-toolbox-rs` `=0.13.9` (not the version alone: by its notes the
change selection takes only a spendable coin, a sent `noSend` action's change
becomes spendable, `sendWith` and `abortAction` change, and one index is built
at the open after the upgrade); the lock move `url` 2.5.9; the pick of the
hold with its tests; the version commit. Then two cold reads, the landing on
main, ONE mainnet gate, and the tag, which waits for the owner's word. After
the tag: the link on beta (RELEASING.md, point 14).

**PR 656 (#645, the door's word and the take) is built and HELD for a fix
round.** A received payment's creator now gets a tracker row at the door
(`built`), the door's own post is fed as the take (`announced`), a courier's
sighting is fed as presence, and an existing store's received payments hear
their take on the pass. Two cold reads: one found no class finding; one found,
by reading, that the host takes a received request's status `unmined` as a
broadcaster's acceptance, where the wallet library can write that status with
no post made (a subject whose own proof cannot be confirmed; the merge of a
`noSend` transaction). The captain's ruling: the take's source is settled by a
run and read only from a record a broadcaster produced for that transaction,
before this lands, because #659's default rests on that word. The received
rule itself (P2) waits for the stack's vectors under the new default.

**The payer's second call (#147).** `POST /createAction` drops `sendWith` and
`noSendChange` on both lines. The reference's paying client, in its SDK from
4.1.0, prepares a payment with `noSend` and then submits it with a
`createAction` that names only `sendWith`; at this host that call becomes an
empty action: a transaction nobody asked for is made and posted and a fee is
spent. Ruled in the night (the keeper, option (a)): this host refuses by name,
before anything is built or posted, a `createAction` naming a non-empty
`sendWith` or `noSendChange`, until the wallet answers the call; the refusal
says the prepared payment was not sent, is still reserved and can be aborted;
the host never aborts for the payer. On beta it becomes the pass-through when
the wallet library's prerelease answers the call; on the stable line it ships
in the roll-up after 0.18.10 and stays until the cut.

**The line plan** (asked of every captain on 2026-11-27; this captain's page
is on the lane volume, `line-plan-2026-11-27/LINE-PLAN.md`). The debt of main
against beta is five small items; one blocks the cut (#650). bsv-tracker's
0.9.0 keeps #51, #47 and the tenth word `handed` (its #56): about 4.9
lane-days. This repository's 0.19.0 keeps 14 to 16 lane-days that are sized,
and up to 13 more by title that the remaining triage may move. At one builder:
the tracker's rows about 2026-12-01, this repository ready for the cut between
2026-12-10 and 2026-12-19, both estimates.

**The builder's queue, one at a time:** the roll-up 0.18.10; the refusal of
#147; bsv-tracker #51's test of record against the header service's two
journals (private to the estate; nothing of them is committed); its keyed
splits (the stack's cut 1f); the fix round of PR 656; #51's depth functions
with the spend depth as a field of the tracker's parameters. Each ends with
one cold read under the rule's point on reads (a finding stops a landing on
beta only when it is one of the classes; every other finding is a row), the
landing, and one issue for the read's rows.

**Rows filed.** #650 (beta pins no answer for an ancestor carried by txid
alone beside a BUMP that proves it; it blocks the cut), #654, #659, #660 (the
host's side of `handed` and of the return of a conflicted payment), #661 (the
callback door's 200 to a mined word with no path), #662; bsv-tracker #56 and
#57. Commented: #147, #637, #646; bsv-tracker #47 (before 0.9.0; its milestone
is back). Closed: #638; bsv-tracker #20 (carried since 0.7.0).

**Waiting on the owner.** (1) The tag of 0.18.10, once its gate has passed.
(2) `main-in-beta` added to beta's required checks: it is ready, the check
read green on PR 653's own run, on its queue group and on the push. (3)
`beta-born` added to main's required checks, after the pick of the checks into
main. (4) His word on bsv-tracker's `main`: the rule's pick there. The pick of
the checks and RELEASING.md into this repository's main follows the roll-up,
so that the roll-up's branch stays up to date with main.

**The lessons of these hours.**

- Ten lanes launched three seconds apart, by each of five captains, filled the
  box's queue of new connections. One launch at a time, 25 seconds apart, a
  launch that dies at once retried with a growing pause; a waiting builder
  reads its host once per attempt.
- A pull request opened before a workflow fix landed keeps running the old
  workflow: its merge ref is not refreshed by a reopen. An empty commit on its
  head refreshes it, and the queue's rebase drops that commit.
- A storage or a wallet built in a test with no services set reaches the real
  default services. Two lanes have each posted one synthetic transaction to a
  real broadcaster that way (no sats; #637). A brief now asks for the proof,
  by file and line, that a new test's services are the mock, before it is run.
- What a client "does after a refusal" is read at the reference's head before
  it is written into a brief: the captain's sentence that the paying client
  aborts its prepared payment was wrong, and the keeper's read corrected it.
- A status word is not a record of a post. The take is read from what a
  broadcaster produced for that transaction.
- A captain's seat spends its own account: this seat ran out for six hours of
  the night. The pool is read at the start of a day and before a lane.

## 2026-11-28 (04:10Z to 11:10Z): the stable roll-up 0.18.10 landed and gated (its tag is the owner's), the direction rule on both lines, the refusal of `sendWith` (#147), a broadcaster's refusal read as a hint, prepared actions listed, #645's door landed, #639 landed, bsv-tracker's #51 whole on its beta, the offer rule's plan revised, states as of 11:10Z

**In one paragraph.** `main` carries 0.18.10, landed and gated, not tagged:
the tag is the owner's. `beta` is at `0d425dea` with five more pull requests
of this window. bsv-tracker's `beta` is at `51ce7a24` with every planned lane
of its #51; its next prerelease's release pull request is queued and its tag
is the owner's. One builder runs at a time (the owner's pace rule); it is
building lane 1 of the offer rule (#659). Three design reads run beside it. No
pull request of this captain is open on either repository.

**Landed.**

| Pull request | Commit | What |
|---|---|---|
| 664 | main `03ba8fd2` | the stable roll-up 0.18.10: the hop to `bsv-rs` `=0.8.14` (ten advisories), the hop to `bsv-wallet-toolbox-rs` `=0.13.9`, `url` 2.5.9 in the lock (RUSTSEC-2026-0592), the gate's hold on a coin the store marks not spendable with its tests (#646), the version commit, the README's front page |
| 668 | beta `e8ab3ca3` | the link of 0.18.10 into beta (RELEASING.md, point 14) |
| 669, 672 | main `41f12819`, `0d0b5d8b` | the direction rule on `main`: the two checks and RELEASING.md, picked from beta; `main`'s RELEASING.md is beta's byte for byte |
| 671 | beta `27ae8a24` | RELEASING.md's point 21 (the default branch's copy of a workflow) reads "proposed, not yet ruled": no pick is made under it before the owner's word |
| 670 | beta `bdee8e26` | #147: `POST /createAction` refuses by name, before anything is built or posted, a call naming a non-empty `sendWith` or `noSendChange` (501 `SEND_WITH_NOT_SUPPORTED`); the prepare with `noSend` is answered as before; the host never aborts for the caller |
| 675 | beta `504240ff` | a broadcaster's refusal of a re-post is a hint and never the node's verdict; a retire needs the definitive absence from three providers; a fault is never counted as an answer |
| 677 | beta `f14f30b9` | #673: `actions` marks a prepared, unsent action, `actions --prepared` lists them with their age and the coins they hold, `abort-action` frees one |
| 679 | beta `8470b7dc` | #645, P1: a received payment's creator gets a tracker row at the door (`built`); a take is read only from the broadcast memory's row, which names the broadcaster, never from a request's status; a courier's sighting is presence. It replaces pull request 656, closed |
| 681 | beta `0d425dea` | #639: a wallet is built on the context's chain, so a `--testnet` wallet's `getNetwork` answers `testnet` and its door, its holds and its wallet agree; a store of the other chain is refused by name at open |
| bsv-tracker 58 | its beta `3e792c19` | the direction rule and its two checks on the crate's beta |
| bsv-tracker 59 to 63 | its beta `b271a23f`, `3b8bcae1`, `83245e88`, `32b27d11`, `51ce7a24` | #51: the test of record over the header service's two journals (private to the estate; nothing of them is committed; skipped when its two variables are unset), the keyed splits and the bound on `Params`, the effective depth with the guard, the out host and the snapshot, 31 properties each named for its Lean theorem, `docs/DOUBTS.md` with the README's compiled example and one paragraph for hosts |

**The stable roll-up 0.18.10.** Every required check ran on the prepared tree
before the push; two cold reads; landed on `main` at `03ba8fd2`; ONE mainnet
gate: 23 of 23, net cost 2,170 sats. Not tagged and not published: the tag is
the owner's (`work/tag-01810.sh` on the lane volume takes the commit, the
gate's record and the advisories clause). After the tag: the funder moves to
the published 0.18.10 and #646 is closed by hand. The commits above `03ba8fd2`
on `main` are the direction rule's picks; the tag goes on `03ba8fd2`.

**The next stable roll-up (not started).** By pick from beta: the refusal of
#147, the commits of pull request 675, and #673. Every check on the prepared
tree before the push, one gate, then the link.

**bsv-tracker.** #51's planned lanes are all on its beta; its rows left by the
reads are on its #57. Next: the release pull request of the prerelease that
carries #51 (the version commit, the README's lead made true of it; the
`bsv-rs` requirement does not move), then the owner's tag. A host takes it by
building `Params` with `Params::new` (this repository: two literals in
`src/tracker_host.rs`). After it, before 0.9.0: the tenth word `handed` (its
#56) and the recheck of `conflicted` (its #47), sharing one step of the
compact form's version; their build plan is being written.

**The offer rule under the cut's default (#659, with #645's P2).** The plan is
revised against the stack's one function and its vectors (1,314 rows, one
deciding column, `offerable_one`): `line-plan-2026-11-27/p2-plan-v2.md` on the
lane volume. Modelled, not replayed, beta's gate differs today on 22 rows on
the offer (18 received coins a broadcaster took; 4 of our own change with no
tracker row). Five lanes before the cut, 2.0 lane-days: L1 the create door
writes `built` when the wallet signs its own action (building now); L2a the
setting `SPEND_RECEIVED` (`taken` by default, `hold`), the gate's exhaustive
match, the replay against `offerable_one` and the re-pin at zero divergences;
L2b the order and the wallet's record; L2c the callers, the harness and the
documents; L3 the mark for a payment over an unproven ancestor. Three lanes
after the cut (the `noSend` conjunct, a contested coin, the lineage's release
of a lock). The stack's keeper answered the plan's eight questions; the
answers are in the captain's record and go into each lane's brief. The notes
of the cut owe three sentences: what an upgraded store's received payments
read as (held until mined where no take was recorded; nothing is posted
again); that a coin freed by a dead parent stays locked until a later pin;
that this host offers a contested coin until its row lands.

**#682 blocks the cut.** Found by the lane and both cold reads of pull request
681, read and not run: a testnet store made before the chain word was recorded
reads `main`; it is now refused with `--testnet`, the refusal tells its owner
to run without the flag, and no command repairs it. Its lane: the test that
decides, the refusal's text for that case, a repair command with a dry run by
default, and the same check in `init` and `ui`.

**The 0.19.0 milestone holds nine rows:** #147 (the pass-through of
`sendWith`, when the wallet library answers the call), #175, #194, #607, #618,
#650, #659, #660, #682. #639 and #638 are closed. Sized: about 15 to 17
lane-days at one builder, an estimate; #660's second half is being designed
and may move the figure.

**In flight at 11:10Z.** The builder: lane 1 of the offer rule, on the box.
Queued behind it: bsv-tracker's release pull request. Three design reads, no
builder: #660 (the host's side of `handed` and of the return of a conflicted
payment), bsv-tracker's #56 and #47, and a host setting whose design is
private until it is built.

**Rows filed.** #666, #667, #673, #674, #676, #678, #680, #682; bsv-tracker
#57 (commented with each lane's rows).

**Waiting on the owner.** (1) The tag of 0.18.10 on `03ba8fd2`. (2) Two
settings by his hand on this repository: `main-in-beta` required on `beta`,
`beta-born` required on `main`; and the same two with `enforce_admins` on
bsv-tracker's `beta`. (3) His word on the pick of the rule into bsv-tracker's
`main`. (4) His word on RELEASING.md's point 21. (5) One private matter of
2026-11-28, told to him directly, and with it the default of one host setting
on the stable line. (6) Two rows moved after the cut that had a ruling of his
behind them: #414's last lane (the retirement of the `ALLOWED_ORIGINS` seed)
and #564. (7) The complete Nightly at a 17:00Z slot, not armed. (8) The tag of
bsv-tracker's next prerelease, once its release pull request has landed. (9)
The daemon on port 3322 has not run since the restart of 2026-11-18; this
captain never touches that port.

**The lessons of these hours.**

- A launcher's test for "is a builder of mine running" was written with two
  shell globs; in zsh an unmatched glob aborts the test and it failed open, so
  two builders overlapped twice. The test is a `find` now, and the lock is
  read once per attempt.
- A launcher that takes a lane's status from the opening line of its REPORT
  misses a status line written in bold. The REPORT itself is read before a
  lane is called failed.
- A row a lane leaves is read against rule 7 before it is filed: #682 arrived
  as one of three "rows left" and blocks the cut.
- A pull request ported onto a moved base can meet a conflict of meaning that
  no merge tool shows (two pull requests each changing what one enum's arm
  returns). The lane stops and the captain says which behaviour stands; the
  continuation is a lane of its own.
- A sentence in a ruling about what callers do is checked against the recorded
  consumers before it is built: the recorded payers of the apps prepare with
  `noSend` and never ask for a send, which withdrew a refusal at the prepare.
- The hour written beside an entry is read from the clock at that moment,
  never carried from the entry above it.

## 2026-11-28 (11:10Z to 14:45Z): the create door's word and two hardening changes landed, bsv-tracker's next prerelease is ready for its tag and its tenth word is on its beta, bsv-rs 0.8.15 (six advisories) and the stable roll-up 0.18.11 in preparation, the offer rule's second lane built and held, three design reads, states as of 14:45Z

**In one paragraph.** `beta` is at `bc30b30a`. `main` is unchanged since the
entry above: 0.18.10 is landed and gated at `03ba8fd2` and waits for the
owner's tag. `bsv-rs` 0.8.15 reached crates.io at 13:11Z with six advisories;
the stable roll-up 0.18.11 (the hop to it and three class fixes, prepared pick
by pick) is the builder's lane now. bsv-tracker's `beta` is at `69c869d3`; its
prerelease 0.9.0-beta.11 is ready for the owner's tag on `88d13e10`, which is
below the tip. One pull request of this captain is open, 690, held.

**Landed.**

| Pull request | Commit | What |
|---|---|---|
| 684 | beta `9e6dd2dc` | #659, lane L1: every action this wallet signs is `built` from its signing and `announced` once a broadcaster took it, on every road (the served `createAction` and `signAction`, `send`, `drain`, `split`, `gift-send`, the respend's replacement; a `noSend` action and a delayed one too). No offer moves with it. Its rows are #686 |
| 687 | beta `538a8e2d` | #660, lane H13, the audit of every mark that takes a coin out of offer: `reconcile-outputs` and the respend's settle read a stored transaction only when its bytes hash to its txid; the commands that ask the wallet library for a coin's spender have a test of the answer they move a coin on. Its rows are #688 |
| 689 | beta `bc30b30a` | tests only: the receive door refuses a sender key whose leading byte is no compressed key's, pinned by this host's own validator words. The stable line picks it ahead of its hop to `bsv-rs` 0.8.15, which changes the key library's words for such a key |
| bsv-tracker 64 | its beta `88d13e10` | the release pull request of 0.9.0-beta.11: the version commit and the README's front page; it carries its #51 whole. The tag is the owner's and names this commit |
| bsv-tracker 65 | its beta `69c869d3` | its #56, lane 1: the tenth word `handed`, the acts `HandOver`, `Discharge`, `EndHold`, the re-ask `Reannounce`, and version 2 of the compact form (version 1 still reads) |

**bsv-rs 0.8.15 and the stable roll-up 0.18.11.** The note for dependents is
on #386. For this repository's stable line it is the version alone, and one
test's expected words move (the key library's own text inside a served
refusal). A hop commit may hold no test (RELEASING.md, point 12), so that
test's row was born on beta (pull request 689) and is picked ahead of the hop;
ruled by the stack's keeper as the road for every such case: a row born on
beta that pins this host's own words, never a dependency's. The roll-up
carries: that pick; the hop to `bsv-rs` `=0.8.15` (the wallet library's pin
does not move: its requirement admits it); and the fourteen picks a read lane
tried on `main` and resolved, kept as a bundle on the lane volume: the refusal
of `sendWith` (#147), a broadcaster's refusal read as a hint (pull request
675), prepared actions listed and freed (#673). On the stable line
`tracker-tick --json` keeps its key `verdicts`. Every check runs on the
prepared tree before the push; then two reads, the landing, one mainnet gate,
the link on beta, the owner's tag. The prerelease line has no `bsv-rs`
prerelease newer than the one it pins on crates.io, so nothing moves on beta
for it yet.

**The offer rule, lane L2a: built, held.** Pull request 690: the setting
`SPEND_RECEIVED` (`taken` by default, `hold`), the gate's one rule per coin
kind and creator word, and the re-pin of the gate vectors to the stack's file
of 1,314 rows (1,252 expressed, 62 not, 0 divergences under both settings).
Two required checks are red: `vectors` (the workflow greps the old count of
rows) and `e2e-hermetic` (the hermetic funder's seed coin arrives with a proof
the hermetic world does not let the wallet confirm, reads `built`, and is held
by the new rule; no scene has run under the new default). The captain's
ruling: the rule stands and the harness is made true of a real mined coin; a
port and fix round follows as a new pull request from beta's tip and 690 is
closed then.

**New rows on the cut's milestone.** #682: a testnet store made before the
chain word was recorded reads `main` and is refused with `--testnet`; a repair
command, the refusal's text, and the same check in `init` and `ui`. #685: the
spend guard reads the tracker's effective depth (the stack's 28.18.1 (b)); it
waits on the pin of bsv-tracker's prerelease that carries the doubts. The
milestone holds ten rows: #147, #175, #194, #607, #618, #650, #659, #660,
#682, #685.

**Design reads done** (each a page on the lane volume under
`line-plan-2026-11-27/`; each summarised on its issue): #660 (`d660-plan.md`:
one wrapper around the services object the host gives every `Wallet` and
`Monitor` writes the hand-over ahead of every post; thirteen lanes before the
cut, six after); #618 with #685 (`d618-plan.md`: the pull rides the served
pass's own tip read; no timer of its own, with the pass off the page is pulled
at use; the header service's captain's answers on its feed are written in);
bsv-tracker's #56 and #47 (`tracker-56-47-plan.md`: one machine with a mode,
the latch the default; five lanes).

**The builder's chain** (one builder at a time; bsv-tracker's lanes and this
repository's alternate, classes ahead): the roll-up 0.18.11; then lanes of
both repositories on the rule of proof `bsv-rs` 0.8.15 enforces in its
verifier (BRC-237's condition for a transaction of exactly 64 bytes; their
detail stays in the captain's private record until they land); the port and
fix round of the offer rule's lane L2a; #682; bsv-tracker's tests of record
for `handed` and its lanes for #47; #618's pull.

**For the next pin of the wallet library's prerelease.** Its captain's check
of this repository's beta against its line's tip names twenty recorded answers
of this repository's tests that move at that pin, and one change this host
makes with it in `receive`, `fund` and `sync`. The table is in the captain's
record (`work/dependents-21-2026-11-28.md` on the lane volume).

**Waiting on the owner.** (1) The tag of 0.18.10 on `03ba8fd2`. (2) The tag of
bsv-tracker's 0.9.0-beta.11 on `88d13e10` (its `beta`'s tip is past that
commit and must not be the one tagged). (3) One word for one host setting on
the stable line, with the private matter it belongs to; its design, tried by a
break read before any build, is in the captain's private record. (4) Whether
two private matters are advisories. (5) #618 reaches the stable line at the
cut and not as a patch before it: recommended yes. (6) The two required checks
on each repository, and RELEASING.md's point 21. (7) His word on bsv-tracker's
`main` (the direction rule's pick, the front page, and one added constructor).
(8) The complete Nightly at a 17:00Z slot, not armed.

**The lessons of these hours.**

- One line of script emptied a plan file on both hosts: a file opened for
  writing in the same expression that reads it is truncated before it is read,
  and the copy to the other host followed the failed edit in the same command.
  Read, build the new text, write a temporary file and rename it; join an edit
  and the copy after it so that the copy runs only on success; refuse to copy
  a file of size zero.
- A design is tried by a break read before it is built when it changes what
  happens to coins: the break read of one setting found seven changes and two
  sentences written for the owner that claimed too much.
- A pull request's text is read against its tests by the cold reads: one said
  three commands "each have a test" of a check that the wallet library makes
  and the tests only plant its answers; it was corrected before landing.
- A lane that stops at its bound with red checks reports "blocked" and its
  pull request is held, never queued: the next lane ports it onto beta's tip
  as a new pull request.
- The clock is read by a command at each entry; three entries of the record
  carried an hour ten to twenty minutes ahead before that was made the habit.

## 2026-11-28 (14:45Z to 17:50Z): the stable roll-up 0.18.11 landed and gated (both stable tags wait for the owner), the direction rule gains an item, builders go by the gate, RELEASING.md's point 21 ruled, bsv-tracker measures a transaction's length, states as of 17:50Z

**In one paragraph.** `main` is at `17a25655`: the stable roll-up 0.18.11,
landed at 17:44Z and gated once on mainnet (23 of 23, net cost 2,170 sats).
Neither 0.18.10 (`03ba8fd2`) nor 0.18.11 is tagged: the tags are the owner's,
0.18.10 before 0.18.11. `beta` is at `9d984f74` with the link of 0.18.11.
bsv-tracker's `beta` is at `bd95b1e3`. Three builders of this captain run at
once now, by the hosts' gate. One pull request of this captain is open: 690,
held for its port and fix round.

**Landed.**

| Pull request | Commit | What |
|---|---|---|
| 693 | main `17a25655` | the stable roll-up 0.18.11, seventeen commits: the pick of beta's test row for a sender key led by `05` (ahead of the hop: a hop commit holds no test); the hop `bsv-rs` `=0.8.14` to `=0.8.15` (six advisories; the wallet library's pin does not move); three picks of pull request 670 (#147: the served `/createAction` refuses a non-empty `sendWith` or `noSendChange` by name; `/signAction` hands its arguments to the wallet as before); six picks of pull request 675 (a broadcaster's refusal is a hint; a retire needs the definitive absence; a fault is not an answer; `tracker-tick --json` keeps its key `verdicts`); five picks of pull request 677 (#673: prepared actions listed and freed); the version commit |
| 695 | beta `9d984f74` | the link of 0.18.11 (RELEASING.md, point 14) |
| 694 | beta `4ac1c5d0` | RELEASING.md's point 21 (the default branch's copy of a workflow takes a change by a pick, in a pull request of workflow files alone) is ruled, by the owner's word of 2026-11-28 |
| bsv-tracker 66 | its beta `bd95b1e3` | a transaction's length measured on the tracked state and kept as the last field of version 2 of the compact form; a state measured at exactly 64 bytes refuses every proof (BRC-237's condition: the rule `bsv-rs` enforces in its verifier since 0.8.15) |

**The roll-up 0.18.11, as it went.** A read lane had tried all the picks on
`main` and resolved them; the builder stopped where its brief told it to, at
one picked test, and the captain ruled it: this line's pinned wallet library
writes a prepared (`noSend`) action's change not spendable until it is sent,
so on this line `balance` counts neither the coin a prepared payment holds nor
its unsent change (by run: 0 while prepared, 98,962 once sent, 100,000 after
`abort-action`); the picked test and words were resolved inside their picks to
say so. Two cold reads said fix; a fix round added, inside its pick, a test
that drives the `createAction` handler itself for the refusal (planted: red
with the call removed), scoped the section's sentences and restored a commit
message that had lost a line (a line of a commit message that begins with `#`
is stripped by git's default cleanup). Two more reads: one said merge; the
other asked two sentences of the pull request's body; two sentences were added
to the section by an amend of the version commit alone (an entry of the
`verdicts` list for a refusal that names a double spend reads `double_spend`
where it read `conflicted`; a key that opens with the byte `05` is refused
where it was read before). Then the landing, the gate, the link.

**For the owner's two tags, in this order** (each script checks its commit and
its pins, pushes the annotated tag, watches the release run and reads the
index; both are on the lane volume under this captain's `work/`, with copies
on the internal disk under the checkout's `.cca/backup-1128/`): `tag-01810.sh
03ba8fd2 "23 of 23, net cost 2,170 sats" "ten advisories of bsv-rs 0.8.14"`,
then `tag-01811.sh 17a25655 "23 of 23, net cost 2,170 sats" "six advisories of
bsv-rs 0.8.15"`. 0.18.10's release body opens with one sentence: it does not
yet pin the `bsv-rs` version that fixes GHSA-jjhc-7hvh-c3hm, and 0.18.11
follows with it. After the tags: the funder moves to the published 0.18.11,
and #646 and #673 are closed by hand.

**The owner's words of these hours** (verbatim on the stack's rulings page,
under 2026-11-28). "I like the rcccomendation.... how we doin overall man..
and is tehre anyting we can do to speed it up", and "I like your
rreccomendaitons": read by his rule of 2026-11-17 as a yes to each
recommendation then before him. For this repository: hold is the default for a
refused payment that a seller may still hold, on beta and on the stable line
(the setting is to be built; the stable tag for each host stays his click);
RELEASING.md's point 21 is ruled; the two stable tags as a pair. For every
seat:

- **Builders by the gate, not a count** (it replaces "one builder a captain"):
  a builder starts on either host whose gate reads ok; at most three of a
  captain's at once; two builder launches five minutes or more apart; a hold
  is a hold. Other lanes as before: three, 25 seconds apart.
- **A new item of the direction rule** (to be written into RELEASING.md on
  both lines): a change to what a library's verdict says to its callers
  reaches a stable release only after each dependent has run it at its own
  door, the run ending in the rows that door stores (against the prerelease on
  the beta line; against the prepared tree on the stable line); an emergency
  fix never carries such a change and never waits for one.

**New on the cut's milestone.** #692: a payment retired later than the refusal
handler keeps its row in the origin's spending tally, so the month counts a
spend that never happened (it fails closed); with the next pin of the wallet
library's prerelease. The milestone holds eleven rows: #147, #175, #194, #607,
#618, #650, #659, #660, #682, #685, #692.

**In flight at 17:50Z.** Builders: on beta, a check this host makes ahead of
the wallet library's doors for BRC-237's rule, with a helper where this host
builds a proof for the tracker (born on beta; it rides the stable roll-up
after 0.18.11); #682, the legacy testnet store's repair; and on bsv-tracker's
beta the two constructors of a proof (from a transaction's bytes; from a
length the host states). Queued behind them by what each needs landed: the
port and fix round of the offer rule's lane L2a (pull request 690),
bsv-tracker's length properties and its tests of record for `handed`, #618's
pull. Owed: bsv-tracker's two lanes for #47 and its page; the hold setting's
lanes; the offer rule's lanes L2b, L2c and L3; the pin of the wallet library's
next prerelease, whose list is in the captain's record.

**The lane volume.** The Studio's lane volume dropped from about 17:00Z to
17:04Z. Nothing was lost; one builder's local output file was dead after it,
and its report was read from the box's own record of the lane (`cca runs
--show <lane>` on the host that ran it). This profile's project folder and
`$TMPDIR` are links into that volume, and so is `~/bsv/targets` on both hosts.
The builders' gate script has a copy on each host's internal disk
(`~/bsv/bsv-wallet-cli/.cca/mem-gate.sh`), and this captain's launchers,
briefs and reports are copied under the same folder.

**The lessons of these hours.**

- A lane that ends blocked writes a report too: a queue that starts the next
  lane when a report file exists starts it after a blocked one. Markers are
  files the captain writes at a landing.
- A cold read's brief is written for the pull request it reads: the launcher
  for a stable read carried the text of the roll-up before, and both readers
  had to transpose it. It now refuses to run without that pull request's own
  description and stances.
- "On the internal disk" is read, not assumed: print the real path and `df`
  it. A folder named for the internal disk was a link into the volume that had
  just dropped; another captain caught it within minutes.
- A run at a door outranks a read of it. A ruling made on a reading of what a
  door would do with a new library version was withdrawn within the hour when
  the door was run, on the prepared tree, with its rows.
- A sentence about a dependency that its published notes do not say is written
  about this host's own test instead.

## 2026-11-28 (17:50Z to 22:30Z): 0.18.10 and 0.18.11 released under the owner's standing word, three required checks added, the feed read by its page route (#618), bsv-tracker's measured length through its third lane, the builders' rule corrected, states as of 22:30Z

**In one paragraph.** Both stable patches of the day are published: 0.18.10
(tag `v0.18.10` on `03ba8fd2`, crates.io 21:57Z) and 0.18.11 (tag `v0.18.11`
on `17a25655`, crates.io 22:08Z). The captain tagged them, on the owner's
standing word of this evening. `main` is at `441c2330`, one documents pick
above the 0.18.11 tag. `beta` is at `2a14be32`. bsv-tracker's `beta` is at
`ec9380de`. No builder of this captain runs; two pull requests into beta are
open and held (690 and 697).

**The owner's standing word (2026-11-28, given in the keeper's window and
confirmed by him in this captain's own).** A captain tags, publishes and
deploys by itself when all of this holds: it is a stable patch or a prerelease
and not the cut; every required check, the captain's reads and the door runs
of the direction rule's item 11 are green on the exact commit; for production,
it ran on beta with a real paid read or a green gate, has no migration and no
new scheduled job, its rollback is named, and it goes one Worker at a time;
for an advisory, its fix is already in a released version of every affected
line; adding a required check is the captain's, removing or weakening one is
not. After each act, one line to him: what, version, commit, how to undo.
Still his, asked before: the cut; any migration, new scheduled job or deletion
of data; money; anything published under his name outside these repositories;
machine or launcher settings; anything that changes a ruling of his. A word of
his carried by another session is put to him in the captain's own window
before anything that cannot be undone moves on it.

**Done under it.**

| What | Where | The undo |
|---|---|---|
| 0.18.10 released | tag `v0.18.10` on `03ba8fd2`; crates.io 2026-11-28 21:57Z; the release page with three binaries; its body opens with one sentence: it does not yet pin the `bsv-rs` version that fixes GHSA-jjhc-7hvh-c3hm, and 0.18.11 follows with it | `cargo yank --version 0.18.10 bsv-wallet-cli` and a patch above it; a published version is never unpublished |
| 0.18.11 released | tag `v0.18.11` on `17a25655`; crates.io 2026-11-28 22:08Z; the release page with three binaries | `cargo yank --version 0.18.11 bsv-wallet-cli` and a patch above it |
| `main-in-beta` required on `beta`; `beta-born` required on `main` | this repository's branch protection: each list read at that moment, the one context added, read back, nothing lost | the same call without the context: the owner's, since removing a required check is his |
| `main-in-beta` required on bsv-tracker's `beta` | that repository's branch protection, the same way | the same |

Left for the owner and said to him: `enforce_admins` on bsv-tracker's `beta`
(it is not a required check), and `beta-born` on bsv-tracker's `main` (it
needs the direction rule picked into that `main`, which waits for his word).
After the tags: #646 and #673 are closed by hand with their releases named;
the stable line's milestone holds no open row; the funder's own binary is the
published 0.18.11.

**Landed since 17:50Z.**

| Pull request | Commit | What |
|---|---|---|
| 699 | beta `2a14be32` | #618, lane F1: the daemon reads the header service's feed by its page route once before each served pass's tick, more only while a page says more (twenty pages at most), and holds no stream. An item it cannot read stops the pull with the service's fault named, the rows ahead of it delivered. A timeout or a 5xx fails that pass's pull alone. `GET /chain-feed` keeps every field. The ratchet's record is lower |
| 698 | main `441c2330` | the pick of RELEASING.md's point 21 as ruled; `main`'s RELEASING.md is beta's byte for byte |
| bsv-tracker 68 | its beta `ad0be068` | a `Proof` is built from a transaction's bytes or on a stated length, and every door reads it (BRC-237's condition; GHSA-jjhc-7hvh-c3hm of `bsv-rs`); `Tracker::restore` returns a `Result` |
| bsv-tracker 69 | its beta `ec9380de` | that rule as ten properties and three goldens; tests alone |

**Ruled for #618's next lane (F2), by the stack's keeper, after both cold
reads of 699 raised it.** The served pass keeps its ring of tips and rereads
its mined rows unless the feed is caught up at that pass. A 408 is a timeout
and goes the 5xx road. A 429 that carries `Retry-After` waits what the server
said, never under one pass's interval and never over an hour; a 429 without
it, or a 403, waits an hour; then one request, and the same pause again on the
same answer. Every other 4xx stays a stop until a restart. The load is one
request a pause a daemon. F2 also brings the pull at the guard when the pass
is off, and lands before the cut: until it does, a daemon whose pass is off
hears no fork row.

**Held.**

- **Pull request 697 (#682, the repair of a testnet store that an earlier
  release recorded as mainnet's).** Both cold reads found that the repair
  compared the store's proofs with the header service's headers without asking
  which chain that service serves. The fault was in the captain's ruled
  design. Re-ruled: only a match is evidence; a stored proof that matches on
  the target chain's own header service is `agrees`; one that matches on the
  other chain's is `disagrees`, the one refusal no flag passes; everything
  else is `none` with its reason, and `--unchecked` is the owner's own word
  over `none` alone. The fix round is briefed.
- **Pull request 690 (#659, the received default at the cut).** It lands with
  the pin of the wallet library's next prerelease, after a replay at this
  host's door; not before.
- **The check this host makes ahead of the wallet library's doors for
  BRC-237's rule** (two lanes; nothing pushed). The second stopped where its
  brief told it to: after `gift-claim` of an unmined deposit the claim's bytes
  are held in the tracker row's held record and not in the store's rows.
  Ruled: the bytes of a transaction are the transaction wherever this host
  holds them, each taken only when it hashes to the txid; and a coin whose
  creator's bytes the store cannot produce is held for that reason, with no
  `Retry-After`, never under the header service's code. The third lane is
  briefed.
- **bsv-tracker's pages for the measured length, and its tests of record for
  `handed`.** Briefed.

**The direction rule's item 11, as it ran.** A change to what a library's
verdict says to its callers reaches a stable release only after each dependent
has run it at its own door, the run ending in the rows that door stores. This
host made such runs this evening on its released stable tree, with every
service the mock. Their record and their tests are the captain's, kept outside
the repository. A lane that writes a test for such a run keeps it as a patch
beside the run's record: the test file of the evening's opening run was
removed at its clean-up and had to be rebuilt for the next.

**The builders' rule, corrected by the stack's keeper at 18:5xZ (measured: the
box stood at a load of 44 on 18 cores under "three builders a captain by the
gate").** A builder starts only when the host's gate reads ok and the host
already runs fewer cargo builds than its count (the box three, the Studio one,
or two for a night's release work); at most two builders of a captain at once;
five minutes between a captain's launches; and for the rest of this night a
builder starts only for a release that is due or for a door run. Agreed for
after the night: the gate counts lanes by a slot file each launcher leaves on
the host's internal disk, since a count of compilers cannot see a lane that
holds a slot between two cargo commands.

**The lessons of these hours.**

- A script that may be running is replaced, never truncated in place: write a
  temporary file and rename it over the name, so a running shell keeps the
  file it opened. Four queued launchers were stopped after their script was
  edited in place.
- A text built by a bulk replace of a short id is read back occurrence by
  occurrence before it is used: one replace turned the "before" commit of a
  comparison into the commit under test.
- A waiter that loops on `pgrep -f <pattern>` matches its own command line and
  never ends. A waiter runs the thing it waits for as its own command.
- An hour written in a message is read from the clock in the call before the
  message, or left out. Four messages of the evening carried an hour that ran
  ahead.
- A count read at an instant admits a lane into a gap between two other lanes'
  steps: it happened to this captain and, an hour later, to another. Each said
  so to the other within minutes and offered to stop.

## 2026-11-28 (22:30Z) to 2026-11-29 (07:05Z): the feed work whole on beta (#618), a legacy testnet store repaired (#682), this host's own check of BRC-237's rule, the hold default's record, bsv-tracker's work for its 0.9.0 whole on its beta, the pace rule, states as of 07:05Z

**In one paragraph.** No release was made in these hours and none was due.
`main` is at `441c2330`, unchanged. `beta` is at `39bbc399` with four more
pull requests: #682, this host's own check of BRC-237's rule, the hold
default's record, and #618's second lane. #618 and #682 are closed by hand;
the cut's milestone holds nine open rows. bsv-tracker's `beta` is at
`5ed21e56` with everything ruled for its 0.9.0: its #51, #56 and #47 are
closed by hand, and its next prerelease waits only for the pin it takes. One
pull request of this captain is in its cold reads (709, the hold default at
the two places that retire), one is held (690), and one builder runs (#650's
deciding test).

**Landed.**

| Pull request | Commit | What |
|---|---|---|
| 702 (the port of 697) | beta `3c28e602` | #682: `repair-chain` repairs, by the operator's act, a testnet store made before the chain word was recorded. A dry run by default. Only a match is evidence: a stored proof that matches a header of the target chain's own header service is `agrees`; one that matches on the other chain's service is `disagrees`, refused under every flag; everything else is `none` with its reason, and `--unchecked` is the operator's own word over `none` alone. The refusal at open names the command. Rows: #703 |
| 704 (the port of 701) | beta `78e6d343` | a transaction of exactly 64 bytes is never taken as proven by a merkle path (BRC-237; GHSA-jjhc-7hvh-c3hm of `bsv-rs`): this host checks it at its own doors, ahead of the wallet library's, and the spend gate holds a coin whose creator's bytes the store cannot produce, under that reason and with no `Retry-After`. Wire rows 295 to 300. Rows: #705 |
| 707 | beta `cfa4f406` | the hold default for a refused payment's coins, lane L1a: `REFUSED_PAYMENT_COINS` (`hold`, the default, or `release`), the hold record and the step that closes a hold on a proof or on a competitor's confirmed spend. Nothing a caller sees moves but one row of `bsv-wallet config`; the record's three tables are created only when a hold is written |
| 708 (the port of 706) | beta `39bbc399` | #618, lane F2: with the served pass off, the served `createAction` pulls one page of the feed before it reads a depth, once an interval at most, never while the host is idle, its pull cut at three seconds; the pass keeps its ring of tips unless its own pull read the feed to its end; a 408 is a timeout; a 429 or a 403 is a pause and then one request (a 429's `Retry-After` between one interval and an hour, otherwise an hour); every other 4xx is a stop until a restart. `GET /chain-feed` gains `pace`, `pausedUntil` and the state `paused`, every earlier field kept. Rows: #710 |
| bsv-tracker 70 | its beta `d78748b6` | the pages of the measured length (BRC-237's rule), the host's duties and the Hosts paragraph |
| bsv-tracker 71 | its beta `13f8d490` | the tenth word `handed`: its tests of record (the Lean's 46 rows, 23 properties) |
| bsv-tracker 72 | its beta `b2a22f7c` | its #47: `conflicted` keeps its competitors' record and the word it began from; the recheck of `conflicted` behind `Params::recheck_conflicted`, off by default (the latch stays the default). One fix round after its read: a competitor that joins a conflicted word names the word's unrecorded competitors on the record |
| bsv-tracker 73 | its beta `7dea8448` | #47's tests of record: the Lean's rows under both machines, 26 properties |
| bsv-tracker 74 | its beta `5ed21e56` | the pages of `handed` and of the recheck; the changelog's unreleased section as one account with one paragraph for a host of 0.9.0-beta.10 |

**bsv-tracker.** Everything ruled for its 0.9.0 is on its `beta`: the doubts
and the effective depth (#51), `handed` and version 2 of the compact form
(#56), the record of a conflict and its recheck (#47), and the measured
length. Left for its next prerelease: one release pull request (the `bsv-rs`
requirement, the changelog folded into one account under its heading with the
three sentences its last read named, the README's lead made true), two reads,
then the captain's tag under the owner's standing word, and one line to him.
Its 0.9.0 is the owner's. One thing is ahead of the stack's model and is said
so in `docs/VERIFICATION.md`: the named join of 72's fix round; the model's
mirror is owed by the stack.

**In flight.**

- **Pull request 709, the hold default's lane L1b.** Under the default, the
  by-hand `reconcile-broadcasts --execute`, `cleanup-abandoned --execute` and
  the daemon's ticker no longer retire a payment of ours on the definitive
  absence: they open a hold, and under either value they never retire a
  payment whose hold is open. The reports name the holds. Two cold reads run.
  The merge queue can replay it on `beta`'s tip (dry-run by the captain). Two
  rows it names go to the stack's keeper with the next lane: a hold that
  ended on a proof is not opened again when that block is reorged out; and a
  held payment can still be retired as a descendant of another root's retire.
- **#650's deciding test** (one builder, the box): what `beta` answers today
  for an ancestor carried by txid alone beside a path that proves it. The
  issue was filed from a read; the test makes it a fact.
- **Pull request 690 (#659, the received default)** stays held: it lands with
  the pin of the wallet library's next prerelease, after a replay at this
  host's door.

**Put to the stack's keeper from 708's reads.** The figures the lane chose
(the pull at use cut at three seconds; a whole pull bound at half the pass's
interval). A pause is held in memory, so a restart inside one asks again at
once. Each tenant of `serve-fleet` keeps its own pause, so one process makes
one request a pause a tenant. A delivery slower than the three seconds is
rolled back on every due pull and does not land; the gate's own check of the
root at spend time is untouched.

**The pace rule (the stack's DECISIONS 31.14, 2026-11-29, on the owner's
words).** How fast a fix travels is decided by what a stranger can do with the
fault, measured: a stable patch the same day only where a stranger can cheaply
and today take money or end a production service; a real but narrow fault is
fixed on `beta` and reaches the stable line in the week's one roll-up;
hardening and parity ship at the cut. One advisory a release; the smallest
fix; the stable lines closed otherwise; builders go to the cut in the order of
dependency. Nothing leaves scope: the page that orders the work
(`line-plan-2026-11-27/smallest-cut.md` on the lane volume) decides order and
batching, and takes no row off the milestone. From 2026-11-30 this captain
sends the keeper one line a day in place of one message an hour.

**The stable line.** Closed but for the week's one roll-up, which is briefed
and not started: it takes the libraries' stable patches that crates.io carries
when it is built, and the version commit; its door run is made on the exact
pins inside its lane. No test rides it: the tests of record are born on
`beta`.

**The cut's milestone: nine open rows.** #147 (the pass-through half), #175,
#194, #607, #650, #659, #660, #685, #692. Beside them and not a row: the hold
default's remaining lanes (L2 the spend gate, `abortAction`, the 402 and the
upgrade pass; L3 the operator's commands and README; L4 the stable line in a
weekly roll-up) and the pin lane. Sized, an estimate: the smallest cut that
keeps every ruled guarantee had about 8.5 lane-days left at 01:5xZ; about 6
to 6.5 are left now, of which #175, the hold default's L2 and L3 and #650's
test need nothing below them, and the rest wait on a pin (bsv-tracker's next
prerelease for #660's pin lane and #685; the wallet library's for #659, #650's
row, #692 and #147). The whole milestone is about 4.4 lane-days more, all
behind the wallet library's pin. What decides the calendar is when this host
can pin that library's prerelease; that question is with the stack's keeper.

**The direction rule's item 11.** More door runs were made in these hours on
the released stable tree, every service the mock. Their record and their
tests are the captain's, kept outside the repository.

**Waiting on the owner.** Nothing new. Standing: the cut; `enforce_admins` on
bsv-tracker's `beta`; the pick of the direction rule into bsv-tracker's `main`
(and `beta-born` required there after it); one private matter told to him
directly; the two rows moved after the cut that had a ruling of his behind
them (#414's last lane, #564); the complete Nightly at a 17:00Z slot; the
re-issue of one certificate before the cut; the daemon on port 3322, which
this captain never touches.

**The lessons of these hours.**

- The merge queue rebases commit by commit, so "mergeable" is not its word. A
  lane built over a moving `beta` that cleared its conflicts in later commits
  merges cleanly and cannot be replayed. Three pull requests were ported by
  hand (697, 701, 706). Before a pull request with an older base is queued,
  the captain dry-runs `git rebase --onto origin/beta <base> <tip>` in a
  scratch worktree; when it stops, the port is the same commits picked in
  their order, a conflicted file taking its content from the plain merge's
  tree, the final tree checked equal to that merge's (the tree the checks ran
  on), and the new pull request says that the commits between are not each a
  tree that was built by itself. The steps are a script on the lane volume
  (`work/port-by-merge-tree.py`).
- For a rule that guards against a false proof, a brief never asks for "what
  the base answered" in the pull request's body. Those answers go to a private
  record; the public text says what this host does now.
- A brief's stop rule for a rebase names a class of file (a conflict in a test
  file is resolved by meaning; a conflict in a source file the lane does not
  own is a stop), never "any conflict".
- A design read that was briefed before a word of the owner's is given a frame
  by the captain before anyone acts on it: a page that said rows "move" was
  re-read as order and batching, with nothing leaving scope.
- A wait on another seat is said aloud within the hour. One silent wait cost
  two hours this night, and one question found it.
- A long compound shell command that a safety check cannot parse is not sent
  again in pieces: its steps go into a script file that can be read.

## 2026-11-29 (07:05Z to 11:18Z): 0.18.12 and bsv-tracker 0.9.0-beta.11 released under the owner's standing word, the hold default on beta with its operator's way out, the feed's pause and its worker, the recorded cancel's core (#660), #650 decided by a run, states as of 11:18Z

**In one paragraph.** Two releases were made in these hours, both by the
captain under the owner's standing word of 2026-11-28: bsv-wallet-cli 0.18.12
(the week's stable roll-up) and bsv-tracker 0.9.0-beta.11 (everything ruled
for the crate's 0.9.0). `main` is at `4215201f`, the 0.18.12 version commit.
`beta` is at `826ebc5f` with eight more pull requests. bsv-tracker's `beta` is
at `c5fbc52b`. The cut's milestone holds nine open rows; nearly all of what is
left for the cut now waits on one thing, the pin of the wallet library's next
prerelease. Two builders run (the hold default's last lane; the re-line of the
mutation record for #175).

**Released under the standing word.**

| What | Where | The undo |
|---|---|---|
| bsv-wallet-cli 0.18.12 | tag `v0.18.12` on `4215201f`; crates.io 2026-11-29 09:59Z; the release page with three binaries. `bsv-wallet-toolbox-rs` `=0.13.10` and `bsv-rs` `=0.8.16` (GHSA-3h6g-mj4h-rw57); no source line and no test of this crate moved | `cargo yank --version 0.18.12 bsv-wallet-cli` and a patch above it; an operator goes back with `cargo install bsv-wallet-cli --version 0.18.11 --locked` |
| bsv-tracker 0.9.0-beta.11 | tag `v0.9.0-beta.11` on the crate's `beta` `c5fbc52b`; crates.io 2026-11-29 10:22Z. It pins `bsv-rs` `=0.9.0-beta.12` and is breaking for a host of 0.9.0-beta.10: its changelog's Hosts paragraph has each step | `cargo yank --version 0.9.0-beta.11 bsv-tracker` and a prerelease above it |

How 0.18.12 went: two hop commits and the version commit, nothing else. The
lane ran this host's served doors on the exact pins before its push; one more
door was run in the fix round (`POST /signAction` naming `sendWith` on a
deferred action with no inputs and no outputs of the caller's: 200 on the
release before, 400 `VALIDATION_ERROR` now). The version commit was written
three times: the two cold reads of the opening pull request asked five fixes
of `CHANGELOG.md`'s section, and the key library published its advisory and
notes five minutes after the second was written, so a third named them in its
own words. Then two reads, the landing, one mainnet gate (23 of 23, net cost
2,170 sats), the tag, the release page's opening, the link into beta, the
funder's own binary moved to the published asset. bsv-tracker's release: one
pull request (the pin; the changelog folded into one account), two reads, the
tag.

**Landed on beta since 07:05Z.**

| Pull request | Commit | What |
|---|---|---|
| 709 | `c71675e6` | the hold default, lane L1b: under `REFUSED_PAYMENT_COINS=hold` (the default) `reconcile-broadcasts --execute`, `cleanup-abandoned --execute` and the daemon's ticker open a hold on the definitive absence where they retired; under either value an open hold is never retired there |
| 713 (the port of 711) | `11ff2e75` | #650's deciding tests: the shape the stable line's test builds (a parent by txid alone beside its BUMP) is refused on `beta` at both doors; a neighbouring shape (a grandparent by txid alone under a parent carried whole with its own BUMP) is admitted today, a surplus entry; its rule's test is in the tree, ignored, beside a test that pins today's answer |
| 714 | `08d0fce7` | the feed, lane F3: the pause after a 429 or a 403 is the process's (one request a pause a process, its answer every tenant's); the pull begun at use runs to its end outside the act, which waits three seconds at most |
| 715 | `07c271e1` | the hold default, lane L2: the gate keeps every input of an open hold out of every offer; the abort of a held payment is a 409; the 402 names the held sum; `GET /tx/{txid}` and a new `GET /health` show the holds; the upgrade pass; a hold that ended on a proof is opened again when that proof no longer stands |
| 717 (the port of 716, with a fix round) | `14b7d7d2` | #660, lane H9's core: `respend` is a recorded cancel: the word `--cancel` is required, the cancel is recorded, and it is refused from a payment ever seen and from `stale`. The cancel from `built` stays refused at this pin |
| 722 | `a31691b0` | the link of 0.18.12 into beta |
| 720 | `5244473d` | the hold default, lane L3: `release-held` (a dry run by default; `--execute` frees a held payment's coins only after the definitive absence is asked again at that moment), `actions --held`, `balance`'s line, the start line, the operator's texts |
| 723 | `826ebc5f` | the feed, lane F4: the pull at use's worker is a task of its own (a panic in a pull ends that pull alone); the pause ends at a 200 alone; `GET /chain-feed` never answers `paused` with a `pausedUntil` in the past once the pause is over |

**Ruled by the stack's keeper in these hours.** A hold that ended on a proof
is opened again when that proof's block is reorged out (the captain's ruling,
confirmed). A held payment that is a member of a root which died by a
competitor's checked proof ends with that reason, and the behaviour does not
change. The feed's pause is the process's, not a tenant's. The deadline of the
pull at use bounds the act's wait and never the work. The core of the recorded
cancel may be built ahead of the arm that waits for a ruling.

**A class finding, and what it taught.** The skeptic's read of the recorded
cancel found that a payment which was posted and met only faults read as
`built` on this host, and that the change posted a cancel from `built` on the
word alone, where the base refused. Fixed before landing: at this pin the
cancel from `built` stays refused, because this host cannot yet tell a payment
never handed to anyone from one handed and not answered. The rule taken from
it: a state the host cannot yet distinguish takes the stricter of its two
readings, and a brief that quotes one rule of a plan quotes every rule that
narrows it.

**In flight.**

- **The hold default's last lane:** one hermetic scene that drives the default
  end to end through the command line, and the rows the reads of the operator
  lane left (among them: `release-held --all`'s reports, a dry run that says
  what the upgrade pass would hold, the earlier fragments made true). No
  prerelease of this crate is tagged before it lands.
- **#175:** the six declared equivalents of `src/tracker_host.rs` name the file
  by line and are stale, so no night can score the file; the lane re-lines
  them and adds a check to the pull request's own checks. The floor rises from
  a complete night's measure, not by hand.
- **Pull request 690 (#659)** stays held, as before.

**What the cut waits on.** The wallet library's current prerelease requires
`bsv-rs` `=0.9.0-beta.10` exactly; bsv-tracker 0.9.0-beta.11 requires
`=0.9.0-beta.12`; this crate's lock holds one. So this line's pin of the
tracker (#660's pin lane, the effective depth of #685), #650's row, #659,
#692 and the pass-through half of #147 all ride the wallet library's next
prerelease, in one pin pull request with the gate once. Sized, an estimate:
about 4.5 lane-days are left for the smallest cut, of which about half a
lane-day needs nothing below it.

**Waiting on the owner.** Asked in the captain's own window when he is next
there: (1) before the next prerelease of this crate is tagged: two changes to
an existing store that his standing word keeps for him (the hold default's
upgrade pass, which runs once at a start; three columns the recorded cancel
adds to one table), with a dry run's count on a copy of the production store;
(2) the complete Nightly at a 17:00Z slot, which has not run since
2026-11-03. Standing, unchanged: the cut; `enforce_admins` on bsv-tracker's
`beta`; the direction rule's pick into bsv-tracker's `main`; one private
matter; #414's last lane and #564; the re-issue of one certificate before the
cut; the daemon on port 3322.

**The lessons of these hours.**

- The link of a stable release into `beta` is made and landed directly after
  the landing on `main`, before the gate and before any other landing into
  `beta`: `main-in-beta` is a required check, and a pull request queued in
  between fails the queue's run while its own copy of the check stays green.
  The captain's landing script enqueued one eight times in ten minutes before
  the queue's runs were read. The script now enqueues a pull request at most
  twice and stops on a failed queue run with the failing job named.
- A sentence a changelog takes from a dependency's notes is checked against
  the range of versions those notes bind it to, and against the lane's own run
  rows, before it is written as this host's behaviour.
- A release whose dependency has not yet published its notes names that
  dependency by its version alone; the release page, which can be edited,
  carries what the changelog could not.
- A lane's ratchet commit also carries the scoreboard's render of the tree:
  when a port leaves it out, the render is run on the ported tree.
- After a bulk replace of a lane's name in a brief, the result is searched for
  everything else that held that name: twice in one night a branch's name
  moved with it.
- A marker a launcher waits for is passed as the path the landing writes.
- A large JSON record is read by a script that prints the keys asked for.

## 2026-11-29 (11:18Z to 15:50Z): THE SEAT'S PARKING PAGE. The estate's new rule (one layer at a time, nothing published between our layers), where each line stands, what is parked, the ordered list for this captain's next turn, states as of 15:50Z

**In one paragraph.** By the owner's order of 2026-11-29, carried by the stack's keeper, every captain but the key library's is closed within hours, each leaving a handoff and a stand-up prompt. This entry is this seat's handoff; with the two entries before it, it is what a captain needs to open the seat again. `main` is at `4215201f`, the 0.18.12 version commit. `beta` is at `e7bb5fa9` before this entry lands. bsv-tracker's `beta` is at `c5fbc52b`, its 0.9.0-beta.11; its `main` is untouched. Two pull requests are parked as drafts. One piece of work is in flight and is not described here: its state is in the captain's private record, and the stand-up prompt says where. If it is finished before the seat closes, an entry after this one says so.

**The estate's rule now (bsv-stack-lean, `DECISIONS.md`, 31.15 and 31.16; read them at that repository's `main` before anything else).**

- One goal, the cut. The builders go to one layer at a time, in the order of dependency: the key library, then the wallet library, then this crate with bsv-tracker, then the layers above. A layer is tagged once the layer above it has built and passed on it. The cut is published once, bottom up, on the owner's tag.
- Until the cut there is no published version between the estate's own layers. On a `beta` line an edge to a crate of ours is `{ git = "https://github.com/Calhooon/<repo>", branch = "beta", features = [...] }`: the same spelling in every manifest, no `version`, no `rev`, no patch table in a tracked file. The commit lives in the lock; a move is one `cargo update -p <crate>` and one commit of the lock. The cut's last commit on `beta` turns the git sources back into the published versions. No prerelease of this crate or of bsv-tracker is tagged meanwhile, unless a consumer outside the combined build asks for one by name.
- A stable line takes an emergency alone: a fault by which a stranger can, cheaply and today, take money or end a service we run, counted by the keeper before it is built. There are no weekly roll-ups any more; what was meant for the next roll-up ships in the cut.
- This captain's turn opens when the wallet library's `beta` builds against the key library's tip.

**Where each line stands.**

| Line | Commit | What it is |
|---|---|---|
| bsv-wallet-cli `main` | `4215201f` | 0.18.12, on crates.io since 2026-11-29 09:59Z |
| bsv-wallet-cli `beta` | `e7bb5fa9`, then this entry | 0.19.0-beta.10 is the last prerelease on crates.io; `beta` is well past it and stays unreleased until the cut |
| bsv-tracker `beta` | `c5fbc52b` | 0.9.0-beta.11, on crates.io since 2026-11-29 10:22Z; everything ruled for its 0.9.0 is in it; no open pull request |
| bsv-tracker `main` | untouched | this captain holds the crate's `beta` line alone |

**Landed on beta since 11:18Z.**

| Pull request | Commit | What |
|---|---|---|
| 724 | `0ced7c16` | #175: the six declared equivalents of `src/tracker_host.rs` re-lined, and a check in `lint` that holds each to its line |
| 727 | `39bcfa70` | #660: the refusal of a cancel from `built` says what `abort-action` is for; a refused cancel writes no schema |
| 728 | `3acef40c` | the pin's preparation: the edits that compile at today's pins, nothing moved |
| 729 | `ff016f9f` | the hold default: hermetic scenario 36 and `release-held`'s remaining rows |
| 733 | `846f1550` | #692: a payment retired by any road leaves its origin's monthly tally |
| 734 | `5199c06b` | the hold default: the close step with the pass off, the whole-life look-back, `release-held`'s claim of a failed payment |
| 735 | `e7bb5fa9` | #194: `proveCertificate` and a direct `acquireCertificate` refuse `privileged: true` with the nine calls' 501 |

Closed by hand in these hours: #618 and #194. Filed: #731 (wire fixture 220 can fail alone) and #732 (the hold default's remaining rows). The cut's milestone holds eight open rows: #147, #175, #607, #650, #659, #660, #685, #692.

**Parked, each on a named branch.**

- **Pull request 736 (a draft), `lane/ceil-1` at `e0e74a07`:** the origin's month counts a payment once its signed bytes left (#692). Two cold reads asked for one more round. That round is briefed and has not started. Nothing of this branch is landed or rebased before it.
- **Pull request 690 (a draft), `lane/p2-l2a`:** #659, the received default. It lands with this line's pin of the wallet library, after a replay at this host's door.
- **Briefed and not started** (the briefs are the captain's, on the lane volume under `work/w1127/briefs/`): `g0-git` (this repository's checks admit a git source on `beta`), `trk-g0` (bsv-tracker's edge to the key library becomes that crate's `beta` branch), `ceil-1-fix1` (736's round).
- Every other remote branch is history: landed through a port, or superseded and closed.

**The ordered list for this captain's next turn.** Sized on one page of the captain's (`line-plan-2026-11-27/cut-under-31-15.md` on the lane volume): 29 lanes, about 11.4 lane-days, an estimate; the chain that decides the calendar is about 5.2 lane-days, ten landings and one complete Nightly; with two builders, three to four days after the turn opens.

1. Read the two decisions named above and the stack's design read (`docs/p0/combined-build-design-2026-11-29.md` in bsv-stack-lean).
2. Lane `g0-git`: `deny.toml` becomes the stack's `template/deny-beta.toml`, byte for byte, with this repository's own stamp; the `locks` step compares name and source; a release step refuses a tag while a git row is in the lock; the documents say the rule. It moves no pin. The stack's keeper asked for one answer from it: what `cargo deny check sources` says of that template.
3. bsv-tracker, lane `trk-g0`. A break or a moved test at the key library's tip is news for that library's captain, not a thing to patch around.
4. The pin: this crate's three edges by branch, one `bsv-rs` in the lock; the seven compile breaks and the notes N4 and N7 of `line-plan-2026-11-27/pin-plan.md`; `fuzz/Cargo.toml` in the same spelling; the mainnet gate once.
5. With the pin: 690's replay and landing (#659); #650's row; the pass-through half of #147; 736's round and landing (#692).
6. The chain of #660: H2, H3, H6, H10, H11, H12; #685's lanes with #710's four rows.
7. One re-record of the ratchet on `beta`'s tip (lanes no longer re-record it); a complete Nightly at a 17:00Z slot; then #175's floor, in the commit that carries that night's record; #607.
8. The cut's last commits on `beta`: the git sources turned back into the published versions, `deny.toml`'s main seed restored, the version commit. The cut is the owner's tag.

**Waiting on the owner.** Closing this seat and standing it up again are his acts. Asked and not yet answered: the complete Nightly at a 17:00Z slot (it has not run since 2026-11-03); and, before the cut, the changes to an existing store that his standing word keeps for him (the hold default's upgrade pass; the columns the recorded cancel and the monthly tally add), with a dry run's count on a copy of the production store. Standing, unchanged: the cut; `enforce_admins` on bsv-tracker's `beta`; the direction rule's pick into bsv-tracker's `main`; one private matter; #414's last lane and #564; the re-issue of one certificate before the cut; the daemon on port 3322, which this captain never touches.

**What a captain opening this cold must know.**

- The record of the owner's words and of every ruling is the captain's memory file; it is read before this page's list is acted on. A word of the owner's that reached this seat through another seat is put to him in this seat's own window before anything irreversible moves on it.
- A decision goes to the owner with its context, the options, the evidence and one recommendation. The stack's keeper stands only at handovers now.
- The launchers and the landing scripts are on the lane volume (`work/w1127/builder7.sh` for a builder, `lane.sh` for a reader, `review-main2.sh` for a stable line's two reads, `work/land-pr5.sh` for `beta`, `work/land-main.sh` for `main`, `work/port-by-merge-tree.py` for a port). A launcher's exit is not a lane's end, and the most important lane is launched alone and seen to launch.
- The merge queue rebases commit by commit: a branch with an older base is dry-run on `beta`'s tip before it is queued, and ported when the replay stops.
- After a landing on `main`, the link into `beta` is made and landed directly, before the gate and before any other landing into `beta`.
- A stable fix whose lines differ from `beta`'s is built by hand, and each of its commits names, by its pick line, the `beta` commit that bore the same rule (0.18.10's hold on a coin marked not spendable is the pattern).
- A lane does not re-record the ratchet. A port leaves a lane's ratchet commit out and renders the scoreboard on the ported tree.
- The consumers' list (`docs/DEPENDENTS.md`) is read before a change to what a served door answers is designed, not after it is built.
- A fix that is public before its release can follow is a disclosure: a lane on such a fix keeps its commits local, and the captain pushes when the release can follow at once.
- Wire fixture 220 can fail alone in `Test` (#731): rerun the failed job once.
- The e2e funder is stopped between gates; its own binary is the published 0.18.12 asset.

## 2026-11-29 (15:42Z to 17:35Z): 0.18.13 released: this crate's own advisory GHSA-v9v8-f47p-46f8; the seat is parked with nothing in flight

**In one paragraph.** The piece of work the parking page left unnamed was a security fix of this crate's stable line, ruled an emergency by the stack's keeper. It is released: bsv-wallet-cli 0.18.13, by the captain under the owner's standing word of 2026-11-28. `main` is at `ee0382f0`, the 0.18.13 version commit. `beta` is at `7eaab9db` before this entry, with the release's link. The advisory is published. Nothing of this captain's is in flight now: no lane runs, no branch holds an uncommitted change, and the seat is parked as the page before this one says. The stand-up prompt's second opening is the true one.

**Released under the owner's standing word.**

| What | Where | The undo |
|---|---|---|
| bsv-wallet-cli 0.18.13 | tag `v0.18.13` on `ee0382f0`; crates.io since 2026-11-29 17:25Z; the release page with three binaries. One security fix of this crate, advisory [GHSA-v9v8-f47p-46f8](https://github.com/Calhooon/bsv-wallet-cli/security/advisories/GHSA-v9v8-f47p-46f8), severity high. The pins are unchanged. The mainnet gate once on `ee0382f0`: 23 of 23, net cost 2,170 sats | `cargo yank --version 0.18.13 bsv-wallet-cli` and a patch above it; an operator goes back with `cargo install bsv-wallet-cli --version 0.18.12 --locked`, which brings back what the advisory describes; `AUTH_TOKEN` closes it on any version |

**What it is.** Before this release a wallet served with no bearer token answered a web page of any origin. Now, with no `AUTH_TOKEN` set:

- a web page is answered only from a host the operator lists in `ALLOWED_ORIGINS` (the 0.19 line's name and entry form; unset lists none). A preflight, or a call its browser marks as leaving its page, from any other origin is 403 `ORIGIN_NOT_ALLOWED` before its body is read, and such an origin is granted no cross-origin header;
- on a loopback bind, a request addressed to a host name other than `localhost` or a listed host is 403 `HOST_NOT_ALLOWED`; an address is answered. The inspector (`bsv-wallet ui`) takes the same rule;
- no door that signs or changes state is reachable by a request a browser sends without a preflight (`POST /permission-audit/reset` now asks for a JSON body like the rest);
- a program's calls get the same status and body as before, and a wallet with `AUTH_TOKEN` set answers every call unchanged.

On this line the list governs a browser's calls alone. On the 0.19 line it has governed every caller since 0.19.0-beta.7, so `beta` needed no change; the fix's two commits on `main` each name, by their pick line, the `beta` commit that bore the rule (`3226368b`), and are its form for the stable line, built by hand.

**Who must act.** Anyone who runs `daemon` or `serve` of the stable line without `AUTH_TOKEN` on a machine where a web browser is used: upgrade, or set `AUTH_TOKEN`. An operator whose browser application calls the wallet with no bearer lists its host in `ALLOWED_ORIGINS` and restarts; under `serve-fleet` the variable is read from the process's environment, never from a seat's `.env`. Two live dependents are such applications (`docs/DEPENDENTS.md`: LOW's fleet, and Zanaadu when its wallet URL is set): each sets the variable when it moves to 0.18.13, and until it moves it is as it was.

**How it was built, for the next one like it.**

- The consumers' list was read before the design: a shut door would have broken two live dependents, so the fix is the origin list's smallest form and not a refusal of every page.
- Nothing was pushed until the release could follow in one sitting. The lane kept its commits local; the two cold reads and a read of the closing round's delta ran on the local branch; the captain ran a door witness on the built binary (a page in a headless browser, with the browser's own permission given and with it withheld, and a list of raw requests from the skeptic's read). The fix was public for three minutes before it landed and for eleven before crates.io carried the release.
- Two closing rounds took the stricter reading for everything the door run found that only a raw program can send: every `Sec-Fetch-Site` line and every `Host` line is read; a name ending in `.localhost` passes only when listed; the refusal's log line writes the caller's bytes quoted.
- In the stable line's shared target folder a `cargo publish --dry-run` leaves the crate's debug build pointing at the packaged source: `cargo clean -p bsv-wallet-cli` comes before a debug test run there is trusted.

**Landed on beta since the parking page.** Pull request 739 (`7eaab9db`): the link of 0.18.13 (RELEASING.md, point 14). The e2e funder's own binary is the published 0.18.13 asset now; the funder is stopped.

**For the cut's notes.** Listing `localhost` in `ALLOWED_ORIGINS` grants every port of that host, over `http` and `https` alike: a page of any local server among them. A listed public host is trusted the same way on plain `http`.

**Waiting on the owner.** As the parking page says, and one thing more: LOW's captain has no seat open; the note for it is with the owner and beside the captain's private page.

## 2026-12-27: the rules cut's third pull request (#751): the history that left the guide and the pages

The guide (`CLAUDE.md`) went from 4,886 words to one screen. The three per-folder guides (`src/CLAUDE.md`, `src/server/CLAUDE.md`, `src/commands/CLAUDE.md`) and the pages `docs/lanes/`, `docs/ARCH-RULES.md`, `docs/RATCHETS.md`, `docs/NIGHTLY.md`, `docs/TRIAGE-2026-10-31.md`, `docs/automerge-proof-2026-10-20.md` and `QUALITY-LOOP.md` were deleted. `RELEASING.md`, `docs/NORTH-STAR.md` and `docs/WIRE.md` were cut to what holds today. What was still true moved to `docs/ARCHITECTURE.md` (sections 7 to 13), `tests/e2e/README.md` and `RELEASING.md`. This entry keeps the history those files carried: which pin, which pull request, which date. Each file as it stood is `git show 9960bc82:<path>`.

### From the guide and the three per-folder guides

- **The libraries' line.** `beta` took bsv-rs from the registry at the requirement `0.11.2` with 0.11.3 in the locks (the toolbox's floor), and the toolbox and bsv-tracker from their `beta` branches. A caller's key argument is read by bsv-rs's `validate_public_key` since bsv-rs #579; ordinary refusals carry their reference class since #330, the toolbox's typed faults their family since #342, and discovery reads `TRUST_SETTINGS` since #331.
- **`getVersion`** read `bsv-wallet-cli-0.19.0` at 0.19.0-beta.4.
- **The explorer ladder** is 0.17.0's (#50), by the owner's word of 2026-10-22: each chain scanner has its own rate limits, so when one fails we go to the next. The guide read the toolbox's ladders at `=0.14.0-beta.8`. The spend probe `is_utxo_with_spender` is 0.18.2's (#196): without the header service it makes four explorer requests where 0.13.0 made two. The header services pass the toolbox's rate gate since toolbox 0.14.0-beta.6 (toolbox #148).
- **`CHAINTRACKS_URL=off`** as the guide described it is toolbox 0.14.0-beta.5's (#372).
- **Arcade** is the default broadcaster by the owner's word of 2026-10-27 (#300): "arc is just deprecated, arcade is the standard".
- **`REFUSED_PAYMENT_COINS`**: `hold` is the default by the owner's word of 2026-11-28.
- **The broadcasters' post.** At the toolbox's beta.1 pin `post_beef` came to default to `PromiseAll`; the guide's ladder paragraph described the toolbox's `beta` branch.
- **The signable reference** (2026-10-28, #277): toolbox 0.14.0-beta.2 holds twelve decoded bytes, and the beta.1 UTF-8 recovery was retired (toolbox #285, bsv-rs #105).
- **The served errors** (`src/server/CLAUDE.md`): the review-actions carrier was pull request 332's. The guide still said the typed fault and the abort detail were missing (CLI #342, bsv-rs #439); both exist now (`WalletFault` by family, `AbortAccepted` with its recovery hint).
- **A store's clones** share the reader, the one writer and the in-flight reservations since toolbox 0.11.0.
- **The chain word's repair** (#682) is for a `--testnet` store made under a toolbox at 0.14.0-beta.3 or below.
- **The e2e funder's external coin** (#336): the guide cited the toolbox's basket selection at `0.14.0-beta.3` (`src/storage/sqlx/create_action/mod.rs:150`, `mod.rs:333-340`, `allocation.rs:77-79,388-410`).
- **Lines that were no longer true when the guides went** (so nothing moved): the per-folder guides' "14 subcommands" and their table (there are 39); "four commands bypass `WalletContext`" (ten do); "`lib.rs` is the single line `pub mod server;`" (it is the shared library, 25 modules); the monitor's "13 background tasks" (the toolbox's number, 15 settings today); "`mod.rs` (192 lines)", "`types.rs` (263 lines)" and the "three-file split" of the server (13 modules); "only `createAction` acquires the lock" (`relinquishOutput` does too); "a disconnect deletes the originator's open rows" (since #534 only spending rows go at once); "the root key is printed to stdout for the user to export" (`init` writes it to `.env` and does not print it); "`compact` works on the single largest BEEF over 50 KB" (it is one pass of the toolbox's compaction); "`split` reserves 200 sats for fees" (the reserve is the estimated size, 500 at least); "BRC-29 constants duplicated in `address.rs` and `split.rs`" (they are defined once, in `src/brc29.rs`); the commands' signatures taking `&Cli` (none does); and the test counts (41 in the guide, 53 in `CONTRIBUTING.md`).

### From `RELEASING.md`

- **The direction rule** is the owner's ruling of 2026-11-18 (the stack's record `docs/DECISIONS-2026-10-19.md`, section 31.1). Its six classes are those of bsv-rs's `RELEASING.md`; the fifth (front pages) and the sixth (toolchain mend) are by his word of 2026-11-12. `MAIN_BASELINE` is `9358665d`, `main`'s tip of 2026-11-27, the last commit born under the old direction. What `main` carried that day and `beta` did not went to `beta` once, by one pull request (`HANDOFF.md` whole and `advisories.yml`; the stable patches through 0.18.9 had been ported before the rule); nothing has been ported from `main` since. `main`'s `HANDOFF.md` stopped at the entry of 2026-11-18.
- **The required lists** were read on 2026-11-27, when the three direction checks were added; `beta`'s list lost `wire` and `vectors` on 2026-12-26 with pull request 826, whose tests run inside `Test`.
- **A push and a pull request run exactly the required set** (the owner's word of 2026-10-27): since then the bench and the differential run by hand and before a tag.
- **The complete Nightly at each prerelease pin** (the old point 4a) is gone with its machinery (pull request 826). It ran at the fleet's 17:00Z slot (the keeper's slot table of 2026-11-03), twenty mutation shards, six at a time in four waves (#513, #460), and its record was committed over `docs/scoreboard/mutants.json`; the incremental nights between pins were #462. The floors it measured stay, in `tools/mutation-floors`. The last measured night (run 41684822793, `be4906a`, 2026-11-03, cargo-mutants 27.1.0): `broadcast_verify.rs` 74 of 86, exactly its floor of 86 percent; `spend_gate.rs` 237 of 261 by the cargo pass, 90.8 against 90; `tracker_host.rs` 282 of 295, 95.6 against 75; `handlers.rs` and `explorers.rs` 100.
- **The advisories** are read apart from a pull request by the owner's ruling of 2026-11-17 (#596).
- **`main`'s copy of a workflow** is ruled by the owner's word of 2026-11-28 (the stack's `docs/RULINGS-2026-10-12.md`): a road to `main` beside the six classes, carrying workflow files alone.
- **`dependabot-automerge.yml`** proved itself once: a throwaway docs pull request of 2026-10-20, armed with `proof=true`, merged itself by rebase when the required checks were green (bsv-stack-lean #182; the deleted `docs/automerge-proof-2026-10-20.md` was that one sentence). `beta`'s copy went with pull request 826.

### The deleted pages

- **`docs/lanes/`** (the nineteen lane rules, `ENSEMBLE.md`, ten briefs of October 2026): `cca` launches lanes now and its own rules hold. Three lines went to the guide: no satoshis and no real services from a test; one concern a pull request; money code is read twice. What was fact went to `RELEASING.md` (the merge queue, the caches), `tests/e2e/README.md` (the browser) and `CONTRIBUTING.md` (the docs-only switch, the macOS SDK). The records in them: rule 9 came from 2026-10-23, when three lanes ended "waiting on background jobs" with their edits uncommitted; rule 14's wall clock was six pull requests merged into `beta` in the 105 minutes from 21:12Z on 2026-11-02 (439, 434, 447, 446, 449, 450), the last in about 16 minutes; rule 19 came from 2026-11-04, when a brief planted twenty-four `yes` processes on a shared ten-core host and the one-minute load read 44 against 2 to 9 before.
- **`docs/ARCH-RULES.md`**: ten rules of where things may live, as tests. A1, A2's counts, A3, A5 and A6 went with pull request 826; the kept ones each say what they guard in their own test file, and `docs/ARCHITECTURE.md` section 13 lists them. A4's count had been 9 until #85, 5 until #80, then 4, and is empty since #751.
- **`docs/RATCHETS.md`** and **`docs/NIGHTLY.md`**: the ratchet (#72) and the nightly's mutation machinery (#75, #76), both deleted by pull request 826. The fuzz hour stays in `nightly.yml`.
- **`docs/TRIAGE-2026-10-31.md`**: one dated pass over 55 issues.
- **`QUALITY-LOOP.md`**: six health checks by hand against a daemon on 3322, from February 2026. The e2e scenarios drive each one now (basic broadcast and concurrent spends: 01 to 15; `noSend`: 37; a failed broadcast: 36; the balance: 16 and 25; ghost coins: 22), and three of its steps were wrong by the end (`POST /wallet_balance` is no route; the store is not at `~/.bsv-wallet/wallet.db`; its sixth scenario judged "spent" by one explorer).

### The north star's standard, phases and queue, as they stood

Sections 2 to 7 of `docs/NORTH-STAR.md`, word for word; a link to a page is written as its name. Section 4's scoreboard went with pull request 826. Section 6's queue is the `hardening` milestone now.

#### 2. The standard

**The loop** (#106, "The loop"): a ranked research queue in the repo (section 6). A code lane takes one item into its own worktree and returns three things: **the change, the proof, and the nothing-changed evidence** (the differential report, the bench delta, the fixtures' diff). **A review lane on a different model reads the diff cold.** Small PRs, **one concern each**; refactors never mixed with behavior. Nightly: mutation, fuzz, bench; the fuzz crate is also checked on every PR (the `build` job's `cargo check --manifest-path fuzz/Cargo.toml --locked --all-targets`, and the `locks` job reads its lock against the root's, #301), so a fuzz hour is never lost to a target that stopped building. Quarterly: the scoreboard re-baselined upward. LOW's fleet is the canary on the previous version until a release has soaked a day; rollback is the target symlink and the tag. The lanes' shared rules are `lanes/README.md`.

**The blast-radius classes** (#77, as the epic #106 gives them):

| class | where the epic names it | what lands it |
|---|---|---|
| cold path | Phase 1, "structure (cold paths)" | green CI ("Cold-path PRs merge on green CI") |
| hot path | Phase 2, "the spend path (hot; differential proof, mutation floor, adversarial review, the mainnet gate)" | the full proof: the differential proof (#70), the mutation floor (#75), an adversarial review, and the mainnet gate |

The epic's own words for the two classes (#106, "The loop"): "Cold-path PRs merge on green CI; hot-path PRs need the full proof." The epic classes no other phase; a PR of Phases 3 to 6 is classed at landing by the captain.

**The captain's addition** (2026-10-23, not the epic's): a PR of any phase that touches the spend path is hot. The reason: #78 (Phase 1, cold by its phase) rewrites the spend path, and its exit test already demands the differential proof, so the class follows what a PR touches and not only the phase it sits in.

**Never without the owner's word** (#106, "Never without the owner's word"): the wire contract, spend semantics, crypto, the pins, environment variable names, the database schema, any release, any spend from a wallet. An optimization that would change a BRC-100 shape is a named deviation with its measurement, landed only on the owner's word and recorded in the extensions document (#106, "BRC-100"; #100).

**The lines** (#106, "The lines"; #107): the programme lands on `beta`; `main` is the stable line; every change is born on `beta`; `main` takes a stable roll-up of six classes; `beta` merges into `main` once, at the cut, on the owner's tag (`RELEASING.md`, "The direction rule").

#### 3. The phases

Each line is the phase's issues and its exit test. The epic gives no exit line per phase; each line below gathers the exit tests of the phase's issues (each issue carries its own **Exit test**), and the phase exits when all of them hold.

| phase | issues | exit test |
|---|---|---|
| 0, the oracle | #107 #110 #69 #70 #71 #72 #73 #74 #75 #76 #77 #100 | a refactor PR carries a zero-difference differential report, CI renders and checks every row of the scoreboard, and every lane brief cites its queue line |
| 1, structure (cold) | #78 #79 #80 #81 #82 #83 #84 #85 #101 | the env and prefix lints pass with empty allowlists, the three largest files are under 800 lines, and the HTTP handlers and CLI call `Engine` only with zero differential change |
| 2, the spend path (hot) | #86 #87 #88 #89 | the bench shows no HTTP call in the spend path and p99 at 10,000 coins under the target, with the wire fixtures unchanged and the mainnet gate passed |
| 3, throughput | #90 #91 #92 #93 | sustained spends per second at the target with the outbox draining, proof lag within one block for 99 percent, BEEF p99 under 10 KB at depth at most 3 |
| 4, fleet | #94 #95 #96 | the 1,000-tenant load test on one machine keeps the door's p99 within the target, with one feed subscription and one explorer budget per process |
| 5, hardening | #97 #98 #99 | the chaos suite runs on every PR, two builds of a tag are identical and signed with an SBOM, and RELEASING.md carries the canary and rollback policy |
| 6, the engine API and the desktop app | #102 #103 #104 #105 | `bsv-wallet-core` builds with no axum and no clap, and the desktop app and both scenario drivers pass the same scenarios |

Since the hygiene pass of 2026-10-27 (#316) the milestones name the lines (`0.19.0-beta.N` on beta; `0.19.0`, reached only at the gate, for Phases 0 and 1; `hardening` for Phases 2 to 6, each issue carrying its phase label) and the labels are the stack's six; each phase's later issues stand under its heading in the queue below, which ranks them all. The gate on main is the owner's word of 2026-10-27: "no merge to main until god tier and 110% confidence nothing breaks and we in conformance with other SDKs and all other sdk issues are logged on their repos". Beta merges into main only when every scoreboard row reads at target with recorded evidence, every phase has exited, the gates and the production reads are green, and conformance with the other SDKs is proven (the divergence list empty, or every row carrying a filing number on the other SDK's repository or the word "ours" with its reading); never at a phase exit.

#### 4. The scoreboard

The targets are the epic's table (#106, "The scoreboard"); a target joins this table as a row when its measure exists in the tree (the bench baseline of #71, the load test of #96). The rows below are the records as they stand, rendered by `tools/scoreboard` and never edited by hand: a PR that moves a record (re-records `ratchets.json`, adds a fixture, moves a floor in `nightly.yml`) runs `python3 tools/scoreboard --render` and commits the table with it; the CI job `ratchet` runs `--check` and fails on a stale table, and on any number that moved the wrong way from the base ref's tree (`--base`: no floor, fixture count, scenario count or rule count may fall, and no allowlist may grow but by a recorded exception: a row of `allowlist-exceptions.json` naming the rule, the file and the exact counts at the base and in the tree, one row per rise, whose issue the rule's row below names, #546). The ratchet record names its instrument (#127): the sha256 of `tools/ratchet` and its clippy config, so `tools/ratchet --check` refuses a record another tool made and a PR that changes the tool re-records in its own commit after the tool's, in the same PR, with the reason. If the instruments differ, CI also checks the PR's tree with the base's tool against the base's record. A record that is absent renders as a row that says so; a record that is present and does not parse fails the job, naming its file and field. The architecture rows count the `ALLOWED` literals of `tests/arch_*.rs` themselves, never a doc's prose. The measured column of the floors is `docs/scoreboard/mutants.json`, copied from a measurement run's own artifacts in the shape the tool's header defines; until it exists every floor reads "unmeasured". A floor moves only on a record a measurement produced: the schedule is gone since #303, so that is a dispatched run, or run 40473522272, the last scheduled one. The census cells (#380) are two more records in the same way, each written by the captain or a lane from the run it names and in the shape the tool's header defines: `docs/scoreboard/fuzz.json`, the fuzz hours of each target of `fuzz/Cargo.toml` from a dispatched Nightly, the output of `tools/fuzz-record <run>` and never typed (#445; its executions, corpus additions and crashes, a crash never hidden; a target the record does not name reads "unmeasured"), and `docs/scoreboard/differential.json`, `tools/differential`'s verdict line and its `--same` floor from a Differential run ("no report yet" until it exists; an INCOMPLETE report renders INCOMPLETE, never a verdict). Against the base, no measured fuzz target may be lost, no crash count and no same-build floor may rise, and a complete report may not turn incomplete. How each number is counted: `RATCHETS.md`, `WIRE.md`, `NIGHTLY.md`.

#### 5. The three crates and the stack

One scoreboard, three crate rows: this one, `Calhooon/bsv-wallet-toolbox-rs#80` and `Calhooon/bsv-rs#101`, the same standard on all three; the libraries' lanes and landings are the stack keeper's (#106, "The three crates and their dependents"). A change to a transition, a word or the evidence rule is a witness scenario in the stack before it is a CLI change; every issue carries a **Stack alignment** line naming the charter section, the tests T1 to T6 or the ruling it refines (#106, "Staying in line with bsv-stack-lean").

#### 6. The research queue

A lane takes the highest open line it can work; **every lane brief cites the queue line it works** (`Queue: Qn`), and a brief without one is not launched. A line's number never changes: a new item takes the next number and its rank is its place in the list; a landed item is struck from the list by the PR that closes its issue. Format: `Qn: #issue title; why next; what it waits on.`

**In flight, not in the queue** (a PR open or landed, the issue awaiting its exit check): #69 (PR 121 landed), #71 (PR 125), #72 (PRs 112, 134, 135, 137 landed), #73 (PR 111), #74 (PR 131), #75 and #76 (PR 123 landed), #77 (this document), #110 (PR 116).

**Phase 0, the oracle**

- Q1: #70 the differential harness, old binary against new on recorded inputs; the nothing-changed evidence every refactor of Phase 1 must carry, and #78 waits on it; waits on nothing (the wire fixtures of #69 are on `beta`).
- Q25: #140 internalizeAction accepts a payment whose transaction does not verify; a stranger's invalid spend is taken as a coin, ranked here because it is the programme's one correctness defect (its phase is 1); waits on the toolbox (`Calhooon/bsv-wallet-toolbox-rs#103` codes the check in the toolbox's internalize path) and the owner's word (spend semantics); the CLI's wire fixture 103 changes, in its own commit, when the toolbox's fix ships in a beta prerelease.
- Q2: #100 BRC-100 conformance at a pin; the extensions document every shape question (#117, #122) is settled against; a lane is on it now; waits on nothing.
- Q3: #130 the stack's wallet-gate vectors in the vectors job; the gate checked against the Lean definition's rows on every PR, the ground #88 is proven against; waits on nothing (the stack's #184 landed).
- Q5: #126 ratchet: a unit test for `check()` against a base record; the base comparison has never executed; waits on nothing.
- Q6: #127 ratchet: a tool fingerprint in the record; a PR that edits the tool changes what is counted unseen; waits on Q5 (the same function, landed in turn).
- Q7: #132 ratchet `--record` refuses a toolchain other than the pinned one; a re-record under the wrong toolchain is written today; waits on Q6 (the same file, landed in turn).
- Q8: #124 raise `src/explorers.rs`'s mutation floor to 80; its ask is met: run 40473522272, the last scheduled Nightly, measured it at 82.6 and its floor is 82 (`docs/scoreboard/mutants.json`, its row in section 4), and PR 308 closes it. One floor stays below 80: `src/tracker_host.rs` at 75 (75.4 measured) against #175's ask of 80; #173 and #174 are met (86 and 100); waits on nothing.
- Q9: #119 the e2e harness's `relinquishOutput` body shape; the harness sends a body the server answers 422; waits on #110 (its exit test is a consumers' fixture).
- Q10: #122 the places the served shape disagrees with BRC-100 or itself; each a recorded decision; waits on Q2, and each shape change on the owner's word.
- Q11: #117 the refusal shape `HTTPWalletJSON` expects; Zanaadu and teragunv2 read our refusals as transport errors; waits on Q2 and the owner's word (the wire contract).
- Q12: #107 the beta line; CI runs on `beta` and `release.yml` holds the tag rules already, RELEASING.md names `beta` once and the two lines and their cadence are not written there yet; waits on nothing (the captain's; any release is the owner's word).
- Q44: #136 hermetic e2e: block the runner's egress at the OS, not only the proxy wall; a client that ignores the proxy environment would reach the network unseen; waits on #74 (PR 131).
- Q45: #142 a nightly bench run on `beta` so the CI runner's CPU entries reach the gate's run count; the bench gate of #71 gates only on an entry that carries `MIN_RUNS` runs (`tools/bench-compare`); waits on #71 (PR 125) and #76's nightly.

**Phase 1, structure** (the epic's order, then the phase's later issues)

- Q13: #78 one spend function for send, drain, split and gift-send; four copies of the spend become one and the duplication ratchet falls; waits on Q1.
- Q14: #79 one evidence layer and one report type for the repair passes; brings the three largest files under 800 lines; waits on Q1.
- Q15: #80 typed configuration, loaded once; empties the env-read rule's allowlist; waits on #73 (PR 111), and any knob's name on the owner's word.
- Q16: #81 typed errors end to end; empties the prefix rule's allowlist; waits on #73 (PR 111) and Q1.
- Q17: #82 feature flags: ui, gift, fleet, mcp; the minimal build's crate count; waits on #74 (PR 131, scenarios 1 to 19 hermetic).
- ~~Q18: #83 docs/ARCHITECTURE.md~~ (closed 2026-10-23, PR 114).
- Q19: #84 observability: a stats line, a metrics route, request ids; the refusal counter the hermetic e2e asserts; waits on #74 (PR 131).
- ~~Q20: #85 the unwraps in tracker_words_witnesses.rs~~ (closed 2026-10-23, PR 115).
- Q21: #101 the engine's public surface; the seam Phase 6 is built on; waits on Q1, Q13 and Q14.
- Q22: #118 the MCP's `create_action` cannot send the scoped `allowPending`; waits on #110 (the MCP's consumers' fixture).
- Q23: #120 daemon discards the server task's result; a listener fault leaves the daemon up; waits on nothing.
- Q24: #138 the bearer is checked before CORS; a browser client cannot reach an authenticated server; waits on the owner's word (the wire contract).

**Phase 2, the spend path** (hot: every line needs the full proof of section 2)

- Q26: #86 the lock covers allocation only; the order-of-magnitude throughput step; waits on Q1, #71 and #74.
- Q27: #87 a local header chain fed by the chain feed; no HTTP call at the door; waits on Q1 and #74.
- Q28: #88 the verdict as a maintained column; the 10,000-coin p99, proven equal to the Lean `offerable` by replay; waits on Q3 and Q1.
- Q29: #89 the gate's reads behind a toolbox API; the SQL rule's allowlist for the gate; waits on #73 and the toolbox's API (the stack keeper's).

**Phase 3, throughput**: Q30 #90 the broadcast outbox (waits on Q26); Q31 #91 proofs pushed, not polled (waits on #74); Q32 #92 the coin policy engine (waits on #71); Q33 #93 the BEEF size budget (waits on Q32). Each why: the phase's exit test, section 3.

**Phase 4, fleet**: Q34 #94 one monitor loop, per-tenant writers; Q35 #95 shared header chain and explorer budgets; Q36 #96 the sharding guide and the 1,000-tenant load test. Each waits on Phase 3's exit.

**Phase 5, hardening**: Q37 #97 the chaos suite (waits on #74); Q38 #98 reproducible and signed builds; Q39 #99 the canary and rollback policy (waits on #107).

**Phase 6, the engine API and the desktop app**: Q40 #102 the crate split (waits on Q21); Q41 #103 the event stream (waits on Q21); Q42 #104 the desktop shell (waits on Q40); Q43 #105 the in-process scenario harness (waits on Q21).

#### 7. Pointers

- The epic and its phases: #106; the milestones name the lines since #316 (`0.19.0` holds Phases 0 and 1 and is reached only at the gate, `hardening` Phases 2 to 6 with the phase as a label; `0.19.0-beta.2` the pin).
- The machine: `~/bsv/bsv-stack-lean/docs/charters/wallet.md` and `lean/Wallet.lean`; the six tests: `~/bsv/bsv-stack-lean/docs/BSV-NORTH-STAR.md` lines 25 to 36.
- The oracle's records: `ratchets.json` and `RATCHETS.md`; `WIRE.md` and `MANIFEST.json`; `NIGHTLY.md` and `nightly.yml`; `ARCHITECTURE.md`; the e2e harness `run.js`. Coming with their PRs: `docs/ARCH-RULES.md` and `tests/arch_*.rs` (#73), `docs/DEPENDENTS.md` (#110), `benches/baseline.json` (#71), `docs/E2E-HERMETIC.md` (#74), `docs/BRC-100-EXTENSIONS.md` (#100).
- The tools: `tools/ratchet`, `tools/scoreboard`, `tools/check-links` (every relative link in `docs/**/*.md` resolves, and an anchor names a heading of its target), and `tools/check-cites` (the architecture's named citations and file-table line counts agree with its pinned commit); the CI job `ratchet` runs them. The planted cases are `tools/test_scoreboard.py`, `tools/test_check_links.py` and `tools/test_check_cites.py`, run by the same job.

### The wire fixtures, pin by pin

What `docs/WIRE.md` carried beside how to read and change a fixture: each pin's and each release's fixtures, word for word. What one fixture shows today is `tests/wire/MANIFEST.json`.

#### Paragraphs cut from the sections the page keeps

Each as it stood, under the heading it stood under.

##### From "References, at pins"

The field names are BRC-100 at `5119a9b` (2026-10-19), the line's pin of record: `git -C ~/bsv/brcs show 5119a9b:wallet/0100.md`. Its listOutputs module views admit a decimal-string balance and `spendable: false`; bsv-rs #105 supplies those JSON shapes at beta.2. This corpus records the ordinary basket view. The internalize-only 1,000-byte instruction bound already holds (fixture 123); createAction output instructions remain unbounded. The pin's varint changes are binary-wire changes and do not cross this JSON server. The beta.1 argument types do not change their JSON ranges or defaults; #198's paging checks are recorded in fixtures 129 to 140, fixture 141 records signAction's unchanged type refusal, and fixture 142 records listActions' unchanged offset type refusal.

##### From "What the run judges"

The pinned host map (#140) serves the typed `REVIEW_ACTIONS` carrier as
`HTTPWalletJSON.ts` serializes it: HTTP 400 with `isError: true`, numeric
`code: 5`, `message`, `reviewActionResults` and `sendWithResults`. The
optional `txid` (hex), `tx` (byte array) and `noSendChange` (outpoint strings)
are omitted when absent. Each review result retains its competing txids
and BEEF; competing BEEF uses the reference's numeric-key byte object.
The code census reads numeric as well as string codes. The served-body
round trip through bsv-rs beta.3's `HttpWalletJson` checks all five members.
The ordinary classifier is deleted (#330). The table maps the published
reference classes directly. Generic `WalletError` faults retain their Display
and serve 400 ERROR; typed `TransportFault` serves 502 SERVICE_ERROR, with no
busy promise. Since the beta.4 pin (#342, bsv-rs #439) the toolbox's faults
are typed, `WalletFault` by its family: `Transport` and `Service` serve 502
SERVICE_ERROR (fixture 085), `Storage` and `Internal` 500 INTERNAL_ERROR
(fixture 089), a family a later package adds 500; the Display is the same
as the untyped fault's. An abort refused on stored acceptance is the typed
`AbortAccepted` record: its status is its class's, as the table maps it
(the status guard's `InvalidParameter` 400, the stored-acceptance guard's
`InvalidOperation` 409), and the record selects the recovery hint served
after the message, `(hint: the wallet holds an accepting word for this
transaction (<its known transaction, status and accepting word>); it stays
until a proof, node verdict or competitor's checked proof decides it)`
(fixture 124), never read from the words. An input the stack could not
judge (`TransactionNotJudged`, bsv-rs #452) is answered by its cause: a coin
or spend before Genesis 409 CONFLICT, the tip, activation heights, source
height or work budget 500 (no world reaches it; the toolbox's not-judged
refusals at the doors are `SpendRefused`, `InvalidParameter`). Invalid BEEF
folds into VALIDATION_ERROR, and incomplete ancestry into CONFLICT without
the former coin member. Prove and abort use InvalidParameter; missing/expired
sign sessions use NotImplemented, which the signAction door serves as the
caller's 400 VALIDATION_ERROR, as abort's (#122 item 5, fixture 040). Relinquishing an unknown certificate is the
toolbox's `BadRequest` refusal since beta.4 (#344, toolbox #430; fixture 045),
`Result must exist and be unique.`, served 400 VALIDATION_ERROR.

A payment `internalizeAction` recorded and no broadcaster has taken is held, not refused: the wallet goes on sending it. The door answers the reference's review-actions error (rows 312 and 316; until this line it answered 200 `accepted: true`), because a client of the wallet interface throws that one as a typed error, with the payment's txid and `sending`, and any other body as a failed request. The body, at HTTP 400:

- `isError` `true`, `code` the number 5, `message` what to tell the payer: `held: this payment is valid and no broadcaster has taken it yet; the wallet goes on sending it; do not ask the payer for a new payment`;
- `txid`; `sendWithResults` (`sending`) and `reviewActionResults` (`serviceError`, or `invalidTx` or `doubleSpend` where the broadcasters said so);
- `broadcast`, the host's word on the post, as on a 200.

Held is told from refuted by the type of the wallet library's review alone (`src/receive_door.rs`): a payment a proven competitor beat is the same error with `failed` and `doubleSpend`; `sending` is what says held. The same payment presented again while it is held answers the same (row 316). `GET /tx/{txid}` adds `received` (`state` `held`, `ended`, or `beaten` when a payment it was built on lost a coin to another transaction, `message`) for such a payment alone (row 313). Once its hold has ended, presenting it again is refused today, 400 `VALIDATION_ERROR`, by the wallet library (`tests/served_internalize_door/door_word.rs` pins it); the ruling is that it is taken up anew.

Fixtures 129 to 140 record the five paging calls at `limit: 10000` (200)
and above it at `10001` (400 `VALIDATION_ERROR`), plus `listOutputs` with
`limit: 0` (400) and `offset: -1` (200). The limit messages preserve the
reference's `at least 1 length.` and `no more than 10000 length.` words,
followed by the bound and supplied value. Absent limits and offsets still
pass untouched; fixtures 035, 036, 048, 053 and 054 retain their bytes.
Fixture 134 records BRC-100's newest-first paging (`wallet/0100.md:911`):
the negative offset passes unchanged, returning an empty page with its true
total in the fresh world. A served test with two stored outputs checks that
`offset: -1` returns the newest one and `offset: 0` returns the oldest.
Fixture 141, `signAction.sequenceNumberAboveType`, records the type's refusal
of `4294967296` before the handler, 400 `VALIDATION_ERROR` since #122 item 3
(a 422 in text before): the `u32` type already enforces
the BRC bound. Fixture 142, `listActions.offsetAboveType`, records the same
type boundary for its unsigned offset. Their transport shape belongs to
#117 and #149. All 128 earlier fixtures remain byte-identical.

`119-arc-callback.storeBusy.json` records the callback's typed store busy
(#226), through the same `AppError::store_busy` arm as the host reads and
abort pre-check. Only this busy answer moves from beta's 400 `BAD_PAYLOAD`
to 503 `STORE_BUSY` with `Retry-After: 1`; other callback failures keep their
codes and messages. Fixtures 064 to 069 and 080, and all 118 older fixtures,
remain byte-identical.

`120-createAction.namedChange.json` records the toolbox's refusal after the
gate offers a named coin of our own change (#234): `400 VALIDATION_ERROR`,
with `Validation error: The inputs[0] parameter must be an unmanaged input. Change outputs are managed by your wallet.`
(toolbox #241), naming the input index. The request omits `allowPending`.
This is the served decision, explained in A word after the door (`GATE-VECTORS.md#a-word-after-the-door`).
The dedicated world supplies made change because the existing seeded coins
are incoming and the funded spends leave none. It is recorded last;
all 119 earlier fixtures remain byte-identical.

`082-options.auth.createAction.json` records the preflight under the
bearer passing (#138, PR 307): the CORS layer now wraps the bearer, so a
browser's `OPTIONS`, which carries no credentials, is answered 200 with the
CORS headers and an empty body, as the `fresh` world's 076 is; it was
401 `UNAUTHORIZED` with no CORS headers, the defect this page named. The
bearer's refusals 070, 071 and 073 keep their status and body and gain the
CORS headers (`access-control-allow-credentials`, `-expose-headers`,
`vary`), so a browser's script reads the 401 instead of a network error.
All 138 other fixtures remain byte-identical.

##### From "Closed server defect, retained in the corpus"

| fixture | what is served | closed defect | issue |
|---|---|---|---|
| `103-internalizeAction.badUnlock.json` | `400 VALIDATION_ERROR`, the verifier's offset and OP_EQUALVERIFY reason, nothing stored | beta.0 accepted the invalid spend. Toolbox #103 closed it at beta.1; #330 maps its typed InvalidParameter at beta.3 | #140, #277, #330 |

##### From "Changing a fixture on purpose"

CI's `wire` job replays only: it fails before cargo runs if `WIRE_RECORD` is set to anything, the empty string included, and it refuses a run that left a fixture changed. CI runs the binary under cargo-nextest, one process per test (#472): the harness's lock serializes the worlds within a process, whose permission audit they share, and each process has its own, so the tests replay at once.

##### From "Nothing leaves the machine"

The worlds use the toolbox's real `Services`, pointed at the stubs, not its `MockWalletServices` (whose `post_beef_success` the ARC stub stands in for): the router's state is `Arc<Wallet<StorageSqlx, Services>>`, a concrete type, and the brief allows no change under `src/` for it.

The remaining #277 intake was re-read in the fix round (finding 4):
bsv-rs #262 does not re-sign direct acquisitions; #280's retained signed
Peer text is not reconstructed by the host; #285's correctly rounded
number reader is feature-unified, with the host's integer field types and
bounds unchanged. Toolbox #202's remote storage wire has no direct CLI
caller. Bsv-rs #240's non-exhaustive stream enums have no CLI matches;
the toolbox's fallback refuses an unknown verdict. Bsv-rs #246 concerns
the binary wallet certificate writer; direct JSON acquisition's separate
field-size gap stays toolbox #374. The #105 shape moves were checked
toward HTTPWalletJSON, with no away-moving served byte found. The CLI
calls no #310/#315 IdentityClient publication helper; its explicit
proveCertificate path is covered above. Toolbox #395's internalize
verifier is uncapped at this published pin, without a host memory-limit
parameter. PR 332 has one checked line per item with these findings.

#### The beta.2 pin (#277)

The corpus now has 160 rows. Bsv-rs #105 flattens key-linkage results and
certificate list entries, spells the certificate type `type`, and carries
key-linkage bytes as arrays. The positive direct-acquisition row uses a
32-byte type and serial number with a canonical DER signature; the earlier
spelling probes still show the class served when their arguments refuse.
At that historical pin ordinary refusals were erased; #330 below replaces
that classifier at beta.3.

Rows 143 to 146 declare ten unlocking bytes, refuse eleven without consuming
the unsigned action, list that state and complete it with a shorter script
(toolbox #216). Rows 147 and 148 take a coin while the gate reads its headers,
then record the toolbox's typed review refusal as HTTP 400, numeric code `5`,
and the
remaining state (#245/#264, bsv-rs #339). Rows 149 to 154 cover BRC-177 grammar
and capability refusals, and remittance exclusivity before BEEF work.

At beta.2 rows 155 and 156 recorded 200 at and above the 1 MiB field
bound; beta.3 now verifies and decrypts fields before storage (toolbox #374). Row 157 refuses a 73-byte non-DER signature at its argument
gate. `tests/certificate_pin.rs` separately checks the certificate type's
1 MiB field, 16 MiB frame and 72-byte signature bounds and verify-false.

Rows 158 to 160 close finding 3: a stored encrypted certificate field and
master key, `proveCertificate` with `fieldsToReveal: []` returning an empty
keyring, and a 31-byte serial refused before recovery (toolbox #240).
The serial fixture reaches the public argument validator (#311), which
already enforces exactly 32 bytes before the helper. The empty disclosure
previously released all stored fields. The new rows preserve every older
fixture's number and are recorded with their reasons in the manifest.

Discovery rows 053, 054 and 137 to 140 retain their bytes: the fresh world
holds no certificate whose subject they ask and reads no trust settings, and
attribute discovery has no local leg; above-bound requests stop at the host's
page guard. The trusted answer is the beta.4 pin's (below).

#### The beta.3 pin (#338)

The corpus has 174 rows. All moved and new files are named with their cause
in the single recording commit. Toolbox #404 removes the SDK Display's generic
wallet-error prefix from ordinary refusals, with statuses and codes from the
class table above. Toolbox #374 requires valid signed, encrypted certificate
material, including the disclosure fixtures; #343 sources the 64 KiB
decrypted-field bound in bsv-rs 0.9.0-beta.4
`src/auth/certificates/bounds.rs:26` (`MAX_DECRYPTED_FIELD_BYTES = 64 * 1024`),
applied at `master.rs:325-329` by toolbox 0.14.0-beta.4
`src/wallet/direct_acquire.rs:188-197` (the lines re-read at the beta.4 pin).
The reference applies the bound at issuance and at decryption only
(`MasterCertificate.ts` `createCertificateFields` and `decryptField`), and
this stack also at direct acquisition through toolbox #374's keyring proof,
a divergence from the reference's store-as-given (toolbox
`docs/ARCHITECTURE.md` section 7, row D26 at a8107be2, toolbox PR #476). Row 155 passes construction and
verification at the 1 MiB encoded-field bound, then fails that plaintext
check. Row 156 is non-canonical base64 and fails construction before the
separate verify bound; row 157 fails canonical-DER argument validation.
Rows 173 and 174 prove storage at the SDK's decrypted bound. Rows 161 to 165 pin SDK #415/#420 validators;
166 and 167 pin toolbox #383 descriptions; 168 pins #376's label before a bad
derivation; 169 pins the tracker's typed transport fault; 170 and 171 pin SDK
#427's compressed linkage aliases; 172 pins SDK #384's protocol before a bad
description. The existing certificate key order in 042 to 054 is inspected
alongside the recording. SDK #379 is absent, so no BRC-56 HMAC tag is changed.
Toolbox #388 is absent, and discovery remains #331's separate change.

#### The beta.4 pin (#347)

The corpus has 176 rows, recorded once after the code (the moved and new
files named with their cause in the recording commit). Rows 045 (#344, the
relinquish refusal), 085 and 089 (#342, the typed fault's status), 124 (#342,
the abort record's hint) and 147 (toolbox #389, `competingBeef`) move; rows
175 and 176 are new and come last, so no earlier number moves. Two worlds
join the list: `trusted`, whose wallet reads `TRUST_SETTINGS` through the
CLI's typed config naming the harness certificate's certifier (#331, toolbox
#388), and `stranger`, whose settings name another key; each holds the
harness's certificate, acquired through the served door when the world is
built. Row 175 answers that certificate with `certifierInfo`, the toolbox's
transform of the setting (a description within 5 to 50 bytes and an icon
named, so it is the configured entry), read against bsv-rs's result rows
R74, R76, R79, R80, R47 and R49; row 176 drops it. Row 051 does not move:
its world still holds the row 050 relinquished, and the toolbox's lookup
includes soft-deleted rows, as the reference's `verifyOne` does. No
TEXT-DIFF row of toolbox #392, #416, #422, #426, #450, #453 or #464 is
reached by a fixture; no recorded `createHmac` key has a leading-zero X
coordinate (bsv-rs #379); the certificate key order in 042 to 054 is
unchanged (serde_json without `preserve_order`). Row 145 stays the one known
refusal of bsv-rs's result rows (R56, #371, ts-stack #1451).

#### The beta.5 pin (#376)

The packages alone move no row: before the seed change below, the wire,
consumers and BRC replays under bsv-rs 0.9.0-beta.5, toolbox 0.14.0-beta.5
and bsv-tracker 0.9.0-beta.5 were clean. One row moves, for #371: the
harness's seed wrote the literal `c` as every seeded coin's
`output_description`, one byte under BRC-100's 5 to 2000 (R51), and now
writes the coin's own reason (`a funded coin`, `a caller puzzle`, `a received
coin`, `our change`). Row 145 (`listActions.afterOverlongSpend`) is the one
fixture that shows a seeded coin's description: its stored unsigned
template's input reads `a caller puzzle`. bsv-rs's R56 accepts an `unsigned`
action's input with no `unlockingScript` from this pin (bsv-rs #491, PR #539),
so row 145 now passes R51 and R56. Every recorded 200 answer of the wire and
consumers corpora (97 wallet calls, their volatile values denormalized and
fixture 159's bound certificate resolved) passes bsv-rs 0.9.0-beta.5's
result rows; nine 200 rows are host routes no wallet client reads
(`/permission-audit`, `/chain-feed`, `/tx/<txid>`, `/arc-callback`). No row
reaches toolbox #509's hold text (every wire world carries a tracker), the
discovery doors' chain evidence (toolbox #502: no world has an overlay, so
053, 054, 137 to 140, 175 and 176 answer from the local and configured
records), a work-budget refusal (bsv-rs #519), or a lenient or `05`-tagged
key (bsv-rs #498, #550); row 026's non-hex key keeps its words, and the
doors read a key argument as at beta.4 (#377).

#### The divergence rows (#122, items 3 to 7)

The owner's word of 2026-11-01 (23.8, through the keeper), as given:
"one rule applied per item without a word per item: where the BRC and the
MetaNet Client agree, the server follows them; where they disagree, the
client's published behaviour is the port's and the BRC amendment is filed
in the stack's cadence; docs/BRC-100-EXTENSIONS.md only where the client
itself extends". BRC-100 is read at `5119a9b`; the amendment drafts are in
`docs/brc100/`. Item 7 is outside the rule: neither the BRC nor the client
names `allowPending`, and the client does not extend there, so no clause of
the rule decides it; it is decided by the extension's own consistency.

| item | call | served | fixtures | clause |
|---|---|---|---|---|
| 3 | every call's body | the framework's rejections `{code, message}` at 400 `VALIDATION_ERROR`, the wire field's name (`protocolID`); a body is JSON under any content type, and a request with none is the call with `{}`, as the client reads them | 031, 032, 141, 142 moved; 177 (`text/plain`, the call's 200) and 178 (no content type, `{}`'s 400) new | they disagree on the refusal: the client's 400, the draft `docs/brc100/http-refusal-body.md`; the content type, which the BRC never names, read as the client reads it by the captain's decision (the second D ensemble on #122, 3/3 follow) |
| 4 | a store fault | 500 `INTERNAL_ERROR` at the spend guard and at every wallet call | 088, 089 unchanged, their notes added | they agree on one answer; already one class since #342 |
| 5 | `signAction` | an unknown reference 400 `VALIDATION_ERROR`, as `abortAction`'s | 040 moved; 041 unchanged | they agree: the caller's 400 at both doors |
| 6 | `getVersion` | `bsv-wallet-cli-<major>.<minor>.<patch>` (`bsv-wallet-cli-0.19.0` at 0.19.0-beta.4) | 007, 008 and the consumers' `dolphinmilk/01`, `low-fleet/02` moved | they agree on `[vendor]-[major].[minor].[patch]`, 7 to 30 bytes |
| 7 | `createAction`'s `allowPending` | a value that is not a word 400 `VALIDATION_ERROR` naming the words | 038 moved; 055's audit loses 038's entry | no clause of the rule: neither names `allowPending`; this wallet's extension, decided by its own consistency |

#### The beta.6 pin (#386)

The corpus has 179 rows. One row moves and one is new, both named with their
cause in the recording commit; the packages move no other byte. Row 026
(`revealCounterpartyKeyLinkage.badKey`) moves in class and text: the four key
doors (`parse_counterparty`, and the two linkage doors' `counterparty` and
`verifier`) read a caller's key through bsv-rs 0.9.0-beta.6's
`wallet::validate_public_key` (#579), the reference wallet's
`validatePublicKey` (`validationHelpers.ts:185-191` at edf6e03), in place of
#377's host reader, so `02zz` is a `WalletRefusal` of class InvalidParameter,
400 `VALIDATION_ERROR` `The counterparty parameter must be hexadecimal
string.`, where beta.5 answered 400 `ERROR` `invalid hex string: Invalid
character 'z' at position 2`. The rule is stricter than #377's copy: an
uncompressed `04` key is refused and surrounding whitespace is trimmed; no
other fixture names such a key. Row 179 (`createAction.refusedGraph`, new,
last, after #122's 177 and 178) records a refused BEEF graph at the create door: an `inputBEEF` whose
unproven transaction's parent is neither carried nor stored, the toolbox's
`ValidationError` (InvalidParameter through the SDK boundary) served 400
`VALIDATION_ERROR` by its class; since toolbox #546 the text ends at the byte
count, with no dump path and no file written. Every recorded 200 answer of the
wire and consumers corpora (98 wallet calls: 70 wire, among them #122's row
177, and 28 consumers; the getVersion rows read with the package's version
core) passes bsv-rs 0.9.0-beta.6's result rows, none refused; the nine host-route 200 rows
and the eight bodiless preflight answers are not wallet calls. No world
faults a header service at a discover call (toolbox #521) or sends a 429
from one (toolbox #148), and no fixture reaches a script near the door's
100,000,000-byte stack memory figure (toolbox #395).

#### The beta.8 pin (#565)

bsv-rs 0.9.0-beta.8, bsv-wallet-toolbox-rs 0.14.0-beta.8 and bsv-tracker
0.9.0-beta.8 move together. The corpus keeps its 221 rows; four rows move,
each in its own recording commit with its cause, and the packages move no
other byte. Row 043 (`internalizeAction.invalidBeef`) keeps 400
`VALIDATION_ERROR` in the toolbox's beta.8 words: a wallet payment's subject
is read before storage reads the BEEF, `Cannot read the BEEF's subject
transaction to check payment outputs: BEEF error: invalid BEEF at byte 0:
BadVersion { word: 4022250974 }` (the toolbox's Hosts section). Row 086
(`createAction.unspendableCoin`) moves from 409 `CONFLICT` to 400 `ERROR`,
`BEEF error: ReaderUint8Array read exceeds available data`: the world's coin
stores four bytes as its creator's transaction, bsv-rs's `merge_raw_tx` now
refuses a raw entry that is not exactly one transaction (bsv-rs #798, #817),
and the toolbox's coin-gap reader classes only a missing transaction as a
gap (`create_action/beef.rs:610`), so the BEEF error reaches the door and is
served by type, as every `BeefError` is (#611). Rows 127 and 128 (the insertion at
the custom-instructions bound) take a payment of their own: the shared
`funded` world had already put the stranger's insertion into basket `wire`,
and the toolbox now refuses a basket insertion that moves an output between
application baskets, as the reference does; 127 answers `{accepted: true}`
and 128 lists the 1,000 bytes as before, under the new outpoint. In the
consumers' corpus, low-fleet 11 and x402-skill 07 take the same internalize
text as row 043, and low-fleet 09 and 10 (`allowPending` passes the gate)
stop at the same BEEF error as row 086 instead of signing (500), their world's
coins storing the same four bytes. Every recorded 200 answer of the wire and
consumers corpora (110 wallet calls: 82 wire and 28 consumers, the
normalized values read as values of their recorded shape) passes bsv-rs
0.9.0-beta.8's result rows, none refused; the fifteen host-route 200 rows are
not wallet calls.

#### The stable line's 0.18.4 and 0.18.5, served on beta

The stable line's 0.18.4 and 0.18.5 pin the toolbox's two `internalizeAction` rules (0.13.2: the wallet payment rule; 0.13.3: the basket insertion rules). This line carries both through its own pin, the toolbox 0.14.0-beta.8 (#565, its #819 and #823), whose `### Hosts` lines state each answer as a `WalletRefusal` of class `InvalidParameter`. Each answer the stable line's served tests read (`tests/served_internalize_payment.rs` and `tests/served_internalize_insertion.rs` on `main`) is pinned here by a row of this corpus, rows 222 to 250 recorded from the `internalize` world and 251 to 254 from the `internalize-held` world, all recorded last, or by two tests in `tests/served_beef_doors.rs` where a fixture would not fit (a sweep of 800 inputs, about 120 KB of transaction, is past 120,000 lines in a fixture, which writes `tx` one byte per line). Each refusal row is followed by a listing that shows nothing was stored: 232 (no transaction written after 223 to 231), 236 and 237 (after 235), 246 (after 239 to 241), 249 and 250 (after 248), 254 (after 252). Rows 248 to 254 pin three answers of the toolbox's `### Hosts` that the stable line's tests do not read. Rows 001 to 221 replay byte-identical, and the consumers' corpus is unchanged.

The two lines side by side: the stable line's status and code from its tests, this line's from its rows. Where both lines refuse by the same check, the messages differ by the stable line's `wallet error: ` prefix, except in two rows, each named in its row below: bytes that are not a BEEF, where the reader's text differs too, and the default basket, where the stable line's text opens `wallet error: ` and beta's opens `Validation error: `. Beta's refusals carry the toolbox's words alone.

| answer | stable (0.18.5) | beta (this corpus) | difference and its reason |
|---|---|---|---|
| a wallet payment in bytes that are not a BEEF (#819) | 400 `INVALID_BEEF` | 400 `VALIDATION_ERROR` (043) | beta serves a refusal by its class (#330): invalid BEEF is `InvalidParameter`, and this line has no `INVALID_BEEF` code; the stable line's text arm kept the code 0.18.3 served. The message differs past the prefix: the stable line's ends with its reader's version text (`BEEF error: Invalid BEEF version: 0xEFBEADDE`), beta's with its reader's own text of its type (`BEEF error: invalid BEEF at byte 0: BadVersion { word: 4022250974 }`) |
| an AtomicBEEF naming a subject it does not carry (#819) | 400 `VALIDATION_ERROR` | 400 `VALIDATION_ERROR` (223) | none |
| a wallet payment locked to the P2PKH of another key (#819) | 400 `ERROR` | 400 `VALIDATION_ERROR` (224) | beta serves the toolbox's `InvalidParameter` by class; the stable line's `Derivation mismatch` text has no arm and keeps `ERROR` |
| the same, in a sweep past bsv-rs's link budget (#819) | 400 `ERROR` | 400 `VALIDATION_ERROR` (`served_beef_doors`) | as the row above |
| control: the sweep paying the derived key (#819) | 200, stored | 200, stored (`served_beef_doors`) | none |
| a wallet payment not locked by the derived key's P2PKH, the toolbox's four shapes (#819) | 400 `VALIDATION_ERROR` | 400 `VALIDATION_ERROR` (225 to 228) | none |
| a basket insertion that carries a payment remittance (#819) | 400 `VALIDATION_ERROR` (BRC-29 sentence) or `ERROR` (derivation mismatch) | 400 `VALIDATION_ERROR` (154), `The output remittance parameter must be only insertionRemittance for basket insertion` | the toolbox on this line refuses it at the argument validator, before the rule reads the output (its 0.14.0-beta.8 Fixed: "refused by the argument validator, as before") |
| control: a wallet payment locked by the derived key's P2PKH (#819) | 200, stored | 200 (104, 238), stored as change in `default` (246) | none |
| control: a basket insertion with no payment remittance (#819) | 200, stored | 200 (102, 233), stored in its basket (236) | none in the answer; the stable test's script is a P2PK, these rows' a P2PKH of another key, neither held to the rule |
| a basket insertion naming the default basket (#823) | 400 `VALIDATION_ERROR`, six spellings | 400 `VALIDATION_ERROR` (229 to 231: `default`, `DEFAULT`, ` Default `) | the rows take the spellings the toolbox's 0.14.0-beta.8 names; the stable line needed a text arm for the 0.13.3 text, beta serves the class. The message differs past the prefix: the stable line's is `wallet error: The insertionRemittance.basket parameter must be a non-default basket`, beta's `Validation error: The insertionRemittance.basket parameter must be a non-default basket` |
| a basket insertion over a received payment (#823) | 400 `VALIDATION_ERROR` | 400 `VALIDATION_ERROR` (239) | none |
| a basket insertion over the wallet's own change (#823) | 400 `VALIDATION_ERROR` | 400 `VALIDATION_ERROR` (240) | none in the answer; the stable test makes the change with `Wallet::create_action`, this row names a seeded change coin (`P2PKH`, change, `storage`, `change`, its derivation), since this corpus records no action with a change output (its derivation is drawn at random, above) |
| a basket insertion over a change row with its derivation whose `provided_by` and `purpose` are not `storage` and `change` (#823) | not pinned by the stable line's tests | 400 `VALIDATION_ERROR` (252), `Validation error: The outputs parameter must be output 0 is wallet-managed change and cannot be reclassified as a basket insertion`; the coin kept in `default` (254) | the toolbox's 0.14.0-beta.8 `### Hosts`: wider than the reference's `isManagedChangeOutput`, which also requires `providedBy` `storage` and `purpose` `change`; such a row is refused here where the reference admits it |
| a basket insertion over an output in another application basket (#823) | 400 `VALIDATION_ERROR` | 400 `VALIDATION_ERROR` (235; 236 the output kept, 237 the basket not created) | none |
| a basket insertion naming the output's own basket in another spelling (`Tokens` for `tokens`) (#823) | not pinned by the stable line's tests | 400 `VALIDATION_ERROR` (248), `Validation error: The outputs parameter must be output 0 is already assigned to a different basket and cannot be reclassified as a basket insertion into Tokens`; the output kept in `tokens` (249), `Tokens` not created (250) | the toolbox's 0.14.0-beta.8 `### Hosts`: the basket is matched by its name as given; the reference matches the trimmed, lowercased name, so the request is refused here and admitted there |
| control: a wallet payment carrying a stray insertion remittance naming `default` (#823) | 200, stored as change | 400 `VALIDATION_ERROR` (241), `The output remittance parameter must be only paymentRemittance for wallet payment`, nothing stored (246) | the toolbox on this line refuses an output carrying the other protocol's remittance at its argument validator, as 154 refuses the converse; the stable line's toolbox reads only the protocol's own remittance and stores it |
| control: a basket insertion into a named basket (#823) | 200 | 200 (102, 233) | none |
| control: the same basket named again (#823) | 200 | 200 (234) | none |
| control: an output in no basket, or in `default` and not change, swept into a named basket (#823) | 200 each | 200 (243: an output of the wallet's own action; 244: an earlier insertion into `default`), listed there (247) | none |
| control: a row an earlier release left in `default`, listed and relinquished | 200 | 200 (222 lists it, 245 relinquishes it, 246 no longer lists it) | none |
| what a host holds from before: a payment admitted before the wallet payment rule, change of `default` whose script is not the P2PKH of its derived key, listed and relinquished (#819) | not pinned by the stable line's tests | 200 (251 lists it with its locking script, 253 relinquishes it, 254 no longer lists it) | the toolbox's 0.14.0-beta.8 `### Hosts`: `listOutputs` with `basket: "default"` and the locking scripts lists it, and `relinquishOutput` with `basket: "default"` and its outpoint takes it out of the basket |

No row of this line answers a 500, an `ERROR` where the stable line serves a named class, or a refusal after anything was stored.

#### The beta.8.1 pin

bsv-wallet-toolbox-rs moves from 0.14.0-beta.8 to 0.14.0-beta.8.1, the `internalizeAction` door read whole against the reference (the rows its stable line shipped as 0.13.4); bsv-rs 0.9.0-beta.8 and bsv-tracker 0.9.0-beta.8 are unchanged. At the pin commit, before any other change, rows 001 to 254 replay byte-identical (254 replayed, 0 differ), the consumers' 48 replay with no difference and the gate vectors show no divergence: no fixture moved, so no row of this corpus reached a request the release now answers differently. Rows 255 to 266 are new, recorded last from the `internalize` world (`tests/wire_harness/cases_internalize_door.rs`): the door's refusals a caller of this host can reach (257 to 262), the listings before (255, 256) and after (263, 264) that the recorder asserts equal, and the held transaction's accepting side (265, 266). Rows 267 and 268 (toolbox #831) name one `outputIndex` by a payment and an insertion, and by two insertions, on a new transaction, each followed by listings that show nothing stored (269 to 271). Rows 001 to 254 replay byte-identical, and the consumers' corpus is unchanged.

#### The stable line's 0.18.6, served on beta

The stable line's 0.18.6 pins the toolbox's 0.13.4, the same door. Each answer the stable line's served test reads (`tests/served_internalize_door.rs` on `main`) is pinned here by a row of this corpus or, where no world of the corpus holds it, by a test of this line's `tests/served_internalize_door.rs` (`served`), through the served router. Each refusal row is followed by a listing that shows nothing was stored (263 and 264 after 257 to 262; 266 after 265; 269 to 271 after 267 and 268). This host configures no permissions manager (`git grep -n -i permissions_manager -- src mcp/src` finds none), so the Hosts rows of a manager (an insertion basket or a label asked, `admin` names refused) are not reachable here and have no row on either line.

The two lines side by side: the stable line's status and code from its tests, this line's from its rows and tests.

| answer | stable (0.18.6) | beta (this corpus) | difference and its reason |
|---|---|---|---|
| no chain tracker (`CHAINTRACKS_URL=off`): every `internalizeAction` | 400 `VALIDATION_ERROR`, `No chain tracker is available to verify the BEEF: ...` | 502 `SERVICE_ERROR`, `wallet error: Service error: ChainTracker verification failed: the merkle proofs of a BEEF the wallet did not sign need headers, and no header service is configured (no chain tracker, no chaintracks_url)`, nothing written or posted (`served`) | this line's toolbox holds with no header source since 0.14.0-beta.6 (#509): a header fault, never a verdict about the payment, served by its family as 502; the stable line's 0.13.4 refuses it as a parameter. A named code on both lines, before any write |
| a BEEF root the tracker refutes | 400 `VALIDATION_ERROR`, `Invalid merkle root <root> at height <height>` | 400 `VALIDATION_ERROR` (257), `Invalid BEEF at byte 41: RootNotCarried` | this line's door verifies the BEEF in one pass against the roots the tracker confirms, so a refuted root is a root the BEEF's proof names and the tracker does not carry, named at its byte; the same code |
| an empty `outputs` | 400 `VALIDATION_ERROR` (its one new `classify` arm) | 400 `VALIDATION_ERROR` (258), `Validation error: The outputs parameter must be at least one output to internalize from the transaction` | beta serves the toolbox's `InvalidParameter` by class, so it needs no arm |
| one `outputIndex` named twice on a new transaction | 400 `VALIDATION_ERROR` | 400 `VALIDATION_ERROR` (259), `Validation error: The outputs parameter must be unique outputIndex values` | none |
| one `outputIndex` named twice on a transaction the wallet holds | 400 `VALIDATION_ERROR`, the row as it was | 400 `VALIDATION_ERROR` (260), the same sentence; the row as it was (264, 266) | none |
| control: the held transaction's output named once | 200, the row unchanged | 200 (265), the row unchanged (266) | none |
| one `outputIndex` named by a wallet payment and a basket insertion on a new transaction | not read by its test | 400 `VALIDATION_ERROR` (267), the same sentence; nothing stored (269 to 271) | the stable line's test names two payments alone |
| one `outputIndex` named by two basket insertions on a new transaction | not read by its test | 400 `VALIDATION_ERROR` (268), the same sentence; nothing stored (269 to 271) | as the row above |
| a wallet payment whose sender is an uncompressed public key | 400 `VALIDATION_ERROR`, `Wallet payment outputs require a sender_identity_key that is empty or a compressed public key` | 400 `VALIDATION_ERROR` (261), `Validation error: The senderIdentityKey parameter must be no more than 66 length.` | this line's argument validator reads the sender as the reference's `validatePublicKey` does (66 hex digits, compressed), ahead of the storage door; the same code |
| a wallet payment whose sender is empty | 200, stored with no sender | 400 `VALIDATION_ERROR` (262), `Validation error: The senderIdentityKey parameter must be hexadecimal string.`, nothing stored | the toolbox's 0.14.0-beta.8.1 `### Hosts`: "An empty `senderIdentityKey`, the stable line's 0.13.3 restore, is refused on this line" |
| control: each of the rows above made well | 200, stored | 200 (238: a proven payment, one output named once, its sender a compressed key) | none |
| the storage door's rows (an empty derivation part, a sender that is not a point), through the wallet door | 400 `ERROR` | 400 `VALIDATION_ERROR` (`served`): `Validation error: The derivationPrefix parameter must be valid base64 string` (and `derivationSuffix`), `Validation error: The senderIdentityKey parameter must be a valid compressed secp256k1 public key`; nothing written or posted | this line's argument validator refuses them as parameters before the storage door; beta serves the class |
| a payment merged over an output the store holds as spent | 200, left spent | 200 (`served`): the output reclassified to a custom row, marked spent, then the payment merged: managed change of `default` (`P2PKH`, `change = 1`), `spendable` and `spent_by` as the row held them, out of the balance; control: the unspent custom row becomes spendable change and the balance counts it | none |
| a spendable row with `spent_by` set, found and relinquished | 200 | 200, counted, found by the Hosts' query, `POST /relinquishOutput` takes it out (`served`) | none |
| a change row with an empty derivation, found and relinquished | 200 | not run here | this host's wallet door never wrote one on either line, and this line's argument validator refuses an empty derivation part (the row above) |
| restore: the wallet's own change, with the wallet's identity key | 200, the spend signs | 200, the spend signs (`served`) | none |
| restore: the wallet's own change, with an empty sender | 200, stored with no sender, the spend signs | 400 `VALIDATION_ERROR`, `hexadecimal string`, nothing stored (`served`) | the toolbox's Hosts on this line, as the empty sender above |
| restore: a received payment with the sender the row held | 200, the spend signs | 200, the spend signs (`served`) | none |
| restore: a received payment with an empty sender | 400 `ERROR`, `Derivation mismatch for output <n>: ...` | 400 `VALIDATION_ERROR`, `hexadecimal string` (`served`) | refused on both lines; this line's validator refuses the empty sender before the derivation is read. Under the wallet's own key: 400 `VALIDATION_ERROR`, `Derivation mismatch for output 0: ...` (`served`), the class served as for 224 |
| restore: a payment this CLI's own flows wrote, with the anyone key | 200, the spend signs | 200, the spend signs (`served`) | none |
| a row holding an empty sender | the spend signs | the spend signs, the row not rewritten (`served`) | none |

No row or test of this line answers a 500, an `ERROR` where the stable line serves a named class, or a refusal after anything was stored. The one status the lines do not share is the no-tracker answer, 502 `SERVICE_ERROR` here and 400 `VALIDATION_ERROR` there, both named and both before any write; and the CLI's own flows meet neither, since `fund`, `receive`, `sync`, `split` and `gift-claim` refuse by name before any network act with no chain tracker (`tests/chaintracks_off.rs`, `src/commands/chaintracks_off_tests.rs`).

#### The beta.9 pin (#612)

bsv-rs 0.9.0-beta.9, bsv-wallet-toolbox-rs 0.14.0-beta.9 and bsv-tracker 0.9.0-beta.9 move together. bsv-rs's prerelease carries the fix of GHSA-33fm-jcm5-4m3m, a second, heap, bound on BEEF linking beside its wire bound; the toolbox's carries that pin alone; the tracker's carries it and the room made before its 0.9.0 (five types `#[non_exhaustive]`, a stable word for each `HintStatus` and `Reask` kind, a serde form of `HintStatus`). At the tip, rows 001 to 271 replay byte-identical (271 replayed, 0 differ), the consumers' 48 replay with no difference and the gate vectors show no divergence: nothing served moved.

What moved is inside the tracker's stored row, which no row of this corpus reads. The stored hint is the crate's form, `{source, status, <payload>, observed}` with `status` the crate's word (`HintStatus::label`) and the payload under `height`, `reason`, `competitors` or `courier`: the text the host's hand map wrote before, key for key, so a row already stored reads as it is and is written back identical. The re-ask a row stores and `/tx/:txid` serves is the crate's word (`Reask::label`) with the payload this host names (`reorg@900`, `hint:arcade|seen`); the words equal the strings served before, so `tests/tx_word_route.rs` and `061-tx.pending.json` keep their answers.

Two answers move on purpose; neither is a text this host ever wrote. A stored `mined` hint with no height and a stored `mempool_present` hint with no courier are refused by the crate's reader, where the hand map read both as `unknown` (a stored `rejected` hint with no reason, which the hand map read as an empty reason, is refused as well). A refused hint, or a hints column that does not parse, no longer empties the row's hints: the row is held as stored, never replayed and never written back, and the tracker pass names it among its faults (`<txid>: a stored hint does not read; the row is held as stored, not replayed and not written: <the parse error>`) on every pass that selects it. Its `word`, `height` and `reask` columns stay what the last build that could read it wrote, and `/tx/:txid` serves them as before, with no `tier` (the tier is the hints' replay). The spend door offers nothing on such a row and names the hold as its fault.

#### The stable line's 0.18.7 and 0.18.8, served on beta

The stable line's 0.18.7 is a security patch of `bsv-rs` (=0.8.11 to =0.8.12, GHSA-33fm-jcm5-4m3m); this line carries its substance through its own pin of `bsv-rs` =0.9.0-beta.9 (#612, above), so it owes the record alone, and no row moves for it. The stable line's 0.18.8 pins the toolbox's 0.13.5, which brings the received-coin rule to the stable line; this line's toolbox carries the rule since 0.14.0-beta.1 ("a received unproven coin is offered only under `underReceivedRule`"), and its spend gate passes the label under the word. What 0.18.8 found on the stable line, a received coin the gate reads as mined at its depth (the tracker's checked proof) while the toolbox has not yet completed its transaction, offered with no word and no label, was open on this line too (#627): the test that decides it, run at e058eab, answered the gate's 402 for a spend the gate allowed. The gate now passes the toolbox's label alone for such an offer, on both of its roads into the toolbox (the ordinary door and `--from`).

Rows 272 to 281 are recorded from the `received-rule` world, and rows 282 and 283 from the `internalize` world (a coin whose transaction is completed, offered with no word, where the strip at `createAction` is seen in a spend that succeeds), last, so rows 001 to 271 replay byte-identical. The answers that need the tracker's own pass are reached by no served request (no route runs it), so they are tests of `src/spend_gate/tests/received_rule.rs` (`gate`), which take their coins in through the toolbox's own `internalizeAction` and read the listing through the served route's `with_rules`; the restores' spends are `tests/served_internalize_door.rs` (`served`).

The two lines side by side: the stable line's status and code from its tests (`src/spend_gate/tests.rs` and `tests/served_internalize_door.rs` on `main`), this line's from its rows and tests.

| answer | stable (0.18.8) | beta (this corpus) | difference and its reason |
|---|---|---|---|
| under the plain word, a received unproven coin | 200, selected, the spend signs; labels the caller's, `spend-gate:received-pending`, `underReceivedRule` | 200 (280; `gate` `under_the_word_a_received_coin_is_selected_and_the_spend_signs`), the same three labels | the stored label reads `underreceivedrule`: this line's toolbox stores a label trimmed and lowercased ("The stored `underReceivedRule` label also reads back as `underreceivedrule`") |
| under the scoped word, within the named coin | 200, the named coin spent, the other unspent | 200 (278), the other unspent (279; `gate` `under_the_scoped_word_only_the_named_received_coin_is_selected`) | none |
| under the scoped word, past the named coin | 402 `INSUFFICIENT_FUNDS`, the other held `not named under allowPending: received` | 402 `INSUFFICIENT_FUNDS` (277), the same hold | none |
| no word, a received unproven coin | 402 `INSUFFICIENT_FUNDS`, the coins under `held` (`received, no proof; offered under allowPending: received`) | 402 `INSUFFICIENT_FUNDS` (275), the same | none |
| a caller's own `underReceivedRule` at `createAction`, no word | stripped: the no-word refusal, 402 | 402 (276: the caller's own label does not lift the hold, 275's answer; `gate` `a_callers_own_received_rule_label_does_not_get_the_coin`) | none |
| a caller's own `underReceivedRule` at `createAction`, no word, a coin the gate offers with no word (its transaction completed) | stripped, the spend signs | 200 (282), the caller's own label alone, no `underreceivedrule`, no `underRule` (283; `gate` `a_forged_rule_label_is_stripped_and_grants_nothing`) | none |
| a caller's own `underReceivedRule` at `internalizeAction` | stripped | 200 (272), stripped (274) | none |
| the spellings the strip reads as the rule | the toolbox's reading (trimmed as JavaScript trims, then lowercased), by the stable line's own copy | the toolbox's own `normalize_label` (`gate` `a_forged_rule_label_is_stripped_and_grants_nothing`, `the_strip_trims_as_the_toolbox_trims_a_label`) | this line's gate calls the toolbox's own function; the stable line's gate keeps its own copy of the reading. The same reading |
| `listActions` with `includeLabels`, a spend under the word | the three labels, `underRule` `received-pending` | the three labels, `underRule` `received-pending` (281) | the stored spelling, as for the plain word |
| no word, a received coin the gate reads as mined while the toolbox has not completed it | 200, the spend signs, `underReceivedRule` alone | signs, `underreceivedrule` alone (`gate` `a_received_coin_the_gate_reads_as_mined_with_no_word`); at e058eab 402 `INSUFFICIENT_FUNDS` | none since #627 |
| the same on the `--from` door | no such door | signs, the label alone (`gate` `the_from_door_carries_the_toolbox_label_alone_for_a_coin_read_as_mined`) | this line's `send --from` and `split --from` hand their offer to the toolbox by their own call |
| its listing with `includeLabels` | the caller's label and `underReceivedRule`, no `underRule` | the same (`gate` `a_served_listing_shows_the_toolbox_label_alone_with_no_word`) | the stored spelling |
| under the word, a received coin read as mined | the label written once | once (`gate` `under_the_word_a_received_coin_read_as_mined_carries_the_label_once`) | none |
| a received coin the toolbox completed | selected, no label | the same (`gate` `a_received_coin_the_toolbox_completed_is_spent_with_no_label`) | none |
| an offer with no received unproven coin | no label | no label (`gate` `an_offer_with_no_received_unproven_coin_carries_no_label`) | none |
| the restores' spends | with the label, signs; without, `wallet error: Insufficient funds: need 305, have 0` | with the label, signs; without, `Insufficient funds: need 1005, have 0` (`served`, the three restores) | the stable line's spend is 300 sats, this line's 1,000; this line's toolbox answers a typed refusal, whose message carries no `wallet error: `; main pins four restores, this line three: the restore of the wallet's own change with an empty sender is refused here, the difference the 0.18.6 section (`#the-stable-lines-0186-served-on-beta`) already names |
| an ancestor carried by txid alone beside a BUMP proving it: the payment's parent, at `internalizeAction`, or a `createAction` source's parent in its `inputBEEF` | 400 `VALIDATION_ERROR`, `... is carried by txid alone` | refused: 400 `VALIDATION_ERROR`, at `internalizeAction` `Validation error: The tx parameter must be valid AtomicBEEF: transaction <parent> is carried by txid alone`, at `createAction` `spend refused at offset N, input 0 of <txid>: the parent is a txid-only entry: its output is not in the BEEF`; nothing written, no proof row, nothing credited, nothing posted (`served` `txid_alone::a_parent_carried_by_txid_alone_beside_its_bump_is_refused`, `txid_alone::a_source_whose_parent_is_carried_by_txid_alone_beside_its_bump_is_refused`) | the same verdict; `createAction` names the input whose parent's output the BEEF does not carry |
| the same ancestor as a grandparent, under a parent carried whole with its own BUMP | 400 `VALIDATION_ERROR`, `... is carried by txid alone` | refused: 400 `VALIDATION_ERROR`, `... transaction <grandparent> is carried by txid alone`, nothing written or posted (`served` `txid_alone::a_grandparent_carried_by_txid_alone_beside_its_bump_is_refused`) | none since the move to the 0.11 line (#650) |
| its control, the ancestor whole | 200, stored, posted once | 200 (272, 273; 238) | none |
| an entry by txid alone that no BUMP proves | 400 `VALIDATION_ERROR`, `BEEF structure is invalid` | 400 `VALIDATION_ERROR`, `Invalid BEEF at byte 43: StubNotProven`, nothing written or posted (`served` `a_parent_carried_by_txid_alone_with_no_bump_is_refused`) | this line's BEEF reader names the byte and the kind (as row 257) |

No row or test of this line answers a 500, an `ERROR` where the stable line serves a named class, or a refusal after anything was stored or posted.

#### The beta.10 pin

bsv-rs 0.9.0-beta.10, bsv-wallet-toolbox-rs 0.14.0-beta.10 and bsv-tracker 0.9.0-beta.10 move together. bsv-rs's prerelease carries the fix of GHSA-j4w5-4g84-q3f4: a `GlobalKVStore` selector query (`get_by_controller`, `get_by_tags`, `query`) drops a lookup host's answer entry that does not match the query's controller, protocol or tags; the toolbox's and the tracker's carry that pin alone. No route of this CLI reaches the key-value store. At the pin commit, rows 001 to 283 replay byte-identical (283 replayed, 0 differ), the consumers' 48 replay with no difference and the gate vectors show no divergence: nothing served moved, and no row is recorded for it.

#### The stable line's 0.18.9, served on beta

The stable line's 0.18.9 pins `bsv-rs` =0.8.13 (GHSA-j4w5-4g84-q3f4) and the toolbox's 0.13.7, whose `internalizeAction` runs the unlocking script of every input of every transaction of a received AtomicBEEF that the BEEF does not prove. This line's toolbox carries that rule already (its CHANGELOG's #422, the 0.14 line's), so the port owes the served proof of each answer here and no pin moves. Its host half (#634): `split` posts and then records its outputs through that door, and `gift-claim` posts before the door is asked; the tests that decide it, run at the base 5f343c4, read the same order on this line (`split` posted and its record was refused, `input 0 not judged: coin height 600000 is before Genesis height 620538.`; `gift-claim` posted, `"recorded": false`). Both now refuse by name before the post (`src/genesis.rs`, `src/spend_gate/pre_genesis.rs`). The cold reads named a third road, `send` to the wallet's own address (#38), which posts and then records its payment through the door: its deciding test, committed and run before its cure, read the same order (posted once, its record refused, `input 0 not judged: coin height 600000 is before Genesis height 620538.`), and it now holds what `split` holds (`src/commands/send.rs`). The host reads the chain the door judges by from the door's own store (its `chain` setting), never `--testnet` and never the `Wallet`'s `Chain`, and each chain's Genesis height from bsv-rs's public `ChainParams`, as the door does.

Rows 284 to 290 are recorded from the `funded` world, last, so rows 001 to 283 replay byte-identical. A failing script in the unproven subject was already pinned by row 103 (#330); the passing shapes by rows 102, 104 and 238. The one row the wire harness does not build, a transaction one wallet's own `createAction` and `signAction` built, taken in by a second wallet, is served through the router in `tests/served_internalize_door.rs` (`a_transaction_a_wallets_own_create_and_sign_built_is_stored_by_another`: the second wallet's `POST /internalizeAction` answers 200, the payment is stored and posted once to the mock; `tests/support/served_internalize.rs` serves the router with the storage's services swapped for the mock), and read at the toolbox's door over its mock in `src/genesis/tests.rs` under the same name. It is not a wire row because the wire harness serves one wallet per world.

The two lines side by side: the stable line's status, code and message from its `tests/served_internalize_scripts.rs` on `main`, this line's from its rows and tests.

| answer | stable (0.18.9) | beta (this corpus) | difference and its reason |
|---|---|---|---|
| a failing script in the unproven subject | 400 `VALIDATION_ERROR`, `wallet error: Validation error: spend refused at offset <n>, input 0 of <subject>: OP_EQUALVERIFY requires the top two stack items to be equal.` | 400 `VALIDATION_ERROR`, `spend refused at offset 176, input 0 of <subject>: OP_EQUALVERIFY requires the top two stack items to be equal.` (103) | this line's toolbox answers a typed refusal (#330), whose message carries no `wallet error: Validation error: ` |
| a failing script in an unproven ancestor | 400 `VALIDATION_ERROR`, the same text, `<txid>` the ancestor's | 400 `VALIDATION_ERROR`, `spend refused at offset 176, input 0 of <ancestor>: OP_EQUALVERIFY ...` (284); nothing stored (290) | the message's head, as above |
| a coin its BEEF proves at 600,000 | 400 `VALIDATION_ERROR`, `... input 0 not judged: coin height 600000 is before Genesis height 620538.` | 400 `VALIDATION_ERROR`, `spend refused at offset 176, input 0 of <subject>: input 0 not judged: coin height 600000 is before Genesis height 620538.` (285); nothing stored (290) | the message's head, as above |
| a held transaction handed again unproven, its input not passing | 400 `VALIDATION_ERROR`, refused the same way | taken proven, 200 (286); handed again unproven, 400 `VALIDATION_ERROR`, `... input 0 of <held>: OP_EQUALVERIFY ...` (287); the row as it was (290) | the message's head, as above |
| its control, the proven repeat | 200, answered as before | 200 (288) | none |
| a payment through two unmined parents that pass | 200, stored, posted once | 200 (289), stored (290) | this line's inputs are the stranger's P2PKH signatures, the stable line's the placeholder `00` against `14 <20 zero bytes> 75 75 51`; both pass |
| a transaction one wallet's `createAction` and `signAction` built, taken in by a second | 200, stored, posted once | 200, stored, posted once, served through the router (`tests/served_internalize_door.rs`, `a_transaction_a_wallets_own_create_and_sign_built_is_stored_by_another`); accepted at the door over the mock (`src/genesis/tests.rs`, the same name) | none in the answer; not a wire row: the wire harness serves one wallet per world |
| the door's boundary, a coin one below Genesis and one at it | refused as not judged; taken | the same on a mainnet store, and on a store migrated as `--testnet` migrates it at 1,344,301 and 1,344,302 (`src/genesis/tests.rs`) | the stable line's door judges by the `Wallet`'s `Chain`, mainnet on every wallet it builds (#639); this line's by its store's `chain` setting, which `--testnet` makes `test`, and this line builds its `Wallet` on that chain (#639) |
| `split` of a coin mined before Genesis | refused before anything is signed or posted, `INSUFFICIENT_FUNDS`, the coin under `held` | the same (`a_split_of_a_coin_mined_before_genesis_is_not_posted`); `split --from` naming it, `INPUT_NOT_OFFERED` (`a_split_from_the_coin_mined_before_genesis_is_refused_by_name`) | the stable line's `split` has no `--from` at all (main's `src/cli.rs` gives it `--count`, `--allow-pending` and `--coin` alone); this line's `split --from` hands its named coins to the gate's named door |
| `send` to the wallet's own address of a coin mined before Genesis | no such road: the stable line's `send` does not record its own payment through `internalizeAction` (main's `src/commands/send.rs` has no such step) | refused before anything is signed or posted, `INSUFFICIENT_FUNDS`, the coin under `held`, reason `...; a send to this wallet's own address does not offer it` (`a_self_send_of_a_coin_mined_before_genesis_is_not_posted`); `--from` naming it, `INPUT_NOT_OFFERED`; the boundary 620,537 refused and 620,538 sent and recorded; a send of the same coin to another party's address posted (`src/commands/send/genesis_tests.rs`) | this line's `send` to its own address (#38) posts and then records through the door, `split`'s shape, so it holds what `split` holds; before this PR it posted and then answered `send <txid> is broadcast (do not send again), but its output to this wallet was not kept; ... input 0 not judged: coin height 600000 is before Genesis height 620538.` |
| `gift-claim` of a deposit proven below Genesis | refused by name before the post | the same (`a_claim_of_a_deposit_mined_before_genesis_is_not_posted`) | the stable line's check carries a second text, for a deposit not mined yet that spends such a coin, which its own command cannot reach (its PR's cold read); this line's carries the reachable text alone |
| a `--testnet` wallet's hold and check | by mainnet's height (620,538), the height its door judges by | by testnet's (1,344,302), the height its door judges by (`a_testnet_context_holds_by_the_chain_its_door_judges_by`, `a_testnet_contexts_claim_is_asked_the_chain_its_door_judges_by`) | the doors judge by different chains (above); on each line host and door agree |
| a `--testnet` wallet's `getNetwork`, and a store of the other chain (#639) | `{"network":"mainnet"}` on every wallet; a store of the other chain is opened | `{"network":"testnet"}`, the chain its store's word and its door name, `mainnet` on a mainnet wallet as before; a store whose `chain` setting is the other chain's is refused at open by name, before anything is served (`src/context/tests.rs`, `a_testnet_context_is_one_chain_word_served_held_and_judged`, `a_store_of_another_chain_is_refused_by_name_at_open`) | not a wire row: the wire harness's worlds are mainnet stores, and every recorded `getNetwork` answers `mainnet` on both lines |
| `gift-claim` of a gift whose deposit is not mined yet (#638) | posted, then its record refused, `BEEF structure is invalid`; `"recorded": false`; no later pass records the claim; `receive <claim txid>` and `receive <claim txid> --vout 1` take the coin in by hand once the claim is mined | posted once, then the door declines its record, `Invalid BEEF at byte 48: InputNamesNoElement`, and writes nothing; the command exits 0 with `"recorded": false` and `recordError`, and with `"recordHeld": true`, `recordHint` and `receiveCommands` (the text output says the same; GIFT.md (`../GIFT.md`) lists the fields); the claim's tracker row keeps the record, and the pass of `daemon`, `serve` or `tracker-tick` makes it once the claim is mined: both outputs through the door, counted once, by hand before the pass or not (`src/commands/gift_chain/unmined_tests.rs`, `a_claim_of_an_unmined_deposit_is_recorded_by_the_pass_once_the_claim_is_mined` and `the_door_declines_the_record_of_a_claim_whose_deposit_has_no_proof`; `src/commands/gift_chain/unmined_tests/held_record.rs`). Through 0.19.0-beta.10 this line answered as the stable line does: no later pass recorded the claim | the record's text (this line's BEEF reader names the byte and the kind, as row 257); and the held record, which is this line's alone: the stable line leaves the coin to the two `receive` commands |

No row of this section answers a 500 or an `ERROR` where the stable line serves a named class. What the wire rows show of the refusals is that nothing was stored: row 290's basket holds 286's and 289's outputs alone after the refusals 284, 285 and 287. The wire rows do not count posts. The Rust tests that count the mock broadcaster's posts on a refusal, and read none (or none more), are `a_split_of_a_coin_mined_before_genesis_is_not_posted`, `a_split_from_the_coin_mined_before_genesis_is_refused_by_name`, `a_split_of_the_unmined_change_of_a_send_of_such_a_coin_is_refused_by_name` and `a_testnet_context_holds_by_the_chain_its_door_judges_by` (`src/commands/split/genesis_tests.rs`); `a_self_send_of_a_coin_mined_before_genesis_is_not_posted`, `a_self_send_holds_one_below_genesis_and_spends_one_at_it` and `a_self_send_from_the_coin_mined_before_genesis_is_refused_by_name` (`src/commands/send/genesis_tests.rs`); `a_claim_of_a_deposit_mined_before_genesis_is_not_posted` and `a_testnet_contexts_claim_is_asked_the_chain_its_door_judges_by` (`src/commands/gift_chain/genesis_tests.rs`). The one order of this section that posts and then refuses its record is #638's, the row above: this line keeps that record and makes it once the claim is mined.

#### A coin marked not spendable, under delayed broadcast (#646)

A coin the store marks not spendable with no spender (`spendable = 0`, `spent_by` empty) on a `completed` or `unproven` transaction is held `lost` by the gate, by name, before its creator is read (#165). #646 read the stable line's 0.18.9, which has no such hold, by a run on its tree: under `options.acceptDelayedBroadcast: true` the coin was allocated, a signed spend of it was stored `sending`, and the monitor's send pass posted it; posted at once, the action was refused for funds with the coin unnamed. This line held the coin already. What it lacked was a test of its own for four of those answers, and a wire row for the served one; no answer of this line moved.

Row 291 is recorded from the `not-spendable` world, a world of its own, last, so rows 001 to 290 replay byte-identical: `POST /createAction`, signed, `options.acceptDelayedBroadcast: true`, over a wallet whose only coin is so marked, answers 402 `INSUFFICIENT_FUNDS`, `offeredSatoshis` 0, and `held[]` carries the coin with the word `lost` and the reason `lost: the store marks it not spendable`. The world has no broadcaster.

What a served request cannot show is `src/spend_gate/tests/not_spendable.rs`, through the gate's own `create_action` over the mock services:

| answer | stable (0.18.9, #646's table) | beta (this corpus and its tests) |
|---|---|---|
| the only coin so marked; a signed action accepting delayed broadcast | a signed transaction spends the coin, stored `sending`; the monitor's send pass posts it | refused, `INSUFFICIENT_FUNDS`, nothing offered, the coin `lost` in `held[]`; the transactions, the requests and the coin as before the call; the send pass, run against a mock broadcaster, posts nothing (`a_signed_action_under_delayed_broadcast_is_refused_lost_and_leaves_nothing_to_send`); its control, the same coin with the flag on, is signed, stored `sending` and posted once by that pass |
| the same action posted at once | refused for funds, `50000 sats offered, 0 coin(s) held back`, the coin unnamed | refused, nothing offered, the coin `lost` in `held[]` (`a_signed_action_posted_at_once_is_refused_lost_by_name`) |
| a received coin the spend guard holds by its own write, under `allowPending: received` | posted at once: refused for funds, the coin unnamed; accepting delayed broadcast: allocated | refused both ways, the coin `lost` in `held[]`, nothing allocated, the guard's row in `spend_guard_holds` untouched and its next run quiet (`a_received_coin_the_spend_guard_holds_is_refused_under_the_received_word`) |
| the served road, `options.acceptDelayedBroadcast: true` | 200, a signed spend of the coin, `sendWithResults` `sending` | 402 `INSUFFICIENT_FUNDS`, the coin `lost` in `held[]` (291); the same through the router with the store read back unchanged and no post reaching the broadcaster's stub (`the_served_create_action_under_delayed_broadcast_answers_402_with_the_coin_lost`) |

The served test's router takes the concrete `Services`, built by `test_support::mock_services` as this line's other served tests build it: the header service and the ARC one loopback stub of the test's own, no BananaBlocks, no GorillaPool, and every request not to loopback sent to a closed loopback port (`seal_network`). The stub was asked `GET /getChain` and nothing else.

One reading is left as it is: a coin the spend guard holds reads `lost` with the reason `lost: the store marks it not spendable`, the same word and reason as a coin `reconcile-outputs` or `cleanup-abandoned` relinquished, though the guard's hold ends once a status source holds the transaction. The gate reads the flag and does not read `spend_guard_holds`.

#### The door's word and the take (#645, P1)

The stack's wallet gate vectors past this repository's pin (bsv-stack-lean `590ca1a5`, `conformance/wallet-gate-vectors.json`; its `docs/p0/reorg-proof-cut2-2026-11-18.md`, "Cut 2e′") say that a new received body with no proof is `built` at the door and that a named broadcaster taking the bytes moves it to `announced`. This host now records that. After `internalizeAction` (the served door, `fund`, `receive`, `sync`, `send` to the wallet's own address, `split`, `gift-claim`) the transaction has a tracker row, written by the tracker crate's reducer from the host act `build` (`tracker_host::door`), and the outcome of the door's own post is fed to that reducer as a broadcaster's acceptance from the one record a broadcaster's answer leaves: the broadcast memory's row for the txid, which the wallet's services write for each broadcaster that accepted the bytes, named by its provider (the hint's source is `<provider>|accepted`). The request's status is never a take: in this repository's tests it reads `unmined` after an accepted post and also with no post made, on two roads (`tests/served_internalize_door/door_take.rs`): a received body carrying for its own subject a proof the headers confirm at a height above the store's proof gate, and the merge of the wallet's own `noSend` action. With no broadcaster's record the row stays `built`. A courier of `receive` that hands over the subject with no proof of its own is fed as the crate's mempool presence, which reads `announced` over `built`. The pin of `tests/vectors/wallet_gate_vectors.json` does not move: 490 rows, 0 divergences. The received rule itself (what the gate offers under `allowPending: received`) is the next piece, P2, and is not in this corpus yet.

| answer | before | now | where |
|---|---|---|---|
| `GET /tx/{txid}` for a received payment with no proof, its post taken by a broadcaster | 404 `NOT_FOUND`, `no word stored for <txid>`, until a tracker pass; then `built` when the broadcast memory held no row for it | 200, `word` `announced`, its hint naming the provider | row 294; `tests/served_internalize_door/door_word.rs`, `a_payment_a_broadcaster_took_reads_announced` |
| the same post taken with no broadcaster's record of it (the toolbox's plain mock keeps no broadcast memory) | as above | 200, `word` `built`: the request's `unmined` alone is not a take | `a_post_taken_with_no_record_of_the_take_reads_built` |
| a received body whose own proof is above the proof gate: stored unproven, the request `unmined`, no post | 404 until a pass | 200, `word` `built` | `door_take.rs`, `a_subject_proof_the_proof_gate_defers` |
| the merge of the wallet's own `noSend` action, with one user in the store and with a second holding it as a received payment: the request `unmined`, no post | 404 until a pass | 200, `word` `built` for both users | `door_take.rs`, `the_merge_of_a_no_send_action_with_one_user`, `..._with_two_users` |
| a received body whose own proof the headers do not hold | 400 `VALIDATION_ERROR`, `Invalid BEEF at byte 41: RootNotCarried` | unchanged: nothing stored, no post, no row | `door_take.rs`, `a_subject_proof_whose_root_the_headers_do_not_hold` |
| the same, every broadcaster refusing, the post faulting, or no broadcaster answering | 404 until a pass, then `built` | 200, `word` `built`; `POST /internalizeAction` answers `accepted: true` with `broadcast.word` `built`, as before | `tests/served_internalize_door/door_word.rs`, the three tests named `..._reads_built` |
| the same body a second time | as above | the row as it was: one row, the hint heard once, no second post | `a_second_internalize_of_the_same_body_leaves_the_row_as_it_was` |
| a body that arrives with its proof | the gate reads `mined` from the stored proof; the route answers 404 until the pass adopts it | unchanged: the door writes no row for a proven body | `a_body_that_arrives_with_its_proof_reads_mined` |
| `POST /createAction`'s 402 naming a held received coin | `word` `unknown` | `word` `announced`; the reason, the offer and the status as they were | rows 275, 276, 277 |
| a store that held received payments before this | a pass gave each its row, `built`, and fed it the broadcast memory's rows | unchanged: a broadcaster's record is the take, and a payment with none stays `built` | `a_pass_gives_a_received_payment_with_no_row_its_word` |

Rows 275 to 277 move in one field (each held coin's `word`, and the message line that repeats it). Row 294 is new and recorded last, so rows 001 to 293 keep their names. The consumers' corpus is unchanged.

`tracker_states` has one row per transaction, as the broadcast memory has one row per transaction and provider. Two users of one store who hold the same transaction read one word: the word is about the transaction (who took its bytes, which block holds it), not about a user's coin, and so is its take: a broadcaster's acceptance of the bytes is the same fact whichever user's door posted them, and no user's request lends another a take (`the_merge_of_a_no_send_action_with_two_users`).

The wire rows do not move with the take's source: the wire worlds' services are the concrete `Services` against a local stub broadcaster, which write the broadcast memory, so rows 275 to 277 and 291 read `announced` from a broadcaster's record (replay, record, replay: `git status` clean after the recording).

#### The create door's word (#659, L1)

The stack's wallet model writes `built` when the wallet signs an action of its own (bsv-stack-lean `lean/Wallet/Default.lean`, `onCreateD`: a signed action takes the tracker's host act `build`), and the keeper's answer K3 reads a signed action of ours whose creator is `unknown` as a host that did not record its own act. This host now records it: on every road it signs by, the action has its tracker row from its signing, written by the tracker crate's reducer from the host act `build` (`tracker_host::signed_word`, the internalize door's `tracker_host::door` with the same take), and the broadcast memory's row for the txid, when a broadcaster took the bytes, is heard as that broadcaster's acceptance. The roads: the spend gate's door (`spend_gate::create_action`, `create_action_from`), which the served `createAction`, `send`, `drain`, `split` and `gift-send` call; and the served `signAction`. A `noSend` action (`nosend`) and one that accepts delayed broadcast read `built` until sent. An unsigned template is not signed and has no row. `gift-claim`'s claim already had its word from its own post. A fault writing the row is logged (`signed_word_not_written`) and never fails the action. No offer moves: the gate offers our own change under `SPEND_OWN_CHANGE` at every pending word as before, and the vectors replay at their pin: 490 rows, 486 expressed, 0 divergences.

| answer | before | now | where |
|---|---|---|---|
| `GET /tx/{txid}` for the served `createAction`, signed and posted (every broadcaster unreachable), `noSend`, or accepting delayed broadcast, and for a template signed by `signAction` | 404 `NOT_FOUND` until a tracker pass (a `noSend` action: never, the pass adopts only `unproven` and `sending`); the gate reads `unknown` | 200, `word` `built`; the gate reads `built` | `tests/served_internalize_door/create_door.rs` |
| the gate's door, its broadcaster taking the post | no row until a pass, `unknown` | `announced`, the take heard from the broadcast memory | `an_action_a_broadcaster_took_reads_announced` |
| the same, every broadcaster refusing | as above | `built`: a refusal is no take | `an_action_every_broadcaster_refused_reads_built` |
| a `noSend` and a delayed action through the gate's door | no row, `unknown` | `built` | `src/commands/create_door_tests.rs` |
| `send` to another address, `drain`, `gift-send`, a broadcaster taking the post | no row, `unknown` | `announced`: since the move to the 0.11 line the wallet library records the take at the post | the same |
| `send` to the wallet's own address, `split`, a broadcaster taking the post | `built` already (their record of their own payment runs the internalize door's word) | `announced`, as above | the same |
| a second write, the internalize door's on the same transaction, and the pass | the pass adopted the row at `built` | the row as written at signing; the pass adopts nothing for it | `a_second_write_and_the_pass_change_nothing` |

No wire row moves: no recorded request reads the word of an action the wallet made, and the gate's held coins in the recorded 402s are received ones (294 replayed, 0 differ; the consumers' 48, 0 differ).

#### The browser gate (#411) and the switch (#414)

The owner's word of 2026-11-01 on #411 ("yep I like your reccomendations...", through the keeper): the per-origin grant in the store is the shape (#414); step (b), a required `Origin` and an environment allow-list, landed first (PR 419). From #414's L5b (the switch, `docs/design/origin-grants.md` sections (1), (2), (6) and (7), under the owner's rulings W1 (a), W4 (a) and W15 (i) of 2026-11-03) a door admits a page for each power it asks by the owner's grant of that power to its origin, read from the store, and `ALLOWED_ORIGINS` is a seed beside the rows. Every served route but `POST /arc-callback` (Arcade's webhook, server to server, authenticated by the callback token) is gated; the order is the bearer (`AUTH_TOKEN`, when set), then the gate, then the body, then the door's powers.

- **The header.** A call carries `Origin`. The MetaNet Client reads it the same way (bsv-desktop `bcb6003` `src/onWalletReady.ts:45-71`) and answers a call without one `400 {"message": "Origin header is required"}` (`:82-88`); an `Origin` no URL parser reads (`null`, `not-a-url`) is none, as the client's `parseOrigin` returns null for it. The originator a door judges is derived from the `Origin` as the reference derives it (the owner's word of 2026-11-02 on the key): the host, lowercased, with its port only when the header names one, never the scheme (`https://App.Example:8443` is `app.example:8443`; `http://localhost` is `localhost`), the client's `new URL(origin).host` in the form ts-stack `edf6e03` `packages/wallet/wallet-toolbox/src/WalletPermissionsManager.ts` `prepareOriginator` reads (`:5750-5795`). Two places are stricter than the client, by the ruling's rule 1 and the stack's charter section 13 (`lean/BrowserGate.lean` `gate` at bsv-stack-lean `4372ea39`): the legacy `Originator` header never stands in for a missing `Origin` (the client falls back to it, `:59-68`), and an `Originator` header, or a JSON object body's top-level `originator`, naming another host than the `Origin`'s is refused before any row is read or written. The agreement is by hostname scope (#448): both names are compared in the lookup form, the lowercased hostname with the port dropped (`prepareOriginator`'s `normalized`, `:5776`, `:5786`), so `app.example` and `app.example:8080` agree with `https://app.example:8080` (fixture 191) and `localhost` with `http://localhost:5173`, while `evil.example` disagrees with `http://app.example` on any port; a name with a scheme is read as an `Origin`. The body's check fails closed: a second top-level `originator` is a disagreement by itself (fixture 188), and so is an `originator` that is not a string or a body the walk cannot read once it has met one; a fault before any `originator` is the door's own refusal (fixture 032). An `Originator` naming the same originator is the call (fixtures 184, 189): the reference's Node client sends `Origin` and `Originator` with one value (ts-stack `edf6e03` `packages/sdk/src/wallet/substrates/HTTPWalletJSON.ts:314`).
- **The powers.** Each door asks its powers after its arguments parse, one at a time in the reference's order (`src/server/powers.rs`, the design's door-to-kind map): a basket per output or insertion (`insertion`, `listing`, `removal`), a label as the protocol `[false,1,"action label <label>",""]`, a protocol at its level with its counterparty (`signing`, `encrypting`, `hmac`, `publicKey`), the identity key's, the certificate protocols and `proveCertificate`'s certificate, the two linkage protocols at level 2, and `createAction`'s spend when its outputs sum above 0 (W6). Each name passes bsv-rs's validator before a key is built (W17). A live row admits the power; a revoked row refuses it at once, 400 `ERR_PERMISSION_DENIED` `The user has denied the request for permission.` with no pending row (fixture 202, W3); none or an expired row holds the call on the power's pending row (an expired one as a renewal) until the owner answers: `grant` answers the door's own (fixtures 201, 203), `deny` 400 `ERR_PERMISSION_DENIED` `Permission denied.`, the reference's per-request denial (fixture 180). A held call reads its row every 250 ms and wakes at once on the owner's routes' answers. Until L6 a spend is answered `once` or `deny` alone: the answer `grant` on a spending row is refused by name.
- **The open doors and level 0 (W15, ruled (i)).** `isAuthenticated`, `waitForAuthentication`, `getHeight`, `getHeaderForHeight`, `getNetwork`, `getVersion` and any protocol power at security level 0 answer a page with a parsed `Origin` and an agreeing originator with no row (fixtures 204, 205), as the reference's manager gates none of them and BRC-100 line 65 reads level 0 as open access. Each such answer is counted in the probe record (#539), never a grant: one row per (originator, door, level-0 power) with its count and first and last times, at most 32 per originator (the oldest folded into a remainder row), written off the call's path; the owner's listings carry it as `probes` (fixtures 192, 194 with none, 213 with two rows after 210 to 212).
- **The admin-reserved names** (the protocol or label `admin...`, the label `p ...`, the basket `default` or `admin...`, in their validated form) are refused at once in the reference's words, 400 `ERR_PERMISSION_DENIED` `Basket “default” is admin-only.` (fixture 206), with no row.
- **The host routes** (`/permission-audit`, `/permission-audit/reset`, `/chain-feed`, `/tx/{txid}`, `/health`) answer the owner (no `Origin`, a loopback `Host`, the bearer under `AUTH_TOKEN`) or a seed-listed originator, never a page's grant: no kind names them, so a page is refused 400 `ERR_PERMISSION_DENIED` at once (fixture 208).
- **The seed** (`ALLOWED_ORIGINS`, question 6). Its entries are originators in the reference's form, comma-separated, a host with an optional port, without a scheme, lowercased at read; an entry carrying a scheme, credentials, a path, a query or a fragment, or a name that is neither a DNS hostname, `localhost` nor an IP address, refuses the list at start with the rule it breaks, never stripped to its host. During the seed window a listed originator is admitted at every door and host route as (b) admitted it, with no row read or written, the admin-reserved names included, logged per call (`browser gate: admitted` with the entry); its lookup is the reference's hostname scope, so an entry admits every port and scheme of its host (fixtures 189, 190). At the start of `serve` and `daemon` each entry is logged by name with the seed's notice; unset seeds nothing, and every page is asked per power, the owner's strict default of 2026-11-02. The worlds seed `wire.test` and `app.example`, so rows 001 to 200 replay as before.
- **The held calls.** At most 2 per originator (the hostname) and 4 in all; past either, 429 `ERR_PERMISSION_PENDING_LIMIT` `Too many permission requests from this site are waiting for the owner's answer.` with `Retry-After: 5`, at once, writing no row (fixture 207, W14). A caller that closes its connection while held is denied with every other open row of its originator after the brief reconnect's window (#534, below); the rows are then deleted and keep no trace, and every call held on them is answered `Permission denied.` (W4 (a)); a disconnect writes nothing to its caller, so it has no fixture (the router tests over a real socket and scenes 27 and 34 show it). The server's shutdown answers a held call 503 `WALLET_BRIDGE_UNAVAILABLE` `WALLET_BRIDGE_UNAVAILABLE: HTTP server shutting down`, the client's code and text in the port's carrier (fixture 209, W13), and withdraws its row; the restart sweeps every open row. A pending row's id is never given again (`AUTOINCREMENT`), so an owner answering `#N` from an earlier listing never answers another page's request.
- **The brief reconnect's window (#534, the design's W19).** A disconnect deletes its originator's open spending rows at once and marks its other open rows abandoned for `ABANDON_WINDOW` (10 s, `src/server/powers.rs`); a call of the same originator (any port of its host) asking the same power inside the window is held on the same row, the same `pending_id`, the mark cleared; at the window's end the rows still abandoned are deleted and their calls answered 400 `Permission denied.`. An abandoned row holds a place under the cap. A pending row's JSON in the owner's listings carries `abandonedAt` and `abandonedUntil` (the window's end, `abandonedAt` plus the window in unix seconds, the store's one reading, which the CLI's line and the inspector show) only while the row is abandoned, so no recorded row moves. The owner's answer to an abandoned row is refused 409 `CONFLICT` `pending request #N is waiting for its page to reconnect; answer it when the page asks again, or it is withdrawn at <time>` (fixture 221, `owner.answer.abandoned`, recorded last from the `fresh` world; the owner step's `abandon` opens the row as a held call opens it and marks it as the disconnect does), and no grant row is written. The time is the clock's now plus the window, to the second, and the normalizer writes it `withdrawn at <time>`. Rows 001 to 220 replay byte-identical, and the consumers' corpus is unchanged.
- **The bearer.** `AUTH_TOKEN` is checked ahead of the gate for the owner's non-browser callers and never stands in for a page's grant: a caller with the right bearer and no `Origin` is still the no-origin refusal (fixture 187), and a bearer caller's page still asks its powers.
- **CORS.** Every answer to an `Origin` that parses carries its echo in `access-control-allow-origin` (never `*`), the held call's, the denial's and the 429's included, and every preflight from such an `Origin` is answered (fixture 181), since a page's opening `application/json` call must pass its preflight to reach its prompt; the methods and headers are mirrored as before (#138). A preflight with no `Origin` is refused before the layer answers it. The client answers every origin `*` (`electron/httpServer.ts:40-46` at bsv-desktop `b791cb2`) and gates by its permission prompt, as the rows gate here. The owner's routes answer no CORS and no preflight.
- **The inspector** (`bsv-wallet ui`, its own server) answers a call whose `Origin` is its own (`http://` and the `Host` it was asked by) or has its originator seed-listed, and one exemption: a `GET` or `HEAD` without an `Origin`, the only requests a browser sends without one (its own page's reads); a page of another origin cannot read their answers, as the inspector answers no CORS. It reads no grant row for its own admission: a power over a protocol or a basket is no warrant to read the whole store. Every call must name a loopback `Host`, so a page rebinding its name to the port is refused. Its origins view's writes (`POST /api/origins/answer`, `POST /api/origins/revoke`, #414) admit only its own `Origin`, never a listed or granted one; `GET /api/origins` follows the admission above. Its reads, `/api/query` among them, are on a pool opened read-only, so the database refuses any write whatever the SQL's text (#440).

The corpus under (b): the recorder's `GET` carries the harness's `Origin` (`http://wire.test`, whose originator `wire.test` every world lists, as `app.example` for row 074's `https://app.example`), so the fixtures gained the header through the harness's client, the choice that keeps every recorded answer's body and status byte-identical. 22 `GET` rows (001, 003, 005, 007, 009, 055, 057 to 063, 070 to 073, 085, 091, 092, 117, 118) moved by the request's header and the answer's CORS echo alone; row 028 moved in text to the client's words; rows 180 to 188 were new, each recorded in its own commit with its reason in the manifest. The key's move to the originator (the owner's word of 2026-11-02) moved no recorded answer; rows 189 and 190 record the hostname scope and row 191 the body's originator compared by hostname (#448). The consumers' corpus moved one row under (b): `stack-witness/01-txWord.json`, the stack witness's plain `GET` on loopback, gained `Origin: http://localhost`, the header its caller needed then; the arc-callback rows (064 to 069, 119) carry no `Origin` and are unchanged.

The corpus at the switch (#414 L5b), each moved or new row in its own commit with its reason in the manifest: row 180 moves from `gate.encrypt.notListed` (refused at once, no echo) to `gate.encrypt.heldDenied` (served from `pages`: the unseeded page's protocol call held and denied by the owner, 400 `Permission denied.` echoed); row 181 from `gate.options.notListed` (refused) to `gate.options.unlisted` (answered and echoed); row 196 moves in text to `no pending request #1 (a request is withdrawn when its caller disconnects)`; rows 201 to 209 are new (a held basket call granted, a revoked power, an expired grant held and granted, an open door, a level-0 signature, the admin-reserved basket, the cap's 429, a host route a page asks, the shutdown's 503), recorded last from the `pages` and `shutdown` worlds. 429 `ERR_PERMISSION_PENDING_LIMIT` and 503 `WALLET_BRIDGE_UNAVAILABLE` join `APP_CODES`. Rows 001 to 179, 182 to 195 and 197 to 200 replay byte-identical, and the consumers' corpus is unchanged: its stack witness's `GET /tx/{txid}` with `Origin: http://localhost` is seed-listed in its world; a stack witness job without the seed reaches the host route as the owner, with no `Origin` from loopback.

The corpus at the probe record (#539), each moved or new row in its own commit with its reason in the manifest: rows 192 and 194 (`GET /origins`) gain `"probes": []`; rows 210 to 213 are new, recorded last from the `fresh` world (a page holding no row calls `getVersion` twice and `createSignature` under `[0, "wire probe"]` once, then the owner's listing shows two probe rows, counts 1 and 2). `firstSeen` and `lastSeen` join the volatile keys. Every other row replays byte-identical.

The corpus at the spending power (#414 L6), each new row in its own commit: rows 217 to 220 are new, recorded last from the `spending` world (the funded world's four coins and its local ARC, kept apart so no funded row's coins move). A page the seed does not list spends each coin less the toolbox's fee, so no change output is drawn: held with no spending row and answered `once` (217, the door's 200, echoed); held and answered `grant` with a ceiling of 100,000 (218, 200); past the ceiling (89,960 spent, the call's 29,980) held as a renewal and denied (219, 400 `ERR_PERMISSION_DENIED` `Permission denied.`, echoed); and the renewal as the owner reads it (220: `GET /origins` while that spend is held, the spending row's `spentThisMonth` 89,960 and the open row's `renewal` true, its prompt naming the ceiling and the tally). The owner step gains `amount`, a spending grant's ceiling, and a pending row's `answeredAt` joins the volatile keys. Every other row replays byte-identical. The abort's effect on the tally is the store's (`origin_spends`), so it has no row. Two answers a page can see differ from the reference and are the design's W18, recorded by handler tests rather than rows: a held spend the owner grants below its amount is checked again and held as a renewal, where the reference's `grantPermission` admits the held call on any grant (WPM:1173-1176 at ts-stack `edf6e03d`); and a ceiling of 0 is a live row whose spends are held as renewals, where the reference reads `authorizedAmount` 0 as no token (WPM:1747, `renewal: false`).

The corpus at the grant surfaces (#533), the moved rows in their own commit with their reasons in the manifest: every grant row of the owner's answers (rows 193, 194, 195, 213 and 220) gains `state` (`granted`, `expired` or `revoked`, after `key`) and `ceilingReached` (after `spentThisMonth`: a spending row's tally at or past its ceiling, `false` with no ceiling, `null` for another kind), the store's one reading of the row (`GrantShown`, `src/store/origin_grants/shown.rs`), which the CLI, `GET /origins`, the MCP's `list_origins` and the inspector's `GET /api/origins` read alike. No field is removed. Every other row replays byte-identical.

#### The owner's door (#414)

The design's L3 (`docs/design/origin-grants.md` section (3)) adds four host routes over the per-origin grant rows, never BRC-100 doors: `GET /origins`, `POST /origins/answer`, `POST /origins/grant` and `POST /origins/revoke` (`src/server/owner_door.rs`). The router serves them before the doors, which are its fallback, so the browser gate, the CORS layer and the preflight's gate never see them; a call is admitted only with no `Origin`, a loopback `Host`, and then the bearer under `AUTH_TOKEN`. Rows 192 to 200 are new, recorded last from the `fresh` and `auth` worlds: the empty listing (192), a direct grant and its listing (193, 194), the revoke (195), an answer to a row the store does not hold (196, 400 `VALIDATION_ERROR`), a page's call (197) and its preflight (198), a `Host` beyond loopback (199), each 403 `ACCESS_DENIED` naming the rule with no CORS header, and the missing bearer (200, the bearer's 401). Row 197 is the first answer of 403 `ACCESS_DENIED`, which moves from `UNPRODUCED` to `APP_CODES`; a grant row's `grantedAt` and `revokedAt` are the clock's and join `VOLATILE_KEYS`. The answer-once race needs a held call's pending row, which only the gate's switch (L5) writes; the router tests drive it. Rows 001 to 191 replay byte-identical, and the consumers' corpus is unchanged.

The design's L5a (the owner's ruling W1 (a) of 2026-11-03: the reference's four permission kinds, every power one row) moves rows 193 to 195, each re-recorded in its own commit. Row 193's request names one power, `{"originator": "owner.example:8443", "kind": "basket", "key": "[\"todo items\"]"}`, in place of the scope `wallet`; its answer's grant row carries `kind` and `key` where it carried `scope`, and `source` leaves it. Rows 194 (the listing) and 195 (the revoke with no kind, every live row of the host) move by the same two keys in the row they show. Rows 001 to 192 and 196 to 200 replay byte-identical, and the consumers' corpus is unchanged.

#### A prepared payment's send (#147)

A payer on the reference's client (ts-stack `57c5f13` `packages/sdk/src/auth/clients/AuthFetch.ts`) pays in two wallet calls: `createAction` with `noSend: true`, then `createAction` with `options.sendWith: [txid]` and no inputs or outputs (`submitPreparedPayment`). The second call builds nothing and takes no coin: the wallet hands the named payment to the broadcaster and answers `sendWithResults` alone, one entry a txid: `unproven` (a broadcaster took it, or had taken it), `sending` (not taken yet, or queued under `acceptDelayedBroadcast: true`), `failed` (no payment this wallet can send: unknown, or aborted; one such entry and none of the list is sent). With inputs or outputs beside it, or at `signAction`, the named payments are sent with the new one.

**Who may send it.** The spending permission is asked, and the amount counted, when a payment is prepared, in that month. A call that only sends asks nothing more of an origin whose grant stands, has run out, or was given for that one payment. Only the origin that prepared a payment can send it; the bearer token (`AUTH_TOKEN`) changes nothing there, since it never stands in for an origin. To any other origin its txid is one the wallet does not know: `failed`, the same status and the same body, whatever the payment's state, with nothing of its coins, at `createAction` and at `signAction`. An origin whose spending grant is revoked is refused, 400 `ERR_PERMISSION_DENIED`, whatever it names. Who prepared a payment is read from `origin_spends`, one row an action (0 satoshis for an amount of 0 or an origin `ALLOWED_ORIGINS` lists); a payment prepared by an older version that has no record of who prepared it cannot be sent by a `sendWith`; it can be aborted.

The spend gate judges the coins of every named payment again before the send (`src/spend_gate/send_with.rs`, `Named::of`), at `createAction` and at `signAction`, there for the names an unsigned `createAction` carried too. A coin is not held for being spent by its own payment, nor by that payment's own refused hold; any other hold (a frozen coin, a dead creator, another payment's hold, a beaten payment's) refuses the whole call, 403 `INPUT_NOT_OFFERED` with the coins under `held`, and nothing is built, signed or sent. A payment made under `allowPending` is judged under the word it was made under and the call's own: a scoped word is kept on the action as one label for each coin it named (`spend-gate:received:<txid>.<vout>`, row 281), so no other received coin is admitted by it. The call's own scope is judged as at any `createAction`: a coin that is spent, not this wallet's or not a received one is 400 `VALIDATION_ERROR`. The message says why only to a caller admitted to spend for that call; a call that asks no spending power (one that only sends, or one whose outputs sum to 0) is told which coin was refused and nothing more, so a coin of another origin's payment reads as one this wallet does not know. The reason goes to the log. A payment whose request reads `invalid` or `doubleSpend` is `failed`.

`noSendChange` is refused by name, 501 `SEND_WITH_NOT_SUPPORTED`, before the request is asked, locked, built, stored or posted: the wallet library checks the list and does not use it yet. Absent, `null` and `[]` are the call as before.

Row 292 is a call that carries only `sendWith` and names a txid of no payment (`failed`); row 293 a `noSend` create naming a change outpoint in `noSendChange`. Rows 317 to 319 are recorded last, so no row before them moves: the prepared payment of row 093 sent, the same call again, and an entry that is no txid (400).

What a recorded row cannot show is in `tests/wire_harness/send_with.rs`, through the same router over the `funded` world: the broadcaster is posted exactly the prepared transaction and the store gains no action; the delayed call queues it; an aborted payment is not sent; and a payment whose coin is frozen after it was prepared is not sent by any of the four roads (alone, beside a new payment, at `signAction`, and by the names an unsigned `createAction` carried). Who may send, the revoked origin and the scope are in `tests/wire_harness/send_with_callers.rs`.

#### The chain feed's status, pulled (#618)

Since the stack's keeper amended H5 and ruled the pull at use (#618), `status` keeps every field named below and adds two: `pace` (`pass`, the served pass pulls; `use`, the pass is off and the served `createAction` begins one page read when the last pull at use began an interval ago or more, waits for it 3 seconds at most, and the read lands for the next `createAction` when it ends later; a status stored before reads as `pass`) and `pausedUntil` (seconds since the epoch, `null` unless paused). `state` gains `paused`: the header service answered 429 (waiting its `Retry-After`, never under one pass's interval nor over an hour) or 429 without it or 403 (an hour), `lastError` names the answer, and no request is made before `pausedUntil`, then one. The pause is the process's (#710): every tenant of one `serve-fleet --daemon` at the same header service serves `paused` with the one `pausedUntil` and `lastError` while it stands, whichever tenant met it; a `stopped` tenant keeps its own state. Only a 200 ends it; any other answer at its end keeps it, its next one request an interval later (#710). `paused` is never served with a `pausedUntil` in the past: once no pause of the process stands, a stored `paused` row is served as the state it held before the pause, `pausedUntil` `null` (the store keeps that state beside the row, `beforePause`, which is never served). `passOff` now reads "the pass is off and no served `createAction` has pulled a page since the start"; once one has, `state` is the pull's. A 408 reads as a timeout (`reconnecting`), never a stop. Still no fixture moves: every world's `status` is `null`.

The daemon reads the header service's feed by its page endpoint alone, pulled by the served pass before each tick (one `GET /events` from the stored cursor, more only while the page says `hasMore`, at most 20 pages a pass, none between passes); the held stream is gone. `GET /chain-feed` keeps its shape (`status`, `cursor`, `frozenCount`) and `status` keeps every field (`source`, `state`, `cursor`, `delivered`, `reconnects`, `fault`, `lastError`, `updatedAt`). Two read as the pull's: `state` is `replaying` until a pull reads to `hasMore: false` since the daemon started (and after a pull that reached the page cap), `following` once one did, `reconnecting` after a pull that could not look (a timeout, a 5xx, a store that did not take a delivery), `stopped` after a stop, and the new word `passOff` when `BROADCAST_RECONCILE=0` turns the pass off and no page is read; `reconnects` counts the pulls that read again after one that could not look, zero on a healthy feed. `fault.kind` gains `unreadable` (an item the header service could not read, its fault in `detail`) and `cursorExpired` (HTTP 410, a cursor below the service's floor), beside `decode`, `cursorAhead` (409) and `refused` (any other 4xx); `feedUnavailable` is only ever in a status the stream stored. `updatedAt` is written at the end of every pull. No fixture moves: the corpus serves `status` as `null` (no feed ran in its worlds), and no door's answer depends on how the feed is read.

#### A transaction of exactly 64 bytes (GHSA-jjhc-7hvh-c3hm, BRC-237)

A transaction of exactly 64 bytes is never taken as proven by a merkle path here: BRC-237's condition, and the condition of bsv-rs's public advisory GHSA-jjhc-7hvh-c3hm. This host applies the rule itself, in one file (`src/proof_length.rs`), at two kinds of place:

- **The tracker host's word.** Before a merkle path is bound to a txid (the courier's path and every stored path a pass replays), the transaction's bytes are read wherever this host holds them: the store's transaction rows, then the tracker row's own owed record and re-announce BEEF. Only bytes that hash to the txid count. Bytes of exactly 64 bind no path, so the word stays below `mined` (the log's marker `tracker_subject_64_bytes`). No such bytes anywhere is "could not look" (`tracker_subject_not_read`): no path is bound and the word is never `mined`. Each marker is logged once a row a process, and again only when the row's fault changes.
- **The check ahead of the wallet library's doors.** A BEEF one of whose entries is a transaction of exactly 64 bytes that names a BUMP, or whose txid any merkle path of the bundle carries at level 0, is refused by name before the door is called; nothing is stored and nothing is posted. The served `internalizeAction` and `createAction`'s `inputBEEF` answer 400 `VALIDATION_ERROR` `transaction <txid>: a transaction of exactly 64 bytes is not taken as proven by a merkle path (BRC-237)`, the class this host gives every BEEF it cannot accept; `fund`, `receive`, `sync`, `gift-claim` and `export-beefs` refuse with the same words. The check stays when a later key library carries the rule, as a second check. An entry of 64 bytes that names no BUMP and that no merkle path of the bundle carries is an unproven transaction: it is not this check's and goes to the door, which answers in its own words (`Invalid BEEF at byte 48: InputNamesNoElement` for the test's entry, 400 `VALIDATION_ERROR`, nothing stored).

The cost: a genuine transaction of exactly 64 bytes (one input with an empty unlocking script, one output with a four-byte script: never one this wallet signs, and never a BRC-29 payment) is never read as `mined` by this wallet, and a BEEF that proves one is refused.

A coin whose creating transaction's bytes this host does not hold anywhere is held by the spend gate on that cause, not the header service's. The coin is listed in `held` with the reason `the store holds no bytes that hash to this txid`, and `createAction` answers as for any coin held for a reason a wait does not cure: 402 `INSUFFICIENT_FUNDS`, with no `Retry-After` and no re-read. A creator the header service could not answer for keeps 503 `HEADERS_UNAVAILABLE` with `Retry-After: 2`.

Rows 295 to 300 are new, recorded last from the `funded` world: the served `internalizeAction` handed that entry as a proven subject (295), as a proven ancestor (296) and under a BUMP that does not carry it (297), `createAction` with it as a proven source in `inputBEEF` (298), the basket after them (299, empty), and `createAction` with it as a source in `inputBEEF` that a merkle path of the bundle carries (300); each of 295 to 298 and 300 is 400 `VALIDATION_ERROR` in the words above. Two rows move. Row 084 (a header outage) keeps its answer; its world now stores a whole creator, so only the coin's outpoint moves. Row 086 (`createAction.unspendableCoin`, the `received` world's coin, whose creator's stored bytes are not one transaction) moves from the door's 400 `ERROR` (`BEEF error: ReaderUint8Array read exceeds available data`) to the gate's 402 `INSUFFICIENT_FUNDS`: its coin is in `held` with the reason above, and no `Retry-After` is sent. Every other row replays byte-identical.

#### A refused payment's coins, held (the hold default)

The owner's word of 2026-11-28: a refused payment's inputs stay held until a proof or the operator's act ends the hold (`REFUSED_PAYMENT_COINS`, `hold` by default; `src/refusal_hold.rs`). The served doors read the hold record, never the setting, and honour every open hold under either value. With no hold on record every answer is the one before, byte for byte: every added key, clause and reason below appears only while a hold is open, and the record is read only when its tables exist.

| door | with an open hold | row |
|---|---|---|
| `POST /createAction` (and every gated spend) | an input of an open hold is never offered, whatever its `spendable` column reads: it is in `held[]` with the word `held` and the reason `held: an input of refused payment <txid> until its proof, a competitor's checked proof or the operator (bsv-wallet release-held)` (for a hold of road `upgrade`: `held: an input of refused payment <txid>, held since the upgrade (retired before the hold setting; its inputs were waiting for the re-check), until bsv-wallet release-held or its own proof`; of road `beaten`: `held: an input of payment <txid>, or of one built on it; another transaction beat <txid> and is not at this wallet's spend depth yet (SPEND_DEPTH)`); the 402 `INSUFFICIENT_FUNDS` message gains, inside its parenthesis, `; S sats are held by M refused payment(s) until their proof or the operator (bsv-wallet actions --held)` (with a beaten payment held: `; S sats are held by M payment(s) refused or beaten, B of them beaten by another transaction that is not SPEND_DEPTH blocks deep yet (bsv-wallet actions --held; with no daemon running, bsv-wallet tracker-tick looks again)`), and is left without it when the held sum cannot be read | 301 |
| `POST /abortAction` of the held payment | 409 `CONFLICT`, `Invalid operation: transaction <txid> is held: a broadcaster refused it and no chain index knows it, after its bytes were answered; it is not aborted. It stays until its proof, a competitor's checked proof or the operator's bsv-wallet release-held`; for a hold of road `upgrade`, `Invalid operation: transaction <txid> is held since the upgrade: retired before the hold setting; its inputs were waiting for the re-check; it is not aborted. It stays until bsv-wallet release-held, or its own proof`; for one of road `beaten`, `Invalid operation: transaction <txid> is held: another transaction beat it and is not at this wallet's spend depth yet (SPEND_DEPTH); it is not aborted. Its coins come free when that one is`; nothing freed. A refused payment with no open hold is the library's to abort, as before | 302 |
| `GET /tx/{txid}` of the held payment | the added key `held`: `{"since": <unix>, "road": "...", "reason": "..."}` | 303 |
| `POST /createAction` whose post drew no accepting word and whose payment is then found absent | retired at once, 502 `BROADCAST_REJECTED`, only when every broadcaster that received it answered a definitive refusal (the wallet library's record of the post, `src/server/post_word/answers.rs`). Where one faulted, timed out or said nothing of it, that one may still hold it: under `hold` the payment is held by the road `createAction` (reason `a broadcaster did not answer its post; absent from the broadcaster asked and every chain index`), no coin is freed, and the call answers 200 with the payment `sending` and the added key `broadcast.held`: `{"since": <unix>, "road": "createAction", "reason": "..."}`. Under `release` it is retired as before (#746) | none: the corpus's one broadcaster always answers; `a_refusal_beside_a_fault_is_held_and_the_caller_is_told` (`src/server/handlers/tests/mutants.rs`) |
| `GET /health` (new) | `{"healthy": true, "service": "bsv-wallet", "refusalHolds": {"open", "satoshis", "basketSatoshis", "pastShare"}}`: always present, zeros with no hold (304); with one, the default basket beside the held sum (an open hold's inputs counted once, as held) whether the held sum is a quarter of it or more, and `holds`, each open hold's `{"txid", "road", "since", "heldSatoshis"}` (305) | 304, 305 |

`GET /health` is a host route beside `/chain-feed`, with its treatment: the browser gate admits the owner (no `Origin`, a loopback `Host`, the bearer under `AUTH_TOKEN`) or a seed-listed originator and refuses a page 400 `ERR_PERMISSION_DENIED`; it reads the store on the reader without a write, so a write lock held elsewhere leaves it answering 200, and a store busy for reads is 503 `STORE_BUSY` with `Retry-After: 1`, as the other host reads. The relay's own `/health` and the MCP's `health` tool are another service's and are unchanged. Rows 301 to 305 are new, recorded last from the `refusal-held` world (a mined coin spent by a refused payment whose hold is open, the coin's column then flipped back to spendable, as a library step that restores an input writes it) and the `fresh` world, so rows 001 to 300 replay byte-identical. Row 306 is new, recorded last from the `broken-holds` world (the hold record's two tables there to read and keeping none of the columns the read asks): `GET /health` over a store fault is 500 `ERR_HEALTH`. Rows 301 and 302 were re-recorded when the operator's command `bsv-wallet release-held` was added, their texts naming it; `listOutputs` is unchanged, so an output of an open hold may be listed there and is never offered.

#### The move to bsv-rs 0.11 and the libraries' new lines

One row of the corpus moves. Row 147 (`createAction` naming an input that another action of this wallet already spent, 400 with code 5) answers `"txid": ""` in its `reviewActionResults` entry where it answered 64 zeros. The refusal comes before a transaction is built, so there is no txid to name; the reference's wallet answers the empty text there (ts-stack `edf6e03`, `packages/wallet/wallet-toolbox/src/storage/methods/createAction.ts:507`). The reference's `HTTPWalletJSON.ts` at `edf6e03` accepts neither text: it takes an entry's txid only when it is 64 hex digits and names the action's own txid or a `sendWith` one, so its caller reads `Invalid wallet error reviewActionResults[0].txid` before the move and after it.

## 2026-12-28: pull request 787 closed unmerged after fifteen fix rounds

Pull request 787 was closed unmerged on 2026-12-28 after fifteen fix rounds: it had begun as a pin and grown into a
guard, inside this wallet, for a rule that belongs to the wallet library (what ends a payment, and when a coin of it is
free). The stack's captain ruled it and an audit on another vendor's model said the same; the rules that would have
stopped it at round three are in `CLAUDE.md` now (three fix rounds or 1,500 lines, then split or move the rule down a
layer; a fix round patches the review's listed fixes alone; an ending rule lives in the library). Its branch
`lane/pin-3` is kept for reference and never merged.
