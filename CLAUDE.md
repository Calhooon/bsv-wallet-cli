# bsv-wallet-cli

> Single Rust binary providing both a CLI wallet and an HTTP server that implements all 28 BRC WalletInterface endpoints, wire-compatible with the MetaNet Client.

## Architecture

The binary has two modes: **CLI commands** for interactive wallet use, and an **HTTP server** (port 3322) that is wire-compatible with MetaNet Client.

```
src/
  main.rs          — CLI entrypoint, routes clap subcommands
  context.rs       — WalletContext: loads ROOT_KEY, opens SQLite, configures services
  cli.rs           — Clap argument definitions
  commands/        — One file per CLI command (init, send, daemon, serve, split, etc.)
  server/
    mod.rs         — Axum router setup, CORS, auth middleware, SpendingLock
    handlers.rs    — All 28 endpoint handlers, each translating MetaNet JSON ↔ SDK types
    types.rs       — MetaNet Client JSON request/response structs (the translation layer)
```

**Dependency chain**: `bsv-wallet-cli` → `bsv-wallet-toolbox-rs` (wallet engine, SQLite storage, signing, broadcasting) → `bsv-rs` (WalletInterface trait, crypto primitives). A beta line takes bsv-rs 0.11.2 from the registry and the toolbox and bsv-tracker from their `beta` branches, the same spelling in both manifests, the exact commits in the two committed locks (`cargo update --precise`); `release.yml` refuses a tag while a lock holds a `git+` source. `src/tracker_host.rs` stores a hint in the crate's serde form and holds, as stored and surfaced, a row whose hints it cannot read; a caller's key argument is read by bsv-rs's `validate_public_key` (the reference wallet's `validatePublicKey`, bsv-rs #579); ordinary refusals carry their reference class (#330), the toolbox's typed faults their family (#342), and discovery reads the trust settings of `TRUST_SETTINGS` (#331). Main never pins a prerelease.

## Conventions

