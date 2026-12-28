# Architecture: the dataflow and the invariants (#83)

For an engineer who has not read the rulings corpus. This document follows
one spend, one received payment and one repair pass through the tree, names
the file and the function at every hop, states the invariants the code
keeps, and maps every file under `src/` to the machine of the stack it
serves. It restates no rule: where a rule binds, the stack's charter is
cited by section (`~/bsv/bsv-stack-lean/docs/charters/wallet.md`,
`tracker.md`, `broadcaster.md`, read with
`git -C ~/bsv/bsv-stack-lean show origin/main:<path>`), and the test that
holds it today is named. Every claim about behaviour cites a file and line
of this tree at `0.18.0` on `beta` (`08f1f05`), or a test by name; a claim
read from a doc comment and not run or read in the code it describes is
marked `[D]`. The diagrams are Mermaid source; no renderer is in the tree,
so they render where Markdown is viewed (GitHub does) and there is no SVG.

Line numbers are those of `08f1f05`; a later commit moves them, the
function names stay. Each citation names a Rust identifier before its
range in the same sentence or table cell, so `git show 08f1f05:<file>`
finds it; no check holds the citations. Later modules and tests without
coordinates at this pin are cited by name.

## 0. The shape, in one paragraph

One binary, two doors. A CLI command (`Commands`, `src/main.rs:68-229`, one arm per
`Commands` variant of `src/cli.rs`) loads a `WalletContext`
(`src/context.rs:8`) and calls one `run` in `src/commands/`. An HTTP server
(`make_router_owing`, `src/server/mod.rs:202`) serves the 28 BRC-100
endpoints of `src/server/handlers.rs` in the MetaNet Client's JSON
(`src/server/types.rs`), plus five routes that are not BRC-100
(`/permission-audit`, `/permission-audit/reset`, `/chain-feed`,
`/tx/{txid}`, `/arc-callback`; `permission_audit`, `src/server/mod.rs:225-304`). Both doors stand on the same engine, the
toolbox `bsv-wallet-toolbox-rs` (`Wallet<StorageSqlx, Services>`: the
coins, the locks, the signing, the posting, the monitor), and the toolbox on
`bsv-rs`. Around the toolbox's doors this crate adds the hosts of two stack
machines: the spend gate (`src/spend_gate.rs`, the wallet charter's section
2 applied to coin selection) and the tracker host (`src/tracker_host.rs`,
the tracker charter's sections 0 and 2: one word per transaction, written only from
headers and proofs). `daemon` (`run`, `src/commands/daemon.rs:10`, through
`start`, `src/commands/daemon_tenant.rs:39`) runs the toolbox's monitor, the header
service's chain-event feed (`chain_feed::run`, `src/chain_feed.rs:167`), the served pass
(`spawn_served_loop`, `src/broadcast_reconcile.rs:693`) and the server; `serve`
(`run`, `src/commands/serve.rs:6`) runs the server and the served pass only. The
one headers machine is the header service at `CHAINTRACKS_URL`
(read at start where the services are built, `CHAINTRACKS_URL` at
`src/services_env.rs:234`, and by the tenant, `CHAINTRACKS_URL` at
`src/commands/daemon_tenant.rs:101`; the later #80 `src/config.rs` reads it
after the pin; required where services are built,
no default: `chaintracks_url_for`, `src/services_env.rs:48`); explorers are asked only
from the files `tests/http_client_holders.rs` lists.

## 1. One spend

```mermaid
flowchart TD
    A["Caller: POST /createAction<br/>or send / drain / split / gift-send"] --> B["Door<br/>server/mod.rs make_router_owing, auth_middleware<br/>handlers.rs create_action<br/>commands/send.rs run"]
    B --> C["Spending lock (FIFO)<br/>handlers.rs:585"]
    C --> D["Spend guard<br/>spend_guard.rs run"]
    D --> E["Spend gate<br/>spend_gate.rs create_action, run_gated, assess_inner"]
    E -->|"creators, one header read"| F["Tracker host<br/>tracker_host.rs read_creators<br/>HeaderSnapshot::take"]
    F -->|"tip + headers"| HS["Header service<br/>CHAINTRACKS_URL"]
    E -->|"the offer"| G["Toolbox<br/>Wallet::create_action_offering<br/>allocate within the offer, sign, post"]
    G -->|"POST"| BR["Broadcasters<br/>Arcade / ARC (hints)"]
    G --> H["Broadcast's word<br/>broadcast_follow_up.rs disposition<br/>post_word.rs post_word"]
    H --> I["Verifier<br/>broadcast_follow_up.rs follow_up<br/>broadcast_verify.rs verify_report<br/>apply_presence_report"]
    I -->|"status reads"| BR
    I -->|"GET /tx/hash"| X["Chain indexes<br/>WoC, Bitails, BananaBlocks"]
    I --> J["Answer<br/>McCreateActionRes / AppError<br/>handlers.rs"]
    G -. "rows: transactions, outputs, proven_tx_reqs" .-> K["Tracker's word<br/>tracker_host.rs tick (served pass)<br/>arc_ingest.rs ingest_arc_payload (push)"]
    K -->|"proof when due"| HS
    L["Chain feed<br/>chain_feed.rs run<br/>tracker_host.rs deliver_chain_event"] -->|"recheck by root"| K
    HS -->|"events stream"| L
    K -. "next spend reads the row" .-> F
```

**Hop 1, the door.** Over HTTP the request passes the layers including
`DefaultBodyLimit` (`src/server/mod.rs:308-317`) in the order a layer added later runs earlier: the
body cap (none on the two BEEF doors, `DefaultBodyLimit`, `src/server/mod.rs:238-245`),
tracing, the extensions (`ServerConfig`, the `SpendingLock`, the
`BroadcastVerifier`), the bearer auth (`auth_middleware`,
`src/server/mod.rs:110`) before any body is read, then the lenient JSON body,
CORS, and `heal_owed` (`src/server/mod.rs:308`), which retries the start's
heal before any handler runs. `create_action` (`src/server/handlers.rs:473`) reads the
originator from `Origin` or `Originator` (`extract_originator`,
`src/server/handlers.rs:102`), reads the action's word for R1 (d) from the
body's `allowPending` and nowhere else
(`AllowPending::from_json`, `src/server/handlers.rs:483`,
`src/spend_gate.rs:251`), maps the MetaNet shapes to the SDK's
`CreateActionArgs` (outputs with `basket`, `customInstructions`, `tags`;
caller-named inputs; `src/server/handlers.rs:499-564`) and records the
permission audit entry (`spend_entry`, `src/server/audit.rs:118`). A command does the same
without HTTP: `send` (`run`, `src/commands/send.rs:9`), `drain`
(`run`, `src/commands/drain.rs:12`), `split` (`run`, `src/commands/split.rs:17`) and
`gift-send` (`run`, `src/commands/gift_send.rs:71`) each build their args, read the
word from `--allow-pending` and `--coin` before the wallet is opened
(`word`, `src/main.rs:233`), and heal any hold a 0.15 process left
(`heal_before_spend`, `src/spend_gate.rs:1328`); the four copies of this
sequence are what #78 folds into one.

**Hop 2, the lock.** The served door takes the process-wide FIFO mutex
(`spending_lock`, `src/server/handlers.rs:585`) and holds it through the guard, the gate, the
toolbox's allocation, signing and immediate post, releasing `_guard` (`src/server/handlers.rs:604`) before the answer is built. The commands take
no lock: a command is one process. This is the hold #86 shortens to the
allocation alone.

**Hop 3, the guard.** `spend_guard::run` (`src/spend_guard.rs:70`) begins by
reserving the inputs of an earlier version's respend (`respend::reserve_inputs`
in `src/respend.rs`, rewritten after the pin), then releases every hold whose transaction a status
source now holds and holds every spendable coin of a transaction whose last
word is the toolbox's immediate-refusal note (`immediateBroadcastHint`,
`src/server/post_word.rs:25`) with no status source holding it since
(`IMMEDIATE_HINT`, `src/spend_guard.rs:78-151`). It writes `spendable` and its own
`spend_guard_holds` table only, never a transaction or request word
(`src/spend_guard.rs:14-22`). Over HTTP a fault here is answered by its type
(`AppError::from_pre_door`, `src/server/handlers.rs:196`: the store busy is
503 `STORE_BUSY`, anything else 500).

**Hop 4, the gate's offer.** `spend_gate::create_action`
(`src/spend_gate.rs:1371`) refuses a scoped word that names a coin this
wallet could not spend under it before anything else is read
(`check_scope`, `src/spend_gate.rs:1463`; `GateError::Scope`, the route's
400); judges every caller-named input coin by coin (`assess_named`,
`src/spend_gate.rs:1185`; one held is `INPUT_NOT_OFFERED`, 403); strips any
caller's copy of the rule label and appends the gate's own when the word is
on (`RECEIVED_PENDING_LABEL`, `src/spend_gate.rs:1437-1443`), so the toolbox
writes the word inside the action's own transaction. `run_gated`
(`src/spend_gate.rs:1509`) then reads the candidates (`candidates`,
`src/spend_gate.rs:922`: change coins of the default basket, unspent, their
transaction `completed` or `unproven`, with the frozen record joined) in the
toolbox's own preference, a batch of creators at a time
(`assess_inner`, `src/spend_gate.rs:1044`; `BATCH` 32,
`src/spend_gate.rs:134`), until the coins offered cover the outputs plus a
margin (`FEE_MARGIN`, `src/spend_gate.rs:136`); a creator the header
service did not answer for is read once more after a two-second pause, once
per call (`read_batch` in `src/spend_gate.rs`, #59). Each coin's hold or offer is
`hold_reason` (`src/spend_gate.rs:878`) over its creator's reading: mined at
depth and not suspect, offered; our own `made` change under
`SPEND_OWN_CHANGE`; a received pending coin under this action's word and
within its scope; a stale creator's coin under the same rules, as a pending
one's (ruling 7a, #162); frozen, rejected, conflicted, abandoned or under an
open split, held with its reason. After the door, the lineage
(`lineage_candidates`, one read of the store for the whole call, #163):
our own coin whose creator spent an output of a dead action of this
wallet, made or received, or of one of its dead lineage, is held
`dead lineage: ancestor <txid> <word>` under every rule and word, mined
included. Dead is the tracker's stored word `conflicted`, `rejected` or
`abandoned`, or the toolbox's `failed` status (the CLI's abandon), read as
the door reads it: a candidate holding a proof is read only when one of
its heirs is an eligible creator of the call (for the allocation every
eligible creator, later lazy batches included; for the named door the
eligible named creators), with its creators in one `read_creators` call; the allocation's door and `createAction`'s
named inputs re-read once what faulted (`read_batch`); The dead set is derived after each door's reading, and
a proof that checks reads it mined, so it is not dead (`Lineage::dead`;
`lean/Wallet.lean` `State.skel`, `lean/Tracker.lean`
`onProof_of_rootChecks`). The offer is capped at the largest
`OFFER_CAP` coins (`src/spend_gate.rs:146`, `cap_offer`).

**Hop 5, the creators' reading.** The gate reads no explorer and decides
from the wallet's own rows and one read of the header service:
`read_creators` (`src/tracker_host.rs:2029`) loads each creator's tracker
row or, failing one, the toolbox's stored merkle path (`proven_txs`) as a
row's input, takes one `HeaderSnapshot` (`HeaderSnapshot::take`, `src/tracker_host.rs:150`: the tip
once, one header per height a stored path names), replays each row against
it (`TrackedRow::replay`, `src/tracker_host.rs:658`: a stored path is
checked again, never trusted by age), runs the charter's spend guard
(`readme_spend_guard`, `src/tracker_host.rs:1937`: a spend attempt, then a
recheck), and reads the depth (`deep_enough`, `src/tracker_host.rs:2101`,
the tip is 1, `SPEND_DEPTH` the floor of 1) and the open-split floor
(`open_split_floor`, `src/tracker_host.rs:2139`). Nothing is written here:
the rows are not stored back (`read_creators`, `src/tracker_host.rs:2027-2029`). A header
service fault is a `CreatorReading` with `headers_fault` set
(`src/tracker_host.rs:1985-2010`), which the gate reads as "could not look",
never as a hold on the coin.

**Hop 6, the toolbox's allocation and signing.** `run_offered`
(`src/spend_gate.rs:1355`) makes the one call,
`Wallet::create_action_offering(args, originator, offer)`: the toolbox
allocates within the offer and locks within it in its one write transaction
(held by the test `the_offer_allocates_only_the_offered_coins_and_writes_no_hold`,
`src/spend_gate/tests.rs:845`), signs, and posts to the broadcasters it is
configured with (`services_options_from_env`, `src/services_env.rs:228`, the pinned
environment-to-services resolver; the later `Config` is read once at start) `[D]` the toolbox's internals beyond what the tests drive. When
it answers `Insufficient funds` or `Unspendable coin:` on a lazy offer, every
coin is read and the call made once more (`assess_inner`, `src/spend_gate.rs:1525-1554`; the
unspendable case held by
`an_unspendable_coin_in_the_lazy_offer_falls_through_to_every_coin`,
`src/spend_gate/tests.rs:898`); when that fails for
funds the refusal lists every coin held back with its reason and the coins
live actions hold (`refusal`, `src/spend_gate.rs:1557`; `locked`,
`src/spend_gate.rs:981`), and when the coins held on the header service's
fault could have covered the action the refusal is `HEADERS_UNAVAILABLE`
instead (`headers_fault`, `src/spend_gate.rs:1573-1578`).

**Hop 7, the broadcast's word.** The toolbox's answer carries
`sendWithResults`: `unproven` is a broadcaster's acceptance, `sending` is no
accepting word (a refusal, a transient fault, no broadcaster reached), and
`disposition` (`src/server/broadcast_follow_up.rs:71`) reads it as
`Accepted`, `Ambiguous` or `NotBroadcast` (`noSend`,
`acceptDelayedBroadcast`, a deferred-signing template). For a `sending`
result the answer carries the request's own word, read from its history
(`post_word`, `src/server/post_word.rs:62`; `src/server/handlers.rs:685-690`):
the refusal is a hint on the record, the inputs stay locked, nothing is
released.

