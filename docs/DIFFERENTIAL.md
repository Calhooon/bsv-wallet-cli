# The differential harness (#70)

**When to run it, and how to read it.** Dispatch the workflow before a stable cut (RELEASING.md, "What runs before a tag"), naming the line to measure against: `gh workflow run differential.yml --ref beta -f base=main`; and run the tool by hand on any refactor (below). It reaches no real service: both binaries run behind the hermetic wall. Read the run's summary from the top. **The floor** is one binary recorded twice and must say `0 differences`; when it does not, the job stops there, and what it names is noise of the harness to cure at its root (#797), never a verdict on the wallet. **The differential** then compares the two binaries: each `[scenario]` heads the calls that answer differently, each call with every field that does and both values, so read down to the first one: later ones often follow from it. The last line counts both: `D differences in F fields`, D the calls that differ, F the fields of them that do. Its first lines say what was not compared: read them before the count. On a cut or a feature every difference is to be explained by a change the release means to make; on a refactor the count is zero. `INCOMPLETE` means a recording is not a whole run, and nothing is to be read from it.

The oracle of a refactor. `tools/differential` builds two versions of the binary, the base and the head, runs the hermetic e2e suite (`docs/E2E-HERMETIC.md`) once against each with the same wallets, ports and stub, records every call the scenarios make, and compares the two recordings byte for byte after a listed normalization. A refactor changes no output, so its differential is zero. The node's harness is the pattern (`bsv-script-lean/harness`): the base build is the oracle, the recorded suite is the corpus, the head is what is judged.

## Running it

From the checkout, with the cargo toolchain, Node 24 (22.21 works too) and `tests/e2e`'s `npm ci` done (scenario 20 needs Playwright's Chromium):

```bash
CARGO_TARGET_DIR=<your target dir> python3 tools/differential
```

That one command builds the base (the merge-base of `HEAD` and `origin/beta`) in a per-run scratch worktree with a cached target dir for that base commit and the head from the tree, runs both, and prints the report. An older base's scenarios it does not have are named, not compared (below). The variants:

```bash
tools/differential --base REV                    # the base at REV
tools/differential --base-bin B --head-bin H     # built binaries (CI); bsv-wallet-mcp is read beside each
tools/differential --same [--head-bin H]         # the floor: one binary run twice
tools/differential --compare R1 R2               # diff two recordings already made
tools/differential --exclusions                  # the normalization list with its reasons
tools/differential --out DIR                     # where the recordings, logs and report go
tools/differential --base-target DIR             # the base build's CARGO_TARGET_DIR
tools/differential --ports A,B,C,F,S              # explicit wallet A, B, C, funder and stub ports
```

Scratch goes under `$TMPDIR/bsv-wallet-differential/`, or `~/bsv/targets/bsv-wallet-differential/` when `$TMPDIR` is unset, `/tmp` or `/private/tmp`. Each invocation creates its own `base-<sha12>-<random>` worktree and removes only that worktree after building, even if the build fails. The base build cache is `target-base-<sha12>` unless `--base-target` names one: an exclusive `fcntl.flock` on `<target>/.differential.lock` covers both Cargo builds and the copy of `bsv-wallet` and `bsv-wallet-mcp` into the run's `bin-base/` directory. A head built by the tool is copied to `bin-head/`; each run's head `CARGO_TARGET_DIR` must be private to keep another build from replacing binaries during the copy. Recordings use the copies, never the cache's paths. The default output is a fresh `run-<timestamp>-<random>` directory, so invocations within one second do not collide. Two runs may share a machine; no private `TMPDIR` is needed. A lane keeps its runs under `/Volumes/Lanes/out/bsv-wallet-cli/` with distinct `--out` paths. Two recordings take about five minutes after the builds (2 min 25 s each over 37 scenarios, most of it the scenes' own waits).

