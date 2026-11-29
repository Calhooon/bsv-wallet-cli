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
    browser_gate.rs: with no AUTH_TOKEN, a web page answered only from a host ALLOWED_ORIGINS lists; the host rule
    handlers.rs    — All 28 endpoint handlers, each translating MetaNet JSON ↔ SDK types
    types.rs       — MetaNet Client JSON request/response structs (the translation layer)
```

**Dependency chain**: `bsv-wallet-cli` → `bsv-wallet-toolbox-rs` (wallet engine, SQLite storage, signing, broadcasting) → `bsv-rs` (WalletInterface trait, crypto primitives). Both are published on crates.io.

## Conventions

- **MetaNet Client wire compatibility** is the top constraint. The HTTP server must produce identical JSON to the MetaNet Client so existing tools (x402 skill, BRC-31 auth) work without modification.
- **Translation layer** (`server/types.rs`): MetaNet Client uses different JSON shapes than the Rust SDK. Key differences:
  - `protocolID`: mixed array `[2, "name"]` vs SDK's `Protocol { security_level, protocol_name }`
  - `counterparty`: hex string vs `Counterparty::Other(PublicKey)`
  - Binary data (`tx`, `signature`): JSON number arrays `[0,1,2,...]` vs hex strings
  - Field names: MetaNet Client uses `protocolID` / `keyID` (capital D). Use `#[serde(alias = "protocolID")]` since `rename_all = "camelCase"` produces lowercase `d`.
