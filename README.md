# bsv-wallet-cli

[![CI](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/ci.yml)
[![bench](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/bench.yml/badge.svg)](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/bench.yml)
[![differential](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/differential.yml/badge.svg)](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/differential.yml)
[![nightly](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/nightly.yml/badge.svg)](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/nightly.yml)

A self-hosted BSV command-line wallet and BRC-100 HTTP server, with SQLite
storage, signing, broadcasting and transaction tracking. The release of record
is the newest `vX.Y.Z` tag on `main`, and crates.io carries the same version;
its `Cargo.toml` pins **bsv-wallet-toolbox-rs**, **bsv-rs** and **bsv-tracker**
by exact version, and the repository's Releases page holds a Release per
tag. **0.18.1 was never published**. This beta branch takes
**bsv-rs** from the registry (required as `0.12.0`, locked at 0.12.0; Rust 1.89 or later) and **bsv-wallet-toolbox-rs** and
**bsv-tracker** from their `beta` branches;
[Cargo.lock](Cargo.lock) and [fuzz/Cargo.lock](fuzz/Cargo.lock) carry the exact
commits. No release is cut while a lock names a git source.

The move to these lines changes what an operator sees in four ways: `respend`
is refused ([below](#respend-is-refused)); a store this version has opened is
not given back to 0.18; the first start after the upgrade takes longer, once;
and a BEEF that carries a transaction by its txid alone is refused by name.

The beta.10 pin moves the three onto bsv-rs's security prerelease, the fix of
[GHSA-j4w5-4g84-q3f4](https://github.com/Calhooon/bsv-rs/security/advisories/GHSA-j4w5-4g84-q3f4)
(the key-value store's selector reads re-check the entries a lookup host
returns); this CLI compiles that module in and calls none of its reads, and
no served byte moves.

The beta.9 pin moves the three onto bsv-rs's security prerelease, the fix of
[GHSA-33fm-jcm5-4m3m](https://github.com/Calhooon/bsv-rs/security/advisories/GHSA-33fm-jcm5-4m3m)
(a second, heap, bound on BEEF linking), and stores each tracker hint in the
tracker's own form ([#612](https://github.com/Calhooon/bsv-wallet-cli/issues/612)):
a stored hint the tracker cannot read holds its row as stored, never replayed
or rewritten, and the tracker pass names it among its faults.

The [beta.8 pin](https://github.com/Calhooon/bsv-wallet-cli/issues/565) uses the
published beta.8 packages and maps ordinary refusals by their reference class
([#330](https://github.com/Calhooon/bsv-wallet-cli/issues/330)) and the
toolbox's typed faults by their family
([#342](https://github.com/Calhooon/bsv-wallet-cli/issues/342)); certificate
discovery answers the certifiers `TRUST_SETTINGS` trusts
([#331](https://github.com/Calhooon/bsv-wallet-cli/issues/331)), the chain's
default certifiers when it is unset. Certificate JSON
uses `type`, hex signatures and base64 keyrings. Run
`bsv-wallet certificates --reverify` once after upgrading to check every
stored certificate's signature without changing any; it reports the checked
and failed counts and exits non-zero when any fails
([#430](https://github.com/Calhooon/bsv-wallet-cli/issues/430)). It reads the
certificates the wallet lists (not the relinquished ones). Each failing
certificate's type, serial number and certifier appear on stderr in a warn
line; naming them in the answer itself waits on toolbox
[#585](https://github.com/Calhooon/bsv-wallet-toolbox-rs/issues/585). At toolbox 0.14.0-beta.5 a
certificate whose subject or certifier key is not a compressed key (`02` or
`03` and 64 hex digits) fails the reverify, an uncompressed `04` key
included (the package's CHANGELOG Fixed, bsv-rs #498). Certificates issued through the
toolbox before its corrected field-encryption scheme must be re-issued;
this pin does not migrate their old keyrings.

## Install and inspect

Install the registry release into an explicit tool directory:

```sh
cargo install bsv-wallet-cli --locked --root ./wallet-tools
./wallet-tools/bin/bsv-wallet --help
./wallet-tools/bin/bsv-wallet abort-action --help
```

The package includes `bsv-wallet` and the callback receiver `bsv-wallet-relay`.
The MCP companion is a separate workspace member in [mcp](mcp), not a binary
installed by the command above. [Cargo.toml](Cargo.toml) describes the workspace.

## The MCP companion

`bsv-wallet-mcp` (0.3.0, on rmcp 3.5) speaks MCP over stdio and calls the
wallet's HTTP server: the 28 wallet endpoints, `wallet_balance`, and five tools
over the host's own routes, one per route, no route added: `chain_feed_status`
(`GET /chain-feed`), `tx_word` (`GET /tx/{txid}`), and on the callback relay
`health` (`GET /health`), `pull` (`GET /pull`) and `register`
(`POST /register`, with the relay's admin bearer). Each tool's description
says what its word rests on: headers and a proof, or a hint. Three more call
the owner's routes on the wallet (#414): `list_origins` (`GET /origins`, the
per-origin grant rows and the pending requests), `answer_origin`
(`POST /origins/answer`: `pendingId`, `answer` `grant`, `once` or `deny`,
`expiry`, `amount`) and `revoke_origin` (`POST /origins/revoke`:
`originator`, and `kind` and `key` for one power, `kind` alone for every row
of a kind, neither for every row). They send no `Origin` header (the owner's routes
refuse any call carrying one, and answer only a loopback `Host`, so
`WALLET_URL` names the wallet on loopback) and carry `WALLET_AUTH_TOKEN` as
the bearer when the wallet has an `AUTH_TOKEN`.

It is a workspace member, so build it from the workspace root:

```sh
cargo build --release -p bsv-wallet-mcp
```

The binary lands in the workspace's `target/release/bsv-wallet-mcp` (or under
`$CARGO_TARGET_DIR/release`), not under `mcp/`. A client config, with the
paths and URLs your own:

```json
{
  "mcpServers": {
    "bsv-wallet": {
      "command": "/path/to/bsv-wallet-cli/target/release/bsv-wallet-mcp",
      "env": {
        "WALLET_URL": "http://localhost:3322",
        "WALLET_ORIGIN": "http://localhost",
        "WALLET_AUTH_TOKEN": "<the wallet's AUTH_TOKEN, only when it has one>",
        "RELAY_URL": "http://localhost:3390",
        "RELAY_ADMIN_TOKEN": "<the relay's admin token, only for register>"
      }
    }
  }
}
```

`WALLET_AUTH_TOKEN`, `RELAY_URL` and `RELAY_ADMIN_TOKEN` are optional; without `RELAY_URL` the
three relay tools answer that no relay is named and ask nothing.

The variables are read once at start. `bsv-wallet-mcp --config` prints each
with its value and its source (`env` or `default`), and exits:

| Variable | Default | |
|---|---|---|
| `WALLET_URL` | `http://localhost:3322` | the wallet's HTTP server; an http or https URL |
| `WALLET_ORIGIN` | `http://localhost` | the `Origin` header every request but the owner's three carries; not blank; the wallet's `ALLOWED_ORIGINS` must list its originator (`localhost` for the default, #411) |
| `WALLET_AUTH_TOKEN` | none | the wallet's bearer (its `AUTH_TOKEN`), sent on the three owner's tools alone; printed `<set>` (or `empty`, which is no bearer); one no caller could ever send is refused at start by name, as the wallet refuses it |
| `RELAY_URL` | none | the callback relay; unset or empty is no relay |
| `RELAY_ADMIN_TOKEN` | none | the relay's admin bearer, printed `<set>` (or `empty`) |
| `RUST_LOG` | `error` | the log filter, to stderr; `bsv_wallet_mcp=info` is always added |

A URL's userinfo and query print as `<set>`. A malformed value is refused at
start, by name, every one together; `--config` still prints, marks the
refused rows and exits 1.

## Use and configuration

The CLI offers initialization, address and balance reads, transaction creation,
internalization, outputs/actions queries, the prepared actions' listing and abort
(`actions --prepared`, `abort-action`), the store's chain word's repair
(`repair-chain`) and time-locked gifts. `daemon` runs
the monitor with the HTTP server; `serve` runs the server without the monitor,
and its own pass beside it ([The tracker pass](#the-tracker-pass)). Initialization
creates wallet state, while sends and gift actions can spend funds. Use the
command help for arguments before operating a wallet.

The server implements the wallet interface and serializes spending operations.
`serve`, `daemon` and `serve-fleet` refuse a non-loopback bind without
`AUTH_TOKEN`, unless the operator explicitly supplies `--allow-no-token`.
Under `AUTH_TOKEN` a browser client passes the CORS preflight, which carries
no credentials, and sends its bearer on the request (#138).

The browser gate (#411, step (b) of the owner's word of 2026-11-01): every
served call but `POST /arc-callback` carries an `Origin`, and only the
originators `ALLOWED_ORIGINS` names are answered, as the MetaNet Client asks an
`Origin` of every call. The originator a door judges is derived from the
`Origin` as the reference derives it: the host, lowercased, with its port only
when the header names one, never the scheme (`https://App.Example:8443` is
`app.example:8443`, `http://localhost` is `localhost`). The legacy `Originator`
header never stands in for a missing `Origin`, and an `Originator` header or a
body's `originator` naming another originator is refused.

| variable | effect |
|---|---|
| `ALLOWED_ORIGINS` | the originators the served doors and the inspector answer, comma-separated, in the reference's form (`localhost`, `127.0.0.1`, `app.example:8443`): a host with an optional port, without a scheme, lowercased at read, as the reference's `prepareOriginator` reads one (ts-stack `edf6e03` `WalletPermissionsManager.ts:5750-5795`). An entry is the hostname's grant, every port and scheme of the host one entry, as the reference scopes a grant (`:5702-5729`; its lookup tries the originator as named, then its hostname, then another port's grant, `:5786-5794`). An entry carrying a scheme (`http://localhost`), a path, credentials, a query or a fragment, or a name that is not a hostname or IP address (`*`), is refused at start naming the rule, never stripped to its host. Unset or blank answers no origin (the stricter default, by the owner's word of 2026-11-02). Each admitted call is logged at info with its origin, its originator and the entry that admitted it |
| `AUTH_TOKEN` | the bearer for the owner's non-browser callers, checked ahead of the gate; it never stands in for an origin: a bearer caller still sends an `Origin` whose originator the list names, and is judged by it. Unset is no token; a value no caller could ever send is refused at start by name: one that is empty, whitespace only, ends with whitespace, or holds a control character (a tab aside) or a character outside ASCII. It is never read as no token and never trimmed; whitespace before or inside a token is part of it (#800) |

A call without an `Origin` is the client's 400 `{"code": "VALIDATION_ERROR",
"message": "Origin header is required"}`; an origin the list does not name is
the client's denial, 400 `{"code": "ERR_PERMISSION_DENIED", "message": "The
user has denied the request for permission."}`, with no CORS header, so a page
cannot read it; its preflight is refused the same way. A caller of the served
wallet sends the header as the x402 skill does:
`curl -H 'Origin: http://localhost' -H 'Content-Type: application/json' -d '{}' http://127.0.0.1:3322/getVersion`,
with `ALLOWED_ORIGINS=localhost` in the wallet's `.env` (the header keeps the
browser's form, with its scheme; the list names its originator). The inspector
(`bsv-wallet ui`) answers its own origin and those whose originator is listed, a `GET` without
an `Origin` (its page's reads), and a loopback `Host` only. See
[docs/WIRE.md](docs/WIRE.md#the-browser-gate-411).

The per-origin grant rows (#414) are kept in the wallet's store and listed
and answered from the command line; the served doors still admit by
`ALLOWED_ORIGINS` until the design's switch
([docs/design/origin-grants.md](docs/design/origin-grants.md), section (4)).
Each row is one power of one of the reference's four kinds, `protocol`,
`basket`, `certificate` and `spending`, named by its key, the canonical text
`origins` prints (`[false,2,"todo list","self"]`, `["todo items"]`; `[]` for
spending):

| command | does |
|---|---|
| `origins [--all] [--json]` | lists every grant row and the open pending requests (`--all` adds the answered ones); `--json` prints `{"grants", "pending"}`, times in unix seconds |
| `origin-grant <originator> --kind protocol\|basket\|certificate\|spending [--key KEY] [--amount SATS] [--expires SECONDS\|never]` | grants an originator (a host with an optional port, no scheme) one power directly; `--key` is required but for spending, and a key that is not its canonical text (or names an admin-reserved name, or level 0) is refused naming the rule and the canonical form; `--amount` is required for spending; prints the row written |
| `origin-grant <#pending-id> [--amount SATS] [--expires SECONDS\|never] [--once]` | answers a pending request with a grant of the power it asks; `--amount` is required for spending unless `--once`; prints the rows written |
| `origin-deny <#pending-id>` | denies a pending request and prints it |
| `origin-revoke <originator> [--kind KIND [--key KEY]]` | stamps the originator's live rows revoked (one power's with `--kind` and `--key`, a kind's with `--kind`, else every row) and prints each; exits 1 naming the originator and the power when it holds none |

The inspector (`bsv-wallet ui`) shows the same rows at `/origins`: each open
pending request (originator with its port, kind, the power it asks with the
page's reason, call, amount, seen at, renewal) with Grant, Grant once (a
spending request) and Deny, and each grant row (originator, kind, key, a
spending row's ceiling) with Revoke of that one power. Its API is `GET /api/origins` and `POST /api/origins/answer`
and `POST /api/origins/revoke`, in the owner's door's bodies and the JSON
`origins --json` prints. The two writes admit only the inspector's own page
(`Origin` `http://` and the `Host` it was asked by), never an origin
`ALLOWED_ORIGINS` lists or a grant admits: a granted page must not write a
grant. Every read the inspector makes, the SQL console's `/api/query` among
them, is on a pool opened read-only (`SQLITE_OPEN_READONLY`), so the database
refuses a write whatever the SQL's text (#440); the console's
`SELECT`/`WITH`/`PRAGMA`/`EXPLAIN` prefix check is a courtesy message, not the
guard.

`CHAINTRACKS_URL` selects the header service. Broadcaster callbacks and status
feeds are hints until their evidence is checked. `CHAINTRACKS_URL=off` runs
with no header service: nothing is marked proven (every merkle proof is
refused); the wallet's own spends of its proven coins still reach allocation
and are judged at the latest era; an incoming or caller-supplied BEEF with
proofs (`internalizeAction`, a `createAction` whose `inputBEEF` brings an
unproven transaction) needs headers and is refused with the toolbox's text,
`the merkle proofs of a BEEF the wallet did not sign need headers, and no
header service is configured`; and discovery answers no overlay certificate,
the local and configured records still answering (toolbox 0.14.0-beta.5:
#506, #509, #511, #502; #372).

`POST /arc-callback` receives ARC/Arcade status and proof deliveries behind
the callback token. A store busy by type answers 503 `STORE_BUSY` with
`Retry-After: 1`, so the sender can retry the payload (#226). Other invalid
payloads keep 400 `BAD_PAYLOAD` and their existing messages; a valid status
for an unknown transaction still answers 200 `StatusIgnored`.
The `RELAY_URL` poller keeps its acknowledgement cursor below an item that
meets a typed store busy, waits one extra `RELAY_POLL_SECS` tick and reads it
and the later items again; successful ingests, refused proofs and malformed
payloads still advance the cursor (#248).

Configuration and defaults
are defined in [src/config.rs](src/config.rs): every variable is read once at
start, and a malformed number, address or URL is refused there, naming the
variable; every refused variable is named at once, `init` runs regardless,
and `bsv-wallet config` prints the table with the refused rows marked and
exits 1. `RELAY_POLL_SECS` (the daemon's poll of `RELAY_URL`, default 10)
is at least 1 second: 0 is refused at start, naming it.
`bsv-wallet config` prints every setting with its effective value
and its source (env, flag, default), keys and tokens as `<set>` (`empty` when
set to nothing), a URL's userinfo and query as `<set>`, and `BANANABLOCKS_BASE`
as the base in effect (the chain's default when unset); `--json` gives the same
as an array of `{name, value, source}`, `value` `null` for no value (`-`,
`unset`, `off`, `empty` in the table), `true` or `false` for a switch, a string
otherwise (`CHAINTRACKS_URL=off` is a value, the header service set off, the
offline setting above: the string `off`; unset or blank it is `null`); `daemon` and `serve` log the same list as one line at start. [GIFT.md](GIFT.md) documents gift flows and limits.

A wallet never starts with less than it was given (#800). Settings may stand
in a `.env` file, one `NAME=value` a line, in the directory the command runs in
(else the nearest above it); a variable already in the environment keeps its
value there. The file is read whole before any of it is taken:

- Write a value that holds a space, `"`, `$`, `#` or JSON in single quotes, and
  one that holds `'` in double quotes (`"John's"`, with `\$` for a `$`):
  `NOTE='the shop wallet'`, `TRUST_SETTINGS='{"trustLevel":2, ...}'`. A note is a
  line that starts with `#`.
- A file that exists and cannot be read whole (a line that cannot be parsed, a
  quote left open, a file that cannot be opened) stops every command, naming the
  file and the line's number, never the line's text, and no setting is taken
  from it. `bsv-wallet config` shows it as its first row, refused, and exits 1;
  `init` alone runs: it writes the file and opens none, and neither do
  `--help` and `--version`. No file at all is no fault.
- The file's lines end in LF or CRLF. A carriage return with no line feed after
  it is refused by its line: save the file with one of those endings. A value
  meant to span lines is written on one line, `\n` for each line's end, inside
  double quotes.
- A working directory below one that is closed to the wallet is looked in
  from where the wallet stands; when no `.env` is there and the directories
  above cannot be searched, the wallet starts on its environment and says in a
  warning (`env_file_not_looked_for_above`) that it could not look above. A
  working directory the wallet itself cannot search stops the start.
- A `.env` served as a named pipe is read, once, as the file it stands for:
  the start waits until the pipe is written and says so on stderr first
  (`<path> is a named pipe: the start waits until it is written`). A
  directory or a device of that name (a link to `/dev/null`) is no file, and
  the nearest `.env` above it is the one read.
- `bsv-wallet-relay` reads its `.env` by the same rule, and `serve-fleet` each
  seat's: one seat's file that cannot be read whole stops the fleet before any
  seat starts.
- What a seat's `.env` gives its seat in a fleet is its `ROOT_KEY`. Every other
  setting is the fleet process's own, one value for every seat. A seat's line
  for one of `ARC_MODE`, `ARCADE`, `ARC_URL`, `PUBLIC_CALLBACK_URL`,
  `CALLBACK_TOKEN`, `CHAINTRACKS_URL`, `BREAK_GLASS_EXPLORER_HEADERS`,
  `TAAL_API_KEY`, `MAIN_TAAL_API_KEY`, `AUTH_TOKEN`, `BIND_ADDR`, `RELAY_URL`
  and `RECEIVED_TAKE` that differs from the process's value refuses the fleet; a line for any other
  setting (`SPEND_DEPTH`, `ALLOWED_ORIGINS`, `TLS_CERT_PATH`) is not taken, and
  the start names the file and the setting in a warning
  (`fleet_seat_setting_not_taken`).
- A variable the wallet, the relay or `bsv-wallet-mcp` reads whose value is not
  valid UTF-8 is refused by name.

`TRUST_SETTINGS` (#331) is discovery's trust section: the reference's trust
settings JSON, `{"trustLevel": 2, "trustedCertifiers": [{"name", "description",
"identityKey", "trust", "iconUrl"}]}`, single-quoted in a `.env` (`init` writes
the line commented). Unset, discovery trusts the chain's default certifiers.
The toolbox's settings manager validates it once at start (trust level 1 to
2560, a certifier's trust 1 to 10, a name of 1 to 100 bytes, a description of
1 to 500, a compressed 66-hex key, at most 256 certifiers, absolute
credential-free http(s) URLs) and its refusal is the knob's, in its words. The
served `certifierInfo` is the wallet's transform of an entry, as the reference
builds it: a missing `iconUrl` is served as `https://bsvblockchain.org/favicon.ico`,
a description is cut at 50 bytes and trimmed, and one under 5 bytes is served
as `Trusted certifier`; an entry whose description is 5 to 50 bytes and names
its icon is served as configured. `bsv-wallet config` shows the row as
`<n> trusted certifier(s), trust level <l>`. Discovery's overlay leg verifies
each overlay output's chain evidence with the wallet's chain tracker at
toolbox 0.14.0-beta.5 (toolbox #502), so with `CHAINTRACKS_URL=off` it
answers no overlay certificate.

The explorers ([src/config.rs](src/config.rs) reads them, [src/services_env.rs](src/services_env.rs) applies them; 0.17.0):

| variable | effect |
|---|---|
| `WOC_API_KEY` | WhatsOnChain key, sent as `woc-api-key` and `Authorization: Bearer`; optional |
| `BITAILS_API_KEY` | Bitails key; optional |
| `BANANABLOCKS_BASE` | BananaBlocks API base: unset is the chain's default (`https://bananablocks.com/api/v1`, `https://test.bananablocks.com/api/v1`), empty turns the rung off, a URL moves it; BananaBlocks takes no key and paces itself at 60 requests a minute |
| `WOC_BASE` | the base of the CLI's own WhatsOnChain rungs: unset or blank is the chain's default (`https://api.whatsonchain.com/v1/bsv/main`, `.../test`), a URL moves it (the hermetic e2e run points it at its stub); the toolbox's own WhatsOnChain provider takes no base |
| `BITAILS_BASE` | the base of the CLI's own Bitails rung: unset or blank is the chain's default (`https://api.bitails.io`, `https://test-api.bitails.io`), a URL moves it; the toolbox's own Bitails provider takes no base |
| `ARC_GORILLAPOOL_URL` | the GorillaPool ARC's base, a third-party store the broadcast verifier asks and never a broadcaster (#300): unset is the toolbox's default (none on either chain at beta.2), empty or blank leaves GorillaPool out, a URL moves it |

A set value of `BANANABLOCKS_BASE`, `WOC_BASE`, `BITAILS_BASE` or
`ARC_GORILLAPOOL_URL` that is not blank and not an `http` or `https` URL is
refused at start, naming the variable.

The broadcaster ([src/config.rs](src/config.rs) reads it,
[src/services_env.rs](src/services_env.rs) applies it; #300, the owner's word
of 2026-10-27: "arc is old af... we use arcade now for everyting"):

| variable | effect |
|---|---|
| `ARC_MODE` | `arcade` by default (unset, blank, or `arcade` in any case): Arcade V2, EF-only submits, its SSE status stream and push proofs. A blank value is unset, so a blank `ARC_MODE=` line in a `.env` is Arcade (or `ARCADE` decides). `classic` (any case) is the toolbox's classic ARC ladder and is deprecated ("arc is just deprecated, arcade is the standard", the owner's wording of 2026-10-27): kept for the hermetic stub until #299, never a default or a failover. Any other value is refused at start, naming the variable; `bsv-wallet config` prints the mode in effect, `arcade (default)` or `classic`, with its source |
| `ARCADE` | the older switch, read when `ARC_MODE` is unset: `1`, `true` or `yes` is Arcade, `0`, `false` or `no` is classic, any other value refused at start by name |
| `ARC_URL` | in Arcade mode the Arcade endpoint (default the toolbox's `ARCADE_V2_MAINNET`; blank is unset). There is no testnet Arcade default: a `--testnet` wallet in Arcade mode without `ARC_URL` is refused by name where its services are built ("no testnet Arcade default; set ARC_URL (or ARC_MODE=classic, deprecated)"), never pointed at mainnet Arcade, and its broadcast verifier asks nothing. In classic mode the ARC URL (default the CLI's explicit TAAL endpoint: `https://arc.taal.com` on mainnet, `https://arc-test.taal.com` on testnet) |
| `TAAL_API_KEY`, `MAIN_TAAL_API_KEY` | deprecated: classic mode only (`Authorization: Bearer <key>`, raw `Authorization: <key>`); in Arcade mode a set key is unused and logged once at warn (no classic ARC provider runs in Arcade mode) |

The postBeef providers in Arcade mode, as the code builds them, are three, in
this order: ArcadeV2, Bitails, WhatsOnChain; toolbox 0.14.0-beta.5 posts to every one in
parallel and keeps each answer (its default `PromiseAll`). GorillaPool's ARC
is never one of them, in either mode (the keeper's reading: a rung of no gate
and no courier); BananaBlocks keeps its explorer rung, which is not ARC.
Classic mode (deprecated) is TaalArcBeef (TAAL's ARC, or `ARC_URL`), Bitails,
WhatsOnChain. At start the services build logs the providers once at info:
marker `post_beef_ladder`, `mode`, `broadcaster`, `providers`.

## The callback relay (`bsv-wallet-relay`)

`bsv-wallet-relay` is one public receiver of ARC/Arcade callbacks for many
wallets: a broadcaster posts a wallet's callbacks to `POST /arc-callback`
under the wallet's callback token, and the wallet's daemon drains its own
queue outbound (`RELAY_URL`, `GET /pull`). A wallet configures nothing at the
relay: its token is registered by its first pull. The doors and their answers
are in [src/relay.rs](src/relay.rs).

Both doors that register a token (`GET /pull` at a token's first pull, and
`POST /register` under `RELAY_ADMIN_TOKEN`) take one of 16 to 128 printable
ASCII characters without a space; another is 400 `WEAK_TOKEN`. A token
already registered keeps working whatever its shape. A wallet's generated
token is 32 hex characters. A configured `CALLBACK_TOKEN` a relay would not
register runs, and a wallet with a `RELAY_URL` or a `PUBLIC_CALLBACK_URL`
says so at warn at its start; a relay that holds it already keeps serving it.
While a relay refuses the daemon's pulls, the daemon says so at warn
(`relay_pull_refused`, with the status and the relay's code, never the token),
when it begins and then once an hour until a pull is answered. A `RELAY_ADMIN_TOKEN` under 16 characters is
refused at the relay's start.

The relay's settings are read once at its start, a malformed one is refused
naming it, and its start line shows each:

| Variable | Default | What it sets, and what happens at it |
|----------|---------|------|
| `RELAY_DB` | `relay.db` | the queue's SQLite file |
| `RELAY_PORT`, `BIND_ADDR` | `3390`, `0.0.0.0` | where it listens (front it with TLS or a tunnel) |
| `RELAY_ADMIN_TOKEN` | none | the bearer of `POST /register`, at least 16 characters; unset, the door is 404 `REGISTER_DISABLED` |
| `RELAY_REQUIRE_REGISTER` | off | `1` or `true`: no token is registered by a pull; one not registered is 401 `UNKNOWN_TOKEN` |
| `RELAY_MAX_TOKENS` | 1,000 | the tokens the relay holds, however each was registered. At it, a new token's first pull takes the place of the token that asked least recently, when that one's queue is empty and it has not asked for more than 24 hours as far as this run of the relay knows (a restart starts the count again); its wallet, back later, registers again by its next pull. With no such token the pull is 503 `REGISTRATION_FULL` and the relay's log says so at warn, once and then once an hour while pulls are still refused. Registered tokens are served as before, and `POST /register` is never refused by it |
| `RELAY_TOKEN_MAX_ROWS` | 1,000 | the callbacks one token's queue holds; the next is 429 `QUEUE_FULL` before its body is read, nothing queued is dropped, and no other token's queue is touched |
| `RELAY_TOKEN_MAX_BYTES` | 4,194,304 | the bytes one token's queued callbacks hold together; a callback that would pass it is 429 `QUEUE_FULL` |
| `RELAY_ROW_MAX_AGE_SECS` | 604,800 (7 days) | a callback queued longer is deleted, at the relay's start and at its token's next pull or callback. A wallet away longer has its proofs by its own pass over its header service |
| `RELAY_MAX_CONNECTIONS` | 200 | the connections open at once; a caller past it is accepted and waits until one ends. A polling wallet keeps one open: raise it where more wallets than this connect. The process's open-file limit must exceed it by about 50; a service manager's default can be 256 |
| `RELAY_MAX_IN_FLIGHT` | 64 | the requests being judged or stored, or whose page is being read, at once; one past it waits for a place, inside its own time. A body still arriving holds none |
| `RELAY_HEAD_TIMEOUT_SECS` | 15 | a new connection, or one between two requests, sends a whole request head in this time, or is closed; a caller that stops taking its answer is closed this long after the last byte it took |
| `RELAY_REQUEST_TIMEOUT_SECS` | 30 | a request is answered in this time, its body's reading included, or it is 408 `TIMEOUT` |
| `RELAY_CONN_MAX_SECS` | 300 | a connection this old is closed after its request in flight |

Three things to plan for:

- After a restart no place can be taken for 24 hours, because the relay has
  not run long enough to know a token idle: a full table refuses every new
  token's first pull for that day (503 `REGISTRATION_FULL`). The tokens it
  holds are served as before.
- A token that loses its place has its callbacks refused (401
  `UNKNOWN_TOKEN`) until its wallet's next pull, which registers it again if
  there is room.
- One party can hold the connections for the length of their timers: nothing
  in the relay bounds one address's share. The cure is a per-address limit at
  whatever fronts the relay. `RELAY_REQUIRE_REGISTER=1` keeps the table of
  tokens to the ones the admin registers; it does not bound the connections.

The queue's file is bounded by these: the queued callbacks hold at most
`RELAY_MAX_TOKENS` times `RELAY_TOKEN_MAX_BYTES`, about 3.9 GiB at the
defaults, and each token the admin registers past `RELAY_MAX_TOKENS` adds one
`RELAY_TOKEN_MAX_BYTES` at most. A callback is stored as the bytes it was sent
in: 1,000,000 at most (413 `TOO_LARGE` past it, before the body is read when
its length is declared), nested 64 levels at most (400 past it). A page of
`GET /pull` holds 100 callbacks at most and, of those, the ones that fit in
1,048,576 bytes together (the first always); the wallet's next pull reads on
from there. The relay speaks HTTP/1, and a request's head is 16,384 bytes at
most: a proxy in front of it connects to it with HTTP/1.

## The chain-event feed

`daemon` reads the header service's chain-event feed
([src/chain_feed.rs](src/chain_feed.rs)); the source is `CHAINTRACKS_URL`
(required, no default; `off` has no feed, and no proof is checked, as above).
It reads the page endpoint alone, at the pace of the served pass (below): each
pass, before its tracker tick, asks `GET /events?since=<cursor>` from its
stored cursor (0 at birth), and asks again only while the page says `hasMore`,
at most 20 pages a pass and within half the pass's interval (30 seconds at the
default). Nothing reads the feed between passes, and the daemon holds no stream
and runs no timer of its own for it. With the pass off
(`BROADCAST_RECONCILE=0`) the feed is pulled at use, by the served
`createAction` alone: when its spend gate is about to read its coins'
creators and the last pull at use began an interval ago or more, it begins
one page read then. The `createAction` waits for that read 3 seconds at most
and then judges on what the wallet holds, writing nothing of the feed after
its wait (the read writes its own status when it ends); the read goes on outside it to its
end, within half the interval, and what it delivers lands for the next
`createAction`. One read is in flight at most, and a `createAction` that
finds one in flight does not wait on it. That is one read an interval while
the wallet spends, and none while it is idle. The reads run in a task of
their own beside the daemon's server, ended with it: a read that panics or
fails ends alone, logged at error once naming the tenant, its status
`reconnecting`; the server keeps answering, every other tenant of a
`serve-fleet --daemon` keeps running, and the next due `createAction` begins
a new read. `send`, `split`, `drain`
and `gift-send` hold no puller: with the pass off they judge on
what the daemon last pulled into the store.

What a daemon whose pass is off knows of a reorg, and when: nothing while it
is idle; at its next served `createAction`, one page, and then one page an
interval while it spends. A backlog, or a start at cursor 0 (a new store, or
one whose feed never ran), is caught up at that pace, one page at a time,
the state reading `replaying` until a page says `hasMore: false`. The served
pass (the default) reads up to 20 pages a pass and catches up sooner. Each item's `kind` is read
before anything else (an `unreadable` item stops the pull, below);
every other envelope goes
through the tracker's decoder and `Tracker::on_chain` with the new branch's
headers. A reorg names the transactions mined at or above its fork height, and
the tracker rechecks each by its stored proof's root against the active header
at its height (bsv-tracker 0.7.0, the stack's ruling (5) of 2026-10-20): the
same root, the word stands and nothing is fetched; a root that is gone, the
word is `stale` with the re-ask `reorg@<height>` (its own block's height), the only word the pass
asks a proof for; a height where the header service still answers a header
the reorg deactivated has no answer, so the word stands suspect with the
re-ask `recheck` until the next tip. A fork or a split marks them suspect and
moves no word; a tip or a resolved split rechecks the marked ones against the
headers; a freeze writes its outpoint to the frozen record,
`frozen_outpoints` (txid, vout, the envelope's cursor, when), which the spend
guard reads (never offered; nothing here clears a row, the charter's R6). The
cursor is stored after each delivery, in the same transaction as the tracker's
rows (`tracker_meta`, `feed_cursor`). An event the header service wrote since
the last pass has moved its rows before that pass's tick reads them. The
status object `GET /chain-feed` serves (`status`: its `state`, `cursor`,
`delivered`, `reconnects`, `updatedAt`) is rewritten after every delivery
(N = 1) and at the end of every pull, so `status.cursor` equals the top-level
`cursor` once the delivery's write lands. `state` is `following` once a pull
read to the journal's end, `replaying` until then, `reconnecting` after a pull
that could not look (`reconnects` counts the pulls that read again after one),
`paused` while the header service's refusal waits (below; `pausedUntil` is
when it ends), `stopped` after a stop, and `passOff` when
`BROADCAST_RECONCILE=0` turns the pass off and no served `createAction` has
pulled a page since the start. `pace` says what pulls the feed: `pass`, or `use` with the
pass off. Every pass, whatever its pull did, keeps a ring of the last tips it
saw and reads again by it the mined rows whose block was replaced.

An item the header service could not read (kind `unreadable`), a page or
envelope the decoder refuses, a cursor below the service's floor (410
`cursorExpired`), a cursor ahead of the journal (409 `cursorAhead`) or any
other refused request (another 4xx but 403, 408 and 429) stops the pull at its
cursor, with no skip; the status code decides, never the body's words. A 429
waits its `Retry-After` (whole seconds), never under one pass's interval and
never over an hour; a 429 without one, or a 403, waits an hour; then one
request, and the same answer starts the same pause again: one request a pause,
at most 24 a day at the hour, ending at a 200. The pause is the process's:
the tenants of one `serve-fleet --daemon` share it at one header service (two
services are two pauses), so while it stands no tenant asks, at its end one
request is made by whichever tenant is due, and its answer is every
tenant's; each tenant reads again from its own cursor. Only a 200, its page
read whole, ends the pause. Any other answer at its end (a 5xx, a 408, a
timeout, a body that cannot be read) keeps it at one request an interval,
by whichever tenant is due an interval later, until a 200; a 4xx that stops
a tenant until a restart stops that tenant alone. The pause's start is
logged at warn by the tenant that met it, its end at info by the tenant
whose 200 ended it, with the service and how long it stood; under
`serve-fleet` every line of the feed names its tenant's port (`tenant`).
Every tenant's `GET /chain-feed` says `paused` with the one `pausedUntil`,
in the future, while it stands; once it is over, a tenant whose own stored
status still reads `paused` is answered the state it held before the pause,
with no `pausedUntil`.
Two limits: a pause is held in memory, so a daemon restarted inside one asks
again at once (a daemon that restarts in a loop asks once a restart); and a
`Retry-After` given as an HTTP date is read as absent, so the pause is an
hour. The rows before the
stop on its page are delivered. The fault is in the daemon's log and status,
`GET /chain-feed` (`status.fault`: its kind, the cursor it stopped at, the
offending cursor, the text), with `frozenCount`, the outpoints in the frozen
record; later passes make no request until a restart, which resumes from the
stored cursor. A timeout (30 seconds for the whole request), a 408, a 5xx or a
store that did not take a delivery fails that pass's pull alone: the pass still
runs its tick, and the next pass reads again from the stored cursor. The
opening failure of a run warns, then one warning an hour while it lasts (24 a
day with the header service down; the other failing passes log at debug), and
the pull that reads again says how many failed. A pull that stops with more
to read (the page cap, or its time bound) says so in one line.

Load: one page request per pass (1,440 a day at the default interval), plus
one per further page while the journal says `hasMore`; with the pass off, at
most one an interval while the wallet spends, none while it is idle. Headers are read beyond
the feed only when an envelope names a tracked transaction. Nothing a caller
reads from the wallet changes with how the feed is read.

## The tracker pass

`serve`, `daemon` (and each tenant of `serve-fleet`, with or without
`--daemon`) run the same served pass
([src/broadcast_reconcile.rs](src/broadcast_reconcile.rs),
`run_served_pass`) every `BROADCAST_RECONCILE_INTERVAL_SECS` (default 60, at least 5;
`BROADCAST_RECONCILE=0` turns it off, and then the same loop runs the refusal
holds' close step alone at that interval, nothing else of the pass; where the
pass starts the wallet library's tasks, below, the interval runs from the end of
the last pass): the
tracker's pass, the refusal holds' close step and the spend guard's holds. With
no person asking the wallet ends no payment and frees no coin of its own:
[src/monitor_host.rs](src/monitor_host.rs) lists what is off, what still does
it (`bsv-wallet cleanup-abandoned`, `reconcile-broadcasts`, `tracker-tick`,
each run by a person) and what brings it back. A broadcaster's `rejected` row
in the broadcast memory is a hint, kept on record. A transaction
is retired only on the definitive absence (the broadcaster's own negative and
every voting chain index's clean 404), which the follow-up after a served
broadcast and `reconcile-broadcasts` read; a chain index that could not be
read completes no absence. Under `serve` it drains the wallet's Arcade SSE
stream before the pass; under `daemon` the monitor holds that stream and the pass drains
none. Its load: it reads the store and asks the header service for the tip and
the header at each height a stored path names (one read per height per pass).
Under `daemon`, which holds the feed, the pass reads no mined row again: the
recheck of a mined word is the tracker's own step on each chain event. Under
`serve`, which holds no feed, it keeps the last twelve tips and reads the mined
rows at or above a header that moved. Beyond that it asks only when a row is
due: a merkle path for a re-ask that is due (at most `TRACKER_MAX_ASKS`,
default 20, per pass, the words whose root moved ahead of the rest and at most
four of them, through the toolbox's couriers, below), the merkle path and the
bytes of a competitor a broadcaster named, a re-announce to the
broadcasters at a lock time, and the follow-up of a `stale` word (below).

A payment still `announced` or `seen` with no proof `TRACKER_AGE_SECS`
(default 600) after its last news is asked for again, and where no path that
checks comes it is posted once to each broadcaster, under `serve` and
`tracker-tick`. Under `daemon` and `serve-fleet --daemon` this step only asks:
the wallet library's monitor posts it again at its own pace. The next time is one
threshold later, then twice as long each time, up to 64 times it. An action
its user did not tell the wallet to send (`noSend`, or signed and not handed
over) is asked for and never posted. The post is on the wallet library's
record like its own, and an answer to it is a hint: it ends no payment.

A reorg is absorbed below the user (the stack's ruling 7 of 2026-10-20,
`docs/DECISIONS-2026-10-19.md` section 8c). Once per `stale` episode one
follow-up reads the transaction's status at the broadcasters (Arcade `GET /tx/{txid}`,
classic ARC `GET /v1/tx/{txid}`). A broadcaster that knows it ends the matter,
its word kept as a hint; when every broadcaster that answered does not know
it, the transaction is announced once (its stored BEEF: the transaction as
bytes, its parents with their paths), never a second time in the same episode;
a broadcaster's refusal of that announce is a hint on the row
(`<provider>|rejected`, or `<provider>|double_spend` with the competitors it
names), never a node's verdict, and the word stays `stale` with its re-ask; no
answer at all announces nothing. Load: one
status read and at most one announce per `stale` word, at most four words a
pass. Under `daemon` and `serve` the follow-up is the toolbox's (its reorg and
review tasks demote the proof and re-ask the courier once, toolbox 0.10.0
`reask_lost_proof`) and the pass marks the episode `monitor` and makes no read
of its own; under `tracker-tick`, and under `serve` with
`CHAINTRACKS_URL=off`, which run neither task, it is the pass's. A coin whose creator is `stale`, and the status of the action that
spent into it, are the toolbox's door: at toolbox 0.10.0 a proof whose root
moved is demoted, the action is `unproven` again and `actions` prints it as
"confirming", its inputs stay allocated to it, its change stays spendable as an
unproven creator's is, and nothing is released or failed.

Every creator of a coin we hold gets a row (the stack's wallet charter,
section 0: "About a transaction it believes only the tracker's word: each
action hosts one tracker state"). An action the wallet signs has its row from
its signing, `built` (the served `createAction` and `signAction`, `send`,
`drain`, `split`, `gift-send`; a `noSend` action and
a delayed one stay `built` until sent; #659), and an `unproven` or `sending`
transaction of the wallet with no row is adopted at `built` by the pass. A `completed` transaction with a stored proof
(`proven_tx_id` set; the toolbox's monitor proved it before the tracker did) that creates a coin
we hold and has no row is adopted by replaying its stored path against the
headers of the moment, as the spend guard replays it: the row's word is
`mined(h)` with that path as its evidence when the header at h carries the
root, else the row has no word and the pending re-ask `proofFailed`, run by the
next pass. A header the service could not give adopts nothing that pass; the
toolbox's rows are never written; at most 100 such creators per pass. A creator
the toolbox moves to `completed` while a live row exists keeps its row. The
same pass also hands the stored proof to an existing `rejected`, `conflicted`
or `abandoned` row with no path of its own. A root that checks revives its
stored word to `mined` with the proof's height and header hash; its hints,
chain events and node verdict remain its history. A failed proof leaves
the dead row untouched and names it in the report. An unanswered header
leaves it untouched for the next pass without a fault. Adoption and revival
share the 100-creator limit. So
`GET /tx/{txid}` answers for every coin the wallet holds.

### The wallet library's tasks under `serve`

The wallet library (`bsv-wallet-toolbox-rs`) stores a merkle proof up to the
height its proof gate stands at, and only its own header task raises the gate.
`serve` runs no library monitor, so its served pass starts four of the library's
tasks itself, one after the other
([src/served_tasks.rs](src/served_tasks.rs)); each tenant of `serve-fleet`
without `--daemon` does the same. A received coin's payment then reads
`completed` as under `daemon`. A plain spend waits for that where
`RECEIVED_TAKE` asks a proof; at the default it does not. The gate rises to a
height when two looks in a row, a minute or more apart, see one tip there: at the default interval one to two minutes after
the block, and on a new wallet about two minutes after the start (the first look
is the first pass's, one interval in, and the second the next one's). In the
hermetic run, a pass every five seconds, the proof is stored about 66 s after
the block.

- `serve` still does not start the library's send pass (the tracker's age act
  posts a waiting payment there), `fail_abandoned` (an action never signed or
  sent keeps its coins until `bsv-wallet tick` or a `daemon` ends it), or
  `unfail` and `review_status` (a payment wrongly read as failed waits for a
  `tick` or a `daemon`), or `purge` (old finished records are cleared by a
  `tick` or a `daemon`, never the last copy of a payment's signed bytes nor why
  one ended).
- `daemon` and `serve-fleet --daemon` start none of this: their monitor runs
  the same four. `tracker-tick` starts none either; `tick` is one run of the
  monitor.
- With `BROADCAST_RECONCILE=0` no pass runs, so neither do the tasks: no proof
  is stored and what waits for one goes on waiting. With `CHAINTRACKS_URL=off` no proof can be
  checked, and none is started.
- One caller at a time: the pass, `tick` and `tracker-tick` take an advisory
  lock on `<wallet>.db.tasks.lock` while they run. A second one skips its turn
  and says so (`served_tasks_turn_taken` in the log, `skipped: ...` from a
  command, exit 0); it never waits, and a spend never asks for the lock.
  `daemon` does not take it. A job that reads only the exit code cannot tell a
  skipped turn from a run: read the output, where a skipped turn alone has
  `skipped` (a key under `--json`), and run the command again.

What the tasks ask beside the pass, which hands them the tip it has just read:

| Task, and how often | The tip stood | The tip moved | A header left | What bounds it |
|---|---|---|---|---|
| Review of the stored proofs: at start, then ten minutes after the last ended | one header for each height that holds a stored proof, of the last twelve | the same: it does not look at the tip | the same, and for each proof whose block left one merkle path, one status read at the broadcasters and at most one post | twelve headers a review; four proofs mended a call, called again until none is left |
| Header task: each pass, at least a minute after its last look ended | nothing | one header | one header for each remembered tip, back to the last that still stands | the twelve tips it remembers |
| Reorg task: after each look | nothing | nothing | one header for each height that left, and for each proof on it what the review asks | four proofs a look, three tries a header |
| Proof pass: each pass | nothing, until a payment is due to be asked for again or two hours went by | one status ask for the unproven payments together, one merkle path for each that is mined | as when it moved | the store's unproven payments; two paths a second |

The headers come from the header service (`CHAINTRACKS_URL`); a status and a
merkle path from the broadcaster and the chain indexes behind it, through the
library. The review is a standing poll of the header service: up to twelve
header reads about every ten minutes for each running wallet, whether or not
the tip moved, as under `daemon`. It ends when the wallet library hosts the
tracker: a block that left is then an event of the chain feed, and only the
review at start remains. An unproven payment has two askers under `serve`, as
under `daemon`: this wallet's tracker pass (at most `TRACKER_MAX_ASKS` a pass,
each at its age) and the library's proof pass, each over the unproven payments
of that one store.

Measured on the hermetic stub with three received payments in one block and a
pass every five seconds: over a minute in which the tip stood, no request
beyond the pass's own; for one new block, one header; at a restart, one
header. The three proofs took nine headers by height and six by hash, nine
reads of a transaction and six merkle paths at a chain index: each payment's
path once for the library, and once for the tracker on the hint that followed.

## The spend guard on coin selection

Every coin the binary offers to `createAction` (the served `/createAction`,
`send`, `drain`, `split`, `gift-send`) passes the spend guard
([src/spend_gate.rs](src/spend_gate.rs)). The guard offers: it names the coins
it offers and the toolbox allocates from those only, in one call
(`Wallet::create_action_offering`, bsv-wallet-toolbox-rs 0.11.0). The toolbox
picks within the offer and locks within it inside its one `BEGIN IMMEDIATE`
transaction, so a coin outside the offer is never allocated, concurrent calls
included, and the guard writes nothing around the call. (Through 0.15.0 the
guard held every coin it did not offer by its `change` flag for the call and
restored it after, a write after the broadcast; a `daemon` or `serve` start
makes change again any coin a 0.15 process left held in `spend_gate_holds`.)
Three settings:

- `RECEIVED_TAKE` (default `node`): when a payment you received is counted and
  when it can be spent. It is the wallet library's setting and its table; this
  wallet passes the word on and adds no rule of its own (#746).

  | value | in the balance and the lists | spent by a plain action | spent by an action that says `allowPending: received` |
  |---|---|---|---|
  | `node` | once a node holds the payment | once a node holds it (*) | once a node holds it |
  | `nodeCounted` | once a node holds it | once it is mined and its proof checked | once a node holds it |
  | `checkedProof` | once it is mined and its proof checked | once it is mined and its proof checked | once a node holds it, a coin the action itself names; the wallet's own pick passes over a payment still held |

  (*) A payment your payer made from money that was not mined yet, or one whose
  arrival the store cannot tell, is spent by a plain action only after its own
  proof, at every value; an action that asks (`allowPending: received`, whole
  or naming the coin) spends it once a node holds it (the owner's ruling of
  2026-12-29). "A node holds it" is a node's own word that it has the
  transaction, never a broadcaster's receipt.

  The wallet's store keeps the value: a command given none changes nothing, and
  loosening it takes an explicit `node`. Tightening it does not take back a
  payment already counted, though a plain spend of it then waits for its proof.
  `bsv-wallet config` shows both, the value given here and the one the store
  keeps.

  Your own change is not a received payment: at `node` it is spent at once, at
  the other two what you built on a received payment waits for that payment's
  proof or the word. A payment whose rival's proof this wallet holds is spent
  by no action. The cost of `node` is the sender's double-spend: a payment that
  loses to another takes with it what you built on it. Received coins with no
  proof are picked last. A payment already prepared is sent as it was built.
- `SPEND_DEPTH` (default 1, and the floor: a smaller number reads as 1): the
  depth the block holding a coin's transaction must reach, checked against the
  header service's headers of the moment; the tip is depth 1. The stack's
  wallet charter **R3 (b)**: the spend depth is the host's parameter, 1 the
  floor. The wallet library does not read it yet: the depth at which a
  competitor's proof ends a payment is one block on this line
  (bsv-wallet-toolbox-rs #1083).
- `SPEND_OWN_CHANGE` (default `1`; `0` turns it off): offer our own change
  (`made`: a transaction this wallet created and signed) whose transaction has
  no block yet (the charter's **R1 (b)**). A received coin is
  `RECEIVED_TAKE`'s.

One word per action: `allowPending: "received"` in the
served `/createAction` body (beside `options`; absent or any other value is
off), or `--allow-pending received` on `send`, `drain`, `split` and
`gift-send`. The charter's **R1 (d)** (the owner's ruling of 2026-10-18):
under it, and only for that action, a received coin whose transaction has no
block yet is offered once a node holds it, whatever `RECEIVED_TAKE` says and
however the payment arrived. Its body was checked at internalize (the toolbox refuses
an incomplete ancestry and checks every proof it carries against the header
service), so the one word trusted is a node's. Its cost: if the
sender double-spends, this action becomes `conflicted` and the coins of ours
it spent are lost with it, though nothing of ours was ever lost in fact. The
action carries the word as its labels, `spend-gate:received-pending` and the
toolbox's `underReceivedRule` (plain and scoped forms), which the
toolbox writes with the action in its one transaction (the gate writes nothing
after the call), and `actions` and `/listActions` show it as `underRule:
"received-pending"`. A template made for deferred signing (`signAndProcess:
false`) carries the label from its creation through `signAction`; an aborted
template keeps it. The label is the gate's alone: a caller's own
`spend-gate:received-pending` or `underReceivedRule` (in any case) is stripped from `createAction`'s
and `internalizeAction`'s labels, so it grants nothing; the strip compares a label
as the toolbox stores it, after ECMAScript trim (U+FEFF included) and
lowercase. At the default the wallet library writes `underReceivedRule` itself
on an action it gave such a coin with no word; that action shows no
`underRule`. The records a 0.15
store made (`spend_gate_actions`) keep answering.

The word may name the coins it reaches (0.18.0, #63, from LOW's fleet: a
funder that just paid a seat can vouch for that coin and not for a payout
the seat received from elsewhere): `allowPending: {"received": ["txid:vout",
...]}` in the served body, or `--allow-pending received --coin txid:vout`
(repeatable; `txid.vout` as the listings print it is taken too) on the
commands. Only the named received coins are offered under the word; every
other received unproven coin is held as without it, with the reason
`received, no proof; not named under allowPending: received`, or
`stale: its block left the chain; received, confirming again; not named
under allowPending: received` for a stale received coin; the action
carries the same label. A named coin that is not a received coin this
wallet could spend under the word (not one of its coins, its own change,
a coin another action consumed, a `nosend`) refuses the call before
anything is read, `400 VALIDATION_ERROR` naming the coin and why (the coin
alone on a served call that asks no spending power); a named
coin already mined is offered as any mined coin (the word is moot for it,
not wrong). An empty list is off; an object of another shape is the
caller's 400; the string form `"received"` stays every received coin. The
scope narrows what the word reaches and never widens it. The MCP tool
`create_action` carries the string form only.

A coin whose transaction is `rejected`, `conflicted` or `abandoned` is never
offered; nor, under any rule or word and mined included, is our own coin
whose transaction's lineage is dead: an input of it, or of an ancestor on
the walk, was created by an action of this wallet, made or received, whose
stored word is `conflicted`, `rejected` or `abandoned` or whose status is
`failed`, unless a proof held for that action checks against the headers,
which reads it mined for the walk as at the door: such an action is read
only when one of its heirs is an eligible creator of the call (for the
allocation every eligible creator, later lazy batches included; for the
named door the eligible named creators), once with the creators judged;
the allocation's door and
`createAction`'s named inputs re-read once what faulted. The dead set is derived after each door's reading
(the owner's lineage ruling of 2026-10-22; `lean/Wallet.lean` `State.skel`
reads the word the door reads, `lean/Tracker.lean` `onProof_of_rootChecks`
puts a checked proof above every word; #163); a coin whose transaction is `stale` (its proof's block left the
chain, the transaction confirming again) ranks as an unproven one, offered
under the same rule (our own change under `SPEND_OWN_CHANGE`, a received
coin as `RECEIVED_TAKE` and the action's word say) and never with no rule (the owner's ruling 7a
of 2026-10-20); a coin whose creator is `mined` at or above the
`forkHeight` of a `split` the feed delivered is held until that split's
`splitResolved` (the open splits are kept in `tracker_meta`, `open_splits`,
written in the delivery's transaction; the scenario
`tracker-split-observation-writes-no-word.md` column 4), with the reason
`suspect: a fork or an unresolved split at or below its height`; a frozen coin is never offered, and a coin a live action of ours
consumed is spent: an input of that action, never a hold that clears. Coins a caller names (`createAction`'s `inputs`)
pass the same judgment; a named coin the guard would
hold refuses the action, `403 INPUT_NOT_OFFERED` with the same `held` list.
A named coin of a received payment not proven yet is the wallet library's to
judge: while no node holds the payment the answer is `409 CONFLICT`, `Payment
held: <txid> is valid and held: ...`, whatever the action's word; ask again
once a node holds it, and ask the payer for nothing. From then on it is spent
as `RECEIVED_TAKE` says. One kept in a named basket is held by the guard until
the action says `allowPending: received`, at every value.
Every named input is the caller's to sign; an outpoint the wallet does not
hold reaches the toolbox's BEEF verification only when `inputBEEF` carries
its whole transaction; otherwise the toolbox answers `400 VALIDATION_ERROR`,
nothing written, alike for any coin not this wallet's: with no bundle
`output <txid>:<vout> not found in storage`, and other words for an entry by
txid alone or a bundle that does not parse. Such an input names a nonempty
`unlockingScript` or a positive `unlockingScriptLength` (a length alone promises
to sign later through `signAction`): neither field, an empty script, a zero
length, or a script/length mismatch is the toolbox's `400 VALIDATION_ERROR`,
with nothing written ([the gate vectors](docs/GATE-VECTORS.md#the-divergences)).
The named coin is read frozen, spent by, then its unspendable record
(`spendable = 0` with no spender), before its creator. That record is held by
its status, `its transaction is <status>: not spendable until it is sent`. On
`completed` or `unproven` it is the library's to refuse: named in `inputs`,
`400 VALIDATION_ERROR`, `... appears to have been spent (spendable=false)`; in
a plain payment it is passed over, and a refusal for funds still lists it.
A payment a `sendWith` names whose coin is so marked is held by the guard,
`lost: the store marks it not spendable`.
A nosend coin is held even with flag 1. A live coin with flag 1 reads its
creator under the own-change rule; a received one goes to the library.
A coin of a failed transaction is the library's to refuse, whatever its flag:
named in `inputs`, `409 CONFLICT`, `Failed ancestor: <txid> is failed in this
wallet; ...`. Any other hold of the guard's on that coin answers first, `403
INPUT_NOT_OFFERED` with its reason: frozen, spent by another action, a creator
the tracker reads `rejected` or `conflicted`, a received payment with no proof
in a call without `allowPending: received`, and the rest. A payment a
`sendWith` names whose coin is of a failed transaction is held by the guard,
`its transaction is failed: never offered`.
Toolbox 0.14.0-beta.1 leaves noSend output flags spendable. The gate holds
those coins by `nosend` status until the action is sent: a `createAction`
naming its txid in `sendWith` sends it (#147). The spending permission is asked
and counted when a payment is prepared, in that month; the send asks nothing
more of an origin whose grant stands. Only the origin that prepared a payment
can send it, with the bearer token or without: to another origin its txid is
unknown, and a revoked origin is refused. A payment prepared by an older
version that has no record of who prepared it cannot be sent by a `sendWith`;
it can be aborted. `noSendChange`, which would
spend such a coin before that, is refused by name. Every named hold is served as
`403 INPUT_NOT_OFFERED`. The scoped word's domain still refuses statuses
outside `completed` and `unproven` with `400 VALIDATION_ERROR`.
The test tables `LEAN_SEGMENT_READINGS` and `SCOPED_WORD_DOMAIN_READINGS`
separate the Lean's segment, where both doors agree, from the scoped word's
domain (own change, live pre-broadcast statuses and a non-default basket),
where their readings differ. A coin marked not spendable is no candidate of
the allocation; the listing below names it, read once the library has refused.
When no offered coin covers the action, the refusal lists every coin held
back: its outpoint, the word (the stored tracker word when its creator's
check faults), the origin (`made` or `received`), its age in
minutes since the wallet learned of it, and why (`depth 1: 0 blocks`,
for a received coin that waits the wallet library's own sentence, as
`no node is known to hold it` or `the proof of another transaction that spends the same coin has beaten it`,
ending in `; offered under allowPending: received` only where that word would spend it now,
`received, no proof; offered under allowPending: received` where the library would not make the received coin wait,
`own change, SPEND_OWN_CHANGE=0`,
`stale: its block left the chain; received, confirming again; offered under allowPending: received`, `dead lineage: ancestor <txid> conflicted`, `spent by <txid> (unproven)`, `frozen: never offered`,
`lost: the store marks it not spendable` (with `; the spend guard holds it: no status source holds its transaction yet` where the guard marked it), `its transaction is failed: never offered`,
`its transaction is nosend: not spendable until it is sent`).
`spent by <txid> (unproven)` names an input the live action `<txid>` consumed,
spent for good; the coin leaves the listing when that spender is completed (its
proof lands) or failed.
The route answers `402 INSUFFICIENT_FUNDS` with the list under `held`; the
commands print it, and under `--json` print the route's body as one JSON object
on stdout, `{"code":"INSUFFICIENT_FUNDS","message","offeredSatoshis","held":[...]}`
(`INPUT_NOT_OFFERED` for a named coin), exit 1. Nothing is fetched for it but the header service's tip and
headers: no chain scan, no explorer.

A coin whose creator the guard could not check because the header service
did not answer (its tip, or a header the check needs: a transport fault, an
outage) is held `headers unavailable: <the service's own error>` and marked
as held on the service. Its listed word stays the stored tracker word
(`stale` or `mined`, for example), while the fault takes precedence over
that word. With no tracker row, the word is the replay's label: `unknown`
for a toolbox proof alone, because the tracker never stored a word for it
(#212). There is no verdict on the coin (0.18.0, #59, seen on the
0.17.1 gate and on LOW's funder the same day: a two-second blink held every
coin and the caller read `INSUFFICIENT_FUNDS` as a balance). The guard reads
those creators once more after a two-second pause, once per call, and when
the coins still held on the fault could have covered the action (with what
was offered, the outputs' sum at least), or every named input is held on it,
the answer is "could not verify now": `503 HEADERS_UNAVAILABLE`, header
`Retry-After: 2`, the body the refusal's (`message` naming the service's
error, `offeredSatoshis`, `held`); the commands print the same body under
`--json`, exit 1. Nothing was written, built, locked or posted: ask again
after the pause. A shortfall the faulted coins could not have covered is the
funds' refusal whatever the service said. A header the snapshot simply does
not hold (a block above its tip) is not the service's fault and is not
retried.

`send` and `split` accept repeatable `--from txid:vout` to require those
managed coins as inputs. `--coin` only scopes `--allow-pending received`;
`--from` selects what is spent. An unmined receipt is spent as `RECEIVED_TAKE`
says, and a foreign, spent or unmanaged coin is refused by name, an unmanaged
one or one named twice in the wallet library's words. The toolbox
allocates and signs the named coins as managed change, then funds any remainder
and fee from the rest of the offer. `split --from` sizes its outputs from the
named coins' total. The served createAction and MCP arguments are unchanged.

`send` to this wallet's own address (the one `address` prints, on either
chain's prefix; or its identity or deposit key in hex) keeps its sats: the
payment output is built without the `relinquish` tag, and once the broadcast
is verified the command internalizes it as a wallet payment with the deposit
address's own BRC-29 remittance, so it joins the default basket and the
balance moves by the fee alone (#38). It needs the header service: without one
it is refused before anything is built. A send to any other address is
unchanged, its output tagged `relinquish`.

## The served answers

A refused call answers `{"code", "message"}` (the gate's refusals add
`offeredSatoshis` and `held`), with the status by the error's class:

| status | `code` | when |
|---|---|---|
| 400 | `VALIDATION_ERROR`, `ERROR` | a typed argument refusal, including invalid BEEF; an error with no typed class remains `ERROR` |
| 402 | `INSUFFICIENT_FUNDS` | no offered coin covers the action; `held` lists every coin held back |
| 403 | `ACCESS_DENIED`, `INPUT_NOT_OFFERED` | an unauthorized operation; a named input the spend guard holds |
| 404 | `NOT_FOUND` | the host's `/tx/{txid}` has no stored word |
| 409 | `CONFLICT` | a typed invalid operation, including a managed coin with incomplete ancestry |
| 500 | `INTERNAL_ERROR` | a typed internal or pre-door storage fault |
| 501 | `NOT_IMPLEMENTED`, `PRIVILEGED_NOT_SUPPORTED`, `SEND_WITH_NOT_SUPPORTED` | an unsupported operation or missing sign session; a privileged request when no privileged keyring is held; a `createAction` naming a non-empty `noSendChange` (#147), refused before anything is built, stored or posted |
| 502 | `SERVICE_ERROR`, `BROADCAST_REJECTED` | a typed transport/service fault; a broadcast no broadcaster took, retired |
| 503 | `STORE_BUSY` | the store busy (#44, beside bsv-low #828): body `{"code":"STORE_BUSY","message":"<the error>"}`, header `Retry-After: 1` |
| 503 | `HEADERS_UNAVAILABLE` | "could not verify now" (#59): the header service did not answer, twice, for coins that could have covered the action (or for every named input); body the refusal's (`message` naming the service's error, `offeredSatoshis`, `held`), header `Retry-After: 2`. The same code and header, with `message` alone, where the wallet library could not look up a merkle root a `createAction` needs. Nothing written, built, locked or posted |

`listActions`, `listOutputs`, `listCertificates`, `discoverByIdentityKey` and `discoverByAttributes` require each supplied `limit` to be in `1..=10000`; each violation is `400 VALIDATION_ERROR` before the toolbox, while omitted paging fields remain omitted. A negative `listOutputs.offset` passes through unchanged for BRC-100's newest-first paging (`-1` starts at the newest output).

The host's abort pre-check retains `409 CONFLICT` for an action with stored
acceptance. The toolbox's ordinary abort guards use `InvalidParameter`
(`400 VALIDATION_ERROR`); its other state guards use `InvalidOperation`
(`409 CONFLICT`). The SDK carries no separate abort-acceptance detail, so
no hint is inferred from its text ([#342](https://github.com/Calhooon/bsv-wallet-cli/issues/342)).

`503 STORE_BUSY` is answered by the error's type, never its words: the
toolbox's `WalletBusy` from a wallet door, or a read or write of the spend
gate or guard before the door that hit SQLite's busy (code 5, 517 included) or
the writer's acquire ceiling (a reader's pool timeout is a plain storage
fault, 500). It is answered only when nothing was written, built, locked or
posted by the call: repeat the same call after `Retry-After`. The other half
of the rule: once a call has posted its transaction, a store fault after the
post is never the call's error. The answer is the post's truth with its txid,
and the fault is logged with a marker: the served `createAction`'s follow-up
writes (`post_broadcast_follow_up_write_failed`), and
`split`'s self-internalize (`post_broadcast_split_internalize_failed`, which
adds `"selfInternalized": false` under `--json`). The word `STORE_BUSY` is in
no 4xx body. Under
`--json`, `send`, `drain`, `split` and `gift-send` print the same body and
exit 1. CORS: `Access-Control-Expose-Headers` carries `Retry-After`, so a
browser caller can read it.

## One transaction's word

| route | reading |
|---|---|
| `GET /tx/{txid}` (`tx_word`, behind the same bearer as `/chain-feed`) | The stored tracker word: the last tick's, or the door's for a received payment with no proof (`built` when taken in, `announced` once a broadcaster took the door's post or a `receive` courier handed it over unmined; #645). The next tick corrects a dead row with no path when the toolbox holds a proof the word predates and its root checks, within the pass's shared 100-creator limit. |

The response for one transaction is `{txid, word, height, reask,
evidence}`, where `evidence` is, for `mined`, the stored proof's `root` and
`height` (the toolbox's `proven_txs`), else `null`; 404 when the tracker holds
no word for it. A `stale` word adds `tier`, the word its hints give
(`announced` or `seen`: its status before the proof, which an app reads as
"confirming"), and its `reask` is the one the reorg left (`reorg@900`). A view; nothing is decided from it. The MCP tool `tx_word`
reads it.

The spend door replays the available proof at each call, including the
toolbox's proof when the tracked row has no path: one word per creator,
the door's reading. It can read `mined` before the tick has corrected the
served word. [The vector guide](docs/GATE-VECTORS.md) describes that reading;
no fixture or vector changes for this correction.

## Explorer calls (rule 28)

Every explorer call is deleted, because a header, a proof or our own index
already answers, or it is a break-glass read that says why at its site
([tests/rule_28_sites.rs](tests/rule_28_sites.rs) holds the CLI's own list).

Since 0.17.0 (#50, the owner's word of 2026-10-22: each scanner has its own
rate limits, so when one fails we go to the next) every chain question asks
WhatsOnChain, BananaBlocks and Bitails as each other's fallbacks: a fault (a
429, a timeout, a 5xx, a malformed body) moves to the next rung at once and is
never read as "unspent" or "absent"; a negative needs a second provider's
clean answer; no rung sleeps on a 429, and a rate-limited rung is skipped
without a request until its Retry-After passes. Every explorer call is logged
at info with marker `explorer_call`, `provider`, `call`, `status` and `ms`.

The CLI's sites (unchanged at beta.1): `post_beef` now asks every named
broadcaster by default (`PromiseAll`), preserving every word. This fan-out
does not move any explorer rung or its fault/negative rules.

| site | what it asks, and when |
|---|---|
| `src/broadcast_verify.rs` (C1) | WhatsOnChain `GET /tx/hash/{txid}`, Bitails `GET /tx/{txid}`, BananaBlocks `GET /tx/{txid}` (through the toolbox's provider; its `mined` is chain evidence, its `known` a presence word read as a broadcaster's `SEEN`, never a proof or chain evidence, and its 404 a gap, never an absence vote): after a send, whether the network holds what a broadcaster took. The start rotates; a `mined` from any index outranks BananaBlocks' `known`; absence is WhatsOnChain's and Bitails' clean 404s both, which a `known` does not stand against; the report names the index that answered (`chain_index_by`) |
| `src/explorers.rs` (C2) | `receive`, a payment's BEEF no store of ours holds: WhatsOnChain `GET /tx/{txid}/beef`, then BananaBlocks `GET /tx/{txid}/hex` (bytes that hash to the txid) with the proof the wallet's services checked against the header service, then the toolbox's `get_beef`. A fault (a 429, a closed rung, bytes that do not hash, no checked proof) moves to the next courier at once. The WhatsOnChain rung passes the toolbox WhatsOnChain provider's own gate and the BananaBlocks rung is the toolbox's provider, so the CLI and the toolbox's ladders spend one budget per host and a 429 either meets closes that host for both until Retry-After passes |
| `src/commands/sync.rs` (C4) | a chain scan for payments to our deposit address nobody handed us, through the toolbox's `get_utxo_leads` with the deposit script itself (WhatsOnChain and Bitails by the script's hash, BananaBlocks by the deposit address); `sync` only, by hand. A lead is discovery, not a verdict: one explorer's list is enough to look, the union of every answering explorer's list is the fullest look, and each lead is received only after its bytes hash to its txid and its proof meets the header service. An empty set is every answering explorer's empty list; no answer at all is "could not look", an error. Each explorer's list is read page by page, at most 10 pages of 1000 (the toolbox's `LEAD_PAGES_MAX`); a list cut short (the cap, or a later page it could not read) is still a list, its leads received as any other, and the sync names it (`unspent_partial`, "N explorers answered (M cut short)"). When every answering list was cut short the summary says the sync was not a full look: an output past the cap is reached by a later sync only if the explorers' ordering brings it into the pages read, which nothing promises. An outpoint of ours missing from the leads, a cut-short list's included, is only a question for the spend probe, never "spent" |
| `src/commands/cleanup_abandoned.rs` (C7) | who spent an outpoint: one call to toolbox 0.14.0-beta.1's `is_utxo_with_spender` (#196). Its ladder asks WhatsOnChain, BananaBlocks and Bitails for the unspent set (two clean answers needed), and binds a spender from WhatsOnChain `/tx/{txid}/{vout}/spent` or BananaBlocks `/txo/{txid}/{vout}` by its own bytes. One ladder pass per outpoint: four explorer requests in the bound-spender witness with or without the header service, plus a proof and header when needed. Without the header service this costs four rather than 0.13.0's two; bytes still name the spender with `confirmed: false`. An unreadable or unbound name is `(Unknown, None)`, never an unspent hint (#96). Only a checked merkle proof sets `confirmed: true`; only `UnspentHint` under our stored script releases. The CLI asks no spender route of its own. Called by `cleanup-abandoned`, `reconcile-outputs`, the daemon's sweep and `sync --reconcile-spent` |
| the toolbox's monitor, `check_for_proofs` (`daemon` only) | the monitor's own proof backstop, not the tracker's path: on each new header (and a two-hour fallback) it asks the status providers about every unproven transaction, then a merkle path for each one called mined, from Arcade when configured, then WhatsOnChain, then Bitails; the path is checked against the header service before it is stored. Each proof it stores is logged at info with the provider that served it: marker `proof_backstop_provider`, `provider`, `txid`, `height` ([src/backstop_log.rs](src/backstop_log.rs)); `status-answer` when the status answer carried the proof. No setting turns its explorer providers off (toolbox 0.9.0 `ServicesOptions` has none; `BREAK_GLASS_EXPLORER_HEADERS` governs headers only) |
| the tracker's re-ask (`Courier`, every served pass) | a merkle path for one named transaction whose re-ask is due, through the same toolbox couriers (Arcade, then WhatsOnChain, then Bitails), checked by the tracker against the header service |

## Respend is refused

`bsv-wallet respend <txid>` is refused by name, with `--cancel` or without
it, and exits non-zero. This version does not cancel a payment by spending
its coins again. The store is not opened and nothing is changed. What to do
instead:

- **No broadcaster took the payment.** `bsv-wallet abort-action <txid>` ends
  it and frees its coins; it refuses a payment a broadcaster took. A post that
  ended in a fault may still have arrived: abort and pay again, and the payee
  may be paid twice.
- **A broadcaster took it.** No command ends it in this version. Keep
  `bsv-wallet daemon` running: it offers the payment again until it is mined
  or a competing spend is proven. Its coins stay held until then.

A replacement an earlier version signed is still looked after by every served
pass. One that was posted keeps its payment's coins with that payment until a
checked proof decides between the two. One that was never sent is ended, and
the pass says so (`respend_unsent_replacement_ended`). A row the pass cannot
read or settle is logged and does not stop the pass.

## Prepared, unsent actions

A `noSend` action (`createAction` with `options.noSend: true`) is signed and
never sent: its caller hands the transaction to someone or sends it later. Until
it is sent or aborted it keeps the coins its inputs spend reserved, and nothing
ages it out. `bsv-wallet actions` marks each one under its line with the sats
its inputs hold, its age, its whole txid and its reference, and a last line
totals every prepared action the store holds; under `--json` a prepared action's
object carries an added `prepared` key and the listing an added `preparedTotal`,
every other key as before. `bsv-wallet actions --prepared` lists only the
prepared actions, every one, from the oldest.

`bsv-wallet abort-action <txid|reference>` aborts the one action it names
through the host's `abortAction`, with the served door's guard: a transaction a
broadcaster took is never aborted (`CONFLICT`). The wallet frees the inputs and
writes the action `failed`, so it never sends it. An abort frees this wallet's
coins and nothing more: a prepared transaction whose bytes were handed to
someone else can still be posted by them, and then spends the freed coins. Abort
only a payment that was not handed over. No command aborts more than the one
action named. Under `--json` the answer names the action, what it was and what
it freed, and a refusal prints the door's `{code, message}` and exits 1.

An abort of a payment that was posted (its request records a post) prints one
more sentence with its result, in the same one step: a broadcaster that
received it may still hold it; if it is mined all the same the wallet takes it
back, and a payment made meanwhile with a freed coin is beaten; if you pay the
same person again with other coins and this one is mined too, they have been
paid twice. Under `--json` the answer gains `posted` and `warning`.

`balance` counts a prepared action's change and not the coin it holds, so
while one is held the balance reads lower by the payment and its fee; after
the abort it reads the freed coin again.

## A received payment no broadcaster has taken

A payment someone hands this wallet is checked, recorded and posted. When no
broadcaster takes it, it is held, not refused: the wallet goes on sending it,
its coins are in no balance and are not spent until a broadcaster takes it or
it is mined, and `cleanup-abandoned` and `reconcile-broadcasts` leave it alone.
`fund` and `receive` say so and exit non-zero; `POST /internalizeAction`
answers the review-actions error, 400 `code` 5 with `sending`; `GET /tx/{txid}` carries `received`. Tell the payer:

- while it is held: "held: this payment is valid and no broadcaster has taken
  it yet; the wallet goes on sending it; do not ask the payer for a new
  payment";
- once the wallet has stopped sending it: "ended: no broadcaster took it; ask
  the payer to send this same payment again, which is taken up anew; a
  different payment in its place could pay you twice". In this version the
  wallet library still refuses that same payment (400 `VALIDATION_ERROR`); a
  later one takes it up;
- "beaten: ...": it was built on another payment, and a mined transaction
  spent a coin that payment spends. The line names both when the store holds
  them. None of your coins went into it, so nothing of yours is owed or freed.

## A refused payment's hold (`release-held`)

Under `REFUSED_PAYMENT_COINS=hold` (the default) a payment of ours no
broadcaster took, refused by the broadcaster and absent from every chain index
(the definitive absence), is not retired by `reconcile-broadcasts --execute`,
`cleanup-abandoned --execute`: they open a hold, and
its inputs stay spent by it until its proof, a competitor's checked proof or
the operator's act ends the hold. Under `release` they retire as before. An
open hold is never retired by either command under either
value: `release` governs new absences alone. Both commands' dry runs say what
`--execute` would hold, and write nothing; on a store the upgrade pass has not
run on, they also list the payments it would hold and their sum
(`reconcile-broadcasts --json`: `upgradePass`), so the pass can be read on a
copy of a store before an upgrade.

The served `createAction` holds too. When its post draws no accepting word and
the payment is then found absent, it is retired at once (502
`BROADCAST_REJECTED`) only when every broadcaster that received it answered a
definitive refusal: then nobody holds it. A broadcaster that faulted, timed out
or said nothing of the payment has given no written answer and may still hold
it. Under `hold` that payment is held (road `createAction`), no coin is freed,
and the call answers 200 with the payment `sending` and the hold under
`broadcast.held` (`since`, `road`, `reason`): held, not failed. Under `release`
it is retired as before.

**What `release` trades.** Under `REFUSED_PAYMENT_COINS=release` a refused
payment's coins come free on an absence, with no person acting. If that payment
is mined later all the same, the wallet takes it back: its coins are spent by
it again, and a payment made meanwhile with a freed coin is beaten. If you paid
the same person again with other coins, they have been paid twice. Who asks
for its proof afterwards is [below](#after-a-release-who-asks-for-the-proof).
`bsv-wallet config` says this on the setting's row.

The served pass's close step ends a hold on its proof. The operator reads the holds with `bsv-wallet actions` (a
mark under each held payment and a total), `bsv-wallet actions --held` (every
open hold, from the oldest) and `bsv-wallet balance` (`held by M refused
payment(s): S satoshis (bsv-wallet actions --held)` after the balance; the
held sats are not in it; a beaten payment's are on a line of their own, below); `serve` and `daemon` warn `refusal_holds_open` at
start, and `GET /health` lists the open holds, each with its road, and their
share of the default basket.

### A beaten payment

A payment is beaten when another transaction (its competitor) spends one of its
inputs and is mined. The competitor's block can still be replaced, and then the
beaten payment can be mined after all. So while the competitor's checked proof
is less than `SPEND_DEPTH` blocks deep, a hold of road `beaten` keeps every coin
of yours that the payment, and everything built on it, spent. None of them is
offered to a spend or counted in `balance`, the `ui` page, the MCP's
`wallet_balance` or what `drain` and `split` size, whatever else in the wallet
marks them spendable. At the depth `bsv-wallet tracker-tick`, a spending command
or `release-held` ends the hold; `serve` and `daemon` end none on a competitor.

While that hold is open your change is held too: what the beaten payment, if you
made it, and every payment you made that is built on it produced, whoever made
the beaten one. That is so also while the competitor is only named and no proof
of it was found yet, as when the header service is out, and when the payment
spent no coin of yours: the hold then lists no coin (`actions --held` says 0 sats
in 0 inputs) and stays open for the change alone. The change is offered again
once the beaten payment is proven, and gone with it once the competitor is at
the depth. The coin of a payment you received is never held for this.

- `balance` names the spent coins on their own line, `held by M beaten payment(s): S
  satoshis, until the transaction that beat each is SPEND_DEPTH blocks deep`
  (`--json`: `heldByBeatenPayments`). A coin two holds keep is counted once.
  The change is on a line of its own, `change of beaten payment(s): S satoshis`
  (`changeSatoshis` in the same key, and in `GET /health`'s `refusalHolds`), and
  in no other sum: either it comes back or the coins of the first line do.
- When the competitor's block is replaced, before or after the hold ended, the
  hold stands (or opens again) and the competitor is asked for again. After a
  replaced block the hold is not judged for ten minutes; a block named again
  starts no second wait before the competitor's proof was looked at. An ended
  hold is looked at again at each close step until the competitor's block has
  twelve more on it, with or without the header service's feed.
- A refused payment built on a beaten one has a hold of its own. It ends once
  the competitor is at the depth, opens again as it was when the competitor's
  block is replaced, and ends again when the competitor is back at the depth,
  whether the beaten one's own hold is open, ended, released or was never
  there. Built on several beaten payments, it ends with the first of them that
  lets it go, the nearest looked at first. If the beaten payment is proven
  after all, the refused one's hold stays open until its own proof or
  `release-held`. A hold you released stays released.
- In a wallet that only runs spending commands, a spend's own look opens the
  refused payment's hold again but does not end it: `bsv-wallet tracker-tick`
  or `release-held` does.
- When your own payment is mined after all, its hold ends, and a coin that a
  failed payment built on it spent is given back only by the locked-input
  re-check.
- `send`, `split`, `drain` and `gift-send` look once at
  these holds before they size the spend or choose coins, for five seconds at
  most; what was not settled by then stays held. `bsv-wallet tracker-tick` looks
  without spending.
- A payment that was beaten under an earlier version is left as it is: its
  coins read after the upgrade what they read before, and no hold opens for it.
  One already held as refused keeps that hold as it was, with the coins it
  lists and no others; it ends at the depth, opens again when the competitor's
  block is replaced, and is looked at before a spend like any other hold of a
  beaten payment once the competitor's proof is on record. That covers the hold
  while it is open: one that ended and must be opened again because its payment
  left its block comes back as a `beaten` hold, with every coin the payment and
  everything built on it spent. The first command or
  server that writes puts the upgrade on record; `balance`, the other commands
  that read and the dry runs write nothing.

What the wallet asks for, and how often. An ask starts only from an open
`beaten` hold with no proof of the competitor on record (or, for a payment held
as refused, from the beaten payment of an earlier version it was built on). It
is one request for a merkle path per competitor named on that payment, and one
for the bytes when a path came. An ask that finds none is made again after 10
minutes, then after twice as long each time, up to 64 times that: 16 asks at
most, 106 and a half hours in all at the default `TRACKER_AGE_SECS`, and at most
20 payments a pass. A source that fails is no answer; it is asked again ten
minutes later. It is never a pass over coins or outpoints, never an ask per
block, and never an ask about a payment that is not beaten.

When all 16 asks find no proof, the wallet logs `beaten_competitor_never_found`
once at warn and asks no more. Under `REFUSED_PAYMENT_COINS=hold` the hold stays
open, and `release-held` is the way out; under `release` it ends there.

`bsv-wallet release-held <txid>` (or `--all`) prints the hold and what
releasing it means, and writes nothing. `--execute` releases at that moment:

1. a proof present closes the hold and frees nothing;
2. a request that reads `sending` (a post in flight) is refused;
3. a payment a broadcaster took since the hold is refused (`taken`, naming
   the broadcast memory's accepting row when the record has one); then a
   payment whose post a broadcaster never answered is refused
   (`post_unanswered`, naming it) until the payment has been offered again at
   least one age threshold (`TRACKER_AGE_SECS`, 600 seconds by default) after
   that post and that broadcaster has still not answered. `bsv-wallet daemon`
   makes those offers on its schedule, and `bsv-wallet tick` one when it is
   due; `serve` makes none that counts here, since it does not start the wallet
   library's send pass. A broadcaster that has since answered a definitive
   refusal is no longer waited for, when the record of that offer names the
   payment. A live payment with no post on record that reads is waited for in
   the same way, from the moment its hold opened. A payment already failed is
   never offered again, and is not waited for;
4. the definitive absence is asked again, and anything short of it is
   refused (`seen`, `not_absent`);
   so is a status source of the wallet library that does not answer at
   steps 4 and 5 (`not_answered`, naming it): nothing is retired until
   every one has answered, and the hold stands;
5. the payment is retired as `release` would have retired it, its coins
   back on the retire's rules (a hold of road `upgrade`, a payment already
   failed before the hold setting, is closed and the locked-input re-check
   returns its coins). Just before the retire writes, the request is
   claimed: a post that started since step 2 is refused `sending` there.
   When the retire returns, the payment is read again: the hold ends only
   when its request still reads `invalid` and its transaction `failed`; a
   payment a post took up while the release ran is refused `sending`, its
   hold standing. A retire that fails puts the request back and releases
   nothing. A payment already `failed` when the run finds it, with its hold
   open, is not retired again: its request is claimed the same way (a
   request reading `sending` is refused `sending`) and the payment read
   again the same way, so what is released reads `failed` and `invalid`;
   its hold ends `operator` on the fresh definitive absence, the note
   saying the payment was already failed (`retireAlreadyMade`).

A beaten payment's hold, and a refused one whose coin such a hold keeps too, is
refused `below_depth` before step 2 while the competitor's checked proof stands
short of `SPEND_DEPTH`. It is refused `not_answered` until an ask for that proof
was answered. When no proof stands the release is yours to make, and skips steps
3 and 4 for a payment already `failed`: this payment or its competitor may still
be mined, and if either is after the coins are spent again, the later spend
fails.

Two of the retire's own answers are reported by the nearest code: a store
that holds no transaction of that txid to retire is `not_absent`, and a
status service that knows the payment (in a mempool or on chain) is
`seen`. `--all` runs step 1 once, before its holds: a hold it ended answers
`closed`, nothing freed. Each answer is printed as it is made, so a fault on
a later hold leaves the earlier lines on the screen; the exit is non-zero.

Every refusal exits non-zero and leaves the hold and every coin as they
were; `--json` carries `{"txid", "refused", "message"}`. A release records
`ended_by = operator` and a note on the payment's request, and cannot be
undone: the payment is failed by it, and its one way back is its own proof
(the dry run says so). Anyone who holds the payment's bytes can still post it: release only
a payment you know was never handed over, or one its recipient has given up.
For a payment a broadcaster never answered, the dry run names that broadcaster
and says that it may still hold the payment; that if the payment is mined after
the release the wallet takes it back, and a payment made meanwhile with a freed
coin is beaten; and that if you pay the same person again with other coins and
this one is mined too, they have been paid twice (`--json`: `neverAnswered`,
`neverAnsweredWarning`). For every hold it says who asks afterwards (`asking`).
While a daemon runs on the same store, a post it had already taken up can
still go out after a release; this host re-reads the payment after the
retire and at every pass (with `BROADCAST_RECONCILE=0`, at the pass's
interval all the same) and holds its coins again when it finds the payment
alive. The next spend or pass, whichever comes first (every spend before it
chooses a coin, the close step, and `reconcile-broadcasts --execute` before it
returns any coin), opens again, however long after the release, the
hold of a payment whose transaction reads a word other than `failed`,
whose request reads a word other than `invalid` and `doubleSpend`, or which
a broadcaster is on record as having taken though both words still say it is
dead (a payment already `failed` when it was released, its coins not yet
returned), logging `refusal_hold_reopened_after_release` at error. A beaten
payment is judged by its two words alone. None of them asks a service whether a
released payment is alive: each reads what the wallet already heard. `balance`,
`actions` and `GET /health` show such a hold before it is opened again. Stop the
daemon for a release where that is possible. A payment left `failed` with its
request `sending` after a `sending` refusal is a release that met a post: its hold
stands, and the close step's `refusal_hold_breach` line says that state; for
one left `failed` that a broadcaster took, the line says that.

### After a release: who asks for the proof

A released payment is failed and its coins are free, but its bytes may still be
out there. Whether it is mined after all is learned only by asking for its
proof, and in this version one thing asks: the wallet library's pass, which
runs under `bsv-wallet daemon` (and once under `bsv-wallet tick`). It asks for
every failed payment, those that were never handed over among them, daily in
the long run and with no end; this version puts no bound on it. Under `serve`
nothing asks, with `BROADCAST_RECONCILE=0` or without it: a payment mined after
its release is then learned only when a daemon next runs on the store. The same
holds after `REFUSED_PAYMENT_COINS=release` frees a payment's coins, after
`abort-action` of a payment that was posted, and after a served `createAction`
whose payment every broadcaster refused.

No command ends a payment a broadcaster took. Its coins stay held and the
daemon offers it again until it is mined or a competing spend is proven
([Respend is refused](#respend-is-refused) says the same).

## The repair passes' report

`reconcile-outputs` and `cleanup-abandoned` print a measured balance line, the
default basket's spendable sum (the rows `balance` counts) read before the pass
and after it: `Balance (default basket): B1 -> B2 (delta)`. Below it, one line
per basket for the rows the pass turned off (`spendable` 1 to 0, counted from
the updates that changed a row): `Turned off: N rows, S sats in <basket>`;
`cleanup-abandoned` adds `Turned on: ...` for the inputs it restored. A protocol
output in another basket turns off without the balance moving. In
`reconcile-outputs`, phase (a) counts only rows that were spendable; a row it
finds already off is linked to its spender and named on its own line, `already
off: N rows, S sats`. A dry run prints the balance once and the `Would turn
off` lines. The passes write the store under a running daemon; restart it to
refresh its in-memory view.

`reconcile-outputs` turns a coin off when a mined transaction that is not this
wallet's spends it, at that transaction's first block. If that block is later
replaced and the spend is gone, run `reconcile-outputs --execute` again: its
phase (c) asks the chain about every coin of a basket that reads off with no
spender and that nothing on record keeps off, and offers it again
(`Turned on: N rows, S sats in <basket>`) when two providers each answer that
it is unspent. One provider's answer, a provider that could not look, or a
spender leaves it off, and so does a record that keeps it off on purpose (the
spend guard's hold, an open hold of a refused or beaten payment, a beaten
payment's hold that a competitor's proof ended while that competitor's block
can still be replaced, a frozen coin, the wallet library's own re-check, a
transaction of this wallet's that spends it): each coin left off is named
with why (`left off: <txid>.<vout>: <why>`). An output with no basket, one the wallet let go or made for somebody
else, is never turned on. `--max-chain-checks` bounds each phase by itself:
phase (c) asks about that many coins that read off at most, phase (b) about
that many spendable ones, and each says how many it left unasked. Run it again
to go on: each phase goes through the outputs by row from where its last pass
with `--execute` stopped and, past the last one, starts again from the first,
so repeated passes reach every output of a store at any bound.
Phase (c) takes the coins changed in the last day first at every pass, the
newest first, in at most three quarters of its bound, rounded down: at least
one check of every pass goes on by row. Each phase prints where it
stands (`by output row: 201 to 400; 37 left before it starts again from the
first; the next pass goes on after 400`). The place is kept in the wallet's
database; a run without `--execute` starts from it and does not move it. With `--execute` the command first looks once at the
holds of beaten payments, as `send` does before it spends, so a hold whose
competitor's block was replaced is open again before its coins are asked
about. Without `--execute` it prints what it would turn on, writes nothing and
takes no such look, and says so: a run with `--execute` may keep off a coin
the dry run named.
The served pass does not do this: it would cost explorer requests a served
wallet does not make today.

## The chain word's repair

A store's `chain` setting is the chain its wallet runs on, and a store whose
word is the other chain's is refused at open (#639). A `--testnet` store made by
a release pinning the toolbox at 0.14.0-beta.3 or below (every 0.18.x and
earlier, 0.19.0-beta.1 and beta.3) reads `main`: opened with `--testnet` it is
refused, and the refusal says not to run it without `--testnet` and names the
repair, with the store's `--db` when it is not the default `wallet.db`.
`bsv-wallet [--testnet] repair-chain [--execute] [--unchecked] [--json]` sets
the word to the command's chain (`--testnet`: `test`). It builds no wallet and
asks no service but the header service (`CHAINTRACKS_URL`).

The evidence, from what each observation can prove. The command reads which
chain the header service serves: its block 0 against mainnet's and testnet's
genesis hashes, so the service is the command's chain's, the other chain's, or
unknown (neither hash, a fault, or `CHAINTRACKS_URL=off`); `--json`'s
`header_service_chain` is `main`, `test` or `unknown` with its reason. It then
compares the store's newest stored proofs (three at most), and only when none
of those is on the service the oldest three as well, with the header at each
proof's height. A proof whose root is the header's is proof that the store
holds a transaction mined on the service's chain; a root that differs proves
nothing (a stale proof after a reorg, or another chain's: one service cannot
tell them apart), nor does a header that could not be read. So:

- `agrees`: a proof is on the command's chain's service. Each proof that
  differs is named, with the `reproof` to run after the repair.
- `disagrees`: a proof is on the other chain's service, so the store is that
  chain's. Refused under every flag, `--unchecked` too; the text says how to
  open the store.
- `none`: nothing positive either way, always with its reason (no proof, no
  header service, a service of unknown chain, a service of the other chain on
  which nothing could be compared, or nothing found on the command's chain).
  The command does not compare on a chain whose service is not the one
  configured.

It is a dry run by default. `--execute` writes the word on `agrees`; on `none`
only with `--unchecked` too, the owner's own word over `none` and over nothing
else (the report says the word was written with no evidence and repeats the
reason). Every command line it prints carries the store's `--db`, and it says
to stop a daemon running on the store before `--execute` and start it after: a
running daemon keeps the word it read at its start. `init` over a store of the
other chain and the inspector `ui` are refused by the same check.

## Build and gate

```sh
cargo build --locked
cargo fmt --all -- --check
```

[.github/workflows/ci.yml](.github/workflows/ci.yml) runs exactly the
required set on every pull request and every push to main or beta (the owner's
word of 2026-10-27): workspace tests (the vectors and the wire fixtures among
them), the `lint` job (formatting, `locks`, `deny`, clippy and the changelog
line, each its own named step), the Linux release build and the hermetic
suite. The measurements are started by hand:
[bench.yml](.github/workflows/bench.yml), [differential.yml](.github/workflows/differential.yml)
and [nightly.yml](.github/workflows/nightly.yml) (the fuzz hour). A release tag
fuzzes and builds the macOS binaries itself. A run a newer
push cancels is never a red. [tests](tests) contains the HTTP and
tracker integration witnesses; local fixture tests are not live-wallet proof.
Dependabot moves the stack's crates daily at 18:00Z under
[.github/dependabot.yml](.github/dependabot.yml).

## Records and releases

[RELEASING.md](RELEASING.md) defines the machine gate and release publication.
[CHANGELOG.md](CHANGELOG.md) records releases, with pending changes in [changelog.d/](changelog.d/README.md), and
[docs/reading-a-balance.md](docs/reading-a-balance.md) explains balance evidence.
Licensed under [MIT](LICENSE).

`E2E_RNG_SEED` is a 32-byte hexadecimal test seed, read only in `src/config.rs`.
It is refused unless `E2E_HERMETIC=1` and the complete loopback proxy wall is
set. The hermetic harness sets it for the wallet and storage streams; ordinary
wallets leave it unset and use OS entropy.
