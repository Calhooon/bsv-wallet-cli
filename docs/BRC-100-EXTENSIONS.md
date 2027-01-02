# BRC-100 extensions: every field we serve beyond the BRC (#100)

The reference is BRC-100 (`wallet/0100.md` of bsv-blockchain/BRCs) at the line's pin `5119a9b` (2026-10-19), extracted call by call into `docs/brc100/fields.json`: each request and response field the pin's TypeScript interface names, with its line, and the uniform error structure (lines 291 to 296: `status`, `code`, `description`, `context`). The served shapes are the wire fixtures, `tests/wire/*.json` (`docs/WIRE.md`). This document lists every key a fixture serves or sends that `fields.json` does not name, each with its reason and the release or issue that added it; the fields the BRC names that we do not serve; the fields the source can serve that no fixture shows yet; and the host's own routes.

`cargo test --test brc100` (`tests/brc100.rs`, in the ordinary `cargo test` run) holds this document true in both directions. It reads every fixture of the 28 calls, collects the request keys sent and the response keys served (a 2xx body is the `response` side, any other body the `refusal` side) and fails naming the key when a key is neither in `fields.json` nor a row of the extensions table below. It fails on a dead row too: an extension no fixture serves, a gap the corpus does serve, an unrecorded field a fixture now serves (move it to the extensions table), a host route no fixture calls. It also fails on a fixture whose path is neither one of the 28 calls nor a host route below, unless the fixture is the router's 404 for an unknown route.

## The table format is strict

The test parses the four tables below by their header rows, which must stay exactly as they are. Each row has every cell; `endpoint` is one of the 28 calls (as `fields.json` spells it) or `*` for every call, in backticks; `side` is `request`, `response` or `refusal`; `field` is the key's dotted path in backticks. A path follows `fields.json`'s notation: an array is transparent (`held.outpoint` is the `outpoint` of each held coin) and a key of a BRC `Record` (`fields`, `spends`, `keyringForSubject` and the others marked `record`) is `*`. Each table's `##` heading ends with its row count (`: N rows`), which the test checks against the rows it reads, and a table ends only at its section's end: a `|` line after a blank line, before the next `##`, is a malformed row. A row the test cannot read fails it by its line. Prose outside the tables is not read.

Only JSON keys are judged. The transport (HTTP methods, headers, status codes) is described under "The transport" and not tested here; the status codes and refusal codes are judged by `tests/wire.rs`.

The `internalizeAction` basket insertion's `customInstructions` bound is the reference's rule, not an extension: at `edf6e03`, `validateInternalizeActionArgs` limits it to 1,000 UTF-8 bytes and throws `WERR_INVALID_PARAMETER`. Since 0.18.2, [fixture 123](../tests/wire/123-internalizeAction.customInstructionsBound.json) records 1,001 bytes refused as HTTP 400 `VALIDATION_ERROR`, with `customInstructions: no more than 1000 length.` and the measured byte count. The served-handler tests also check that nothing is stored. `createAction` output instructions remain unbounded. No table row changes.