A killed run may leave a registered `base-<sha12>-<random>` worktree: after confirming that run has stopped, remove it with `git worktree remove --force <path>` from this repository (`git worktree prune` alone keeps an existing directory). Old `target-base-<sha12>` directories, about 1 GB per base commit, are disposable build caches; delete a whole cache directory only when no run is building or copying from it. Completed `run-<timestamp>-<random>` output directories, including their binary copies, can be deleted when their evidence is no longer needed. Keep every active run's worktree, cache and output directory.

After both builds, just before recording, the tool chooses five distinct free TCP ports per invocation and prints them in the report header. Both recordings use that set for wallet A, B, C, the funder and the stub. Selection binds `127.0.0.1:0`, closes it, and retries duplicates or a port already answering on localhost; the harness's startup guards still check before serving, so a later clash still fails closed. It never chooses or probes the registry's ports (3320, 3323, 3330 to 3344), and does not prefer the harness defaults. Three ports are the harness's own and the tool does not choose them: scenario 20's inspector UI on 9321, and the browser gate's wallet D on 3374 with its inspector on 9374 (`WALLET_D_PORT`, `WALLET_D_UI_PORT` move those two). Two runs that overlap on one fail closed (exit 2), so rerun or stagger them. `--ports 3370,3371,3372,3373,3380` requests those fixed ports explicitly; repeated, invalid or registry ports are refused before building.

