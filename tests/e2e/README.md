# E2E harness

Run the 39 scenarios with `E2E_HERMETIC=1 NODE_USE_ENV_PROXY=1 node tests/e2e/run.js` using Node 24 and the release wallet and MCP binaries. Set `BSV_WALLET_BIN` and `BSV_WALLET_MCP_BIN` to binaries outside the checkout, and `E2E_WALLET_TMP` to the run's scratch directory. The [hermetic guide](../../docs/E2E-HERMETIC.md) describes the local stub, proxy wall and cleanup; the mainnet funder is described below.

The CLI judges no transaction itself; internalize verification belongs to the toolbox, with the node's word per input on the toolbox's lane ([toolbox #422](https://github.com/Calhooon/bsv-wallet-toolbox-rs/issues/422)).

## Running it

```bash
# Hermetic: a local stub stands in for every outside service, and no satoshi moves.
E2E_HERMETIC=1 NODE_USE_ENV_PROXY=1 node tests/e2e/run.js

# Mainnet: real satoshis, and the funder wallet on port 3320 (below). Once a release, by the captain.
node tests/e2e/run.js                   # all 39 scenarios
node tests/e2e/run.js --scenario 16     # one scenario
node tests/e2e/run.js --dry-run         # setup only, no scenarios
node tests/e2e/run.js --skip-woc        # skip the WhatsOnChain verification (faster)
```

The harness is Node.js. It starts fresh wallets, runs the scenarios against their HTTP API, their CLI, the MCP server and the database inspector, and sweeps what is left back to the funder.

A failed mainnet run keeps both wallet directories (keys and logs) and names them. They hold real coins: recover them, then delete the directories.

## The funder wallet (mainnet runs)

A dedicated funder wallet provides the run's funds and receives the sweep after it.

- **Location**: the `e2e-funder/` directory (gitignored: it holds `wallet.db` and `.env`).
- **Port**: 3320 (`FUNDER_PORT` moves it).
- **Default funding**: 100,000 sats per run (configurable via `FUND_AMOUNT` env var; scenario 22 needs 50,000 in wallet A at its start and the scenarios before it move about 40,000 out of A). Before funding, the default basket must hold the funding plus 1,000 sats of fee headroom, plus 15,000 sats if the `e2e-external` coin is missing.
- **SwiftBar**: a blue "E2E" icon in the menu bar (`~/bsv-wallet-cli-runner/e2e-funder.30s.sh`).

Setup, once:

```bash
mkdir -p e2e-funder
cd e2e-funder && ../target/release/bsv-wallet init
# Fund the funder wallet's address, then:
../target/release/bsv-wallet split --count 5
```

Before each run:

```bash
cd e2e-funder && ../target/release/bsv-wallet daemon --port 3320 &
```

**Budget.** A run costs about 3,000 sats net, in fees. It fails hard if the net cost is above 5,000 sats.

## What every run does

- **The spend gate's word**: a test wallet's coins are received payments not yet mined, which a plain spend takes at the default once a node holds them, if they arrived over mined parents (#746). The harness names `allowPending: received` on every spend a test wallet makes (the HTTP client's default; `--allow-pending received` on the CLI scenarios' `send` and `split`), and on the funder's funding transfer (its coins after a run are the sweeps, received and unmined). The funder's client never passes it otherwise. The scoped form (0.18.0, #63), `allowPending: {"received": ["txid:vout"]}` / `--allow-pending received --coin txid:vout`, offers only the named received coins; scenario 23 drives it on a third wallet.
- **Wallet logs**: each test wallet's `serve` log goes to `serve.log` in its temp directory; a failed run keeps both directories (keys and logs) and names them.
- **Ports**: the test wallets serve on 3370 (A), 3371 (B), 3372 (the C of scenarios 23, 36, 38 and 39) and 3374 (the browser gate scenes' D, 26 to 30, and scenario 39's `daemon`); 3375 is scenario 39's payer; `WALLET_A_PORT`, `WALLET_B_PORT`, `WALLET_C_PORT`, `WALLET_D_PORT`, `WALLET_P_PORT` move them. Every call the harness makes sends `Origin: http://e2e-test`, and every wallet it starts lists its originator, `e2e-test`, in its `ALLOWED_ORIGINS` (#411); the mainnet funder's `.env` must list it too. Never a port `~/bsv/prod-test-wallets/REGISTRY.md` reserves (3323, 3330 to 3344): on 2026-10-23 the harness's old default 3323 was the registry's `recipient` seat, whose daemon took the run's requests and had its balance swept to the funder. `startWallet` refuses a port that already answers and checks the server's identity against the directory's key before anything is funded.

## The scenarios (39)

| # | Name | Tests | Cost |
|---|------|-------|------|
| 01-15 | HTTP API scenarios | All 28 endpoints, crypto, certs, baskets, concurrency | ~3K sats |
| 16 | CLI parity | identity, balance, outputs, actions match HTTP | 0 sats |
| 17 | CLI split + spend | Split UTXOs, spend from split output | fees only |
| 18 | CLI compact | BEEF compaction, balance unchanged | 0 sats |
| 19 | CLI services | Chain/height via services command | 0 sats |
| 20 | UI (Playwright) | Database inspector UI renders, API + browser | 0 sats |
| 21 | MCP server parity | The 37 MCP tools vs HTTP API: 29 wallet tools, the five host-route tools (which `mcp/src/tests.rs` drives against a stub) and the owner's three (`list_origins` against the wallet's `GET /origins`; `mcp/src/tests.rs` drives all three) | 0 sats |
| 22 | Rapid internalize + spend | 10 cycles A→B, B internalizes and returns; no phantom UTXOs (needs 50,000 in A at its start) | fees only |
| 23 | Scoped allowPending | A third wallet C (:3372) with two received unproven coins from A: `allowPending: {received: [P1]}` offers P1 only (402 over it, P2 held "not named"; 2,000 within it on P1 alone), naming a spent or foreign coin is 400, the plain word returns the rest to A (#63) | fees only |
| 24 | Busy store | External sqlite3 WAL writer: createAction and the toolbox's abortAction write return 503 STORE_BUSY with Retry-After: 1; listOutputs and the two host reads stay 200; exit and a SQLite write probe confirm release, then all five are 200, balance unchanged (#204); #168's read pre-check stays covered by its unit test and fixture 116 | 0 sats |
| 25 | CLI self-send | A sends 1,000 to its own address: the balance is lower by the fee alone (read from the transaction) and the kept output is a spendable default-basket coin; a send of 1,000 to B is lower by amount plus fee, B takes it in with `fund` (#38) | fees only |
| 26 | Browser gate: no Origin | A wallet D (:3374) listing `http://app.example`: no `Origin` with `Originator: app.example` is the client's 400 `Origin header is required`, with and without the bearer; nothing reaches a door (the stack's scenario `2026-11-01-wallet-browser-gate-no-origin`, #411) | 0 sats |
| 27 | Browser gate: a new origin (b: refused, no pending row) | `http://new.example` is refused 400 `ERR_PERMISSION_DENIED` twice with no CORS header, then listed and the wallet restarted: answered | 0 sats |
| 28 | Browser gate: a granted origin | the listed `http://app.example` is answered, with an agreeing `Originator` too; under `AUTH_TOKEN` 401 without the bearer, answered with it | 0 sats |
| 29 | Browser gate: a revoked origin (b: delisted and restarted) | answered, then removed from `ALLOWED_ORIGINS` and restarted: refused; the scenario's expired grant is #414's | 0 sats |
| 30 | Browser gate: a disagreeing originator | an `Originator` header or a body `originator` naming another host than the `Origin` is 400 `VALIDATION_ERROR`, nothing reaching a door | 0 sats |
| 31-35 | Browser gate: spending, the probe record, the open doors' bound, a brief reconnect, the grant surfaces | the browser gate's later scenes (#411) | 0 sats |
| 36 | A refused payment's hold (hermetic alone) | A third wallet C (:3372) with a coin the stub mines for it: the stub's broadcaster refuses C's payment (`POST /_stub/reject`) and both voting chain indexes answer 404. `reconcile-broadcasts --execute` opens the hold: `balance` names the held line, `actions --held` lists it, a `createAction` over the offered sum is the 402 naming the held sum; `cleanup-abandoned --execute` leaves it held; `release-held` without `--execute` writes nothing and names the two walled broadcasters that never answered the post; with it, refused `post_unanswered` naming them (#746), then, once `tick` has offered the payment again twice, one `TRACKER_AGE_SECS` apart, `not_answered`, exit non-zero, naming WhatsOnChain and Bitails (behind the wall the toolbox's own explorers cannot answer, toolbox #98): the hold, the payment and its coin stand, and `GET /health` names the one open hold before and after. Then a payment handed to C that no broadcaster takes: the reference's client (`@bsv/sdk` 2.1.4's `HTTPWalletJSON`, pinned in `tests/e2e/package.json`) throws its review-actions error with `sending`, twice | 0 sats |
| 37 | A payer's two calls | The reference's client (`@bsv/sdk` 2.1.4's `HTTPWalletJSON`): A prepares a payment with `noSend`, then a `createAction` carrying only `sendWith` sends exactly it (`sendWithResults` alone, `unproven`, no action added), at once and after a delayed ask (`sending`); then every byte member door by door: an array of numbers in each answer, hex text in a request 400 (#147) | fees only |
| 38 | A person's own change under `serve` (hermetic alone) | A third wallet C (:3372), at `RECEIVED_TAKE=nodeCounted`, with one coin from A, which the stub mines: once C's tracker reads it mined, C asks for it with no `allowPending` until it is spent, inside three minutes of the block, every answer before it the 402, then spends its change the same way; the library then holds the coin's payment `completed` with its proof. A minute long: the library's proof gate opens at the second look at one tip (#746). Not run in a recording | 0 sats |
| 39 | A payment spent before its block (hermetic alone) | A wallet under `serve` (:3372) and one under `daemon` (:3374), `RECEIVED_TAKE` unset, each paid one coin from a mined coin of a payer's (:3375): a plain spend takes it, the library labels that action, and a second takes its change at once, with no block in between (#746). Not run in a recording | 0 sats |

## The external coin of scenario 24

E2E.24 keeps a 15,000-sat funder-owned coin in the `e2e-external` basket: `e2e` names the harness and `external` names its role as an external input to A's unsigned template. When that basket has no spendable 15,000-sat coin, the existing funding transfer to A carries one additional output to the funder's own locking script with `basket: 'e2e-external'`. Later runs reuse the coin without adding an output. The hermetic funder follows the same path. No scenario signs, spends or sweeps this coin. Toolbox `0.14.0-beta.3` selects the default basket in `src/storage/sqlx/create_action/mod.rs:150`, passes its ID to the count at `mod.rs:333-340`, and filters both count and funding selection by `o.basket_id` in `allocation.rs:77-79,388-410`; a named basket is outside ordinary funding and change allocation. Funder accounting includes both baskets, so reserving the coin does not count as spending against the unchanged 5,000-sat run cost cap (#336).

Design (c) remains: E2E.24 temporarily sets fresh wallet A's default basket's desired change count to one for the kept unsigned template, then restores it in `finally` before the WAL writer. The runtime query reads A's basket minimum and eligible change count, giving `demand = 1,000 + max(1, floor(minimum / 4)) + 23 + 500`, or 4,023 sats at the default 10,000-sat minimum for any available count, including zero. The scenario prefers the `e2e-external` coin and reads its BEEF with `listOutputs` and `include: 'entire transactions'` on that basket. Only a missing coin permits fallback to the default basket's largest coin, with a printed `WARNING #336`. The demand line names the source basket, coin and margin and requires at least 10,000 sats of margin; the reserved coin leaves 10,977 sats at the default minimum. Cleanup aborts the unsigned template and the run checks that the same coin survives the sweeps.

## Dependencies

Scenario 24 requires the `sqlite3` CLI on `PATH`; its absence fails the scenario. See [the hermetic busy-store coverage](../../docs/E2E-HERMETIC.md#busy-store-coverage) for the WAL read limit and timing.

Scenario 20 (UI) requires Playwright. Its Chromium lives in one folder per host, resolved in order: a non-empty `PLAYWRIGHT_BROWSERS_PATH` (the Studio Mac exports `/Volumes/Lanes/targets/bsv-wallet-cli-playwright`); else the standing checkout's `.cca/pw-browsers` (the parent of `git rev-parse --git-common-dir`, so every worktree on a host shares it; on the box `~/bsv/bsv-wallet-cli/.cca/pw-browsers`); else, without git, the worktree's own `tests/e2e/.browsers`. The run's check line names the folder, why and Node. Install once per host with the harness's step, never by hand; it sets `PLAYWRIGHT_SKIP_BROWSER_GC=1`, so it never collects another program's builds. The proven Node majors in `tests/e2e/package.json` are `20 || 22 || 24`: the Studio Mac's gate uses 20.19.5, the box's install uses 22.23.3, and CI uses 24. The box defaults to 26.9.0, under which Playwright 1.58.2's zip extractor never finishes after "extracting archive" (#366). The step refuses a Node outside the range before checking the local binary or downloading; running under 26 remains allowed. Select a proven Node with `nvm use 22` (or an installed `node@22` on `PATH`). Change the range only with a Playwright bump whose extractor is re-tested on each host:
```bash
nvm use 22
(cd tests/e2e && npm ci)
node tests/e2e/install-browsers.js
```

`tests/e2e/lib/browsers.js` is what resolves the folder. A host whose check line passes does not reinstall, and a zip is never unpacked by hand. The harness checks the pinned headless executable before it starts any wallet or asks the funder.