**Hop 8, the verifier.** `follow_up` (`src/server/broadcast_follow_up.rs:117`)
spawns the presence probe for an accepted broadcast and answers at once;
runs it inline for an ambiguous one. The probe
(`BroadcastVerifier::verify_report`, `src/broadcast_verify.rs:732`) asks the
broadcaster the wallet submitted through, then the chain indexes as
one question (`ask_chain_indexes`, `src/broadcast_verify.rs:948`: WoC,
Bitails, BananaBlocks with a rotating start), over a schedule of rounds
(`delay_before_round`, `src/broadcast_verify.rs:709`). A chain-index hit ends it as `Confirmed`
with chain evidence; a store holding the bytes ends it as `Confirmed`;
`Rejected` needs the broadcaster's and the chain indexes' clean absences
both (`AbsenceAuthority`, `src/broadcast_verify.rs:294`; `is_definitive`,
`src/broadcast_verify.rs:398`); anything less is `Inconclusive`.
`apply_presence_report` (`src/server/broadcast_follow_up.rs:190`) writes
network evidence to the toolbox's broadcast memory for the txid and for
every unproven ancestor the package carried, and on `Rejected` asks the
retire guard (`retire_guard::broadcaster_took`, `src/retire_guard.rs:47`:
the wallet's own request, memory and tracker rows) before
`retire_rejected_broadcast` (`src/server/broadcast_follow_up.rs:296`), the
toolbox's release-rule path; a transaction a broadcaster took is kept. An
inline `Rejected` that retired the transaction answers 502
`BROADCAST_REJECTED` (`AppError::broadcast_rejected`, `src/server/handlers.rs:678-683`;
`AppError::broadcast_rejected`, `src/server/handlers.rs:281`). A store fault
after the post is logged with its marker and never the call's error
(`post_broadcast_follow_up_write_failed`,
`src/server/broadcast_follow_up.rs:203-240`). The commands run the same
verifier and the same follow-up inline (`after_post`, `src/not_settled.rs`), and
one judgment (`judge`, there) says for them and for the served doors whether the
payment was sent, was not sent, or is not settled.

**Hop 9, the answer.** The BEEF the toolbox returns is converted to
AtomicBEEF for the `tx` field (`atomic_beef`, `src/server/handlers.rs:616-634`); the
deferred-signing reference is decoded back to the string the toolbox keys
its cache by (`reference_string`, `src/spend_gate.rs:699`); the body is
`McCreateActionRes` (`src/server/types.rs`). At the pin a refusal is
`AppError` (`src/server/handlers.rs:122`), with the text-to-status mapping in
`AppError::classify` (`src/server/handlers.rs:132`). The gate's typed errors
reach `from_gate_error` (`src/server/handlers.rs:234`: 503
`HEADERS_UNAVAILABLE`, 400 `VALIDATION_ERROR`, 403 `INPUT_NOT_OFFERED`, 402
`INSUFFICIENT_FUNDS` with `offeredSatoshis` and `held`); a wallet error's
busy variant reaches `from_wallet_error` (`src/server/handlers.rs:213`),
and a pre-door store busy is read by `store::is_store_busy`
(`src/store.rs:75`). The later #81 extraction put the status table in `src/server/error.rs`.
At beta.3, #330 removes the temporary text classifier and maps the published
reference classes directly. `every_reference_class_has_a_host_answer` and
`the_typed_wallet_busy_from_the_door_is_503_retry_after_one` hold that mapping.
Under `--json` the
commands print the same body and exit 1 (`refused_as_json`,
`src/spend_gate.rs:570`; `busy_as_json`, `src/spend_gate.rs:598`).

**Hop 10, the tracker's word.** The transaction now has rows in the
toolbox's `transactions` and `proven_tx_reqs`. The served pass
(`run_served_pass`, `src/broadcast_reconcile.rs:653`, every
`BROADCAST_RECONCILE_INTERVAL_SECS`, spawned by `spawn_served_loop`,
`src/broadcast_reconcile.rs:693`, from `src/commands/daemon_tenant.rs:167`
or through `spawn_serve_loop`, `src/broadcast_reconcile.rs:679`, from
`src/commands/serve.rs:44`) runs the tracker's pass
(`tracker_host::tick`, `src/tracker_host.rs:1304`): the action has had its
row since its signing (`tracker_host::signed_word`, called by the spend
gate's door after the toolbox's call, `built` and its take heard, #659);
every `unproven` or `sending` transaction of the wallet with no row is
adopted at `built`
(`src/tracker_host.rs:1317-1325`), the broadcasters' words in the broadcast
memory are fed as hints (`MemoryHints`, `src/tracker_host.rs:259`), the
clock ticks, and for each re-ask that is due one proof is asked of the
toolbox's couriers (`Courier`, `src/tracker_host.rs:321`) and checked by
the tracker against the snapshot. A proof also arrives pushed: Arcade's
webhook (`arc_callback`, `src/server/mod.rs:328`; `ingest_arc_payload`,
`src/arc_ingest.rs:61`, the toolbox's one judgment for the SSE frame and the
webhook) and, under `daemon`, the monitor's own backstop (`[D]` the
toolbox's `check_for_proofs`; its provider logged by
`log`, `src/backstop_log.rs:86`). The word is served at `GET /tx/{txid}`
(`tx_word`, `src/server/mod.rs:629`; `stored_word`,
`src/tracker_host.rs:901`) as a view; nothing is decided from it.
The same pass checks the toolbox's stored proof of each completed creator
of a coin we hold (`adopt_proven`). A creator whose stored proof does not
parse or check is marked (its pause, `asks` and `next_ask_at`), and three
rules hold (#328, the owner's word of 2026-11-01): under the daemon's feed,
the feed's tip event clears the dead-row marks as the served pass's header
move does (`end_dead_row_pauses` in `src/store.rs`, called by
`deliver_chain_event` on a tip); a failing row is reported once on its mark
and again only on a change of its state (a different fault class, the mark
cleared, the row offered again), the state kept in `tracker_adopt_checks`;
and a could-not-look fault (`Unavailable`, `Headers`) takes the age re-ask's
backoff like any other fault, never the parse fault's pause, with no mark and
nothing stored on the row. Each is checked by its test:
`a_marked_row_under_the_feed_clears_at_the_next_tip_not_after_its_pause`,
`a_failing_row_is_reported_once_and_again_on_a_change_of_its_fault` and
`a_creator_answered_unavailable_takes_the_backoff_and_no_mark`.
The webhook's ingestion has an eight-second deadline
(`ARC_CALLBACK_DEADLINE`, `ingest_arc_before_deadline`, added after this map's
pin), below [Arcade's ten-second POST timeout at `1ae1208e64b77b64818044d606638939d9f1834a`,
`config/config.go:1291`](https://github.com/bsv-blockchain/arcade/blob/1ae1208e64b77b64818044d606638939d9f1834a/config/config.go#L1291).
Expiration drops the ingest future and serves `Kind::StoreBusy`: 503
`STORE_BUSY` with `Retry-After: 1`. Its message and warn log say
`the arc-callback deadline of 8s elapsed before the toolbox answered (the store or the header service)`.
The route cannot identify the wait: an inline MINED proof also checks its root
with the header service, whose toolbox 0.13.0 client has a 30 s timeout.
A typed busy that arrives sooner keeps its existing message.
The one-second cases `arc_callback_deadline_seen`,
`arc_callback_deadline_in_block` and `arc_callback_deadline_mined`, and the
eight-second `arc_callback_deadline_served_default_is_eight_seconds`, time the
answer under a held store lock. `arc_callback_deadline_slow_tracker_on_idle_store`
checks a delayed header answer with an idle store, no stored proof or completion
on timeout, and successful delivery when the header answer is ready. The seen
status and memory writes that precede the root check remain.
The two store waits in toolbox 0.13.0 are writes: broadcast memory's
`BEGIN IMMEDIATE` (its busy is swallowed by `record_broadcast_status_quiet`),
then the request `UPDATE`. They are separate statements without a transaction
around both. Cancelling the unacknowledged `BEGIN` rolls it back, but a running
request `UPDATE` can finish after cancellation: the request becomes `unmined`,
the transaction stays `sending`, and broadcast memory is empty.
`arc_callback_deadline_cancel_before_write_retries_are_idempotent` checks the
one-second cancellation; `arc_callback_deadline_write_landed_retries_converge`
uses six seconds (between the two five-second ceilings, saving two seconds per
path versus the served eight), reads the partial rows on the writer after
release, and checks that one retry equals a clean delivery and another leaves
those rows unchanged on all three paths. Conditional status updates, the
broadcast ladder's upsert, and the proof transaction make retries converge.
The toolbox's two writes and waits remain toolbox #205.
The daemon's relay poller (`ingest_relay_items` in
`src/commands/daemon_tenant.rs`, tested by
`relay_busy_cursor_retries_after_release_in_order`) holds its acknowledgement
cursor below an item that meets a typed busy store and stops that batch,
waiting one extra poll tick before retrying it and the later items, while
successful ingests, refused proofs and malformed payloads still advance the
cursor (#248). It has no sender waiting for an HTTP answer and takes no
ingestion deadline.

**Hop 11, the feed.** Under `daemon` the chain-event feed
(`chain_feed::run`, `src/chain_feed.rs:167`) replays the header service's
journal from the stored cursor and then holds its stream
(`Feed::replay`, `src/chain_feed.rs:343`; `Feed::stream`,
`src/chain_feed.rs:376`). Each envelope goes to `deliver_chain_event`
(`src/tracker_host.rs:2344`): the rows the event names by index (mined at or
above a fork, reorg or split height; marked rows for a tip; the rows on an
invalidated block's hash; `ChainEvent`, `src/tracker_host.rs:2361-2394`) are replayed
against the new branch's headers, read before the write lock
(`HeaderSnapshot::take`, `src/tracker_host.rs:2403-2408`), and `Tracker::on_chain` rechecks each by
its stored root. The deactivated set in `deliver_chain_event` holds a
reorg's supplied headers and an invalidated block at each named row's stored proof height,
with the hash matched by `header_hash` and the root computed from `bump`.
It keeps every deactivated hash at a height, never one in place of
another, so a kept invalidation survives a later reorg's header at its
height and a kept reorg survives a later invalidation's: the new branch
has no answer where the service answers any of them, and the stored proof
replays against the deactivated header whose hash is the row's
`header_hash` (else the latest event's at that height), the header it was
checked against, as checked by
`a_reorg_at_a_kept_invalidations_height_keeps_the_invalidation`,
`an_invalidation_at_a_kept_reorgs_height_keeps_the_reorg` and
`two_kept_events_at_one_height_replay_the_proof_against_its_own_header`.
`lowercase_chain_event` normalizes hash, root and txid fields before delivery
and when kept events decode for replay, as checked by
`an_uppercase_invalidated_alert_matches_the_lowercase_alert`,
`an_uppercase_kept_invalidation_matches_lowercase_on_read_and_tip`,
`an_uppercase_reorg_matches_the_lowercase_reorg`,
`an_uppercase_frozen_outpoint_is_recorded_lowercase_and_held` and
`kept_events_normalize_hash_fields_in_every_arm`.
Split keys follow bsv-tracker 0.8.0's `split:<64 hex digits>` contract: the
common ancestor's display-order hash accepts either case. Both `split` and
`splitResolved` lowercase that hash at delivery, preserving the `split:`
prefix. `read_open_splits` also normalizes records stored before that rule;
case variants collapse to one entry at the lower fork height, preserving
every affected coin's hold. Resolution in either case clears the open floor
and releases that hold, as checked by
`a_split_opened_uppercase_resolved_lowercase_clears_its_floor_and_offers_its_coin`,
`a_split_opened_lowercase_resolved_uppercase_clears_its_floor_and_offers_its_coin`,
`a_stored_uppercase_split_resolved_lowercase_clears_its_floor_and_offers_its_coin`,
`a_split_resolved_in_the_same_case_clears_its_floor_and_offers_its_coin` and
`stored_split_case_variants_keep_the_lower_floor_until_resolved` in
`tracker_host::tests`. A malformed stored key without the `split:` prefix
keeps its spelling and holds the floor without a panic, as checked by
`malformed_stored_split_keys_hold_the_open_floor_without_panicking` in the
same module. Other key shapes are refused by the decoder before delivery.
`an_invalidated_block_holds_its_coin_until_a_tip_rechecks_it` checks that
when the service still answers that hash, the new branch has no answer
there: the word stays suspect with `recheck`, and the stored event
reconstructs that deactivation on reload. The stored proof checks against
the old header and the event rechecks against the new branch.
A tip reads kept reorgs and invalidations alike: if replay already cleared
its mark on a new header carrying the same root, delivery stores only plain
`mined` (not suspect, no re-ask) and clears the stored re-ask and kept events,
leaving no row for the next tip to select. Whenever a plain `mined` row
settles whose checked header those events deactivated, in either loop of
delivery (a tip's own update, a reorg or invalidation that settles at once,
or this tip fallback), the stored hash is the header the recheck stood on:
the snapshot's header at the proof's height, with the same merkle root.
An invalidation of that new block therefore selects the row and holds
its coin. With no kept events, replay checks the proof against that live
header; a kept event still deactivating the stored hash selects it in
`OldBranch`, preserving #233's replay invariant. The crate could carry
this replacement itself by updating the checked header on a matching
recheck; that is bsv-tracker #30, not part of this change.
A stored verdict's recheck leaves the row untouched by this fallback.
`a_reorg_on_a_lagging_service_then_a_same_root_tip_settles_the_row`
checks that the stored word agrees with the spend door;
`a_settled_row_is_not_selected_by_the_next_tip` checks the next tip leaves it
untouched. `same_root_tips_leave_a_kept_reorg_with_a_stored_verdict_unchanged`
checks that a verdict's recheck changes neither the word nor the kept events
on two tips. `a_reorg_on_a_lagging_service_then_a_moved_root_tip_reads_stale`
guards beta's unchanged moved-root reading. The tip fallback changes no
other event's delivery; the stored-hash rule applies on whichever event
settles the row, as checked by
`a_settled_reorg_tracks_the_new_header_and_holds_its_invalidated_coin`,
`a_settled_invalidation_tracks_the_new_header_and_holds_its_invalidated_coin`,
`an_immediate_settle_tracks_the_new_header_and_holds_its_invalidated_coin`
and `plain_mined_without_kept_events_stores_its_checked_header`.
`an_invalidated_blocks_moved_root_reads_stale_after_the_next_tip` checks
that a later tip on a moved root stores `stale` with `reorg@<height>`.
`an_invalidated_block_whose_root_already_moved_reads_stale_at_delivery`
checks the same stale word when the service already answers another root
at delivery, its retained proof and event after a tick, and its coin under
the pending tier's rule.
`an_invalidated_hash_no_row_was_checked_against_changes_nothing` guards
beta's unchanged behaviour for an unrelated hash; it is not evidence of
the invalidation fix. On a new header: the same root, the word stands
(`a_reorg_whose_new_block_carries_the_root_moves_nothing_and_fetches_nothing`,
`src/chain_feed_tests.rs:716`); the root gone, `stale` with the re-ask
`reorg@<forkHeight>` (`a_reorg_on_the_feed_stales_the_word_and_the_new_proof_mines_it`,
`src/chain_feed_tests.rs:192`); no header, suspect until the next tip
(`step_3_a_reorg_before_the_service_moves_leaves_the_word_suspect_until_the_next_tip`,
`src/chain_feed_tests.rs:679`).
A freeze writes `frozen_outpoints` (`src/tracker_host.rs:2409-2420`); the
cursor is written in the same transaction (`tracker_meta`, `feed_cursor`).
A fault stops the loop at its cursor and is served at `GET /chain-feed`
(`chain_feed_status`, `src/server/mod.rs:597`). The next spend's hop 5 reads
these rows: the loop closes without a sweep.

After the pin (#618), the daemon holds no stream and no feed task: the
served pass pulls the journal by its page endpoint before each tick, one
`GET /events` from the stored cursor, more only while the page says
`hasMore` (at most 20 pages a pass), none between passes; `chain_feed::run`,
`Feed::stream` and the reconnect loop are gone. Each delivery still goes to
`deliver_chain_event` with the cursor stored in the rows' transaction. A stop
(an `unreadable` item, a decode fault, 410, 409, another 4xx) ends every
later pull; a timeout, a 408 or a 5xx fails that pass's pull and the tick still runs; a 429 or a 403 pauses the pull (its `Retry-After` within an interval and an hour, else an hour), then one request. Every pass keeps its ring of tips and reads again by it the mined rows whose block was replaced; the events were delivered before it, and one that comes after it leaves alone a row that is not on the branch it names. With `BROADCAST_RECONCILE=0` hop 5 begins one page read at use, before it reads the creators, once an interval at most (`chain_feed::FeedAtUse`): it waits for the read 3 s at most and the read finishes outside it (#710), in a task of its own beside the tenant's server (`chain_feed::serve_beside`, ended and joined when the server ends), each read under an unwind guard: a read that panics ends alone, logged at error once naming the tenant, and the next due act begins another. A pause is the process's, one for every tenant at a header service (`chain_feed::FeedPauses`), and ends at a 200 alone: any other answer at its end keeps it, one request an interval; `GET /chain-feed` serves `paused` only while one stands (`chain_feed::served`).

## 2. One received payment

```mermaid
flowchart TD
    A1["Counterparty: POST /internalizeAction<br/>(AtomicBEEF, outputs, remittance)"] --> D1["Door<br/>handlers.rs internalize_action, internalize_args"]
    A2["Operator: receive txid [vout]"] --> R["Couriers<br/>commands/receive.rs receive_txid_from, fetch_beef_and_vout"]
    R -->|"GET /tx/{txid}/beef"| W["WhatsOnChain<br/>explorers.rs woc_beef"]
    R -->|"GET /tx/{txid}/hex + checked proof"| BB["BananaBlocks<br/>explorers.rs bananablocks_raw_tx<br/>services.get_merkle_path"]
    R -->|"get_beef"| S["Toolbox services ladder<br/>receive.rs second_courier"]
    R --> V["vout_paying<br/>receive.rs"]
    A3["Operator: fund beef_hex --vout"] --> F1["commands/fund.rs internalize_beef<br/>atomic_beef.rs ensure_atomic"]
    V --> F1
    D1 --> T["Toolbox<br/>Wallet::internalize_action<br/>ancestry complete, every root against the header service"]
    F1 --> T
    T -->|"roots"| HS["Header service"]
    T --> O["Rows: a received transaction (is_outgoing 0),<br/>its outputs as coins, a request"]
    O --> P["Answer<br/>accepted + the post's word<br/>post_word.rs"]
    O -. "adopted" .-> K["Tracker's word<br/>tracker_host.rs tick"]
    O -. "next spend" .-> G["Spend gate<br/>spend_gate.rs hold_reason<br/>received + no proof: held unless this action's word names it"]
```

**Hop 1, the door.** `internalize_action` (`src/server/handlers.rs:716`)
reads the originator, maps the MetaNet body to `InternalizeActionArgs`
(`internalize_args`, `src/server/handlers.rs:752`: `paymentRemittance` and
`insertionRemittance` passed through, `basket` and `tags` kept) and strips
the gate's rule label from the caller's labels
(`strip_rule_label`, `src/server/handlers.rs:777-780`; `strip_rule_label`,
`src/spend_gate.rs:746`), so a forged label grants nothing. The strip
compares a label after the toolbox's own normalization (ECMAScript trim,
U+FEFF included, then lowercase), as the toolbox stores it. The body cap is
off on this door (`DefaultBodyLimit`, `src/server/mod.rs:242-245`): a valid BEEF is never
refused for its size, invalid bytes are refused at their offset
(`served_beef_doors.rs`, `an_invalid_beef_over_the_old_body_cap_is_refused_at_its_byte`).

**Hop 1', the couriers (`receive`).** A payment to the bare deposit address
arrives with no BEEF, so `receive_txid_from` (`src/commands/receive.rs:45`)
fetches one through a ladder (`fetch_beef_and_vout`,
`src/commands/receive.rs:83`): WhatsOnChain's BEEF route
(`Explorers::woc_beef`, `src/explorers.rs:316`), then BananaBlocks' bytes
bound to the txid with a merkle path the wallet's services return only after
its root met the header service (`bananablocks_courier`,
`src/commands/receive.rs:141`; `bananablocks_raw_tx`,
`src/explorers.rs:332`), then the toolbox's `get_beef`
(`second_courier`, `src/commands/receive.rs:171`). A fault at a rung (a 429,
a closed rung, bytes that do not hash, no checked proof) moves to the next
at once; no courier delivering is "could not look" with every reason
(`second`, `src/commands/receive.rs:110-127`; the test
`no_courier_delivering_is_could_not_look_with_both_reasons`,
`src/commands/receive.rs:535`). The paying output is read from the
delivered transaction's own bytes, never from an explorer's decode
(`vout_paying`, `src/commands/receive.rs:194`). Every explorer call logs
`explorer_call` (`log_call`, `src/explorers.rs:415`). `fund` takes the BEEF
as an argument and goes to hop 2 directly (`internalize_beef`,
`src/commands/fund.rs:23`), after `ensure_atomic` (`src/atomic_beef.rs:16`)
refuses invalid bytes and prepends the AtomicBEEF header. The sender's
identity for a bare-address payment is the BRC-29 "anyone" key
(`KeyDeriver::anyone_key`, `src/commands/fund.rs:30-31`;
`KeyDeriver::anyone_key`, `src/brc29.rs:19`).

Ahead of hop 2, this host checks every BEEF it hands the toolbox's door:
an entry of exactly 64 bytes that names a BUMP, or that any merkle path
of the bundle carries, is refused by name, nothing stored (BRC-237; bsv-rs's advisory
GHSA-jjhc-7hvh-c3hm; `src/proof_length.rs`).

**Hop 2, the toolbox's check.** `Wallet::internalize_action` refuses an
incomplete ancestry and checks every merkle root the BEEF carries against
the header service before anything is stored (`[D]` the toolbox's
`internalize_action.rs`, cited at `src/spend_gate.rs:39-43`; held on this
side by `l2_stub_refusal_names_txid_courier_reason_and_stores_nothing`,
`src/commands/receive.rs:296`, and `test_internalize_action_invalid_tx`,
`tests/integration.rs:866`). What it stores is a received transaction
(`is_outgoing` 0), its outputs as coins of the default basket, and a
request for the transaction's own post.
The CLI judges no transaction itself; the toolbox's internalize door owns
the verdict under the node's word per input: toolbox 0.14.0-beta.4, pinned
at #347, is the published version that carries it
([toolbox #422](https://github.com/Calhooon/bsv-wallet-toolbox-rs/issues/422),
[#432](https://github.com/Calhooon/bsv-wallet-toolbox-rs/pull/432); #340's
clause closes with this pin). The word is bsv-rs 0.9.0-beta.4's
`input_script_flags` from the store's `chain` (toolbox #440; the CLI's
`StorageSqlxOptions.chain` is the wallet's chain flag, toolbox #435): the
transaction-level flags from the spend's era (tip+1, the block it would be
mined in; with no tip the latest era, toolbox #464) plus the per-input
`UTXO_AFTER_GENESIS` and `UTXO_AFTER_CHRONICLE` bits from the coin's
proven-height era, at that chain's own Genesis and Chronicle heights. The
same toolbox judges a caller's `inputBEEF` at `createAction` (#426) and the
wallet's own signed transaction at signing (#450); an input it cannot judge
(a coin or spend before Genesis, the work budget) is refused as not judged
(bsv-rs #452), never as invalid.

**Hop 3, the answer and the word.** The answer is `accepted` with, when the
toolbox's post of the internalized transaction drew no accepting word, the
request's hint (`post_word`, `src/server/handlers.rs:739-747`; `post_word`,
`src/server/post_word.rs:62`). The tracker's pass adopts the transaction
while it is `unproven` (`src/tracker_host.rs:1317-1325`), so `GET
/tx/{txid}` answers for it, and the monitor's or the couriers' proof moves
its word to `mined`.

**Hop 4, the coin at the next door.** At the next spend's hop 4 the coin is
a candidate with origin `received` (`candidates`, `src/spend_gate.rs:922-979`,
`is_outgoing`), and `hold_reason` (`src/spend_gate.rs:878`) offers it with
no rule only once its creator is `mined` at depth; while its creator's word
claims nothing about the chain it is offered only under this one action's
`allowPending: received` (or the scoped form naming it) and held otherwise
with the reason `received, no proof; ...` and its rule hint
(`ALLOW_PENDING_HINT`, `src/spend_gate.rs:157-160`),
whatever `SPEND_OWN_CHANGE` says. The action that spends it carries the
label `spend-gate:received-pending`, shown as `underRule` by `/listActions`
(`with_rules`, `src/server/handlers.rs:1134`).

## 3. One repair pass: the abandoned-transaction reconcile

The passes that write the store outside a door are `cleanup-abandoned`
(`src/commands/cleanup_abandoned.rs`), `reconcile-outputs`
(`src/commands/reconcile_outputs.rs`), `reconcile-broadcasts`
(`src/commands/reconcile_broadcasts.rs` over `broadcast_reconcile::run_pass`,
`src/broadcast_reconcile.rs:358`), `reproof` (`src/commands/reproof.rs`),
`sync` (`src/commands/sync.rs`), and the served pass's sweep
(`run_sweep`, `src/broadcast_reconcile.rs:490`). They share the evidence
reads #79 names; the one followed here is the daemon's abandoned-transaction
ticker, because it touches money and runs every pass through the two
guards.

```mermaid
flowchart TD
    T["Trigger<br/>daemon_tenant.rs:228 every 300 s (RECONCILE_ABANDONED)<br/>or cleanup-abandoned --execute"] --> R["cleanup_abandoned.rs reconcile, reconcile_asking"]
    R --> C["Candidates from our own rows<br/>select_stale_unproven, tracked_inputs"]
    C --> P["Per input: the spend probe<br/>probe_input_spend"]
    P -->|"who spent it (rotating start)"| E["explorers.rs spender<br/>WoC /spent, BananaBlocks /txo"]
    P -->|"bind: bytes hash and name the outpoint"| B["spender_binds<br/>services.get_raw_tx"]
    P -->|"prove: merkle path checked"| PR["proven_mined<br/>services.get_merkle_path"]
    PR -->|"root"| HS["Header service"]
    P -->|"unspent? two must agree"| U["Toolbox is_utxo<br/>WoC, BananaBlocks, Bitails"]
    R --> Q["Presence probe<br/>broadcast_verify.rs verify_report (single_pass)"]
    P --> V["Verdict<br/>verdict_for, presence_verdict"]
    Q --> V
    V -->|"DeadAbsent / DeadConflict"| G["Retire guard<br/>retire_guard.rs broadcaster_took"]
    G -->|"no broadcaster took it"| W["Write: mark_failed, restore inputs the chain vouches unspent,<br/>phantom outputs off; the measured balance line"]
    G -->|"a broadcaster took it"| K["Kept, named in the report"]
    V -->|"Kept / Inconclusive / on the clock"| K
```

**Hop 1, the trigger.** `daemon_tenant::start` spawns the ticker
(`tokio::spawn`, `src/commands/daemon_tenant.rs:189-307`): every 300 s, when
`RECONCILE_ABANDONED` is not off, `cleanup_abandoned::reconcile`
(`src/commands/cleanup_abandoned.rs:187`) runs with `execute` true and the
minimum age `RECONCILE_ABANDONED_MIN_AGE_SECS`, followed by the poisoned
chain sweep (`run_sweep`, `src/broadcast_reconcile.rs:490`). By hand the
same pass is `cleanup-abandoned` (`run`, `src/commands/cleanup_abandoned.rs:834`),
a dry run unless `--execute`.

**Hop 2, the candidates.** `reconcile_asking`
(`src/commands/cleanup_abandoned.rs:526`) reads the default basket's
spendable sum before anything else (`default_basket_sats`, `src/commands/balance.rs`), then
the wallet's own `unproven` transactions older than the minimum age
(`select_stale_unproven`, `src/commands/cleanup_abandoned.rs:782`) and the
coins each one locks (`tracked_inputs`,
`src/commands/cleanup_abandoned.rs:418`). No chain scan: the candidates come
from the wallet's graph.

**Hop 3, the spend probe, per input.** `probe_input_spend`
(`src/commands/cleanup_abandoned.rs:290`) asks who spent the outpoint over
the rotating rungs (`Explorers::spender_rungs`, `src/explorers.rs:222`;
`Explorers::spender`, `src/explorers.rs:245`: WhatsOnChain's `/spent`,
BananaBlocks' `/txo` whose `script_pubkey` must hash to the asked script);
a fault at a rung moves to the next (`spender`, `src/commands/cleanup_abandoned.rs:306-317`).
A name is a claim: the named transaction's own bytes must hash to the name
and hold the outpoint among their inputs (`spender_binds`,
`src/commands/cleanup_abandoned.rs:375`), and `confirmed` is true only with
a merkle path the wallet's services returned after its root met the header
service (`proven_mined`, `src/commands/cleanup_abandoned.rs:397`). With no
bound spender the toolbox's `is_utxo` is asked (`[D]` its "two of three
agree" rule, cited at `src/commands/cleanup_abandoned.rs:275-287`); one
explorer's "no spend known" is never `Unspent`
(`one_explorers_no_spend_known_is_not_unspent`,
`src/commands/cleanup_abandoned.rs:2477`). The outpoint's locking script
comes from the wallet's own rows (`stored_locking_script`,
`src/commands/cleanup_abandoned.rs:221`), never from an explorer.

**Hop 4, the presence probe.** The transaction itself is asked for at the
broadcaster and the chain indexes in one round
(`BroadcastVerifier::single_pass`, `src/broadcast_verify.rs:690`;
`verify_report`, `src/broadcast_verify.rs:732`, hop 8 of section 1).

**Hop 5, the verdict.** `verdict_for` (`src/commands/cleanup_abandoned.rs:504`):
a confirmed spend of any input by another transaction is `DeadConflict`
however the broadcaster holds ours; otherwise `presence_verdict`
(`src/commands/cleanup_abandoned.rs:479`): a chain-index hit is `Kept`, a
definitive absence `DeadAbsent`, an absence from the chain index while the
broadcaster holds it is on the clock below the threshold and named past it,
`Confirmed` is `Kept`, `Inconclusive` is `Inconclusive` and releases nothing.
`Contended` (a broadcaster keeps it beside another transaction of the same
coin) is held under `hold` and kept under `release`.

**Hop 6, the retire guard.** Before any transaction is written `failed` the
pass asks `retire_guard::broadcaster_took`
(`src/commands/cleanup_abandoned.rs:572`; `src/retire_guard.rs:47`): the
wallet's own request status, broadcast memory and tracker word. One a
broadcaster accepted is kept whatever the probes said
(`the_daemon_keeps_an_announced_transaction_absent_everywhere`,
`src/tracker_words_witnesses.rs:242`).

**Hop 7, the write.** Under `execute`, `mark_failed`
(`src/commands/cleanup_abandoned.rs:1089`) writes `failed` and retires the
request; an input is restored only where its probe said `Unspent`
(`release_of`, `src/commands/cleanup_abandoned.rs:739`;
`a_definitive_absence_keeps_an_unknown_input_locked`,
`src/commands/cleanup_abandoned.rs:1790`); the dead transaction's own
outputs and the phantom outputs traced to it go off
(`remove_phantom_outputs`, `src/commands/cleanup_abandoned.rs:1046`). The
report measures the balance before and after and the rows turned off per
basket (`the_measured_delta_equals_the_default_basket_rows_turned_off`,
`src/commands/cleanup_abandoned.rs:1506`).

## 4. The invariants

Each as one sentence, with the charter section it refines (cited, not
restated), where it lives in this tree, and the test that holds it today.
The tests are named by their function; `cargo test <name>` runs each.

| # | invariant | refines | where | held by |
|---|---|---|---|---|
| I1 | **The gate writes nothing around the door.** The gate names an offer and the toolbox allocates within it inside its own transaction; no hold is written before the call and nothing after it. | wallet charter section 1 ("the wallet writes only `locked`") and section 6 (the busy answer: nothing written) | `run_offered` (`src/spend_gate.rs:1355`), `Wallet::create_action_offering` (`src/spend_gate.rs:66-78`) | `the_offer_allocates_only_the_offered_coins_and_writes_no_hold` (`src/spend_gate/tests.rs:845`), `the_gate_writes_nothing_after_the_door` (`src/spend_gate/tests.rs:1480`, counts the writer's row changes and commits at the door and at the return), `a_busy_before_the_door_answers_503_with_nothing_posted_and_the_coins_unchanged` (`src/spend_gate/tests.rs:1919`) |
| I2 | **An external fault is never a verdict.** A header service that does not answer, an explorer's 429, timeout, 5xx or malformed body, a courier that does not deliver, is "could not look" and moves no word, holds no coin as a judgment, releases nothing. | tracker charter section 2 (headers fail closed); wallet charter section 2 ("what it never believes") | `CreatorReading::headers_fault` (`src/tracker_host.rs:1985-2010`), `read_batch` in `src/spend_gate.rs`, `refusal` (`src/spend_gate.rs:1557`), `AbsenceAuthority` (`src/broadcast_verify.rs:294-400`), `spender` (`src/commands/cleanup_abandoned.rs:306-317`), `second` (`src/commands/receive.rs:110-127`) | `a_header_service_fault_is_read_once_more_and_is_could_not_verify_now` (`src/spend_gate/tests.rs:2290`), `the_readme_spend_guard_runs_as_the_host` (`src/tracker_host.rs:3058`, step 2: no tip changes no word), `the_false_negative_that_motivated_this_fix_is_now_inconclusive` (`src/broadcast_verify.rs:1646`), `a_lone_index_miss_is_inconclusive_and_releases_nothing` (`src/commands/cleanup_abandoned.rs:1587`), `a_fault_at_the_spender_lookup_falls_through_to_the_unspent_set` (`src/commands/cleanup_abandoned.rs:2543`), `every_explorer_faulting_is_could_not_look_never_an_empty_sync` (`src/commands/sync.rs:590`), `no_courier_delivering_is_could_not_look_with_both_reasons` (`src/commands/receive.rs:535`), `the_header_services_fault_is_503_headers_unavailable_with_retry_after` (`src/server/handlers/tests.rs:249`) |
| I3 | **A negative needs two clean answers.** "Absent", "unspent" and "not listed" are acted on only when two independent providers answered cleanly and agree; one answer with the others faulting is "could not look". | wallet charter section 2 (an explorer's positive is a hint; a stranger's spend becomes fact only by a checked proof); broadcaster charter B3 (instances never vote) | `is_definitive` (`src/broadcast_verify.rs:398`), `ask_chain_indexes` (`src/broadcast_verify.rs:948`), `is_utxo` (`src/commands/cleanup_abandoned.rs:275-287`) and `is_utxo` (`:350-365`), `RateGate` (`src/explorers.rs:12-25`) | `absence_is_definitive_only_when_broadcaster_and_chain_index_agree` (`src/broadcast_verify.rs:1438`), `chain_index_absence_alone_never_rejects` (`src/broadcast_verify.rs:1705`), `broadcaster_absence_alone_never_rejects` (`src/broadcast_verify.rs:1685`), `one_explorers_no_spend_known_is_not_unspent` (`src/commands/cleanup_abandoned.rs:2477`), `one_negative_and_faults_is_could_not_decide` (`src/commands/cleanup_abandoned.rs:2773`), `missing_from_one_explorers_set_is_could_not_decide_never_spent` (`src/commands/sync.rs:836`) |
| I4 | **The wallet reads its own records at the moment of decision.** A stored proof is replayed against the headers of the moment every time it is read; the gate, the tracker and the repair passes decide from the wallet's rows and the header service, never from an explorer's word or a proof's age. | wallet charter section 2 ("from its own earlier assembly", `stillConfirmed`) and section 4 (the spend attempt's recheck); tracker charter section 2 | `replay` (`src/tracker_host.rs:658`), `read_creators` (`src/tracker_host.rs:2029`), `tracker_states` (`src/tracker_host.rs:24-31`), `run_pass` (`src/broadcast_reconcile.rs:637-652`), `stored_locking_script` (`src/commands/cleanup_abandoned.rs:221`) | `the_readme_spend_guard_runs_as_the_host` (`src/tracker_host.rs:3058`, step 3: the header moved, not mined), `the_spend_depth_holds_a_coin_until_its_block_is_deep_enough` (`src/tracker_host.rs:3002`), `the_served_pass_adopts_an_unproven_creator_and_a_proven_completed_one` (`src/tracker_host.rs:3142`), `the_served_pass_asks_for_a_proof_and_never_a_chain_index` (`src/broadcast_reconcile.rs:1470`), `execute_reads_the_header_again_demotes_a_moved_root_and_keeps_a_kept_one` (`src/commands/reproof.rs:611`), `the_locking_script_of_an_outpoint_comes_from_our_own_rows` (`src/commands/cleanup_abandoned.rs:2849`), `a_reorg_whose_new_block_carries_the_root_moves_nothing_and_fetches_nothing` (`src/chain_feed_tests.rs:716`) |
| I5 | **A coin a live action consumed is spent, never a hold.** An input of an action of ours is `spent by <txid>` for as long as that action lives; it is never a candidate, never a hold that clears, and is released only on evidence that the action is dead. | wallet charter section 1 (`locked(t)`, "held until `t` is mined or dead"), section 2 (the lock is the one word the wallet writes), section 4 (#72's release only on evidence) | `locked` (`src/spend_gate.rs:981`), `candidates` (`src/spend_gate.rs:922`: `spent_by IS NULL`), `spent_by` (`src/spend_gate.rs:52-54`), `reserve_inputs` (`src/respend.rs`, rewritten after the pin) | `a_consumed_coin_is_listed_as_spent_by_its_spender` (`src/spend_gate/tests.rs:313`), `the_spent_by_reason_names_the_spenders_state` (`src/spend_gate/tests.rs:2019`), `a_definitive_absence_keeps_an_unknown_input_locked` (`src/commands/cleanup_abandoned.rs:1790`), `retire_keeps_an_input_the_chain_cannot_vouch_for` (`src/server/broadcast_follow_up.rs:873`) |
| I6 | **The word is per action and never a setting.** A received unmined coin is offered only under `allowPending: received` named on that one action, recorded as its label by the toolbox in the action's own transaction; no environment variable names it and a caller's copy of the label grants nothing. | wallet charter section 2 (R1 (d)) and section 8 (the R1 (d) row) | `AllowPending::from_json` (`src/server/handlers.rs:483`), `word` (`src/main.rs:233`), `RECEIVED_PENDING_LABEL` (`src/spend_gate.rs:1437-1443`), `strip_rule_label` (`src/spend_gate.rs:746`), `hold_reason` (`src/spend_gate.rs:878`) | `a_received_pending_coin_is_held_under_both_settings` (`src/spend_gate/tests.rs:192`), `the_door_word_offers_a_received_pending_coin_and_nothing_else` (`:564`), `only_the_word_received_opens_the_door` (`:617`), `the_word_is_parsed_from_the_route_and_the_flags` (`:2196`), `a_forged_rule_label_is_stripped_and_grants_nothing` (`:1265`), `the_scoped_word_offers_only_the_named_received_coins` (`:2051`), `a_template_under_the_word_carries_its_label_and_keeps_it_aborted` (`:1149`) |
| I7 | **The served shape is MetaNet's.** Every endpoint takes and answers the MetaNet Client's JSON (`protocolID`, `keyID`, number arrays for bytes, AtomicBEEF in `tx`), and a refusal is `{code, message}` with the status by the error's class, the busy answer by its type. | wallet charter section 3 (the doors are BRC-100's) and section 6 (the busy answer's shape, R8) | `src/server/types.rs`, `AppError` (`src/server/handlers.rs:295-330`); the later #81 extraction puts the typed error mapping in `src/server/error.rs` | **held in part.** `tests/integration.rs` (57 tests, every endpoint with the MetaNet request shape, e.g. `test_create_verify_signature_roundtrip`, `test_get_public_key_identity`, `test_create_action_insufficient_funds`); `no_message_is_store_busy_by_its_words_and_no_4xx_says_it` (`src/server/handlers/tests.rs:25`) and `the_typed_wallet_busy_from_the_door_is_503_retry_after_one` (`:88`); the later `the_typed_mapping_serves_what_the_prefix_table_served` is cited by name; `the_refusal_as_json_is_the_routes_body` (`src/spend_gate/tests.rs:1551`); `cors_exposes_retry_after` (`src/server/handlers/tests.rs:190`). No test compares a served body byte for byte with a recorded body of the MetaNet Client's own; that fixture is #69 (the oracle's wire fixtures, wave 1), not a new issue |

Two more the code keeps, beside the seven asked: **a retire is the host's
act on `built` alone** (tracker charter sections 1 and 5; `broadcaster_took`, `src/retire_guard.rs:47`;
`the_served_sweep_keeps_an_announced_transaction_a_broadcaster_refused_later`,
`src/tracker_words_witnesses.rs:295`) and **a broadcaster's word is a hint**
(broadcaster charter B1; `immediateBroadcastHint`, `src/server/post_word.rs:1-12`;
`ArcadeEventsTask::apply_event`, `src/arc_ingest.rs:11-21`;
`a_broadcasters_mined_is_a_hint_that_asks_for_the_proof`,
`src/tracker_host.rs:2738`;
`a_broadcaster_status_refreshed_every_pass_never_becomes_chain_evidence`,
`src/broadcast_reconcile.rs:1162`).

## 5. The module map

Every file under `src/` at `08f1f05`, its one-line purpose, and the machine
of the stack it serves: **wallet host** (the doors over the toolbox, the coins), **tracker
host** (the word, the headers, the feed), **broadcaster client** (what a
broadcaster said, as a hint), **explorers** (the break-glass reads),
**repair** (the passes that write the store outside a door). Plumbing with
no machine of its own is marked as such. Lines count physical newlines at
`08f1f05`, including blank lines. The later configuration and typed-error
modules of #80 and #81 are described above and in section 6; they are not
files of this pinned map.

| file | lines | purpose | machine |
|---|---|---|---|
| `src/main.rs` | 236 | The binary: tracing, clap, one arm per command; the `--allow-pending` word parsed before the wallet opens | wallet host (plumbing) |
| `src/lib.rs` | 20 | The library surface the binary, the tests and the MCP companion share | plumbing |
| `src/cli.rs` | 352 | Clap definitions: the global flags and the 30 commands with their `--help` text | plumbing |
| `src/context.rs` | 65 | `WalletContext`: `ROOT_KEY`, the store, the services, the chain tracker set on the store, one `Wallet` | wallet host |
| `src/services_env.rs` | 430 | The environment-to-`ServicesOptions` resolver: `CHAINTRACKS_URL` required, break-glass headers, explorer keys and bases, Arcade runtime, the callback token | wallet host (plumbing) |
| `src/store.rs` | 320 | The store's two doors (reader pool, one writer), `open_shared` (one store per file per process), the busy told by its type | wallet host |
| `src/spend_gate.rs` | 1593 | The spend gate: the offer, the word and its scope, the refusal, the header-fault retry, the holds' heal | wallet host |
| `src/spend_gate/tests.rs` | 2439 | The gate's tests (36: 30 tokio, 6 plain), with the write counter at the door | wallet host |
| `src/spend_guard.rs` | 155 | The guard against an immediate-refusal hint: holds a coin whose creator no status source holds | wallet host |
| `src/tracker_host.rs` | 3247 | The tracker host: `HeaderSnapshot`, `Courier`, `MemoryHints`, the rows, `tick`, `read_creators`, `spend_guard`, `deliver_chain_event`, the frozen record | tracker host |
| `src/tracker_words_witnesses.rs` | 962 | Tests: every retire path and the abort door driven on a taken and an untaken transaction; the guard on a refused coin | tracker host |
| `src/chain_feed.rs` | 474 | The header service's chain-event feed: replay, stream, the cursor, the status, the fault that stops the loop | tracker host |
| `src/chain_feed_tests.rs` | 941 | Tests: the feed against a scripted header service (reorg, fork, split, decode fault, reconnect, the `stale` follow-up) | tracker host |
| `src/broadcast_verify.rs` | 2477 | The presence probe after a post: the broadcaster, then the chain indexes as one question, absence only on two clean answers | broadcaster client, explorers (C1) |
| `src/broadcast_reconcile.rs` | 1793 | The served pass (SSE drain, the tracker's pass, the sweep, the guard), the by-hand `run_pass`, the poisoned-chain sweep | repair, tracker host |
| `src/retire_guard.rs` | 225 | Whether a broadcaster ever took a transaction, by the wallet's own records; every retire asks it before it writes | tracker host |
| `src/respend.rs` | 557 | Rewritten after the pin, a third of the length: `respend`'s refusal (the command opens no store), and what a replacement an earlier version signed still needs: its payment's inputs reserved, a posted one settled on its proof, one never sent ended by the pass | wallet host |
| `src/arc_ingest.rs` | 131 | One ingestion of an Arcade callback payload (webhook or relay) into the toolbox's judgment | broadcaster client |
| `src/relay.rs` | 587 | The store-and-forward callback receiver's router and queue (one public receiver, many daemons pulling) | broadcaster client |
| `src/serving.rs` | 1146 | The one loop that serves every listener here (the wallet's server, `serve-fleet`'s, the inspector's, the relay's): the places, the clock, who gives way (section 12, Connections) | plumbing |
| `src/bin/bsv-wallet-relay.rs` | 69 | The relay binary over `relay.rs` | broadcaster client |
| `src/explorers.rs` | 680 | The CLI's own rungs: the spender ladder (WoC, BananaBlocks), the BEEF courier, the shared rate gates, `explorer_call` logging | explorers |
| `src/atomic_beef.rs` | 149 | Invalid bytes refused at their offset; standard BEEF to AtomicBEEF | wallet host |
| `src/brc29.rs` | 96 | The BRC-29 deposit key, address and script | wallet host |
| `src/backstop_log.rs` | 240 | A tracing layer that names the provider behind each proof the monitor's backstop stored | tracker host |
| `src/server/mod.rs` | 763 | The router, the layers (auth before the body), the FIFO lock, the bind guard, `/arc-callback`, `/chain-feed`, `/tx/{txid}`, graceful shutdown | wallet host |
| `src/server/handlers.rs` | 1337 | The 28 handlers | wallet host |
| `src/server/handlers/tests.rs` | 315 | The answer's rule: 503 by type only, 409 names the coin, 503 `HEADERS_UNAVAILABLE`, the scope's 400 | wallet host |
| `src/server/connections.rs` | 197 | The process's connections: how many it holds, by its open files; TLS's side of one; `vouch`, by which a layer says the wallet admits a request's caller | wallet host |
| `src/server/types.rs` | 348 | The MetaNet Client's JSON shapes (`protocolID`, `keyID`, byte arrays) | wallet host |
| `src/server/post_word.rs` | 121 | The post's word for a transaction whose immediate post drew no accepting word, read from the request's history | broadcaster client |
| `src/server/broadcast_follow_up.rs` | 903 | What `/createAction` does after the toolbox returns: disposition, the background or inline probe, the broadcast memory, the retire through the guard | broadcaster client |
| `src/server/audit.rs` | 191 | The permission audit: what a wallet with a human behind it would have prompted for | wallet host |
| `src/commands/mod.rs` | 32 | The command modules | plumbing |
| `src/commands/init.rs` | 39 | A root key and a store; writes `.env`, refuses to overwrite | wallet host |
| `src/commands/identity.rs` | 24 | The identity key, the deposit address, the chain | wallet host |
| `src/commands/address.rs` | 24 | The deposit address and pubkey | wallet host |
| `src/commands/balance.rs` | 118 | The default basket's spendable sum, paginated; the measured balance line the passes print | wallet host |
| `src/commands/outputs.rs` | 39 | `listOutputs` by basket and tag | wallet host |
| `src/commands/actions.rs` | 99 | `listActions`; `unproven` reads "confirming" | wallet host |
| `src/commands/send.rs` | 101 | A P2PKH send through heal, guard, gate and verifier | wallet host |
| `src/commands/drain.rs` | 149 | Everything spendable to one address, the same sequence | wallet host |
| `src/commands/split.rs` | 365 | N equal outputs, the same sequence, then a self-internalize | wallet host |
| `src/commands/gift_send.rs` | 232 | A time-locked gift covenant plus a fee coin, the same sequence | wallet host |
| `src/commands/gift_inspect.rs` | 261 | Read a gift and prove the claim without broadcasting | wallet host |
| `src/commands/gift_claim.rs` | 165 | Build and post the claim; what it prints is the tracker's word | wallet host, broadcaster client |
| `src/commands/gift_chain.rs` | 781 | What the gift commands ask of the chain, through the wallet's services (C11, C12) | wallet host |
| `src/commands/fund.rs` | 55 | Internalize a BEEF given as hex to the deposit key | wallet host |
| `src/commands/receive.rs` | 611 | A payment's BEEF through the courier ladder, then `fund`'s internalize | wallet host, explorers (C2) |
| `src/commands/sync.rs` | 978 | Leads for payments to the deposit address through the toolbox's `get_utxo_leads`, each received only after its bytes and proof check; `--reconcile-spent` | repair, explorers (C4) |
| `src/commands/daemon.rs` | 32 | One tenant, ctrl-c | plumbing |
| `src/commands/daemon_tenant.rs` | 403 | The daemon composition: one store, the monitor, the feed, the wallet, the served pass, the abandoned ticker and sweep, the relay poller, the server | wallet host, tracker host, repair |
| `src/commands/serve.rs` | 51 | The server and the served pass, no monitor | wallet host |
| `src/commands/serve_fleet.rs` | 383 | Many wallets in one process, each its own port and `.env` | wallet host |
| `src/commands/tick.rs` | 95 | One run of the toolbox's monitor tasks; refused with no header service | tracker host |
| `src/commands/tracker_tick.rs` | 51 | One pass of the tracker host | tracker host |
| `src/commands/reconcile_broadcasts.rs` | 271 | The by-hand broadcast reconcile (`run_pass`), dry by default | repair |
| `src/commands/reconcile_outputs.rs` | 710 | Inputs of live transactions the store shows unspent: re-link, then the spend probe per outpoint: a coin that reads off with nothing keeping it off is offered again on two clean "unspent" answers (#755), a spendable one a mined stranger spent is turned off | repair, explorers (C7) |
| `src/commands/cleanup_abandoned.rs` | 2893 | The abandoned-transaction reconcile: the spend probe, the two-question verdict, the retire through the guard, the measured report | repair, explorers (C5, C7) |
| `src/commands/reproof.rs` | 805 | Stored proofs whose root the active header no longer carries, re-proved on demand | repair, tracker host |
| `src/commands/compact.rs` | 18 | One pass of the toolbox's BEEF compaction | wallet host |
| `src/commands/export_beefs.rs` | 360 | One BEEF file per transaction holding a coin of ours, from the store alone (C10) | wallet host |
| `src/commands/backup.rs` | 58 | Copy `.env` and the store, with a digest | plumbing |
| `src/commands/services.rs` | 57 | The services' health (chain, height) | plumbing |
| `src/commands/ui.rs` | 479 | The database inspector (its own Axum router, served by `src/serving.rs`'s loop): every read on a read-only pool (#440); its origins view in `ui/origins.rs` writes through `origin_grants` from its own page alone (#414) | plumbing |
| `src/ui/index.html` | | The inspector's page, embedded by `ui.rs` | plumbing |
| `src/gift/mod.rs` | 16 | The TimeLockedGift covenant module | wallet host |
| `src/gift/covenant.rs` | 245 | The byte-exact covenant locking script, 110 vectors | wallet host |
| `src/gift/claim.rs` | 236 | The signed claim transaction, pure | wallet host |
| `src/gift/template_data.rs` | 9 | The compiled covenant's prefix and suffix (generated) | wallet host |
| `src/gift/covenant_vectors.json` | | The covenant's vectors | wallet host |
| `src/test_support.rs` | 292 | A local server standing in for an explorer or a header service, counting requests | plumbing (tests) |
| `src/LEARNING.md`, `src/server/LEARNING.md`, `src/commands/LEARNING.md` | | Per-directory dated lessons, from 2026-02-24 on; some predate the gate and the tracker host. The three per-directory guides that stood beside them went on 2026-12-27; what was still true of them is section 12 | docs |

Modules added after the pin and omitted from this table are `src/config.rs`,
`src/config/knobs.rs`, `src/config/tests.rs`, `src/server/error.rs`,
`src/spend_gate/from.rs` and `src/commands/config.rs`.

## 6. Where the next phases cut

The programme's Phase 1 and Phase 2 issues each move one locus named
above; this is the map of what is about to move.

- **#78, one spend function.** The sequence of section 1 hops 1 to 9 as
  the four commands run it (`heal_before_spend`, `src/commands/send.rs:46-77`;
  `heal_before_spend`, `src/commands/drain.rs:65-93`; `heal_before_spend`,
  `src/commands/split.rs:169-190`; `heal_before_spend`,
  `src/commands/gift_send.rs:165-192`: heal,
  guard, gate, verify, print) becomes one `spend()`; the served door's copy
  (`spending_lock`, `src/server/handlers.rs:585-604`) is the fifth caller to align.
- **#79, one evidence layer.** The spend probe (`probe_input_spend`,
  `src/commands/cleanup_abandoned.rs:290`), the presence report
  (`PresenceReport`, `src/broadcast_verify.rs:222`), the three verdict
  shapes (`InputSpend`, `src/commands/cleanup_abandoned.rs:20`; `Verdict`;
  `BroadcastVerification`, `src/broadcast_verify.rs:142`) and the measured
  report lines (`src/commands/balance.rs`) become one module the passes of
  section 3 are policies over.
- **#80, typed configuration.** Done after the pin: the environment reads at their use
  sites (`GateOptions::from_env` per spend, `TickOptions::from_env`, the
  knobs of `src/commands/daemon_tenant.rs`, `src/services_env.rs`) became
  one `Config` (`src/config.rs`) loaded at start; the server builds the
  gate's settings from it once (`GateOptions::from_config`), and
  `tests/arch_config_env.rs` holds every read in `src/config.rs`.
- **#81, typed errors.** Done after the pin: `AppError::classify` and its prefix table
  are gone; `Kind` (`src/server/error.rs`) holds a status and a code per
  refusal, every typed error reaches it by its variant, and
  `tests/arch_no_error_words.rs` holds every shipped file to it. At beta.3, #330
  removes the remaining text classifier: the toolbox now preserves the
  reference's typed refusal class. Generic faults without a class remain
  ERROR, with richer typed fault and abort data tracked in #342.
- **#86, the lock covers allocation only.** The FIFO lock's span
  (`spending_lock`, `src/server/handlers.rs:585-604`) shrinks to the offer and the
  allocation; the post of hop 6 and the probe of hop 8 run outside it.
- **#87, a local header chain.** `HeaderSnapshot::take`
  (`src/tracker_host.rs:150`) stops asking the header service per spend and
  reads a window the feed (`chain_feed::run`, `src/chain_feed.rs:167`,
  `deliver_chain_event`) maintains; #59's class
  (`read_batch` in `src/spend_gate.rs`) disappears at the root.
- **#88, the verdict as a maintained column.** `hold_reason`
  (`src/spend_gate.rs:878`) and `read_creators` (`src/tracker_host.rs:2029`)
  leave the request path; the events `deliver_chain_event` and `tick`
  already handle write `offerable` and `hold_reason` per coin, and the door
  becomes one indexed query.
- **#89, the gate's reads behind the toolbox.** The raw SQL of
  `candidates` (`src/spend_gate.rs:922`), `locked` (`:981`), `check_scope`
  (`:1463`), `action_rules` (`:778`), the heal (`heal_holds`, `:1288`) and the tracker's
  rows (`ROW_COLUMNS`, `src/tracker_host.rs:821-860`) move behind a toolbox
  API or versioned views, so the CLI names no column.

Sections 7 to 13 are reference notes, kept true at the tip of `beta` and
not pinned to `08f1f05`: they name files and functions, never line numbers.
They hold what the repository's guide (`CLAUDE.md`) and its three per-folder
guides carried until 2026-12-27.

## 7. The settings

Every setting is an environment variable, or a line of the `.env` file in
the working directory, which `bsv-wallet init` writes. `bsv-wallet config
[--json]` prints every setting with its effective value and its source
(env, flag or default), secrets as `<set>`. That table (`Config::knobs()`,
`src/config/knobs.rs`) is the full list, and each field of `src/config.rs`
carries its own doc comment. The port is the `--port` flag (default 3322),
not a variable.

**How they are read** (`src/config.rs`):

- `Config::load(&Flags)` runs once in `main`, before any command. `daemon` and `serve` log `Config::log_line()` at start.
- The `.env` file is read whole and its variables put in the environment, all of them or none (`config/env_file.rs`, `EnvFile`, dotenvy the parser). A file that cannot be read whole is refused by its path and the line number, never its text. A directory above the working directory that cannot be searched ends the search, said at warn once the log is up (`env_file_not_looked_for_above`).
- `bsv-wallet-relay` calls the same `load_env_file`; `RelaySettings::load()` is its own. `serve-fleet` reads each seat's file once with `EnvFile::variables_at`, which answers the reading the process started on when the seat's file is that file, taking its `ROOT_KEY` and naming at warn (`fleet_seat_setting_not_taken`) each line for a setting that is the process's alone.
- A variable the program reads that is not valid UTF-8 is refused by name (`Raw`).
- The environment is read once, as a snapshot, and parsed into its group (`services`, `host`, `reconcile`, `verify`, `server`, `daemon`, `wallet`). It is the crate's one read of the environment: `tests/arch_config_env.rs` refuses any other.
- A malformed number, address or URL is a `ConfigError` naming the variable and its shape. Every refusal is returned together (`Refused`, with the configuration at the refused settings' defaults): `config` prints the table with the refused rows marked and exits 1, `init` runs (it opens no `.env`: `Config::load_without_env_file`), and every other command refuses at start naming them all.
- Keys and tokens are `Secret`s (`<set>` in `Debug` and `Display`).
- The server builds the gate's settings (`GateOptions`) from the configuration once, in `make_router`. Nothing on the request path reads the environment.

**The wallet and its header service**

- `ROOT_KEY` (required): the root private key, in hex. `bsv-wallet init` writes it to `./.env`; it is not stored in the database and not printed. The identity key is derived from it at load, never stored.
- `CHAINTRACKS_URL` (required, no default): your header service, or `off`. It is the only header source the chain tracker asks. With `off`:
  - nothing is marked proven (every merkle proof is refused), and `tick`, `tracker-tick` and `reproof --execute` exit non-zero;
  - the wallet's own spends of its proven coins still reach allocation, judged at the latest era;
  - an incoming or caller-supplied BEEF with proofs needs headers and is refused with the toolbox's text (`the merkle proofs of a BEEF the wallet did not sign need headers, and no header service is configured`);
  - no payment is accepted (the toolbox's door holds every `internalizeAction` with no header source, #509), so `fund`, `receive`, `sync`, `split` and `gift-claim` refuse by name before any network act (`WalletContext::require_chain_tracker_to_receive`, `services_env::NoChainTracker`), as does a `send` to the wallet's own address before anything is built;
  - the tracker pass of `serve` and `daemon` holds unannounced a claim the wallet could not record (`tracker_host::CLAIM_HELD_WITHOUT_A_TRACKER`) and keeps, unhanded, the record of a mined claim it owes the wallet (`tracker_host::RECORD_HELD_WITHOUT_A_TRACKER`, #638);
  - discovery answers no overlay certificate (the local and configured records still answer; #372);
  - no chain feed is read (section 8).
- `BREAK_GLASS_EXPLORER_HEADERS` (off by default): `1`, `true` or `yes` lets the toolbox ask WhatsOnChain, then Bitails, for headers when the header service gives no answer, each call logged at warn.
- `SPEND_DEPTH` (default 1, the floor: below 1 reads as 1): the gate holds a coin until its block is that deep, and a competitor's proof ends a hold only at that depth (section 10).
- `SPEND_OWN_CHANGE` (default 1): `0`, `false`, `no` or `off` holds our own unmined change.
- `TRUST_SETTINGS`: discovery's trusted certifiers and threshold, the reference's trust settings JSON; unset is the chain's default certifiers (#331).
- `RUST_LOG`: the tracing filter. Without it, `bsv_wallet=info,tower_http=info`; one that does not parse reads as that default. `--verbose` is `debug` for every crate. Logs go to stderr.

**Explorers and broadcasters**

- `WOC_API_KEY`, `BITAILS_API_KEY` (optional): explorer keys passed to the toolbox's services; `WOC_API_KEY` also to the CLI's own WhatsOnChain rung in `src/explorers.rs`.
- `BANANABLOCKS_BASE`: the BananaBlocks API base. Unset is the chain's default, empty is off.
- `WOC_BASE`, `BITAILS_BASE`, `ARC_GORILLAPOOL_URL`: the bases of the CLI's own WhatsOnChain and Bitails rungs and of the GorillaPool ARC the broadcast verifier asks, never a broadcaster (`services_env::ExplorerBases`; #74, #300; the hermetic e2e run points them at its stub). Unset is the chain's default; `ARC_GORILLAPOOL_URL` empty leaves GorillaPool out. The toolbox's own WhatsOnChain and Bitails providers take no base.
- `ARC_MODE`: the broadcaster. Unset or blank is `arcade`, the default (#300). `classic` (classic ARC) is deprecated, the hermetic stub's until #299, never a default or a failover. Any other value is refused at start by name. `ARCADE=1` or `0` is the older switch, read when `ARC_MODE` is unset. `bsv-wallet config` prints `arcade (default)` or `classic`.
- `ARC_URL`: the Arcade endpoint; blank is the mainnet default. A `--testnet` wallet in Arcade mode without it is refused by name, where the services are built. In classic mode it is classic ARC's URL.
- `TAAL_API_KEY`, `MAIN_TAAL_API_KEY`: deprecated, classic mode only; logged as unused in Arcade mode.
- The toolbox's `post_beef` asks every named broadcaster and records each one's word (`PromiseAll`). GorillaPool is opt-in, and the deprecated classic mode names its own endpoint.
- The doc table at the top of `src/services_env.rs` lists every service setting, `CALLBACK_TOKEN` and `PUBLIC_CALLBACK_URL` among them.

**The server**

- `AUTH_TOKEN` (optional): bearer auth for the owner's callers that are not browsers, on every route but `/arc-callback` and a CORS preflight. It never stands in for an origin. One no caller could ever send is refused at start by name (#800).
- `ALLOWED_ORIGINS`: the browser gate's seed (#411): the originators the served doors answer, comma-separated, in the reference's form (ts-stack `edf6e03`, WalletPermissionsManager's `prepareOriginator`: a host with an optional port, no scheme, lowercased), for example `localhost,127.0.0.1`. Each entry is its hostname's grant, every port of the host (the reference's hostname scope). An entry with a scheme or a path is refused at start naming the rule. Unset answers none, so every caller, the bearer's too, sends an `Origin` (`Origin: http://localhost`, the browser's form) whose originator the list names.
- `TLS_CERT_PATH`, `TLS_KEY_PATH`: with both set, `serve` and `daemon` bind with TLS. The binary must be built with `--features tls`; without it, asking for TLS is an error at run time, not at compile time.
- `MIN_UTXOS` (default 3): `daemon` warns when the wallet holds fewer coins, checked every 5 minutes.
- `E2E_RNG_SEED` is refused without the hermetic proxy wall. Every production wallet and storage option leaves its seed unset.

**The passes**

- `BROADCAST_RECONCILE=0`: the served pass is off; sections 8 and 10 say what runs in its place.
- `TRACKER_AGE_SECS` (default 600): the age section 10's `post_unanswered` refusal waits on.
- `REFUSED_PAYMENT_COINS`: section 10.
- Also printed by `bsv-wallet config`, each described on its field in `src/config.rs`: `CALLBACK_TOKEN`, `PUBLIC_CALLBACK_URL`, `TRACKER_MAX_ASKS`, `BROADCAST_RECONCILE_INTERVAL_SECS`, `BROADCAST_ABSENCE_MINUTES`, `BSV_WALLET_SKIP_BROADCAST_VERIFY`, `BSV_WALLET_BROADCAST_VERIFY_ATTEMPTS`, `BSV_WALLET_BROADCAST_VERIFY_DELAY_MS`, `BIND_ADDR`, `MONITOR_CHECK_PROOFS_INTERVAL_SECS`, `RECONCILE_ABANDONED`, `RECONCILE_ABANDONED_MIN_AGE_SECS`, `RELAY_URL`, `RELAY_POLL_SECS`.

## 8. The chain feed

`daemon` is the toolbox's monitor (its background sync tasks) plus the HTTP
server and the served pass: use it for production. `serve` is the HTTP
server and the served pass (every 60 s: the broadcasters' events, the
tracker's pass, the sweep), with no monitor and no coin-count warning: use
it for development. The header service publishes a feed of chain events (a
new tip, a reorganisation). This is how the wallet reads it.

- The daemon reads the feed by its page endpoint alone, pulled by the served pass before each tick: one `GET /events` from the stored cursor, more only while `hasMore`, at most 20 pages, none between passes (#618). No stream, no timer of its own.
- With `BROADCAST_RECONCILE=0` the page is pulled at use, by the served `createAction` alone. Its spend gate begins one page read before it reads its creators, when the last pull at use began an interval ago or more. The act waits for the read 3 s at most and judges on what it holds; the read runs to its end outside the act (within half the interval) and lands for the next one. One read is in flight at most, and a later act never waits on it. So: one read an interval while the wallet spends, none while it is idle (#710).
- Those reads run in a task of their own beside the server (`chain_feed::serve_beside`). One that panics ends alone, logged at error naming the tenant.
- `GET /chain-feed` then reads `pace` `use`, and state `passOff` until the first read. A backlog is caught up one page an interval, state `replaying`.
- `send`, `split`, `drain` and `gift-send` read no feed and judge on what the daemon last pulled.
- Every pass keeps its ring of tips and rereads by it the mined rows whose block was replaced (#809).
- Faults. A 408 fails that pull. A 429 waits its `Retry-After` (floored at the interval, capped at an hour); a 429 without one, or a 403, waits an hour (state `paused`, with `pausedUntil`); then one request. Any other 4xx stops the feed until a restart.
- A pause is the process's (`chain_feed::FeedPauses`): one at a header service for every tenant of `serve-fleet --daemon`, and its one request's answer is every tenant's. Only a 200 ends it; any other answer at its end keeps it, at one request an interval. A tenant's own stop is its alone. The pause's end is logged at info. `GET /chain-feed` never serves `paused` once none stands, but the state stored before it. A pause is held in memory: a restart inside one asks again at once. A `Retry-After` given as a date reads as absent: an hour.
- `serve` and `CHAINTRACKS_URL=off` read no feed.
- `daemon` opens the wallet file once. `store::open_shared` opens one `StorageSqlx`, runs `make_available()`, and answers two handles of it: the store itself for the `Wallet`, and a clone for the monitor and the feed's puller. A clone shares the reader, the one-connection writer and the in-flight reservations, so every writer in the process queues on one fair writer. Never open the file a second time in the same process. Every tenant's puller shares the process's one `FeedPauses`, and a tenant of `serve-fleet` is opened for its port (`FeedPuller::open_for`), so the feed's lines name it.

## 9. The explorer ladder

Each chain explorer has its own rate limits, so when one fails the wallet
goes to the next (#50). Every chain question that leaves the wallet asks
WhatsOnChain, BananaBlocks and Bitails as each other's fallbacks.

- **The toolbox's ladders**: `get_raw_tx`, `get_merkle_path`, `get_utxo_status`, `get_status_for_txids`, `is_utxo`; `is_utxo_with_spender` for the spend probe; `get_utxo_leads` for `sync`'s discovery, where one explorer's list is a lead and each lead is verified before it is received.
- **The spend probe** (#196): one ladder pass per outpoint, four explorer requests in the bound-spender witness with or without the header service, plus a proof and a header when needed. Bytes alone name the bound spender unconfirmed; an unreadable or unbound name is `(Unknown, None)`, never unspent (toolbox #96).
- **The CLI's own rungs** (`src/explorers.rs`): `receive`'s couriers, which are WhatsOnChain's `/beef`, then BananaBlocks' `/hex` with the services' checked proof, then `get_beef`; and `broadcast_verify`'s chain indexes (WhatsOnChain, Bitails, BananaBlocks).
- **A fault is "could not look".** A 429, a timeout, a 5xx, a malformed body, bytes that do not hash to the txid: each moves to the next rung at once and is never "unspent" or "absent".
- **A negative needs a second provider's clean answer.** BananaBlocks' 404 is a gap, never a vote.
- **No rung sleeps on a 429.** The rung is skipped without a request until its `Retry-After` passes (the toolbox's `RateGate`). The header services (Chaintracks, BHS) pass the same gate (toolbox #148): a call inside the window is `Rate limited: <service>: retry after <n>s`, and the next header rung is asked.
- Every explorer call logs `explorer_call` at info with `provider`, `call`, `status`, `ms`.
- **The spend gate and the tracker read the wallet's own proof records, never an explorer.** One gate read asks the header service for the tip, then together (32 at most at once) for the headers it still needs. A header it was answered before is kept in the process and used while the tip, or the last tip's header under a new one, says it stands, never at or above an open split (#788).

## 10. A refused payment's hold

A payment no broadcaster took, once it was found definitively absent
(the broadcaster and an independent chain index both
answer that they do not hold it; `is_definitive`, `src/broadcast_verify.rs`), used to be retired at once and its coins
offered again. Under `hold`, the default, its coins stay spent by it until
a proof settles the matter. The record is `src/refusal_hold.rs`.

- `REFUSED_PAYMENT_COINS` says what a refused payment's coins do: `hold`, the default, or `release`, any case; blank reads as unset; any other value refused at start by name; `bsv-wallet config` prints `hold (default)` or `release`; under `hold`, at `reconcile-broadcasts --execute`, `cleanup-abandoned --execute` and the daemon's ticker, the definitive absence of a payment no broadcaster took opens a hold instead of retiring it: the payment keeps its word and its inputs stay spent by it until its proof or a competitor's checked proof at `SPEND_DEPTH` ends the hold; under either value those three never retire a payment whose hold is open, and the ticker asks it no presence probe; under `release` with no open hold they retire as before.
- Which of a broadcaster's status words are a negative is judged in one place, `broadcaster_word` (`src/broadcast_verify.rs`): `REJECTED` is, and its 404; `DOUBLE_SPEND_ATTEMPTED` is not, since the broadcaster keeps the payment beside the other transaction, and the verdict is then `Contended`, from any store asked, ours or not (of a store the wallet did not submit to only the refusal says nothing). Every road reads the verdict (the served follow-up, `reconcile-broadcasts`, `cleanup-abandoned`, the ticker, `release-held`), and one that finds the definitive absence asks also whether another broadcaster's last word on the post record keeps the payment (`kept_on_record`, `src/refusal_hold/release.rs`). Under either value none retires it: `hold` opens a hold, `release` leaves it standing. A payment that is a root is asked itself, an orphan's word included (`root_kept`, `src/retire_guard.rs`), and so is each failed one whose locked coin is due or whose coin `reconcile-outputs` would turn on; what is built on it is asked whatever failed it, the mined ones among them (`ended_kept_above`). A failed payment that keeps something by silence alone is held by the road that was about to end or free it, in that step (`hold_the_keeper`), so `release-held` ends it; no pass opens a hold on what failed before and keeps nothing, and no such hold lists a coin on offer. One retired under `release` was judged, and its request says so (`posts.retired`, or `retired` where it was posted before the library kept a post record) until a later post; under `release` a failed one with notes alone was ended by the setting and is marked so (`judge_by_the_setting`). A failed payment that spends a coin a mined payment of ours spent, or that is built on a failed one which gave its coins back and nobody has, keeps nobody (`never_mined`). A hold ends `competitor` on a proof at the depth alone; the setting's end of a hold whose competitor was never found asks the same question first and reads `operator` (`end_judged`, `src/refusal_hold/beaten.rs`). A retire of another payment refuses a set that holds a contended or a taken one. What is built on a payment of the set beaten at the depth goes all the same, whatever its own word: where the checked proof kept for the competitor of any failed payment it is built on is at `SPEND_DEPTH` now (`Judge::kept_at_depth`, `src/competitor_depth.rs`), it can never be mined (`guarded_retire`, `src/broadcast_reconcile.rs`). What a person is told after any payment is `src/not_settled.rs`: sent, NOT sent (exit code 1, 502 `BROADCAST_REJECTED`) or not settled (exit code 3, `broadcast.notSettled`), judged from the record alone and the network's last answer; not sent asks that the payment is failed, no hold of it open and nobody left who may hold it.
- The record is `src/refusal_hold.rs` with its tables in `src/store/refusal_hold.rs`, created by a writer when it needs them and never by a read; the served pass's close step ends a hold on its proof (the store's `completed`, or the tracker's checked `mined` word: `mined(h)`, our header at `h` carrying the stored path's root, not suspect, at the spend depth) or a competitor's checked proof, adds `; refusal holds: ...` to its line when a hold is open, opened or ended, and logs `refusal_holds_share` at error when the open holds reach a quarter of the default basket, once when they cross it and then once an hour while they stay past it.
- The served doors read the record, never the setting, and honour an open hold under either value (the served `createAction`'s follow-up alone reads the setting: a payment found absent that a broadcaster may still hold, by the one rule `release-held` waits by (`may_hold_now`, `src/refusal_hold/release.rs`), is held by the road `createAction` under `hold` and answered `broadcast.held`, retired at once only when every broadcaster that received it answered that it keeps nothing, #746): the spend gate never offers an input of an open hold, whatever its `spendable` column reads (the reason `held: an input of refused payment <txid> ...`); the 402 names the held sum; `abortAction` and `abort-action` of a held payment are 409 `CONFLICT`; `GET /tx/{txid}` adds `held`; the host read `GET /health` names the open holds, their sum, the basket and `pastShare`; with no hold on record every answer is as before.
- No pass opens a hold on what failed before it: a hold of road `upgrade` (the word an earlier prerelease's upgrade pass wrote) is opened in the step where a road is about to free or end something that may still be mined (`hold_the_keeper`). A failed payment nobody answered of that locks a coin, with no hold, waits for the served pass, which `serve` and `daemon` both run: when the coin is due the pass asks a chain index of it, and holds the payment where the coin is called unspent; `release-held` ends the hold and the next re-check gives the coin back. With `BROADCAST_RECONCILE=0` the act is `reconcile-broadcasts --execute`, and `actions --held` names both acts.
- No coin is on offer while a payment that may still be mined spends it. One question reads it off the store (`src/retire_guard/door/on_offer.rs`): each coin on offer that a payment not mined spends by its bytes and that the guard keeps. Every end of the one door, the end of each hold and of each pass that frees a coin asks it and locks such a coin again (`coin_taken_off_offer`); and the spend gate asks it under the spending lock after it has read its coins, so whatever a pass or another process turned on beside it is never named to the library. What was on offer when this version first opened the store stays so (`refusal_hold_meta`: `offered_from`, `given_back:<output>:<payment>`).
- A take is kept from the writes that would lose it: the library's retire and abort write `rejected` over its broadcast memory and `invalid` over the request, so the door and `release-held` write the time of the take down first (`src/store/takes.rs`; `refusal_hold_meta`, `taken:<txid>`), and every question of a take reads it there too.
- A held payment an older binary retired stays an open row on the record, its sats counted in the served pass's clause and at the share, until one of its ends.
- `bsv-wallet release-held <txid> | --all [--execute]` ends a hold by the operator's act: without `--execute` it prints the hold and what releasing it means and writes nothing; with it, a proof present closes the hold and frees nothing, a request reading `sending`, a broadcaster's take since the hold or anything short of the definitive absence asked again at that moment refuses (`no_hold`, `sending`, `taken`, `post_unanswered` while a broadcaster may still hold the payment and has not refused, or left unanswered, an offer made `TRACKER_AGE_SECS` after the bytes last reached it: one whose last answer on the post record is not that it keeps nothing, and, after a post nobody reported, every one, from that post on (a live payment with no readable post on record: since its hold opened; never for one already failed), or while a payment built on it is held or may still be held by one (the newest is released first), `seen`, `not_absent` (the broadcaster's status that another transaction spends the same coin among them: it keeps the payment beside that one), `below_depth` while the checked proof of a transaction that beat the payment, or beat one whose open hold keeps a coin of it, is short of `SPEND_DEPTH`, and `not_answered` while a status source does not answer or no ask for that proof was answered; the hold and every coin as they were), and otherwise the payment is retired as `release` would have retired it and its coins come back on the retire's rules (an `upgrade` row is closed for the locked-input re-check); it cannot be undone. `--all --execute` asks a hold refused for a newer one again once that one is released (`release_all`, `src/commands/release_held.rs`).
- After the retire, and after the claim of its request for a payment already `failed`, the command reads the payment again and ends the hold only when its transaction reads `failed` and its request `invalid` or `doubleSpend` (or it has none), refusing `sending` otherwise.
- The close step, at every served pass and with `BROADCAST_RECONCILE=0` at the pass's interval alone, opens again any hold the operator ended, however long ago, whose payment is alive again (its transaction not `failed`, or its request neither `invalid` nor `doubleSpend`), logging `refusal_hold_reopened_after_release` at error.
- `actions` marks a held payment and totals the holds, `actions --held` lists them and, after them, each failed payment that locks coins with no hold of its own, with the act or the word that ends it, `balance` prints `held by M refused payment(s): S satoshis` after its sum (`--json`: `heldByRefusedPayments`; a beaten payment's on their own line and key, `heldByBeatenPayments`) and leaves the held sats out of `satoshis`, and `serve` and `daemon` warn `refusal_holds_open` at start; each appears only when a hold is open.
- A hold of road `beaten` (a payment another mined transaction beat after this version first opened the store; the first open by a writer marks the ones beaten before it, which are left as they are until one keeps something, or a live payment that a broadcaster has is built on it) lists every coin the payment and all built on it spent and ends by the close step once the competitor's checked proof, kept on the payment's tracker row, is `SPEND_DEPTH` deep; a replaced block opens it again; after 16 asks that found no proof it stays open under `hold` and ends under `release` (`src/competitor_depth.rs`, `src/store/refusal_hold/beaten.rs`).
- `send`, `split`, `drain` and `gift-send` run one round of that step before their gate.
- A hold of road `upgrade` (a payment already failed before the hold setting) is left open by the close step without asking the tracker: it ends by `release-held`, by its own proof if the library's unfail finds one, or once a payment it is built on is beaten at the depth; once its payment is recorded beaten (`doubleSpend`) it is judged by its competitor as any other road's.
- While a hold of road `beaten` is open, an output made by a payment of this wallet's making that is the beaten one or is built on it, whoever made the beaten one, is held the same way, by the plain offer and by a named input alike, and never a received payment's; the reason is `held: produced by <maker> while payment <txid>, which it is or is built on, is held: another transaction is named as spending an input of <txid>; offered again if <txid> is proven, never if the other one is` (#790). A hold that lists no coin stays open while the family has such an output a door could offer (unspent, and in a basket or spendable).
- That held change is in neither sum: `balance` prints it on a line of its own, `change of beaten payment(s): S satoshis` (`--json`: `heldByBeatenPayments.changeSatoshis`), the 402 names it, and `GET /health` adds `refusalHolds.changeSatoshis` only when some is held.
- `listOutputs` is a wire answer and is unchanged: an output of an open hold may be listed there and is never offered.
- With `--execute`, `release-held` runs the five steps of `refusal_hold::release` (the close step, the `sending` refusal, the guard, the definitive absence asked again, the retire `release` would have run) and records `ended_by = operator` with the request's `operatorRelease` note. Every refusal exits non-zero and leaves the hold as it was.
- The `--json` keys of `actions`' mark and of `actions --held` are `held` and `heldTotal` (`src/commands/held.rs`); the mark, and `onRecord` under `held`, say what each broadcaster is on record as having answered, and `refused` only where every one refused. `actions --held` adds `lockedByFailed` when a failed payment locks coins with no hold (`locked_with_no_hold`, `src/retire_guard.rs`).
- The stable line (`main`) does not have the hold yet.

## 11. The chain word and its repair

One chain word per wallet (#639). `--testnet` is the context's chain, the
store's `chain` setting that `init` writes once, the chain the `Wallet` is
built on, the chain `Services` is built for (`ServicesOptions::mainnet()`
or `testnet()`), and the one the toolbox's `internalizeAction` judges a
received payment by.

- A `--testnet` wallet's `getNetwork` answers `testnet`, and its door judges under testnet's heights (Genesis 1,344,302). A mainnet wallet answers `mainnet`.
- A store whose `chain` setting is the other chain's is refused at open, by name, before anything is served (`store::require_chain`): at `serve`, `daemon`, `serve-fleet`, `tick` and every command with a context. `ui` refuses a store of the other chain too.
- **The repair (#682).** A `--testnet` store made under a toolbox at 0.14.0-beta.3 or below reads `main`. Its refusal names `bsv-wallet --testnet repair-chain` (with the store's `--db`). That command reads the chain the header service serves, by its block 0, then the newest stored proofs against it (the oldest too when none is on it). It writes the word only on a stored proof found on that service when the service's chain is the command's (`agrees`), or with `--unchecked` when nothing is positive (`none`), never when a proof is found on the other chain's service (`disagrees`). It is a dry run by default. `init` and `ui` ask the same check.
- **One wallet per store.** The toolbox refuses a second identity on a store and does not open a file in which several users each hold a wallet (`Error::SharedStore`). This wallet counts nothing itself: it words that refusal for a person where a store is opened or a wallet built on it (`src/store/shared.rs`: what was found, that it is not opened, keep the version that made it until each wallet has a store of its own; a root key that is not the store's is named as that). A served door answers it 409 `CONFLICT`.

## 12. Starting up, the server and the commands

**Dependencies.** `bsv-wallet-cli` stands on `bsv-wallet-toolbox-rs` (the wallet engine: SQLite storage through sqlx, signing, broadcasting, the monitor), which stands on `bsv-rs` (the `WalletInterface` trait, the crypto). While `beta` waits for the libraries' next releases it takes bsv-rs from the registry and the toolbox and bsv-tracker from their `beta` branches: the same spelling in both manifests, the exact commits in the two committed locks (`cargo update --precise`). `Cargo.toml` says `publish = false` meanwhile, and `release.yml` refuses a tag while a lock holds a `git+` source. `main` never pins a prerelease. A change that names a dependency in `Cargo.toml` moves `fuzz/Cargo.lock` too.

**Start-up** (`src/main.rs`, `src/cli.rs`, `src/context.rs`)

- `main` parses the arguments with clap, loads the configuration, starts tracing, then runs one command. `bsv-wallet --help` lists every command and the five global flags: `--testnet`, `--db` (default `wallet.db`, a relative path, so the file lands in the working directory: a service should pass an absolute one), `--port` (default 3322; only `serve` and `daemon` use it), `--json` (only commands that print a table read it: a command with a context reads `ctx.json_output`, the others take it as an argument), `-v`/`--verbose`.
- Most commands open a `WalletContext`, which owns the whole stack: `load` for a read, `load_to_write` for a command that spends, receives or settles, `open_for(execute)` for a command with a dry run. These open none: `init`, `respend` (refused before any open), `tick`, `daemon`, `serve-fleet`, `services`, `config`, `ui`, `backup`, `repair-chain`.
- `ROOT_KEY` is not needed by `init`, `config`, `services`, `backup` and `respend`; it is optional for `ui` and `repair-chain`; `serve-fleet` reads each seat's `.env`. `init` refuses an existing `.env` without `--force`.
- `WalletContext::load(&config, json)`, in order: take `ROOT_KEY` from the configuration (a clear error if missing); parse the key and derive the identity key; take the chain from `--testnet`; open the store at `--db` (`open_store`); run `make_available()`, the SQLite migrations, without which every query is "no such table"; build the services from the configuration (`services_env::services_options`) with `CHAINTRACKS_URL`; then `WalletContext::on_store` refuses a store of the other chain (section 11) and builds the `Wallet` on the chain.
- A file that holds more than one wallet is not opened, and one that holds another key's wallet is refused before anything is written to it (`store::shared::require_wallet_of`). `init`, `tick` and `daemon`'s `store::open_shared` ask the same, `ui` and `repair-chain` when a root key is configured, and `serve-fleet` asks it of every tenant before it opens any to serve (`store::shared::judge`).
- `src/lib.rs` is the library the binary, the tests and the MCP companion share: one copy each of the verifier, the explorers, the server, the configuration, the gate, the tracker host and the store.

**The server** (`src/server/`)

- `mod.rs` is the router, the layers, TLS, `SpendingLock`, `ServerConfig` and the shutdown; it exports `make_router()`, `run()` and `make_wallet_state()`. `handlers.rs` has one handler an endpoint: it translates between the MetaNet Client's JSON and the SDK's types and calls the wallet. `types.rs` holds the `Mc*` request and response structs for the endpoints whose SDK types have no serde derives (the core, crypto and key-linkage endpoints); the others deserialize the SDK's types directly. `error.rs` is `Kind` (a status and a code per refusal) and `AppError`. `owner_door.rs` is the owner's four `/origins` routes.
- **The translation** (`types.rs`). `protocolID` is a mixed array on the wire, `[2, "name"]`, and `Protocol { security_level, protocol_name }` in the SDK; levels 0, 1 and 2 are `Silent`, `App` and `Counterparty`, any other an error. `counterparty` is `"self"`, `"anyone"` or a public key in hex, read by bsv-rs's `validate_public_key` (the reference wallet's `validatePublicKey`); `createSignature` requires it, the other five crypto endpoints do not. Bytes (`data`, `signature`, `tx`, `ciphertext`, `hmac`) are arrays of numbers, never hex: `createHmac` answers `hmac.to_vec()` for that. A locking script is hex on the wire and bytes in the SDK.
- **Capital D.** serde's `rename_all = "camelCase"` writes `protocolId`; the MetaNet Client sends `protocolID` and `keyID`. Every struct with the field carries `#[serde(rename = "protocolID", alias = "protocolId")]` (the six key-derivation requests get both from `key_request!`). The rename is the wire name, so a refusal names the field as the caller sent it (#122 item 3); the alias still reads the lowercase spelling. Without the rename the field is dropped in silence.
- **`getVersion`** answers this wallet's name and its version's core, `bsv-wallet-cli-<major>.<minor>.<patch>` (`handlers::WALLET_VERSION`): BRC-100's `[vendor]-[major].[minor].[patch]` within 7 to 30 bytes, the MetaNet Client's shape (#122 item 6). Never the toolbox's string. A pre-release identifier has no room in it; `bsv-wallet --version` prints the whole version. The wire fixtures write it as `bsv-wallet-cli-<major>.<minor>.<patch>`, so a version commit moves no fixture.
- **The spending lock** is a FIFO mutex, injected as an axum `Extension`, as `ServerConfig` is. `createAction` takes it, and so does `relinquishOutput`; a `createAction` that only sends (`sendWith` alone) takes none. With few coins, spends side by side would race on SQLite's write lock; the lock queues them so each sees the last one's change. `createAction` logs after it lets the lock go.
- **`createAction`.** `sign_and_process: true` with `noSend: false` signs and broadcasts (the default). `noSend: true` signs and does not broadcast: it is not a dry run. `sign_and_process: false` returns an unsigned template for `signAction`. An absent or empty `inputs` is passed as `Some(vec![])`, which tells the SDK to choose coins. Outputs carry `basket`, `custom_instructions` and `tags` through. The answer's `tx` is AtomicBEEF (the SDK's BEEF through `to_binary_atomic`), or the raw transaction bytes if that conversion fails. `no_send_change` and `send_with_results` pass through as `serde_json::Value`; a request naming a non-empty `noSendChange` is refused 501 `SEND_WITH_NOT_SUPPORTED`. The signable reference is the base64 text of twelve bytes (`spend_gate::reference_string`), which `signAction` and `abortAction` take unchanged.
- **BEEF and AtomicBEEF.** WhatsOnChain returns standard BEEF (`0x0100beef`); `internalizeAction` requires AtomicBEEF (`0x01010101`). The conversion puts the AtomicBEEF header and the reversed txid before the standard BEEF.
- **The browser gate** (`origin_gate.rs`, `powers.rs`; #411, #414). Every route but `/arc-callback` requires an `Origin`; none is 400 `Origin header is required` (`VALIDATION_ERROR`). The originator a door judges is the origin's host, lowercased, with its port when named (`origin_gate::originator_of`, `extract_originator`). The `Originator` header never stands in for a missing `Origin`, and an `Originator` header or a body's top-level `originator` naming another host is refused. An originator `ALLOWED_ORIGINS` lists (the seed) is admitted at every door and host route with no row; the seed is logged by name at start, and unset seeds nothing. Otherwise each door asks its powers through `powers::Asker::ask` after its arguments parse (the door-to-kind map of `docs/design/origin-grants.md`): a live grant row admits; a revoked one refuses 400 `ERR_PERMISSION_DENIED` at once; none, or an expired one, holds the call on its pending row until the owner answers (grant: the door runs; deny, or the row deleted: 400 `Permission denied.`; shutdown: 503 `WALLET_BRIDGE_UNAVAILABLE`). Held calls are capped at 2 an originator and 4 in all (429 `ERR_PERMISSION_PENDING_LIMIT`). When a caller disconnects, its open spending rows go at once and the others are marked abandoned for a 10 s reconnect window.
- **A page's spend** (`Asker::spend`) is asked last, inside the spending lock; its amount is the outputs' sum (W6 of the design). A live spending row admits while this UTC month's tally (`origin_spends`) plus the amount is at most its ceiling, equal admitting. Past it, or with no row, the call is held (past a ceiling, as a renewal) with the lock let go, then takes it again: `once` admits the one call and writes no row, `grant` is checked again. The door opens the admitted spend's row under the lock before the toolbox's call (a write the store refuses refuses the call by the store's class, nothing built), gives it the txid signed or the reference deferred on the toolbox's success, and deletes it on any failure (the toolbox's refusal, a broadcast retired 502). An amount of 0 and a seed-listed caller leave a row of 0 satoshis: a row says who prepared a payment. A `sendWith` sends only its caller's own prepared payments, bearer or not (`Asker::sender`, #147). `signAction` fills the txid; `abortAction`'s success deletes the row. The month's tally leaves out a row whose transaction is `failed`, by whichever road it was retired, and counts it again if its own proof brings it back (#692).
- **The open doors** and level 0 answer any page (W15), with no row, within a bound per originator held in the process's memory (`open_bounds.rs`, #541): a presence door (`isAuthenticated`, `waitForAuthentication`) once a minute; the four chain doors together 60 a minute with a burst of 10; the level-0 powers the same on their own. Past it: 429 `ERR_RATE_LIMITED` naming the door and the window, with `Retry-After`. The seed and the owner are outside it. `/isAuthenticated` always answers true: it is a presence check, not auth. The status handlers name `localhost` to the wallet as their originator.
- **The owner's routes** (`GET /origins`, `POST /origins/answer`, `/origins/grant`, `/origins/revoke`) are host routes over the per-origin grant rows, each through `store::origin_grants`; never BRC-100 and never a page's. The router serves them before the doors (the doors are its fallback), behind the owner's admission (no `Origin`, a loopback `Host`, never a preflight: 403 `ACCESS_DENIED` naming the rule) and then the bearer; the page gate, the CORS layer and the preflight's gate never see them. The other host routes answer the owner or the seed, never a page.
- **The layers**, outermost first: the body limit, tracing, the extensions, the preflight's gate, CORS (it echoes every parsed `Origin` and answers its preflight), the bearer (checked ahead of the gate; it never admits a page), the browser gate, a revoked row no body can change (`powers::refuse_revoked`: `listCertificates`, `discoverByIdentityKey`, `discoverByAttributes`), then the body is read (`lenient_json_body`: every request with a content type, so a text-typed body is capped and cleaned as a JSON-typed one, and a disagreeing body `originator` is refused). The caller is judged before any body is read (#753); every other door names its power from the body, so its rows are read after it.
- **Bodies** (`handlers/json_body.rs`). A body is read as the MetaNet Client sends it: JSON under any content type, and `{}` when the request has none. A parser reads a caller's bytes only through `Bounded`, which refuses one nested deeper than 64 levels by a scan that allocates nothing, at every door, the status doors (which use no body) too; the test build counts each use (`parses`). A body that does not parse, or a field missing or mistyped, is 400 `VALIDATION_ERROR` `{code, message}`, never axum's own text. The cap is 50 MiB (`BODY_CAP`; past it 413 `TOO_LARGE`) on every route but the two BEEF doors, `/createAction` and `/internalizeAction`, which have none: a valid BEEF is never refused for its size, the body is held whole, and the toolbox refuses invalid bytes only (400 `VALIDATION_ERROR`, the offset and the kind). `/arc-callback` judges its token, then reads its own body (1,000,000 bytes at most, the same depth, `BAD_JSON` past it).
- **Refusals** (`error.rs`). The body is `{"code": "...", "message": "..."}`, logged at warn. The status and the code come from the error's type, never its words: the toolbox's twenty refusal classes map one to one (#330), its typed faults by family (#342), a fault with no class is 400 `ERROR`, a transport fault 502 `SERVICE_ERROR`, a busy store 503 `STORE_BUSY` with `Retry-After: 1`. `tests/arch_no_error_words.rs` holds that.
- **Connections** (`src/serving.rs`, `connections.rs`; #753; the values are `docs/WIRE.md`'s, "The connection"). One loop serves the wallet's server, `serve-fleet`'s tenants, the inspector and, under settings of its own, the relay: HTTP/1.1 alone, with TLS and without. The process has one number of places, sized at start by the open-file limit it is given, which it never raises (`MOST_OPEN` 1,024, a caller not admitted counted at `HOLDS` 48 KiB; over TLS `MOST_OPEN_TLS` 384 at `HOLDS_TLS` 120 KiB; `tests/connection_cost.rs` measures both). With every place taken, the connection that has waited longest on its caller gives way to a new one. One with a request at its door never does, and neither does one whose answer to an admitted caller is not yet all written or, where that answer is its last, not yet closed behind it (`serving::At::Over`). One told to give its place up looks once at its socket, and a request already there is answered first; that answer says `connection: close` and is the connection's last. A request is begun once the answer before it is all written; behind an answer to a caller not admitted nothing is, and anything sent there ends the connection. Over TLS a connection gives way from 250 ms after its accept, or once it has been answered (`serving::GREETING`).
- **Whom the loop is told of.** `connections::vouch(&request)` says that the wallet admits a request's caller. It is called where a layer admits one and nowhere else: the bearer's (`auth_middleware`), the seed's and the owner's (`origin_gate::gate`, and `owner_door.rs` at the owner's own routes), a page whose powers are granted, a spend among them (`Asker::ask`, `Asker::spend`; a call held for the owner is told at the owner's yes), the callback's once its token is judged, and the inspector's own page. A page answered at an open door or at level 0, a preflight and a refused call are not told. While the body of a page that no layer has admitted is arriving, its connection may give way (`connections::receives`, held by `lenient_json_body`). `connections_tests.rs` holds the table.
- **Shutdown.** `run()` hands `connections::serve_over` a future that ends at ctrl-c. The loop then accepts no more, tells every open connection to close behind the request it is at, over TLS as without it, and returns when they have; held calls end with the 503 above.
- **Decisions.** REST-style POST routes (`/createAction`, `/getPublicKey`), not JSON-RPC, because that is the MetaNet Client's shape. SQLite through sqlx: one file, no database process. The libraries come from crates.io, so a fresh clone builds with no sibling directory (once the git edges above are gone). Discovery reads the trust settings of `TRUST_SETTINGS` (#331). `src/tracker_host.rs` stores a hint in the tracker crate's serde form, and holds, as stored and surfaced, a row whose hints it cannot read.

**The commands** (`src/commands/`, one file a command; `bsv-wallet <command> --help` says what each takes)

- `send` tags an output to another address `relinquish`, so the wallet does not count it as its own, and prints AtomicBEEF hex for a wallet-to-wallet hand-over. A send to the wallet's own deposit address (its locking script is `brc29::deposit_script`; the identity or deposit key in hex is taken as that address) is kept (#38): untagged, then internalized as a wallet payment with the deposit remittance (`fund`'s prefix, suffix and anyone sender), so the balance moves by the fee alone. It needs the header service and is refused before anything is built without one.
- `fund` internalizes a BEEF given as hex. It names the "anyone" key as sender, since a faucet or an exchange is no BRC-100 sender; that must match the derivation the wallet's address was made with. The BRC-29 constants are defined once, in `src/brc29.rs`.
- `split` makes N equal outputs (2 at least) from one page of at most 10 unheld default-basket coins, or the `--from` coins. Its fee reserve is the estimated size, 500 sats at least.
- `balance` pages through every output, 100 a page, and leaves out coins an open hold keeps. `outputs` and `actions` read one page of 100. `actions` marks each prepared, unsent (`nosend`) action with what it holds, its age, txid and reference; `--prepared` lists them alone, and `abort-action <txid|reference>` aborts one through the served door's guard (#673).
- `compact` is one pass of the toolbox's BEEF compaction over the stored input BEEFs.
- `init` writes `ROOT_KEY` to `./.env` and prints the identity key and the address.
- `ui` is a web server of its own, served by the same loop under the same bounds (default port 9321, `--ui-port`) serving an embedded page (`src/ui/index.html`). It never goes through the wallet engine: it opens a read-only pool for its reads and a store handle for the origins view's writes, and queries the database through sqlx. Every read, the custom SQL box's too, runs on a pool opened read-only (`SQLITE_OPEN_READONLY`), so SQLite refuses any write whatever the SQL's text (a `;` and a second statement, a CTE before an `INSERT`, a `PRAGMA` that writes); the open flag and not `PRAGMA query_only`, which one query's text can turn off. The `SELECT`/`WITH`/`PRAGMA`/`EXPLAIN` prefix check is a courtesy message, never the guard (#440). Blob columns show as cut hex; a filter casts every column to text and uses `LIKE`. Its balance is per basket and counts what `balance` counts (`spendable_where()`: `spendable=1` with status `completed`, `unproven`, `nosend` or `sending`, less a received payment no broadcaster has taken and less the coins an open hold keeps). Its origins view (`/origins`, `GET /api/origins`, `POST /api/origins/answer`, `POST /api/origins/revoke`; `ui/origins.rs`) writes through `store::origin_grants` and admits only the inspector's own `Origin`: a granted page must not write a grant (#414).

## 13. The tests that read the source

A few tests read the shipped code as text and call none of it. Each guards
a rule no behaviour test would notice breaking, and each says what it
guards at the top of its own file.

| Test file | What it refuses |
|---|---|
| `tests/arch_no_unwrap.rs` (A4) | an `unwrap()` or `expect(..)` in shipped code: a fault is an error the caller sees, never a panic during a spend |
| `tests/arch_config_env.rs` (A7) | a read of the environment outside `src/config.rs` and `mcp/src/config.rs`: a setting read at its use is not checked at start |
| `tests/arch_no_error_words.rs` (A8) | an error classified by its words (`e.to_string().contains(..)`), in any shipped file |
| `tests/arch_tracker_doors.rs` (A9) | the tracker's switch that lets an ended transaction come back, which this host does not yet support |
| `tests/arch_raw_writer.rs` (A10) | the store's raw writer, in shipped code or in a test: a write goes through `write_tx` or `WriteOne::write_on` |
| `tests/arch_abort_sites.rs` (A11) | a call of the wallet library that ends a payment, outside the one door that asks this wallet's guard first (`src/retire_guard/door.rs`), or a real retire that is not behind a dry run and from the root it named, or a second place that runs the library's re-check of locked coins (#746). What the guard answers for each road, by the state of a payment and of what is built on it, is the table of `src/tracker_words_witnesses/cleanup_beaten/every_road.rs` |
| `tests/arch_end_sites.rs` (A12) | a place that writes a payment `failed` or `invalid`, turns a coin on, clears its spender, frees a locked input or ends a hold, and is neither a road of that table nor listed with the reason that it is none; a reason whose test does not reach the place by the calls of the code; the name of one of the wallet library's functions or tasks that write a payment, a coin or a request, outside the one door, which asks first whether an earlier failed payment spends the coin, and outside the list of those that end nothing, each with its reason; and such a function or task of the library at the commit the lock names that is in no list: the list is read from the library's own source (`tests/arch_support/library.rs`) (#746) |
| `tests/arch_sql_sites.rs` | a list of the tracker's stored words that misses one (a missing word misreads a coin) |
| `tests/coin_table_writers.rs` | a new file that writes a coin table (`outputs`, `transactions`, `proven_tx_reqs`, `proven_txs`) |
| `tests/http_client_holders.rs` | a new file that holds an HTTP client |
| `tests/rule_28_sites.rs` | a file of `src/` that reaches an explorer past the settings |
| `tests/brc100.rs` | a served key that is neither BRC-100's nor a row of `docs/BRC-100-EXTENSIONS.md` |

The scanner they share is `tests/arch_support/mod.rs`; its module doc says
what counts as shipped code. It is a text scan, with these known limits: a
name reached through an alias is one site at its `use` and none at its
calls (`use std::env::var as v;`); a name passed as a value is not seen
(`.map(Option::unwrap)`); an error's text bound to another name before it
is tested is not seen (`let s = e.to_string(); s.contains(..)`); and an
item behind a test gate that is not `#[cfg(test)]` exactly is counted as
shipped code.

**Fuzzing.** The five fuzz targets are `fuzz/fuzz_targets/`, each with its own doc; their seeds replay on stable in `Test` (`tests/fuzz_replay.rs`). Run one locally from the root, scratch directory first so new entries stay out of the seeds: `cargo +nightly fuzz run <target> <scratch-dir> fuzz/corpus/<target> -- -max_total_time=300`. A crash's fix lands with its input added to `fuzz/corpus/<target>/` and, where the bytes are the wallet's to judge, a unit test on the reader that crashed.