- **The browser gate (0.18.13, GHSA-v9v8-f47p-46f8)**: with no `AUTH_TOKEN`, a call a browser marks as leaving its page (a preflight; any `Sec-Fetch-Site` line but `same-origin` or `none`, every line read) from an `Origin` whose host `ALLOWED_ORIGINS` does not list is 403 `ORIGIN_NOT_ALLOWED` before its body is read; on a loopback bind a request addressed to a DNS name other than `localhost` or a listed host (a `*.localhost` name only when listed; every `Host` line and the request line's authority judged, a `Host` line that is not text refused) is 403 `HOST_NOT_ALLOWED`; an origin not listed gets no `access-control-*` header. A program (no mark) is answered as before. `/arc-callback` is outside both refusals. With `AUTH_TOKEN` set the gate does nothing. The inspector (`ui`) takes the host rule with no list.
- **SpendingLock**: A FIFO mutex serializes `createAction` calls. With limited UTXOs, concurrent spending races on SQLite's write lock. Non-spending endpoints (crypto, queries) run fully concurrent.
- **Daemon vs Serve**: `daemon` = Monitor (background sync tasks) + HTTP server. `serve` = HTTP server only (dev mode, no background sync).
- **The explorer ladder (0.17.0, #50; the owner's word of 2026-10-22)**: each chain scanner has its own rate limits, so when one fails we go to the next. Every chain question that leaves the wallet asks WhatsOnChain, BananaBlocks and Bitails as each other's fallbacks: the toolbox's ladders (=0.13.7: `get_raw_tx`, `get_merkle_path`, `get_utxo_status`, `get_status_for_txids`, `is_utxo`; `is_utxo_with_spender` for the spend probe (0.18.2, #196: one ladder pass per outpoint, four explorer requests in the bound-spender witness with or without the header service, plus a proof and header when needed; without the header service this is four rather than 0.13.0's two. Bytes alone name the bound spender unconfirmed; an unreadable or unbound name is `(Unknown, None)`, never unspent, toolbox #96); `get_utxo_leads` for `sync`'s discovery, where one explorer's list is a lead and each lead is verified before it is received) and the CLI's own rungs in `src/explorers.rs` (`receive`'s couriers: WoC `/beef`, then BananaBlocks `/hex` with the services' checked proof, then `get_beef`) and `broadcast_verify`'s chain indexes (WoC, Bitails, BananaBlocks). A fault (a 429, a timeout, a 5xx, a malformed body, bytes that do not hash to the txid) is "could not look": it moves to the next rung at once and is never "unspent" or "absent". A negative needs a second provider's clean answer (BananaBlocks' 404 is a gap, never a vote). No rung sleeps on a 429: the rung is skipped without a request until its Retry-After passes (the toolbox's `RateGate`). Every explorer call logs `explorer_call` at info with `provider`, `call`, `status`, `ms`. The spend gate and the tracker read the wallet's own proof records, never an explorer. The broadcaster is not an explorer rung: postBeef's ladder in Arcade mode is ArcadeV2, TaalArcBeef (the toolbox's, unauthenticated, until toolbox #317), Bitails, WhatsOnChain, all four in that order (#300); GorillaPool's ARC is never a rung.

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
node tests/e2e/run.js                   # all 23 scenarios
node tests/e2e/run.js --scenario 16     # single scenario
node tests/e2e/run.js --dry-run         # setup only, no scenarios
node tests/e2e/run.js --skip-woc        # skip WoC verification (faster)
```

Environment variables: `ROOT_KEY` (required, set by `bsv-wallet init`), `SPEND_DEPTH` (default 1, the floor), `SPEND_OWN_CHANGE` (default 1; 0 holds our own unmined change), `CHAINTRACKS_URL` (required: your header service, or `off`; no default), `BREAK_GLASS_EXPLORER_HEADERS` (break-glass, off by default), `WOC_API_KEY` and `BITAILS_API_KEY` (optional explorer keys), `BANANABLOCKS_BASE` (unset = the chain's default, empty = off), `ARC_MODE` (unset or blank = `arcade`, the default by the owner's word of 2026-10-27; `classic` deprecated, "arc is just deprecated, arcade is the standard", the hermetic stub's until #299, never a default or a failover; any other value refused by name; `ARCADE=1`/`0` the older switch), `ARC_URL` (the Arcade endpoint, blank = the mainnet default; a `--testnet` wallet in Arcade mode without it is refused by name; or classic ARC's URL), `TAAL_API_KEY` and `MAIN_TAAL_API_KEY` (deprecated: classic mode only, logged as unused in Arcade mode), `AUTH_TOKEN` (optional, bearer auth; set, it is the only guard, and a caller that sends it gets the cross-origin headers from any origin), `ALLOWED_ORIGINS` (with no `AUTH_TOKEN`: the hosts whose web pages are answered, comma-separated, a host with an optional port and no scheme, each its hostname's grant; unset lists none; a bad entry refuses the start; on this line it governs a browser's calls alone, `src/server/browser_gate.rs`), `RUST_LOG` for tracing. Note: port is set via `--port` CLI flag, not an environment variable.

## E2E Testing

The E2E test suite (`tests/e2e/`) is a Node.js harness that spawns fresh wallets and runs 23 scenarios covering the HTTP API, CLI commands, MCP server, and database inspector UI.

### E2E Funder Wallet

A dedicated funder wallet on port 3320 provides initial funds and receives sweep-back after each run.

- **Location**: `e2e-funder/` directory (gitignored — contains wallet.db and .env)
- **Port**: 3320 (configurable via `FUNDER_PORT` env var)
- **Default funding**: 100,000 sats per run (configurable via `FUND_AMOUNT` env var; scenario 22 needs 50,000 in wallet A at its start and the scenarios before it move about 40,000 out of A). The run refuses at start when the funder holds less than the funding plus 1,000.
- **The spend gate's word**: a test wallet's coins are received payments not yet mined, which the gate holds from a plain spend (R1 (d), 0.15.0). The harness names `allowPending: received` on every spend a test wallet makes (the HTTP client's default; `--allow-pending received` on the CLI scenarios' `send` and `split`), and on the funder's funding transfer (its coins after a run are the sweeps, received and unmined). The funder's client never passes it otherwise. The scoped form (0.18.0, #63), `allowPending: {"received": ["txid:vout"]}` / `--allow-pending received --coin txid:vout`, offers only the named received coins; scenario 23 drives it on a third wallet. From 0.18.8 the gate passes the toolbox's `underReceivedRule` label (bsv-wallet-toolbox-rs 0.13.5's received-coin rule) on each action it admits under the word, so the harness sends nothing more.
- **Wallet logs**: each test wallet's `serve` log goes to `serve.log` in its temp directory; a failed run keeps both directories (keys and logs) and names them.
- **Ports**: the test wallets serve on 3370 (A), 3371 (B) and 3372 (scenario 23's C); `WALLET_A_PORT`, `WALLET_B_PORT`, `WALLET_C_PORT` move them. Never a port `~/bsv/prod-test-wallets/REGISTRY.md` reserves (3323, 3330 to 3344): on 2026-10-23 the harness's old default 3323 was the registry's `recipient` seat, whose daemon took the run's requests and had its balance swept to the funder. `startWallet` refuses a port that already answers and checks the server's identity against the directory's key before anything is funded.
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

### Scenario Coverage (23 scenarios)

| # | Name | Tests | Cost |
|---|------|-------|------|
| 01-15 | HTTP API scenarios | All 28 endpoints, crypto, certs, baskets, concurrency | ~3K sats |
| 16 | CLI parity | identity, balance, outputs, actions match HTTP | 0 sats |
| 17 | CLI split + spend | Split UTXOs, spend from split output | fees only |
| 18 | CLI compact | BEEF compaction, balance unchanged | 0 sats |
| 19 | CLI services | Chain/height via services command | 0 sats |
| 20 | UI (Playwright) | Database inspector UI renders, API + browser | 0 sats |
| 21 | MCP server parity | The 34 MCP tools vs HTTP API: 29 wallet tools and the five host-route tools (which `mcp/src/tests.rs` drives against a stub) | 0 sats |
| 22 | Rapid internalize + spend | 10 cycles A→B, B internalizes and returns; no phantom UTXOs (needs 50,000 in A at its start) | fees only |
| 23 | Scoped allowPending | A third wallet C (:3372) with two received unproven coins from A: `allowPending: {received: [P1]}` offers P1 only (402 over it, P2 held "not named"; 2,000 within it on P1 alone), naming a spent or foreign coin is 400, the plain word returns the rest to A (#63) | fees only |

### Dependencies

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
