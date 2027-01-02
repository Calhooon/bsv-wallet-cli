# The wire fixtures (#69)

`tests/wire/` holds one JSON file per served call and per refusal body: the request as sent and the response as served (status, the headers that are part of the contract, the body), and `MANIFEST.json`, the list of every fixture the recorder wrote (`fixtures`) with a note beside each fixture whose answer needs a reason (`notes`). What one fixture shows is said there, not on this page. `cargo test --test wire` replays every file the manifest names against the router and fails on any byte of difference after normalization, printing a line diff. The corpus is the contract of the served shape that MetaNet Client compatibility rests on: a refactor shows zero diff; a behavior change changes a fixture, and a reviewer sees the change in the fixture.

A refusal fixture names the status, the reference's class, the offset and reason where present, and what is stored; the exact sentence belongs to the toolbox and follows the reference's words (#290). The toolbox's dependents gate sets `WIRE_TEXT_DIFF=report`: a difference only in the top-level JSON `message` string prints one line `TEXT-DIFF: <fixture file name> <expected message> <actual message>`, with both messages JSON-quoted, and counts as replayed; the summary counts reported fixtures. Status, contract headers, `code`, every other field and key order remain strict, including later rows that read stored state; the internalize row's noted offset and script reason remain exact even inside its message. `response.text` bodies never receive this exception. The fresh-recording test uses the same comparison, keeping every other file byte strict. Unset is strict, any value other than `report` (including empty) is refused by name, and combining it with `WIRE_RECORD=1` is refused before recording. Our own CI stays byte for byte; a reported row is re-recorded at the next pin. The knob lives only in `tests/wire.rs`: the consumers' recordings and `wire_consumers` stay strict, despite sharing capture and normalization machinery.

`tests/wire_consumers/` is the sibling corpus: the calls each consumer of this binary sends, one directory a consumer, replayed by `cargo test --test wire_consumers` in the same fixture format with three fields of its own (`consumer`, `call`, `source`). [DEPENDENTS.md](DEPENDENTS.md) names the consumers.

## References, at pins

The field names are BRC-100 at `5119a9b` (2026-10-19), the line's pin of record: `git -C ~/bsv/brcs show 5119a9b:wallet/0100.md`. Its `listOutputs` module views admit a decimal-string balance and `spendable: false`; this corpus records the ordinary basket view. `internalizeAction`'s 1,000-byte instruction bound holds (fixture 123); `createAction`'s output instructions are unbounded. The pin's varint changes are binary-wire changes and do not cross this JSON server.

## Reading a fixture

```json
{
  "world": "fresh",
  "request": {
    "method": "POST",
    "path": "/encrypt",
    "headers": { "origin": "http://wire.test" },
    "json": { "protocolID": [2, "wire test"], "keyID": "1", "counterparty": "02...", "plaintext": [119, 105, 114, 101] }
  },
  "response": {
    "status": 200,
    "headers": { "content-type": "application/json", "access-control-allow-origin": "http://wire.test", ... },
    "json": { "ciphertext": "<bytes:52>" }
  }
}
```

- **`world`**: the wallet and the server config the request is served from. Each world is built once per run from its name alone (`World::build` in `tests/wire_harness/worlds.rs`); a fixture naming any other world fails the run before a world is built, naming the file and the world. The names are `WORLDS` in `tests/wire_harness/world_names.rs`.

  | world | what it is |
  |---|---|
  | `fresh` | an empty wallet, no bearer, the header stub up (tip 900010) |
  | `certificate-privacy` | an empty wallet whose only certificate carries the field and master key for the empty-disclosure witness (rows 158 to 160); kept apart from the other certificate rows because the toolbox's certificate lookup takes a page of two before matching the serial |
  | `auth` | `fresh` behind a bearer token |
  | `callback` | `fresh` with an ARC callback token |
  | `tracked` | the tracker's words for a mined and a pending transaction, and one coin the chain feed froze |
  | `received` | one received coin, its creator mined at 900000 by a stored one-leaf proof, its raw transaction not stored |
  | `headers-down` | `received`, the header service answering 500 |
  | `broken` | `fresh` with the `outputs` table dropped (a store fault) |
  | `broken-host` | `fresh` with the tracker's rows unreadable: a feed status that is not JSON, a states table without its columns |
  | `busy` | a file store whose write lock another connection holds |
  | `busy-read` | a file store no reader can open: opened on SQLite's dotfile locking (no shared memory, so no WAL), its one lock held by another connection; carries the callback token and covers `abortAction`, `GET /chain-feed`, `GET /tx/{txid}` and `POST /arc-callback` answering 503 `STORE_BUSY` with `Retry-After: 1` |
  | `funded` | four mined coins the wallet can sign for (50,000, 40,000, 30,000, 20,000 sats, each a one-leaf block of its own that the header stub answers); the mined parents of the payments from a fixed stranger key and of a puzzle coin (`OP_1 OP_EQUAL`), whose blocks the header stub answers too (among them a parent at 600,000, before Genesis, and the held spend of rows 286 to 288, mined at 899,887; #634); and a local ARC that takes every post |
  | `pin-spend` | `funded`'s coins and its local ARC, and a stored puzzle coin the caller unlocks: an unsigned template declares its unlocking script's length, and `signAction` holds the spend to it (rows 143 to 146) |
  | `review-race` | `pin-spend`'s rows with no broadcaster, and a header stub that takes the puzzle coin for another transaction while the gate reads its headers, so the toolbox must find the competing spend under its own write transaction (rows 147 and 148) |
  | `named-change` | one completed made change coin, offered under `SPEND_OWN_CHANGE=1`; the other worlds seed incoming coins and their spends make no change |
  | `abort-unproven` | one unproven coin of our own change (50,000 sats), where `abortAction` refuses a transaction whose status records an acceptance (row 124) |
  | `tracker-fault` | an empty wallet whose chain tracker answers every root check with a typed transport fault (status 503), so `internalizeAction` answers 502 `SERVICE_ERROR`, never a verdict (row 169) |
  | `trusted` | `fresh` whose wallet reads `TRUST_SETTINGS` through the CLI's typed config, naming the harness certificate's certifier (#331), and holds that certificate |
  | `stranger` | `trusted`'s certificate under settings naming another certifier |
  | `pages` | `fresh`, where a page the seed does not list is asked per power (#414 L5b): its held calls and the owner's answers, kept apart so no owner's-door fixture's rows move |
  | `shutdown` | `fresh`, whose server shuts down while a page's call is held (#414 L5b); it stays shut |
  | `spending` | `funded`'s four coins and its local ARC, where a page the seed does not list spends under the spending power (#414 L6): held, answered `once`, granted with a ceiling, past the ceiling held as a renewal; kept apart so no funded fixture's coins move |
  | `internalize` | `funded`'s four coins and its local ARC, and two outputs as an earlier release's basket insertion into `default` left them (`custom`, not change; written with an SQL update, as the toolbox's own test reproduces them), where the toolbox's two `internalizeAction` rules are served (rows 222 to 250), and the door of the toolbox's 0.14.0-beta.8.1 (rows 255 to 266), and the strip at `createAction` seen in a spend of its 40,000-sat completed coin (rows 282 and 283, #627); kept apart so its listings show only what those rows stored |
  | `internalize-held` | two change rows of the default basket with their derivation, written by SQL as `internalize`'s are, each a row the toolbox's 0.14.0-beta.8 `### Hosts` names: one with another `provided_by` and `purpose` than `storage` and `change`, one whose script is not the P2PKH of its derived key (rows 251 to 254); kept apart so `internalize`'s listings do not move |
  | `internalize-untaken` | `internalize`'s rows with no broadcaster to reach (a closed local port, the network sealed), so a payment taken in is held (rows 312 to 316, and its coin named at `createAction`, rows 320 and 321) |
  | `internalize-beside` | an empty wallet whose store takes a proof up to 899,870 alone, and a header stub that answers the blocks of two transactions that spend one coin, at 899,870 and 899,871: the first is taken by its proof, the payment beside it is held (rows 327 and 328, #746); and a coin's maker and its first spender, at 899,860 and 899,861 (rows 329 to 331) |
  | `received-rule` | `RECEIVED_TAKE=nodeCounted`; no coin of its own (the basket wanting none, so an exact spend makes no change), the stranger's payments' parents seeded, and a local ARC; its coins are the two received payments rows 272 and 273 take in through the toolbox's own `internalizeAction` (purpose `receive`, unproven), the coins the toolbox's received-coin rule reaches (rows 272 to 281, #627); kept apart so no other world's coins or listings move |
  | `received-default` | `received-rule`'s rows with `RECEIVED_TAKE` unset: a received payment no block holds is spent with no word (rows 324 to 326, #746) |
  | `not-spendable` | one mined coin the wallet can sign for (50,000 sats, a one-leaf block of its own that the header stub answers), then marked `spendable = 0` with no spender by an SQL update, the record `reconcile-outputs --execute`, `cleanup-abandoned --execute` and the spend guard write for a coin never to be selected; no broadcaster (a closed port); row 291 (#646) |
  | `failed-creator` | one output of a payment of ours that failed (50,000 sats, no proof), kept in the basket `kept`; row 322 (#746) |
  | `refusal-held` | one mined coin (40,000 sats, a one-leaf block of its own that the header stub answers) spent by our refused payment `7a..7a` (`sending`, its request `unsent`, the tracker's word `built`), whose refusal hold is open (road `daemon`, opened at a fixed hour), then the coin's column flipped back to spendable with no spender; rows 301 to 303 and 305 (the hold default) |
  | `one-offered` | no coin of its own, a local ARC that takes every post, and a mined transaction that spends a stranger's coin; two payments that spend another coin are brought to it, and an action over each coin, and one that names a coin made of each (rows 332 to 335, 337 and 338, #746) |
  | `one-offered-proof-gone` | the same, with a payment, its mined child and an action built on the child, the child's block replaced since; row 336 (#746) |
  | `payment-fails` | `one-offered`'s header stub and local ARC, and a received payment that reads `failed` from the moment an unsigned action is written over it (a trigger); rows 339 and 340 (#746) |
  | `failed-here` | `one-offered`'s header stub and local ARC, a payment that reads `failed` and is in a block, and a received one whose stored bytes are another transaction's; rows 341 and 342 (#746) |
  | `broken-holds` | `fresh` with the refusal hold's two tables there to read and keeping none of the columns the read asks, so `GET /health` answers 500 `ERR_HEALTH` (row 306) |

- **Order**: files run in name order, and the fixtures of one world share it, so a later file may read what an earlier one left (a certificate acquired, then listed; a template built, then signed or aborted). The permission audit is the process's, so `/permission-audit` lists every audited call of the files before it, in every world.
- **`request.json`** is sent as its compact bytes with `content-type: application/json`; **`request.raw`** is sent byte for byte (a malformed body); **`request.fill`** is a body of that many spaces (an oversized one; the file carries the count, not the megabyte).
- **`request.bind`**: a value of `request.json` that comes from an earlier fixture's served body in the same run. The toolbox draws a signable transaction's `reference` at random, so the fixture that signs or aborts it cannot carry the reference: its `json` carries `<bound>` there, and `bind` maps the JSON pointer in the request (`/reference`) to the file and the pointer it is read from (`096-createAction.templateToAbort.json`, `/signableTransaction/reference`). The recorder and the replay resolve it the same way, from the body that file was served; a bind to a file not served yet, or to a pointer its body lacks, is a failure naming both.
- **`owner`** (#414 L5b): the owner's act around the request, performed through the store module as the CLI does it (`tests/wire_harness/owner.rs`): `before`, grants and revokes written first (`{"grant": {"originator", "kind", "key", "expiry"}}`, `{"revoke": {...}}`); `holding`, calls sent first and held, their answers not recorded, each denied once the request is answered (the cap's fixture); `spent`, one call sent `times` times first, each answered 200 and not recorded (the open doors' bound's fixtures, #541: the allowance spent, so the request is the call past it; every world serves the bound on a clock that stands still, `OpenBounds::stopped`, so the refusal and its `Retry-After` never depend on how fast the spent calls ran); `after_ms` and `answer`, every open row answered `grant`, `once` or `deny`, or the server shut down (`shutdown`), once the request's call is held and that many milliseconds have passed; `amount` is a spending grant's ceiling (#414 L6). The recorder and the replay perform it the same way.
- **`response.json`** is a JSON body after normalization; **`response.text`** is a body that is not JSON (the framework's own rejections, an unknown route's empty 404, a preflight's empty 200).
- **`response.headers`** keeps `content-type`, `retry-after` and every CORS header: `access-control-allow-origin`, `-allow-credentials`, `-expose-headers`, `vary`, and the preflight's `-allow-methods`, `-allow-headers` and `-max-age` (the server sets no max-age; the fixture shows its absence). The rest is the transport's.
- The recorded JSON keeps the body's own key order: a field moved is a byte changed. Each served JSON body is also checked to be compact JSON in that order, so the comparison is of the body's bytes after normalization.

## What the run judges

The manifest, before any fixture is served: every file `MANIFEST.json` lists must be on disk, every file on disk must be listed, and nothing but `.json` fixtures may sit beside the manifest. A fixture deleted, a fixture added by hand, or a stray file is a failure naming it, not a silent pass.

Beyond the byte comparison, the replay fails when the corpus stops covering:

- each of the 28 BRC-100 calls the router serves,
- the ten host routes (`/permission-audit`, `/permission-audit/reset`, `/chain-feed`, `/tx/{txid}`, `/health`, `/arc-callback`, and the owner's four, `/origins`, `/origins/answer`, `/origins/grant`, `/origins/revoke`, #414),
- every world named above (a world no fixture is served from is a gap),
- every code the server answers with, at its status, at least once. `AppError`'s (`src/server/error.rs`, `APP_CODES`): 400 numeric `5` (`REVIEW_ACTIONS`), 400 `VALIDATION_ERROR`, 400 `ERROR`, 400 `ERR_PERMISSION_DENIED` (the browser gate's denial, #411; a held call the owner denies, a revoked power, an admin-reserved name, a host route a page asks, #414), 402 `INSUFFICIENT_FUNDS` (with `held`), 403 `INPUT_NOT_OFFERED`, 403 `ACCESS_DENIED` (the owner's door's refusal of a page, its preflight and a `Host` beyond loopback, #414), 409 `CONFLICT`, 500 `INTERNAL_ERROR`, 501 `PRIVILEGED_NOT_SUPPORTED` (`privileged: true` on the nine calls that name it, #145, and on `proveCertificate` and a direct `acquireCertificate`, #194), 501 `SEND_WITH_NOT_SUPPORTED` (a `createAction` naming a non-empty `noSendChange`, #147), 502 `SERVICE_ERROR`, 503 `STORE_BUSY` (`Retry-After: 1`), 503 `HEADERS_UNAVAILABLE` (`Retry-After: 2`), 429 `ERR_PERMISSION_PENDING_LIMIT` (`Retry-After: 5`, the held calls' cap, #414), 503 `WALLET_BRIDGE_UNAVAILABLE` (a held call at the server's shutdown, #414) and 429 `ERR_RATE_LIMITED` (the open doors' bound, with `Retry-After`, #541). The router's own (`src/server/mod.rs`, `ROUTER_CODES`): 401 `UNAUTHORIZED`, 404 `CALLBACK_DISABLED`, 404 `NOT_FOUND` (the host's missing transaction word), 400 `BAD_JSON`, 400 `BAD_PAYLOAD`, 413 `TOO_LARGE`, 500 `ERR_CHAIN_FEED`, 500 `ERR_TX_WORD`, 500 `ERR_HEALTH` (`GET /health`'s store fault, row 306). A fixture answering a code this list does not judge is a gap too: the list and the corpus agree in both directions.

`APP_CODES` is typed by hand, but it is checked against the source: `every_app_error_code_is_judged` reads every `(StatusCode::NAME, "CODE")` of `Kind::answer` in `src/server/error.rs`, the one table of the served layer's statuses and codes (#81), and fails unless `APP_CODES` and `UNPRODUCED` together are exactly that set, at the same statuses. A code added to the source with no fixture fails it by name, and so does one gone from the source.

A refusal the toolbox raises carries the reference's class, and the class alone chooses its status and code (`Kind::of_refusal` in `src/server/error.rs`; `every_reference_class_has_a_host_answer` in `src/server/handlers/tests.rs` holds every row). A message's words never choose an answer.

| class (`WalletRefusalClass`) | status | served code |
|---|---|---|
| `UnsupportedAction` | 501 | `NOT_IMPLEMENTED` |
| `InvalidHmac` | 400 | `VALIDATION_ERROR` |
| `InvalidSignature` | 400 | `VALIDATION_ERROR` |
| `ReviewActions` | 400 | the number `5`, in the carrier below |
| `InvalidParameter` | 400 | `VALIDATION_ERROR` |
| `InsufficientFunds` | 402 | `INSUFFICIENT_FUNDS` |
| `AbortRefused` | 409 | `CONFLICT` |
| `NotImplemented` | 501 | `NOT_IMPLEMENTED` |
| `Internal` | 500 | `INTERNAL_ERROR` |
| `InvalidOperation` | 409 | `CONFLICT` |
| `UtxoReviewInconclusive` | 409 | `CONFLICT` |
| `ActionBatchState` | 409 | `CONFLICT` |
| `BroadcastUnavailable` | 502 | `SERVICE_ERROR` |
| `InvalidMerkleRoot` | 400 | `VALIDATION_ERROR` |
| `MissingParameter` | 400 | `VALIDATION_ERROR` |
| `BadRequest` | 400 | `VALIDATION_ERROR` |
| `NetworkChain` | 502 | `SERVICE_ERROR` |
| `Unauthorized` | 403 | `ACCESS_DENIED` |
| `NotActive` | 409 | `CONFLICT` |
| `InvalidPublicKey` | 400 | `VALIDATION_ERROR` |

Beside the table:

- **The review-actions carrier.** `ReviewActions` is served as the reference's `HTTPWalletJSON.ts` serializes it: HTTP 400 with `isError: true`, numeric `code: 5`, `message`, `reviewActionResults` and `sendWithResults`. The optional `txid` (hex), `tx` (byte array) and `noSendChange` (outpoint strings) are omitted when absent. Each review result keeps its competing txids and BEEF; competing BEEF uses the reference's numeric-key byte object. The code census reads numeric as well as string codes.
- **A fault with no class.** A generic `WalletError` keeps its Display and serves 400 `ERROR`. A typed `TransportFault` serves 502 `SERVICE_ERROR`, with no busy promise. The toolbox's typed faults are served by family (`WalletFault`): `Transport` and `Service` 502 `SERVICE_ERROR` (fixture 085), `Storage` and `Internal` 500 `INTERNAL_ERROR` (fixture 089), and a family a later package adds 500.
- **An abort refused on stored acceptance** is the typed `AbortAccepted` record. Its status is its class's (the status guard's `InvalidParameter` 400, the stored-acceptance guard's `InvalidOperation` 409). The record, never the message's words, selects the recovery hint served after the message (fixture 124).
- **An input the stack could not judge** (`TransactionNotJudged`) is answered by its cause: a coin or spend before Genesis 409 `CONFLICT`; the tip, activation heights, source height or work budget 500, which no world reaches.
- **Other folds.** Invalid BEEF is `VALIDATION_ERROR`, and incomplete ancestry `CONFLICT`. A missing or expired sign session is the class `NotImplemented`, which the `signAction` door serves as the caller's 400 `VALIDATION_ERROR`, as `abortAction`'s (#122 item 5, fixture 040). Relinquishing an unknown certificate is the toolbox's `BadRequest`, 400 `VALIDATION_ERROR` (fixture 045).

Two `AppError` codes no in-process world produces, so they are not judged (`UNPRODUCED` in `tests/wire_harness/judge.rs`; a fixture that answers one moves it to `APP_CODES`):

| code | why no world produces it |
|---|---|
| 501 `NOT_IMPLEMENTED` | the reference's `NotImplemented` and `UnsupportedAction` classes. The toolbox at the pin raises one of them at one site, `signAction`'s reference with no pending action (absent or expired), which the door serves as the caller's 400 `VALIDATION_ERROR` since #122 item 5 (fixture 040); the class stays mapped for a package that adds another |
| 502 `BROADCAST_REJECTED` | the host's verdict after the full post-broadcast probe window: no broadcaster took the transaction and an independent chain index says it is absent. The probe asks explorers; the run's proxy refuses every request, which the ladder reads as "could not look", never as absent, so the verdict is not reached in-process |

The framework's own rejections are served as every other refusal (#122 item 3): a body that does not parse (032) and a field missing (031, naming the wire field `protocolID`) or of the wrong type (141, 142) are `{code, message}` at 400 `VALIDATION_ERROR`, axum's words as the message (`src/server/handlers/json_body.rs`). The body is read as the MetaNet Client reads it: JSON under any content type (177, a valid body as `text/plain`, is the call's 200), and a request with no content type is the call with `{}` (178: 400 `VALIDATION_ERROR`, missing field `protocolID`, as `{}` answers). No wallet call's fixture records a text body.

The order, and a body's bounds (#753). A caller is judged from its headers before its body is read: the bearer, the `Origin`, and at `listCertificates`, `discoverByIdentityKey` and `discoverByAttributes`, whose power no body changes, a revoked grant (400 `ERR_PERMISSION_DENIED`, whatever the body holds). Every other door that asks a power names it from the body, so its grant is asked after the body is read. Nothing is parsed of a body before both its bounds are checked, for any caller:

| bound | value | past it |
|---|---|---|
| size | 52,428,800 bytes (50 MiB); none at `createAction` and `internalizeAction`, which carry a BEEF; 1,000,000 at `POST /arc-callback` | 413 `TOO_LARGE` `payload too large` (the owner's `/origins` routes: 413 in the framework's text) |
| depth | arrays and objects nested 64 levels | 400 `VALIDATION_ERROR` `Failed to parse the request body as JSON: nested deeper than 64 levels`, at the status doors too, which use no body; `BAD_JSON` with the same message at `POST /arc-callback` |

## Closed server defects, retained in the corpus

A fixture records what the server answers, defect included; the fix changes the fixture in its own commit, and the reviewer sees the answer move. Two fixtures once recorded a defect and now record its fix. The comments above their cases in `tests/wire_harness/cases_spending.rs` and `cases_routes.rs` still say "a known defect"; the fixtures are the record.

| fixture | what is served | closed defect | issue |
|---|---|---|---|
| `103-internalizeAction.badUnlock.json` | `400 VALIDATION_ERROR`, the verifier's offset and OP_EQUALVERIFY reason, nothing stored | an invalid spend was accepted | #140, #277, #330 |
| `082-options.auth.createAction.json` | a browser's preflight under the bearer: 200 with the CORS headers and an empty body | the bearer was checked before CORS answered, so a preflight, which carries no credentials, was 401 `UNAUTHORIZED` with no CORS headers | #138 |

## Changing a fixture on purpose

A PR that changes what the server answers changes its fixture in the same PR, in a commit of its own:

1. Make the change in `src/` (one commit).
2. `WIRE_RECORD=1 cargo test --locked --test wire` re-records every fixture and the manifest from the cases in `tests/wire_harness/` (`record_all` in `cases.rs` and the `record_*` functions it calls). A recording never passes: the run ends with the word that a recording is not a replay and must be replayed by a second run. Nothing else re-records: unset, the run only replays, and any other value (`0`, `true`, an empty string) fails the run naming it.
3. `cargo test --locked --test wire` replays what was recorded.
4. `git diff tests/wire` shows exactly the bytes the change moved. Commit them alone, with a subject that says which answer changed and why (`wire: /listActions carries underRule`).

CI replays only. The `Test` job of `.github/workflows/ci.yml` runs every test of the workspace, this one among them, with `cargo nextest run --workspace --locked --no-fail-fast --run-ignored all`; `WIRE_RECORD` is not set there, and a recording never passes anyway. nextest runs one process per test (#472): the harness's lock serializes the worlds within a process, whose permission audit they share, and each process has its own, so the tests replay at once.

A new served call or refusal gets a case in one of the `record_*` functions `record_all` calls in order (`tests/wire_harness/cases.rs` and the `cases_*.rs` files beside it) and, if it is a route or a code the judge must keep, an entry in `ENDPOINTS`, `HOST_ROUTES`, `APP_CODES` or `ROUTER_CODES` (a new `AppError` code with no entry fails `every_app_error_code_is_judged`). Re-recording writes the files with fresh sequence numbers, so a case added in the middle renames the files after it; the diff shows them as moved, their bodies unchanged. A case recorded last renames nothing. A new world is a name in `WORLDS` and an arm of `World::build`, and a row of the table above.

A fixture's reason goes in the manifest's `notes`, written by the recorder (`write_manifest` in `tests/wire_harness/recorder.rs`, which gathers the note lists there and in the `cases_*.rs` files), so it is re-recorded with the file.

Removing a fixture: `a_recording_is_not_a_replay` holds a floor on the number of fixtures (`listed.len() > 322` today: the corpus holds 323). A fixture that goes takes that number down in the same change, for a reader to see.

Two recordings in a row are byte-identical: a re-record with no change in `src/` leaves `git status` clean. A bound request value is written as `<bound>`, never as the value sent, for that reason.

The consumers' fixtures change the same way: `WIRE_RECORD=1 cargo test --locked --test wire_consumers`, then a replay, in a commit of its own. `CONSUMERS` in `tests/wire_consumers.rs` names every file, so a case added or renamed is added or renamed there in the same commit. A changed consumer fixture means a consumer's code will read a different answer: tell that consumer's captain before the release ([DEPENDENTS.md](DEPENDENTS.md)).

## What the normalizer hides, and why

One normalizer, `NORMALIZER` in `tests/wire_harness/fixture.rs` (its rules; the walk and the capture it drives are `Normalizer` in `tests/wire_support/mod.rs`, the replay machinery `tests/wire_consumers.rs` shares, with a shorter rule list of its own in `tests/wire_consumers_harness/fixture.rs`), and only values that differ from run to run with no change to the code. A placeholder replaces a value, never a key, and it keeps the value's shape: its JSON type, a byte array's length, a string's kind and length, a number's sign and digit count. A field that changes from a byte array to a hex string, or grows by a byte, fails the replay.

| placeholder | for |
|---|---|
| `<bytes:N>` | an array of N integers 0 to 255 |
| `<hex:N>` | a hex string of N characters |
| `<rfc3339>` | a string that parses as an RFC 3339 time |
| `<string:N>` | any other string, N characters |
| `<uint:D>`, `<int:D>` | an integer of D decimal digits, unsigned or negative |
| `<float>`, `<bool>`, `<array:N>`, `<object:N>` | the other types, should a volatile key ever carry one |

The keys replaced, anywhere in a body (`VOLATILE_KEYS`); a `null` is kept as `null`:

| key | where | why it differs |
|---|---|---|
| `ciphertext` | `/encrypt` | AES-GCM under a fresh random IV each call |
| `encryptedLinkage`, `encryptedLinkageProof` | the two key-linkage calls | encrypted for the verifier the same way |
| `revelationTime` | `/revealCounterpartyKeyLinkage` | the clock |
| `ageMinutes` | a refusal's `held` coins | the clock, from the row's time; every seeded row is dated half an hour before its world is built, so the age has two digits on any day and `<uint:2>` is stable |
| `reference` | `signableTransaction` of `/createAction` | the toolbox draws it at random |
| `grantedAt`, `revokedAt` | a grant row of the owner's routes (`/origins`, #414) | the clock's now when the route wrote the row |
| `firstSeen`, `lastSeen` | a probe row in `/origins` (#539) | the clock's now when the page called |
| `answeredAt` | a pending row the owner answered, in `/origins` (#414 L6, fixture 220) | the clock's now when the owner answered it |
| `when` | the post's note in `broadcast.hint` (rows 312 and 316) | the clock's now when the broadcasters were asked |
| each `keyringForVerifier` value | `/proveCertificate` | freshly encrypted for the verifier; every key, its order and each value's shape/length remain strict |

Inside any string: `127.0.0.1:<n>` becomes `127.0.0.1:<port>` (the local stub's port), `<n> min old` becomes `<minutes> min old` (the same age, in words), `os error <n>` becomes `os error <errno>` (the platform's number for a refused connection; macOS and Linux differ), and `withdrawn at <an RFC 3339 time to the second>` becomes `withdrawn at <time>` (an abandoned row's window's end, the clock's now plus `ABANDON_WINDOW`, #534, fixture 221). One rule is not a run's: this wallet's served version string (`getVersion`, `handlers::WALLET_VERSION`) becomes `bsv-wallet-cli-<major>.<minor>.<patch>` (`package_version` in `tests/wire_support/mod.rs`, both corpora), because it moves with the package's version and never with a behaviour, so a release's version commit moves no fixture; `tests/integration/status.rs` pins the exact string and its shape (#122 item 6).

What is not hidden, because it does not differ: the identity key, every derived key, every signature, every txid, every built transaction. The worlds use one fixed root key, so the identity key, the BRC-42 derivations and the RFC 6979 signatures are the same on every run, and a change to derivation or signing fails the replay. The seeded txids are fixed values or the ids of fixed transactions. The `funded` world's actions each ask for exactly their coin less the toolbox's fee for one input and one output (20 sats at its rate for a P2PKH input, 9 for the puzzle's one-byte unlock), and the basket wants no more coins than it has, so the toolbox builds no change output; the template, the signed transaction, their txids and the AtomicBEEFs are the same bytes on every run. The stranger's payments are signed by a fixed key (RFC 6979), and the recorder checks each before it is offered: the two valid spends verify (their scripts run true, their parents' proofs at their heights), the bad one does not.

Not recorded, for that reason: an action with a change output, and so a non-empty `noSendChange`. The toolbox draws a change output's derivation suffix from `rand::thread_rng` (`random_derivation` in its `create_action.rs`), so the change's locking script, the transaction's bytes and its txid move on every run, and hiding them would hide the shape the fixture is for. It needs a seeded derivation in the toolbox, or a normalizer rule scoped to one fixture's txid and bytes; neither is this corpus's to add. The `/decrypt` request carries a fixed ciphertext of `wire` under that key (`DECRYPT_CIPHERTEXT`), so a recording does not move it.

## Nothing leaves the machine

The router is driven in-process (`tower::ServiceExt::oneshot`). The header service is a local stub on `127.0.0.1`; the broadcaster is a closed local port, except in `funded`, `pin-spend`, `spending`, `internalize`, `internalize-held` and `received-rule`, where it is a local ARC (`arc_stub`) answering `SEEN_ON_NETWORK` for every posted transaction and logging each request it takes (its path and the txids its body carries, a BEEF's or one transaction's, raw or EF) for the cases that count posts (#147); `HTTPS_PROXY` and `HTTP_PROXY` point at a closed local port with `NO_PROXY=127.0.0.1`, so an explorer request fails at once instead of reaching the network. The operator's settings (`SPEND_DEPTH`, `ARC_*`, `CHAINTRACKS_URL`, the explorer keys and the rest) are removed from the run's environment before any world is built. In `funded`, `createAction` in its default mode (`acceptDelayedBroadcast: false`, as x402 sends it) and each `internalizeAction` post to that stub, which takes them: the action answers `sendWithResults` `unproven`, and the toolbox posts to no other broadcaster after an acceptance.

The worlds use the toolbox's real `Services`, pointed at the stubs, not its `MockWalletServices` (whose `post_beef_success` the ARC stub stands in for): the router's state is `Arc<Wallet<StorageSqlx, Services>>`, a concrete type.

## The judge, judged

`tests/wire.rs` carries planted cases beside the replay: `AppError`'s codes in the source and the judged and unproduced lists agree in both directions; a recording run into a temporary directory ends with the word to replay and never passes, a second run replays it clean, and every file it wrote is the committed one byte for byte by default; a `WIRE_RECORD` other than `1` is refused by name; a message-only change in a copy of the corpus fails in strict mode and reports the exact JSON-quoted marker under `WIRE_TEXT_DIFF=report`; a changed `code`, or a message changed with another field, still fails with a line diff; changed status, headers, key order, nested reasons, the noted offset and script reason, and non-JSON or successful bodies remain strict; `WIRE_TEXT_DIFF=1`, an empty value, and the report word alongside `WIRE_RECORD=1` are refused by name; the fresh-recording comparison reports only changed message bytes, never a changed request, envelope, whitespace or manifest; a manifest with a listed file missing, a file on disk unlisted, and a stray non-JSON file names all three, and the replay refuses that set naming them; a fixture of an unknown world fails the replay naming the file and the world; the normalizer keeps each placeholder's shape and leaves a non-volatile key whole. The runs share one lock, since the permission audit is the process's.

## The connection

A connection, whoever its caller is, speaks HTTP/1.1, over TLS too, and is held to these (#753). They are the socket's, which the corpus never opens: `src/serving_tests.rs`, `src/server/connections_tests.rs`, `src/server/tls_tests.rs` and `tests/held_connections.rs` read them from one.

| what | value | past it |
|---|---|---|
| a request's head | 16,384 bytes | 431, and the connection is closed |
| the head of an answer to a caller the wallet did not admit, the values it repeats of the request's own among them (its `Origin`, what a preflight asks for) | 8,000 bytes | 431 in its place, and the connection is closed |
| a new connection's first head, whole, a TLS handshake included | 15 seconds | closed |
| the next head, whole, after an answer | 120 seconds from the last byte of it the caller took | closed |
| an answer, from one byte of it the caller takes to the next | 120 seconds | closed |
| connections open at once, of the whole process | 1,024 (384 where it serves over TLS), or half the open-file limit the process is started with where that is less | the one that has waited longest on its caller is closed for the new one |

A connection with a request at its door, held for the owner or not, gives no way; one on which a page the wallet has not admitted is still sending a body may be closed for a new one. A request the wallet's machine had received when its connection was to close is answered: that answer says `connection: close` and is the connection's last, and nothing sent behind the request is begun. A request still on its way then gets no answer, as on any kept connection a server closes, and its caller sends it again on a new one. An answer to a caller the wallet admits is written to its end before its connection gives way; `docs/ARCHITECTURE.md` section 12 says who that is.

## The browser gate (#411)

The rules the gate's fixtures hold (rows 180 to 221), each with the fixture that records it. A door admits a page for each power it asks by the owner's grant of that power to its origin, read from the store; `ALLOWED_ORIGINS` is a seed beside the rows. The design is `docs/design/origin-grants.md`; a W number below is one of its rulings. Every served route but `POST /arc-callback` (Arcade's webhook, server to server, authenticated by the callback token) is gated; the order is the bearer (`AUTH_TOKEN`, when set), then the gate, then the body, then the door's powers.

- **The header.** A call carries `Origin`. The MetaNet Client reads it the same way (bsv-desktop `bcb6003` `src/onWalletReady.ts:45-71`) and answers a call without one `400 {"message": "Origin header is required"}` (`:82-88`); an `Origin` no URL parser reads (`null`, `not-a-url`) is none, as the client's `parseOrigin` returns null for it. The originator a door judges is derived from the `Origin` as the reference derives it: the host, lowercased, with its port only when the header names one, never the scheme (`https://App.Example:8443` is `app.example:8443`; `http://localhost` is `localhost`), the client's `new URL(origin).host` in the form ts-stack `edf6e03` `packages/wallet/wallet-toolbox/src/WalletPermissionsManager.ts` `prepareOriginator` reads (`:5750-5795`). Two places are stricter than the client, by the stack's charter section 13 (`lean/BrowserGate.lean` `gate` at bsv-stack-lean `4372ea39`): the legacy `Originator` header never stands in for a missing `Origin` (the client falls back to it, `:59-68`), and an `Originator` header, or a JSON object body's top-level `originator`, naming another host than the `Origin`'s is refused before any row is read or written. The agreement is by hostname scope (#448): both names are compared in the lookup form, the lowercased hostname with the port dropped (`prepareOriginator`'s `normalized`, `:5776`, `:5786`), so `app.example` and `app.example:8080` agree with `https://app.example:8080` (fixture 191) and `localhost` with `http://localhost:5173`, while `evil.example` disagrees with `http://app.example` on any port; a name with a scheme is read as an `Origin`. The body's check fails closed: a second top-level `originator` is a disagreement by itself (fixture 188), and so is an `originator` that is not a string or a body the walk cannot read once it has met one; a fault before any `originator` is the door's own refusal (fixture 032). An `Originator` naming the same originator is the call (fixtures 184, 189): the reference's Node client sends `Origin` and `Originator` with one value (ts-stack `edf6e03` `packages/sdk/src/wallet/substrates/HTTPWalletJSON.ts:314`).
- **The powers.** Each door asks its powers after its arguments parse, one at a time in the reference's order (`src/server/powers.rs`, the design's door-to-kind map): a basket per output or insertion (`insertion`, `listing`, `removal`), a label as the protocol `[false,1,"action label <label>",""]`, a protocol at its level with its counterparty (`signing`, `encrypting`, `hmac`, `publicKey`), the identity key's, the certificate protocols and `proveCertificate`'s certificate, the two linkage protocols at level 2, and `createAction`'s spend when its outputs sum above 0 (W6). Each name passes bsv-rs's validator before a key is built (W17). A live row admits the power; a revoked row refuses it at once, 400 `ERR_PERMISSION_DENIED` `The user has denied the request for permission.` with no pending row (fixture 202, W3); none or an expired row holds the call on the power's pending row (an expired one as a renewal) until the owner answers: `grant` answers the door's own (fixtures 201, 203), `deny` 400 `ERR_PERMISSION_DENIED` `Permission denied.`, the reference's per-request denial (fixture 180). A held call reads its row every 250 ms and wakes at once on the owner's routes' answers. A spend held with no spending row is answered `once` (fixture 217) or `grant` with a ceiling (218); past the ceiling it is held as a renewal (219), and `GET /origins` shows the spending row's `spentThisMonth` and the open row's `renewal` (220).
- **The open doors and level 0 (W15, ruled (i)).** `isAuthenticated`, `waitForAuthentication`, `getHeight`, `getHeaderForHeight`, `getNetwork`, `getVersion` and any protocol power at security level 0 answer a page with a parsed `Origin` and an agreeing originator with no row (fixtures 204, 205), as the reference's manager gates none of them and BRC-100 line 65 reads level 0 as open access. Each such answer is counted in the probe record (#539), never a grant: one row per (originator, door, level-0 power) with its count and first and last times, at most 32 per originator (the oldest folded into a remainder row), written off the call's path; the owner's listings carry it as `probes` (fixtures 192, 194 with none, 213 with two rows after 210 to 212). Past the open doors' bound for one originator the answer is 429 `ERR_RATE_LIMITED` with `Retry-After` (fixtures 214 to 216, #541).
- **The admin-reserved names** (the protocol or label `admin...`, the label `p ...`, the basket `default` or `admin...`, in their validated form) are refused at once in the reference's words, 400 `ERR_PERMISSION_DENIED` `Basket “default” is admin-only.` (fixture 206), with no row.
- **The host routes** (`/permission-audit`, `/permission-audit/reset`, `/chain-feed`, `/tx/{txid}`, `/health`) answer the owner (no `Origin`, a loopback `Host`, the bearer under `AUTH_TOKEN`) or a seed-listed originator, never a page's grant: no kind names them, so a page is refused 400 `ERR_PERMISSION_DENIED` at once (fixture 208).
- **The seed** (`ALLOWED_ORIGINS`). Its entries are originators in the reference's form, comma-separated, a host with an optional port, without a scheme, lowercased at read; an entry carrying a scheme, credentials, a path, a query or a fragment, or a name that is neither a DNS hostname, `localhost` nor an IP address, refuses the list at start with the rule it breaks, never stripped to its host. During the seed window a listed originator is admitted at every door and host route, with no row read or written, the admin-reserved names included, logged per call (`browser gate: admitted` with the entry); its lookup is the reference's hostname scope, so an entry admits every port and scheme of its host (fixtures 189, 190). At the start of `serve` and `daemon` each entry is logged by name with the seed's notice; unset seeds nothing, and every page is asked per power. Every world's seed lists `wire.test` and `app.example`.
- **The held calls.** At most 2 per originator (the hostname) and 4 in all; past either, 429 `ERR_PERMISSION_PENDING_LIMIT` `Too many permission requests from this site are waiting for the owner's answer.` with `Retry-After: 5`, at once, writing no row (fixture 207, W14). A caller that closes its connection while held is denied with every other open row of its originator after the brief reconnect's window (#534, the next item); the rows are then deleted and keep no trace, and every call held on them is answered `Permission denied.` (W4 (a)); a disconnect writes nothing to its caller, so it has no fixture (the router tests over a real socket and scenes 27 and 34 show it). The server's shutdown answers a held call 503 `WALLET_BRIDGE_UNAVAILABLE` `WALLET_BRIDGE_UNAVAILABLE: HTTP server shutting down`, the client's code and text in the port's carrier (fixture 209, W13), and withdraws its row; the restart sweeps every open row. A pending row's id is never given again (`AUTOINCREMENT`), so an owner answering `#N` from an earlier listing never answers another page's request.
- **The brief reconnect's window (#534, the design's W19).** A disconnect deletes its originator's open spending rows at once and marks its other open rows abandoned for `ABANDON_WINDOW` (10 s, `src/server/powers.rs`); a call of the same originator (any port of its host) asking the same power inside the window is held on the same row, the same `pending_id`, the mark cleared; at the window's end the rows still abandoned are deleted and their calls answered 400 `Permission denied.`. An abandoned row holds a place under the cap. A pending row's JSON in the owner's listings carries `abandonedAt` and `abandonedUntil` (the window's end, `abandonedAt` plus the window in unix seconds, the store's one reading, which the CLI's line and the inspector show) only while the row is abandoned. The owner's answer to an abandoned row is refused 409 `CONFLICT` `pending request #N is waiting for its page to reconnect; answer it when the page asks again, or it is withdrawn at <time>` (fixture 221; the owner step's `abandon` opens the row as a held call opens it and marks it as the disconnect does), and no grant row is written. The time is the clock's now plus the window, to the second, and the normalizer writes it `withdrawn at <time>`.
- **The owner's routes** (`GET /origins`, `POST /origins/answer`, `POST /origins/grant`, `POST /origins/revoke`, `src/server/owner_door.rs`) are host routes over the grant rows, never BRC-100 doors. The router serves them before the doors, so the gate, the CORS layer and the preflight's gate never see them: a call is admitted only with no `Origin`, a loopback `Host`, and then the bearer under `AUTH_TOKEN`. A page's call, its preflight and a `Host` beyond loopback are each 403 `ACCESS_DENIED` naming the rule, with no CORS header (fixtures 197 to 199; the routes' own answers are 192 to 196, and the missing bearer's 401 is 200).
- **The bearer.** `AUTH_TOKEN` is checked ahead of the gate for the owner's non-browser callers and never stands in for a page's grant: a caller with the right bearer and no `Origin` is still the no-origin refusal (fixture 187), and a bearer caller's page still asks its powers.
- **CORS.** Every answer to an `Origin` that parses carries its echo in `access-control-allow-origin` (never `*`), the held call's, the denial's and the 429's included, and every preflight from such an `Origin` is answered (fixture 181), since a page's opening `application/json` call must pass its preflight to reach its prompt; the methods and headers are mirrored (#138). A preflight with no `Origin` is refused before the layer answers it. The client answers every origin `*` (`electron/httpServer.ts:40-46` at bsv-desktop `b791cb2`) and gates by its permission prompt, as the rows gate here.
- **The inspector** (`bsv-wallet ui`, its own server) answers a call whose `Origin` is its own (`http://` and the `Host` it was asked by) or has its originator seed-listed, and one exemption: a `GET` or `HEAD` without an `Origin`, the only requests a browser sends without one (its own page's reads); a page of another origin cannot read their answers, as the inspector answers no CORS. It reads no grant row for its own admission: a power over a protocol or a basket is no warrant to read the whole store. Every call must name a loopback `Host`, so a page rebinding its name to the port is refused. Its origins view's writes (`POST /api/origins/answer`, `POST /api/origins/revoke`, #414) admit only its own `Origin`, never a listed or granted one; `GET /api/origins` follows the admission above. Its reads, `/api/query` among them, are on a pool opened read-only, so the database refuses any write whatever the SQL's text (#440).