- **MetaNet Client wire compatibility** is the top constraint. The HTTP server must produce identical JSON to the MetaNet Client so existing tools (x402 skill, BRC-31 auth) work without modification.
- **Translation layer** (`server/types.rs`): MetaNet Client uses different JSON shapes than the Rust SDK. Key differences:
  - `protocolID`: mixed array `[2, "name"]` vs SDK's `Protocol { security_level, protocol_name }`
  - `counterparty`: hex string vs `Counterparty::Other(PublicKey)`
  - Binary data (`tx`, `signature`): JSON number arrays `[0,1,2,...]` vs hex strings
  - Field names: MetaNet Client uses `protocolID` / `keyID` (capital D). Use `#[serde(rename = "protocolID", alias = "protocolId")]` since `rename_all = "camelCase"` produces lowercase `d`: the rename is the wire name, so a refusal names the field as the caller sent it (#122 item 3), and the alias still reads the lowercase spelling.
- **getVersion** answers this wallet's name and its version's core, `bsv-wallet-cli-<major>.<minor>.<patch>` (`handlers::WALLET_VERSION`, `bsv-wallet-cli-0.19.0` at 0.19.0-beta.4): BRC-100's `[vendor]-[major].[minor].[patch]` within 7 to 30 bytes, the MetaNet Client's shape (#122 item 6). Never the toolbox's string; a pre-release identifier has no room in it, and `bsv-wallet --version` prints the whole version. The wire corpora write it as `bsv-wallet-cli-<major>.<minor>.<patch>`, so a version commit moves no fixture.
- **SpendingLock**: A FIFO mutex serializes `createAction` calls. With limited UTXOs, concurrent spending races on SQLite's write lock. Non-spending endpoints (crypto, queries) run fully concurrent.
- **One chain word per wallet (#639)**: `--testnet` is the context's chain, the store's `chain` setting `init` writes, the chain the `Wallet` is built on and the one the toolbox's `internalizeAction` judges a received payment by: a `--testnet` wallet's `getNetwork` answers `testnet` and its door judges under testnet's heights (Genesis 1,344,302); a mainnet wallet answers `mainnet` as before. A store whose `chain` setting is the other chain's is refused at open by name (`store::require_chain`), before anything is served.
- **Daemon vs Serve**: `daemon` = Monitor (background sync tasks) + HTTP server. `serve` = HTTP server only (dev mode, no background sync). The daemon reads the header service's chain-event feed by its page endpoint alone, pulled by the served pass before each tick (one `GET /events` from the stored cursor, more only while `hasMore`, at most 20 pages, none between passes; #618): no stream, no timer of its own. With `BROADCAST_RECONCILE=0` the page is pulled at use, by the served `createAction` alone: its spend gate begins one page read before its creators when the last pull at use began an interval ago or more; the act waits for it 3 s at most and judges on what it holds, and the read runs to its end outside the act (within half the interval), landing for the next one; one in flight, never waited on by a later act; the reads run in a task of their own beside the server (`chain_feed::serve_beside`), and one that panics ends alone, logged at error naming the tenant (one read an interval while it spends, none idle; `GET /chain-feed`'s `pace` `use`, state `passOff` until then; `send`, `split`, `drain` and `gift-send` read no feed and judge on what the daemon last pulled; a backlog is caught up one page an interval, state `replaying`; #710). A pass whose pull did not read to the end keeps its ring of tips. A 408 fails that pull; a 429 waits its `Retry-After` (floored at the interval, capped at an hour), a 429 without one or a 403 an hour (state `paused`, `pausedUntil`), then one request; the pause is the process's (`chain_feed::FeedPauses`: one at a header service for every tenant of `serve-fleet --daemon`, its one request's answer every tenant's; only a 200 ends it, any other answer at its end keeps it at one request an interval, and a tenant's own stop is its alone; its end is logged at info; `GET /chain-feed` never serves `paused` once none stands, but the state stored before it), held in memory (a restart inside one asks again at once; a `Retry-After` date reads as absent: an hour); any other 4xx stops until a restart. `serve` and `CHAINTRACKS_URL=off` read no feed.
- **The explorer ladder (0.17.0, #50; the owner's word of 2026-10-22)**: each chain scanner has its own rate limits, so when one fails we go to the next. Every chain question that leaves the wallet asks WhatsOnChain, BananaBlocks and Bitails as each other's fallbacks: the toolbox's ladders (=0.14.0-beta.8: `get_raw_tx`, `get_merkle_path`, `get_utxo_status`, `get_status_for_txids`, `is_utxo`; `is_utxo_with_spender` for the spend probe (0.18.2, #196: one ladder pass per outpoint, four explorer requests in the bound-spender witness with or without the header service, plus a proof and header when needed; without the header service this is four rather than 0.13.0's two. Bytes alone name the bound spender unconfirmed; an unreadable or unbound name is `(Unknown, None)`, never unspent, toolbox #96); `get_utxo_leads` for `sync`'s discovery, where one explorer's list is a lead and each lead is verified before it is received) and the CLI's own rungs in `src/explorers.rs` (`receive`'s couriers: WoC `/beef`, then BananaBlocks `/hex` with the services' checked proof, then `get_beef`) and `broadcast_verify`'s chain indexes (WoC, Bitails, BananaBlocks). A fault (a 429, a timeout, a 5xx, a malformed body, bytes that do not hash to the txid) is "could not look": it moves to the next rung at once and is never "unspent" or "absent". A negative needs a second provider's clean answer (BananaBlocks' 404 is a gap, never a vote). No rung sleeps on a 429: the rung is skipped without a request until its Retry-After passes (the toolbox's `RateGate`); at toolbox 0.14.0-beta.6 the header services (Chaintracks, BHS) pass the same gate (toolbox #148): a call inside the window is `Rate limited: <service>: retry after <n>s` and the next header rung is asked. Every explorer call logs `explorer_call` at info with `provider`, `call`, `status`, `ms`. The spend gate and the tracker read the wallet's own proof records, never an explorer.
- **The chain word's repair (#682)**: A `--testnet` store made under a toolbox pin at 0.14.0-beta.3 or below reads `main`; its refusal names `bsv-wallet --testnet repair-chain` (with the store's `--db`), which reads the chain the header service serves by its block 0 and writes the word only on a stored proof found on that service when it is the command's chain's (`agrees`), or with `--unchecked` when nothing is positive (`none`), never when a proof is found on the other chain's service (`disagrees`), and `init` and `ui` ask the same check (#682).

## Development

```bash
# Build
cargo build --release

# Run daemon (default port 3322)
bsv-wallet daemon

# Run daemon on a custom port
bsv-wallet daemon --port 3322

# Run HTTP server only (no background sync)
bsv-wallet serve --port 3322

# Run tests (41 synthetic tests, no server needed)
cargo test --test integration

# E2E tests (Node.js, requires funder wallet on :3320)
# See "E2E Testing" section below for full setup.
node tests/e2e/run.js                   # all 37 scenarios
node tests/e2e/run.js --scenario 16     # single scenario
node tests/e2e/run.js --dry-run         # setup only, no scenarios
node tests/e2e/run.js --skip-woc        # skip WoC verification (faster)
```

Environment variables: `ROOT_KEY` (required, set by `bsv-wallet init`), `SPEND_DEPTH` (default 1, the floor), `SPEND_OWN_CHANGE` (default 1; 0 holds our own unmined change), `CHAINTRACKS_URL` (required: your header service, or `off`; no default; with no header service nothing is marked proven (every merkle proof is refused); the wallet's own spends of its proven coins still reach allocation, judged at the latest era; an incoming or caller-supplied BEEF with proofs needs headers and is refused with the toolbox's text (`the merkle proofs of a BEEF the wallet did not sign need headers, and no header service is configured`); discovery answers no overlay certificate (the local and configured records still answer); toolbox 0.14.0-beta.5, #372), `BREAK_GLASS_EXPLORER_HEADERS` (break-glass, off by default), `WOC_API_KEY` and `BITAILS_API_KEY` (optional explorer keys), `BANANABLOCKS_BASE` (unset = the chain's default, empty = off), `ARC_MODE` (unset or blank = `arcade`, the default by the owner's word of 2026-10-27, #300; `classic` deprecated, "arc is just deprecated, arcade is the standard", the hermetic stub's until #299, never a default or a failover; any other value refused at start by name; `ARCADE=1`/`0` the older switch; `bsv-wallet config` prints `arcade (default)` or `classic`), `ARC_URL` (the Arcade endpoint, blank = the mainnet default; a `--testnet` wallet in Arcade mode without it is refused by name; or classic ARC's URL), `TAAL_API_KEY` and `MAIN_TAAL_API_KEY` (deprecated: classic mode only, logged as unused in Arcade mode), `AUTH_TOKEN` (optional, bearer auth for the owner's non-browser callers; it never stands in for an origin), `ALLOWED_ORIGINS` (the browser gate, #411: the originators the served doors answer, comma-separated, in the reference's form (ts-stack edf6e03 WalletPermissionsManager's `prepareOriginator`: a host with an optional port, no scheme, lowercased), e.g. `localhost,127.0.0.1`; each entry is its hostname's grant, every port of the host (the reference's hostname scope); an entry with a scheme or a path is refused at start naming the rule; unset answers none, so every caller, the bearer's too, sends an `Origin` (`Origin: http://localhost`, the browser's form) whose originator the list names), `TRUST_SETTINGS` (discovery's trusted certifiers and threshold, the reference's trust settings JSON; unset = the chain's default certifiers; #331), `REFUSED_PAYMENT_COINS` (what a refused payment's coins do: `hold`, the default by the owner's word of 2026-11-28, or `release`, any case; blank reads as unset; any other value refused at start by name; `bsv-wallet config` prints `hold (default)` or `release`; under `hold`, at `reconcile-broadcasts --execute`, `cleanup-abandoned --execute` and the daemon's ticker, the definitive absence of a payment no broadcaster took opens a hold instead of retiring it: the payment keeps its word and its inputs stay spent by it until its proof or a competitor's checked proof at `SPEND_DEPTH` ends the hold; under either value those three never retire a payment whose hold is open, and the ticker asks it no presence probe; under `release` with no open hold they retire as before. The record is `src/refusal_hold.rs` with its tables in `src/store/refusal_hold.rs`, created by a writer when it needs them and never by a read; the served pass's close step ends a hold on its proof (the store's `completed`, or the tracker's checked `mined` word: `mined(h)`, our header at `h` carrying the stored path's root, not suspect, at the spend depth) or a competitor's checked proof, adds `; refusal holds: ...` to its line when a hold is open, opened or ended, and logs `refusal_holds_share` at error when the open holds reach a quarter of the default basket, once when they cross it and then once an hour while they stay past it. The served doors read the record, never the setting, and honour an open hold under either value: the spend gate never offers an input of an open hold, whatever its `spendable` column reads (the reason `held: an input of refused payment <txid> ...`); the 402 names the held sum; `abortAction` and `abort-action` of a held payment are 409 `CONFLICT`; `GET /tx/{txid}` adds `held`; the host read `GET /health` names the open holds, their sum, the basket and `pastShare`; with no hold on record every answer is as before. Once a store, under `hold` alone, at `serve` and `daemon` start and at `cleanup-abandoned --execute` and `reconcile-broadcasts --execute`, the upgrade pass holds each payment retired before the hold setting whose inputs wait for the re-check (road `upgrade`) and writes its marker, which creates the record's tables. A held payment an older binary retired stays an open row on the record, its sats counted in the served pass's clause and at the share, until one of its ends. `bsv-wallet release-held <txid> | --all [--execute]` ends a hold by the operator's act: without `--execute` it prints the hold and what releasing it means and writes nothing; with it, a proof present closes the hold and frees nothing, a request reading `sending`, a broadcaster's take since the hold or anything short of the definitive absence asked again at that moment refuses (`no_hold`, `sending`, `taken`, `seen`, `not_absent`, `below_depth` while the checked proof of a transaction that beat the payment, or beat one whose open hold keeps a coin of it, is short of `SPEND_DEPTH`, and `not_answered` while a status source does not answer or no ask for that proof was answered; the hold and every coin as they were), and otherwise the payment is retired as `release` would have retired it and its coins come back on the retire's rules (an `upgrade` row is closed for the locked-input re-check); it cannot be undone. After the retire, and after the claim of its request for a payment already `failed`, the command reads the payment again and ends the hold only when its transaction reads `failed` and its request `invalid` (or it has none), refusing `sending` otherwise. The close step, at every served pass and with `BROADCAST_RECONCILE=0` at the pass's interval alone, opens again any hold the operator ended, however long ago, whose payment is alive again (its transaction not `failed`, or its request neither `invalid` nor `doubleSpend`), logging `refusal_hold_reopened_after_release` at error. `actions` marks a held payment and totals the holds, `actions --held` lists them, `balance` prints `held by M refused payment(s): S satoshis` after its sum (`--json`: `heldByRefusedPayments`; a beaten payment's on their own line and key, `heldByBeatenPayments`) and leaves the held sats out of `satoshis`, and `serve` and `daemon` warn `refusal_holds_open` at start; each appears only when a hold is open. A hold of road `beaten` (a payment another mined transaction beat after this version first opened the store; the first open by a writer marks the ones beaten before it, which are left as they are) lists every coin the payment and all built on it spent and ends by the close step once the competitor's checked proof, kept on the payment's tracker row, is `SPEND_DEPTH` deep; a replaced block opens it again; after 16 asks that found no proof it stays open under `hold` and ends under `release` (`src/competitor_depth.rs`, `src/store/refusal_hold/beaten.rs`). `send`, `split`, `drain` and `gift-send` run one round of that step before their gate. A hold of road `upgrade` (a payment already failed before the hold setting) is left open by the close step without asking the tracker: it ends by `release-held`, or by its own proof if the library's unfail finds one. `listOutputs` is a wire answer and is unchanged: an output of an open hold may be listed there and is never offered. Not yet: the stable line's pick), `RUST_LOG` for tracing. Note: port is set via `--port` CLI flag, not an environment variable. Every variable is read once at start by `src/config.rs` (#80; the arch rule A7 refuses a read anywhere else): a malformed number, address or URL is refused naming the variable, and `bsv-wallet config [--json]` prints every setting with its effective value and its source, secrets as `<set>`.

## E2E Testing

The E2E test suite (`tests/e2e/`) is a Node.js harness that spawns fresh wallets and runs 37 scenarios covering the HTTP API, CLI commands, MCP server, and database inspector UI.

### E2E Funder Wallet

A dedicated funder wallet on port 3320 provides initial funds and receives sweep-back after each run.

E2E.24 keeps a 15,000-sat funder-owned coin in the `e2e-external` basket: `e2e` names the harness and `external` names its role as an external input to A's unsigned template. When that basket has no spendable 15,000-sat coin, the existing funding transfer to A carries one additional output to the funder's own locking script with `basket: 'e2e-external'`. Later runs reuse the coin without adding an output. The hermetic funder follows the same path. No scenario signs, spends or sweeps this coin. Toolbox `0.14.0-beta.3` selects the default basket in `src/storage/sqlx/create_action/mod.rs:150`, passes its ID to the count at `mod.rs:333-340`, and filters both count and funding selection by `o.basket_id` in `allocation.rs:77-79,388-410`; a named basket is outside ordinary funding and change allocation. Funder accounting includes both baskets, so reserving the coin does not count as spending against the unchanged 5,000-sat run cost cap (#336).

Design (c) remains: E2E.24 temporarily sets fresh wallet A's default basket's desired change count to one for the kept unsigned template, then restores it in `finally` before the WAL writer. The runtime query reads A's basket minimum and eligible change count, giving `demand = 1,000 + max(1, floor(minimum / 4)) + 23 + 500`, or 4,023 sats at the default 10,000-sat minimum for any available count, including zero. The scenario prefers the `e2e-external` coin and reads its BEEF with `listOutputs` and `include: 'entire transactions'` on that basket. Only a missing coin permits fallback to the default basket's largest coin, with a printed `WARNING #336`. The demand line names the source basket, coin and margin and requires at least 10,000 sats of margin; the reserved coin leaves 10,977 sats at the default minimum. Cleanup aborts the unsigned template and the run checks that the same coin survives the sweeps.

- **Location**: `e2e-funder/` directory (gitignored — contains wallet.db and .env)
- **Port**: 3320 (configurable via `FUNDER_PORT` env var)
- **Default funding**: 100,000 sats per run (configurable via `FUND_AMOUNT` env var; scenario 22 needs 50,000 in wallet A at its start and the scenarios before it move about 40,000 out of A). Before funding, the default basket must hold the funding plus 1,000 sats of fee headroom, plus 15,000 sats if the `e2e-external` coin is missing.
- **The spend gate's word**: a test wallet's coins are received payments not yet mined, which the gate holds from a plain spend (R1 (d), 0.15.0). The harness names `allowPending: received` on every spend a test wallet makes (the HTTP client's default; `--allow-pending received` on the CLI scenarios' `send` and `split`), and on the funder's funding transfer (its coins after a run are the sweeps, received and unmined). The funder's client never passes it otherwise. The scoped form (0.18.0, #63), `allowPending: {"received": ["txid:vout"]}` / `--allow-pending received --coin txid:vout`, offers only the named received coins; scenario 23 drives it on a third wallet.
- **Wallet logs**: each test wallet's `serve` log goes to `serve.log` in its temp directory; a failed run keeps both directories (keys and logs) and names them.
- **Ports**: the test wallets serve on 3370 (A), 3371 (B), 3372 (scenario 23's C) and 3374 (the browser gate scenes' D, 26 to 30); `WALLET_A_PORT`, `WALLET_B_PORT`, `WALLET_C_PORT`, `WALLET_D_PORT` move them. Every call the harness makes sends `Origin: http://e2e-test`, and every wallet it starts lists its originator, `e2e-test`, in its `ALLOWED_ORIGINS` (#411); the mainnet funder's `.env` must list it too. Never a port `~/bsv/prod-test-wallets/REGISTRY.md` reserves (3323, 3330 to 3344): on 2026-10-23 the harness's old default 3323 was the registry's `recipient` seat, whose daemon took the run's requests and had its balance swept to the funder. `startWallet` refuses a port that already answers and checks the server's identity against the directory's key before anything is funded.
- **SwiftBar**: Blue "E2E" icon in menu bar (`~/bsv-wallet-cli-runner/e2e-funder.30s.sh`)

**Setup (first time only):**
```bash
mkdir -p e2e-funder
cd e2e-funder && ../target/release/bsv-wallet init
# Fund the funder wallet's address, then:
../target/release/bsv-wallet split --count 5
```

**Before each run:**
```bash
cd e2e-funder && ../target/release/bsv-wallet daemon --port 3320 &
```

### Scenario Coverage (37 scenarios)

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
| 36 | A refused payment's hold (hermetic alone) | A third wallet C (:3372) with a coin the stub mines for it: the stub's broadcaster refuses C's payment (`POST /_stub/reject`) and both voting chain indexes answer 404. `reconcile-broadcasts --execute` opens the hold: `balance` names the held line, `actions --held` lists it, a `createAction` over the offered sum is the 402 naming the held sum; `cleanup-abandoned --execute` leaves it held; `release-held` without `--execute` writes nothing; with it, refused `not_answered`, exit non-zero, naming WhatsOnChain and Bitails (behind the wall the toolbox's own explorers cannot answer, toolbox #98): the hold, the payment and its coin stand, and `GET /health` names the one open hold before and after. Then a payment handed to C that no broadcaster takes: the reference's client (`@bsv/sdk` 2.1.4's `HTTPWalletJSON`, pinned in `tests/e2e/package.json`) throws its review-actions error with `sending`, twice | 0 sats |
| 37 | A payer's two calls | The reference's client (`@bsv/sdk` 2.1.4's `HTTPWalletJSON`): A prepares a payment with `noSend`, then a `createAction` carrying only `sendWith` sends exactly it (`sendWithResults` alone, `unproven`, no action added), at once and after a delayed ask (`sending`); then every byte member door by door: an array of numbers in each answer, hex text in a request 400 (#147) | fees only |

### Dependencies

Scenario 24 requires the `sqlite3` CLI on `PATH`; its absence fails the scenario. See [the hermetic busy-store coverage](docs/E2E-HERMETIC.md#busy-store-coverage) for the WAL read limit and timing.

Scenario 20 (UI) requires Playwright. Its Chromium lives in one folder per host, resolved in order: a non-empty `PLAYWRIGHT_BROWSERS_PATH` (the Studio Mac exports `/Volumes/Lanes/targets/bsv-wallet-cli-playwright`); else the standing checkout's `.cca/pw-browsers` (the parent of `git rev-parse --git-common-dir`, so every worktree on a host shares it; on the box `~/bsv/bsv-wallet-cli/.cca/pw-browsers`); else, without git, the worktree's own `tests/e2e/.browsers`. The run's check line names the folder, why and Node. Install once per host with the harness's step, never by hand; it sets `PLAYWRIGHT_SKIP_BROWSER_GC=1`, so it never collects another program's builds. The proven Node majors in `tests/e2e/package.json` are `20 || 22 || 24`: the Studio Mac's gate uses 20.19.5, the box's install uses 22.23.3, and CI uses 24. The box defaults to 26.9.0, under which Playwright 1.58.2's zip extractor never finishes after "extracting archive" (#366). The step refuses a Node outside the range before checking the local binary or downloading; running under 26 remains allowed. Select a proven Node with `nvm use 22` (or an installed `node@22` on `PATH`). Change the range only with a Playwright bump whose extractor is re-tested on each host:
```bash
nvm use 22
(cd tests/e2e && npm ci)
node tests/e2e/install-browsers.js
```

### Budget

Net cost per run: ~3,000 sats (fees). Hard fail if net cost exceeds 5,000 sats.

## Decisions

- **Axum over JSON-RPC**: The MetaNet Client uses REST-style POST endpoints, not JSON-RPC. Matching its URL structure (`/createAction`, `/getPublicKey`, etc.) ensures wire compatibility.
- **SQLite via sqlx**: Single-file database for portability. No external database process needed.
- **Port 3322**: Default HTTP server port. Override with `--port`.
- **crates.io deps**: `bsv-wallet-toolbox-rs` and `bsv-rs` are published on crates.io. No sibling directories needed — `cargo build` works from a fresh clone.
- **BEEF → AtomicBEEF conversion**: WoC returns standard BEEF (`0x0100beef`), but `internalizeAction` requires AtomicBEEF (`0x01010101`). Conversion prepends the AtomicBEEF header + reversed txid before the standard BEEF payload.
- **createAction signing modes**: `sign_and_process: true` + `noSend: false` = signed and broadcast (default). `noSend: true` = signed but not broadcast. `sign_and_process: false` = unsigned template for deferred signing via `signAction`. These are distinct flows — `noSend` is not a dry run.

At the beta.1 pin, `post_beef` defaults to `PromiseAll`: every named
broadcaster is asked and its word recorded. The explorer ladder above is the toolbox's `beta` branch;
GorillaPool is opt-in and the deprecated classic mode names its own endpoint. `E2E_RNG_SEED` is refused without the hermetic proxy wall; all
production wallet and storage options leave their seed unset.
