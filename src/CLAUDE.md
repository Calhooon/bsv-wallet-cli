# src/

> Binary entrypoint, CLI definitions, and shared wallet context — glue that connects CLI commands and the HTTP server to the wallet engine.

## Files

### `main.rs` (entrypoint)

Tokio async main. Parses CLI args with `clap`, loads the configuration (`Config::load`, which reads the `.env` whole first), initializes `tracing_subscriber`, then dispatches to the appropriate command module.

Four commands bypass `WalletContext` and receive raw CLI args instead:
- `init` — takes `&cli.db` and optional key hex (must work before `ROOT_KEY` exists)
- `daemon` — takes `&cli` (constructs its own context with the monitor)
- `services` — takes `&cli` (only needs services config, not a full wallet)
- `ui` — takes `&cli.db` and `ui_port` (database inspector, no wallet operations)

All other commands (10 of 14) follow the pattern:
```rust
let ctx = context::WalletContext::load(&cli).await?;
commands::foo::run(&ctx, ...).await?;
```

### `cli.rs` (argument definitions)

Clap `Parser` + `Subcommand` definitions. All global flags are `#[arg(global = true)]`.

**Global flags:**

| Flag | Type | Default | Purpose |
|------|------|---------|---------|
| `--testnet` | bool | false | Use `Chain::Test` instead of `Chain::Main` |
| `--db` | String | `"wallet.db"` | SQLite database path |
| `--port` | u16 | 3322 | HTTP server port (only used by `serve` and `daemon`) |
| `--json` | bool | false | Output JSON instead of tables (stored in `WalletContext.json_output`) |
| `-v, --verbose` | bool | false | Override tracing to `debug` for all crates |

**14 subcommands:**

