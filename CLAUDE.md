# bsv-wallet-cli: what it is and who it is for

bsv-wallet-cli is one Rust binary that is both a command-line BSV wallet and an HTTP server implementing all 28 BRC-100 wallet endpoints, wire-compatible with the MetaNet Client. It is for people and programs that keep and spend BSV on their own machine, and it wins when no coin is ever lost or offered wrongly, a spend feels instant, and an existing BRC-100 client works against it unchanged.

## The checks decide
- A change lands when `beta`'s five required checks are green: `Build (ubuntu-latest)`, `Test`, `e2e-hermetic`, `lint` and `main-in-beta`.
## The wire must match the MetaNet Client
- Its JSON exactly: `protocolID` and `keyID` with a capital D, bytes as arrays of numbers.
## A change to a served answer changes its fixture in the same pull request
- The fixtures are `tests/wire/`; `docs/WIRE.md` says how to change one.
- A changed consumer fixture (`tests/wire_consumers/`): tell that consumer before the release (`docs/DEPENDENTS.md`).
## One lock for spends, and write transactions only through `write_tx`
- `createAction` and `relinquishOutput` take the one `SpendingLock`; the other endpoints run side by side.
- `write_tx` (or `WriteOne::write_on`) is the wallet library's; never the store's raw writer.
## `noSend` is not a dry run
- It signs a real transaction and holds its coins; only the broadcast is left out.
- An explorer that fails is "could not look": never "unspent", never "absent".
- "Absent" needs a second provider's clean answer.
- The spend gate and the tracker never ask an explorer.
## No satoshis and no real services from a test, and the ports that are not yours
- CI seals `Test` behind a closed proxy; a builder's machine does not: a test that builds a client calls `seal_network()` first (`src/test_support/seal.rs`; a test under `tests/` mounts that file by `#[path]`).
- Not yours: ports 3320 to 3322, 3396, and every seat in `~/bsv/prod-test-wallets/REGISTRY.md`.
- A failed mainnet e2e run keeps wallet folders with keys and coins: recover, then delete.
- Never a test that leaves megabytes unread on many connections of a shared Mac: sixteen are safe, a thousand froze the machine's network buffers on 2026-12-26.
## No secret or key in a file, a log or a message
- Read a key where it lives; never copy it anywhere.
## A pull request is one concern, small, and stops at three rounds
- Past 1,500 lines that are not fixtures, or three fix rounds, it stops: it is split, or its rule moves down a layer. A split never lands a second copy of a rule in slices.
- A fix round patches the review's listed fixes alone; what it meets beside them is another pull request.
- What ends a payment or frees a coin is the wallet library's rule, in the crate that owns the store. This wallet names the services, feeds what it hears, starts the passes, maps its doors one to one onto library calls and shows what the library recorded; it never guards the library with a rule of its own.
- Money, key and stored-data code is read twice, the second read on another model. A read's fix is money lost, a secret leaked, stored data corrupted or funds stuck for good; anything else is a note.
- A brief is two pages. A required check runs under ten minutes; an exhaustive table runs before a release.
## A security defect is never an issue
- It is a private advisory, public only with its release.
## Changes start on `beta`; `main` takes picks
- Until 0.19.0 is cut (the owner, 2026-12-26): nothing new lands on `beta` unless it loses money, leaks a secret or corrupts a store.
- `main` takes a `beta` commit by `git cherry-pick -x` (`RELEASING.md`).
- `main` never pins a prerelease of our own crates.
- A pin move on `main` that changes an answer gets an issue against `beta` the same day.
- One push and one pull request a lane, and no comment on an issue or pull request unless the captain asks.
## One changelog fragment a behaviour
- One file in `changelog.d/` (its `README.md` says how), never a line in `CHANGELOG.md`.
## Build, run, test
```bash
cargo build --release              # target/release/bsv-wallet
bsv-wallet daemon                  # the wallet and its server, port 3322
cargo test --workspace --locked    # every test
E2E_HERMETIC=1 NODE_USE_ENV_PROXY=1 node tests/e2e/run.js   # 38 scenarios on a local stub
```
## Where the rest is
- `src/`: `commands/` (one file a command), `server/` (the 28 endpoints), `spend_gate.rs` (what may be spent), `tracker_host.rs` (each transaction's state), `config.rs` (every setting).
- `bsv-wallet config` prints every setting; `bsv-wallet --help` every command.
- `docs/ARCHITECTURE.md`: a spend, a received payment and a repair pass through the code; the settings, the chain feed, the explorer ladder, a refused payment's hold, the chain word.
- `docs/DEPENDENTS.md`, `docs/BRC-100-EXTENSIONS.md`, `docs/GATE-VECTORS.md`: who consumes the wire, where it differs from BRC-100, the spend gate's vectors.
- `tests/e2e/README.md`, `docs/E2E-HERMETIC.md`: the scenarios, the funder, the ports, the browser; the stub and its wall.
- `RELEASING.md`: a release's steps; `docs/DIFFERENTIAL.md`, `docs/BENCHES.md`: its two measurements.
- `docs/NORTH-STAR.md`: why. `HANDOFF.md`: the state today. `docs/HANDOFF-LOG.md`: history. `CONTRIBUTING.md`: a contributor's start.