Exit 0 on zero differences, 1 on differences, 2 when a build, a path or a suite run failed (a failed suite's differences are no verdict) or the base fails a scenario it knows, 3 when a recording is not a whole run. The tool fails closed: a recording is incomplete when it has no events, no wallet event (or none for a seat the setup starts: the funder, A, B), no HTTP calls or no commands, a line that is not a JSON event (a truncated file), a missing `setup` or `sweep` phase, a scenario phase count other than the suite's own (read from `tests/e2e/scenarios`) or a phase the suite lacks; and a pair is incomplete when a phase holds a different number of calls and commands in the two. The report names each gap on an `INCOMPLETE:` line and its last line reads `DIFFERENTIAL: INCOMPLETE recording (...)`; two empty recordings are never zero differences.

## A base older than the suite (#802)

The scenarios are the head's, so a base cut from an older line is asked for commands and doors it does not have. The base therefore runs the whole suite alone first, and each scenario it fails is judged on that one recording, before any comparison. No list of scenarios is kept for this: the evidence is the base's own answer.

- **NEW**: the last answer the base gave before the scenario failed says the base does not have what was asked, and the scenario's failure is about that answer. Exactly four answers count (`unknown_to` in the tool): a command that exits 2 with clap's `unrecognized subcommand '<w>'` or `unexpected argument '<w>'`, `<w>` a word the scenario wrote; a 404 with an empty body, the router's answer to a route it does not hold, from a door that answers nowhere else in the recording; a 501 whose message is `<call>: <member> is not supported`, the member in the request; a tool the scenario needs that the MCP server's own `tools/list` does not name. The tie between the two is the failure's own line, recorded with the scenario's result, which must name the answer (`names_answer`): clap's line, which a failed command's error carries; `/<path> 404`, which the harness's client throws at a route the wallet does not hold; the wallet's `<call>: <member> is not supported`; the count the MCP server listed (`tools, got <n>`) or a tool it lacks.
- **FAILED**: every other failure. The base has what was asked and breaks: a wrong value, a 404 with a JSON body, a crash, another usage error, an unknown answer the scenario went on from, or one it expected and then failed in other words, elsewhere.

When either is found, both binaries are recorded without those scenarios (`DIFF_LEAVE_OUT`, refused outside a recording), so the pair holds the same calls over the same coins; each recording names what it was made without, and `--compare` reads it. The report opens with three parts, always printed, in this order:

```text
NEW at the head, not compared: N of 38 scenarios      each with the base's answer; never red
FAILED under the base, not compared: N of 38 scenarios    each with its failure; exit 2, red
COMPARED: N of 38 scenarios                           the differences below; exit 1 on any, 0 on none
```

A green with a NEW part is a verdict on the compared scenarios alone. The new ones are not run on the head by this pair: the floor (`--same`), which the workflow runs first, runs the head's whole suite twice.

A base may also ask a host the head's harness no longer lists. The wall refuses it as it refuses every host; when that is the run's one fault (`run.js` exits 3), the pair is read, the COMPARED part names the host, and each phase's `stub` line counts it as a difference. The same fault in the head is a failed run.

## What the report lists

Each call that differs is listed once a field, in this order: what was asked (`request`, `argv`), the outcome (`status`; `exit`, `signal`), the answer (`response`; `stdout`), and a command's `stderr` last, whose log lines differ between any two lines of the code. A field that is a JSON object on both sides (an answer, a `--json` command's stdout, a phase's `stub` counts) lists each of its members that differs, and counts as one field. Within one member, a list or a text, the report shows the earliest difference alone: to read such a call whole, open the two recordings at its number. A call only one side made is listed and counted as a difference, with no field.

## What is recorded

Under `DIFF_RECORD=<file>` the harness writes one JSON line per event (`tests/e2e/lib/record.js`):

- every HTTP call a `WalletClient` makes (`tests/e2e/lib/wallet-client.js`): the seat (A, B, C, funder), the method, the path, the request body, the status and the response body;
- every command of the wallet binary a scenario or `setup.js` runs through `execSync`, and the browser gate's and scenario 36's, which run it without a shell (`record.js`, `command`): the seat, the argv, the exit code, stdout and stderr;
- the owner's routes the browser gate's scenes call (`GET /origins`, `POST /origins/answer`, `GET /permission-audit`) and those scenario 21 calls on wallet A beside the MCP's tools (`GET /origins`, `POST /origins/revoke`), and the calls `@bsv/sdk`'s client makes in scenarios 36 and 37, as every HTTP call; a scene that asks until the wallet settles records the reading it settled on;
- each scenario's result, and the tool names the MCP server's `tools/list` answers scenario 21;
- each wallet's directory, port and identity key once, as a `wallet` event;
- at the end of each phase, a `stub` event: the calls the hermetic stub answered in that phase, by provider and route with its status (`woc` `GET /tx/{id}/hex 200: 3`), and each known wall target's per-phase attempt count (`walled`), so a changed rung or broadcaster fan-out is a difference;
- each with its phase (`setup`, the scenario's name, `sweep`) and a sequence number taken when the call starts.

The tool prefixes each recording with a `ports` metadata event naming all five chosen ports, including the stub's. `--compare` can read recordings from separate invocations: wallet ports, recorded ports in loopback URLs and CLI `--port` operands are normalized by role, like the wallet directories. The metadata supplies that map and is not a compared harness call. Other numbers, hosts, URL paths and unrecorded ports stay literal; `--exclusions` names the rule and its reason.
Port normalization makes a cross-run comparison readable, but it is not a zero test because the root keys differ; a zero test compares the pair within one run.

Not recorded: scenario 20's fetches of the inspector UI and its browser, scenario 21's other JSON-RPC to the MCP server (the MCP server's own HTTP calls to the wallet included), the `serve` logs, and the stub's requests and answers themselves (only their counts, above). Of scenarios 26 to 36: the MCP's and the inspector's side of 27, 32, 34 and 35 (`list_origins`, `answer_origin`, `/api/origins`); scenario 35's `origins` commands, five readings taken at once (its `GET /origins` readings are recorded); every call's request headers and an answer's CORS and `Retry-After` headers; the `sqlite3` reads and writes and the stub's control calls of 36; and the stderr of 36's `tick`, whose log names the stub's tip by a hash made of the clock and lists the library's call history in a map's order. Of scenario 37: its `sqlite3` reads of wallet A's store (how many actions, a payment's word, its reserved inputs), a program that is not the wallet, so there is no binary to compare. Those scenarios still run and must pass in both runs. Scenario 38 is skipped in a recording: its wallet lives by its served passes, and a recording's wallets make none.

Under `DIFF_RECORD` the harness's HTTP calls run one at a time in the order the scenarios issue them. Scenario 10 fires five sends together; they would otherwise reach the wallet's spending lock in the scheduler's order, and every coin graph after them would follow that order. The race itself is the plain hermetic run's to test, which records nothing.

**The same wallets.** `DIFF_ROOT_KEYS=<A>,<B>,<C>,<funder>,<D>` (64-digit hex each) makes `setup.js` pass the seat's key to `bsv-wallet init --key` instead of drawing one. The tool draws the five keys once per comparison and gives both runs the same ones. D is the browser gate's wallet, started afresh by each of its scenes under the one key. A wallet whose seat has no key is refused by name: one that drew its own would differ at every run (#797). The variable is refused outside `E2E_HERMETIC=1`, so a known key never holds mainnet sats. The harness also sets `E2E_RNG_SEED` for the wallet and storage streams (toolbox #106), with a distinct repeatable seed for each CLI invocation so reopening a store cannot repeat its server's action references.

**No recording holds a key.** `record.js` writes every key of `DIFF_ROOT_KEYS` as its seat's name, `<root-key:A>` (so `init`'s argv is `--key <root-key:A>`), in every line and in the error a failed command throws; the tool refuses a run whose recording or log holds one (exit 2), and `tools/test_differential.py` greps a recording for each key. A failed run keeps the wallets' directories under `--out` (`base-wallets/`, `head-wallets/`: each `.env` holds `ROOT_KEY`); the CI job's upload leaves them out and carries the report, the recordings and the run logs only.

The harness, the scenarios, the stub and its fixtures are the head's tree for both runs: only the binary differs.

## The exclusions

`tools/differential --exclusions` prints the list: each field path the tool normalizes, and why two runs of the same code legitimately differ there. The report repeats it at its top. This page does not copy the list, so it cannot drift from the code.

The rule for the list: a field goes on it only with evidence from the floor (`--same`: one binary twice, same keys, same stub), and the reason names the source of the difference in the code. A txid or a signature is never excluded as such. Before this pin the toolbox drew change derivations and references from `thread_rng`; beta.1 seeds them in the harness. BRC-2's per-call IV remains unseeded. The tool parses every transaction in the recording and renames the atoms one run holds alone to `<rand:N/LB>`, numbered in order of appearance, `L` the atom's decoded byte length (a ciphertext as well as a txid or a key; a signature's DER body is `<rand:N/der>`), so an atom that grows or shrinks is a difference, so two equal normalized recordings are a consistent bijection of their random atoms. An input's script is split into its pushes: only a signature's DER body and a push of 20 bytes or more (a public key) are atoms; the push count, each push's opcode, each signature's sighash byte and its strict DER form (BIP 66, low-S) are compared, so a build signing with sighash `0xC1` against a `0x41` preimage is a difference. A renamed signature's length byte is written `der+1`: the DER length of a random r and s is the draw's (70 to 72 bytes), and with the literal byte the floor of 2026-10-23 showed 87 differences in 11 phases instead of 13. Every amount, count, order, script template and deterministic value is still compared byte for byte.

## The beta.1 floor

Toolbox 0.14.0-beta.1 ends equal-coin selection on output_id (#105) and
provides seeded storage draws (#106). References, derivationPrefix and
derivationSuffix are now compared literally. Auth nonces, manager salts,
monitor jitter and certificate issuance nonces remain outside that seed
(toolbox #191); BRC-2 IVs remain the SDK's draw. `--exclusions` names those
sources. The pin's floor reads `0 differences over 359 calls and 35 commands`, with
13 unshared atoms per run still renamed (BRC-2 ciphertexts). Both runs pass
24/24. Any remaining difference is reviewed, never hidden by adding an exclusion.

A pin move uses the re-record reading: the base and head intentionally differ,
so a non-refactor PR reports the difference as a warning under the job's
existing exit mapping. A failed build, failed suite or incomplete recording
still fails. Each re-recorded fixture and reason belongs in the pin PR.

PR 332's fix round (#277 finding 5) restores scenario 08's BEEF coverage:
both malformed inputs include a valid payment remittance and must answer
`INVALID_BEEF`. The earlier pin recording's two `error-resilience` rows
(`INVALID_BEEF` to `VALIDATION_ERROR`) reflected the remittance check
short-circuiting before BEEF. They disappear in the corrected recording;
no normalization or exclusion is added for them.

## The floor over 37 scenarios (#797)

By 2026-12-26 one binary recorded twice read 112 differences. 110 were wallet D's (scenarios 26 to 35), whose key was drawn at each run: its key is now a seat's. Two were scenario 36's `GET /health`, the second a hold opened: named in `--exclusions`, that field of that answer alone. The pairs run to prove it showed three more, each a race of the harness and cured there: the stub closed an idle connection after Node's 6 s, so a wallet posting at that moment was reset and scenario 22 failed; scenario 32's waits added up to a call the rate bound let through at a place that moved; and a served wallet's own 60 s pass was counted in whichever phase the clock put it, so under `DIFF_RECORD` it waits past the run's end (the plain hermetic run keeps it, and the differential does not compare it). A fifth race was met on CI under #802: scenario 37 lists its coins with their transactions right after its posts, and how many proofs that call asks for hung on how full the posts had left the explorer's gate (three calls in 1.1 s, against the 1 s the call has for its asks). While recording, the scenario first waits until the gate is open (`record.js`, `gatesOpen`). The floor is now a step of the workflow, run first, and `lint` holds the rule on planted pairs (`tools/test_differential.py`, `OneBinaryTwice`).

## The label rule and CI

The workflow `differential` (`.github/workflows/differential.yml`) runs on `workflow_dispatch` (`gh workflow run differential.yml --ref beta -f base=<branch>`; empty, the commit before HEAD) and once before a tag (RELEASING.md), never on a push or a pull request (the owner's word of 2026-10-27: a push and a PR run exactly the required set). A refactor PR's differential is the lane's REPORT line and its cold review's own run. The workflow builds the PR's base branch at its tip and the PR's head with the pinned toolchain 1.98.1, records the head twice and fails unless that floor is zero, runs `tools/differential --base-bin ... --head-bin ...`, writes the report's three parts and its `DIFFERENTIAL:` line to the run's summary, and uploads the report and both recordings as the artifact `differential`. It runs the floor's pair and one comparison pair per job, and the base once more when it is older than the suite.

- A PR carrying the label `refactor` fails on any difference. `REFACTOR_FAILS: 'true'` is enabled with this pin: toolbox #105 and #106 are in the binary and its same-binary floor is zero. A failed or incomplete suite is never a comparison verdict.
- Any other PR passes and reports. A feature changes outputs by design; its differences are its review's reading, and a behaviour change changes its fixture in its own commit (docs/WIRE.md).
- A failed build or suite run, or an incomplete recording (exit 3), fails the job either way.

The labels are read when the job's differential step runs (`gh pr view --json labels`, with `pull-requests: read`), not from the event payload, which a re-run reuses: a label added or removed after the run started counts on a re-run of the job. A label change does not start a run by itself (`labeled` and `unlabeled` are not among the workflow's triggers: they would re-run, and cancel, every job of CI); a failed read of the labels fails the job. The job is not a required check yet; the captain decides after it has run a week.

## The exit test

A refactor PR carries the report with zero differences: `DIFFERENTIAL: 0 differences over N calls and M commands`. A lane cannot mark a refactor done without it. The pin records the pair: the head against its base and the floor (`--same`) on the head, both `DIFFERENTIAL:` lines in the REPORT; a difference the floor does not show (an earlier scenario, another field than the coin choice's) is the refactor's.
