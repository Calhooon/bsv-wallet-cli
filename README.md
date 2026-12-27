# bsv-wallet-cli

[![CI](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/ci.yml)
[![nightly](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/nightly.yml/badge.svg)](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/nightly.yml)
[![build-macos](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/build-macos.yml/badge.svg)](https://github.com/Calhooon/bsv-wallet-cli/actions/workflows/build-macos.yml)

A self-hosted BSV command-line wallet and BRC-100 HTTP server, with SQLite
storage, signing, broadcasting and transaction tracking. The release of record
is the newest `vX.Y.Z` tag on `main`, and crates.io carries the same version; the
repository's Releases page holds a Release per tag. **0.18.1 was never
published**. `Cargo.toml` pins **bsv-wallet-toolbox-rs**, **bsv-rs** and
**bsv-tracker** by exact version; [Cargo.lock](Cargo.lock) carries those versions.

## Install and inspect

Install the registry release into an explicit tool directory:

```sh
cargo install bsv-wallet-cli --locked --root ./wallet-tools
./wallet-tools/bin/bsv-wallet --help
./wallet-tools/bin/bsv-wallet respend --help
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
says what its word rests on: headers and a proof, or a hint.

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
        "RELAY_URL": "http://localhost:3390",
        "RELAY_ADMIN_TOKEN": "<the relay's admin token, only for register>"
      }
    }
  }
}
```

`RELAY_URL` and `RELAY_ADMIN_TOKEN` are optional; without `RELAY_URL` the
three relay tools answer that no relay is named and ask nothing.

## Use and configuration

The CLI offers initialization, address and balance reads, transaction creation,
internalization, outputs/actions queries, the prepared actions' listing and abort
(`actions --prepared`, `abort-action`) and time-locked gifts. `daemon` runs
the monitor with the HTTP server; `serve` runs the server alone. Initialization
creates wallet state, while sends and gift actions can spend funds. Use the
command help for arguments before operating a wallet.

A wallet served with no bearer token answers a program's calls and refuses a
web page's. A browser application that calls it with no bearer token is
answered once its host is listed in `ALLOWED_ORIGINS` and the wallet restarted.

The server implements the wallet interface and serializes spending operations.
`serve`, `daemon` and `serve-fleet` refuse a non-loopback bind without
`AUTH_TOKEN`, unless the operator explicitly supplies `--allow-no-token`.

A wallet never starts with less than it was given (#800). Settings may stand
in a `.env` file, one `NAME=value` a line, in the directory the command runs in
(else the nearest above it); a variable already in the environment keeps its
value there. The file is read whole before any of it is taken:

- Write a value that holds a space, `"`, `$`, `#` or JSON in single quotes, and
  one that holds `'` in double quotes (`"John's"`, with `\$` for a `$`):
  `NOTE='the shop wallet'`. A note is a line that starts with `#`.
- A file that exists and cannot be read whole (a line that cannot be parsed, a
  quote left open, a file that cannot be opened) stops every command, naming the
  file and the line's number, never the line's text, and no setting is taken
  from it. `init` alone runs: it writes the file and opens none, and neither
  do `--help` and `--version`. No file at all is no fault.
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
  `TAAL_API_KEY`, `MAIN_TAAL_API_KEY`, `AUTH_TOKEN`, `BIND_ADDR` and `RELAY_URL`
  that differs from the process's value refuses the fleet; a line for any other
  setting (`SPEND_DEPTH`, `ALLOWED_ORIGINS`, `TLS_CERT_PATH`) is not taken, and
  the start names the file and the setting in a warning
  (`fleet_seat_setting_not_taken`).
- A variable the wallet or the relay reads whose value is not valid UTF-8 is
  refused by name.

The server's access ([src/server/browser_gate.rs](src/server/browser_gate.rs),
0.18.13, advisory GHSA-v9v8-f47p-46f8):

| variable | effect |
|---|---|
| `AUTH_TOKEN` | the bearer token. Set, every route but `POST /arc-callback` asks `Authorization: Bearer <token>`, and a caller that sends it is answered from any origin, the cross-origin headers included. Unset, the wallet answers a program (a call with none of a browser's marks) and a web page only from a host `ALLOWED_ORIGINS` lists. A bind beyond loopback needs it, or `--allow-no-token` |
| `ALLOWED_ORIGINS` | with no bearer token set, the hosts whose web pages the wallet answers: comma-separated, each a host with an optional port and no scheme (`app.example`, `localhost:5173`, `127.0.0.1`), read in any case; an entry answers every port of its host, over `http` and `https` alike. An entry with a scheme, credentials, a path, a query or a fragment refuses the start, naming the rule. Unset or blank lists none. A page of another host gets 403 `ORIGIN_NOT_ALLOWED` and no cross-origin header. On a loopback bind a request addressed to a host name other than `localhost` or a listed host is 403 `HOST_NOT_ALLOWED`, a name ending in `.localhost` among them unless it is listed (an address such as `127.0.0.1` or `[::1]` is answered). Under `serve-fleet`, set it in the process's environment: a seat's `.env` line is not read. On this line the list governs a browser's calls alone; on the 0.19 line, from 0.19.0-beta.7, it governs every caller |
| `BIND_ADDR` | the address to bind, `127.0.0.1` by default |

`CHAINTRACKS_URL` selects the header service. With `CHAINTRACKS_URL=off` there
is no chain tracker: no merkle proof is stored and no payment is accepted, so
`fund`, `receive`, `sync`, `split` and `gift-claim` refuse by name. From 0.18.9
`internalizeAction` refuses a payment spending a coin mined before Genesis as
not judged (bsv-wallet-toolbox-rs 0.13.7), so `split` does not spend a coin
whose spend that door would refuse so, and `gift-claim` refuses such a claim:
each by name, before anything is posted. Broadcaster callbacks and status
feeds are hints until their evidence is checked. Configuration and defaults
are defined in [src](src); [GIFT.md](GIFT.md) documents gift flows and limits.

The explorers ([src/services_env.rs](src/services_env.rs), 0.17.0):

| variable | effect |
|---|---|
| `WOC_API_KEY` | WhatsOnChain key, sent as `woc-api-key` and `Authorization: Bearer`; optional |
| `BITAILS_API_KEY` | Bitails key; optional |
| `BANANABLOCKS_BASE` | BananaBlocks API base: unset is the chain's default (`https://bananablocks.com/api/v1`, `https://test.bananablocks.com/api/v1`), empty turns the rung off, a URL moves it; BananaBlocks takes no key and paces itself at 60 requests a minute |

The broadcaster ([src/services_env.rs](src/services_env.rs), #300; the owner's
word of 2026-10-27: "arc is old af... we use arcade now for everyting"):

| variable | effect |
|---|---|
| `ARC_MODE` | `arcade` by default (unset, blank, or `arcade` in any case): Arcade V2, EF-only submits, its SSE status stream and push proofs. A blank value is unset, so a blank `ARC_MODE=` line in a `.env` is Arcade (or `ARCADE` decides). `classic` (any case) is the toolbox's classic ARC ladder and is deprecated ("arc is just deprecated, arcade is the standard", the owner's wording of 2026-10-27): kept for the hermetic stub until #299, never a default or a failover. Any other value is refused by name before any command runs |
| `ARCADE` | the older switch, read when `ARC_MODE` is unset: `1`, `true` or `yes` is Arcade, `0`, `false` or `no` is classic, any other value refused by name |
| `ARC_URL` | in Arcade mode the Arcade endpoint (default the toolbox's `ARCADE_V2_MAINNET`; blank is unset). There is no testnet Arcade default: a `--testnet` wallet in Arcade mode without `ARC_URL` is refused by name ("no testnet Arcade default; set ARC_URL (or ARC_MODE=classic, deprecated)"), never pointed at mainnet Arcade. In classic mode the ARC URL (default the chain's TAAL ARC) |
| `TAAL_API_KEY`, `MAIN_TAAL_API_KEY` | deprecated: classic mode only (`Authorization: Bearer <key>`, raw `Authorization: <key>`); in Arcade mode a set key is unused and logged once at warn (the toolbox's TAAL provider posts unauthenticated until toolbox #317) |

The postBeef ladder in Arcade mode, as the code builds it, is four rungs in
this order: ArcadeV2, TaalArcBeef (the toolbox's classic TAAL provider, pointed
at TAAL's ARC and posting unauthenticated until toolbox #317 drops it),
Bitails, WhatsOnChain. GorillaPool's ARC is never a rung, in either mode (the
keeper's reading: a rung of no gate and no courier); BananaBlocks keeps its
explorer rung, which is not ARC. Classic mode (deprecated) is TaalArcBeef
(TAAL's ARC, or `ARC_URL`), Bitails, WhatsOnChain. At start the
services build logs the ladder once at info: marker `post_beef_ladder`, `mode`,
`broadcaster`, `providers`.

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
when it begins and then once an hour until a pull is answered. A
`RELAY_ADMIN_TOKEN` under 16 characters is
refused at the relay's start.

The relay's settings are read once at its start and its start line shows each
bound. A malformed bound is refused naming it; a `RELAY_PORT` or a `BIND_ADDR`
that does not parse reads as its default:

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

`daemon` holds the header service's chain-event feed
([src/chain_feed.rs](src/chain_feed.rs)); the source is `CHAINTRACKS_URL`
(required, no default; `off` has no feed). On start it replays from its stored
cursor (0 at birth) through `GET /events?since=<cursor>` until `hasMore` is
false, then holds `GET /events/stream?since=<cursor>`. Every envelope goes
through the tracker's decoder and `Tracker::on_chain` with the new branch's
headers. A reorg names the transactions mined at or above its fork height, and
the tracker rechecks each by its stored proof's root against the active header
at its height (bsv-tracker 0.7.0, the stack's ruling (5) of 2026-10-20): the
same root, the word stands and nothing is fetched; a root that is gone, the
word is `stale` with the re-ask `reorg@<forkHeight>`, the only word the pass
asks a proof for; a height where the header service still answers a header
the reorg deactivated has no answer, so the word stands suspect with the
re-ask `recheck` until the next tip. A fork or a split marks them suspect and
moves no word; a tip or a resolved split rechecks the marked ones against the
headers; a freeze writes its outpoint to the frozen record,
`frozen_outpoints` (txid, vout, the envelope's cursor, when), which the spend
guard reads (never offered; nothing here clears a row, the charter's R6). The
cursor is stored after each delivery, in the same transaction as the tracker's
rows (`tracker_meta`, `feed_cursor`). The status object `GET /chain-feed`
serves (`status`: its `cursor`, `delivered`, `updatedAt`) is rewritten after
every delivery (N = 1), while replaying and while following, so `status.cursor`
equals the top-level `cursor` once the delivery's write lands.

A decode fault, a cursor ahead of the journal (409 `cursorAhead`), an
`event: error` from the feed or a refused request stops the loop at its
cursor, with no skip; the fault is in the daemon's status, `GET /chain-feed`
(`status.fault`: its kind, the cursor it stopped at, the offending cursor, the
text), with `frozenCount`, the outpoints in the frozen record. A restart resumes from the stored cursor. A stream that ends without an
error event reconnects: the page from the cursor, then the stream with
`Last-Event-ID`.

Load: one outbound stream per daemon, plus one page request per reconnect
(more only while the journal says `hasMore`). The daemon runs nothing periodic
of its own for the feed; a transport failure is retried after a pause that
doubles from one second to five minutes. Headers are read beyond the feed
only when an envelope names a tracked transaction.

## The tracker pass

`serve`, `daemon` (and each tenant of `serve-fleet`, with or without
`--daemon`) run the same served pass
([src/broadcast_reconcile.rs](src/broadcast_reconcile.rs),
`run_served_pass`) every `BROADCAST_RECONCILE_INTERVAL_SECS` (default 60, at least 5;
`BROADCAST_RECONCILE=0` turns it off): the tracker's pass, the poisoned-chain
sweep and the spend guard. The sweep retires a failed transaction's unproven
descendants; it reads no chain index, so a broadcaster's `rejected` row in the
broadcast memory is a hint, kept on record, and retires nothing. A transaction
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
four of them, through the toolbox's couriers, below), a re-announce to the
broadcasters at a lock time, the follow-up of a `stale` word (below), and the
sweep's re-check of an input held locked past its due time.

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
pass. Under `daemon` the follow-up is the toolbox's monitor's (its reorg and
review tasks demote the proof and re-ask the courier once, toolbox 0.10.0
`reask_lost_proof`) and the pass marks the episode `monitor` and makes no read
of its own; under `serve` and `tracker-tick`, which run no monitor, it is the
pass's. A coin whose creator is `stale`, and the status of the action that
spent into it, are the toolbox's door: at toolbox 0.10.0 a proof whose root
moved is demoted, the action is `unproven` again and `actions` prints it as
"confirming", its inputs stay allocated to it, its change stays spendable as an
unproven creator's is, and nothing is released or failed.

Every creator of a coin we hold gets a row (the stack's wallet charter,
section 0: "About a transaction it believes only the tracker's word: each
action hosts one tracker state"). An `unproven` or `sending` transaction of
the wallet is adopted at `built`. A `completed` transaction with a stored proof
(`proven_tx_id` set; the toolbox's monitor proved it before the tracker did) that creates a coin
we hold and has no row is adopted by replaying its stored path against the
headers of the moment, as the spend guard replays it: the row's word is
`mined(h)` with that path as its evidence when the header at h carries the
root, else the row has no word and the pending re-ask `proofFailed`, run by the
next pass. A header the service could not give adopts nothing that pass; the
toolbox's rows are never written; at most 100 such creators per pass. A creator
the toolbox moves to `completed` while a row exists keeps its row. So
`GET /tx/{txid}` answers for every coin the wallet holds.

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
Two settings:

- `SPEND_DEPTH` (default 1, and the floor: a smaller number reads as 1): the
  depth the block holding a coin's transaction must reach, checked against the
  header service's headers of the moment; the tip is depth 1. The stack's
  wallet charter **R3 (b)**: the spend depth is the host's parameter, 1 the
  floor.
- `SPEND_OWN_CHANGE` (default `1`; `0` turns it off): offer our own change
  (`made`: a transaction this wallet created and signed) whose transaction has
  no block yet. The charter's **R1 (b)**: the one rule a host may name for a
  coin whose creator is not yet mined is for its own change. A received coin
  (`internalizeAction`, any counterparty's payment) with no proof is never
  offered under any host setting. Here the guard departs from the reference
  toolbox, which spends unproven coins whoever made them.

One word per action, never a setting: `allowPending: "received"` in the
served `/createAction` body (beside `options`; absent or any other value is
off), or `--allow-pending received` on `send`, `drain`, `split` and
`gift-send`. The charter's **R1 (d)** (the owner's ruling of 2026-10-18):
under it, and only for that action, a received coin whose transaction has no
block yet is offered; its body was checked at internalize (the toolbox refuses
an incomplete ancestry and checks every proof it carries against the header
service), so the one word trusted is the sender's broadcast. Its cost: if the
sender double-spends, this action becomes `conflicted` and the coins of ours
it spent are lost with it, though nothing of ours was ever lost in fact. The
action carries the word as its label, `spend-gate:received-pending`, which the
toolbox writes with the action in its one transaction (the gate writes nothing
after the call), and `actions` and `/listActions` show it as `underRule:
"received-pending"`. A template made for deferred signing (`signAndProcess:
false`) carries the label from its creation through `signAction`; an aborted
template keeps it. The label is the gate's alone: a caller's own
`spend-gate:received-pending` (in any case) is stripped from `createAction`'s
and `internalizeAction`'s labels, so it grants nothing. From 0.18.8 the action
under the word also carries the toolbox's label `underReceivedRule`
(bsv-wallet-toolbox-rs 0.13.5's received-coin rule, without which its selection
passes over a received coin whose transaction has no proof), stripped from a
caller's labels in any spelling the toolbox reads as it, so without the word
neither label is passed, with one case: a received coin the gate reads as mined
at its depth while the toolbox has not yet completed its transaction is spent
as before, and its action carries `underReceivedRule` alone. The records a 0.15
store made (`spend_gate_actions`) keep answering. There is no environment
variable for it.

The word may name the coins it reaches (0.18.0, #63, from LOW's fleet: a
funder that just paid a seat can vouch for that coin and not for a payout
the seat received from elsewhere): `allowPending: {"received": ["txid:vout",
...]}` in the served body, or `--allow-pending received --coin txid:vout`
(repeatable; `txid.vout` as the listings print it is taken too) on the
commands. Only the named received coins are offered under the word; every
other received unproven coin is held as without it, with the reason
`received, no proof; not named under allowPending: received`; the action
carries the same label. A named coin that is not a received coin this wallet
could spend under the word (not one of its coins, its own change, a coin
another action consumed, a `nosend`) refuses the call before anything is
read, `400 VALIDATION_ERROR` naming the coin and why; a named coin already
mined is offered as any mined coin (the word is moot for it, not wrong). An
empty list is off; an object of another shape is the caller's 400; the
string form `"received"` stays every received coin. The scope narrows what
the word reaches and never widens it. The MCP tool `create_action` carries
the string form only.

A coin whose transaction is `stale`, `rejected`, `conflicted` or `abandoned`
is never offered; a coin whose creator is `mined` at or above the
`forkHeight` of a `split` the feed delivered is held until that split's
`splitResolved` (the open splits are kept in `tracker_meta`, `open_splits`,
written in the delivery's transaction; the scenario
`tracker-split-observation-writes-no-word.md` column 4), with the reason
`suspect: a fork or an unresolved split at or below its height`; a frozen coin is never offered, and a coin a live action of ours
consumed is spent: an input of that action, never a hold that clears. Coins a caller names (`createAction`'s `inputs`,
`respend`'s exact inputs) pass the same judgment; a named coin the guard would
hold refuses the action, `403 INPUT_NOT_OFFERED` with the same `held` list (an
outpoint that is not one of the wallet's coins is left to the toolbox).
When no offered coin covers the action, the refusal lists every coin held
back: its outpoint, the word, the origin (`made` or `received`), its age in
minutes since the wallet learned of it, and why (`depth 1: 0 blocks`,
`received, no proof; offered under allowPending: received`,
`own change, SPEND_OWN_CHANGE=0`, `spent by <txid> (unproven)`, `frozen: never offered`).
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
as held on the service, no verdict on the coin (0.18.0, #59, seen on the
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

## The served answers

A refused call answers `{"code", "message"}` (the gate's refusals add
`offeredSatoshis` and `held`), with the status by the error's class:

| status | `code` | when |
|---|---|---|
| 400 | `VALIDATION_ERROR`, `INVALID_BEEF`, `ERROR` | the caller's request (`Validation error:`, `Invalid argument:`; `Invalid BEEF at byte N`) |
| 401 | `AUTHENTICATION_REQUIRED` | `Authentication required`, `Invalid identity key:` |
| 402 | `INSUFFICIENT_FUNDS` | no offered coin covers the action; `held` lists every coin held back |
| 403 | `ACCESS_DENIED`, `INPUT_NOT_OFFERED` | `Access denied:`; a named input the spend guard would hold |
| 404 | `NOT_FOUND` | `Entity not found:` |
| 409 | `CONFLICT` | `Duplicate entity:`, `Invalid operation:` |
| 409 | `UNSPENDABLE_COIN` | the wallet's own coin covered the action but its stored ancestry is incomplete (`Unspendable coin: <txid.vout>: ...`); the body names it under `coin`. Not the caller's fault and not a shortfall |
| 500 | `INTERNAL_ERROR` | `Storage error:` (the spend gate's and guard's own faults: `Storage error: spend gate: ...`), `Database error:`, `Internal error:` |
| 501 | `SEND_WITH_NOT_SUPPORTED` | a `createAction` naming a non-empty `sendWith` or `noSendChange` (#147), refused before anything is built, stored or posted, the prepared action left reserved for its owner's `abortAction` (at the command line `bsv-wallet abort-action <txid>`, #673) |
| 502 | `SERVICE_ERROR`, `BROADCAST_REJECTED` | `Service error:`, `Network error:`, `Broadcast failed:`; a broadcast no broadcaster took, retired |
| 503 | `STORE_BUSY` | the store busy (#44, beside bsv-low #828): body `{"code":"STORE_BUSY","message":"<the error>"}`, header `Retry-After: 1` |
| 503 | `HEADERS_UNAVAILABLE` | "could not verify now" (#59): the header service did not answer, twice, for coins that could have covered the action (or for every named input); body the refusal's (`message` naming the service's error, `offeredSatoshis`, `held`), header `Retry-After: 2`. Nothing written, built, locked or posted |

`503 STORE_BUSY` is answered by the error's type, never its words: the
toolbox's `WalletBusy` from a wallet door, or a read or write of the spend
gate or guard before the door that hit SQLite's busy (code 5, 517 included) or
the writer's acquire ceiling (a reader's pool timeout is a plain storage
fault, 500). It is answered only when nothing was written, built, locked or
posted by the call: repeat the same call after `Retry-After`. The other half
of the rule: once a call has posted its transaction, a store fault after the
post is never the call's error. The answer is the post's truth with its txid,
and the fault is logged with a marker: the served `createAction`'s follow-up
writes (`post_broadcast_follow_up_write_failed`), `respend`'s status write,
guard and request read (`post_broadcast_status_write_failed`,
`post_broadcast_guard_failed`, `post_broadcast_request_read_failed`), and
`split`'s self-internalize (`post_broadcast_split_internalize_failed`, which
adds `"selfInternalized": false` under `--json`). The word `STORE_BUSY` is in
no 4xx body. Under
`--json`, `send`, `drain`, `split` and `gift-send` print the same body and
exit 1. CORS: to a caller with the bearer token, or with no bearer token set
to a page of a host `ALLOWED_ORIGINS` lists, `Access-Control-Expose-Headers`
carries `Retry-After`, so that browser caller can read it.

## One transaction's word

`GET /tx/{txid}` (behind the same bearer as `/chain-feed`) serves the
tracker's stored word for one transaction: `{txid, word, height, reask,
evidence}`, where `evidence` is, for `mined`, the stored proof's `root` and
`height` (the toolbox's `proven_txs`), else `null`; 404 when the tracker holds
no word for it. A `stale` word adds `tier`, the word its hints give
(`announced` or `seen`: its status before the proof, which an app reads as
"confirming"), and its `reask` is the one the reorg left (`reorg@900`). A view; nothing is decided from it. The MCP tool `tx_word`
reads it.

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

The CLI's sites:

| site | what it asks, and when |
|---|---|
| `src/broadcast_verify.rs` (C1) | WhatsOnChain `GET /tx/hash/{txid}`, Bitails `GET /tx/{txid}`, BananaBlocks `GET /tx/{txid}` (through the toolbox's provider; its `mined` is chain evidence, its `known` a presence word read as a broadcaster's `SEEN`, never a proof or chain evidence, and its 404 a gap, never an absence vote): after a send, whether the network holds what a broadcaster took. The start rotates; a `mined` from any index outranks BananaBlocks' `known`; absence is WhatsOnChain's and Bitails' clean 404s both, which a `known` does not stand against; the report names the index that answered (`chain_index_by`) |
| `src/explorers.rs` (C2) | `receive`, a payment's BEEF no store of ours holds: WhatsOnChain `GET /tx/{txid}/beef`, then BananaBlocks `GET /tx/{txid}/hex` (bytes that hash to the txid) with the proof the wallet's services checked against the header service, then the toolbox's `get_beef`. A fault (a 429, a closed rung, bytes that do not hash, no checked proof) moves to the next courier at once. The WhatsOnChain rung passes the toolbox WhatsOnChain provider's own gate and the BananaBlocks rung is the toolbox's provider, so the CLI and the toolbox's ladders spend one budget per host and a 429 either meets closes that host for both until Retry-After passes |
| `src/commands/sync.rs` (C4) | a chain scan for payments to our deposit address nobody handed us, through the toolbox's `get_utxo_leads` with the deposit script itself (WhatsOnChain and Bitails by the script's hash, BananaBlocks by the deposit address); `sync` only, by hand. A lead is discovery, not a verdict: one explorer's list is enough to look, the union of every answering explorer's list is the fullest look, and each lead is received only after its bytes hash to its txid and its proof meets the header service. An empty set is every answering explorer's empty list; no answer at all is "could not look", an error. Each explorer's list is read page by page, at most 10 pages of 1000 (the toolbox's `LEAD_PAGES_MAX`); a list cut short (the cap, or a later page it could not read) is still a list, its leads received as any other, and the sync names it (`unspent_partial`, "N explorers answered (M cut short)"). When every answering list was cut short the summary says the sync was not a full look: an output past the cap is reached by a later sync only if the explorers' ordering brings it into the pages read, which nothing promises. An outpoint of ours missing from the leads, a cut-short list's included, is only a question for the spend probe, never "spent" |
| `src/commands/cleanup_abandoned.rs` (C7) | who spent an outpoint: one call to toolbox 0.13.1's `is_utxo_with_spender` (#196). Its ladder asks WhatsOnChain, BananaBlocks and Bitails for the unspent set (two clean answers needed), and binds a spender from WhatsOnChain `/tx/{txid}/{vout}/spent` or BananaBlocks `/txo/{txid}/{vout}` by its own bytes. One ladder pass per outpoint: four explorer requests in the bound-spender witness with or without the header service, plus a proof and header when needed. Without the header service this costs four rather than 0.13.0's two; bytes still name the spender with `confirmed: false`. An unreadable or unbound name is `(Unknown, None)`, never an unspent hint (#96). Only a checked merkle proof sets `confirmed: true`; only `UnspentHint` under our stored script releases. The CLI asks no spender route of its own. Called by `cleanup-abandoned`, `reconcile-outputs`, the daemon's sweep and `sync --reconcile-spent` |
| the toolbox's monitor, `check_for_proofs` (`daemon` only) | the monitor's own proof backstop, not the tracker's path: on each new header (and a two-hour fallback) it asks the status providers about every unproven transaction, then a merkle path for each one called mined, from Arcade when configured, then WhatsOnChain, then Bitails; the path is checked against the header service before it is stored. Each proof it stores is logged at info with the provider that served it: marker `proof_backstop_provider`, `provider`, `txid`, `height` ([src/backstop_log.rs](src/backstop_log.rs)); `status-answer` when the status answer carried the proof. No setting turns its explorer providers off (toolbox 0.9.0 `ServicesOptions` has none; `BREAK_GLASS_EXPLORER_HEADERS` governs headers only) |
| the tracker's re-ask (`Courier`, every served pass) | a merkle path for one named transaction whose re-ask is due, through the same toolbox couriers (Arcade, then WhatsOnChain, then Bitails), checked by the tracker against the header service |

## Deliberate respend

`respend` is the host's explicit choice to build and post a competing spend
from a previously announced transaction's reserved inputs. It does not retire
the original transaction or make its inputs spendable. The original remains
tracked until the competitor's checked proof establishes the conflict.

[src/respend.rs](src/respend.rs) refuses when a current status source still
holds the original, when a configured or previously accepting source cannot
answer, when no broadcaster ever took it, or when it already has proof or a
terminal word. It also refuses missing or invalid ancestry, inputs that are
not the wallet's reserved P2PKH outputs, changed reservations, insufficient
fee coverage, and an already tracked replacement. Silence must be established;
an unavailable source is not silence. A refused post of the replacement is
still a retryable hint.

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

`balance` counts neither the coins a prepared action holds nor its change:
the change is not counted until the action is sent. While one is prepared the
balance reads lower by the whole of the coins it holds; after the abort it
reads the freed coins again.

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

## Build and gate

```sh
cargo build --locked
cargo fmt --all -- --check
```

[.github/workflows/ci.yml](.github/workflows/ci.yml) runs exactly the
required set on every pull request and every push to main or beta (the owner's
word of 2026-10-27): workspace tests, formatting, clippy, the Linux release
build, the status/covenant vector checks, `deny` and `locks`. The measurements
run on `workflow_dispatch` and once before a tag, each with its own badge above:
[nightly.yml](.github/workflows/nightly.yml) (the mutation score and the fuzz
hours) and [build-macos.yml](.github/workflows/build-macos.yml); beta also
carries bench.yml and differential.yml. A run a newer push cancels is never a
red. [tests](tests) contains the HTTP and
tracker integration witnesses; local fixture tests are not live-wallet proof.
Dependabot moves the stack's crates daily at 18:00Z under
[.github/dependabot.yml](.github/dependabot.yml).

## Records and releases

[RELEASING.md](RELEASING.md) defines the machine gate and release publication.
[CHANGELOG.md](CHANGELOG.md) records changes and
[docs/reading-a-balance.md](docs/reading-a-balance.md) explains balance evidence.
Licensed under [MIT](LICENSE).
