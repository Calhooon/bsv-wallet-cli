# server

> Axum HTTP server implementing all 28 BRC WalletInterface endpoints, wire-compatible with the MetaNet Client.

## Files

- **`mod.rs`** (192 lines) — Router setup, CORS/auth/tracing middleware, TLS support, `SpendingLock` type, `ServerConfig`, graceful shutdown. Exports `make_router()`, `run()`, `make_wallet_state()`.
- **`handlers.rs`**: one handler per endpoint. Translates between MetaNet Client JSON and SDK types, calls `wallet.<method>()`, maps errors via `AppError`. Defines `WalletState = Arc<Wallet<StorageSqlx, Services>>`.
- **`error.rs`**: `Kind` (a status and a code per refusal) and `AppError`, every typed error mapped by its variant (#81).
- **`handlers/json_body.rs`**: `Bounded`, the one way from a caller's bytes to a parser (#753; the test build counts each use, `parses`), and the doors' `Json` body, read as the MetaNet Client reads it: JSON under any content type, and `{}` when the request has none (its body is never parsed). Its rejections (a body that does not parse, a field missing or mistyped) are `AppError`s, 400 `VALIDATION_ERROR` `{code, message}` with axum's words, never axum's text (#122 item 3).
- **`owner_door.rs`**: the owner's routes over the per-origin grant rows (#414, L3): `GET /origins`, `POST /origins/answer`, `POST /origins/grant`, `POST /origins/revoke`, each through `store::origin_grants`. Host routes, never BRC-100 and never a page's: the router serves them before the doors (the doors are its fallback), behind the owner's admission (no `Origin`, a loopback `Host`, never a preflight: 403 `ACCESS_DENIED` naming the rule) and then the bearer; the page gate, the CORS layer and the preflight's gate never see them.
- **`types.rs`** (263 lines) — `Mc*` request/response structs for endpoints whose SDK arg types lack serde derives. Endpoints with SDK serde support (batches 4-6) deserialize directly in handlers without wrapper types.

## Endpoint Map

All 28 endpoints, organized by batch:

| Batch | Method | Route | Handler | Mc* types needed? |
|-------|--------|-------|---------|-------------------|
| Core | GET | `/isAuthenticated` | `is_authenticated` | No (hardcoded JSON) |
| Core | POST | `/getPublicKey` | `get_public_key` | Yes (`McGetPublicKeyReq/Res`) |
| Core | POST | `/createSignature` | `create_signature` | Yes (`McCreateSignatureReq/Res`) |
| Core | POST | `/createAction` | `create_action` | Yes (`McCreateActionReq/Res`) |
| Core | POST | `/internalizeAction` | `internalize_action` | Yes (`McInternalizeActionReq/Res`) |
| 1: Status | GET | `/getHeight` | `get_height` | No (SDK result has serde) |
| 1: Status | GET | `/getNetwork` | `get_network` | No |
| 1: Status | GET | `/getVersion` | `get_version` | No |
| 1: Status | GET | `/waitForAuthentication` | `wait_for_authentication` | No |
| 2: Header | POST | `/getHeaderForHeight` | `get_header_for_height` | No (SDK args have serde) |
| 3: Crypto | POST | `/verifySignature` | `verify_signature` | Yes (`McVerifySignatureReq`) |
| 3: Crypto | POST | `/encrypt` | `encrypt` | Yes (`McEncryptReq`) |
| 3: Crypto | POST | `/decrypt` | `decrypt` | Yes (`McDecryptReq`) |
| 3: Crypto | POST | `/createHmac` | `create_hmac` | Yes (`McCreateHmacReq`) |
| 3: Crypto | POST | `/verifyHmac` | `verify_hmac` | Yes (`McVerifyHmacReq`) |
| 4: Tx workflow | POST | `/signAction` | `sign_action` | No (SDK args have serde) |
| 4: Tx workflow | POST | `/abortAction` | `abort_action` | No |
| 4: Tx workflow | POST | `/listActions` | `list_actions` | No |
| 4: Tx workflow | POST | `/listOutputs` | `list_outputs` | No |
| 4: Tx workflow | POST | `/relinquishOutput` | `relinquish_output` | No |
| 5: Certs | POST | `/acquireCertificate` | `acquire_certificate` | No (SDK args have serde) |
| 5: Certs | POST | `/listCertificates` | `list_certificates` | No |
| 5: Certs | POST | `/proveCertificate` | `prove_certificate` | No |
| 5: Certs | POST | `/relinquishCertificate` | `relinquish_certificate` | No |
| 6: Discovery | POST | `/discoverByIdentityKey` | `discover_by_identity_key` | No (SDK args have serde) |
| 6: Discovery | POST | `/discoverByAttributes` | `discover_by_attributes` | No |
| 6: Key linkage | POST | `/revealCounterpartyKeyLinkage` | `reveal_counterparty_key_linkage` | Yes (`McRevealCounterpartyKeyLinkageReq`) |
| 6: Key linkage | POST | `/revealSpecificKeyLinkage` | `reveal_specific_key_linkage` | Yes (`McRevealSpecificKeyLinkageReq`) |

## Decisions

- **Three-file split**: `mod.rs` owns router setup/middleware/TLS, `handlers.rs` translates between MetaNet JSON and SDK types, `types.rs` defines the MetaNet Client JSON shapes. SDK arg types with serde derives are deserialized directly in handlers (batches 4-6); types without serde (crypto, core endpoints, key linkage) need `Mc*` wrapper structs in `types.rs`.
- **SpendingLock (FIFO mutex)**: Only `createAction` acquires the lock. With limited UTXOs, concurrent spending requests would race on SQLite's write lock and get `SQLITE_BUSY_SNAPSHOT`. The lock queues them so each request sees the previous one's change output. All non-spending endpoints (crypto, queries, certs) remain fully concurrent. The lock is injected as an axum `Extension`.
- **The browser gate and the switch (#411, #414 L5b; `origin_gate.rs`, `powers.rs`)**: every route but `/arc-callback` requires an `Origin`; the originator a door judges is its host, lowercased, with its port when named (`origin_gate::originator_of`, `extract_originator`); the `Originator` header never stands in for a missing `Origin`, and an `Originator` header or a body's top-level `originator` naming another host is refused. No `Origin` is 400 `Origin header is required` (`VALIDATION_ERROR`). Then the seed: an originator `ALLOWED_ORIGINS` lists is admitted at every door and host route with no row (logged by name at start; unset seeds nothing). Otherwise each door asks its powers through `powers::Asker::ask` after its arguments parse (the design's door-to-kind map): a live grant row admits, a revoked one refuses 400 `ERR_PERMISSION_DENIED` at once, none or an expired one holds the call on its pending row until the owner answers (grant: the door runs; deny or the row deleted: 400 `Permission denied.`; shutdown: 503 `WALLET_BRIDGE_UNAVAILABLE`). A disconnect deletes the originator's open rows (the guard's drop, `Held`'s snapshot); held calls are capped 2 per originator and 4 in all (429 `ERR_PERMISSION_PENDING_LIMIT`). `createAction`'s spend (L6, `Asker::spend`) is asked last, inside the `SpendingLock`: its amount is the outputs' sum (W6); a live spending row admits while this UTC month's tally (`origin_spends`) plus the amount is at most its ceiling, equal admitting; past it, or with no row, the call is held (past a ceiling as a renewal) with the lock let go, then takes it again: `once` admits the one call and writes no row, `grant` is checked again; the door opens the admitted spend's row under the lock before the toolbox's call (a write the store refuses refuses the call by the store's class, nothing built), gives it the txid signed or the reference deferred on the toolbox's success (an amount of 0 and a seed-listed caller leave a row of 0 satoshis: a row says who prepared a payment, and a `sendWith` sends only its caller's own, bearer or not, `Asker::sender`, #147), and deletes it on any failure (the toolbox's refusal, a broadcast retired 502); `signAction` fills the txid, `abortAction`'s success deletes the row, and the month's tally leaves out a row whose transaction is `failed`, by whichever road it was retired, counting it again if its own proof brings it back (#692). The open doors and level 0 answer any page (W15), within a bound per originator in this process's memory (#541, `open_bounds.rs`): a presence door (`isAuthenticated`, `waitForAuthentication`) once a minute, the four chain doors together 60 a minute with a burst of 10, the level-0 powers the same on their own; past it 429 `ERR_RATE_LIMITED` naming the door and the window, with `Retry-After`; no row; the seed and the owner are outside it. The host routes answer the owner (no `Origin`, loopback `Host`) or the seed, never a page. CORS echoes every parsed `Origin` and answers its preflight. The bearer is checked ahead of the gate and never admits a page. GET status endpoints hardcode `"localhost"`.
- **Errors by type (#330)**: `error.rs` maps all twenty published `WalletRefusalClass` values directly. The classifier and its exception are deleted. Generic `WalletError` faults remain 400 `ERROR`; typed `TransportFault` is 502 `SERVICE_ERROR`, and `WalletBusy` remains 503 `STORE_BUSY` with `Retry-After: 1`. The review-actions carrier remains PR 332's. Missing typed fault and abort detail are CLI #342 / bsv-rs #439. The message is Display, never a source of classification. A8's allowlist stays empty.
  - Response body: `{"code": "ERROR_CODE", "message": "..."}`. Errors are also logged via `tracing::warn`.
- **Layer ordering**: the last layer added runs first: the body limit, tracing, the extensions, the preflight's gate, CORS, auth, the browser gate, a revoked row no body can change (`powers::refuse_revoked`: `listCertificates`, `discoverByIdentityKey`, `discoverByAttributes`), then the body is read (`lenient_json_body`, every request with a content type, so a text-typed body is capped and cleaned as a JSON-typed one, and a disagreeing body `originator` is refused). The caller is judged before any body is read (#753); every other door names its power from the body, so its rows are read after it. Nothing is built of a body before it is bounded: a parser reads a caller's bytes only through `json_body::Bounded`, which refuses one nested deeper than 64 levels by a scan that allocates nothing, 400 `VALIDATION_ERROR` as a body that is not JSON, at every door (the status doors, which use no body, too). `/arc-callback` judges its token, then reads its own body (1,000,000 bytes at most, the same depth, `BAD_JSON` past it). The body cap is 50 MiB (`BODY_CAP`) on every route but the two BEEF doors (`BEEF_DOORS`: `/createAction`, `/internalizeAction`), which have none: a valid BEEF is never refused for its size, the body is held whole, and the toolbox refuses invalid bytes only (`VALIDATION_ERROR`, 400, the offset and the kind). `ServerConfig` and `SpendingLock` are injected via axum `Extension`, not per-handler.
- **AtomicBEEF in createAction response**: The SDK returns standard BEEF with ancestors. The handler converts it to AtomicBEEF via `Beef::from_binary()` + `to_binary_atomic(&txid_hex)`. Falls back to raw tx bytes if conversion fails. Clients (x402, worm) expect AtomicBEEF format in the `tx` response field.
- **Graceful shutdown**: `run()` registers a ctrl-c signal handler via `tokio::signal::ctrl_c()` and uses `axum::serve`'s `with_graceful_shutdown()` to drain in-flight requests.
- **ServerConfig**: Holds optional `auth_token` (bearer auth) and optional `TlsConfig` (cert + key paths). Auth middleware checks bearer token only when configured; when `None`, all requests pass.

## Gotchas

- **`protocolID` capital D**: Serde's `rename_all = "camelCase"` produces `protocolId` (lowercase d), but the MetaNet Client sends `protocolID`. Every struct with this field needs `#[serde(rename = "protocolID", alias = "protocolId")]` (the six key-derivation requests get both from `key_request!` in `types.rs`). Same for `keyID`. Missing the rename silently drops the field; the rename (not an alias) is what serde names in a refusal (its `missing field` text says `protocolID`, #122 item 3).
- **Binary data as JSON number arrays**: The MetaNet Client sends `data`, `signature`, `tx`, `ciphertext`, `hmac` as `[0,1,2,...]` JSON arrays, not hex strings. Serde deserializes `Vec<u8>` from number arrays by default, which happens to match — but if you ever switch to hex encoding you'll break wire compatibility.
- **[2026-10-28, #277] Signable reference:** toolbox 0.14.0-beta.2 holds twelve decoded bytes. BRC-100 serves their base64 text through `spend_gate::reference_string`; `signAction` and `abortAction` receive that text unchanged. The beta.1 UTF-8 recovery is retired (toolbox #285, bsv-rs #105).
- **`inputs: Some(vec![])`**: `createAction` passes an empty inputs vec, not `None`. This signals to the SDK "I have no specific inputs, auto-select UTXOs" vs `None` which may have different behavior.
- **TLS is compile-time gated**: `--features tls` is required at build time. Requesting TLS without the feature compiled in returns a runtime error, not a compile error.
- **`/isAuthenticated` is always true**: It's a health check, not real auth verification. The actual auth gate is the bearer token middleware.
- **`parse_counterparty` special values**: Accepts `"self"` → `Counterparty::Self_`, `"anyone"` → `Counterparty::Anyone`, or a hex pubkey → `Counterparty::Other(PublicKey)`. Crypto endpoints pass counterparty as `Option<String>`, not required.
- **`parse_protocol_id` security levels**: Maps `0` → `Silent`, `1` → `App`, `2` → `Counterparty`. Any other value returns an error.
- **HMAC response is `.to_vec()`**: The `createHmac` handler returns `hmac.to_vec()` (the SDK returns `[u8; 32]`). This serializes as a JSON number array to match the MetaNet Client wire format.
- **`McCreateActionOutput` includes `basket`, `custom_instructions`, `tags`**: These optional fields are wired through to `CreateActionOutput`. Previously they were missing, which silently dropped basket assignments from HTTP callers like rust-bsv-worm.
- **`locking_script` is hex in JSON, bytes in SDK**: The `createAction` handler calls `hex::decode(&o.locking_script)` on each output. The MetaNet Client sends locking scripts as hex strings, but the SDK expects `Vec<u8>`.
- **`createAction` logs after dropping the spending lock**: The handler drops `_guard` explicitly before logging, so the tracing call doesn't hold the lock.
- **`no_send_change` and `send_with_results` use `serde_json::to_value`**: These fields are serialized to `serde_json::Value` to pass through whatever the SDK returns without needing concrete types.

## Related

- [Root CLAUDE.md](../../CLAUDE.md) — project architecture and conventions
- [Commands](../commands/CLAUDE.md) — CLI commands including `daemon` and `serve` that start this server
