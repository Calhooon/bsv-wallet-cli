# Contributing to bsv-wallet-cli

Contributions are welcome. This guide covers the setup, constraints, and process.

## Dev Environment

**Prerequisites:** the current stable Rust toolchain (CI builds on stable), SQLite3.

```bash
git clone https://github.com/Calhooon/bsv-wallet-cli.git
cd bsv-wallet-cli
cargo build
```

Cargo fetches every dependency (`bsv-wallet-toolbox-rs`, `bsv-rs`, `bsv-tracker`): no sibling checkout is needed. On a Mac whose default SDK is macOS 27, if linking fails with a "tapi error", set `SDKROOT` to the MacOSX26.5 SDK: it is the host's fault, not the repository's.

To run the wallet locally, initialize and start the daemon:

```bash
bsv-wallet init          # generates ROOT_KEY, creates wallet.db
bsv-wallet daemon        # starts HTTP server on port 3322
```

Settings: `ROOT_KEY` (required, set by `init`), `CHAINTRACKS_URL` (required: your header service, or `off`), `ALLOWED_ORIGINS` (the hosts whose calls the server answers, for example `localhost`), `AUTH_TOKEN` (optional bearer auth), `RUST_LOG` (tracing filter). The port is the `--port` flag (default 3322), not a variable. `bsv-wallet config` prints every setting; [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), section 7, describes them.

## Running Tests

```bash
# Every test of the workspace: no running server, no funded wallet, no network
cargo test --workspace --locked

# The served endpoints alone
cargo test --test integration
```

The integration tests spin up an in-process Axum server per test and exercise all 28 endpoints against it. No test may move satoshis or reach a real service: CI runs them behind a closed proxy, and a test that builds an HTTP client calls `seal_network()` first (`src/test_support/seal.rs`; a test under `tests/` mounts that file by `#[path]`), so it is sealed on your machine too.

The end-to-end harness drives the release binary through 39 scenarios against a local stub: see [tests/e2e/README.md](tests/e2e/README.md).

A few integration tests run against a daemon with a funded wallet. They skip themselves unless `WALLET_URL` is set, and they spend real satoshis:

```bash
bsv-wallet daemon &
WALLET_URL=http://localhost:3322 cargo test --test integration e2e_ -- --test-threads=1
```

## Code Style

Standard `rustfmt`, no custom configuration. Run `cargo fmt` before committing.

## The Wire-Compatibility Constraint

This is the single most important design constraint in the project.

The HTTP server must produce **identical JSON** to the MetaNet Client. Existing tools (x402 payments, BRC-31 auth, browser extensions) connect to `localhost:3322` expecting MetaNet Client responses. If the JSON shape changes, those tools break silently.

This means you cannot change HTTP response shapes, field names, or serialization formats without verifying compatibility against the MetaNet Client wire format.

## The Translation Layer

The MetaNet Client and the Rust SDK use different JSON representations. `src/server/types.rs` bridges the gap. Key differences:

- **`protocolID`**: MetaNet sends `[2, "name"]` (mixed array). SDK uses `Protocol { security_level, protocol_name }`.
- **`counterparty`**: Hex string over the wire, `Counterparty::Other(PublicKey)` in SDK.
- **Binary fields** (`tx`, `signature`, `data`): JSON number arrays `[0,1,2,...]` over the wire, not hex strings.
- **Field casing**: MetaNet uses `protocolID` / `keyID` (capital D). Serde's `rename_all = "camelCase"` produces lowercase `d`, so every affected field needs `#[serde(rename = "protocolID", alias = "protocolId")]`.

If you add or modify an endpoint handler, check that the request deserialization and response serialization match the MetaNet Client format exactly. The recorded answers are `tests/wire/`: a change to a served answer changes its fixture in the same pull request ([docs/WIRE.md](docs/WIRE.md) says how).

## PR Process

1. Fork the repo and create a feature branch off `beta`.
2. Make your changes. Keep commits focused.
3. Run what CI runs: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`.
4. A change in what the wallet does adds one file to `changelog.d/` ([its README](changelog.d/README.md) says how). Tests only, docs only or CI wiring carry the label `no-changelog` instead.
5. Open a PR against `beta` with a clear description of what changed and why. One concern a pull request: a refactor never carries a change in behaviour.

A pull request lands through `beta`'s merge queue once five checks are green: `Build (ubuntu-latest)`, `Test`, `e2e-hermetic`, `lint` and `main-in-beta`. One whose every changed path is prose runs them as reports, in seconds (`.github/ci/docs_only.sh` says what counts as prose). `main` is the stable line and takes only picks from `beta` ([RELEASING.md](RELEASING.md)).

Until 0.19.0 is cut, nothing new lands on `beta` unless it fixes a loss of money, a leaked secret or a corrupted store. A security defect is never a public issue: report it through the repository's private security advisories.

## Finding Work

Check the [issue tracker](https://github.com/Calhooon/bsv-wallet-cli/issues). What comes after 0.19.0 is its `hardening` milestone.

## Project Structure

```
src/
  main.rs        -- CLI entrypoint, clap subcommand dispatch
  context.rs     -- WalletContext: ROOT_KEY, SQLite, services
  cli.rs         -- Clap argument definitions
  commands/      -- One file per CLI command
  server/
    mod.rs       -- Axum router, middleware, SpendingLock
    handlers.rs  -- 28 endpoint handlers (MetaNet JSON <-> SDK translation)
    types.rs     -- MetaNet Client JSON request/response structs
```

## License

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE).