| Command | Args | Context | Description |
|---------|------|---------|-------------|
| `init` | `--key <hex>` (optional) | `&cli.db` | Generate or import root key, create wallet database |
| `identity` | — | WalletContext | Show public key and address |
| `balance` | — | WalletContext | Show spendable balance |
| `address` | — | WalletContext | Show BRC-29 funding address |
| `send` | `<address> <satoshis>` | WalletContext | Send BSV to a P2PKH address |
| `fund` | `<beef_hex> --vout N` | WalletContext | Internalize a BEEF transaction (receive funds) |
| `outputs` | `--basket <name> --tag <tag>` | WalletContext | List unspent outputs with optional filters |
| `actions` | `--label <label>`, `--prepared` | WalletContext | List transaction history with optional filter; prepared, unsent actions marked with what they hold; `--prepared` lists them alone (#673) |
| `abort-action` | `<txid\|reference>` | WalletContext | Abort the one action named, through the served door's guard and the wallet's `abortAction` (#673) |
| `daemon` | — | `&cli` | Run monitor (13 background tasks) + HTTP server |
| `serve` | — | WalletContext | Run HTTP server only (no monitor, dev mode) |
| `split` | `--count N` (default 3) | WalletContext | Split UTXOs into multiple outputs for concurrency |
| `services` | — | `&cli` | Show blockchain service status |
| `ui` | `--ui-port N` (default 9321) | `&cli.db` | Open database inspector UI in browser |
| `compact` | — | WalletContext | Compact stored BEEF blobs to reduce proof sizes |

### `context.rs` (shared wallet state)

`WalletContext` is the shared state object loaded by most commands. It owns the full wallet stack.

**Fields:**

| Field | Type | Source |
|-------|------|--------|
| `wallet` | `Wallet<StorageSqlx, Services>` | Constructed from `ROOT_KEY` + `--db` + services |
| `identity_key` | `String` | Hex-encoded public key derived from `root_key` |
| `root_key` | `PrivateKey` | Parsed from `ROOT_KEY` env var |
| `chain` | `Chain` | `Chain::Test` if `--testnet`, else `Chain::Main` |
| `json_output` | `bool` | From `--json` flag |
| `config` | `Arc<Config>` | The configuration `main` read once at start (`config.rs`) |

**`WalletContext::load(&config, json)` sequence:**

1. Take `ROOT_KEY` from the configuration (fails with clear error if missing)
2. Parse `PrivateKey` from hex, derive `identity_key` (public key hex)
3. Determine `chain` from `--testnet` flag
4. Open SQLite storage at the `--db` path (`open_store`); a file that holds more than one wallet is not opened, in `store::shared`'s words, and one that holds another key's wallet is refused before anything is written to it (`store::shared::require_wallet_of`, which `init`, `tick` and `daemon`'s `store::open_shared` ask too, `ui` and `repair-chain` when a root key is configured, and `serve-fleet` of every tenant before it opens any to serve: `store::shared::judge`)
5. Run `make_available()` (SQLite migrations)
6. Configure services from the configuration's `ServicesSettings` (`services_env::services_options`), with `CHAINTRACKS_URL`
7. `WalletContext::on_store`: refuse the store when its settings' `chain` is not `chain`'s word (`store::require_chain`, by name, naming `--testnet`), then build the `Wallet` on `chain` (the toolbox's constructor that takes one), so `getNetwork` answers the chain the door judges by (#639)

### `config.rs` (the configuration, #80)

`Config::load(&Flags)` runs once in `main`, before any command: the `.env` file is read whole and its variables put in the environment, all of them or none (`config/env_file.rs`, `EnvFile`, dotenvy the parser; a file that cannot be read whole is refused by its path and the line number, never its text; a directory above the working directory that cannot be searched ends the search, said at warn once the log is up, `env_file_not_looked_for_above`; `bsv-wallet-relay` calls the same `load_env_file`, and `serve-fleet` reads each seat's once with `EnvFile::variables_at`, which answers the reading the process started on when the seat's file is that file, taking its `ROOT_KEY` and naming at warn, `fleet_seat_setting_not_taken`, each line for a setting that is the process's alone), a variable the program reads that is not valid UTF-8 is refused by name (`Raw`), the environment is read once as a snapshot (the crate's one read of the environment; the arch rule A7 refuses any other), parsed into its group (`services`, `host`, `reconcile`, `verify`, `server`, `daemon`, `wallet`), and a malformed number, address or URL is a `ConfigError` naming the variable and its shape; every refusal is returned together (`Refused`, with the configuration at the refused settings' defaults), so `config` prints the table with the refused rows marked and exits 1, `init` runs (it opens no `.env`: `Config::load_without_env_file`), and every other command refuses at start naming them all. Keys and tokens are `Secret`s (`<set>` in `Debug` and `Display`). `bsv-wallet config` prints `Config::knobs()` (value and source: env, flag, default); `daemon` and `serve` log `Config::log_line()` at start. The server builds `GateOptions` from it once (`make_router`); nothing on the request path reads the environment. `RelaySettings::load()` is `bsv-wallet-relay`'s.

**Environment variables consumed (read by `config.rs`):**
- `ROOT_KEY` (required) — hex-encoded private key
- `CHAINTRACKS_URL` (required): the header service for proof validation; unset or empty is an error, there is no default (`ServicesSettings::header_service`, `services_env::chaintracks_url_for`, P0-1c: no explorer in the proof path); `off` = no header service: every proof is refused (nothing marked proven) and `tick` / `reproof --execute` exit non-zero; the wallet's own spends of its proven coins still reach allocation (the latest era), an incoming or caller-supplied BEEF with proofs is refused for want of headers, and discovery answers no overlay certificate (toolbox 0.14.0-beta.5, #372); and no payment is accepted (the toolbox's door holds every `internalizeAction` with no header source, #509), so `fund`, `receive`, `sync`, `split` and `gift-claim` refuse by name before any network act (`WalletContext::require_chain_tracker_to_receive`, `services_env::NoChainTracker`), as does a `send` to the wallet's own address before anything is built, and the tracker pass of `serve` and `daemon` holds unannounced a claim the wallet could not record (`tracker_host::CLAIM_HELD_WITHOUT_A_TRACKER`) and keeps, unhanded, the record of a mined claim it owes the wallet (`tracker_host::RECORD_HELD_WITHOUT_A_TRACKER`, #638)
- `BREAK_GLASS_EXPLORER_HEADERS` (break-glass, off by default) — `1`/`true`/`yes` lets the toolbox ask WhatsOnChain, then Bitails, for headers when the header service gives no answer, each call logged at warn
- `WOC_API_KEY`, `BITAILS_API_KEY` (optional) — explorer keys passed to `ServicesOptions` (`WOC_API_KEY` also to the CLI's own WhatsOnChain rung in `explorers.rs`)
- `BANANABLOCKS_BASE` — BananaBlocks API base: unset = the chain's default, empty = off (`services_env::ExplorerSettings`, the toolbox's `ServicesOptions::bananablocks_base`)
- `WOC_BASE`, `BITAILS_BASE`, `ARC_GORILLAPOOL_URL` — the bases of the CLI's own WhatsOnChain and Bitails rungs and of the GorillaPool ARC the broadcast verifier asks, never a broadcaster (`services_env::ExplorerBases`; #74, #300, the hermetic e2e run points them at its stub): unset = the chain's default; `ARC_GORILLAPOOL_URL` empty leaves GorillaPool out. The toolbox's own WhatsOnChain and Bitails providers take no base yet
- `ARC_MODE` (or the older `ARCADE` when it is unset) — the broadcaster mode, `ServicesSettings::arc_mode` (`ArcMode`): Arcade by default (#300); `classic` is deprecated, the hermetic stub's until #299; any other value is refused at start by name. `ARC_URL` moves the broadcaster (no testnet Arcade default: refused where services are built). `TAAL_API_KEY` / `MAIN_TAAL_API_KEY` are classic mode only, deprecated
- `REFUSED_PAYMENT_COINS`: what a refused payment's coins do, `HostSettings::refused_payment_coins` (`RefusedPaymentCoins`, `src/config/refused_coins.rs`): `hold` by default (`DEFAULT_REFUSED_PAYMENT_COINS`, the owner's word of 2026-11-28) or `release`, any case, trimmed; any other value is refused at start by name. Under `hold` the definitive absence of a payment no broadcaster took opens a hold at `reconcile-broadcasts --execute`, `cleanup-abandoned --execute` and the daemon's ticker instead of a retire, and its inputs stay spent by it until its proof or a competitor's checked proof at `SPEND_DEPTH` ends the hold (`refusal_hold.rs`); those three honour an open hold under either value, and so do the spend gate (an input of an open hold is never offered), `abortAction` and `abort-action` (409), the 402 (it names the held sum), `GET /tx/{txid}` (`held`) and `GET /health` (`refusalHolds`), which read the record and not the setting. The served `createAction`'s follow-up reads the setting: a post some broadcaster did not answer, found absent, is held by the road `createAction` under `hold` and answered `broadcast.held`, and retired at once only when every broadcaster refused it (#746). The upgrade pass (`refusal_hold::upgrade_pass`) runs once a store under `hold` at `serve`, `daemon`, `cleanup-abandoned --execute` and `reconcile-broadcasts --execute`. `bsv-wallet release-held <txid> | --all [--execute]` ends a hold by the operator's act: without `--execute` it prints the hold and what releasing it means and writes nothing; with it, a proof present closes the hold and frees nothing, a request reading `sending`, a broadcaster's take since the hold or anything short of the definitive absence asked again at that moment refuses (`no_hold`, `sending`, `taken`, `post_unanswered` while a broadcaster that received the payment has not answered and no offer made `TRACKER_AGE_SECS` after that post went unanswered too (a live payment with no readable post on record: since its hold opened; never for one already failed), `seen`, `not_absent`, `below_depth` while the checked proof of a transaction that beat the payment, or beat one whose open hold keeps a coin of it, is short of `SPEND_DEPTH`, and `not_answered` while a status source does not answer or no ask for that proof was answered; the hold and every coin as they were), and otherwise the payment is retired as `release` would have retired it and its coins come back on the retire's rules (an `upgrade` row is closed for the locked-input re-check); it cannot be undone. After the retire, and after the claim of its request for a payment already `failed`, the command reads the payment again and ends the hold only when its transaction reads `failed` and its request `invalid` (or it has none), refusing `sending` otherwise. The close step, at every served pass and with `BROADCAST_RECONCILE=0` at the pass's interval alone, opens again any hold the operator ended, however long ago, whose payment is alive again (its transaction not `failed`, or its request neither `invalid` nor `doubleSpend`), logging `refusal_hold_reopened_after_release` at error. `actions` marks a held payment and totals the holds, `actions --held` lists them, `balance` prints `held by M refused payment(s): S satoshis` after its sum (`--json`: `heldByRefusedPayments`; a beaten payment's on their own line and key, `heldByBeatenPayments`) and leaves the held sats out of `satoshis`, and `serve` and `daemon` warn `refusal_holds_open` at start; each appears only when a hold is open. A hold of road `beaten` (a payment another mined transaction beat after this version first opened the store; the first open by a writer marks the ones beaten before it, which are left as they are) lists every coin the payment and all built on it spent and ends by the close step once the competitor's checked proof, kept on the payment's tracker row, is `SPEND_DEPTH` deep; a replaced block opens it again; after 16 asks that found no proof it stays open under `hold` and ends under `release` (`src/competitor_depth.rs`, `src/store/refusal_hold/beaten.rs`). `send`, `split`, `drain` and `gift-send` run one round of that step before their gate. A hold of road `upgrade` (a payment already failed before the hold setting) is left open by the close step without asking the tracker: it ends by `release-held`, or by its own proof if the library's unfail finds one; once its payment is recorded beaten (`doubleSpend`) it is judged by its competitor as any other road's. `listOutputs` is a wire answer and is unchanged: an output of an open hold may be listed there and is never offered. Not yet: the stable line's pick

### `lib.rs` (test support)

Single line: `pub mod server;`. Exists solely so integration tests can import the server module — Rust test binaries can only import from `lib.rs`, not `main.rs`.

## Decisions

- **`WalletContext` as the shared state object**: Every command except `init`, `daemon`, `services`, and `ui` loads a `WalletContext`, which owns the `Wallet<StorageSqlx, Services>` instance. This avoids re-initializing storage/services in each command module.
- **`init` receives `&cli.db` not a full context**: `init` must work before `ROOT_KEY` exists (it creates it), so it can't go through `WalletContext::load`. It takes only the database path and an optional key to import.
- **`lib.rs` only re-exports `server`**: The binary's main logic lives in `main.rs`. `lib.rs` exists solely so integration tests can import the server module (Rust test binaries can't import from a `main.rs`).
- **Tracing defaults**: Without `RUST_LOG`, tracing filters to `bsv_wallet=info,tower_http=info`. The `--verbose` flag overrides to `debug` for all crates. The `.env` is read before any other setting.
- **Chain selection via `--testnet` flag**: Defaults to mainnet. The flag propagates through `WalletContext.chain` to the store's `chain` setting (which `init` writes once), the `Wallet`'s chain and `Services` construction: one chain word per wallet (#639). On a `--testnet` wallet `getNetwork` answers `testnet` and the door judges a received payment under testnet's heights (Genesis 1,344,302); a store whose `chain` setting names the other chain is refused at open (`serve`, `daemon`, `serve-fleet`, `tick` and every command with a context). `ServicesOptions::mainnet()` vs `ServicesOptions::testnet()` selects the appropriate blockchain endpoints.
- **Chaintracks integration at context level**: `CHAINTRACKS_URL` is applied via `ServicesOptions.with_chaintracks_url()` during context construction and is the only header source the chain tracker asks (no explorer unless `BREAK_GLASS_EXPLORER_HEADERS` is on).

## Gotchas

- **`ROOT_KEY` must be set before any command except `init`, `daemon`, `services`, and `ui`**: `WalletContext::load` returns an error with a clear message if it's missing. After `init`, the key is printed to stdout for the user to export — it's not persisted in the database.
- **`StorageSqlx::make_available()`**: Must be called after `open()` and before any wallet operations. It runs SQLite migrations. Forgetting it causes "no such table" errors.
- **`--db` default is `wallet.db` (relative path)**: The database file lands in the current working directory. When running as a daemon/service, ensure the working directory is consistent or pass an absolute path.
- **`--port` is global but only used by `serve` and `daemon`**: Clap defines it globally for simplicity, but other commands ignore it. Similarly `--json` is global but only checked by commands that produce tabular output.
- **`daemon` vs `serve` context construction**: `serve` uses `WalletContext::load()` and passes the context to the server. `daemon` constructs its own context internally because it also needs to set up the monitor's 13 background tasks (proof checking, BEEF compaction, etc.) which require different initialization.
- **`identity_key` is derived, not stored**: It's computed from `root_key.public_key().to_hex()` at load time. There's no separate identity key configuration.

## Related

- [commands/](commands/) — One file per CLI subcommand (14 files + mod.rs)
- [server/](server/) — Axum HTTP server, handlers, and MetaNet Client translation types
- [../CLAUDE.md](../CLAUDE.md) — Root project docs with full architecture and conventions