The five paging calls' `limit` bounds are BRC-100's own: 1 to 10000, with 10
when absent (`wallet/0100.md:277,808,925,1291,1386,1429` at `5119a9b`). The
JSON door checks supplied values before the toolbox (#198), returning 400
`VALIDATION_ERROR` with the reference validator's minimum or maximum wording
and the supplied value. The four unsigned offsets already have their type's
0 to 4294967295 bound (`:274,809,1292,1387,1430`); absent paging fields still
reach the toolbox unchanged. `signAction.spends.*.sequenceNumber` is already
bounded by its `u32` type (`:728,744`), so its handler is unchanged. These
constraints add no JSON key and no extension-table row. Negative
`listOutputs.offset` values pass unchanged for BRC-100's newest-first paging
(`wallet/0100.md:911,926`): `-1` starts at the newest output.

## Extensions: 43 rows

| endpoint | side | field | reason | added |
|---|---|---|---|---|
| `*` | refusal | `message` | The refusal's human-readable text; the BRC's error structure names it `description` (line 295). BRC-100 leaves the error's realisation to the transport (line 298); the body is `{code, message}` with `code` the BRC's (line 294), against the BRC's `{status, code, description}` (#149). | the initial release, feb0dd0 (2026-03-25) |
| `*` | request | `originator` | Read only to refuse it (the browser gate, the ruling's rule 1): a JSON object body's top-level `originator` naming another host than the call's `Origin` is 400 `VALIDATION_ERROR` naming both, one naming the same host is the call as without it; a second top-level `originator`, a non-string one, or a body unreadable once one is met is refused the same way (fixture 188). BRC-100 passes the originator beside a call's arguments, never in them (`wallet/0100.md:707`, `originator?: OriginatorDomainNameString`), and the MetaNet Client ignores the field (fixture 185). | #411 (the owner's word of 2026-11-01) |
| `createAction` | request | `allowPending` | R1 (d), the action's word at the door, beside `options` (the toolbox's `CreateActionOptions` is the reference's shape and stays as it is): `"received"` lets the action spend a received coin whose creator is not yet mined, once a node holds it, at every value of the host's `RECEIVED_TAKE`; absent is off, and the host's value decides: at `node`, the default, a plain action spends that coin too, at `nodeCounted` and `checkedProof` it waits for the payment's checked proof (fixtures 325 and 275). A payment that arrived over a parent with no proof is spent before its own proof only under this field, at every value. The wallet library judges such a coin and this door carries its answer (#746). A coin named in `inputs` whose payment no node holds yet is 409 `CONFLICT` with this field or without it, the message `Payment held: <txid> is valid and held: <the word it stands on>. Its coin can be spent once a node holds it` (fixtures 320 and 321): ask again then, and ask the payer for nothing. A received output kept in a named basket is 403 `INPUT_NOT_OFFERED` without this field, whoever holds its payment. Any other value is 400 `VALIDATION_ERROR` naming the words, as the scoped form's wrong coin is: the extension decided by its own consistency, the MetaNet Client having no such field (#122 item 7, fixture 038; quietly off through 0.19.0-beta.4). | 0.11.0 (#29; the owner's ruling of 2026-10-18) |
| `createAction` | request | `allowPending.received` | The scoped form `{"received": ["txid:vout", ...]}`: only the named received coins are offered, and, where the host's `RECEIVED_TAKE` is `nodeCounted` or `checkedProof`, the wallet's own unproven change only if every received payment below its proof that it is built on is named (at `node` any action spends that change); a named coin that is not a received coin of this wallet is 400. | 0.18.0 (#63) |
| `createAction` | refusal | `offeredSatoshis` | The satoshis the spend gate offered the toolbox, beside the coins it held back. | 0.10.0 (e69291b) |
| `createAction` | refusal | `held` | Every coin the spend gate held back, on 402 `INSUFFICIENT_FUNDS`, 403 `INPUT_NOT_OFFERED` (0.11.0) and 503 `HEADERS_UNAVAILABLE` (0.18.0, #59). | 0.10.0 (e69291b) |
| `createAction` | refusal | `held.outpoint` | The held coin. | 0.10.0 (e69291b) |
| `createAction` | refusal | `held.satoshis` | Its value. | 0.10.0 (e69291b) |
| `createAction` | refusal | `held.word` | The tracker's word for its creator. | 0.10.0 (e69291b) |
| `createAction` | refusal | `held.origin` | `received` or our own change. | 0.10.0 (e69291b) |
| `createAction` | refusal | `held.ageMinutes` | The coin's age in minutes. | 0.10.0 (e69291b) |
| `createAction` | refusal | `held.reason` | The rule that holds it. | 0.10.0 (e69291b) |
| `createAction` | refusal | `isError` | The typed review envelope marker. HTTP 400, numeric code 5 under the pinned #140 host map. | #277, bsv-rs #339 |
| `createAction` | refusal | `reviewActionResults` | The reference review evidence, retained from the typed carrier. HTTP 400, numeric code 5 under the pinned #140 host map. | #277, bsv-rs #339 |
| `createAction` | refusal | `reviewActionResults.txid` | The transaction under review. HTTP 400, numeric code 5 under the pinned #140 host map. | #277, bsv-rs #339 |
| `createAction` | refusal | `reviewActionResults.status` | The review outcome. HTTP 400, numeric code 5 under the pinned #140 host map. | #277, bsv-rs #339 |
| `createAction` | refusal | `reviewActionResults.competingTxs` | The competing transaction IDs. HTTP 400, numeric code 5 under the pinned #140 host map. | #277, bsv-rs #339 |
| `createAction` | refusal | `reviewActionResults.competingBeef` | The competitor's BEEF, the reference's `Uint8Array` as its JSON (numeric keys, a Record here), filled from the stored competitor and its proof or ancestry since toolbox #389, txid-only for a competitor the store lacks. HTTP 400, numeric code 5 under the pinned #140 host map. | #347, toolbox #389 |
| `createAction` | refusal | `sendWithResults` | The action send results, including an empty list. HTTP 400, numeric code 5 under the pinned #140 host map. | #277, bsv-rs #339 |
| `listActions` | response | `actions.underRule` | The rule an action was created under, `received-pending` for an action created under `allowPending` (the gate's label `spend-gate:received-pending`); absent for an action created under no word, the toolbox's `underReceivedRule` alone included (fixtures 281 and 326, #627): at the default the wallet library writes that label itself on an action it gave an unproven received coin. | 0.11.0 (#29) |
| `listCertificates` | response | `certificates.keyring` | The stored master keyring of a verified direct certificate; its keys form a Record. | #338, toolbox #374 |
| `listCertificates` | response | `certificates.verifier` | bsv-rs's `CertificateResult` carries the verifier beside the certificate. | the initial release, feb0dd0 |
| `internalizeAction` | refusal | `isError` | The typed review envelope marker of a held payment: HTTP 400, numeric code 5, as `createAction`'s. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `txid` | The held payment, on the review-actions error (HTTP 400, numeric code 5): recorded, no broadcaster has taken it yet, and the wallet goes on sending it. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `sendWithResults` | The wallet library's typed review of the held payment, its send result. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `sendWithResults.txid` | The held payment. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `sendWithResults.status` | `sending`: still being sent. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `reviewActionResults` | The same review's result. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `reviewActionResults.txid` | The held payment. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `reviewActionResults.status` | `serviceError`, `invalidTx` or `doubleSpend`: what the broadcasters said; none of them ends the payment while its send result is `sending`. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `reviewActionResults.competingTxs` | The transactions that spend a coin the held payment spends too; it stays held, and nothing is asked of the payer. | 0.19.0 (#746) |
| `internalizeAction` | refusal | `broadcast` | The host's word on the post, as on a 200, beside the review-actions error. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.word` | `built`. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.request` | The proof request's status. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.inputs` | `locked`. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint` | The wallet library's note of the door's last post, an open value; absent when no broadcaster is configured. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint.when` | The note's time, RFC 3339. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint.what` | `doorPost`, the note's kind. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint.door` | `internalize`. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint.user` | The store's number for the wallet's user whose call posted. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint.instance` | The broadcaster asked. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint.outcome` | Its outcome, as `serviceError`. | 0.19.0 (#744) |
| `internalizeAction` | refusal | `broadcast.hint.word` | Its word. | 0.19.0 (#744) |

42 extensions.

## Gaps: 31 rows

Fields the BRC names that we do not read or do not serve. A request gap is a field the handler's type does not read (serde drops it) or refuses; a response gap is a field the BRC's shape has that the served body does not. An optional response field we never set (`context` of an error, `BEEF` of a `listOutputs` asked for no transactions) is not a gap.

The test checks served keys only. A response or refusal gap fails it the day a fixture serves the field; a request gap is held true by this document's word alone: the test checks that it names a field of BRC-100, not that the handler drops it (the fixtures send what the handler reads). The cold review of PR 143 checked every request gap by hand against `src/server/types.rs`.

| endpoint | side | field | what is served instead | issue |
|---|---|---|---|---|
| `*` | refusal | `status` | no `status: "error"` key; the HTTP status carries the failure | #149 |
| `*` | refusal | `description` | `message` | #149 |
| `createAction` | request | `version` | not read; the toolbox's default version | #147 |
| `createAction` | request | `options.knownTxids` | not read | #147 |
| `createAction` | request | `options.returnTXIDOnly` | not read | #147 |
| `createAction` | request | `options.noSendChange` | read only to refuse: a non-empty list is 501 `SEND_WITH_NOT_SUPPORTED` by name, before anything is built, stored or posted (the wallet library checks the list and does not use it yet); absent, `null` or `[]` is the call as before | #147 |
| `createAction` | request | `options.sendWith` | answered: the named prepared (`noSend`) payments are sent and `sendWithResults` lists each; with no inputs and no outputs nothing is built and `sendWithResults` is the only member. Beyond the standard: the coins of each named payment pass the spend gate again first, and one held refuses the call, 403 `INPUT_NOT_OFFERED` with `held`, nothing sent; and a payment is sent only by the origin that prepared it or by the owner, to any other origin its txid is unknown (`failed`), and an origin whose spending grant is revoked is refused, 400 `ERR_PERMISSION_DENIED` (`signAction` the same) | #147 |
| `internalizeAction` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `getPublicKey` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `encrypt` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `decrypt` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `createHmac` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `verifyHmac` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `createSignature` | request | `counterparty` | required, where the BRC has it optional (line 1186); a request without it is the framework's 400 `VALIDATION_ERROR` (#122 item 3) | #148 |
| `createSignature` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `verifySignature` | request | `hashToDirectlyVerify` | not read: the handler passes the toolbox no hash (`hash_to_directly_verify: None`) | #146 |
| `verifySignature` | request | `seekPermission` | not read | #145 (held unread: every originator is granted) |
| `discoverByAttributes` | response | `certificates.type` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.subject` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.serialNumber` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.certifier` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.revocationOutpoint` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.signature` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.fields` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.certifierInfo` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.certifierInfo.name` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.certifierInfo.iconUrl` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.certifierInfo.description` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.certifierInfo.trust` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.publiclyRevealedKeyring` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |
| `discoverByAttributes` | response | `certificates.decryptedFields` | no entries: attribute discovery has no local leg and the overlay answers nothing behind the wall and in the wire harness (toolbox #388); the type has this BRC field | #331 |

The certificate type and flat list-entry gaps close at beta.2 (bsv-rs #105,
#268). At beta.4 identity discovery serves its certificate fields under the
trust settings (#331, toolbox #388; fixture 175), so its rows leave this
table; attribute discovery's stay, its answer empty without an overlay. Key-linkage results are also flat at beta.3.
Privileged-request and refusal-envelope gaps retain their existing issues.
`getVersion` answers this wallet's name and its version's core, `bsv-wallet-cli-<major>.<minor>.<patch>`, BRC-100's `[vendor]-[major].[minor].[patch]` (line 2671) and the MetaNet Client's shape; through 0.19.0-beta.4 it answered the toolbox's `bsv-wallet-toolbox-0.1.0` (#122 item 6).

## Served by the source, not in the corpus: 20 rows

Fields the server's types can serve that no fixture shows. Each is an extension the day a fixture serves it: the test then fails until the row moves to the extensions table.

| endpoint | side | field | why no fixture serves it | added |
|---|---|---|---|---|
| `createAction` | response | `broadcast` | The doors' word when the immediate post drew no accepting word (`src/server/post_word.rs`); the `funded` world's ARC stub takes every post. | 43376b8 (#66, 2026-10-10) |
| `createAction` | response | `broadcast.word` | `built`. | 43376b8 (#66) |
| `createAction` | response | `broadcast.request` | The proof request's status. | 43376b8 (#66) |
| `createAction` | response | `broadcast.hint` | The toolbox's last immediate-post hint, an open value: the note the toolbox (=0.12.1) appends to the proof request's history (`record_immediate_broadcast_hint`), served whole by `last_note` (`src/server/post_word.rs`); its sub-keys are the next six rows. | 43376b8 (#66) |
| `createAction` | response | `broadcast.hint.when` | The note's time, RFC 3339. | 43376b8 (#66) |
| `createAction` | response | `broadcast.hint.what` | `immediateBroadcastHint`, the note's kind. | 43376b8 (#66) |
| `createAction` | response | `broadcast.hint.outcome` | The post's outcome: `serviceError`, `orphanMempool`, `invalidTx` or `doubleSpend`. | 43376b8 (#66) |
| `createAction` | response | `broadcast.hint.attempts` | The request's attempts, this post counted. | 43376b8 (#66) |
| `createAction` | response | `broadcast.hint.words` | The broadcasters' words, a list of strings. | 43376b8 (#66) |
| `createAction` | response | `broadcast.hint.nextReaskMinutes` | Minutes to the re-ask on the cadence. | 43376b8 (#66) |
| `createAction` | response | `broadcast.inputs` | `locked`. | 43376b8 (#66) |
| `createAction` | response | `broadcast.held` | The payment's open hold, when it has one: its post drew no accepting word, it was found absent, and a broadcaster that received it gave no written answer, so under `REFUSED_PAYMENT_COINS=hold` it is held and not retired (`src/server/broadcast_follow_up.rs`); the hermetic stub's one broadcaster always answers. | 0.19.0 (#746) |
| `createAction` | response | `broadcast.held.since` | When the hold was opened, unix seconds. | 0.19.0 (#746) |
| `createAction` | response | `broadcast.held.road` | The road that opened it (`createAction`). | 0.19.0 (#746) |
| `createAction` | response | `broadcast.held.reason` | Why it is held, in words. | 0.19.0 (#746) |
| `signAction` | response | `broadcast` | The same word on the signed template's post, with `createAction`'s sub-keys. | 43376b8 (#66) |
| `internalizeAction` | response | `broadcast` | The same word on the payment's post, with `createAction`'s sub-keys. | 43376b8 (#66) |
| `internalizeAction` | response | `broadcast.hint.words.error` | When the post itself errs (`internalize_action.rs`'s `serviceError` on a services fault), the toolbox writes the words as `[{"error": ...}]`, the fault's text. | 43376b8 (#66) |
| `proveCertificate` | response | `certificate` | bsv-rs's `ProveCertificateResult` carries it when set; fixture 159 proves an empty disclosure, but the toolbox leaves this optional member absent (049 returns its selected encrypted keyring). | the initial release, feb0dd0 |
| `proveCertificate` | response | `verifier` | As `certificate`. | the initial release, feb0dd0 |

## Certificate disclosure at beta.2

| endpoint | request | served result | reading |
|---|---|---|---|
| `proveCertificate` | `fieldsToReveal: []` | 200 with `keyringForVerifier: {}`, even with a stored field and master key | Toolbox #240 closes the prior disclosure of every field; fixture 159 records the empty keyring, with no field recovery. |
| `proveCertificate` | a serial that decodes to 31 bytes | 400 `VALIDATION_ERROR` before field recovery | Toolbox #240 requires exactly 32 bytes; the served #311 argument validator enforces that bound earlier, recorded in fixture 160. Direct acquisition uses the same bound. |

## Host routes: 10 rows

The router's own routes beyond BRC-100 (`src/server/mod.rs`), not endpoint extensions: no BRC call is reached through them, and a BRC-100 client never needs them. Their bodies are the host's and are not judged against `fields.json`; their shapes are the wire fixtures'. The MCP server's `chain_feed_status` and `tx_word` tools read `/chain-feed` and `/tx/{txid}`; its `list_origins`, `answer_origin` and `revoke_origin` call the owner's `/origins` routes (#414), which admit no page: a call with an `Origin`, its preflight or a `Host` beyond loopback is 403 `ACCESS_DENIED` naming the rule (`src/server/owner_door.rs`), and the bearer under `AUTH_TOKEN` is checked after.

| route | method | what it answers | added |
|---|---|---|---|
| `/permission-audit` | GET | What a wallet with a human behind it would have prompted for: `count`, `entries` (method, originator, protocol, counterparty, satoshis). This server grants every originator; the audit records, it does not refuse. | d42ee8d (2026-08-14) |
| `/permission-audit/reset` | POST | Clears the audit: `ok`. | d42ee8d (2026-08-14) |
| `/chain-feed` | GET | The daemon's chain-event feed: `status`, `cursor`, `frozenCount` (0.11.0); any store fault from those reads is 500 `ERR_CHAIN_FEED` with its message unless busy by type, which is 503 `STORE_BUSY` with `Retry-After: 1` ([#203](https://github.com/Calhooon/bsv-wallet-cli/issues/203), [#227](https://github.com/Calhooon/bsv-wallet-cli/issues/227)). | 0.9.0 (#26) |
| `/tx/{txid}` | GET | The tracker's stored word for one transaction: `txid`, `word`, `height`, `reask`, `evidence`; 404 for an unknown txid; 500 `ERR_TX_WORD`; 503 `STORE_BUSY` with `Retry-After: 1` when the store is busy (#203). A held refused payment adds `held`: `since`, `road`, `reason` (the hold default). A received payment no broadcaster took adds `received`: `state` (`held`, or `ended` once the wallet stopped sending it, or `beaten` when it fell with a payment it was built on) and `message`, what to tell the payer. | 0.11.0 (e891c4b) |
| `/health` | GET | The wallet's health and its open refusal holds: `healthy`, `service`, `refusalHolds` (`open`, `satoshis`, `basketSatoshis`, `pastShare`), always present, zeros with no hold; with one, `holds` lists each open hold (`txid`, `road`, `since`, `heldSatoshis`); a store fault is 500 `ERR_HEALTH` unless busy by type, which is 503 `STORE_BUSY` with `Retry-After: 1`. Not the relay's own `/health`. | the hold default |
| `/origins` | GET | The owner's listing of the per-origin grants (#414): `grants` (every row: `originator`, `rawOriginator`, `kind`, `key`, `state`, `amount`, `spentThisMonth`, `ceilingReached`, `grantedAt`, `expiry`, `revokedAt`; `state` and `ceilingReached` the store's one reading, #533), `pending` (the open requests and the last 50 answered: `pendingId`, `originator`, `rawOriginator`, `kind`, `key`, `usage`, `asked`, `call`, `reason`, `amount`, `renewal`, `firstSeen`, `answeredAt`, `answer`) and `probes` (#539), `bsv-wallet origins --json`'s shape. | #414 (L3) |
| `/origins/answer` | POST | The owner's answer to a pending request, `{pendingId, answer, expiry?, amount?}` (`answer` one of `grant`, `once`, `deny`): the answered row and a `grant`'s row; a second answer to one request is 409 `CONFLICT` naming the first. | #414 (L3) |
| `/origins/grant` | POST | The owner's direct grant, `{originator, scope, expiry?, amount?}`: the row written. | #414 (L3) |
| `/origins/revoke` | POST | The owner's revoke, `{originator, scope?}` (no scope revokes both): the rows stamped, none deleted; 409 `CONFLICT` naming an originator with no live row. | #414 (L3) |
| `/arc-callback` | POST | The ARC/Arcade proof-delivery webhook, behind the callback token, not the wallet's bearer: `ok`, `action`; 404 `CALLBACK_DISABLED` without a token configured; 503 `STORE_BUSY` with `Retry-After: 1` for a typed store busy (#226); other payload faults keep 400 `BAD_PAYLOAD` and their messages. | 9b0d436 (#6, 2026-07-14) |

The callback relay is a binary of its own (`bsv-wallet-relay`, `src/relay.rs`): `GET /health`, `POST /arc-callback`, `GET /pull`, `POST /register`. The MCP server's `health`, `pull` and `register` tools reach them on `RELAY_URL`. They are not the wallet's routes and no wire fixture calls them.

## Privileged requests: refused (#145, #194)

BRC-100 names `privileged` and `privilegedReason` on `getPublicKey`, `encrypt`, `decrypt`, `createHmac`, `verifyHmac`, `createSignature`, `verifySignature`, the two key-linkage calls and the certificate calls: `privileged: true` asks for the wallet's secondary, privileged keyring (line 42; line 325: "when implemented, a secondary and more secure set of keys is used instead of the primary ones"), and `privilegedReason` is the justification that accompanies it (lines 970 and 971: "required if this is a privileged operation").

This wallet holds one keyring and no privileged key. The field is read, never ignored: on the seven calls above and the two key-linkage calls, `privileged: true` is refused with 501 `PRIVILEGED_NOT_SUPPORTED`, body `{"code": "PRIVILEGED_NOT_SUPPORTED", "message": "<call>: privileged is not supported: this wallet holds no privileged keyring, and a privileged request is never answered with the everyday key"}`, before any key is derived and before the call is recorded in the permission audit. Through 0.18.1 the seven calls dropped the field and the two key-linkage calls passed it to the toolbox, which drops it too, so a privileged request was answered with the everyday key. BRC-100 has no refusal code for a capability the wallet does not implement (its vocabulary at lines 315 to 317 is `ERR_MISSING_PARAMETER`, `ERR_INVALID_PARAMETER_VALUE`, `ERR_CONFLICTING_PARAMETERS`), so the code is named in the style of this server's others; 501 is HTTP's "does not support the functionality required". `privileged: false`, `null` or absent is the call as before, byte for byte. A non-boolean `privileged` (`"true"`, `1`) is the framework's 400 `VALIDATION_ERROR`, its words naming the field's path (`privileged: invalid type: ...`), on all nine calls (a 422 in text through 0.19.0-beta.4, #122 item 3); through 0.18.1 the seven calls dropped it and answered 200 with the everyday key. `privilegedReason` without `privileged: true` is passed to the SDK; at beta.3 its 5-to-50-byte validator runs when a reason is supplied, even without privilege. An absent reason preserves the ordinary call. The refusal stands until this wallet holds a privileged key. The certificate calls are refused by the same rule and the same function (#194): `proveCertificate` with `privileged: true` (whatever `fieldsToReveal` holds) and `acquireCertificate` with `privileged: true` and `acquisitionProtocol: "direct"` answer the same 501 `PRIVILEGED_NOT_SUPPORTED`, `<call>` being `proveCertificate` or `acquireCertificate`, before the permission ask and before the wallet library is called. Through 0.19.0-beta.10 the proof answered 500 `INTERNAL_ERROR` (`wallet error: Failed to decrypt certificate field!`) with a field to reveal and 200 with an empty keyring with none, and the direct acquisition the library's 501 `NOT_IMPLEMENTED`. Issuance (`acquisitionProtocol: "issuance"`) is the one place the flag is accepted: it reads no privileged key, as the reference's does not, so its answer is the call's without the flag. `privileged: false` and an absent flag are the two calls as before. Here this wallet differs from the reference wallet on purpose (read at the reference toolbox's `320a82b`): with no privileged key manager the reference answers these two calls with an untyped error from inside the call, and a proof that reveals no field with an empty keyring; this wallet answers all three with the one named refusal at its door.

`seekPermission` stays unread on every call that names it: this server grants every originator (the permission audit records what a wallet with a human behind it would have prompted for; it does not refuse), so there is no permission to seek.

## The transport

What BRC-100 leaves to the realisation (line 298; its ABI, lines 1533 on, is a binary framing this server does not serve) and this server answers over HTTP:

- Each call is `POST /<call>` with the args as the JSON body; the five calls with no args (`isAuthenticated`, `waitForAuthentication`, `getHeight`, `getNetwork`, `getVersion`) also answer `GET`, for curl and the CLI.
- The BRC's `originator` parameter is the `Origin` header (its host) or the `Originator` header; a call that needs it and has neither is a 400, mirroring the reference's Node HTTP substrate ([keeper reading #298](https://github.com/Calhooon/bsv-wallet-cli/issues/298)). Each served wallet call passes that value as `Some(&originator)` at beta.3.
- The framework's own rejections are refusals like any other (#122 item 3): a body that does not parse and a field missing or of the wrong type (named as the wire spells it, `protocolID`) are `{code, message}` at 400 `VALIDATION_ERROR`, axum's words as the message; through 0.19.0-beta.4 they were its plain text at 400 and 422. The body is read as the MetaNet Client reads it: JSON under any content type (axum's 415 in text through 0.19.0-beta.4), and a request with no content type is the call with `{}`. The MetaNet Client answers 400 `{message}` for a request its wallet cannot read; the BRC's error structure and the client's body disagree, and the draft that asks the BRC to say which an HTTP realisation serves is [`docs/brc100/http-refusal-body.md`](brc100/http-refusal-body.md).
- An optional bearer (`AUTH_TOKEN`) guards every route but `/arc-callback`: 401 `UNAUTHORIZED`.
- `Retry-After` on a 503: `1` for `STORE_BUSY`, `2` for `HEADERS_UNAVAILABLE` (the header service's fault, 0.18.0, #59); CORS exposes it.
- The refusal codes and their statuses are listed in `docs/WIRE.md` and judged by `tests/wire.rs`.

## Deviations on the owner's word

None.

The rule: we stay with BRC-100 at the pin. A change to a BRC-100 shape (a field renamed, moved, retyped or dropped, beyond adding a listed extension) is proposed as a named deviation with its measurement (what it saves or fixes, measured) and lands only on the owner's word, recorded here with the date of the word, the measurement and the PR. An entry above in "Extensions" or "Gaps" that is a disagreement with the BRC is not a deviation: it is a defect or a choice awaiting its decision (#122), recorded as served.

At the beta.3 pin (#338), invalid BEEF uses `InvalidParameter` and serves
`VALIDATION_ERROR`; incomplete managed ancestry uses `InvalidOperation` and
serves `CONFLICT`. The former `coin` extension cannot be recovered from the
SDK's class/message pair and is removed (#330, #342). Review-action fields
retain PR 332's carrier. The direct certificate door constructs a
`MasterCertificate` (canonical base64 per field), verifies the signature
(including `Certificate::to_binary`'s 1 MiB encoded-field bound), then proves
the keyring by decrypting every field before storage (toolbox 0.14.0-beta.4
`src/wallet/direct_acquire.rs:174-197`, called from `wallet.rs:2598-2604`).
The published bsv-rs 0.9.0-beta.4 also defines
`MAX_DECRYPTED_FIELD_BYTES = 64 * 1024` in
`src/auth/certificates/bounds.rs:26` and applies it to decrypted plaintext
in `master.rs:325-329`. This 64 KiB limit comes from the pinned SDK (#343).
The reference applies the bound at issuance and at decryption only
(`MasterCertificate.ts` `createCertificateFields` and `decryptField`), and
this stack also at direct acquisition through toolbox #374's keyring proof,
a divergence from the reference's store-as-given (toolbox
`docs/ARCHITECTURE.md` section 7, row D26 at a8107be2, toolbox PR #476).
Fixture 155's signed 1 MiB encoded field passes construction and verification,
then its 786,384 plaintext bytes exceed that SDK limit. Fixture 156's
1,048,577-byte non-canonical base64 fails construction before verification;
fixture 157's 73-byte non-DER signature fails argument validation before
construction. Fixtures 173 and 174 store and read back a valid field with
exactly 65,536 plaintext bytes.

At the beta.4 pin (#347) discovery answers under the wallet's trust settings
(#331, toolbox #388): `TRUST_SETTINGS` names the trusted certifiers and the
threshold, and `discoverByIdentityKey` answers a trusted certifier's
certificates with `certifierInfo` (fixture 175; a stranger's is dropped,
fixture 176). The served `certifierInfo` is the wallet's transform of the
setting, as the reference builds it (toolbox `src/wallet/discovery_trust.rs`,
the reference's `identityUtils.ts`): a missing `iconUrl` is served as
`https://bsvblockchain.org/favicon.ico`, a description is cut at 50 bytes on a
code point boundary and trimmed, and one under 5 bytes is served as `Trusted
certifier`; so a setting's 1-to-500-byte description meets BRC-100's 5 to 50
on every answer. Only identity discovery has a local leg: `discoverByAttributes`
asks the overlay, which answers nothing behind the hermetic wall and in the
wire harness, so its fixtures stay empty whatever the trust settings say.
From toolbox 0.14.0-beta.5 (toolbox #502, its CHANGELOG's beta.5 entry) the
overlay leg verifies each overlay output's chain evidence with the wallet's
chain tracker and drops an output that fails; with no header service
(`CHAINTRACKS_URL=off`) it asks no overlay, the local and configured records
still answering. From toolbox 0.14.0-beta.6 (toolbox #521, its CHANGELOG's
beta.6 Fixed entry) a header service that faults with anything other than
not-configured is the discover call's answer, its typed fault served by its
family (502 `SERVICE_ERROR` for Transport and Service), never an empty
overlay part; no wire world faults a header service at a discover call.
