# Rusty Hermes Desktop — Protocol & Store Notes

Worker-maintained record of traced RPC/REST/UI/store facts, one bullet per fact,
citing the mobile source path traced (AGENTS.md). Created with card T9;
protocol sections (gateway methods, REST endpoints, WS events) land with their
cards (T3/T4/T5) rather than being pre-sketched here.

## Build environment (card T2 — cxx-qt smoke, 2026-10-13)

Traced sources: KDAB/cxx-qt v0.10.0 (crates.io tarballs + GitHub tag, verified
identical), crates.io JSON API, live container probes. Fact-per-bullet with
source paths noted.

- **Versions pinned** (crates.io, all released 2026-08-24): `cxx-qt =0.10.0`,
  `cxx-qt-lib =0.10.0` (features `qt_gui`, `qt_qml`), build-dep
  `cxx-qt-build =0.10.0`. The family (cxx-qt-gen, qt-build-utils) ships in
  strict lockstep via `^0.10.0` reqs. `cxx = "1.0.176"` as floor (cxx-qt's
  requirement); Cargo.lock resolves cxx 1.0.205.
- **`cxx` must be a direct dependency of the app crate.** `#[cxx_qt::bridge]`
  expands to a `#[cxx::bridge]` module whose attribute path resolves in the
  consuming crate; without cxx in the app's Cargo.toml rustc fails with
  "non-foreign item macro in foreign item position: include". (Probed with an
  isolation crate in the container.)
- **Leftover `src/lib.rs` next to the bin breaks cxx-qt linking.** Cargo then
  compiles lib+bin units; the bin unit receives the build script's `-L`
  entries but NOT its `cargo:rustc-link-lib=static:+whole-archive=…`
  directives, and since the self-contained bin never uses the lib, its rlib
  (carrying those flags via metadata) is not passed to the linker at all.
  Result: `libhermes-app-cxxqt-generated.a` and both hermes-app initializer
  whole-archive libs are never linked → QML module plugin and qrc resource
  registrations silently missing at runtime. Fixed by deleting the placeholder
  lib.rs (bin-only crate — the layout of KDAB's `cargo_without_cmake`
  example). Verification trick: `nm $bin | grep cxx_qt_init` must list 4
  symbols (crate_cxx_qt, crate_cxx_qt_lib, crate_hermes_app,
  qml_module_com_m57_rustyhermes).
- **lld is required in the image.** cxx-qt-build's `QtPlatformLinker::init()`
  (qt-build-utils/src/platform.rs) auto-passes `-fuse-ld=lld` when an `lld`
  binary is on PATH, because GNU ld.bfd fails to link the +whole-archive
  initializer crates (undefined `cxx_qt_init_*`). Added `lld` to the
  Containerfile. Cargo caches build-script output: after installing lld,
  `cargo clean -p hermes-app` was needed before `-fuse-ld=lld` was applied.
- **Qt discovery needs no env vars on Fedora distro Qt**: `/usr/bin/qmake`
  ships in qt6-qtbase-devel; moc/rcc/qmlcachegen/qmltyperegistrar live in
  `/usr/lib64/qt6/libexec/` (not in PATH) and are located via the qmake
  query. Container has Qt 6.11.2 (objectCreationFailed needs ≥6.4 ✓).
- **QML module URI must be identifier-safe** (no hyphens): chose
  `com.m57.rustyhermes`, mirroring the mobile package's `com.m57.*` vendor
  prefix.
- **qrc URL form for a QmlModule**: `QmlModule::new(uri).qml_file("qml/main.qml")`
  registers under `qrc:/qt/qml/<uri-with-dots-as-slashes>/qml/main.qml` —
  the dotted URI ("qrc:/qt/qml/com.m57.rustyhermes/…") does NOT resolve and
  fails with "No such file or directory". (Matches the cargo_without_cmake
  example's `qrc:/qt/qml/com/kdab/cxx_qt/demo/qml/main.qml`.)
- **Selftest root-object check**: cxx-qt-lib's QQmlApplicationEngine wrapper
  (crates/cxx-qt-lib/src/qml/qqmlapplicationengine.rs) has no rootObjects();
  the smoke instead verifies bridge reachability — main.qml's root
  `App { Component.onCompleted: app.markQmlReady() }` sets a Rust static
  (`qobjects.rs::QML_READY`) that main.rs checks after load(). QML errors
  (missing type/property) fail the load, keeping the flag down.
- **Qt diagnostics get swallowed in pipes**: a failing engine load prints
  NOTHING under podman's non-tty stdout/stderr. Run smokes with
  `QT_FORCE_STDERR_LOGGING=1` to see QML/qWarning output. Also: the
  container has no UTF-8 locale, so Qt warns once and switches to C.UTF-8
  (cosmetic).
- **clang-format is optional at build time.** KDAB's clang-format-rs just
  shells out to a system `clang-format` binary; cxx-qt-gen falls back to
  unformatted generated C++ when absent (src/writer/cpp/mod.rs `unwrap_or`).
  Image has none — cosmetic only.
- **QGuiApplication, not QApplication**: QML apps use QGuiApplication and
  cxx-qt-lib only wraps that (card T2 text said QApplication; deviating per
  Qt's actual requirement).
- **QtQuick.Controls ships in Fedora's qt6-qtdeclarative rpm on Qt 6.11**
  (libQt6QuickControls2.so.6 present) — no separate qtquickcontrols2 package
  needed for `import QtQuick.Controls` in the container.

## Store (card T9 — chat history store, rusqlite)

Traced mobile sources (`../hermes_mobile/`, read-only):

- `app/src/main/java/com/m57/hermescontrol/data/local/ChatMessageEntity.kt` —
  column set, PK, index `(session_id, sort_group, sort_order, id)`,
  `isSessionStartMarker`, `canonicalMessageOrder`.
- `app/src/main/java/com/m57/hermescontrol/data/local/ChatMessageDao.kt` —
  query surface + `upsert` ordering-allocation rules.
- `app/src/main/java/com/m57/hermescontrol/data/local/HermesDatabase.kt` —
  Room v11, SQLCipher driver, migration list 2→11.
- `app/src/main/java/com/m57/hermescontrol/data/local/ChatMessageMapper.kt` —
  entity ↔ UI mapping (roles, statuses, provenance names).
- `app/src/main/java/com/m57/hermescontrol/ui/chat/ChatMessage.kt` —
  enumerations: `MessageRole {USER, ASSISTANT, SYSTEM, TOOL}`,
  `ToolStatus {RUNNING, COMPLETED, FAILED}`,
  `MessageProvenance {UNKNOWN, LOCAL_PENDING}`.
- `app/src/main/java/com/m57/hermescontrol/ui/chat/ChatMessageIdentity.kt` —
  `RestMessageId`: canonical ids are `rest-<sessionId>-<rowKey>`.
- `app/src/main/java/com/m57/hermescontrol/ui/chat/ChatTranscriptMerge.kt` —
  `isPermanentlyLocal()` (line ~799), the placement-only locality rule.
- `app/src/main/java/com/m57/hermescontrol/data/local/SessionListCacheStore.kt` —
  mobile's session cache is a SharedPreferences JSON page cache, not Room.

### Decisions (taken before code, per card T9 step 1)

- **Table set for MVP = 2 tables.**
  - `chat_messages` — column-for-column port of `ChatMessageEntity` (same
    names, same NULL/NOT-NULL/DEFAULT intent, same PK on `id`, same index
    `index_chat_messages_session_id_sort_group_sort_order_id`):
    `id, session_id, role, content, reasoning_text, timestamp` (epoch ms,
    display metadata only), `tool_name, tool_call_id, tool_status, is_streaming,
    display_kind, token_count, tps, completion_id, rest_id, sort_group,
    sort_order, message_provenance, local_anchor_order, local_predecessor_id`.
  - `sessions` — desktop-only, NOT a mobile port (mobile keeps no sessions
    table in Room): `session_id TEXT PK, title TEXT, created_at, updated_at`
    (epoch ms). It is a local registry of sessions the desktop has seen
    (sidebar can render offline); the gateway REST session list stays the
    authoritative source whenever reachable. `created_at` is fixed on first
    insert, `updated_at` on every upsert. No FK to `chat_messages` (messages
    may exist for sessions never registered, matching mobile behaviour).
- **Migration policy.**
  - Schema version lives in SQLite `PRAGMA user_version`; desktop starts at
    version 1. Mobile's Room v11 numbering is intentionally NOT inherited —
    there is no upgrade path from an encrypted SQLCipher mobile db onto the
    desktop store, and every desktop install starts fresh.
  - `MIGRATIONS: 1 → 2 → …` is a const table of SQL batches; open() runs the
    whole pending range in ONE transaction and sets `user_version` last, so a
    failed migration leaves the db untouched at its old version.
  - Opening a db whose `user_version` is GREATER than the newest known
    migration → open fails (`db too new`), never wipe, never downgrade. This
    mirrors mobile's `fallbackToDestructiveMigration(false)`.
  - Future versions add tables/columns (CREATE TABLE/ALTER TABLE ADD COLUMN);
    destructive schema rewrites require an explicit card decision noted here.
- **Intentionally NOT ported.**
  - SQLCipher. Cleartext on trusted LAN is the repo's stated posture; the file
    is protected by POSIX perms instead (see below). Desktop db = plaintext.
  - Mobile's plaintext-db/SQLCipher device-migration dance in
    `HermesDatabase.get()` (detecting and deleting legacy v1 files).
  - `replaceCanonicalHistory` + `confirmIdentity` + `deleteCanonicalIds`
    SWR-cache reconciliation writes. T8's restart/backfill flows via
    `events.since` per the card; if the port of that flow needs them, it
    extends the store via migration and records the decision here.
  - Provenance value `COMPRESSED_ALIAS` is still modelled and still excluded
    from the three read queries (port of the DAO's WHERE-clauses), but no
    desktop writer produces it yet (its only mobile writer is the not-ported
    reconciliation path above).
- **Storage/perm specifics.**
  - `rusqlite` with `bundled` sqlite; `journal_mode=WAL`,
    `synchronous=NORMAL`, `busy_timeout=5000`. The owning connection lives on
    exactly one dedicated thread for the life of the store (ARCHITECTURE.md process
    rule); callers talk via a cheap-clone handle over a job channel.
  - Db path: `<config>/hermarchy/chat.db` where config = `XDG_CONFIG_HOME`
    or `$HOME/.config` (both unset → error, never guess). Config dir created
    with mode 0700, db (and `-wal`/`-shm` sidecars while present) mode 0600.
    Profiles TOML (card T7) will live as sibling files in that same dir.
- **Behavioural ports that must stay in the store (T8 must not re-derive).**
  - `canonical_message_order(id, session_id)`: `Some(row_key)` iff `id`
    starts with `rest-<session_id>-` and the remainder is a nonempty decimal
    that fits i64 (else `None`) — from `ChatMessageEntity.kt`
    `canonicalMessageOrder` with `RestMessageId.sessionPrefix`.
  - `is_session_start_marker()`: `role == SYSTEM && (content ==
    "Session created" || content == "Session branched")`.
  - `upsert` ordering allocation (from `ChatMessageDao.upsert`): session-start
    markers → `sort_group=0, sort_order=-1`; ids with a canonical rest key →
    `sort_group=0, sort_order=row_key`; everything else → `sort_group=1` with
    `sort_order` from `existing.sort_order` (content/clock updates never move
    a local row) or a fresh `next_local_order()` =
    `MAX(rowid)+1` across ALL rows. `rest_id` fills from first sighting
    (`message.rest_id ?: existing.rest_id`), `completion_id` the same way,
    `COMPRESSED_ALIAS` provenance sticks once set, `local_anchor_order` keeps
    its transactional first-capture semantics, `local_predecessor_id` keeps
    the first non-null value.
  - `is_permanently_local()` port (ChatTranscriptMerge.kt:799) as a pure
    function of the persisted columns:
    `role==SYSTEM` OR (`role==USER` AND (`content` starts with `/` OR
    `display_kind=='clarify_response'`)) OR (`role==ASSISTANT` AND
    `display_kind=='local_feedback'`).
  - Read queries (`messages_for_session`, both page queries) exclude
    `message_provenance='COMPRESSED_ALIAS'` and order by
    `(sort_group, sort_order, id)`.
- **Deliberate API deltas vs the mobile DAO (documented, not drift).**
  - Page queries return OLDEST→NEWEST (ascending). Mobile
    `getLatestMessagePage`/`getMessagePage` return DESC and the UI layer
    reverses; the desktop store flips so callers can append pages straight
    into a transcript. Newest page = "last `limit` rows, ascending"; older
    pages fetch strictly before a cursor `(sort_group, sort_order, id)`.
  - Enums are typed Rust (`Role`, `ToolStatus`, `Provenance`) with string
    forms identical to mobile's wire/DB values; `Provenance` extends mobile's
    2-value enum with `COMPRESSED_ALIAS` which the mobile DAO writes raw.

## Gateway WS protocol (card T3 — JSON-RPC 2.0, MVP chat subset)

Traced mobile sources (read-only): `data/ws/JsonRpcModels.kt`,
`data/ws/HermesWsClient.kt`, `data/ws/RpcChannel.kt`, `data/ws/WsTransport.kt`,
`data/ws/WsMethods.kt`, `data/ws/EventParser.kt`, `data/ws/WsEvent.kt`,
`data/ws/contract/{RpcMethod,SessionPrompt,SessionControl,SessionEventsSince,SessionMisc,ConfigModel}.kt`,
`ui/chat/ChatViewModel.kt`, `data/model/BusySendMode.kt`,
`scripts/sync-gateway-contract.sh`, and the contract fixture
(`app/src/test/resources/gateway-contract/openrpc.json`).

Card-T3 name correction: there is NO `session.start_chat` — the turn start is
`session.create` + `prompt.submit` (and `session.resume` for restarts). The
card body's name came from an early sketch; the trace below is authoritative.

### Contract snapshot

- Vendored fixture lives at `crates/hermes-proto/tests/fixtures/openrpc.json`
  with provenance in `fixtures/SOURCE` (repo/ref/sha/date/path). Snapshot at
  write time: hermes-agent `7cc3fb8c…`, 2026-10-12 — 258 methods, info title
  "Hermes TUI/Desktop gateway 1.3.2".
- Contract top-level shape: `methods[]` (`name`, `params: [{schema: {$ref}}]`,
  `result`), `x-server-requests[]` (14 server→client request methods:
  approval, clarify, display.install.sudo, preview.act, preview.read, secret,
  setup_choose, sudo, terminal.read, tour, vault.code, vault.save_login,
  vault.unlock_prompt, window.read) and `x-notifications[]` (77 push event
  types). Params are a single object via `$ref` into `components/schemas`
  (traced from `openrpc.json` structure + `GatewayContract.kt:37-50`).
- Most param schemas set `additionalProperties: false` — the backend REJECTS
  unknown param keys. Regression guard from mobile #1118: an extra
  `since_seq` key on `session.events.since` broke replay with JSON-RPC error
  code 4000 (`GatewayContractTest.paramKeyCheckRejectsTheRegressionsItExistsFor`).
- Allowlisted non-contract methods (mobile `GatewayContractAllowlist`):
  `gateway.ping` is handled inline by the WS transport itself
  (`tui_gateway/ws.py`), and the legacy respond fallbacks `clarify.respond`,
  `sudo.respond`, `secret.respond`, `vault.unlock.respond`,
  `vault.code.respond`, `vault.save_login.respond` predate same-id response
  frames (#1119). Keep them on untyped requests only.

### JSON-RPC framing

- Client request ids are STRINGS: a per-connection monotonic integer counter
  rendered as decimal (`"1"`, `"2"`, …) — `RpcChannel.nextId()`
  (`RpcChannel.kt:49-53`, `JsonRpcModels.kt:18-23`).
- Outgoing request frame: `{"jsonrpc":"2.0","id":"<counter>","method":"…",
  "params":{…}}` — params is always an object (empty object legal), and the
  params object contains exactly the declared keys (see drift rules above)
  (`RpcChannel.createRequest`, `RpcChannel.kt:97-108`).
- ONE envelope model covers every incoming frame (`JsonRpcResponse` in
  `JsonRpcModels.kt:30-38`, classification in `EventParser.parse`):
  - `id` + `method` together = a SERVER→CLIENT REQUEST, never a response
    (`EventParser.kt:24-31` — JSON-RPC is peer-to-peer).
  - `id` + `result`/`error` (no `method`) = RPC response.
  - no `id` + `method` = notification. Gateway push events are notifications
    whose `method` is ALWAYS `"event"`; the event type lives in
    `params.type`, the payload in `params.payload` (`EventParser.kt:8-16`).
- Answers to gateway-originated requests are same-id frames WITHOUT method:
  `{"jsonrpc":"2.0","id":"srq-…","result":…}` or
  `{"jsonrpc":"2.0","id":"srq-…","error":{"code":…,"message":…}}`
  (`RpcChannel.kt:241-275`, `respondToServerRequest` /
  `respondToServerRequestError`).
- Default client request timeout 120 000 ms; a timed-out call is failed
  locally with the synthetic error `{code: -1, message: "Request timed out:
  <method>"}` (`HermesWsClient.kt:220`, `RpcChannel.kt:137-143`).
- `suppressErrorEvent`: per-request opt-in — when set, an arriving `RpcError`
  fails only the waiting deferred and does NOT emit the shared error event
  (used for "optional feature" probes like `subagent.list`, #1089)
  (`RpcChannel.kt:348-362`).
- `session.resume` / `session.events.since` results may contain
  `open_requests: [{id, method, params}]` — still-open server requests from
  before a reconnect, re-delivered as `WsEvent.ServerRequest(replayed=true)`
  through the same dispatch path (`RpcChannel.kt:300-313`).

### Chat turn mechanics (mobile `ChatViewModel.kt` / `WsTransport.kt`)

- Turn start = `session.create` + `prompt.submit`; restart = `session.resume`.
  Mobile sends `session.create` with `source:"desktop"` (`DESKTOP_SESSION_SOURCE`
  — declared on BOTH create and resume): an omitted `source` is resolved from
  the host environment (`_resolve_session_source` → `"tui"` on a headless
  backend), which reads as a surface switch and loses the `desktop_ui`
  toolset on resume (#1450) (`SessionPrompt.kt:17-33`,
  `ChatViewModel.kt:5205-5213`). Desktop port reuses the same constant.
- `session.create` result: `{session_id, stored_session_id}` — `session_id`
  is the RUNTIME id for every subsequent RPC/event; `stored_session_id` is
  the persistent identity that survives gateway restarts
  (`SessionPrompt.kt:44-47`). Mobile also passes `cwd` + `cwd_explicit=true`
  when a project folder with a launch cwd is staged
  (`ChatViewModel.kt:5207-5212`).
- 10 s client-side safety timeout clears the "loading" flag if
  `session.create` never resolves (generation-guarded so a stale timer can't
  wipe a newer request's state) (`ChatViewModel.kt:5215-5225`).
- A prompt composed while `session.create` is still in flight is parked
  (`pendingInitialPrompt`, #969) and dispatched automatically when create
  resolves (`ChatViewModel.kt:3399-3401`, `3561`).
- Prompt delivery: `prompt.submit` `{session_id, text, queued?}` — `queued`
  is serialized only when `true` (`WsTransport.sendMessage`,
  `WsTransport.kt:526-543`, `PromptSubmitParams`). Attachments: each image →
  `image.attach_bytes`, each file → `file.attach` (both require session_id),
  then the text becomes `@file:` refs + blank line + typed text; the backend
  auto-picks up the staged images (`ChatViewModel.kt:3395-3406`, `3977-3983`).
- Busy-send modes (`BusySendMode.kt: {CORRECT, QUEUE, GUIDE, INTERRUPT}`),
  decided in `sendMessage` (`ChatViewModel.kt:3454-3470`):
  - while streaming + GUIDE → `session.steer` `{session_id, text}` —
    guide the running turn WITHOUT interrupting;
  - while streaming, default (CORRECT) → `session.redirect` — interrupt +
    replace: mobile `sendRedirect` = `session.redirect`
    `{session_id, text}` (`WsTransport.kt:545-560`);
  - INTERRUPT → `session.interrupt` first, then `prompt.submit`;
  - INTERRUPT selected while NOT streaming but a delivery is outstanding →
    downgraded to QUEUE.
- Result acceptance: redirect OK iff `status == "redirected" || "queued"`;
  steer OK iff `status == "queued" || "steered"` (`ChatViewModel.kt:1936-
  1937`) — typed result `{status, text?}` (`SessionControl.kt:22-25`).
- `session.interrupt` `{session_id}` → result `{status}`; `/stop` (desktop
  parity) = interrupt + `process.stop` killing every background process
  (`ChatViewModel.kt:4999-5034`).
- Subagent steer/stop reuse `session.redirect` with slash-text
  `/steer <subagentId> <msg>` and `/stop <subagentId>`
  (`ChatViewModel.kt:5039-5113`).
- Duplicate-suppression: identical (session, text, attachments) submissions
  within 0.5 s are ignored (nanoTime-based submission key + window,
  `ChatViewModel.kt:3440-3443`).

### Streaming output (how it arrives)

- Streaming is WS EVENTS, not the RPC response: `prompt.submit` resolves to
  a tiny `{status}` result, and the actual assistant output streams in as
  `method:"event"` notifications. There is no `.respond` fallback for
  chat output — the legacy `*.respond` methods are only for answering
  server→client PROMPTS (clarify/sudo/secret/vault), never for events.
- Notification envelope: `{"jsonrpc":"2.0","method":"event","params":
  {"type": "…", "session_id":"…", "seq":N, "payload":{…}}}`
  (`EventParser.kt:8-16`).
- Token deltas: `message.token` | `message.delta` → text at
  `payload.text`; thinking/reasoning stream via `thinking.delta` /
  `reasoning.delta` the same way (`EventParser.kt:45-56`).
- `reasoning.available`: full reasoning trace at `payload.text` — the
  AUTHORITATIVE fill for the reasoning card, sent even when per-token deltas
  were throttled, dropped, or wiped by a mid-turn tool.start
  (`WsEvent.kt:42-53`).
- `message.complete`: payload carries the complete text + `reasoning`
  (authoritative fallback when deltas never arrived) + usage/avg_tps stats
  (`WsEvent.kt:54-73`). `message.start`/`message.done` bracket the turn.
- Tool activity: `tool.start`, `tool.complete`, `tool.progress` (preview),
  `tool.generating`, `tool.output_risk`
  `{tool_id,name,risk,findings,redacted}` (`WsEvent.kt:81-133`,
  `EventParser.kt:145-183`).
- Turn telemetry: `session.usage` push `{usage:{compressions, context_used,
  context_max, …}}` (live context meter), `todo.updated`
  `{todos, revision}`, `session.title`, `session.reclaimed` (runtime
  binding dropped, stored session survives), `session.updated`,
  `status.update`, `error` (gateway-level failure — #527 surfaced in UI),
  `background.complete`, `notification.show`/`notification.clear`
  (`EventParser.kt:273-344, 474-505`, `WsEvent.kt:203-505`).
- `request.cancel` `{method}` — the gateway withdrew a still-open server
  request (timeout/interruption) (`EventParser.kt:273-280`).
- Lifecycle changes broadcast: `cron.changed`, `sessions.changed`,
  `platforms.changed`, `pairing.changed`, `projects.changed` change-events —
  the gateway advertises `change_events: true` in `gateway.ready` and
  clients refresh instead of blind-polling (`EventParser.kt:299-302`,
  `WsEvent.kt:430-443`).

### Event backfill / replay (`session.events.since`)

- `session.events.since` `{session_id, last_seen:int}` → tolerant result
  `{events:[<same envelope objects>], latest_seq, truncated, epoch}`
  (`SessionEventsSince.kt`). NO profile field — profile is injected by the
  WS layer (`WsProfileParams`), never authored by callers.
- Live events are deduped per (session_id, seq) before parsing; the client
  advances a per-session seq watermark and on reconnect asks
  `session.events.since` with `last_seen = watermark`
  (`ReplayTracker`, wired in `HermesWsClient.kt:77-86`;
  dedupe gate in `RpcChannel.kt:315-326`).
- `truncated: true` or an `epoch` change (payload of `gateway.ready` carries
  `replay_epoch`) means the replay buffer cannot cover the gap →
  `TranscriptResyncRequired` → UI refetches full history rather than
  replaying partial events (`WsEvent.kt:507-513`).

### Config round-trip (`config.get` / `config.set`)

- `config.get` `{key, session_id?, cwd?}`; reasoning status read uses
  `key:"reasoning"` and reads result `{value, display}`
  (`ChatViewModel.kt:4401-4411`, `ConfigModel.kt:20-24`).
- `config.set` `{key, value, session_id?, scope?, confirm_expensive_model?}`
  — `key`/`value` always encoded, rest omitted when unset
  (`ConfigModel.kt:6-17`). Reasoning values are parsed by the BACKEND
  (not a client allowlist) so invalid values surface the real 4002 error;
  `config.set` result carries `{key, value}` for confirmation
  (`ChatViewModel.kt:4447-4467`).
- Profile injection: `WsProfileParams.decorate` adds `params.profile` for
  every PROFILE_SCOPED_METHODS entry (config.get/set, session.create/resume/
  list/delete/status, model.options, projects.*, connectors.*, plugins.manage
  …) when an active profile exists. Typed params deliberately omit a profile
  field so callers can never send it twice (`WsMethods.kt:160-228`,
  `SessionEventsSince.kt` comment).

### Server→client requests and the legacy fallback

- The chat UI routes: `approval`, `clarify`, `sudo`, `secret`,
  `vault.code`, `vault.save_login`, `vault.unlock_prompt` (mobile
  `GatewayContractTest.APP_HANDLED_SERVER_REQUESTS`). The gateway keeps each
  open until the client sends a same-id response frame
  (`WsEvent.ServerRequest`, `WsEvent.kt:256-273`).
- Approval prompts additionally carry the srq id in the parsed event payload
  (`server_request_id: "srq-…"` used for the response frame, desktop
  parity) (`WsEvent.ApprovalRequest` docs, `WsEvent.kt:289-321`);
  `approval.respond` IS a contract method for the event-style path, while
  modern gateways prefer the same-id result frame.
- Pre-srq gateways (old): the same prompts arrive as plain events with
  `request_id` and are answered via the legacy contract-less methods
  `clarify.respond` / `sudo.respond` / `secret.respond` /
  `vault.unlock.respond` / `vault.code.respond` / `vault.save_login.respond`
  (`GatewayContractAllowlist`, LEGACY reason #1119).

### `client.capabilities` + `gateway.ready` handshake tail

- On every `gateway.ready` event the client immediately sends
  `client.capabilities` `{server_requests: true}` (fire-and-forget) and
  parses the result's `declines_not_shown` flag; the ready payload's
  `replay_epoch` is fed to the replay tracker
  (`HermesWsClient.kt:155-177`, `RpcChannel.kt:63-95`).

### WS transport / auth pointers (details land with card T5)

- Before each handshake the client refreshes credentials per connection
  generation, then opens the socket with the token in the URL
  `token=` param (token redacted in all logs) (`WsTransport.kt:562-588`).
- Gated mode (`wsAuthParam == "ticket"`): POST `api/auth/ws-ticket` →
  `{ticket, ttl_seconds?}`; the ticket is base64url and MUST be parsed with
  a real JSON decoder (it can contain chars a naive regex eats);
  HTTP 401/403 → AUTH_EXPIRED, 408/429/5xx → RECONNECTING
  (`WsTransport.kt:226-339`, `WsTicketResponse`, `JsonRpcModels.kt:135-145`).
- Loopback mode: the dashboard session token is regenerated on every server
  restart, so the client re-mints it before each handshake (never gets stuck
  in AUTH_EXPIRED on auto-reconnect) (`WsTransport.kt:237-251`).

### Desktop-side Rust decisions (hermes-proto, card T3)

- serde maps an explicit `"result": null` to `None` — identical
  classification to mobile's nullable Kotlin decoder: such a frame is
  neither response nor notification (caller falls back to Unknown).
- `prompt.submit.queued` serializes only `Some(true)` (mobile
  `queued.takeIf { it }` parity); all other `Option` params omit on `None`.
- `RpcId` always serializes as a string, tolerates a numeric id on input.
- Typed subset implemented in `crates/hermes-proto/src/methods.rs`:
  session.create/resume/interrupt/steer/redirect, prompt.submit,
  session.events.since, config.get/set, client.capabilities —
  drift-checked against the fixture by
  `crates/hermes-proto/tests/contract_drift.rs` (names, params-schema
  presence, unknown/missing/optional-required keys, allowlist staleness).

- `scripts/sync-contract.sh` mirrors mobile's `sync-gateway-contract.sh`:
  default ref = the one pinned in `SOURCE` (reproducible re-runs), explicit
  arg (e.g. `main`) moves the snapshot; refreshes fixture + SOURCE and
  reruns the drift tests in the container.

## Gateway REST API + auth (card T4 — probe / token / basic + cookie)

Traced mobile sources (read-only): `data/remote/ApiClient.kt`, `AuthPayloads.kt`,
`DashboardSessionTokenRefresher.kt`, `TokenRefreshAuthenticator.kt`,
`NetworkResult.kt`, `ServerEndpoint.kt`, `OkHttpProvider.kt`,
`CookieManager.kt`, `CookieSerialization.kt`, `PersistentCookieJar.kt`,
`ServerHeaders.kt`, `ui/authlogin/AuthLoginViewModel.kt`,
`ui/authlogin/AuthProviders.kt`, `data/model/StatusResponse.kt`, and the
Authentication section of `README.md`.

### Probe — how the login screen detects the auth mode

- `GET api/status` is the authoritative probe (public, credential-free,
  `HermesApiService.getStatus`); `GET api/health` exists as an alternative but
  the login flow uses status. Mode is derived from the STATUS JSON
  (`auth_required` + `auth_providers` + `auth_flows`), never by sniffing
  redirects (`AuthLoginViewModel.probeDashboardInternal`).
- `auth_required` defaults to false when absent; the JSON is parsed tolerantly
  (`ignoreUnknownKeys` — mobile decodes via `JsonObject`, `StatusResponse.kt`
  carries the typed field set).
- Gate down (`auth_required == false`, loopback / `--insecure`): token mode. The
  client fetches the dashboard SPA root (`GET ${base}`) and extracts the
  embedded session token via regex `__HERMES_SESSION_TOKEN__\s*=\s*"([^"]+)"`
  → `TOKEN_ONLY` when found, `ALL` placeholder when not. The SPA fetch is
  best-effort: any failure there degrades only the extracted token, the probe
  itself succeeds (`AuthLoginViewModel.kt:462-486`).
- Gate up: providers come from `GET api/auth/providers` =
  `{providers:[{name, display_name?, supports_password:bool}]}`; entries named
  `drain-secret` are filtered (non-interactive service credential);
  `display_name` defaults to `name`; `supports_password` defaults false. A
  password provider → in-app BASIC_AUTH form; anything else → BROWSER
  (system-browser RFC 8252 native flow). Fallback when the providers endpoint
  is missing/malformed: bare names from status `auth_providers`, where only
  `basic` is assumed to take a password (`AuthProviders.kt`,
  `AuthLoginViewModel.deriveAuthMode`). `native_pkce` in the status
  `auth_flows` array ⇒ browser flow supported.
- Mobile `DashboardAuthMode`: `TOKEN_ONLY` (gate down + SPA token), `BASIC_AUTH`
  (gate up + password provider), `ALL` (gate down, no SPA token — placeholder,
  connect proceeds like BASIC_AUTH), `BROWSER` (native PKCE). Desktop T4 ports
  TOKEN/BASIC stamping + detection; the BROWSER (PKCE) flow is NOT ported.
- Token sources (README): `~/.hermes/dashboard-token.txt` or `~/.hermes/.env`
  as `HERMES_DASHBOARD_SESSION_TOKEN`. Loopback bind needs no auth gate.

### REST auth stamping (what every request carries)

- Token mode requests: `Authorization: Bearer <token>` stamped on every
  request (loopback/token mode; `ApiClient.restAuthInterceptor`); a blank token
  sends NO header (mobile `isNullOrBlank` branch). Endpoints also accept
  `X-Hermes-Session-Token` (backend `_require_token`, HermesApiService.kt
  OAuth comment) but the client always uses Bearer.
- Gated (basic-auth cookie) mode requests: NO `Authorization` header ever —
  the shared cookie jar attaches the session cookie; an
  `Authorization: Bearer …` header alongside cookie auth makes the dashboard
  401 (issue #470, verified live 2026-07-23). This is why REST tabs fail with
  "token expired" while WS chat keeps working if a client wrongly stamps both.
- Login (gated): `POST auth/password-login` (NOT under `/api/`) with JSON body
  `{provider, username, password, next:""}` (`AuthPayloads.kt`); default
  provider `basic` (README: default credentials admin/hermes). Success captures
  the session cookie via the shared jar; 401/403 surface as login errors.
- Token-mode connect validates the token with `GET api/sessions`
  (Bearer-stamped) and then CLEARS any stale session cookie so the jar only
  sends the Bearer token; gated connect keeps the cookie and switches the WS
  auth param to `ticket` (`AuthLoginViewModel.connect`,
  `AuthManager.setSessionCookie(null)`).
- After a successful gated login the WS ticket is minted POST `api/auth/ws-ticket`
  with the fresh cookie in the jar — T5's concern (recorded here, implemented
  with the WS client).

### Cookies (`hermes_session_at` family — CookieSerialization.kt)

- Session cookie names, strictest first: `__Host-hermes_session_at`
  (root-facing HTTPS), `__Secure-hermes_session_at` (HTTPS + reverse-proxy path
  prefix), plain `hermes_session_at`. Refresh/provider companions (native
  login only): `hermes_session_rt`, `hermes_session_provider`. Reads pick the
  strictest name present (`PersistentCookieJar.getSessionCookieValue`).
- Cookie lifetime is owned server-side; the dashboard rotates it via fresh
  `Set-Cookie` when the access token expires. Client-side storage uses a 10-year
  expiry + HttpOnly (+ Secure on https), host-only domain, path = configured
  base path (`CookieManager.setSessionCookie`).
- The jar is shared by EVERY client (REST + WS + probe; issue #470) so a
  Set-Cookie from login is reusable by ws-ticket/REST. Desktop T4: the REST
  client captures the session-cookie family from every response (rotation
  parity), replays the strictest one on later requests in Basic mode, and
  exposes set/clear for T7's profile store. Desktop delta: only the session
  family is captured/replayed (no store of unrelated cookies).

### Redirects

- Probe + WS clients are built `followRedirects(false)` (`OkHttpProvider.probe`,
  `.websocket`); per-origin header scoping means "Redirects outside that scope
  do not receive them, and WebSocket redirects are not followed"
  (README 'Where headers are sent'). Desktop T4: redirect policy none on all
  REST auth paths; any 3xx surfaces as a typed redirect error (never followed
  into a login page that would fake a 2xx probe).

### Timeouts

- Shared OkHttp base: connect 15s / read 30s / write 15s; probe + ticket-minting
  client: connect 5s / read 5s (`OkHttpProvider.kt`).

### Stale-token / 401 handling

- Typed error model (mobile `NetworkResult.kt`): `Http{code,message}`,
  `Connection{message,cause}`, `AuthExpired` (code 401 →
  "Authentication token has expired. Please log in again."),
  `Unknown`. `mapHttpError` prefers a FastAPI-style `{"detail": …}` string from
  the error body, else fixed per-code copy; 401 ALWAYS maps to AuthExpired.
- Token mode: `TokenRefreshAuthenticator` retries a 401'd request AT MOST ONCE
  (`priorResponse != null → give up`) after re-extracting the session token
  from the dashboard SPA root (scan capped at 64 KB,
  `DashboardSessionTokenRefresher.fetch`) and swapping the Bearer header.
  Ownership checks (#1552) ensure the refresh can't pick up a later profile's
  credentials.
- Gated mode: a REST 401 is NEVER retried — the cookie is genuinely expired ⇒
  route to `AuthSessionState.requireSignIn()` (TokenRefreshAuthenticator).
- Desktop decision (card T4): no in-client retry at all — a 401 surfaces as a
  typed `AuthExpired` immediately; the caller may re-auth explicitly. The SPA
  token re-extract is available as an explicit single-shot client method
  (mobile `refreshIfStale` semantics, caller-driven), so T7's connect screen
  can offer "token went stale → re-extract" without any silent auth loop.
- Auth token may go stale when the dashboard restarts (loopback token is
  regenerated per server start — same class as mobile's known 401 case); probe
  → clear 401 state message; reconnect asks for re-auth (ARCHITECTURE.md risk table).

### Desktop-side Rust decisions (hermes-proto, card T4)

- `ServerEndpoint` (port of mobile `ServerEndpoint`): http(s) base URL only,
  no userinfo/query/fragment, trailing-slash-normalized; `resolve(rel)` caps
  every request path to the configured (possibly reverse-proxy) base path and
  rejects blank/`..` segments.
- reqwest Client builder with cookie handle + `AuthMode` `{Token|Basic}`; probe
  (`/api/status` → SPA → providers), `login_basic` (`auth/password-login`),
  typed `get_json`/`post_json`, cookie family capture/replay, explicit
  `refresh_spa_token()`; wiremock fixture tests in
  `crates/hermes-proto/tests/rest_auth.rs`. No secrets in fixtures (example
  tokens/usernames only).

## Shell, shortcuts and palette (card T6 — decisions before code)

Traced: KDAB cxx-qt v0.10.0 book (`book/src/bridge/extern_rustqt.md`) +
`examples/qml_features/rust/src/{singleton,signals}.rs`, cxx-qt-lib 0.10.0
sources (`grep` of vendored crates), mobile `DESIGN.md`.

- **The registry is the single source of keys→actions.** All app actions with
  their id, label, display sequence, key combos and scopes live in
  `crates/hermes-app/src/shortcuts.rs` (pure Rust, unit-tested). QML binds
  exactly one handler: the shell root item's `Keys.onPressed` forwards RAW
  key events (`event.key`, `event.modifiers`, `event.text`) to the bridge
  invokable `Shell.handleKey(k, mods, text) -> bool` (the Shell QObject lives
  in `crates/hermes-app/src/shell.rs`, a sibling of T7's `App`, both declared
  side by side in main.qml); nothing in QML maps a key to an action, so the
  `?` palette always reflects reality. Mouse paths (rail clicks) call
  `Shell.navTo(index)` which executes the same registry action the keyboard
  would.
- **Scope model.** `Always` (palette-open (`?`), quit), `Main` (screen
  navigation `Ctrl+1/2`), `Screen(id)` (focus composer `Ctrl+L` is
  `Screen("chat")`), `Palette` (Up/Down/Enter/Esc inside the palette).
  Matching: palette closed → `Always|Main|Screen(current)`; palette open →
  `Always|Palette` (modal: nav shortcuts don't fire under the palette;
  printing `?` goes to the query buffer instead of re-triggering open).
- **Initial action set** (T6 MVP): `nav.chat`/`nav.connect` from the Rust
  screens table (so rail + palette derive from one list), `chat.focus_composer`
  (emits `composerFocusRequested` signal + bumps a `composerFocusSeq` counter
  property T8 can observe), `app.open_palette` (`?`), `app.quit` (`Ctrl+Q` →
  `QCoreApplication::quit()` via a minimal static-member cxx extern),
  `palette.move_up/move_down/commit/cancel` (`Up`, `Down`, `Enter`/`Return`,
  `Esc`).
- **Key matching.** cxx-qt-lib 0.10 has no QKeySequence wrapper (traced), so
  combos are stored as Qt int constants mirrored in the registry:
  `Qt::KeyboardModifier` bits (Shift 0x02000000, Ctrl 0x04000000,
  Alt 0x08000000, Meta 0x10000000, Keypad 0x20000000 — keypad ignored so
  numpad `Enter`/digits still match) and `Qt::Key` values (Escape/Backspace/
  Return/Enter/Up/Down 0x01000000-…; letters/digits/punct at ASCII codes).
  Strict combos (letters) require their mods and reject the other three
  modifiers; text-combos (the `?` entry) match EITHER `Key_Question` (0x3f)
  or `event.text == "?"` with Ctrl/Alt/Meta absent (Shift unrestricted, so
  keyboard layouts that emit `Shift+/` with different codes still work).
- **Palette editing is Rust-owned.** When the palette is open, printable
  characters (single non-control char in `text`, no Ctrl/Alt/Meta) and
  Backspace are consumed by the dispatch BEFORE action matching to edit the
  query buffer (a `palette_query` Q_PROPERTY). The palette has no real
  TextField — the query is rendered. Consequences documented, not bugs:
  no caret repositioning, no paste, no IME composition — acceptable for a
  filter box; revisit if a use case appears.
- **Fuzzy filter.** Subsequence match, case-insensitive, over label AND id,
  scored (adjacency + word-start bonus, gap penalty); deterministic order,
  ties keep registry order. Unit tests pin expected results for the queries
  the offscreen smoke drives.
- **Tab traversal boundary (decision).** Keyboard focus traversal (Tab/Backtab
  between the nav rail buttons and back) is Qt's native
  `activeFocusOnTab` handling — a presentation concern, NOT an action, so it
  is not a registry entry (same as mouse hover). All app-level keys still
  pass through the registry; unbound keys fall through QML naturally.
- **Theme tokens via a Rust QML singleton.** cxx-qt-build 0.10 generates the
  module `qmldir` without QML-file-singleton support (traced:
  `src/qml_modules.rs` — no singleton emission), so `qml/theme/Theme.qml` +
  hand-written qmldir would fight the generator. Instead the tokens live in a
  Rust-side `Theme` QObject marked `#[qml_singleton]`
  (`crates/hermes-app/src/theme.rs`), exposed as `QColor`/int/QString
  properties consumed as `Theme.<token>` everywhere. Color literals exist
  ONLY in `src/theme.rs`; QML carries none. `scripts/check-color-literals.sh`
  greps for `#rgb…`/`Qt.rgba(` outside the theme file. Spacing/type tokens
  follow mobile DESIGN.md's scale (xs 2 / sm 6 / md 12 / lg 18, radii 8/12,
  type 12/14/20); the neutral dark values are T6 placeholders that T10's
  preset engine replaces.
- **Offscreen selftest (T6 extension of the T2 smoke).** `--selftest` loads
  the real shell against `offscreen`; a `Selftest.qml` driver (instantiated
  only when `Shell.selftest` is true) replays key events through the REAL
  dispatch (`shell.handleKey(...)` invokable with synthetic Qt codes) one
  Timer tick per step, and asserts bridge state (palette open/close/filter/
  index/commit/nav, scoped focus-composer, quit via match-only
  `debugMatchAction` probe). It reports through
  `Shell.finishSelftest(failed, report)` into Rust statics; main.rs prints
  the report and exits non-zero on failures. What offscreen CANNOT simulate
  (documented, not faked): real OS/wire key delivery, IME and layout
  variations, focus-ring rendering, StackView transition animation (needs
  event-loop turns), and the process teardown of an actual `quit()` — quit
  is verified by matching only.

### Implemented (card T6 — traces beyond the decisions above)

- **Quit/selftest lifecycle arrive as Rust-emitted signals, not C++ static
  calls.** cxx 1.0 has no static C++ member-function bindings (traced:
  cxx-qt-lib's `src/core/qcoreapplication.rs` comment "These are all static,
  so we need to create bindings until CXX supports statics" + hidden
  `rust::cxxqtlib1` helper shims; its QCoreApplication/QGuiApplication
  wrappers expose NO `quit()`). So `app.quit` emission is a `#[qsignal]
  quitRequested` (Rust→QML), and main.qml's single `Connections` answers
  `onQuitRequested`/`onSelftestDone` with `Qt.quit()` — QQmlApplicationEngine
  automatically exits the app on QML `Qt.quit()`. Card T8: reuse this
  pattern, do not hunt for a cxx static.
- **Constant theme tokens are CONSTANT qproperties.** cxx-qt 0.10's
  `#[qproperty(..., READ, CONSTANT)]` (traced:
  `cxx-qt-gen-0.10.0/src/parser/property.rs` — CONSTANT may not combine with
  setter or notify, and READ must stay explicit when any flag is passed) —
  no never-emitted NOTIFY hack needed. T10 will make them dynamic when its
  preset engine lands.
- **The Rust QML singleton registration works via the standard metatype
  path**: `#[qml_singleton]` (cxx-qt-gen parser supports it,
  `parser/qobject.rs`; generator emits `QML_SINGLETON` + `QML_NAMED_ELEMENT`
  into the C++ metaobject) and cxx-qt-build 0.10 → qt-build-utils
  `register_qml_module` → Qt's qmltyperegistrar pick it up — verified live:
  `Theme.colorBackground` resolves in the selftest (QML-file singletons are
  indeed still unsupported in the generated qmldir, as noted above).
- **Key-sink layout quirk (Qt Quick)**: `Keys` can only attach to Items, so
  the sink is an `Item keyRoot { focus: true }` filling the
  ApplicationWindow, not the window itself; events reach it directly while
  the root holds focus and bubble from any focused item that does not
  accept (e.g. TextFields keep their typed `?`; arrow keys on rail buttons
  still dispatch). After a screen replace, the replaced page's focused child
  dying leaves the window without active focus → `ensurePage` calls
  `keyRoot.forceActiveFocus()` so the keyboard stays in command.
- **Selection floor bug pattern**: clamping to zero is
  `(index - 1).max(0)` — `i32::saturating_sub(1)` does NOT floor at 0 (it
  saturates at i32::MIN, so 0−1 = −1) — caught by the clamp unit test, kept
  as a regression pin.
- **Shell runtime purity**: `ShellRust::key_step/execute_action
  -> (Step, Effect)` keep ALL dispatch state (screen, palette buffer, rows,
  selection) plain and unit-tested (12 shell tests; 23 per crate total with
  registry/theme); the bridge wrapper only converts QString/QStringList,
  emits `state_changed` once per public call, and surfaces `Effect`s as
  typed signals. cxx-qt-lib's QStringList exposes no Rust-side read API
  (traced: `qstringlist.rs` — FromIterator/From/remove_duplicates only), so
  `filtered: Vec<&'static str>` mirrors the rows the invokables act on.
- **Smoke gate**: `container/run.sh smoke` = (hermes-app scoped) fmt --
  check + clippy -D warnings --all-targets + unit tests +
  `scripts/check-color-literals.sh` + offscreen selftest; the guard greps
  `#RRGGBB(BB)` (6/8 digits only — 3-digit issue refs like `#622` don't
  match) + `Qt.rgba(`/`Qt.color(` outside `src/theme.rs`.
- **T6 selftest results** (first green run, 2026-10-14): 34/34 checks in
  the offscreen replay — open/filter/commit/nav both directions through the
  real dispatch, modal `?` printing + Backspace, end-clamped selection,
  empty-list behaviour, `Shift+/` text-variant opening, Ctrl+L seq bump
  (observed via `composerFocusSeq`), unbound fall-through, and match-only
  Ctrl+Q. Offscreen still cannot simulate: real key event chain through
  widgets, IME/layout, focus-ring rendering, transition animation, real
  quit() teardown.

## Connection profiles + connect screen (card T7 — hermes-store + QML)

Traced mobile sources (read-only): `data/config/ConnectionProfile.kt`,
`data/local/AuthManager.kt`, `ui/authlogin/AuthLoginViewModel.kt`,
`ui/authlogin/AuthLoginScreen.kt`, `ui/common/StateViews.kt`, and
`app/src/main/res/values/strings.xml` (error copy).

### Secrets section — T7 storage decision (docs/ARCHITECTURE.md assumption)

- **Placement: a 0600 TOML, not the OS keyring.** `<config>/hermarchy/`
  holds `profiles.toml` (non-secret connection fields) and `secrets.toml`
  (per-profile secrets, keyed by profile id), both mode 0600 inside the 0700
  config dir (same dir as chat.db per T9's note). Mobile's
  EncryptedSharedPreferences are the Android equivalent; the desktop takes
  the "0600 file" branch of the PLAN assumption because the OS keyring would
  add a dbus/secret-service dependency for phase 1 and the container has no
  keyring service (minimal safe choice; revisit if E-packaging adds
  keyring support).
- **What counts as a secret:** the token-mode Bearer token and the gated-mode
  `hermes_session_at` cookie value (mobile `AuthManager.getProfileToken` /
  `CookieManager` persistent jar equivalence). Username/password are NOT
  persisted — mobile re-asks them on re-auth; only the derived
  token/cookie survive restarts.
- **Write discipline:** temp file + fsync + rename (atomic), re-chmod 0600 on
  every write and at open; unparsable/too-new files are refused (typed
  `StoreError::ProfileFile`/`ProfilesTooNew`), never wiped — same stance as
  the chat.db migration policy. Ids are locally generated `p-<hex>`
  (`ProfileStore::new_id`); no uuid dep.
- `auth_mode` serializes to mobile's `wsAuthParam` wire values
  ("token" | "ticket") so a saved profile drives both REST stamping
  (Bearer vs cookie) and the WS auth param the WS client needs (T5/T8).
  Desktop keeps mobile's naming: `ProfileAuthMode::Token`/`::Ticket`.

### Probe → mode detection → connect (engine semantics)

- Engine = `crates/hermes-app/src/connect.rs` (tokio sidecar; QML never
  touches the network): probe is card T4's `RestClient::probe`, modes map
  from `ProbeResult` exactly like mobile `AuthLoginViewModel`:
  gate open + SPA token → TOKEN_ONLY (`"token"`), gate open w/o token →
  ALL placeholder (`"all"` — shows token AND basic fields, connects like
  BASIC_AUTH), gate up + first provider supports password → BASIC_AUTH
  (`"basic"`), gate up + only browser providers → BROWSER (`"browser"` —
  desktop answers with "Browser sign-in is not supported in the desktop app
  yet." since the PKCE flow is not ported).
- Desktop delta (vs mobile connectTokenOnly/connectBasicAuth): BOTH modes
  must pass `GET api/sessions` before the UI enters the connected state;
  mobile validates api/sessions only in token mode. Gated login otherwise
  identical: `POST auth/password-login`, cookie captured by the shared
  client, token-mode connect overwrites secrets with
  `ProfileSecrets::from_auth(Token, …)` which clears any stale cookie
  (mobile `AuthManager.setSessionCookie(null)` parity).
- **Stale token UX:** a stored credential that 401s (dashboard restart
  regenerates loopback tokens) surfaces card T4's typed message
  "Authentication token has expired. Please log in again." with a
  "Refresh session token" affordance that calls the explicit single-shot
  `refresh_spa_token` (mobile refreshIfStale parity, no in-client retry,
  no auth loop). Gated profiles are told to sign in again instead.
- Default-credential wording (the PLAN open question): the UI does NOT
  surface "admin/hermes" anywhere — mobile's login screen doesn't either
  (grep-verified); README remains the place that documents defaults.
  Decision taken deliberately; flip if the user asks for it.

### UI mapping (ConnectScreen.qml / StateViews / bridge)

- Saved-profiles panel uses ported StateViews semantics:
  LoadingState (spinner + subtitle) while the profile store loads, ErrorState
  (message + Retry → reload) on store failures, EmptyState ("No saved
  connections") when the list is empty; EmptyState-with-action renders the
  connected view ("Switch connection" → back to form). Mobile's
  copy-to-clipboard on ErrorState is dropped (desktop delta); form errors
  show inline like mobile.
- Copy is mobile parity: "Connect to your Hermes dashboard", "Server URL",
  "Session Token", "Username", "Password", "Use existing logged-in profile:",
  "Enter as %1", "Dashboard unreachable — check IP and port", validation
  strings ("Session token is required" / "Username is required" /
  "Password is required"). Probing shows "Checking dashboard configuration…".
- Bridge pattern (T8 should reuse): engine events queue over an mpsc channel
  and a QML `Timer` calls `pumpEvents()` so ALL Qt mutations happen on the
  GUI thread (cxx-qt owning-thread rule); properties share ONE explicit
  `NOTIFY = state_changed` signal; typed `probeFinished`/`connectFinished`/
  `profilesChanged` signals carry transitions.
- Startup load (E4.7 follow-up): `ConnectEngine::new()` publishes the saved
  list itself. Nothing in QML calls `app.reload()` on a fresh launch (only the
  ErrorState Retry does), so before this fix the Connect screen stayed on
  "Loading saved connections…" forever. Regression: connect.rs
  `fresh_engine_publishes_saved_profiles_without_a_caller`.
- Known gap (follow-up): after a saved-profile connect fails with the stale
  token, the "Refresh session token" button calls `refreshSaved(selectedConnection)`,
  i.e. the currently selected profile, not the profile the user clicked. Seen in
  the GUI: clicking "Enter as 9219" (stale) then Refresh reported a failure for
  9220, the selected profile.
- cxx-qt 0.10 gotcha recorded for T8: `#[qproperty]` keeps the RUST field
  name as the QML property name unless `cxx_name = "…"` is passed
  (`busy_label` leaks into QML verbatim) and `CxxQtType::rust_mut()` returns
  a `Pin<&mut RustStruct>` (use `.get_mut()` — plain data structs are Unpin).
  `--selftest` stays hermetic: the engine detects `--selftest` in argv and
  never spawns work (no config-dir side effects in the smoke).

## WS client core (card T5 — hermes-proto/src/ws)

Port of the mobile WS stack to tokio + tokio-tungstenite 0.28. Layout:
`config.rs` (status/WsConfig), `url.rs` (ServerEndpoint port), `credentials.rs`
(`WsTransport.refreshWsTicketIfNeeded`/`requestWsTicket` port), `reconnect.rs`
(ReconnectPolicy port), `replay.rs` (DedupeGate = live half of ReplayTracker),
`channel.rs` (RpcChannel port + `WsProfileParams` allowlist), `incoming.rs`
(WsEvent classification surface), `client.rs` (WsTransport+HermesWsClient
engine). Mobile sources traced (read-only): `data/ws/WsTransport.kt`,
`HermesWsClient.kt`, `RpcChannel.kt`, `ReconnectPolicy.kt`, `ReplayTracker.kt`,
`data/remote/ServerEndpoint.kt`, `data/local/AuthManager.kt:818` (`wsUrl`),
`data/ws/JsonRpcModels.kt:135-144` (`WsTicketResponse`).

### Connect flow (traced from mobile, one line per fact)

- WS URL = base URL + path segments `api/ws` APPENDED (reverse-proxy prefix
  preserved), scheme swapped http→ws / https→wss, then a single auth query
  parameter: `token=<credential>` or `ticket=<credential>`
  (`ServerEndpoint.webSocketUrl` validates the parameter name to exactly
  `token|ticket`; `AuthManager.wsUrl()` picks it from `wsAuthParam`).
- Credential is re-acquired before EVERY handshake (per connection
  generation): gated mode POSTs `<base>/api/auth/ws-ticket` with an empty
  JSON body `{}` and decodes `{ticket, ttl_seconds?}` with a real JSON
  parser (`WsTransport.requestWsTicket`); non-gated loopback mode re-mints
  the dashboard session token (`DashboardSessionTokenRefresher.refreshAsync`)
  so auto-reconnect never sits on a stale token.
- Ticket-mint failure classification (mobile `ticketResult` → ConnectionStatus):
  HTTP 401/403 → AUTH_EXPIRED (terminal); 408/429/5xx and any transport
  exception → RECONNECTING; any other non-2xx and an unparseable/blank 2xx
  ticket → DISCONNECTED (no scheduled retry). Desktop port keeps the mapping
  in `TicketSource::mint` / `CredentialError`; the credential source is a
  trait seam (StaticTokenSource / TicketSource / CallbackSource for T4's
  refreshable token).
- Handshake failures: `connect_async` HTTP 401/403 → AUTH_EXPIRED; all other
  errors (io, non-101 handshake) → RECONNECTING (mobile `onFailure`).
- Terminal-auth detection on WS CLOSE: code 4401 or 4403, or a reason that
  contains `unauthorized` (case-insensitive) or starts with `auth:` —
  mobile `isTerminalAuthClose`. In AUTH_EXPIRED the client NEVER retries;
  only an explicit `connect()` (the app's post-re-auth entry, mobile
  `connect()` AUTH_EXPIRED branch) tears down and opens a fresh generation.
- Auto-reconnect timer calls openSocket() DIRECTLY once the backoff expires
  (mobile `scheduleReconnect` → `openSocket`, NOT `connect()`) — a reconnect
  is not an explicit connect and bypasses the `on_connect` no-op guards.
- Backoff numbers (mobile `ReconnectPolicy`): delay = random·ceiling clamped
  `[300ms, ceiling]`, ceiling starts 1 000 ms, doubles per failed connection
  (×2.0), caps at 30 000 ms, resets to initial on explicit connect and on
  every successful open.

### Desktop deltas & shape (documented, not drift)

- `NO_NETWORK` collapsed into `RECONNECTING`: no Android network monitor on
  desktop; a dead host lands in RECONNECTING under the same backoff.
- ConnectionHealth liveness probing, the `session.events.since` backfill
  orchestration and the replay-hold buffers are NOT ported here — they land
  with the chat card T8; T5 ships the seq-watermark `DedupeGate` (dup rule
  `seq <= watermark`; epoch change resets) so T8 plugs in without re-deriving.
  Blank `session_id` or missing `seq` skips the gate entirely (mobile
  `sid.isNullOrBlank() || seq == null` branch).
- Engine: ONE tokio task owns status/generation/socket/queue/reconnect
  scheduling; pending calls + watermarks + capability ids live in shared
  state so per-call timeout tasks resolve independently. Request ids stay
  monotonic across connections (mobile `RpcChannel.nextId`). Event sink is a
  `broadcast` channel (buffer 2048, mobile SharedFlow DROP_OLDEST parity):
  delta — slow subscribers get `Lagged` and resync instead of silent drops,
  and broadcast does not replay history to late subscribers.
- Outbound: sends queue while disconnected (16 MiB cap, oversized never
  queued) and drain in order on open (mobile `onOpen` drain loop); queuing
  with nothing in flight triggers a connect (mobile `if (reconnect)
  connect()`); server-request answers go through the same frame path with
  queue-if-disconnected off.
- Profile injection: `PROFILE_SCOPED_METHODS` allowlist (exact mobile set,
  `WsMethods.kt:181-228`) + `decorate_profile`; typed param structs have no
  `profile` field (T3 decision), caller-set profiles are never overwritten,
  and a profile is injected only when one is active (`WsClient::set_profile`).
- `gateway.ready` tail: on every ready push the client immediately sends
  `client.capabilities {server_requests: true}` fire-and-forget, folds the
  reply's `declines_not_shown` into a flag, feeds `replay_epoch` into the
  gate, and does NOT re-broadcast the capability reply (mobile
  `HermesWsClient.init` + `consumeCapabilityResponse`).
- Logging posture unchanged: no token/URL ever reaches a log line; WS errors
  are described class-only (`describe_ws_error`).

### Live gateway integration test (--features live-gw)

- `crates/hermes-proto/tests/live_gateway.rs` — token or ticket mode, connect
  → inline `gateway.ping` round trip → clean disconnect. Skips green when
  `LIVE_GW_URL` is unset. Run from the repo_root:
  `LIVE_GW_URL=http://<host>:<port> LIVE_GW_TOKEN=<token> \
   container/run.sh cargo test -p hermes-proto --features live-gw -- --nocapture live_gateway`
  (or `LIVE_GW_AUTH=ticket` without a token — the client mints its own).

## Omarchy theme state + adapter (card T10 — discovery before parsing)

Traced live on THIS host + upstream sources fetched 2026-10-14: the Omarchy
manual page (omarchy.org/manual/making-your-own-theme/), the repo tree +
raw files of `omacom/omarchy` (branch `quattro`, ex-`basecamp/omarchy`),
specifically `bin/omarchy-theme-color`, `bin/omarchy-theme-current`,
`bin/omarchy-theme-dir`, `themes/catppuccin/colors.toml`,
`config/omarchy/themed/alacritty.toml.tpl.sample`. Fact-per-bullet, source noted.

- **This host is NOT Omarchy** (live discovery): GNOME/XDG_DESKTOP on a
  Bazzite-class ostree image — `~/.config/omarchy`, `~/.local/state/omarchy`,
  `$OMARCHY_PATH`, waybar/hyprland configs and the `omarchy`/`omarchy-theme-*`
  binaries are ALL absent. Consequence: on THIS machine the adapter's real
  runtime path IS the neutral fallback; the "Omarchy applied" surface can only
  be exercised offscreen via state-dir fixtures (see below).
- **Current-theme state path (binaries are the canonical consumer contract).**
  `omarchy-theme-color` reads `"$HOME/.local/state/omarchy/current/theme/colors.toml"`
  and `omarchy-theme-current` reads `"$HOME/.local/state/omarchy/current/theme.name"`
  ("Unknown" when absent). Older write-ups describe a `~/.config/omarchy/current/…`
  symlink dance — not what the consumer script reads today; the state dir is
  authoritative. Shipped themes: `$OMARCHY_PATH/themes/<name>` (usually
  `/usr/share/omarchy/themes`); user themes: `~/.config/omarchy/themes/<name>`.
- **`colors.toml` is THE palette file.** The manual: it "defines the color set
  that's then used to generate configurations for the terminal
  (Foot/Alacritty/Ghostty/Kitty), btop, Chromium, Hyprland, Neovim, Helix,
  VSCode, Obsidian, and the entire Omarchy shell (top bar, menu, notifications,
  OSD, lock screen)". Schema (upstream `themes/catppuccin/colors.toml`):
  leading `mode = "dark"|"light"`, then `accent`, `selection`, `muted`,
  `background`/`dark_background`/`darker_background`/`lighter_background`,
  `foreground`/`dark_foreground`/`light_foreground`/`bright_foreground`,
  `red`/`yellow`/`orange`/`green`/`cyan`/`blue`/`magenta`/`brown` and
  `bright_red`/`bright_yellow`/`bright_green`/`bright_cyan`/`bright_blue`/
  `bright_magenta` — all as `"#RRGGBB"` strings. `light` themes set
  `mode = "light"` at the TOP (legacy alternative: an empty `light.mode` file
  beside colors.toml). Third-party templates consume the same palette via
  `{{ background }}`, `{{ foreground }}`, `{{ accent }}`, `{{ red }}`,
  `{{ color0..15 }}` placeholders (`config/omarchy/themed/*.tpl`,
  `_strip`/`_rgb` modifiers exist).
- **Upstream parse discipline (`omarchy-theme-color`)** — the desktop parser
  mirrors this rather than "real toml": line-based `key = value`, strip quotes,
  skip `#`-comments/empties (inline comments ignored for quoted values),
  keys are `alnum_-` only, values restricted to
  `[alnum#(),._+/% -]` (hex, rgb()/rgba() lists, gradient angles, decimals,
  bare words both legal); keys/values outside the charset are ANNOUNCED and
  skipped, never fatal.
- **Alias + derivation cascade (upstream resolver, faithful subset ported).**
  - Legacy short names alias both ways with canonical precedence:
    `background↔bg`, `dark_background↔dark_bg`, `darker_background↔darker_bg`,
    `lighter_background↔lighter_bg`, `foreground↔fg`,
    `dark_foreground↔dark_fg`, `light_foreground↔light_fg`,
    `bright_foreground↔bright_fg`.
  - ANSI fallbacks both ways: `color0↔background`, `color1↔red`, `color2↔green`,
    `color3↔yellow`, `color4↔blue`, `color5↔magenta`, `color6↔cyan`,
    `color7↔foreground`, `color8↔muted`, `color9↔bright_red`,
    `color10↔bright_green`, `color11↔bright_yellow`, `color12↔bright_blue`,
    `color13↔bright_magenta`, `color14↔bright_cyan`,
    `color15↔bright_foreground`; `purple↔magenta`, `bright_purple↔bright_magenta`.
  - Derivations when a key is absent: `light_foreground = color7|foreground`,
    `bright_foreground = color15|foreground`, `lighter_background =
    color0|background`, `dark_foreground = color8|foreground`,
    `muted = color8|dark_foreground`, `selection =
    selection_background|color8|color0|background`,
    `orange = yellow` (absent), `brown = mix(orange, black, 50%)`,
    `dark_background = mix(background, black, 25%)`,
    `darker_background = mix(background, black, 50%)`,
    `bright_X = mix(X, white, 20%)` for red/yellow/green/cyan/blue/magenta.
    `mix(start, end, amount)` is per-channel linear blend (percent or
    fraction). NOT ported (never consumed): `cursor`, `selection_foreground`
    (= bright_foreground).
  - **Mode resolution precedence** (upstream order): `mode` key → legacy
    `theme_type` key → a `light.mode` file in the colors.toml's directory →
    background luminance auto-detect (sum of R+G+B channel ints > 382 ⇒ light)
    → `dark`.
- **Desktop adapter mapping (decisions, before code).** Detection =
  `<state-root>/omarchy/current/theme/colors.toml` exists where state root =
  `XDG_STATE_HOME` or `$HOME/.local/state` (state root override is the test
  seam: the offscreen selftest seeds a fresh XDG_STATE_HOME with an
  upstream-schema fixture). One omarchy value per token, own semantic role,
  nothing invented: `background ← background`, `surface ← lighter_background`,
  `surface_hover ← selection`, `surface_selected ← selection` (hover/selected
  share the shell's highlight tier — matching omarchy shells where both look
  alike), `border ← muted`, `text ← foreground`, `text_dim ← muted`,
  `accent ← accent`, `scrim ← background with the preset's 0.45 veil alpha`
  (alpha is structural, applied in theme code). Mode = omarchy's resolved
  mode; light-mode themes map the same keys from their own file. **Status
  colors are NEVER taken from the omarchy scheme** (card rule: semantic only,
  never scheme): the DEFAULT preset's status set for the resolved mode stays
  in force under Omarchy — foreign-surface contrast of those status colors is
  a documented best-effort limitation (DESIGN.md: pair status colors with
  icons/labels, never color alone). Graceful fallback: missing state dir,
  missing/unparseable colors.toml, charset-skipped `background`/`foreground`,
  invalid hex — ANY failure → DEFAULT preset for the same mode,
  `themeSource = "default"`; the watcher keeps retrying on the next poll so a
  broken file heals when the user fixes or switches it.
- **Watcher design (before code).** mtime+size poll of `colors.toml` +
  `theme.name` every 2 s: a dedicated QML `Timer` calls `Theme.poll()`
  (invokable; Qt stays on the GUI thread, cxx-qt owning-thread rule). The
  `notify`/inotify crate is deliberately NOT taken: theme state only changes
  on an explicit user theme switch, poll cost is two `stat` calls.
- **Token schema + module layout (before code).** `src/theme.rs` becomes the
  `src/theme/` module: `mod.rs` = dynamic `Theme` QML singleton (properties
  flip CONSTANT → shared `NOTIFY = paletteChanged`, T6's traced cxx-qt-0.10
  constraint), the desktop `PaletteColors` equivalent (9 scheme tokens +
  mobile HermesStatusColors port: success/warning/error/info + containers/on*
  + neutral), numeric tokens unchanged, and the DEFAULT preset = Slate light/
  dark ported verbatim from mobile `presets/DefaultScheme.kt` (mapping:
  background=background, surface=surfaceContainer, hover=surfaceContainerHigh,
  selected=surfaceContainerHighest, border=outlineVariant, text=onBackground,
  text_dim=onSurfaceVariant, accent=primary, scrim=scrim@0.45). `omarchy.rs`
  = detection + parse + cascade + adapter map. All color literals still live
  ONLY in theme code; `scripts/check-color-literals.sh`'s exempt site widens
  from `src/theme.rs` to `src/theme/` (the fixture hexes the parser tests pin
  are also literals-in-theme-code).
- **Adapter subset (post-implementation note).** Only `background`,
  `foreground`, `accent`, `muted`, `selection`, `lighter_background` +
  `color0/color7` ANSI fallbacks and the `dark_foreground` chain-fill are
  resolved/derived; upstream's `mix_color` derivations (bright_* accents,
  brown, dark/darker_background shades, cursor, selection_foreground) are
  NOT ported — nothing in the token map consumes them. Non-hex but
  charset-legal values (rgb()/rgba() lists, gradient angles, bare words)
  count as ABSENT for this adapter → neutral fallback; all upstream themes
  use hex. An explicit `#RRGGBBAA` alpha is accepted but dropped (the only
  token-level translucency is the structural scrim veil). Old ANSI-only
  palettes fall back too (no `accent` key — the modern colors.toml consumer
  contract requires it).
- **cxx-qt 0.10: QML method names are case-sensitive and NOT auto-camelCased
  without an explicit `cxx_name`** (traced: cxx-qt-gen 0.10
  `naming/name.rs` — "the identifier is used for the part not specified
  explicitly"; no default auto_case). Caught LIVE: T6's `nav_to` invokable
  had no `cxx_name`, NavRail.qml calls `shell.navTo(...)` — offscreen probe
  error "Property 'navTo' … is not a function"; mouse-visible path was
  silently broken (the T6 replay only drove `handleKey`). Fixed with
  `#[cxx_name = "navTo"]` (shell.rs); future invokables: always give the
  QML-facing `cxx_name`.
- **cxx-qt-build 0.10: bridge rust files must sit in ONE directory** (panic
  "Only one directory is supported per QmlModule", QTBUG-93443): the theme
  bridge lives in `src/theme.rs` with the adapter as the sibling-dir
  submodule `src/theme/omarchy.rs` (plain Rust, no bridge).
- **T10 selftest results** (first green run, 2026-10-14): smoke exit 0 —
  50/50 replay checks: the 34 T6 shell checks + 16 new — the seeded fixture
  (upstream catppuccin schema, real `<XDG_STATE_HOME>/omarchy/current/theme`
  layout) applied AT LOAD; watcher `poll()` picked up a mid-run rewrite to
  the latte light fixture (mtimes changed → re-resolve → one
  `paletteChanged` → QML re-read); forced DEFAULT fallback applied the
  neutral slate dark; status colors stayed the DEFAULT preset's semantic set
  under the omarchy scheme; re-resolve swapped back; numeric scale
  unchanged. Unit suite: 40 in hermes-app (theme + shell + shortcuts), 202
  workspace-wide, clippy --all-targets -D warnings clean. Offscreen cannot
  simulate: a REAL running Omarchy session (this host runs GNOME — no omarchy
  state), so "applies the host palette on a desktop" remains verified only
  at the adapter/resolver level until this binary runs on an Omarchy box.

- **Q1 look tokens (card t_500e422f, 2026-10-20).** Flat shape, monospace UI font, full colors.toml tier set, light-theme contrast. Reference fixtures: docs/omarchy-owner/ (owner's colors.toml + shell.toml, commit 8cbfb65). One bullet per token:
  - `background ← background`; `surface ← lighter_background`; `surface_hover ← selection`; `surface_selected ← selection` (unchanged from T10).
  - `surface_alt ← darker_background` (fallback `dark_background`, then `background`).
  - `border ← muted` if muted reaches 3:1 contrast on `background` (WCAG 1.4.11), else `dark_foreground`. Owner light: muted #9e9e9e is ~2.6:1 on #fafafa, so border = #757575.
  - `text ← foreground`; `text_dim ← dark_foreground` (was `muted`; dark_foreground is the readable dim tier; fallback color8, then foreground).
  - `accent ← accent`; `link ← accent`; `text_on_accent ← background`.
  - `selection ← selection`, alpha = shell.toml `[controls] selection-fill-alpha` (default 0.35).
  - Not consumed in Q1: `dark_background` (only as the surface_alt fallback), `bright_foreground`, `light_foreground` (reserved for Q2 placeholder text), ANSI-named tiers.
  - Control chrome from shell.toml `[controls]` (defaults = owner's shell.toml values): `colorControlFill` ← normal-color @ normal-fill-alpha; `colorControlBorder` ← normal-border @ normal-border-alpha; `colorControlHoverFill` ← normal-color @ hover-cursor-fill-alpha; `colorControlHoverBorder` ← hover-cursor-border @ hover-cursor-border-alpha; `colorControlFocusBorder` ← focus-border @ focus-border-alpha; `colorControlSelectedFill` ← normal-color @ selected-fill-alpha; `colorControlPressedFill` ← normal-color @ pressed-fill-alpha. Hover and selected fills share the normal fill color (per-state color keys are not read in Q1).
  - `borderWidth` ← `[controls] normal-border-width` (first scalar of a list), default 1.
  - Focus rule (deviation for keyboard-first use): if the focus border color equals the hover border color and its alpha is under 0.6 (Omarchy's default: focus identical to hover at 0.25), the focus ring is the accent at full alpha, 1px. Explicit focus colors/alphas at 0.6 or above are kept.
  - `radiusSm` = `radiusMd` = 0 always (Hyprland rounding is not read). `fontFamily` = `monospace` (fontconfig alias; `fontMonoFamily` unchanged). Font size tokens are unchanged: shell.toml `[font] base-size` is NOT applied in Q1 (card rule "keep existing font size tokens"; open question for the owner).
  - Not parsed in Q1 (deferred): `[spacing]`, `[menu]`, `[popups]`, `[tooltip]`, `[launcher]`, `[notifications]`, `[polkit]`, `[lock]`, `[image-picker]`. shell.toml is watched by the same mtime/size poll as colors.toml.
  - Missing or unparseable shell.toml = flat defaults. Missing or unusable colors.toml = DEFAULT preset (unchanged rule).

## Chat streaming UI + persistence (card T8 — decisions before code)

Traced mobile sources (read-only): `ui/chat/ChatWsEventReducer.kt`
(message/tool lifecycle, sealed-orphan strip #842, sentinel/system notices),
`ChatStreamingController.kt` + `StreamingBuffer.kt` (33 ms throttled buffers),
`ChatViewModel.kt` (sendMessage #969 park + 10 s create timeout, dispatch —
GUIDE→`session.steer` / CORRECT→`session.redirect` / INTERRUPT,
0.5 s duplicate-suppression 3440-3443), `ChatPersistenceRepository.kt`
(persist-before-send + local-anchor restore), `GatewayNotice.kt` (interrupt
sentinels → SYSTEM rows), `data/ws/ReplayTracker.kt` (watermarks + replay
hold + resync), `data/ws/EventParser.kt` (`message.complete` = payload text
+ `reasoning` + `completion_id` minted client-side when missing 129-138;
`session.title` payload carries the STORED id + title; `error` event =
payload `message`/`error`) and the contract fixture
(`SessionResumeResult` carries `messages[]` TranscriptMessage rows with
`row_id` when `omit_messages` is unset; `PromptSubmitResult` carries
`user_row_id`).

### Desktop architecture (bridge + adapter, before code)

- Split mirrored on T7: Qt-free engine `crates/hermes-app/src/chat.rs` +
  the `Chat` QObject bridge in `crates/hermes-app/src/chat_bridge.rs`
  (main.rs mods + build.rs). The engine owns its own tokio runtime, the
  `WsClient`, both store handles (`Store` chat.db, `ProfileStore`) and a
  credential `CallbackSource`; results queue as `ChatEvent`s over an mpsc,
  pumped by the main.qml Timer into Qt properties (GUI-thread-only).
- **Transcript model = parallel QStringList properties** (`rowIds`,
  `rowKinds`, `rowTexts`, `rowStatuses`) rendered by a Repeater — NOT a
  QAbstractListModel: grep-traced, cxx-qt(-lib) 0.10 has no
  QAbstractListModel/QObjectListModel surface (only incidental
  beginInsertRows mentions inside cxx-qt-gen signal templates). Same
  append-only shared-state pattern as T6/T7. Roles are the card's four:
  `user`, `agent`, `tool`, `system` (mobile MessageRole subset; assistant =
  agent; SYSTEM = interrupt sentinels + gateway notices — kept despite the
  three-role shorthand in the card text).
- Streaming = ONE live agent row per turn (mobile `streamingMessage`
  semantics): message.start creates it, `message.token`/`message.delta`
  append, `tool.start` seals the partial text as its own agent row (#771
  ported: reasoning survives across tools; sealed ids tracked), a new stream
  row opens after, `message.complete` finalizes (payload text minus the
  sealed-orphan prefix — #842 strip ported — payload `reasoning` as the
  authoritative fill with #842's exact-echo skip), `message.done` finalizes a
  remainder row. Mobile's per-buffer trailing timers are replaced by the pump
  batch (one stateChanged per pump; coalescing happens at the frame level —
  documented delta). Reasoning is persisted but NOT rendered in the T8 MVP
  (recorded delta).
- **Minimal markdown (decision)**: the ENGINE renders agent text to
  RichText-safe HTML (escape, **bold**→`<b>`, inline `code`→`<code>`,
  ``` ``` blocks ```→`<pre>`, newlines→`<br>`). Code blocks are not
  monospaced yet — Qt rich text keeps the item font for `<pre>` and there is
  no font-family theme token; a `fontMono` token is T10 font-token territory
  (`src/theme.rs` is T10's active card — theme is deliberately untouched in
  T8). Tool rows render `tool_name + status` (raw payload JSON is stored,
  not rendered).
- **Markdown renderer (Q4, supersedes the minimal subset above)**: the Rust
  `crates/hermes-app/src/markdown.rs` renders agent text with pulldown-cmark
  0.13 (tables, strikethrough, task lists; autolinks are core CommonMark).
  Output is RichText only: p, br, b (strong), i (em), s, code, pre, h1–h4
  (`font-size` in em: 1.3/1.2/1.1/1em, h5–h6 fold to h4), ul/ol(start)/li,
  blockquote, a, table/tr/th/td (`border`, `align` only), hr. Raw HTML is
  ESCAPED and shown as text. Links: only http/https/mailto/file destinations
  become `<a href>`; anything else (javascript:, vbscript:, relative) is text.
  Fenced code: the info string's first word is a small caption `<p>` above the
  `<pre>`. Unfinished streams render what is there (an unclosed fence runs to
  the end). Task markers render as ☑/☐. Images render their alt text.
- **Code-block list (Q4)**: `ChatRust.rowCodeBlocks` (QStringList, parallel to
  `rowIds`): each entry is a JSON array of the plain text of that row's code
  blocks, in order, e.g. `["let x = 1;","two\n\nlines"]`, `[]` for rows with
  none. The next card reads `JSON.parse(chat.rowCodeBlocks[i])` for "copy code".
- **Font (Q4 prerequisite)**: `main.rs` sets the application default font to
  `theme::FONT_FAMILY` (QGuiApplication::set_application_font) before the
  engine loads, so plain `Text` items (transcript, nav rail, tabs) use the theme
  monospace family, not only Qt Quick Controls that read `font.family`.
- **Known gap (Q4 → Q5)**: rendered `<a>` links use Qt's default link color,
  which is low-contrast on the dark theme. The renderer cannot read theme
  tokens (it runs in the Qt-free engine, and rows render once on arrival, so a
  baked color would go stale on an Omarchy theme switch). Q5 (transcript view,
  links) owns the fix on the QML side.
- Message ids: local rows mint `m-<hex>` (no uuid dep; ProfileStore::new_id
  pattern: time+counter hex).

### Session identity + canonical history (desktop deltas, deliberate)

- Transcript session key = `session.create.result.stored_session_id`
  (restart-surviving); runtime ids map through the active binding. Events
  whose envelope session_id is non-blank and ≠ the active runtime id are
  dropped (mobile isCurrentSession parity). The sessions registry is the
  picker/sidebar data.
- Canonical rows (resume-result TranscriptMessage) persist as
  `id = rest-<storedId>-<row_id>`, `rest_id = None` (mobile
  replaceCanonicalHistory parity: the canonical id IS the row id) — the
  desktop prefixes with the STORED id, not the runtime-scoped gateway id,
  because the store is keyed by stored sessions. On full-history resync the
  engine re-keys the live user row onto the canonical id
  (`prompt.submit.user_row_id` binding) and drops live agent/tool rows whose
  (role, content) / `tool_call_id` exactly match a canonical row — MVP-subset
  merge; the full mobile ChatTranscriptMerge is deliberately not ported.
- `session.reclaimed`: keep the stored binding, mark the runtime stale; the
  next prompt (or explicit resume) re-resumes to a fresh runtime id first.
- Server→client requests (approval/clarify/…) are NOT answerable in the T8
  MVP UI: they surface once per id as a transcript system notice ("pending
  approval request — answer it in the dashboard/web UI"); no auto-accept or
  auto-decline (auto-answering would fake tool consent). Recorded MVP limit.

### Turn mechanics (ports)

- Shift+Enter in the composer sends; plain Enter inserts a newline (owner
  rule, t_c127a985; native TextArea default, the composer does not forward
  plain Enter). While streaming, Shift+Enter steers (`session.steer`, result must
  be `queued|steered`, mobile 1936-1937) and the steered text appends as a
  normal persisted user row; INTERRUPT is a dedicated composer-bar action.
  `session.redirect` (CORRECT) is NOT wired in T8 (the card names interrupt +
  steer; recorded delta). No attachment paths in MVP.
- User rows are appended + PERSISTED (provenance LOCAL_PENDING) before the
  WS send lands (mobile persist-then-send parity).
- First prompt with no session: `session.create {source:"desktop"}`; a
  10 s generation-guarded timeout clears the in-flight create; a composed
  prompt parks (#969) and dispatches when create resolves. 0.5 s
  identical-submission suppression ported.
- Interrupt: `session.interrupt` seals the streaming row immediately (partial
  content persisted); the turn-level sentinel completion then renders as a
  SYSTEM notice (rep exact string + `^Operation interrupted[.:…]?` regex
  port). Mobile's failed-reply projection (`inflight` retained-error rows) is
  NOT ported: engine-call failures surface in the bridge error property.
- `status.update`: kind `compacting|compressing` → live status label;
  `compacted|goal|loop|warn|fallback` → SYSTEM notice (persisted,
  duplicate-suppressed within the turn); others ignored. `error` event →
  error surface (not a transcript row). session.usage, todo.updated,
  background.complete, notification.*, tool.progress, tool.generating →
  ignored (recorded MVP subset).

### Backfill / replay (the T8 half of the T5 handoff)

- ReplayTracker-class port for the single active session: in-memory seq
  watermark + replay epoch (gateway.ready's `replay_epoch`), triggered when
  the status watch flips to Connected while a watermark exists; live events
  for the replaying session are HELD during the fetch and applied after it,
  seq-checked past the watermark (mobile hold-buffer semantics).
- `session.events.since { runtime id, last_seen: watermark }` events apply
  through the SAME reducer (idempotent: rows key on event-borne identities —
  completion_id for agent rows, tool_call_id for tools, bound rest ids for
  user rows). truncated/epoch-change/failure → resync = re-resume +
  canonical merge (desktop: the resume result IS the full-history refetch —
  no REST transcript endpoint is ported).
- Watermarks are process-lifetime only (mobile parity — ReplayTracker state
  dies with the app): after a RESTART there is NO events.since full refetch;
  history restores from the store + resume-result canonical merge. Replay
  therefore covers reconnects/switches within one app lifetime only.
- Store writes run through the T9 store handles on spawn_blocking jobs
  (persisted on seal/complete/tool-status/notice; never mid-token — partial
  streaming text is lost on a mid-turn restart, mobile parity).

### Smoke + live verification

- `--chatsmoke` argv: fixture gateway INSIDE the engine (canned event
  sequence, no sockets, no stores — in-memory only) + a `ChatSmoke.qml`
  driver asserting bridge state like T6's Selftest.qml; `container/run.sh
  smoke` gains the chatsmoke leg after the T6 selftest. Persistence is
  covered by engine tests against temp dbs (restart round trip), not the
  offscreen smoke.
- Live E2E (acceptance): feature-gated `crates/hermes-app/tests/live_chat_gw.rs`
  (`--features live-e2e`, env `LIVE_GW_URL`, T5's live_gateway.rs pattern)
  drives the ENGINE against the real local dashboard: activate → turn
  streamed → persisted rows readable from a reopened store; steer + interrupt
  asserted. Engine-level E2E; the QML rendering is fixture-covered by the
  smoke.
- New chat actions get NO shortcut registry entries (T6's palette pins
  hold); sessions picker + interrupt + new-session are Tab-navigable page
  controls (Tab traversal is a QML presentation concern per T6).

## Chat streaming UI + persistence (card T8 — run 18 implementation facts)

- `--chatsmoke` leg is green: `container/run.sh chatsmoke` (17/17 checks; also
  inside `smoke` after the selftest). Report format: `ok/FAIL <name>` lines +
  `<n> chat smoke checks, <m> failed` line; verdict rides the
  `CHATSMOKE_DONE/FAILED/REPORT` statics consumed by main.rs (selftest
  precedent). ChatSmoke.qml is loaded as the ROOT (no shell/App); its
  Component.onCompleted asserts AFTER the first pumped fixture snapshot (a
  pre-pump assert reads stale properties).
- Stream-pointer correction (run 18, matches notes' wording): `tool.start`
  REOPENS a fresh empty stream row immediately after sealing the partial
  (#771) — the turn stays `turning` across tool runs (mobile
  streamingMessage per-turn semantics); without it `turning` flickers false
  mid-turn and Enter would submit instead of steer.
- Reducer deltas of run 16 fixed in run 18: `fixture_tx` events were never
  consumed (in-memory fixture flow dead — now a forwarder feeds the same
  inbox as `Inbox::Fixture`); `can_submit`/`op_send` gated on
  `profile.is_some()` which is never true in fixture mode; 0.5 s
  identical-submission suppression (#3440) added at `op_send` before the
  user row (steer path included).
- qrc URL gotcha (cost a silent 45 min): qml_files keep their repo-relative
  `qml/` path segment under the module URI — the load URL is
  `qrc:/qt/qml/<uri>/qml/<file>`; a WRONG path is SILENT (no root object,
  no diagnostics) — the `QML_READY`/watchdogs are the only alarms. Also:
  cargo does NOT rerun build.rs on qml-file edits unless touched (the podman
  "stale binary" trap — always `touch build.rs` after qml edits during
  smoke bisects).
- Engine tests run as PLAIN `#[test]` (NOT `#[tokio::test]`): the engine
  owns its internal tokio Runtime and dropping it INSIDE a test runtime
  context panics ("cannot drop a runtime in a context where blocking is not
  allowed"). Persistence seam: `EngineConfig.fixture_persist` keeps the
  OPEN temp store in fixture mode; override dirs must PRE-EXIST
  (`Store::open` does not create parents — only the default flow does).
- Store identity correction (run 18, new test messages_rekey.rs): desktop
  confirmed identity = the `rest-` id prefix (canonical rows keep
  `rest_id = NULL` by replaceCanonicalHistory parity), so
  `rekey_message`/`delete_unconfirmed_message`-adjacent writes must NOT
  treat `rest_id IS NULL` alone as unconfirmed — `rekey_message` now adds
  `AND id NOT LIKE 'rest-%'` (canonical rows never re-key).
- Live E2E (acceptance left to the operator, T5 precedent): the engine-level
  test lives in `src/chat_engine.rs` tests as
  `live_e2e_turn_streams_steer_interrupt_persists` behind
  `--features live-e2e` + env `LIVE_GW_URL` (integration tests/ cannot import
  this bin crate — recorded deviation from the notes' `tests/live_chat_gw.rs`
  name). It skips green without the env. The host dashboard on :9119 is
  GATED (`auth_required: true`, cookie login) — the live run needs an
  operator session; T11's runbook executes it via the connect screen.

## MVP integration pass (card T11 — live dashboard facts, 2026-10-14)

Traced live against a dedicated loopback dashboard (`hermes dashboard
--isolated --port 9219 --host 127.0.0.1`, gate down → token mode) with wire
ground truth from a raw WS probe; gateway sources in the host hermes install
traced where cited. Mobile sources cited read-only.

- **A fresh activation must explicitly connect.** `WsClient::spawn_boxed`
  starts the client DISCONNECTED (mobile `connect()` parity, T5); the chat
  engine's `wire_profile` only spawned it — a fresh connect-flow activation
  therefore never opened a socket and `can_submit` stayed false. Caught by
  the live-e2e leg (the T7 roundtrip tests never hit this path; the T7
  connect screen wires no WS of its own). Fix: `wire_profile` issues
  `ws.connect()` right after spawning (`crates/hermes-app/src/chat_engine.rs`).
- **User-interrupt close shape differs from the fixture sentinel.** Probe:
  `session.interrupt` ↔ `{"status":"interrupted"}`; the turn then
  finalizes with `message.complete` carrying `payload.status =
  "interrupted"` and the PARTIAL streamed text as `text`. There is NO
  "Operation interrupted…" text on the user-interrupt close — run_turn.py
  explicitly discards that first response ("Operation interrupted." is
  noise, `gateway/run_turn.py:3845`). The "Operation interrupted…" /
  `interrupt_text` sentinel texts the T8 fixture pins arrive only when the
  turn runner aborts out of a retry/backoff wait
  (`agent/turn_api_error.py:160` et al.). The desktop finalize path handles
  the real close (partial rendered + persisted; `turning` drops);
  mobile parity kept (mobile parses neither `status` nor pushes a notice
  for the user interrupt — traced `WsEvent.kt:54-73` / `EventParser.kt`).
- **Live e2e env contract**: `LIVE_GW_URL` reachable from the container
  requires the `hostnet` runner variant (`--network host`) for
  **loopback-bound** dashboards; `LIVE_GW_AUTH=spa` re-mints the session
  token from the SPA per generation (the production credential path) so no
  static token is needed — a `hermes-proto/tests/live_gateway.rs` mode
  added in T11; the hermes-app live-e2e always mints this way.
- **Isolated dashboards on a loopback bind keep the gate down**
  (`auth_required: false`): still true after the June 2026 hardening, which
  only forces a provider on non-loopback binds. A dedicated `--isolated
  --port …` instance coexists with the operator's machine-level server and
  is the integration-test shape (`container/run.sh hostnet …`).

## Ops RPC subset (E1.1 — typed RpcMethod values, 2026-10-14)

Traced mobile sources (read-only): `data/ws/WsMethods.kt`,
`data/ws/contract/{RpcMethod,SessionMisc,ProcessKillParams,ProcessStop}.kt`,
`data/model/{ProcessInfo,SessionListResponse}.kt`,
`ui/chat/ChatViewModel.kt` and the vendored fixture
(`crates/hermes-proto/tests/fixtures/openrpc.json`, gateway 1.3.2 —
`SessionListParams/Result/Row`, `SessionHistoryParams/Result`,
`SessionStatusParams/Result`, `ProcessListParams/Result`, `ProcessEntry`,
`ProcessKillParams/Result/Status`, `ProcessStopParams/Result`).

- Six typed descriptors added to `crates/hermes-proto/src/methods.rs`
  (`SESSION_LIST`, `SESSION_HISTORY`, `SESSION_STATUS`, `PROCESS_LIST`,
  `PROCESS_KILL`, `PROCESS_STOP`) with param/result structs in
  `src/params.rs`, following the T3 conventions (snake_case serde, optional
  members `Option` omitted when None, results tolerant readers).
- `session.list` params: `title?`, `limit?`, `include_hidden?` — all
  optional on the contract; mobile-scoped truth: `SESSION_LIST` is in
  mobile's `PROFILE_SCOPED_METHODS` allowlist (`WsMethods.kt:186`) → the
  typed struct carries NO `profile` field and the WS layer injects it.
  The allowlist entry itself already shipped with T3
  (`crates/hermes-proto/src/ws/channel.rs`); E1.1 pins it with a drift test
  instead of duplicating it.
- Mobile's `session.list` call shape is the empty `data object
  SessionListParams` (`SessionMisc.kt`; senders `ChatViewModel
  .coalescedSilentLoadSessions`/`loadSessions`) with a PASSTHROUGH result
  (`RpcMethod.kt:87-92`: `RpcMethod<SessionListParams, JsonElement>`).
  Desktop delta: contract-typed optional title/limit/include_hidden params
  (E1.2 paging/search) and a typed `SessionListResult {sessions:[SessionListRow]}`.
- `SessionListRow` is the gateway's `_session_row_summary` projection:
  only `id` required; `resolved_id` rides only on a title lookup that
  followed a compression lineage to its tip; title/preview/started_at/
  message_count/source have gateway defaults; `live_message_count` and
  `_lineage_root_id` optional. NOT the REST `SessionInfo` — mobile's
  REST row (`SessionListResponse.kt`) carries pinned/hidden/archived/
  last_active/model/cwd/… that the WS contract does not have
  (`additionalProperties: false` — sending them would be rejected). E1.2
  must map its row subset from these WS keys.
- `session.history` / `session.status` params require `session_id`
  (fixture `SessionIdParams` shape, same struct serves both). `session.status`
  IS profile-scoped on mobile (`WsMethods.kt:197` — already in the T3
  allowlist). `session.history` is a bare name constant on mobile
  (`WsMethods.kt:9`) with NO caller and NO typed class — its shapes come
  from the fixture alone: result `{count, messages: [TranscriptMessage]}`
  (both required; messages intentionally stay raw `Value` rows so the chat
  side's `build_canonical_rows` consumes them unchanged, T8 shape).
- `process.list` params require `session_id`; `process.kill` requires
  `session_id` + `process_id` (mobile `ProcessKillParams.kt`,
  field-for-field); `process.stop` carries `session_id` OPTIONAL — mobile
  sends the params-object `{}` (`ProcessStop.kt`: "the backend call is
  global") and reads `killed ?: 0` (`ChatViewModel.kt:5011-5029`: the `/stop`
  path = `session.interrupt` + `process.stop`). Desktop typed params carry
  the optional `session_id: Option<String>` so both the global and the
  session-scoped stops are legal; omitting it serializes `{}`.
- `process.*` and `session.history` are NOT profile-scoped: they are absent
  from mobile's allowlist (`WsMethods.kt:181-228`) and carry `session_id`
  explicitly — the drift test
  (`tests/contract_drift.rs::ops_profile_scope_matches_the_mobile_allowlist`)
  pins the scope table so the WS-layer allowlist cannot silently grow them.
- `ProcessEntry` ground truth = mobile `data/model/ProcessInfo.kt`
  field-for-field: `session_id` is the STABLE PROCESS id — the value
  `process.kill.process_id` carries (ProcessInfo doc: "Stable process id
  used by process.kill as process_id"), not the owning session; command =
  first 200 chars of the command line (mobile `title` derives its first
  line, fallback "background process"); cwd; pid (null for detached /
  not-yet-spawned); started_at = ISO-8601 local string; uptime_seconds;
  status = `"running"|"exited"` (mobile `isRunning` = `status != "exited"`);
  output_preview (200) / output_tail (4000); exit_code only when exited;
  session_scoped = the "possibly-forgotten" shared-session cue. The contract
  requires ONLY `session_id`; extra keys are legal (`additionalProperties:
  true`) — `owner_task_id`/`watch_patterns`/`watch_hit`/
  `notify_on_complete`/`exited_at`/`completion_reason`/`detached` ride the
  wire unmodelled (extend the struct if a later card consumes them).
- Tolerant-reader deltas recorded: `ProcessListResult` has NO required
  fields — absent `processes` decodes to None and callers treat it as an
  empty list, never an error (E1.3 rule, pre-recorded here).
  `ProcessKillResult` carries status
  (`killed|already_exited|not_found|error`), output, exit_code and error
  only; its `session_id`/`command`/`completion_reason`/`termination_source`
  extras are dropped (nothing reads them yet).
- Drift coverage for the subset (`tests/contract_drift.rs`): the six stay
  in the contract (`contract_still_exposes_the_ops_subset`); the declared
  `(key, required)` tables must EXACTLY equal the fixture's params
  properties minus the wire-only `profile` key
  (`ops_param_tables_match_the_fixture_exactly`); profile-scope staleness
  pinned both ways (above); the existing generic gates (presence, params
  $ref + strict schemas, unknown/missing/required-marks, wire-key match
  against all-fields samples) cover the six via `typed_methods()` /
  `sample_params()` with no fixture change.

## Sessions screen (E1.2 — decisions before code, 2026-10-14)

Traced mobile sources (read-only): `ui/sessions/{SessionsScreen.kt,
SessionsViewModel.kt, SessionsPaging.kt, SessionSearchFormatting.kt,
SessionAge.kt, SessionLiveStatusReducer.kt, SessionProject.kt,
AutomationSessionGroup.kt}`, `ui/sessions/components/{SessionCard.kt,
SessionAgeLabels.kt, SessionsStatsRow.kt}`, `data/local/SessionListCacheStore.kt`,
`data/ws/SessionLiveStatusSource.kt`, `data/ws/ChangeEvents.kt`, and the
gateway's own `tui_gateway/methods_session.py` + `tui_gateway/server.py`
(wire ground truth). One bullet per fact.

- **List source is the WS `session.list` on desktop** (E1.1 typed
  `SESSION_LIST`); mobile lists via REST `GET api/sessions` with
  `limit/offset/order="recent"/source/excludeSources/archived`
  (`SessionsViewModel.loadSessions`, limit 50 = `PAGE_SIZE`, "Matches the
  desktop sidebar's SIDEBAR_SESSIONS_PAGE_SIZE (50); the backend caps limit
  at 100"). Gateway WS call shape (`methods_session.py` `session.list`):
  NO offset key on the contract, default limit 200, rows are
  `_session_row_summary` of stored sessions most-recent-first (deny-list:
  `tool` sub-agents + `kanban` dispatcher rows; per-source filtering +
  tip-merge over-fetch `max(limit*2, 200)` then truncate; NO
  `live_message_count` in the bulk listing — per-session scan).
  Recorded DELTA: mobile's REST offset paging is not portable; the
  SessionsPaging-style `has_more` derives from the page cap instead.
- **SessionsPaging port** (`SessionsPaging.kt`): `has_more` = a received
  page filled the requested limit (the list is recent-first and capped, so
  a fuller window may exist); desktop `load-more` grows the window
  (50 → 200, the gateway's default ceiling) and REPLACES the rows — the
  pure math is unit-tested in the engine.
- **Search is a client-side filter on desktop.** Mobile: server-backed FTS5
  (`ApiClient.searchSessions`), 300 ms debounce (`SEARCH_DEBOUNCE_MS`),
  20-per-page offset paging, legacy-backend dedupe by `session_id`
  (`SessionsViewModel.setSearchQuery` / `requestSearchPage`); search mode =
  `searchQuery.isNotBlank()` (`SessionsUiState.isSearchMode`). Desktop: every
  whitespace token of the query must match title OR preview (case-
  insensitive substring); rows keep gateway order; instant, no debounce.
  Delta recorded: the FTS endpoint and its paging are not ported (the WS
  contract's only server filter is the exact-title lookup).
- **Desktop drops (recorded, not silent)** — mobile UI elements beyond the
  card's row subset: Conversations/Automations section tabs
  (`HistorySection`), source filter chips, project chips + group-by-project
  (needs `cwd`/`git_repo_root`/ProjectInfo — absent from the WS row,
  `additionalProperties: false`; `SessionProject.kt` not portable), pinned
  section, bulk selection + delete, rename/archive/pin/delete per-row menus,
  empty-session cleanup badge/dialog (#787), prune dialog (#785/#786 class),
  stats row (`SessionsStatsRow`), skeleton shimmer (`SkeletonListState` →
  desktop uses the T7 LoadingState), toast copy, and the REST cache store
  (`SessionListCacheStore.kt` is a SharedPreferences page cache — the
  desktop's offline fallback is the T9 `sessions` registry table instead;
  gateway list remains authoritative).
- **Display-title fallback port** (`SessionsScreen.displayTitle` chain,
  REST-only links dropped): `title` if non-blank → else `preview` capped at
  80 chars → "Untitled" (`history_untitled` copy). Preview renders
  whitespace-flattened, never when it equals the title (mobile SessionCard
  `WhitespaceRun` rule).
- **Live status = snapshot-only on desktop.** Mobile arms: a WS-event
  reducer + snapshot polls on ONE shared connection (`SessionLiveStatusReduce
  r.kt`, keyed by STORED id with a runtime→stored map). Desktop delta: the
  gateway routes session-scoped event frames to the OWNING session's
  transport (`server.py write_json` — event frames with a session_id go to
  that session's transport; only session-less global broadcasts fan to every
  `register_live_transport` peer) — the sessions engine's own second
  connection receives global events (`sessions.changed` etc.) but NOT other
  sessions' turn events, so the event arm cannot port; the reducer port is
  the `apply_snapshot` arm: decode `session.active_list`, rows whose
  `status` is `working` → WORKING and `waiting` → WAITING (idle/starting/
  unknown → no chip), keyed by `session_key` = stored id
  (`SessionLiveStatusSource.kt` decoder), replacing the map wholesale like
  mobile `applySnapshot`.
- **Live-status polling cadence (mobile parity)**: backstop poll every
  30 000 ms while connected (`LIVE_STATUS_POLL_INTERVAL_MS`,
  `SessionsViewModel.kt:336` — desktop: connected-only, no visibility gate;
  no Android lifecycle on desktop), an immediate snapshot on CONNECTED
  (connected→clear/rehydrate parity of the tracking loops), and on every
  `sessions.changed` push (mobile `ChangeEventHub` filter
  `ChangeEvents.SESSIONS = "sessions.changed"`; snapshot + silent list
  refresh — no spinner, no filter reset, issue #784 trace).
- **Age rendering** (`SessionAge.kt` + `SessionAgeLabels.kt`): buckets
  <60 s "now", <60 min `%dm`, <24 h `%dh`, <7 d `%dd`, else calendar date
  (same-year `MMMd`, else full year). Mobile source = `last_active` > 0
  else `started_at` (`SessionInfo.activityEpochSeconds`) — `last_active` is
  REST-only, so the WS row ports with `started_at` alone (recorded).
  Re-renders on a 60 s tick (`AGE_TICK_MS = 60_000`, `SessionsScreen.kt:140`);
  desktop ticks through a pure engine op so the engine stays the single
  truth.
- **Source label map** (`SessionCard.kt sourceLabel`): null/"→ Unknown;
  telegram/tg→Telegram; web/dashboard/webui→Web; api/rest/api_server→API;
  cli/terminal→CLI; tui→TUI; desktop→Desktop; acp→ACP; cron→Cron;
  bot_room→Bot room; else title-cased with spaces. Mobile shows an icon;
  desktop renders the label text (icon set not ported).
- **Open → chat handoff: QML calls the Chat bridge's EXISTING resume
  invokable** (`Chat.openSession`, chat_bridge.rs) — mobile's
  `NavigationController.openChatSession(session.id)` reuses one wire; the
  desktop does NOT mint a second sessions-side resume path. The row id the
  WS list carries is the stored session id (the chat resume key).
- **Screen-table growth (SCREENS 2→3)**: `sessions` sits between chat and
  connect (`Ctrl+1/2/3`); the search-focus combo (mobile-parity affordance)
  is the `sessions.focus_search` registry entry, `Ctrl+F`,
  `Screen("sessions")`-scoped, following `chat.focus_composer` (composer/
  search focus seq + signal pattern from T6/T8).
- **Fixtures**: `--sessionsmoke` mirrors T8's ChatSmoke discipline — a
  canned in-memory fixture (rows + `sessions.changed` push + active-list
  snapshot) inside the engine; SessionSmoke.qml drives search/open through
  bridge invokables and asserts parallel-array bridge state; the store stays
  None (hermetic — sockets off, config-dir untouched).

## Processes panel (E1.3 — chat-attached port, decisions before code, 2026-10-14)

Traced mobile sources (read-only): `data/model/ProcessInfo.kt`,
`ui/chat/ChatProcessesDelegate.kt`, `data/ws/contract/ProcessStop.kt`,
`ui/chat/components/SubagentInspectionSheet.kt` (`ProcessInspectionCard` +
`formatProcessUptime`), `ui/chat/SlashCommandDispatcher.kt` (`/stop` →
`SlashResult.Stop`), `ui/chat/ChatViewModel.kt`
(`stopSessionAndProcesses` 4999-5034, `killBackgroundProcess`/
`refreshBackgroundProcesses` 5119-5126), `ui/chat/ChatScreen.kt`
(`BACKGROUND_PROCESS_POLL_MS` + sheet entry) and
`ui/chat/components/TaskProgressChip.kt` (the mobile open affordance).
One bullet per fact.

- **Model ground truth is mobile `ProcessInfo.kt` field-for-field**
  (carried verbatim by E1.1's `ProcessEntry`): a row's `session_id` is the
  STABLE PROCESS id — the value `process.kill.process_id` carries (doc:
  "Stable process id used by process.kill as process_id"), NOT the owning
  session; `process.list` is addressed to the OWNING session.
- **Title derivation** (mobile `ProcessInfo.title`): the command's FIRST
  line, trimmed, fallback `"background process"` when the command is absent
  or blank; the wire `command` itself = first 200 chars of the command line.
- **Mobile keeps only RUNNING rows** (`ChatProcessesDelegate.refresh`:
  `filter { it.isRunning }`, `isRunning` = `status != "exited"` — finished
  entries drop out on the next snapshot). **Desktop delta (card Display
  spec)**: the E1.3 panel keeps exited rows — status plus the
  `exit_code` — and adds the expanded `output_tail` view (last 4000
  chars). Mobile's UI never renders `output_tail` (model-only field) or the
  `session_scoped` cue; the panel renders the "possibly-forgotten" cue
  (ProcessInfo doc: "a possibly-forgotten long-lived process") per the card
  ("if the desktop panel can carry it" — QML can).
- **Subtitle + uptime** (mobile `ProcessInspectionCard.subtitle` /
  `formatProcessUptime`): `"pid <n>` · `<uptime>` · `<cwd>` joined with
  `" · "`, only the parts the gateway reported; uptime text — `Ns` under a
  minute, `Nm Ms` under an hour, `Nh Mm` past. Desktop appends
  `" · exit <code>"` on exited rows (unreachable on mobile: exited rows are
  filtered out).
- **Suppress + fail-soft** (`ChatProcessesDelegate` companion): list + kill
  are sent with `suppressErrorEvent = true`; failures keep the last list
  (refresh catch logs and keeps; kill catch logs and ALWAYS re-syncs via
  the finally-refresh). Desktop mirrors this with the T5 client's
  `call_with_options(..., suppress_error_event = true)`: a failed
  list/kill/stop keeps the last panel state — there is NO error surface for
  process ops (mobile parity; log-only on mobile).
- **Kill flow** (delegate `kill`): one in-flight kill at a time
  (`killingProcessId != null` guard) with an in-row spinner, completion →
  `refresh(sessionId)` — the "kill → ack → re-sync" ordering. **Desktop
  delta**: the serial chat engine cannot pump a mid-op marker (the pump
  only sees post-op snapshots — T8 pump precedent), so there is no killing
  spinner; the single-kill guarantee falls out of the serial op handling
  and the kill→refresh ordering is kept as the op's tail.
- **The gateway has NO push event for process start/exit** (delegate doc),
  so mobile polls every `BACKGROUND_PROCESS_POLL_MS` = 5 s while the chat
  screen is visible. **Locked desktop decision**: no cadence — explicit
  triggers only (panel open, `storedId` change, kill/stop-completion
  refresh, `background.complete`); a panel open across a session switch
  with none of those may show a stale list until the next trigger
  (recorded; mobile's visible-screen poll is intentionally not ported).
- **`/stop` = interrupt + `process.stop` `{}`** (mobile
  `ChatViewModel.stopSessionAndProcesses`): the interrupt goes through the
  same composer-Stop path, then `process.stop` with the PARAMS OBJECT `{}`
  (`ProcessStop.kt`: "the backend call is global" — no `session_id`), the
  result read as `killed ?: 0`, landing as a system message with the exact
  copy `"Stopped N background processes."` (N=0 →
  `"No background processes to stop."`, failure →
  `"Could not stop background processes: <error>"`). **Desktop deltas**: no
  slash dispatcher exists (T8 has none) — the panel's Stop-all button IS
  the `/stop` affordance and carries the full semantics; the outcome
  notice PERSISTS (the desktop reducer's notice rows always persist;
  mobile's `addSystemMessage` defaults to the non-persisted, transient
  path).
- **`background.complete`** (mobile `WsEvent.kt:448-456` — "scheduled/
  background job finished", #527, surfaced as a snackbar): the desktop
  re-classifies it in `parse_gateway_event` (it was in the recorded MVP
  "ignored" subset) as the event-driven re-list trigger — no transcript
  row, no snackbar (mobile's snackbar is not ported, recorded here); the
  seq watermark advances like every classified event.
- **Timeouts**: list/kill ride the 30 s fast-RPC timeout (the
  `prompt.submit` shape); `process.stop` rides 120 s — mobile parity
  (`HermesWsClient.REQUEST_TIMEOUT_MS`, the `call()` default), it may stop
  many processes server-side.
- **Panel shape**: mobile = the progress chip opens
  `SubagentInspectionSheet` (header "Background processes", row cards with
  kill `ToolButton`s, kill → `killTarget` CONFIRM DIALOG —
  "Kill process?" / `Stop "<title>"? This cannot be undone.` / Kill).
  Desktop: a right-anchored Drawer attached to ChatScreen (the card allows
  sheet-or-side-list; the drawer chrome is the desktop-native shape), rows
  from the panel's OWN parallel QStringList properties (procIds/procTitles/
  procStatuses/procDetails/procTails/procScoped — never the transcript row
  vectors), row click expands the tail box, per-row kill after the confirm
  dialog (mobile parity — one click must not kill a process), Stop-all in
  the footer; every control Tab-navigable; NO shortcut-registry entries
  (T6/T8 rule for new chat actions).
- **Fixture registry (tests + smoke)**: `start_fixture` seeds a canned
  three-row registry (two running + one pre-exited, one `session_scoped`);
  canned kill flips the row to exited (`exit 143`), canned stop flips every
  running row (`killed` = the running count) — and canned results flow
  through the SAME decode→apply path as the live wire. Fixture ops record
  `(method, params)` in the engine's fixture-op log so the
  fixture-channel-unit tests AND the offscreen smoke prove the exact wire
  shapes (`process.list {"session_id":…}`, `process.kill {"process_id":…,
  "session_id":…}`, `process.stop {}`) with no sockets (T8 fixture
  discipline: fixture mode is deliberately transport-free).
- **Interrupt residue (execution-time fix, real-gateway parity)**: a REAL
  `session.interrupt` cancels the model call — the turn's remaining stream
  events never arrive (live-e2e fact, T8 engine tests). The canned fixture
  turn task, once uninterrupted, kept pumping the rest of its script into
  the transcript; the desktop FIXTURE now mirrors the wire: `op_interrupt`
  aborts the canned turn task and drops buffered residue until the next
  submit (`fixture_drop`; a fresh submit re-opens canned delivery — a new
  model call streams again).
- **Idle `/stop` emits NO interrupt sentinel** (live-e2e fact — an
  already-idle interrupt sends no interrupted-close): the panel's Stop-all
  on an idle session lands ONLY the stop-all outcome notice; the sentinel
  rides a genuinely-open turn only (pushed instantly in fixture mode, same
  key/display the wire sentinel reduces to — pinned by the engine test).
- **Subtitle details persist across a kill**: the refreshed row keeps the
  cwd the registry reported — `pid 102 · 12s · /work · exit 143` — the
  subtitle joins ONLY the parts the gateway reported, per part (mobile
  `ProcessInspectionCard.subtitle` parity; the uptime minute-arm renders
  `Nm Ms`, e.g. `1m 5s`).

## REST logs screen (E1.4 — decisions before code, 2026-10-14)

Traced mobile sources (read-only): `ui/logs/LogsScreen.kt`, `ui/logs/LogsViewModel.kt`,
`data/model/LogResponse.kt`, `data/remote/HermesApiService.kt` (`getLogs`),
`data/local/SwrCache.kt`, `ui/common/ViewModelExt.kt` (`safeLaunchSwrLoad`) and
`app/src/main/res/values/strings.xml` (logs_* copy). One bullet per fact.

### Mobile trace facts

- Wire ground truth: `@GET("api/logs")` with query args `file` / `lines` /
  `level` / `component` whose defaults are `agent` / `100` / `ALL` / `all`
  (`HermesApiService.kt:672-682`); the VM doc comment says the filters mirror
  the desktop dashboard's own LogsPage. Retrofit sends ALL four args every
  call (default values are values, not omissions).
- `LogResponse {lines?, logs?}` — TWO documented spellings for the same
  payload; either may be absent. The VM renders `data.lines ?: data.logs ?:
  emptyList()` (`LogsViewModel.kt:62-64, 77-79`).
- Poll cadence: `startAutoRefresh()` launches `while (isActive) { delay(5_000);
  loadLogs() }` — **5 000 ms**, armed only while the screen is visible
  (`LifecycleStartEffect` calls startAutoRefresh, `onStopOrDispose`
  stopAutoRefresh — LogsScreen.kt:126-129); re-arming is guarded by an active
  job check. Polling continues while SCROLLING is paused — the Pause toggle
  pauses only the auto-scroll-to-bottom, never the poll (LogsScreen.kt:134-138,
  155-163).
- SWR: `SwrCache<String, LogResponse>` keyed
  `${file}:${level}:${component}:${lines}` (LogsViewModel.kt:47, 55), defaults
  50 capacity / 5-min TTL (`SwrCache.kt:59-62`). A non-forced load with a
  cache hit renders the stale data instantly (`onCacheHit`, isLoading=false)
  and revalidates in the background; a failure WITH a cached view present is
  swallowed (`cached == null || forceRefresh` rule, ViewModelExt.kt:96);
  failure copy = `"Failed to load logs: <message>"` (VM:81-88).
- Filter change: `setFilters` stores the new filters and reloads immediately
  (VM:92-96) — every chip tap is a fresh server fetch.
- Filter option lists (LogsScreen.kt:82-108): files `[agent, errors,
  gateway]`; levels `[ALL, DEBUG, INFO, WARNING, ERROR]`; components `[all,
  gateway, agent, tools, cli, cron]`; lines `[50, 100, 200, 500]`.
- Client-side free-text search filters the SERVER-returned lines (ignoreCase
  contains; blank = unfiltered) — LogsScreen.kt:110-118.
- Render order: the server-returned array renders AS-IS (no client reversal)
  and the list AUTO-SCROLLS TO THE BOTTOM whenever the item COUNT changes and
  scrolling is not paused (LaunchedEffect(filteredLogs.size); paused → a
  jump-to-bottom FAB appears). Net effect: newest LAST.
- State views: `isLoading && logs.isEmpty()` → SkeletonListState;
  errorMessage → ErrorState (retry → loadLogs, NOT forced); logs empty →
  EmptyState ("No logs available" / "Log output from Hermes will appear
  here."); otherwise the list. No toast: the VM implements ToastHost but
  never sets toastMessage (clearToast only).
- Line rendering (mobile): monospace 12sp, no wrap, ~2dp vertical padding.
  Mobile has NO mono font theme token for desktop to port (see deltas).
- Export = share intent + clipboard copy of the FILTERED lines joined "\n"
  ("Hermes Logs" label), enabled only with a non-empty filtered view.
- Copy: screen title "Logs", search placeholder "Search logs...",
  pause/resume "Pause"/"Resume", jump-bottom "Scroll to bottom", filter
  labels Agent/Errors/Gateway/All/Debug/Info/Warning/Error/Tools/CLI/Cron.

### Desktop architecture + decisions (before code)

- Transport = the T4 `RestClient`: new typed `RestClient::get_logs(&filters)`
  — all four query pairs ride the GET (mobile default-args parity); stamping,
  no-3xx-redirect and typed errors unchanged; **401 → `RestError::AuthExpired`
  with no retry** (T4 policy). `LogFilters` defaults = the mobile defaults;
  `LogResponse` decodes both spellings tolerantly (`Option` fields, empty
  view when either is absent).
- Logs engine = `crates/hermes-app/src/logs.rs` + `logs_bridge.rs` per the
  T7/T8 split. The engine owns NO WsClient (pure REST): poll scheduling lives
  in the bridge behind a QML `Timer` (T10 theme-watcher poll precedent —
  GUI-thread rule); the engine stays op-driven.
- Profile attach: `Activate {profile_id}` mirrors the sessions engine —
  open the ProfileStore, read profile + secrets, build ONE RestClient:
  token profile → SPA-mint the token first, stored token fallback (mobile
  per-generation re-acquire parity), ticket/gated profile → `AuthMode::Basic`
  + the stored session cookie (issue #470 mode rule). Profile/unparseable-URL
  and store failures surface class-only; a missing credential surfaces via
  the fetch's typed 401 (AuthExpired → the sessions-class stale flag → the
  Connect screen owns re-auth).
- Cadence: engine constant `POLL_INTERVAL_MS = 5_000` (mobile `delay(5_000)`)
  surfaced through the snapshot as `pollIntervalMs`; the page's QML Timer
  binds `interval: logs.pollIntervalMs`, `running: logs.autoRefresh`,
  onTriggered → `logs.refresh()` — the SAME op the manual refresh/retry
  sends. Screen-visibility gate = page ALIVENESS: StackView replace destroys
  the page (Timer dies → polling stops) and a revisit recreates it
  (mobile LifecycleStartEffect parity without Android lifecycle).
- Auto-refresh toggle = bridge `autoRefresh` bool + `startAutoRefresh()` /
  `stopAutoRefresh()` invokables (mobile VM method parity, active-guard
  included); the page sets it in `Component.onCompleted`. The scroll
  (display) pause stays a QML page concern, exactly mobile's `pauseScroll`.
- Order: the wire array renders as-is, newest last (mobile parity); the
  size-keyed auto-scroll re-anchors only when the line count changes.
- **SWR cache NOT ported** (recorded decision): no store schema changes, no
  in-memory multi-filter cache — the engine holds only the CURRENT filter's
  rows; revisits refetch (the 5 s poll replaces the cache's value on-screen;
  the 5-min TTL / 50-entry machinery has no desktop consumer). Delta: a
  previously-used filter shows a fresh fetch instead of stale-cached data.
- Failure semantics: rows kept on a failed refresh (never wiped); an empty
  view shows the error surface (mobile's no-cache-error parity); every
  completed fetch bumps `refreshSeq` (the smoke's refetch proof). The SWR
  "swallow errors with cache present" rule does NOT port — with rows kept
  the UI shows no spinner and the error property only surfaces when the
  view is empty (equivalent to mobile's visible behaviour).
- Shell integration: SCREENS 3 → 4 by APPEND-ONLY growth — `[chat, sessions,
  connect]` stays exactly as E1.2 left it; `logs` joins as the 4th entry
  (Ctrl+4), nav action + rail + palette automatic. No `logs.focus_*` screen-
  scoped action (the card adds none; the search field is Tab-reachable).
- UI-scope deltas (recorded, not silent): no share/export affordance (the
  card's UI spec lists filter controls + auto-refresh + state views; a
  clipboard surface is untraced cxx-qt territory — can land later), no
  pull-to-refresh (ErrorState retry + the poll cover it), no skeleton
  shimmer (T7 LoadingState), no chip check icons (desktop checked styling),
  no monospace font family (theme carries no mono token — T8 already
  recorded the same; a `fontMono` token is theme-card territory).
- Fixture (`--logssmoke`): canned in-memory `LogResponse` per filter — a
  deterministic function of file/level/component/lines so a filter change
  provably REFETCHES (changed contents + fetch counter), file `agent` →
  `lines` spelling, `gateway` → `logs` spelling, `errors` → neither (empty
  view), no sockets, no stores (T8 fixture discipline).

### Execute-time facts (E1.4 implementation, 2026-10-14)

- **Filter option tables are page presentation data.** The desktop chip
  option lists live in `LogsScreen.qml` (mobile's live in `LogsScreen.kt`
  82-108 the same way); the engine deliberately carries no option constants
  (a first draft did and dead-code failed clippy).
- **Desktop chips stay binding-only.** `LogChip` sets NO `checkable` — the
  checked look binds ONLY to the engine's filter mirror; local toggle state
  would fight the engine truth. A tap on an already-selected chip re-sends
  its filter (mobile FilterChip parity).
- **Auto-scroll re-anchor reads fresh layout via Qt.callLater**: the pump's
  property write recreates the Repeater delegates synchronously, so
  `contentHeight` is current inside a callLater callback — a direct
  synchronous read risks the layout pass lagging one frame.
- **A queued poll tick still lands after the flag flips** (desktop delta,
  mobile cancels the autoRefreshJob): ops are fire-and-forget sends, so a
  tick queued before `stopAutoRefresh` fetches once more. The smoke's
  stillness leg therefore DRAINS one poll window before asserting
  `refreshSeq` stable — a running poll would bump inside the next window,
  which is what the assertion discriminates.
- **The logs smoke instantiates the REAL page**: the driver arms the
  fixture THEN activates a Loader with `LogsScreen {}`, so the page's own
  auto-refresh Timer (interval from `pollIntervalMs`, running on the
  `autoRefresh` flag) and chips run the production mechanics (the page's
  `gotoScreen`/Connections bind an inert `Shell {}` instance the driver
  provides). The page's Component.onCompleted runs against the fixture —
  activate/refresh are fixture no-ops, so the flow stays hermetic.
- **hermes-app gained the `wiremock = "0.6"` dev-dependency** (already
  resolved for hermes-proto — same line), for the engine's
  profile→REST-roundtrip and stale-token tests (`src/logs.rs`) against a
  mock dashboard; the wire SHAPE tests stay under
  `hermes-proto/tests/rest_auth.rs` (6 new there, 20 total).
- **Smoke gate grew `logssmoke`** (`container/run.sh logssmoke`; inside
  `smoke` after sessionsmoke) — 12 checks: default filter mirror + wire
  order, cadence override surfacing, chip-tap refetch with fresh contents,
  level reset, `logs`-spelling decode, neither-spelling empty view,
  disarmed stillness, re-armed re-tick.

## Sessions screen (E1.2 — verification pass, 2026-10-14)

Facts observed while landing the card's tests/smoke (run 24 committed the
screen, this pass made the committed tree verify green).

- **Palette listing scope pinned**: rows while the palette is open =
  `Main` screens ∪ `Always` ∪ `Screen(current)` — `sessions.focus_search`
  is NOT listed on the chat screen and `chat.focus_composer` NOT on
  connect (T6 scope model above; the first-authored 7-row expectation in
  Selftest.qml + the shell test were authoring drift, both fixed to the
  6-row chat listing).
- **op_activate opens BOTH stores under the credential+ws test seam too**
  (chat activate parity, `chat_engine.rs:676`) — engine tests rely on the
  store_dir/profiles_dir overrides; the sessions engine previously skipped
  open_stores on the seam, so the T9 registry fallback could never read.
- **Unknown-source capitalization**: only the FIRST character is uppercased,
  underscores spaced (`scheduler_mode` → "Scheduler mode"; the drafted
  per-word Title Case was un-ported).
- **Blank/absent preview falls through to "Untitled"** in the display-title
  chain (mobile `SessionsScreen.displayTitle`); the drafted version
  rendered an empty title for a blank preview.
- **AGE_TICK_MS lives QML-side**: the 60 s age re-tick is a QML Timer
  driving the `TickAges` engine op (engine single-truth) — the Rust-side
  constant was dead and removed (mobile `SessionsScreen.kt:140`).
- **Build-tree isolation fact (infra)**: two cards building DIFFERENT trees
  into the same cargo target dir cross-contaminates cxx-qt generated code
  (undefined `cxxbridge1$…$Chat$proc_*`-style symbols at link); scratch
  verification/copies must set their own CARGO_TARGET_DIR.

## E1.5 integration pass — engine-level live legs (2026-10-14)
- **session.create returns TWO ids** (`tui_gateway/methods_session.py`): a
  short LIVE `session_id` that keys the gateway's in-memory `_sessions` map,
  and a durable `stored_session_id` (timestamped shape). `prompt.submit`,
  `process.list`, `process.kill` resolve ONLY against the live id — a stored
  id answers `4001 "session not found"` (server `_sess_nowait`) — so the
  desktop's create→`bind_session(runtime, stored)` split is required (mobile
  `ActiveSessionHolder.kt` documents the same 4001 discipline).
- **`process.list {session_id: <live id>}` filters the GLOBAL registry by
  `proc.session_key == session.session_key`** (`tui_gateway/server.py`
  `_session_processes`) and enriches rows with `output_tail` (4000 c)
  beyond the 200-char `output_preview`. Live row shape: `command, cwd,
  output_preview, output_tail, owner_task_id, pid, session_id(proc_*),
  started_at(ISO), status("running"|"exited"), uptime_seconds`.
- **A prompt.submit while the server still counts the previous turn
  `running` takes the busy path** (`display.busy_input_mode`, default
  `interrupt`: text-only → REDIRECT in place, answers
  `{"status":"redirected"}`; unsupported agents → hard interrupt + durable
  queue, `{"status":"queued"}`). The queued drain is turn-eventual, not
  bounded (2026-10-14 leg evidence) — never submit mid-settle (mobile
  composer parity).
- **A WS disconnect detaches its sessions and the orphan reaper (grace
  default 20 s, `dashboard.ws_orphan_reap_grace_s`) interrupts a live turn
  and reaps the parked session — its REGISTERED BACKGROUND ROWS DIE WITH
  IT** (`server._close_sessions_for_transport`). Consequence: background
  rows outlive the turn only while their owning client keeps its socket,
  and the panel poll rides that live connection.
- **The agent runner dedupes IDENTICAL tool calls within one response**
  (agent.log `run_agent: Removed duplicate tool call: terminal`): a
  single-turn "do this twice" spawn prompt once left ONE row; the processes
  live leg spawns one background command per turn instead.
- **`agents.list` (5033, transport-level, not a contract method)** dumps the
  gateway-wide registry (`command/session_id/status/uptime`; `uptime` is
  the age at query even for exited rows) — a wire-debugging aid without
  mobile equivalent, used in the E1.5 forensics, never by the panel.
- **`session.list` is most-recent-first with a bounded window**: the desktop
  engine pages at `PAGE_SIZE` 50 (E1.2) and the contract summary reads
  "Human-facing stored sessions, most recent first" — so on a FULL page
  newly created sessions land at the head while the OLDEST pre-existing
  rows rotate out. Count-delta assertions over the window must be
  page-cap aware: min(before + created, PAGE_SIZE), not before + created
  (E1.5 live runs of this card accumulated 90+ test sessions on the
  isolated :9219 dashboard and flaked the naive assert; fixed in the
  sessions leg).
## Scheduling typed surface (E2.1 — decisions before code, 2026-10-14)

Traced mobile sources (read-only): `data/ws/WsMethods.kt`, `data/ws/EventParser.kt`,
`data/ws/ChangeEvents.kt`, `data/ws/KanbanEventsClient.kt`,
`data/remote/HermesApiService.kt`, `data/remote/KanbanApiService.kt`,
`data/remote/OkHttpProvider.kt`, `data/repository/{KanbanRepository,KanbanDispatcherNudger}.kt`,
`data/model/{CronJob,CronJobRequests,CronBlueprint,KanbanBoardModels,KanbanTaskModels,KanbanActivityModels,KanbanSettingsModels}.kt`,
`ui/cron/CronJobsViewModel.kt`, `ui/kanban/KanbanViewModel.kt`; the WS shapes plus
the vendored fixture (`crates/hermes-proto/tests/fixtures/openrpc.json`, gateway 1.3.2:
`cron.manage`, `CronAction`, `CronManageParams`, `CronManageResult`, `CronJobRow`,
`CronRemovedJob`, `ChangeSignalPayload`, `x-notifications`).

### WS `cron.manage` (typed; mobile carries NO typed class for it)
- Mobile calls cron exclusively over REST (`HermesApiService.kt:372-417`); there is
  no `data/ws/contract/Cron*` class — the desktop's typed `cron.manage` surface comes
  from the fixture alone.
- Fixture `cron.manage`: params `$ref CronManageParams`, result `$ref CronManageResult`.
  `CronManageParams`: `additionalProperties: false`, NO required keys, defaults on
  every member — `action` ($ref `CronAction`, default "list"), `name`, `schedule`,
  `prompt`, `deliver`, `profile` (all `string|null`), `include_disabled` and
  `continuity` (`bool|string|null` — the backend accepts coercible strings), `repeat`
  (`integer|string|null`). Result: `additionalProperties: true`, NO required keys —
  pass-through of `tools/cronjob_tools.py::cronjob` JSON. Fields the fixture names:
  `success`, `error`, `count`, `jobs` ([CronJobRow]), `scoped`, `gateway_running`,
  `warning`, `job` (CronJobRow), `job_id`, `name`, `skill`, `skills`, `schedule`,
  `repeat`, `deliver`, `next_run_at`, `message`, `guidance`, `removed_job`
  (CronRemovedJob, `id` required). Desktop typed reader carries only the fields the
  E2 cron screen reads (`success/error/count/jobs/scoped`) — the rest ride
  `additionalProperties: true` and stay unparsed (tolerant-reader rule).
- `CronAction` enum (fixture 1.3.2): `list|add|remove|pause|resume`, default "list".
  Typed Rust sends natives (`Option<CronAction>` omitted when None).
- `CronJobRow` (WS shape, `required: [job_id]`, `additionalProperties: true`):
  `job_id`, `name` (def ""), `skill`/`model`/`provider`/`base_url`/`deliver`/
  `schedule`/`next_run_at`/`last_run_at`/`last_status`/`last_delivery_error`/
  `last_fire_error`/`state`/`paused_at`/`paused_reason`/`workdir`/`script`/
  `reasoning_effort` (all `string|null`), `repeat` (`integer|string|null`),
  `skills`/`prompt_preview` (`skills: [string]`, `prompt_preview` def ""),
  `enabled` (def true), `last_delivery_unverified` ([string]|null),
  `monitor_state` (`{}|null` — arbitrary JSON), `no_agent`/`continuity`/
  `attach_to_session` (`bool|null`), `enabled_toolsets`/`context_from` ([string]|null).
  NOTE the WS row's `last_fire_error` is a plain STRING while the REST `CronJob`'s
  is the nested `{at, detail}` object — different shapes per surface.
- Profile scope: `cron.manage` is ABSENT from mobile's profile allowlist
  (`WsMethods.kt:181-228` — the full set traced; no cron entry) → the desktop does
  NOT auto-inject the active profile for it (E1.1 precedent, `process.*`). But
  `CronManageParams.profile` is a REAL contract member (unlike the wire-only
  `profile` on session.list), so the typed struct carries `profile: Option<String>`
  for the cron screen to send explicitly when the user pins a scope; the gateway
  treats it as optional ("optionally profile-scoped cron store", fixture summary)
  and answers `scoped` when set. Drift test pins it OUT of the WS-layer allowlist.
- `cron.changed` is a CONTRACT NOTIFICATION (`x-notifications`, payload schema
  `ChangeSignalPayload` = `{}` for every watch) — mobile classifies it as a change
  event (`EventParser.kt:299-302` → `WsEvent.ChangeEvent`; `ChangeEvents.kt:16`
  `CRON = "cron.changed"`; gateway.ready advertises `change_events`, server
  `_CHANGE_WATCHES` watches cron/jobs.json). Desktop: name pinned in the drift
  test; consumers (cron screen refresh) land with the E2 screens; payload is
  intentionally untyped (always `{}`).
- Mobile has no `CronRemovedJob` reader; desktop likewise ignores it (delta).

### REST cron (`api/cron/*` — mobile `HermesApiService.kt:372-417`, table verbatim)
| Method | Path | Request | Response |
|---|---|---|---|
| GET | `api/cron/jobs` | — | `List<CronJob>` (bare JSON array) |
| GET | `api/cron/jobs/{id}` | — | `CronJob` |
| POST | `api/cron/jobs` | `CreateCronJobRequest` | `CronJob` |
| PUT | `api/cron/jobs/{id}` | `UpdateCronJobRequest` | `CronJob` |
| POST | `api/cron/jobs/{id}/pause` | — | no content (`Response<Unit>`) |
| POST | `api/cron/jobs/{id}/resume` | — | no content |
| POST | `api/cron/jobs/{id}/trigger` | — | no content |
| POST | `api/cron/jobs/{id}/cancel` | — | `CronCancelResult` (`cancelled` bool, `detail?`; `false` = nothing in flight) |
| DELETE | `api/cron/jobs/{id}` | — | no content |
| GET | `api/cron/blueprints` | — | `CronBlueprintListResponse` |
| POST | `api/cron/blueprints/instantiate` | `InstantiateBlueprintRequest` | `CronJob` |
- Mobile is the REST cron client on ALL platforms: no profile query param exists on
  any `api/cron/*` endpoint (global store, unlike the WS `cron.manage` profile).
- `GET api/cron/delivery-targets` exists in the mobile surface
  (`DeliveryTargetsResponse`; used by the delivery editor) — NOT in this card's MVP
  table, left unported (delta; one GET + tiny structs if a later editor card needs it).
- `CronJob` (mobile `data/model/CronJob.kt`, field-for-field): `id`+`name` required;
  everything else nullable — `schedule` (raw JSON: primitive string OR object —
  e.g. `{"display": "…"}`), `state`, `last_run_status`, `next_run`,
  `schedule_display`, `last_status`, `next_run_at`, `last_run_at`, `last_error`,
  `last_delivery_error`, `last_fire_error` (`CronJobFireError{at?, detail?}` —
  missed-fire stamp; cleared on success), editor set `enabled`(bool?) `prompt`
  `deliver` `skills` `[string]` `model` `provider` `base_url` `script`
  `context_from` `[string]` `enabled_toolsets` `[string]` `workdir` `no_agent`
  (bool?) `repeat` (`CronJobRepeat{times: Int?, completed: Int = 0}`), monitor pair
  `monitor_script`/`monitor_url`. Mobile computed views the desktop mirrors as
  accessor methods: `scheduleText` = primitive content → object["display"] →
  `schedule_display` → ""; `lastRunStatus` = `last_run_status ?: last_status`;
  `nextRunTime` = `next_run ?: next_run_at`; `monitorSource` = script ?: url.
- `CreateCronJobRequest` (mobile `CronJobRequests.kt` field-for-field): `schedule`
  REQUIRED; `name` (def ""), `prompt` (def ""), `deliver` (def "local"), `skills`,
  `model`, `provider`, `base_url`, `script`, `context_from`, `enabled_toolsets`,
  `workdir`, `repeat` (Int?), `no_agent` (def false), and the monitor pair —
  which the BACKEND CREATE MODEL DROPS silently (mobile doc): the ViewModel POSTs
  then applies monitor fields via a follow-up PUT, rolling back (DELETE) if the
  PUT fails (a half-configured job is worse than none — `CronJobsViewModel.kt`).
  kotlinx `encodeDefaults = false` means default members (`name`="", …,
  `no_agent=false`) are omitted from the wire when unset.
- Cron run-in-flight (mobile `CronJob.kt` `isRunInFlight`, 840b13bd): a job is in
  flight when `live_execution` is set or either `live_execution`/`latest_execution`
  has status `claimed`|`running`; gates the row's Stop action. Desktop mirrors this as
  `CronJob::is_run_in_flight`.
- Cron missed-run policy (mobile `CronJob.kt` v0.22.6 + `CronJobsViewModel.kt`, 840b13bd):
  `timezone` (blank → null), `grace_minutes` (whole number 0..1440, blank → omitted, else
  rejected in the editor), `catch_up` (`"run"`→true, `"skip"`→false, `"default"`→null).
  Sent on create and PUT. Desktop editor fields + `CreateCronJobRequest` carry them.
- Cron step intervals (mobile `CronExpressionFormatter.kt`, 219294e9 / #1750): `*/N` minutes
  reads "Every N minutes" only when N divides 60; `0 */N` hours only when N divides 24;
  other steps fall through to the raw schedule. Desktop `cron_to_human_readable` matches.
- `UpdateCronJobRequest` = `{"updates": {<key>: <JsonElement>}}` — free-form map;
  values may be explicit `null` (clearing mobile `model`/`provider`/`base_url`/
  `script`/`workdir`/`context_from`/`monitor_script`/`monitor_url` when blank).
  Keys mobile's editor sends: `name` (only when non-empty), `schedule`, `prompt`,
  `deliver`, `skills`, `model`, `provider`, `base_url`, `script`, `workdir`,
  `no_agent`, `context_from` (list ["self"] when run-continuity on, null when off),
  `monitor_script`, `monitor_url` (`CronJobsViewModel.kt:482-499`).
- `CronBlueprintListResponse{blueprints[]}`; `CronBlueprint{key, title, description,
  category, tags[], fields[], schedule, schedule_human?, command, app_url?}` —
  careful: mobile names `scheduleHuman`/`command`/`appUrl` camelCase WITHOUT
  @SerialName, and the REST Json uses `JsonNamingStrategy.SnakeCase`
  (`OkHttpProvider.kt:74`), so the wire keys are `schedule_human`, `command`,
  `app_url`. `CronBlueprintField{name, type(def "text"), label, default(JsonElement),
  options[], optional, strict(def true), help}`. `InstantiateBlueprintRequest{
  blueprint, values: Map<String,String>}`.

### REST kanban MVP subset (`api/plugins/kanban/*` — mobile `KanbanApiService.kt`,
### driven by `data/repository/KanbanRepository.kt`; table verbatim)
| Method | Path | Query | Request | Response |
|---|---|---|---|---|
| GET | `api/plugins/kanban/boards` | `include_archived` (always sent, def false) | — | `KanbanBoardsResponse` |
| GET | `api/plugins/kanban/board` | `board?`, `include_archived` (always), `tenant?`, `workflow_template_id?`, `current_step_key?` | — | `KanbanBoardResponse` |
| GET | `api/plugins/kanban/tasks/{id}` | `board?`, `run_state_type?`, `run_state_name?` | — | `KanbanTaskDetailResponse` |
| GET | `api/plugins/kanban/tasks/{id}/log` | `tail` (def 16384, always sent), `board?` | — | `WorkerLog` |
| PATCH | `api/plugins/kanban/tasks/{id}` | `board?` | `UpdateTaskBody` | `UpdateTaskResponse` |
| POST | `api/plugins/kanban/tasks/{id}/comments` | `board?` | `{"body": <text>, "author": "mobile"}` | no content |
| POST | `api/plugins/kanban/dispatch` | `board?` | — | `DispatchResult` (dispatcher nudge) |
- Comment body: mobile sends a TWO-key map — `{"body": text, "author": "mobile"}`
  (`KanbanRepository.kt:340`). Desktop delta: same shape with `author: "desktop"`
  (the author labels the surface; `mobile` on the desktop UI would mislabel).
- UNBLOCK = the PATCH with `{"status": "ready"}` only: `KanbanTaskAction.UNBLOCK`
  (`KanbanViewModel.kt:98-99`) sends `UpdateTaskBody(status="ready")` — summary/
  `result` ride only the COMPLETE action (needsSummary) — `moveTask`
  (`KanbanViewModel.kt:899`), body serialized with `encodeDefaults = false` so the
  null members never hit the wire. Transition offer table (desktop parity,
  `kanbanActionsForStatus`): only statuses the backend PATCH accepts are offered;
  `running` (dispatcher-only) and `review` (not in the dashboard whitelist) never.
  A refused move answers HTTP 409 with the blocking-parent detail (mobile parses
  `kanbanTransitionRefusal` from the message) — typed client surfaces the 409
  `Http` error carrying that detail.
- Out of MVP scope this card (deltas, mobile `KanbanApiService.kt`): create/rename/
  switch/delete/export/import board, `POST tasks` create, DELETE task, bulk,
  reassign/reclaim/specify/estimate, attachments (upload/list/download/delete),
  `GET workers/active`, runs inspect/terminate, profiles/orchestration/projects
  endpoints; plus the kanban-plugin ADMIN variants in `HermesApiService.kt`
  (`getKanbanBoards`/`switchKanbanBoard`/`updateKanbanTask` duplicate shapes).
- Nudge debounce (400 ms, per board — `KanbanDispatcherNudger.kt`) is CLIENT
  behavior for the E2 kanban card, not the proto.

### Kanban REST models (mobile naming strategy: `SnakeCase` — camelCase Kotlin
### properties map to snake_case wire keys automatically)
- `KanbanBoardResponse{columns[] (def []), assignees?, tenants?,
  latest_event_id (Long def 0 — the events-tail cursor for E2.4's socket),
  now (Long def 0)}`; `KanbanColumn{name, tasks[]}`; `KanbanBoard{id ← wire
  "slug" (SerialName), name?, description?, is_current (def false), total?,
  counts (Map<String,Int>), default_workdir?, default_workspace_kind?,
  project_id?, project_name?, created_at?, archived (def false)}`.
- `KanbanTask` (board row): `id`, `title`, `status` required; `body?`,
  `assignee?`, `priority?`, `tenant?`, `created_at?`, `latest_summary?`,
  `comment_count` (def 0), `link_counts? ({parents, children})`,
  `progress? ({done, total})`, `warnings? ({count, highest_severity?})`,
  `started_at?`, `worker_pid?`, `last_heartbeat_at?`, `current_run_id?`,
  `workflow_template_id?`, `current_step_key?`. Wire keys snake_cased
  (mobile `KanbanSerializationTest` fixtures confirm `latest_event_id`,
  `comment_count`, `link_counts`, `worker_pid`, …).
- `KanbanTaskDetailResponse{task (KanbanTaskFull), comments[] (def []),
  events[] (def []), attachments? (nullable list!), links (`parents[], children[]`),
  child_results[] (def []), runs[] (def [])}`. `KanbanTaskFull` = `KanbanTask` +
  `max_runtime_seconds?`, `result?`, `created_by?`, `model_override?`,
  `provider_override?`, `reasoning_effort?`, `completed_at?`,
  `last_failure_error?`, `workspace_kind?`, `workspace_path?`, `branch_name?`,
  `consecutive_failures` (def 0), `diagnostics[]`; `TaskDiagnostic{kind, severity,
  title, detail, actions[] (def []), count (def 1), last_seen_at (def 0),
  data (Map)}`; `TaskDiagnosticAction{kind, label, payload (Map), suggested
  (def false)}`. `KanbanComment{id, author, body, created_at}` (all required),
  `KanbanDetailEvent{id, kind, payload?, created_at}`,
  `KanbanRun{id, task_id?, profile?, step_key?, status, claim_lock?,
  claim_expires?, max_runtime_seconds?, last_heartbeat_at?, outcome?, summary?,
  error?, metadata?, worker_pid?, started_at?, ended_at?}`,
  `KanbanAttachment{id, task_id?, filename, content_type?, size?, uploaded_by?,
  stored_path?, created_at?}`, `ChildTaskResult{id, title, status,
  latest_summary?, result?}`.
- `WorkerLog{task_id (required), path?, exists (def false), size_bytes (def 0),
  content (def ""), truncated (def false)}`.
- `UpdateTaskBody` (mobile field-for-field, PATCH body): `status?`, `assignee?`,
  `priority?`, `title?`, `body?`, `result?`, `block_reason?`, `summary?`,
  `metadata?` (Map), `model_override?`, `provider_override?`,
  `clear_model_override` (def false), `reasoning_effort?`,
  `clear_reasoning_effort` (def false). `UpdateTaskResponse{task?}`; REST create/
  reassign bodies are out of scope (deltas above).

### Kanban events WS frame TYPES (mobile `KanbanEventsClient.kt:77-109` —
### the events CLIENT/socket itself is E2.4's card; this card ships TYPES only)
- Frame shape: `KanbanEvent{id (Long, required), task_id? (String),
  run_id? (StringOrLong — serializer accepts ANY JsonPrimitive and renders its
  content: long 7 → "7", string passthrough, bool "true"; non-primitive → null),
  kind (String, required), payload? (JsonObject — partial update, never applied
  directly; consumers re-fetch the board over REST), created_at? (Long)}` inside
  the envelope `{"events": [...], "cursor": Long?}`.
- Tolerant parse contract: a frame that is not a valid envelope (heartbeats,
  partial writes, unrelated payloads) decodes → null and the caller IGNORES it
  (`parseKanbanEventsClient.kt:102-109` catches SerializationException/
  IllegalArgumentException). `events` missing → `[]` (default), `events: null`
  → decode failure → ignored; `cursor` missing/null both → null.
- The stream is a scoped WS (`/api/plugins/kanban/events`, board pinned at the
  handshake via `board` query, replay past `since` cursor; archive board closed
  with close code 1008). Traced here; the socket lands with E2.4.

### Desktop decisions locked for E2.1
- WS `cron.manage` = new typed descriptor `CRON_MANAGE` in `methods.rs` + structs in
  `params.rs` (`CronAction`, `CronManageParams`, `CronManageResult`, `CronJobRow`,
  plus `CronToggleValue` bool-or-string and `CronIntOrString` int-or-string
  untagged helpers); NOT profile-injected; `profile` stays an explicit optional
  param field (fixture-real member, unlike the wire-only injected ones).
- REST rows on the T4 RestClient as typed methods (impl blocks in
  `src/rest/cron.rs` / `src/rest/kanban.rs`, re-exported): cron table above +
  kanban MVP table above; `Response<Unit>` semantics → typed "unit" calls that
  accept any 2xx body and never parse it; 401 → typed `AuthExpired`, NO retry
  (T4 policy); query pairs url-encoded, ids in path segments preserved.
- Kanban events frame types in `src/ws/kanban_events.rs` with the
  StringOrLong toleration + ignore-invalid parse.
- Drift: `tests/contract_drift.rs` gains cron.manage presence + EXACT params table
  (fixture properties INCLUDING profile, minus nothing — desktop sends profile
  explicitly) + `CronAction` value staleness + `cron.changed` notification pin +
  scope check (not auto-injected). Fixture stays unchanged.

## Cron screen (E2.2 — decisions before code, 2026-10-14)

Traced mobile sources (read-only): `ui/cron/CronJobsScreen.kt`,
`ui/cron/CronJobsViewModel.kt`, `ui/cron/CronJobDisplayState.kt`,
`util/CronExpressionFormatter.kt`, `data/model/CronJob.kt`,
`ui/common/ViewModelExt.kt` (`refreshOnChange`), `data/ws/ChangeEvents.kt`
(`CRON = "cron.changed"`), `res/values/strings.xml` (cron_* copy). The EDITOR
(create/update/blueprints/monitor/run-continuity, `openNewJobDialog` /
`CronJobEditorDialog` / `saveEditor`) is deliberately NOT ported here —
E2.3's card; deltas recorded at the end. One bullet per fact.

### Mobile trace facts

- Scope change → `clearScopeOwnedState()` + `loadCronJobs()`
  (`CronJobsScreen.kt` `LaunchedEffect(dataScope)`) — the jobs view is
  scope-owned and reloads from scratch on profile/data-scope switches.
- Issue #784 (`CronJobsViewModel.kt:119-137`): `refreshOnChange(CRON,
  getCronJobs)` — the `cron.changed` broadcast re-lists SILENTLY over REST
  (no isLoading, no view reset; on success the jobs list replaces, errors
  surface as a toast). Manual refresh (`HermesScaffold.onRefresh`) calls
  `loadCronJobs(forceRefresh = true)` — the normal path sets
  `isLoading = true` and replaces the list.
- Display state (`CronJobDisplayState.kt`): `scheduled`/`active` → ACTIVE;
  `completed` → COMPLETED; `error` → ERROR; ANY other (missing/unknown,
  incl. `paused`) → PAUSED — "unknown states fall back to PAUSED".
  `canPause = ACTIVE`; `canResume = PAUSED || ERROR` (COMPLETED gets
  neither); the badge copy maps ACTIVE→"Scheduled" (strings
  `cron_status_scheduled`), COMPLETED→"Completed", ERROR→"Error",
  PAUSED→"Paused".
- Row internals (mobile `CronJobsScreen.kt:139-293`): name (weight),
  state badge, extra badges — `blocked_config` → ERROR "Blocked config",
  `no_change` → INFO "No change" (a run-status that "looks like a failure
  with no reason" is surfaced distinctly), `context_from` contains "self"
  → INFO continuity badge, `last_fire_error != null` → ERROR
  "Fire failed" badge (`cron_badge_dispatch_error`; the details dialog
  heading is "Dispatch Error" — same stamp, two strings); then the
  humanized schedule (`CronExpressionFormatter.cronToHumanReadable
  (job.scheduleText)`), then the RAW scheduleText dim/0.7-alpha below;
  actions right-aligned: edit, pause (canPause), resume (canResume),
  trigger ("run", always), delete → confirm ONLY
  (`requestDeleteJob` → dialog → `confirmDeleteJob`).
- Run-details dialog (read-only, `CronJobsScreen.kt:314-356`): status
  (`blocked_config`/`no_change` special copy, empty → "unknown"),
  `last_run_at`, schedule humanized, `last_error`, fire-error
  `detail (at)`, script, monitor source.
- Formatter (`util/CronExpressionFormatter.kt`) semantics: trim +
  collapse whitespace; strictly 5 fields else return the input unchanged.
  Shortcut table first: `*/N * * * *` → "Every N minutes"; `0 */N * * *`
  → "Every N hours"; `0 0 * * *` → "Every day at midnight". DOM+month
  (single dom, single month, single h+min, dow `*`): "On $Month $dom
  ordinal at $time" (midnight → "at midnight"); dom-only: "On the
  $ordinal of every month at $time". DOW (dow single or range, dom/month
  `*`): "Every $DayName at $time" (dowNames has EIGHT entries — Sunday
  both at 0 and 7; values beyond index 7 throw → catch → "Raw:
  $schedule"), range "1-5" → "At $time Monday through Friday" (start/end
  in 0..7). General day (dom/month/dow all `*`, one minute value, any
  hours list): "At 08:00, 09:00 and 18:30 every day". Ordinals: 11-13 →
  th, else 1st/2nd/3rd/th; `formatTime` → "midnight" at 0:0, else
  %02d:%02d. `parseField` supports `*`, ranges a-b, comma lists
  (distinct+sorted) — the min/max params only bound the `*` expansion,
  NOT the parsed values. Non-5-field input, unparseable fields (empty
  lists), or out-of-pattern shapes return the schedule unchanged; a
  thrown parse error yields "Raw: $schedule" (the catch class).
- Actions (mobile optimistic-update semantics): pause/resume set the row
  state optimistically ("paused"/"scheduled") and REVERT + toast on
  failure ("Failed to pause cron job: …"); delete removes optimistically
  and reverts on failure; trigger changes nothing locally, toasts
  success/failure. Delete NEVER fires without the confirm dialog (one tap
  can't delete).
- Engine REST surface: the E2.1 `api/cron/*` table (above) — these mobile
  VM methods all ride `api/cron/jobs…`.

### Desktop architecture + decisions (before code)

- Files per the T7/T8/E1.4 split: Qt-free engine `crates/hermes-app/src/
  cron.rs` + bridge `cron_bridge.rs`. The engine owns BOTH transports per
  activated profile: its own `WsClient` (E1.2 sessions precedent —
  `cron.changed` is a global session-less broadcast; owning-transport
  routing means the engine's own connection keeps receiving it) feeding
  the engine inbox via forwarders, and ONE E2.1 `RestClient` for the list
  + quick actions (T7 profiles + secrets; logs-engine activation arm:
  token → SPA-mint first + stored fallback, ticket → cookie-only
  `AuthMode::Basic` client, issue #470; stale → AUTH_STALE_MESSAGE +
  the sessions-class stale flag, Connect screen owns re-auth).
- Engine ops: `Activate{profile_id}`, `Refresh` (visit / retry / manual),
  `Pause{id}`, `Resume{id}`, `Trigger{id}`, `RequestDelete{id}`,
  `ConfirmDelete`, `CancelDelete`, `StartFixture`. `cron.changed` →
  SILENT re-list: one queued Refresh (serial-inbox coalescing,
  `changed_queued` — sessions parity); NO loader, NO view reset.
- Quick-action semantics (CARD LOCK, kills the mobile optimistic shape):
  NO optimistic mutation — a failed action keeps the current list and
  surfaces it on `actionError` (mobile toast copy without the toast); a
  completed action re-lists over REST (the fresh list replaces; every
  completed action + refresh bumps `refreshSeq`). Stale-token failures
  surface the stale flag (no retries anywhere, T4 policy).
- Delete confirm: `delete_target` lives in the ENGINE (mobile VM shape —
  `requestDeleteJob`/`confirmDeleteJob`/`dismissDeleteDialog` with the
  empty-target no-op) and mirrors as `deleteTargetId`/`deleteTargetName`
  properties; the QML dialog is dumb.
- Snapshot = parallel per-row QStringLists behind ONE notify
  (`cronChanged`), the locked bridge rendering pattern: `row_ids`,
  `row_names`, `row_badges` (mobile badge copy), `row_slots`
  (`success`/`info`/`error`/`neutral` — StatusBadgeType mapping),
  `row_schedule_human`, `row_schedule_raw` (scheduleText port chain:
  primitive → object["display"] → schedule_display → ""), `row_runs`
  (non-empty last-run alias; blocked_config/no_change rendered with their
  mobile special copy, `cron_status_blocked_config` = "Blocked (config)"), `row_nexts` (next-run alias), `row_fires`
  ("" or the mobile details-dialog build `detail (at)`, prefixed "Missed
  fire" — the distinct row cue), `row_can_pause`/`row_can_resume`
  ("true"/"false" strings — the display-state port's canPause/canResume).
  Empty-string cells hide their element (sessions preview convention).
- SWR jobsCache NOT ported (E1.4 logs precedent): no cache, no TTL; the
  change push + manual refresh replace it. Toasts NOT ported (no toast
  surface on the desktop shell): success/failure feedback = the list
  itself + the error surfaces. Mobile `ToastEffect`/`ToastHost` and the
  `clearToast` plumbing drop.
- Loading view: spinner only while the view is EMPTY
  (`isLoading && jobs.isEmpty()` is mobile's own skeleton leg; mobile's
  pull-refresh spinner on a NON-empty list is not ported — the list stays
  put and updates in place, logs/sessions precedent). Error view wins
  over the empty view; retry → non-forced refresh (mobile ErrorState
  onRetry parity). Empty state copy: "No cron jobs" /
  "Scheduled jobs will appear here." (mobile cron_empty semantics); the
  empty state carries NO create action — the editor is E2.3 (delta).
- Desktop row adds (CARD LOCK: the row display carries last-run status +
  next-run time inline — they only ride mobile's details dialog): name +
  state badge, run-status line (alias value; blocked_config/no_change
  special copy), "Next: …" when the next-run alias is non-empty,
  schedules (human + raw), the fire-error cue in the theme error color,
  and the Tab-navigable action row (Pause when canPause / Resume when
  canResume, always Trigger "Run", Delete). The run-details dialog and
  the edit affordance stay unported (E2.3's card may want the details
  surface — mobile RunDetailsDialog fields are recorded above).
- Formatter port = pure Rust `cron_to_human_readable`, unit-tested
  against the mobile cases: shortcut table, dom+month, dow single/range
  (Sunday 0 AND 7 mapping), general day list with the ", and" joiner,
  ordinals 11-13, midnight, non-5-field passthrough, "Raw: " catch class
  (out-of-range dow indexing).
- SCREENS table 4 → 5 APPEND-ONLY (card hotspot): `cron` joins as the 5th
  entry (Ctrl+5, label "Cron"); nav action `nav.cron` + rail + palette +
  stack page derive (T6 design); the E1.4 seats stand. No `cron.*` screen-
  scoped action in this card.
- Fixture (`--cronsmoke`): in-memory canned `CronJob` list (no sockets,
  no stores) — the fixture list MUTATES on actions (pause/resume flip the
  canned state, trigger/delete land) so each completed action's re-list
  shows the effect; a canned-fail job id answers every action with a
  failure (rows kept, actionError surfaces); the canned `cron.changed`
  push (silent re-list) fires ~100 ms after StartFixture, sessions
  pattern. Wire-path (EXACT REST paths+methods + re-list-after-action)
  coverage lives in the engine's wiremock #[test]s, wire-shape tests stay
  under hermes-proto (E1.4 discipline).

### Execute-time facts (E2.2 implementation, 2026-10-14)

- **Activation rebuilds BOTH transports** (chat per-activate parity): every
  `activate("")` re-opens the profile store, re-mints the SPA token into a
  fresh RestClient and spawns a fresh WsClient generation (tagged; replaced
  forwarders die with their generation). Delta vs logs (its same-profile
  no-op holds a static token forever): the cron REST credential RECOVERS on
  a page revisit after a stale session, the same way chat's re-activate
  `connect()` re-acquires.
- **`op_action` hoists the rest borrow** like `op_refresh`: the E2.1
  RestClient borrow ends before any state application (the result is owned
  once the call resolves) — re-listing after a completed action borrows
  the mutated task state again.
- **The credential seam (tests)**: a cron `CronEngineConfig` carries the
  chat/sessions `ws_config`+`credential` pair — BOTH set → the ws side
  uses the seam while the REST side STILL builds from the profile store
  (unlike sessions' test_seam, which skips the store wholesale: cron's
  REST list needs the secrets). The wiremock tests use an
  instantly-failing credential + a dead ws endpoint so acquire makes NO
  network call — the mocks count ONLY the REST traffic.
- **Engine runtime rule re-confirmed**: with_config spawns the task via
  the runtime HANDLE (`rt.spawn`) — plain `#[test]` threads have no tokio
  context (the naive `tokio::spawn` panics; the sessions/logs note again),
  and #[tokio::test] contexts are illegal next to an engine-owned runtime.
- **The silent-leg smoke drives pushes deterministically**: the fixture's
  StartFixture canned push (~100 ms) plus a fixture-only
  `debugPushChanged` invokable (the shell debugMatchAction precedent)
  stand in for a second global broadcast; the fixture tests consume the
  START push first (`refreshSeq >= 2`) so the later quiet-window asserts
  cannot race a late push.
- **clippy**: the formatter port needed the edition-2024 let-chain for the
  shortcut table (`&& let Ok(step) = …parse` — collapsible_if) and no
  `let _ =` on spawned tasks (let_underscore_future — sessions parity);
  `trim().split_whitespace()` is rejected by clippy outright
  (trim_split_whitespace — split_whitespace already trims).
- **Smoke gate grew `cronsmoke`** (`container/run.sh cronsmoke`; inside
  `smoke` after logssmoke): 20 checks — every display chain from the
  canned rows (object display / legacy spellings / humanized cron /
  sentinel run copies / fire cue / action gates), pause+resume+trigger
  re-lists, the confirm-gated delete cycle (arm → cancel keeps → confirm
  removes, no-target confirm no-op), the failed-action rows-kept+
  actionError leg, and the silent `cron.changed` re-list.

## Kanban board screen (E2.4 — decisions before code, 2026-10-14)

Traced mobile sources (read-only): `data/ws/KanbanEventsClient.kt`,
`data/repository/{KanbanSyncCoordinator,KanbanRepository,KanbanDispatcherNudger}.kt`,
`ui/kanban/KanbanViewModel.kt`, `ui/kanban/KanbanScreen.kt`,
`ui/kanban/components/KanbanTaskCard.kt`,
`ui/kanban/{KanbanColumnCollapseHelper,KanbanLaneGrouping,KanbanStatusConstraints,KanbanRuntimeState}.kt`,
`data/local/KanbanPreferencesStore.kt`,
`data/model/KanbanSettingsModels.kt`, `res/values/strings.xml` (kanban_*).
Task-detail/comment/unblock is E2.5's card — every VIEW-side fact below
drives the board screen only; model wire shapes were pinned by E2.1.

### Events tail (mobile `KanbanEventsClient.kt`)

- Transport: a SEPARATE plain WebSocket at `api/plugins/kanban/events`
  (backend plugin_api.py `stream_events`) — NOT the gateway JSON-RPC
  socket; no RPC framing, one-way server→client rows of `task_events`.
- Handshake pins the BOARD: query params `board=<slug>` and, when the
  tail starts from a snapshot, `since=<cursor>` (omitted entirely when
  the cursor is None — `KanbanEventsClient.kt:274-285`). The desktop
  builds the URL from E2.1's ws URL builder with extra query pairs.
- Auth = the gateway WS credential shape: per attempt the client mints a
  credential (`HermesWsClient.mintWsTicket()`, `KanbanEventsClient.kt:258`)
  and signs the URL with `authParameter` = the server store's
  `wsAuthParam` (blank → `"token"`) + the credential value. On the desktop
  this is the `WireAuth::acquire` seam (per-attempt re-acquisition, T5
  discipline) — never a stale token held across reconnects.
- Credential mint failure (null/blank) → `AUTH_FAILED`, no retry
  (`KanbanEventsClient.kt:263-270`).
- Cursor: every parsed frame advances the CLIENT cursor with
  `max(cursor ?: 0, envelope.cursor)` (`:331-333`); an envelope with
  `events: []` still advances the cursor (mobile parity: the
  `shouldDispatch` check runs AFTER the cursor update) but never
  dispatches the batch.
- Reconnect: any non-1008 close/failure → `DISCONNECTED` status prompt +
  reconnect with 1 s backoff doubling to 30 s capped
  (`INITIAL_BACKOFF_MS`/`MAX_BACKOFF_MS`); a successful open RESETS the
  backoff to 1 s (`:306`). Reconnect resumes with the client's advanced
  cursor (`openSocket` reads `cursor`, `:253`) — no fresh snapshot is
  taken solely for a reconnect.
- Close code 1008 POLICY_VIOLATION = the board is archived/deleted →
  `BOARD_UNAVAILABLE` and NO reconnect (`:375-390`).
- Frame parse: invalid/heartbeat/partial frames decode → ignored
  (E2.1 `parse_kanban_events_frame` mirror).
- Client teardown keeps NO board/cursor state (`disconnect()` clears
  board/cursor/endpoint/scope); board switch always opens a FRESH tail.

### Sync semantics (mobile `KanbanSyncCoordinator.kt`)

- Status set: `Live` / `Polling(lastSyncEpoch)` / `AuthFailed` /
  `BoardUnavailable` / `Disconnected`; `connect()` no-ops when the same
  board + scope is already `Live` (`:56`).
- SNAPSHOT FIRST (#1557): a board entry does
  `getBoard(board)` and only a SUCCESSFUL snapshot establishes the tail
  subscription with `latestEventId` as the cursor; a failed/absent cursor
  answer drops to `Polling` + one reload (`:72-87`) — a failed snapshot
  never opens a socket.
- Events → debounced reload 250 ms (cancel + relaunch per batch — a
  burst coalesces into ONE reload); status mapping: CONNECTED → Live,
  DISCONNECTED → Polling, AUTH_FAILED → AuthFailed, BOARD_UNAVAILABLE →
  BoardUnavailable (`:112-131`).
- Backstop: `startVisiblePolling` ticks every 60 s and calls the poll
  callback ONLY while the status is not `Live`; the tick itself flips the
  status to `Polling(now)` (`:135-151`).
- Nudge: `scheduleNudge(board)` debounces 400 ms (cancel + relaunch) and
  POSTs `api/plugins/kanban/dispatch` once per settled window (`:158-168`
  + `KanbanDispatcherNudger.kt`).
- FACT: the coordinator is NOT wired into mobile's shipping board screen —
  it has only its own unit test (`KanbanSyncCoordinatorTest.kt`); the
  shipping `KanbanViewModel` drives `KanbanEventsClient` directly with an
  `isLive` boolean and NO backstop poll. The desktop locks the
  COORDINATOR's semantics (the E2.4 card mandates them: sync-status
  surface + 60 s backstop), a deliberate desktop superset, not a
  regression.

### Boards + board load (mobile `KanbanViewModel.kt`)

- `loadBoards()` loads the boards list (include_archived=false) and
  PREFETCHES the previously selected board's snapshot in parallel
  (`:228-241`); target chain: previouslySelectedId → the response's
  `current` → id `"default"` (ignore case) → first board (`:246-250`);
  the selection persists per endpoint in the preferences store.
- Only a first (content-less) load shows the loading spinner; a reload
  over existing content stays silent (`:220-222`); list failure copies
  "Failed to load Kanban boards: <msg>".
- `selectBoard()`: bump the load generation, `selectedBoard = board`,
  setLoading, load the board snapshot, then `connectEvents` (`:293-313`).
- `connectEvents` no-op gate: same board + endpoint + load generation and
  already Live → nothing (`:1041-1047`); it also refuses when the load
  generation is stale or the snapshot has not landed
  (`latestBoardCursor ?: return`, `:1054`).
- `reloadBoardSilently()` (the debounced event reload, no spinner):
  re-fetches the board and — IMPORTANT — updates the cursor state to the
  fresh snapshot's `latestEventId` on every successful reload
  (`:1124-1130`). A failed reload changes NOTHING (rows/cursor kept).
- Board-unavailable reconcile (`:1073-1099`): after 1008 the engine
  re-reads the boards list; if the board is STILL listed it is left
  alone (never reconnect into the same close); if gone, fall back
  current → "default" → first, or clear to the no-boards state; the
  mobile toast copy ("Board … is no longer available") surfaces as an
  error line on the desktop (no toast host).

### Board screen chrome (mobile `KanbanScreen.kt` + helpers)

- Board switcher = scrollable tab row of boards rendered by
  `displayName`; columns render left-to-right (LazyRow, 280 dp wide
  columns) in wire order (`:466-548`); `tasksByColumn` re-groups the
  FLAT task list by `status.lowercase()` per column name (`:153-156`)
  — desktop snapshot re-groups the same way (status decides the column).
- Status tone map (card + column, `KanbanTaskCard.kt:57-64`): ready →
  info, running → success, blocked → error, review → warning, done →
  success, else outline/neutral.
- Column header "Name (count)" (first char uppercased) + collapse
  affordance; collapsed rail = status dot + count + first-3-uppercase
  label expand affordance (`:558-636`). Collapse rule
  (`KanbanColumnCollapseHelper`): an explicit override wins, else an
  EMPTY column auto-collapses only when the board has work elsewhere
  (`boardHasWork && count == 0`). Collapsed state is session-only
  (never persisted — the prefs store persists only selected board /
  view mode / includeArchived / groupRunning).
- Card (mobile `KanbanTaskCard.kt`): status dot + UPPERCASE status,
  `#<id minus t_ prefix, 6 chars>` monospace, title (2-line elide),
  summary = `latestSummary ?: body` (2-line elide), assignee, priority
  `> 0` in the warning tone, progress `done/total`, comment count,
  links (parents+children), warnings count in the error tone. Mobile's
  runtime arc cue (RUNNING `· <elapsed>` / `· STALE` / `· WON'T RUN`
  from `KanbanRuntimeState.arcState`/`formatElapsed` with a 5 s tick +
  the QUEUED "(Default)" assignee display) is a DELTA: no ticking clock
  and no orchestration default-assignee in the view-only card.
- Copy: title "Kanban Board"; empty states "No boards found." / "No
  columns found for this board." / "No tasks"; pill "Live"/"Offline"
  (`strings.xml:455-476`).
- The sync-status surface: mobile shows ONLY the two-state pill; the
  desktop chip renders the full coordinator status (Live / Polling /
  Auth failed / Board unavailable / Offline) — the E2.4 card mandates
  the coordinator status set.

### Out of MVP scope (recorded deltas; card mandates)

- Board management: create/rename/settings/archive/delete/export/import
  (mobile board menu), orchestration dialog, profiles/projects panels.
- Task mutations: create/detail/actions/move/unblock (E2.5's card is
  task detail + unblock + comment; nothing else), multi-select, bulk
  ops, the runtime arc cue.
- Filters: the search bar, the filter sheet (assignee/tenant/
  includeArchived/groupRunning) and workflow-template/currentStepKey
  filters (`KanbanViewModel.setWorkflowFilters`/`filterKanbanTasks`) —
  the isolated dashboard's own board does not exercise them; the engine
  calls `get_kanban_board` with `include_archived=false` ALWAYS and
  tenant/workflow_template_id/current_step_key ALWAYS None (the E2.1
  client keeps the typed params for a later card).
- Nudge trigger: mobile nudges after every successful task mutation
  (`KanbanRepository.kt:281-384,466` — create/update/delete/bulk/
  reassign/reclaim/terminate). A view-only card makes NO mutations, so
  the desktop ships the engine op (400 ms debounce, wire-tested) for
  E2.5's action cards to trigger exactly like mobile's updateTask →
  nudge; no user-visible nudge control in the board screen.
- Persistence: the selected-board memory and collapse overrides are
  ENGINE state per session (mobile persists the selected board in the
  preferences store); a disk-backed store is a delta (the app has no
  prefs table in hermes-store yet).

### Desktop decisions locked for E2.4

- Files: Qt-free engine `crates/hermes-app/src/kanban.rs` (pure display
  core: cursor math + debouncers + collapse + snapshot builder + the
  sync-coordinator port + fixture) and the events-socket client as the
  NEW small module `crates/hermes-app/src/kanban_events.rs` (mobile
  `KanbanEventsClient` port — a plain tungstenite socket with the T5
  per-attempt credential re-acquisition; NOT the JSON-RPC `WsClient`
  channel; tokio-tungstenite rides hermes-proto's version line so the
  app crate adds the dependency directly). Bridge:
  `crates/hermes-app/src/kanban_bridge.rs` (parallel QStringList
  properties, ONE notify).
- Transports: ONE `RestClient` for `api/plugins/kanban/*` (the cron
  engine's activation arm: token → SPA mint first + stored fallback,
  ticket → cookie-only, stale → `AUTH_STALE_MESSAGE` + `error_auth_stale`
  flag; re-activation rebuilds it — cron delta parity) + the events
  socket client (per-attempt `WireAuth` copy). NO JSON-RPC ws: kanban
  has no `*.changed` broadcast on the gateway socket — its live channel
  IS the events WS.
- Engine state machine = the coordinator port: snapshot-first
  (#1557), debounced reload (trailing 250 ms, exactly ONE reload per
  settled burst), 60 s backstop tick gated by `status != Live` (the
  REAL interval task runs every 60 s; the fixture smoke drives the tick
  handler directly), 400 ms nudge debounce, reload success refreshes
  the cursor, 1008 → BoardUnavailable + reconcile + no reconnect, and
  board switch = fresh snapshot + fresh tail with the new board's
  `latestEventId`.
- URL building: proto `ws::url` gains an ADDITIVE
  `build_ws_url_with_params` (+ `ws_query_encode`) so the events-socket
  handshake can carry board/since pairs with the SAME one encoder rule;
  the REST surface and drift tests are untouched.
- Events client statuses = mobile's four (`Connected`, `Disconnected`,
  `AuthFailed`, `BoardUnavailable`); a credential `Rejected`
  (unparseable/other-4xx mint) idles in `Disconnected` without auto
  retry (T5 policy; backstop polling owns freshness in that state).
- Snapshot = parallel QStringList rows: boards (ids/labels/selected),
  columns (names/status slots/starts/counts/collapsed), the flat
  VISIBLE card list (the engine applies collapse before flattening so a
  middle collapsed column hides its own cards only), sync
  status/slot, loading/error (+auth-stale), refresh_seq.
- Fixture legs (`--kanbansmoke`, registered AFTER `--cronsmoke` in the
  smoke gate): canned boards + board A/B snapshots + canned event
  batches + canned 1008 — proves: snapshot render (every card field),
  3-batch burst → EXACTLY ONE debounced re-fetch, 1008 →
  BoardUnavailable with no reconnect and event pushes ignored,
  backstop tick reloads only while NOT Live, board switch re-tails
  with the fresh cursor (asserted via a fixture-only debug tail-state
  string carrying `board/since/gen`). Real-socket wire tests live in
  `kanban_events.rs`/engine test mods (tokio-tungstenite accept server
  + wiremock — cron.rs wire-test precedent): exact handshake
  path+query shape, batch → exactly one `GET /api/plugins/kanban/board`
  reload, reconnect resumes with the ADVANCED cursor, nudge burst →
  exactly one dispatch POST.

## Cron editor (E2.3 — decisions before code, 2026-10-14)

Traced mobile sources (read-only): `ui/cron/CronJobsViewModel.kt`
(`CronJobEditorState` 47-95, `openNewJobDialog` 281-293, `loadEditorBlueprints`
295-320, `loadDeliveryTargets` 322-335, `openEditJobDialog` 337-406,
`closeEditor` 408-410, `selectBlueprint` 412-427, `updateBlueprintValue`
429-442, `updateEditorField` 444-456 + `applyFieldChange` 609-642,
`saveEditor` 458-526, `createNewJobWithMonitor` 532-581, `extractScheduleString`
594-601, `parseLines` 603-608, `toggleRunContinuity` 644-654,
`toggleNoAgent` 656-672, `setMonitorMode` 674-691, `editorMonitorUpdates`
693-702), `ui/cron/CronJobsScreen.kt` (`CronJobEditorDialog` 379-692 incl.
`hasChanges` 391-396 + discard confirm 405-412/670-691,
`MonitorModeSection` 694-756, `BlueprintStartFromDropdown` 782-833,
`BlueprintSlotField` 835-890, `DeliverField` 892-952, and the create
affordances — header icon-button 103 + empty-state action 129),
`data/model/CronJobRequests.kt`, `data/model/CronBlueprint.kt`,
`data/model/CronJob.kt`, `ui/cron/CronJobsViewModelTest.kt`, and
`res/values/strings.xml` (`cron_edit_*` 1281-1316, `cron_discard_*`
1315-1316). One bullet per fact; the E2.2 card's recorded deltas for the
editor (empty-state create affordance, row Edit, RunDetailsDialog) are
resolved here where the card ports them.

### Editor state + field semantics (mobile `CronJobEditorState`)

- State fields (47-95): `isOpen/isNew/jobId/isLoading/isSaving/toastMessage`,
  the string form fields `name, schedule, prompt, deliver(def "local"),
  skills(text, one skill per line), model, provider, base_url, script,
  workdir`, `enabled (def true)`, `no_agent (def false)`, `runContinuity
  (def false)`, `monitorMode "off"|"script"|"url"` + `monitor_script` +
  `monitor_url`, then the blueprint path `blueprints, deliveryTargets,
  selectedBlueprintKey, blueprintValues`. Desktop mirror `CronEditorState`;
  `enabled` carries NO form control and NO wire key (two traced facts:
  the mobile dialog renders no enabled toggle — grep of the editor form —
  and neither `CreateCronJobRequest` nor the PUT updates map ever carries
  `enabled`; the field is state-only, engine-carried for parity).
- Delivery options (85-94, ported verbatim): `origin` FIRST, then the
  delivery targets' ids in the targets order, then `local` appended
  ONLY when no target id is `local`. Display names (mobile
  `DeliverField.displayNames` 909-910): target `name` (blank → its id),
  plus the fixed `"origin"` → `"origin"`; an id with no target entry
  (e.g. `local` when the targets endpoint lacked it) displays raw.
- Delivery targets come from `GET api/cron/delivery-targets`
  (`loadDeliveryTargets`, called on EVERY editor open — new 292 AND edit
  405). Failure is SILENT (322-335): the picker falls back to origin/local
  and the editor keeps working. This card lands the endpoint on the REST
  client (the E2.1 recorded delta resolves here — one GET + the
  `DeliveryTarget{id, name, home_target_set, home_env_var}` model port).
- Blueprints come from `GET api/cron/blueprints` on NEW opens ONLY
  (`openNewJobDialog` 291); an edit-open never loads them (picker hidden —
  483 `state.isNew && state.blueprints.isNotEmpty()`). Blueprint failure
  surfaces editor copy `Failed to load blueprints: <err>` (309-317) while
  the editor stays open with an empty catalog.
- Edit-open prefill (`openEditJobDialog` 337-406): open with
  `isLoading=true` then `GET api/cron/jobs/{id}`; on success populate —
  `name`, `schedule = extractScheduleString(job)` (594-601: primitive →
  its content; object → `["value"]` content first, FALLBACK
  `job.scheduleText` = `["display"]` → `schedule_display` → ""; else
  `scheduleText`), `prompt ?: ""`, `deliver ?: "local"`, skills joined "\n"
  (the `parseLines` inverse — `joinToString("\n")`), `model/provider/
  base_url/script/workdir orEmpty`, `enabled ?: true`, `no_agent ?: false`,
  `runContinuity = context_from?.contains("self")`, monitor mode —
  `monitor_script` non-blank → "script", else `monitor_url` non-blank →
  "url", else "off" (378-382) — and both monitor source fields verbatim.
  Failure (390-403): the editor STAYS OPEN showing only the title + job id
  + copy `Failed to load job: <err>` — no save affordance race (the form
  fields stay blank; save would PUT an empty schedule → the backend owns
  the rejection; traced as-is).
- Field changes (`applyFieldChange` 609-642): the named string fields map
  1:1; `run_continuity` parses a boolean from the string; the monitor pair
  enforce exclusivity as FIELD BEHAVIOUR — entering a non-blank
  `monitor_script` clears `monitor_url`, and vice versa (637-639) (the
  backend invariant `monitor_script XOR monitor_url` mirrored client-side).
- `setMonitorMode` (674-691): `"script"` keeps `monitor_script` and clears
  `monitor_url`; `"url"` keeps `monitor_url` clears `monitor_script`;
  `"off"` clears BOTH. Mode switches never keep the other source.
- `toggleNoAgent` (656-672): flipping no_agent ON (old false) clears the
  whole monitor section (`monitorMode→"off"`, both sources) — the backend
  rejects monitor + no_agent together (`cron/jobs.py
  _validate_job_mode_invariants`); flipping OFF leaves it alone.
- The form (mobile editor 498-661): in blueprint mode (412-427
  `selectedBlueprint != null`) ONLY the blueprint's typed slots render —
  `BlueprintSlotField`: the slot named `deliver` renders the DELIVERY
  picker; `type == "enum" | "weekdays"` renders an options dropdown;
  anything else a single-line text field with placeholder `HH:MM` when
  `type == "time"` and the field's `help` as supporting text (863-888).
  Blueprint slot values seed from `selectBlueprint` — every field's
  `defaultText` = `(default as? JsonPrimitive)?.content ?: ""` (Kotlin
  `CronBlueprintField.defaultText`: a JSON primitive's STRING CONTENT — a
  numeric default `3` yields `"3"`, `true` yields `"true"`, non-primitive
  JSON yields "") — and `updateBlueprintValue(name, value)` edits one
  slot. Blank mode renders the full field list: name, schedule
  (placeholder "e.g. 0 9 * * * or every 2h"), prompt (monospace,
  multi-line), delivery, skills ("One per line"), model, provider,
  base URL, script, work directory, the no-agent checkbox ("No agent
  (script-only)"), the run-continuity checkbox + hint, and the monitor
  section.
- Run continuity (627-649, 67-70): the checkbox injects the job's own
  previous output into each run via `context_from:["self"]` (backend cron
  self-continuity, recurring jobs). Wire rules differ per verb: CREATE
  sends `context_from: ["self"]` when on, omits the key when off (mobile
  default-null semantics); PUT ALWAYS sends it — `["self"]` on, explicit
  `null` off (clears).
- Monitor fields on CREATE (mobile doc, `CronJobRequests.kt` 21-24 + VM
  532-581): the backend REST create model DROPS them silently → mobile
  POSTs, then applies `monitor_script`/`monitor_url` (the non-blank
  fields, TRIMMED — `editorMonitorUpdates` 693-702) via a follow-up
  `PUT updates` of the created id; if that PUT fails the just-created job
  is DELETED (rollback — "a half-configured job is worse than no job") and
  the PUT error surfaces. No monitor fields → no follow-up PUT.

### Save dispatch + validation (mobile `saveEditor` 458-526)

- The single traced VALIDATION gate (459-463): when no blueprint is
  selected (`selectedBlueprintKey == null`) and `schedule` is blank →
  copy "Schedule is required", NO network call, the editor stays open.
  Blueprint mode is EXEMPT (the backend renders prompt+schedule from the
  filled values). There is no other client validation (no url/schedule
  syntax checks).
- Dispatch: `isNew && selectedBlueprintKey != null` → `POST
  api/cron/blueprints/instantiate` `{"blueprint": <key>, "values": <the
  FULL slot map>}` (every field's current value, seeded defaults included
  — the mobile test asserts exactly the seeded map); `isNew` → create
  (below); else `PUT api/cron/jobs/{id}` with `{"updates": {...}}`.
- The PUT updates map (481-499, EXACT key set): `name` ONLY when
  non-empty; `schedule`, `prompt`, `deliver` ALWAYS (even empty strings);
  `skills` ALWAYS the parsed line array (blank → `[]`); `model`,
  `provider`, `base_url`, `script`, `workdir` — blank → explicit `null`
  (clears the backend field); `no_agent` ALWAYS the boolean;
  `context_from` `["self"]` when continuity else null;
  `monitor_script`/`monitor_url` — blank → null (Kotlin comment: "empty
  string or null both mean clear the field"). The `enabled` toggle is NOT
  part of this editor surface (see the state bullet).
- The CREATE body (542-563 `CreateCronJobRequest` with mobile kotlinx
  `encodeDefaults = false`): `schedule` ALWAYS; `name`/`prompt` omitted
  when empty (default `""`); `deliver` omitted when equal to the default
  `"local"`; `skills` ALWAYS the parsed array (an empty array is
  non-default on mobile and rides the wire); `model/provider/base_url/
  script/workdir` omitted when blank; `no_agent` omitted unless `true`;
  `context_from` `["self"]` when continuity on; `repeat` never set by
  the mobile editor; monitor pair omitted unless non-blank. Desktop
  `CreateCronJobRequest` (proto E2.1) mirrors this by deciding
  `Option::Some/None` per field at save time (the proto's skip
  predicates handle `no_agent`).
- Outcome (507-524): SUCCESS → close the editor AND `loadCronJobs(
  forceRefresh = true)` (desktop: close + the E2.2 re-list op — one
  REST GET, no parallel writer, locked decision 2); FAILURE → `isSaving =
  false`, copy `Failed to save: <err>`, the editor STAYS OPEN, the row
  list is untouched (fails keep the prior list — locked decision 2).
- `hasChanges` + discard confirm (391-412, 670-691): the dialog's
  close/back asks "Discard changes?" / "You have unsaved changes. Discard
  them?" (Cancel/Discard) ONLY when `hasChanges && !isNew` — new jobs
  close without confirmation; a NEW job WITH changes also closes
  directly. `hasChanges` = any of `name/schedule/prompt/skills/
  monitor_script/monitor_url` non-empty OR `monitorMode != "off"` — an
  EDIT of a job with any prefilled field therefore always "has changes"
  and always asks (mobile quirk, ported verbatim).

### Desktop shapes (locked decisions applied)

- The editor is an IN-SCREEN overlay of `CronScreen.qml` (locked decision
  1): scrim + centered panel, the delete-confirm dialog's sibling shape;
  NO new screens-table entry, no new shell shortcuts (locked decision 3 —
  the New-job/Edit affordances are plain page buttons).
- Create affordances restored for the editor (E2.2's two deltas resolve):
  the header gains a "New job" ToolButton (mobile 103) and the empty
  state gains its create action (mobile 129; actionLabel "New job").
- Editor failure surfaces: the validation copy shows INLINE under the
  schedule field (per-field, card requirement; mobile shows it as the
  editor toast — same copy); load/save failures show in the editor footer
  (error role). Toasts stay dropped (E2.2 decision); nothing auto-clears —
  field/blueprint changes clear the copy (`updateEditorField`/
  `selectBlueprint`/`updateBlueprintValue` set `toastMessage = null`,
  mobile parity 423/437/451).
- The deliver COMBO (editable `ExposedDropdownMenuBox`) translates to a
  text field + option-chip row (the desktop shape keeps the mobile
  semantics: picking fills the field, typed text keeps the free-text
  form `telegram:chat_id`); blueprint enum slots stay a real ComboBox
  (non-editable on both). UI-shape delta, engine semantics identical
  (`setEditorField("deliver", value)`).
- Monitor mode = a non-editable ComboBox (Off/Script/URL —
  `MonitorModeSection` 694-756 port): disabled while `no_agent` (the
  exclusion "warning" is behavioral — typing one source clears the other,
  mode switches clear the other source, no-agent clears the section; the
  section always carries the hint copy "Agent runs only when the source
  output changes").
- All editor state reaches QML through ONE `CronSnapshot` extension
  behind the shared `notify = cron_changed` (locked bridge pattern); the
  engine field ops (`setEditorField/setMonitorMode/toggleNoAgent/
  toggleRunContinuity/selectBlueprint/setBlueprintValue`) are engine
  invokables — the QML form is dumb. Save stays `saveEditor()`.
- The saving indicator: the engine flushes the `isSaving` snapshot BEFORE
  the fetches (double-flush, chat-engine precedent) so the Save button
  disables mid-flight; the pump collapses the rest. A double-tap can
  still queue two save ops before the pump lands (E2.2 quick-action
  parity, accepted — the backend would create two jobs; mobile's
  dialog-save disables the same race AFTER the state round-trips).
- Editor + fixture: `--cronsmoke` fixture serves canned blueprints
  (mobile test's `morning-brief`: time "time" default "08:00" + deliver
  enum default "origin", options origin/local/telegram) + canned targets
  (`local` "Local (save only)", `telegram` "Telegram" → options
  `origin, local, telegram`), a canned prefilled edit job, canned
  create/PUT/instantiate SUCCESS that mutates the canned list (the
  re-list provably reflects the save), canned failures for the save path
  (fx-fail ids), and a fixture-only `debugSaveWire` property: the JSON of
  the LAST save-shaped call (create POST / updates PUT / instantiate
  POST) so the smoke asserts the EXACT body (keys serialize sorted —
  serde_json BTreeMap backing). Validation gate asserts the wire log
  stays EMPTY and the re-list never fires.

### Recorded deltas (not silently dropped)

- `enabled`: state-carried, never editable, never on the wire (mobile
  parity — the field exists for backend-compat reads only).
- The deliver combo's editable-dropdown chrome is a text field + chips
  (above); the blueprint enum combo shows an empty selection when the
  value is outside `options` (mobile shows the raw value — cosmetic).
- Blueprint `schedule_human`/`command`/`app_url`, field `optional`/
  `strict` ride the proto models but have NO editor UI (mobile does not
  use them in the dialog either).
- The mobile `rememberSyncedTextFieldState` per-field sync plumbing is
  QML's native two-way binding here (no desktop equivalent needed).
- The editor's own ws/REST failure paths reuse the typed `RestError`
  copy ("HTTP <code>: <detail>") like the list/actions — not mobile's
  bare detail string (mobile `mapHttpError` flattens; the desktop keeps
  the typed prefix, consistent with E2.2's action_error leg).

## Kanban task detail + unblock (E2.5 — decisions before code, 2026-10-14)

Traced mobile sources (`../hermes_mobile/…`, read-only): `ui/kanban/KanbanViewModel.kt`
(action enum + gate table + `moveTask`), `ui/kanban/KanbanTaskScreen.kt`
(detail tabs, composer, event timeline), `ui/kanban/KanbanEventFormatter.kt`,
`data/model/KanbanTaskModels.kt`, plus the SERVER truth for the block fields:
`hermes_cli/kanban_db.py` + `plugins/kanban/dashboard/plugin_api.py` (installed
gateway `~/.hermes/hermes-agent`) and the reference dashboard TS
(`apps/desktop/src/plugins/kanban/{types,drawer,board,i18n}.tsx?`).

### The block fields — where the human question LIVES (server trace)

- The task JSON (board AND detail; server `_task_dict` =
  `asdict(kanban_db.Task)`) carries `block_kind` (`VALID_BLOCK_KINDS`
  `dependency|needs_input|capability|transient`; NULL on legacy un-typed
  blocks) and `block_recurrences` (int, 0 on legacy). Deliberately KEPT across
  unblock (kanban_db.py:3600 — only `complete_task` clears them), so the UI
  renders the kind as CURRENT only while `status == "blocked"` (reference
  drawer.tsx:1110-1124, #124391).
- There is NO `block_reason` string field on any task payload. `block_reason`
  exists as a PATCH-body member only (`UpdateTaskBody`, consumed just by the
  server's `blocked`/`scheduled` transitions — plugin_api.py:597-598; the DB
  has no block_reason column).
- The detail response's `links` pair carries the id lists (`_links_for`) —
  the meta row counts THEM (parents+children ids), not the card-level
  `link_counts` pair (a board-response field the detail task dict lacks).
- The answer-able TEXT (the human question) rides the `blocked` task EVENT's
  payload: `{"reason": "...", "kind": ..., "recurrences": n,
  "source_status": ...}` (`_route_block` → `_append_event(kind="blocked",
  payload, run_id)`; routed variants: `dependency_wait` lands in `todo` (never
  human-unblockable — it re-promotes itself), `block_loop_detected` parks in
  `triage`; scheduled blocks append a `scheduled` event with the same
  reason-payload shape). `block_task` also writes the reason into the
  synthesized run's summary (`_end_or_synthesize_run(summary=reason)`).
- Legacy/classified-in-place blocks may carry `reason: null` in the event
  payload. Desktop lead block then falls back: the newest
  `block_loop_detected`/`dependency_wait` reason → else the `block_kind`-chip
  copy is all that shows (no invented text). `last_failure_error` stays a
  separate meta row (crash evidence, NOT the human question — the TS drawer
  renders it outside the block row too).
- UNBLOCK appends an event kind `"unblocked"` with payload
  `{"status": new_status, "resume_status": resume_status}` — payload None
  when the task simply lands back `ready` (kanban_db.py:3610-3614). The
  formatter renders "Unblocked (Status)" with a payload status, "Unblocked"
  without.

### Transition gate table (`kanbanActionsForStatus` verbatim; KanbanViewModel.kt:92-163)

- `KanbanTaskAction(targetStatus, needsConfirm, needsSummary)`:
  `TRIAGE("triage")`, `READY("ready")`, `UNBLOCK("ready")`,
  `BLOCK("blocked", confirm)`, `COMPLETE("done", confirm, summary)`,
  `ARCHIVE("archived", confirm)`.
- Per status: `triage` → READY, ARCHIVE; `todo` → TRIAGE, READY, ARCHIVE;
  `scheduled` → TRIAGE, READY, ARCHIVE; `ready` → TRIAGE, BLOCK, COMPLETE,
  ARCHIVE; `running` → TRIAGE, READY, BLOCK, COMPLETE, ARCHIVE;
  `blocked` → TRIAGE, UNBLOCK, COMPLETE, ARCHIVE; `review` → TRIAGE, READY,
  ARCHIVE; `done` → TRIAGE, READY, ARCHIVE; `archived` → TRIAGE, READY;
  anything else → none. (No action ever targets `running` — dispatcher-only —
  or `review`; the backend refuses unknown moves with 400, refusals-on-parents
  with 409.)
- `Complete` is CONFIRM + SUMMARY gated (summary collected in a dialog, blank
  → cannot proceed; mobile CompleteTaskDialog); `Block`/`Archive` are CONFIRM
  gated; `Triage`/`Ready`/`Unblock` fire directly. Desktop keeps the same
  dialog gates in the detail page.

### Mutation wire shapes (mobile `moveTask` 899-987 + comment op)

- Any gated action = `PATCH api/plugins/kanban/tasks/{id}` with body
  `UpdateTaskBody{status: target}`; when `needsSummary && summary non-blank`
  the body grows `summary` AND `result` set to the SAME string; unset members
  never serialize (`encodeDefaults=false`; E2.1's
  `update_task_body_serializes_only_set_members` pins it). UNBLOCK is exactly
  `{"status": "ready"}` — the answer text rides a COMMENT, not the patch.
- Comment = `POST …/tasks/{id}/comments` `{"body": text, "author":
  "desktop"}` (E2.1 client; mobile author `"mobile"`). On SUCCESS mobile
  re-fetches the detail (`loadTask`, KanbanTaskViewModel 489-518) — the new
  comment row arrives via the fresh detail fetch, never local patching.
- Nudge: mobile's REPOSITORY nudges after every successful task MUTATION
  (`KanbanRepository.kt:293-304` updateTask → `nudger.scheduleNudge`) — but
  NOT after `addComment` (330-344 plain). `scheduleNudge` = cancel + relaunch
  delay(400 ms) → `POST api/plugins/kanban/dispatch` per board
  (`KanbanDispatcherNudger`, `KanbanSyncCoordinator.kt:158-172`). Desktop:
  E2.4's engine `nudge()` op (same 400 ms Debounced) arms after every
  successful action PATCH; comment-submit arms nothing. DECISION recorded
  (the card left it open: yes, nudge after unblock — mobile parity).
- Failure: `RestError::Http{code:409}` carries the blocking-parent detail
  ("Cannot move to 'ready': blocked by parent(s) not done — …",
  plugin_api.py:651-656) — the desktop surfaces it on the DETAIL error row
  (no optimistic move to revert: the detail state comes from the last fetch;
  the failed action leaves everything as-is and the error text explains).

### Detail surface (mobile KanbanTaskScreen + TS drawer mapping)

- Mobile fields: title + `#shortid • board` header; tabs Overview /
  Discussion / Runs / Activity / Files. MVP desktop renders on ONE drill-in
  page: question lead (blocked), meta rows, body, result/latest summary,
  comments + composer, event timeline, log expander, gated action buttons.
  `runs` decode lives in the typed models; a RUNS section stays a delta
  (runs inspect/terminate are out of MVP — E2.1 notes).
- The desktop kanban detail's data source: E2.1's typed `get_task`
  (`KanbanTaskDetailResponse`) — comments/events render from THIS fetch
  only, never the board snapshot's vectors.
- Task log: `get_task_log` tail 16384 → an expandable monospace tail box
  (E1.3 ProcessesPanel output-tail pattern; read-only here). `exists=false`
  shows the empty-state line; `truncated` noted in the box header; the fetch
  is DEFERRED to a `TaskLog` op the expander triggers (mobile fetches on its
  Activity tab entry).
- Action labels (mobile): Triage / Ready / Unblock / Block / Complete /
  Archive; confirm copy: "Mark this task as blocked? The worker's claim is
  released." / "Complete this task? The worker's claim is released." /
  "Archive this task? It disappears from the default board view." Complete
  dialog: heading "Complete task", field placeholder "Completion summary",
  hint "Stored as the task result".

### Desktop decisions locked for E2.5

- Drill-in page INSIDE the kanban surface: an inner StackView push owned by
  the kanban page (NOT the SCREENS table — stays at 6; no
  shortcuts.rs/shell.rs placement). Esc / the Back affordance pops to the
  board; the page never navigates the registry.
- Engine ops (kanban.rs): `Open{task_id}` (typed `get_task` + formatter),
  `CloseDetail`, `SubmitComment{text}` (comment POST then detail re-fetch),
  `ApplyAnswer{text}` (comment POST then UNBLOCK `{"status": "ready"}` — the
  needs-input FIRST-CLASS flow; one op so the comment+unblock pair reads as
  one user action), `ApplyAction{action, summary}` (gate-checked PURE fn →
  PATCH; a gate refusal marks the detail error row, never the wire),
  `TaskLog` (deferred fetch for the expander). Every successful action PATCH
  re-snapshots the board (E2.4 reload path — ONE writer to board state) AND
  re-fetches the detail (the status changed → next gate set), then arms the
  nudge (400 ms). A successful comment re-fetches ONLY the detail (mobile
  parity — no board reload, no nudge).
- `block_reason` composition = pure fn `blocked_question(events)`: the
  NEWEST event whose kind is `blocked` / `block_loop_detected` /
  `dependency_wait` carrying a non-null string `reason` wins (events come
  oldest→newest server-side).
- Event formatter port = the mobile KanbanEventFormatter SUBSET with mobile
  copy: created (in X/by Y), moved to X (+Parent X reopened / reason),
  assigned to X / Unassigned, comment by X, claimed (review vs worker),
  worker started (+PID), completed, Blocked (+reason), Unblocked(+status),
  reclaimed (+reason), specified, promoted to ready, scheduled (+reason),
  archived, priority set to N; unknown kinds → Title-Case label +
  primitive-payload "k=v" joins.
- Bridge: detail fields as QString properties ("" hides), comments and
  events as parallel QStringList vectors, the per-status action rows as
  parallel vectors (label + needsConfirm + needsSummary), fixture-wire debug
  strings (`actionWire` = the exact LAST action-PATCH body JSON,
  `commentWire` = the exact LAST comment-POST body — E2.3 `save_wire`
  pattern; both "" outside the fixture).
- Fixture legs (`--kanbansmoke` extension): canned detail for the blocked
  fixture card t_k5 (block_kind needs_input, block_recurrences 2, blocked
  event WITH reason + an earlier unblocked event, comments, canned log) plus
  details for the other canned cards; fixture mutations record the wire
  body, mutate the canned snapshot (t_k5 status flips ready — the board
  re-snapshot provably reflects the UNBLOCK), and arm the nudge. Smoke legs:
  lead question display, meta rows, comment exact wire shape, Answer&unblock
  exact pair + PATCH body field-for-field, gate table hides illegal buttons
  per status (blocked/ready/running/todo/done), Complete demands the summary
  dialog (empty summary never PATCHes), Block/Archive confirm dialogs, log
  expander, Esc pops to board, board re-snapshot + nudge after mutation.

### Out of MVP scope this card (recorded deltas; card mandates)

- Reassign/reclaim/specify/attach (upload/list/download/delete), task
  CREATE/delete, description/body EDITING (mobile's editable Section — the
  desktop renders the body read-only), runs inspect + terminate, the mobile
  Files tab / attachment UI, links panel beyond the meta counts, "note &
  requeue" (reclaim op, E2.1 scope), and everything bulk.
- The TS reference's diagnostics Callout cards render no desktop rows yet
  (the diagnostics decode + the warnings count already exist card-side from
  E2.4's card views; a diagnostics panel is a later card).

### Runtime facts pinned while landing (E2.5, 2026-10-14)

- StackView push FORMS on this Qt: the object form
  (`push({item: …, properties: …})`) silently fails to push (depth
  unchanged, no error printed anywhere); a REQUIRED property on the pushed
  root additionally rejects the initial-property application so the
  incubated item is destroyed right after entering ("bare" push drops
  within one tick). The two-arg form `push(component, {properties})` is
  the reliable one; KanbanTaskDetail takes `taskId` as a plain property
  (set before Component.onCompleted) and the push carries DATA only.
- backRequested wiring rides `Connections { target: drill.currentItem }`
  on the screen — a function-valued signal-handler member inside push
  properties is not something this Qt accepts reliably.
- A StackView can never pop its ONLY item (`pop()` no-ops at depth 1), so
  the board is the stack's BASE (`initialItem: boardPage`): the detail
  pushes depth 1→2, Esc pops 2→1, and the detail page paints its own
  opaque background over the board that stays beneath it in the stack.
- OFFSCREEN determinism: the drill-in runs ZERO-LENGTH transitions — under
  an invisible window enter animations never deliver frames and the stack
  stays in-flight; the desktop drill-in is deliberately static (recorded).
- The board is a LANE view (tasks render only in their matching status
  lane — the KanbanStatusConstraints port), so the fixture's status
  override must complete the lane move (`fixture_board_response` pulls the
  overridden row into the target lane); a status-mismatched row is
  silently filtered from the flat card view.
- Comment POST wire: `json!({"body": …, "author": "desktop"})` serializes
  ALPHABETICALLY (serde_json BTreeMap without preserve_order) —
  `{"author":"desktop","body":…}` is the real wire shape; the E2.1 rest
  client and the E2.5 fixture record byte-identical bodies.

## E2 integration pass (E2.6 — live-dashboard facts, 2026-10-14)

Executed against the dedicated loopback dashboard (`hermes dashboard
--isolated --port 9219 --host 127.0.0.1`, token mode, gate down) through
the hostnet runner (`container/run.sh hostnet env LIVE_GW_URL=…`), the
E1.5 shape. Engine-level legs: `crates/hermes-app/src/cron.rs` +
`crates/hermes-app/src/kanban.rs` (`#[cfg(feature = "live-e2e")]`, env
`LIVE_GW_URL`). All live probes below were hand-written web-socket probes
against the same dashboard; every probe/leg touches only leg-local
scratch state (`e26-live-*` board slugs / job names), hard-deleted at
teardown.

- **Gateway tail registrations lapse on events-idle; delete-closes only
  reach FRESH dials.** Probed: a WS subscriber that had received events
  seconds ago stops receiving close notifications once its events-idle
  window grows (10 s idle → missed; a 2 s-old dial → got it), while
  EVENT delivery on such an aged socket persists (arrivals verified
  after 25 s idle). Client-side pings do NOT keep the registration (a
  pinging client ponged every 15 s still missed the delete-close).
  Consequence: a long-lived tail becomes a zombie `Live` — no
  1008-policy close, no reconcile, and the backstop poll is gated off
  while Live — so the board view silently never updates again. Desktop
  delta (mobile re-tails on lifecycle resumes and never sits open this
  long): the tail RE-SUBSCRIBES every `TAIL_REFRESH_SECS = 30` while
  Connected (`crates/hermes-app/src/kanban_events.rs`): abort + re-dial
  the same board+cursor, status intentionally never leaves Connected
  (the chip never flickers), and the dial replays missed events.
- **Dialing a deleted/nonexistent board answers 101 → immediate close
  1008** (`op=8`, `0x03F0`) — NOT an HTTP handshake error — so the
  periodic refresh of a died board lands deterministically in
  BoardUnavailable → the engine's 1008 reconcile (boards re-read →
  fallback) exactly as the fixture smoke models (`canned 1008`). The
  board DELETE close to a still-fresh subscriber also carries 1008.
- **The dial replays missed events as ONE batched `{cursor, events}`
  envelope from `since`** (probe: 3 task creates before the dial → a
  single frame carrying cursor=3, events=3) — reconnect/refresh is
  lossless, matching the mobile reconnect-cursor contract.
- **The sync chip could go stale between flushes** (live-leg finding,
  invisible to the fixture smoke: canned events always forced their own
  flushes): tail statuses arrive with no other engine work on a quiet
  board, and `handle_tail_status` previously marked dirty only on the
  BoardUnavailable arm. Fix: every tail-status transition marks dirty
  (`crates/hermes-app/src/kanban.rs`); the reconcile keeps its own dirty
  marks.
- **Kanban task create defaults to status `ready`, NOT `todo`** (probe on
  a scratch board; the default-status field is not pinned by any fixture
  the desktop reads). Live board lanes: triage, todo, scheduled, ready,
  running, blocked, review, done. The kanban live leg therefore asserts
  the plugin-created statuses verbatim instead of a hard-coded lane.
- **Board create/delete and task create have no typed proto client
  (E2.1 scope)** — the leg drives them via a scripted curl helper
  (`POST/DELETE api/plugins/kanban/boards`, `POST
  api/plugins/kanban/tasks?board=<slug>`); delete answers
  `{result: {slug, action: "deleted", new_path: ""}, current: …}`.
- **The cron jobs list has no window caps** (no pagination on
  `api/cron/jobs`; every REST cron write broadcasts `cron.changed`), so
  the cron live leg may assert absolute row counts — unlike the sessions
  leg's page-cap discipline (E1.5).
- **Live-leg diagnostics**: `LIVE_TAIL_DEBUG=1` turns on env-gated stderr
  traces in the events client (credential LENGTH only, dial URL path,
  close codes, refreshes — never tokens/headers; the house
  secret-free-logging rule holds). A failed live leg leaves its scratch
  board/jobs behind — clean up by hand (`DELETE …/boards/{slug}?delete=true`)
  before re-running.
- **Live-leg discipline for this card**: re-list/re-fetch deltas are
  asserted RELATIVELY on cron (every cron REST write broadcasts) and
  exactly-once on kanban (debounced reload); engine-level E2E first,
  fixture smokes carry the QML wiring (cronsmoke 40 / kanbansmoke 58);
  see the review handoff for the honest gaps.

## E3 decomposition (D3) — locked decisions + traced facts (2026-10-15)

Traced for the D3 slice from the fixture
(`crates/hermes-proto/tests/fixtures/openrpc.json`, gateway 1.3.2), mobile
`data/remote/HermesApiService.kt` + `data/ws/WsMethods.kt` and the
`ui/{config,keys,model,toolsets,skills,plugins,providers}` view models
(read-only). One bullet per fact.

- **No change-push events exist for the config surfaces**: the fixture's
  `x-notifications` carry NO `config.changed` / `skills.changed` /
  `plugins.changed` / `toolsets.changed` / `env.changed` / `model.changed`
  (the only `*.changed` broadcasts are cron, sessions, platforms, pairing,
  projects, skin, pet). E3 sections are REST manual-refresh with
  post-action re-list; no WS event arms anywhere in E3.
- **Contract-present but mobile-unconsumed methods (pin-only)**: WS
  `config.show`, `reload.env`, `skills.manage`, `skills.reload`,
  `tools.configure`, `tools.list`, `tools.show`, `toolsets.list`,
  `model.save_key`, `model.disconnect`, `profiles.configure`,
  `profiles.list` — no call sites in the mobile config UIs (grep-traced);
  typed only when a desktop card deliberately consumes one (then record
  the delta here). WS `config.get`/`config.set` are already typed (T3)
  and used by the chat-side model switch, not by the config screens.
- **WS methods the mobile config UIs actually consume**: `plugins.manage`
  (plugins settings/inspection, `PluginManageRepository` ←
  `PluginsViewModel:106`) and `model.options` (profile-scoped,
  `ModelOptionsRepository`; REST `GET api/model/options` serves the
  kanban/profile pickers). Both get typed descriptors in E3.
- **E3 desktop shell = ONE settings rail seat** (SCREENS 6 → 7: `settings`,
  Ctrl+7, appended after kanban) + a Rust-owned section registry
  `crates/hermes-app/src/settings_sections.rs`, locked order: config,
  model, toolsets, skills, plugins, providers, keys. One section card per
  surface (own engine+bridge+QML; own per-profile RestClient); ONE
  `--settingssmoke` leg (registered by E3.4) whose per-section checks
  append into `src/settings_smoke.rs` — later cards never grow a screen
  table, add a smoke argv, or edit `container/run.sh` again.
- **REST shapes checked off mobile `HermesApiService.kt`**: `DELETE api/env`
  carries a JSON body (`@HTTP(method="DELETE", hasBody=true)`,
  `:830-833`); `POST api/gateway/restart` REQUIRES JSON `{}` (bodyless
  422s, `:835`); the raw config payload is YAML (`RawConfigResponse.yaml`,
  `UpdateRawConfigRequest.yaml_text`) — never TOML; `GET api/model/info`
  is PUBLIC (no auth, verified on the live gateway by mobile); OAuth
  `expires_at`/`last_refresh` are ISO string OR numeric epoch (mobile
  LenientStringSerializer — tolerate both); `POST
  api/credentials/pool` serializes the key as `api_key` (SerialName on
  `CredentialPoolAddRequest`); the installed-plugins list endpoint is
  `GET api/dashboard/plugins/hub` (getPlugins — the hub path doubles as
  the installed list); the plugin providers write is `PUT
  api/dashboard/plugin-providers`; toolset post-setup progress tails
  `GET api/actions/{name}/status`; `GET api/config` double-signature
  (getSavedConfig with optional `?profile=` + getConfig) = one typed
  method with an optional profile query.
- **Mobile screens NOT ported into E3 (recorded deltas)**:
  `ui/system` beyond the credentials-pool part (its config-migrate
  `POST api/ops/config-migrate`, achievements etc. stay with a possible
  later epilogue), `ui/profiles` (worker-profile soul/description/rename/
  delete — the model card takes only getProfiles/getActiveProfile/
  PUT api/profiles/{name}/model), `ui/plugins` memory-provider detail
  (`api/memory/providers/*`), and the mcp screen's getSavedConfig usage.

## Skills + plugins typed surface (E3.3 — decisions before code, 2026-10-15)

Traced mobile sources (read-only): `data/remote/HermesApiService.kt`
(`:174-367` skills block, `:680-717` plugins block, `:957` hub update,
`:821` env), `data/model/{Skill,ToggleSkillRequest,SaveSkillContentRequest,PluginInfo,ActionResponse}.kt`
(most plugin batch models live in `PluginInfo.kt`), `ui/skills/SkillsViewModel.kt`,
`ui/plugins/PluginsViewModel.kt`, `data/ws/contract/PluginsManageParams.kt`,
`data/ws/{PluginManageModels,PluginManageRepository,PluginRemovalRepository}.kt`,
`data/ws/WsMethods.kt` (allowlist), and the vendored fixture
(`crates/hermes-proto/tests/fixtures/openrpc.json`, `plugins.manage` +
`PluginsManageParams` + `PluginsManageResult` + `PluginsAction`, and the
pin-only presence names). One bullet per fact.

### REST skills (`api/skills*` — mobile `HermesApiService.kt:334-367`, `:174-179`, `:957`; table verbatim)

| Method | Path | Query / body | Response |
|---|---|---|---|
| GET | `api/skills` | — | bare `List<Skill>` |
| PUT | `api/skills/toggle` | `ToggleSkillRequest {name, enabled}` | no content (`Response<Unit>`) |
| GET | `api/skills/content` | query `name` (REQUIRED, `@Query("name")`) | `SkillContentResponse {name, content}` |
| PUT | `api/skills/content` | `SaveSkillContentRequest {name, content}` | no content |
| GET | `api/skills/hub/search` | query `q` (always), `source?`, `limit?` (Int? — mobile UI sends ONLY `q`) | `SkillHubSearchResponse` |
| GET | `api/skills/hub/preview` | query `identifier` | `SkillHubPreviewResponse` |
| GET | `api/skills/hub/scan` | query `identifier` | `SkillScanResponse` |
| POST | `api/skills/hub/install` | `SkillHubInstallRequest {identifier, profile?}` | `ActionResponse` |
| POST | `api/skills/hub/uninstall` | `SkillHubUninstallRequest {name, profile?}` | `ActionResponse` |
| GET | `api/skills/hub/sources` | — | `SkillHubSourcesResponse` |
| POST | `api/skills/hub/update` | body `{}` (mobile `@Body body: Map<String, String> = emptyMap()`) | `ActionResponse` |

- Mobile `SkillsViewModel` call sites: `getSkills` (`loadSkills`),
  `toggleSkill` (optimistic flip + revert, `ToggleSkillRequest(skill.name,
  targetEnabled)`), `getSkillContent(skillName)`/`saveSkillContent` (editor),
  hub `searchSkillsHub(q = query)` (blank query never sends — VM clears locally,
  `:174-175`), `scanHubSkill(identifier)` (`:262`), `previewHubSkill(identifier)`,
  `installHubSkill(SkillHubInstallRequest(identifier))`,
  `uninstallHubSkill(SkillHubUninstallRequest(name))` (profile argument NEVER
  populated on mobile — the struct members stay for the gateways that read
  them), `getSkillHubSources()`, `updateSkillsFromHub()` (`:569-574` — empty
  body). `limit` (`Int?`) is the only non-string query key.
- `Skill` (mobile `data/model/Skill.kt` field-for-field): `name` + `enabled`
  required; `description?`, `category?`, `content?`, `source?` (string —
  "built-in/hub/optional" values are documentation, never a typed enum on the
  wire), `pinned?: Boolean`, `linked_files?: [string]`.
- `SkillContentResponse {name, content}` — both required (the editor feed).
- `SkillHubSearchResponse`: `results: [HubSkill]` (required), `source_counts?`
  (Map<String,Int>), `timed_out?: [string]` (list of source ids that hit the
  timeout), `installed?: Map<String, SkillHubInstalledEntry>`.
- `HubSkill`: `name` required; `description?`, `source?`, `category?`,
  `identifier?`, `trust_level?`, `repo?`, `tags?: [string]`.
- `SkillHubInstalledEntry`: `name?`, `trust_level?`, `scan_verdict?` (all
  optional — the key is the indexed skill name).
- `SkillScanResponse` (`GET api/skills/hub/scan`, mobile `Skill.kt` bottom
  block): `identifier` required; `name?`, `source?`, `trust_level?`,
  `verdict?`, `summary?`, `policy?`, `policy_reason?`,
  `findings: [SkillScanFinding]` (default `[]`), `severity_counts`
  (Map<String,Int>, default `{}`). `SkillScanFinding {severity, category}`
  required; `file?`, `line?: Int` optional. The security-scanner UI uses
  these to gate the install (mobile `SkillScanPresentation.kt`).
- `SkillHubPreviewResponse {name, skill_md}` required; `description` (def
  ""), `identifier` (def ""), `files?: [string]` (def `[]`).
- `SkillHubSource {id}` required; `label?`, `rate_limited?: Bool`,
  `available?: Bool`, `searchable?: Bool`. `SkillHubSourcesResponse`:
  `sources: [SkillHubSource]` (def `[]`), `index_available?: Bool`,
  `featured: [HubSkill]` (def `[]`), `installed?: Map<String,
  SkillHubInstalledEntry>`.
- `ActionResponse` (shared action ack across the gateway REST surface,
  mobile `data/model/ActionResponse.kt`): `archive?`, `name?`, `ok?: Bool`,
  `pid?: Int`, `error?`, `message?`, `uploaded_bytes?: Long`,
  `update_command?` — ALL optional (the gateway returns heterogeneous
  shapes; callers read `ok`/`error`/`message` mostly).
- NO change-push events exist for skills (fixture `x-notifications` traced)
  — the mobile screen refreshes manually + re-lists after each action;
  desktop keeps that shape. Do not invent `skills.changed`.

### REST plugins (`api/dashboard/plugins*`, `api/dashboard/agent-plugins*`, `api/dashboard/plugin-providers` — mobile `HermesApiService.kt:680-717`; table verbatim)

| Method | Path | Query / body | Response |
|---|---|---|---|
| GET | `api/dashboard/plugins/hub` | — | `PluginsHubResponse` (NOTE: `hub` IS the installed-plugins list on mobile) |
| GET | `api/dashboard/plugins/catalog` | — | `PluginCatalogResponse` |
| POST | `api/dashboard/agent-plugins/install` | `AgentPluginInstallBody` | no content |
| POST | `api/dashboard/agent-plugins/{name}/update` | `PluginUpdateRequest {accept_capabilities: Bool}` (required bool, always sent) | `PluginUpdateResult` |
| POST | `api/dashboard/agent-plugins/{name}/enable` | — | no content |
| POST | `api/dashboard/agent-plugins/{name}/disable` | — | no content |
| GET | `api/dashboard/plugins/rescan` | — | no content |
| POST | `api/dashboard/plugins/{name}/visibility` | body `{"hidden": bool}` (mobile `mapOf("hidden" to target)`) | no content |
| PUT | `api/dashboard/plugin-providers` | `PluginProvidersPutRequest {memory_provider?, context_engine?}` | no content |

- Path param `name` is `encoded = true` on mobile (Retrofit skips escaping;
  names ride the path verbatim) — the desktop interleaves the name literally
  the same way; `ServerEndpoint::resolve`'s blank/`..` segment veto still
  applies. Update/enable/disable/visibility carry NO query params.
- `PluginsHubResponse`: `plugins: [PluginInfo]` (required),
  `orphan_dashboard_plugins?: [DashboardPluginMeta]` (def `[]`),
  `providers?: PluginsHubProviders` (null when the dashboard has no
  provider config). Mobile maps orphans into synthetic `PluginInfo` rows
  (`name ?: "unknown"`, `description = ?: label`, status null) in the VM —
  desktop keeps meta as its own struct, no synthetic rows.
- `PluginInfo` (raw fields ONLY — mobile's derived `enabled`/`installed`/
  `removable` stay engine-card territory): `name` required; `description?`,
  `version?`, `source?`, `runtime_status?`, `has_dashboard_manifest?`
  (Bool, def false), `dashboard_manifest?: PluginManifestData`,
  `can_remove?` (Bool, def false), `can_update_git?` (Bool, def false),
  `auth_required?` (Bool, def false), `auth_command?`, `user_hidden?`
  (Bool, def false). DERIVATIONS recorded for the plugin engine card:
  `enabled = status == "enabled" (ignoreCase)`;
  `installed = status in {"enabled","disabled"} (ignoreCase)`;
  `removable = can_remove && (source == "user" || source == "git")`.
- `PluginManifestData`: `name?`, `label?`, `description?`, `icon?`,
  `version?`, `tab?: PluginTabInfo`, `slots?: [string]`, `entry?`, `css?`,
  `has_api` (Bool, def false), `source?`. `PluginTabInfo {path?, position?,
  override?, hidden (Bool, def false)}`.
- `DashboardPluginMeta {name?, label?, description?, tab?: PluginTabInfo}`.
- `PluginsHubProviders`: `memory_provider?`,
  `memory_options: [ProviderOption]` (def `[]`), `context_engine?`,
  `context_options: [ProviderOption]` (def `[]`);
  `ProviderOption {name, description?}`.
- `PluginCatalogEntry`: `name` required; `catalog_name?`, `repo?`, `sha?`,
  `sha_short?`, `description?`, `maintainer?`, `tier?`, `category?`,
  `requires_hermes?`, `subdir?`, `docs_url?`,
  `platforms: [string]` (def `[]`), `capabilities?: PluginCatalogCapabilities`,
  `capability_summary?`, `installed` (Bool, def false), `installed_sha?`,
  `update_available` (Bool, def false), `runtime_status?`. Derived views
  (recorded, engine card): `displayName = catalog_name(blank→name)`,
  `isOfficial = tier == "official" (ignoreCase)`.
- `PluginCatalogCapabilities`: `provides_tools: [string]` etc. (def `[]`),
  `provides_hooks`, `provides_middleware`, `requires_env`.
- `PluginCatalogRemovedEntry`: `name?`, `repo?`, `reason?`, `date?`.
  `PluginCatalogResponse {entries: [] def, removed: [] def,
  generated_at?}`.
- `AgentPluginInstallBody`: `identifier` (def ""), `force` (def false),
  `enable` (def true), `catalog_name?`, `ref?`. Two mobile call shapes:
  URL install sends `identifier = <url>` + force/enable toggles (NO
  catalog_name); catalog install sends `identifier = entry.repo ?: ""`,
  `catalog_name = entry.name` (the ENTRY name is the catalog key),
  `force`, `enable = true` (`installCatalogPlugin`). kotlinx
  `encodeDefaults = false`: unset optionals ride no keys.
- `PluginUpdateRequest {accept_capabilities: Bool}` — REQUIRED client-side
  (non-null always encoded); first update attempt sends `false`, the
  confirmed retry sends `true` (#1282: HTTP success is not update success —
  `consent_required` gates the retry). `PluginUpdateResult`: `ok`
  (def false), `unchanged` (def false), `consent_required` (def false),
  `delta?: Map<String,[string]>`, `delta_lines?: [string]`, `error?`.
  Derived view recorded for the engine card: `capabilityDelta =
  delta_lines (non-empty) ?: delta.map { "$it: ${added.joinToString() }" }`.
- `PluginProvidersPutRequest {memory_provider?: String, context_engine?:
  String}` — the PLUGINS VIEW save (`PluginsUiState` carries the builtin
  sentinel `memoryProvider = ""`, which the request carries VERBATIM — an
  empty string, never null, meaning "use config defaults"). Both keys are
  string|null; each rides the wire when non-null.
- Mobile refresh shape after every completed plugin action:
  `loadPlugins(forceRefresh = true)` + `loadCatalog(isRefresh = true)`
  after catalog installs — REST manual re-list, NO change-push events exist
  for plugins either (do not invent `plugins.changed`).

### WS `plugins.manage` (typed; mobile consumes it via `PluginManageRepository` + `PluginRemovalRepository`)

- Mobile actions ACTUALLY exercised over the method (three, exactly):
  `list` (`PluginManageRepository.listPlugins`), `settings`
  (`PluginManageRepository.saveSettings(canonicalKey, values, profile)`),
  and `remove` (`PluginRemovalRepository.remove(name)` — same WS surface,
  the uninstall path; REST has NO uninstall-plugins endpoint). The
  remaining fixture actions (`toggle`, `install`, `update`, `onboarding`)
  are exercised on mobile exclusively over REST — NOT typed (fixture-only
  for desktop; the plugins engine card decides if it needs them).
- Params (fixture `PluginsManageParams`, `additionalProperties: false`,
  NO required keys): `action` ($ref `PluginsAction`, default `"list"`),
  `profile`, `key?`, `name?`, `enable?` (bool), `identifier?`, `repo?`,
  `catalog_name?`, `force?` (bool), `ref?`, `accept_capabilities?` (bool),
  `values?` (arbitrary object `{setting_key: value}`, non-secret schema
  keys only). DESKTOP RULE (card): the typed struct excludes `profile` —
  `plugins.manage` IS in mobile's `PROFILE_SCOPED_METHODS`
  (`WsMethods.kt:228` — "methods_tools.py: @_scoped_rpc") and in the
  desktop allowlist shipped with T3 (`src/ws/channel.rs`), so the WS layer
  injects the active profile and callers can never send it (T3 rule; the
  exact-params drift gate subtracts the fixture's `profile` key).
- Result (fixture `PluginsManageResult`, `additionalProperties: false`,
  NO required keys — decode tolerantly, `{}` legal): the fields the
  mobile consumers read — `plugins` (`[AgentPluginRow]`), `ok`,
  `unchanged`, `name`, `plugin` (AgentPluginRow), `error`, `written:
  [string]`, `sha`, `consent_required`, `delta` (Map<String,[string]>),
  `delta_lines`, `cleared_memory_provider` — plus the fixture's
  pass-through extras (`user_count`, `bundled_count`, `restart_required`,
  `gateway_reloaded`, `activation`, `warnings`, `missing_env`,
  `python_dependencies`, `known_issues`, `after_install_path`, `enabled`,
  `onboarding`, `plugin_name`) which stay intentionally untyped here
  (tolerant-reader rule).
- `AgentPluginRow` (WS `list` row, mobile `data/ws/PluginManageModels.kt`;
  typed for the settings/save shapes): `name` required;
  `key?`, `version` (def ""), `description` (def ""), `source` (def ""),
  `status` (def ""), `portable` (Bool, def false), `install_dir` (def ""),
  `has_desktop_half` (Bool, def false), `servers?: [PluginServerRow]`,
  `settings_schema?: [PluginSettingField]`, `catalog_name?`,
  `catalog_tier?`, `installed_sha?`, `catalog_sha?`, `catalog_version?`,
  `update_available?` (Bool|null), `pinned_sha?`. NOTE: the WS row is a
  DIFFERENT shape from the REST `PluginInfo` (status vs runtime_status,
  key vs manifest data) — intentional per surface.
- `PluginServerRow {name, state (PluginServerState), sentence (def "")}`.
  **DRIFT, fixture > mobile**: mobile's `PluginServerState` enum has SEVEN
  values; the vendored 1.3.2 fixture has NINE —
  `connected`, `app_not_running`, `hermes_not_connected`,
  `endpoint_unavailable`, `no_interactive_session`, `version_too_old`,
  `missing_app`, `unsupported_gpu`, `unknown`. Mobile's strict enum cannot
  decode a row carrying either newer state (kotlinx throws → the row, and
  with it the whole `list` decode, fails) — a live mobile bug class. The
  desktop types the FIXTURE's nine (contract lock, `CronAction` precedent)
  and the drift test pins exact equality against the fixture's enum.
- `PluginSettingField {key, type (PluginSettingFieldType), label,
  description (def ""), required (Bool, def false), value?, default?,
  choices?: [string], env?, has_value?: Bool}`; `PluginSettingFieldType`
  values (fixture == mobile): `string`, `number`, `boolean`, `enum`,
  `secret`, `json`. Fixture notes: `secret` fields carry no value — `env`
  names the `.env` variable and `has_value` whether it is set; `value`/
  `default` stay raw JSON (mobile `JsonElement?`). Result-side structs
  stay all-Option tolerant readers (E1.1 rule — fixture-required columns
  still `Option`, absent ⇒ `None`).
- The plugin-detail settings flow (mobile `PluginsViewModel.openPluginDetail`
  → `savePluginSettings`): `action: "list"` decodes the rows, matches
  `row.key == plugin.name || row.name == plugin.name` for settings_schema;
  SECRET-typed fields never save into `values` — they route to
  `PUT api/env` (`EnvVarUpdate {key, value, profile?}`) instead — the
  `api/env*` cluster is another E3 card's surface (delta recorded here, not
  ported); `values` collects only the typed fields it can coerce
  (string/number/boolean/enum/json) and the empty map sends NO `settings`
  action at all.
- `value?`/`default?` on the field stay raw JSON (mobile `JsonElement?`).

### Pin-only contract methods (contract-present, mobile consumes NONE — grep-verified)

- `skills.manage`, `skills.reload`, `tools.configure`, `tools.list`,
  `tools.show`, `toolsets.list`, `config.show`, `reload.env` — all eight
  are in the fixture's `methods[]` but appear NOWHERE in mobile
  `app/src/main/java/` (grep) and are NOT in the profile allowlist. Drift:
  presence-only tests (they must stay in the contract); NO typed surface;
  extend only when a future card consumes one.

### Out of scope (recorded deltas, do not port)

- `api/plugins/hermes-achievements/*` (mobile `HermesApiService.kt:531-543`)
  — the achievements plugin's own REST cluster.
- `api/memory/providers/*` (mobile `MemoryProviderDetailScreen.kt` +
  ViewModel) — memory-provider detail REST.
- `api/env*` (mobile `HermesApiService.kt:820-834`, `EnvVarConfig.kt`) —
  the env-keys editor cluster of E3; only `PUT api/env` is ADJACENT (the
  plugin SECRET settings path routes there on mobile — see above).
- Kanban plugin REST — landed with E2.

### Desktop decisions locked for E3.3

- REST typed surface: `src/rest/skills.rs` + `src/rest/plugins.rs` impl
  blocks on the T4 `RestClient` (`request_json`/`request_unit`, same query
  pair encoding as cron/kanban; `Response<Unit>` → unit calls accepting any
  2xx; 401 → typed `AuthExpired`, no retry); search/preview/scan ride
  `&[(&str, Option<String>)]` query pairs (`source`/`limit` omitted when
  None, `q`/`identifier` always sent — mobile Retrofit null-query parity).
- WS: `PLUGINS_MANAGE` descriptor in `src/methods.rs` +
  `PluginsAction` (`List|Settings|Remove`) + `PluginsManageParams`/
  `PluginsManageResult`/`AgentPluginRow` et al in `src/params.rs`,
  appended to `typed_methods()`/`sample_params()`; profile EXCLUDED from
  the typed struct (T3 injected-params rule) — the exact-params drift gate
  for this method subtracts the fixture's `profile` key (the E1.1 rule,
  not the cron rule).
- Drift additions (`tests/contract_drift.rs`): the skills/plugins REST is
  NOT contract-shaped (no fixture rows); the WS side gains
  `plugins.manage` presence + exact params table (minus the injected
  `profile` key), `PluginsAction` staleness against the fixture's
  `PluginsAction` enum for exactly the typed subset (list/settings/remove
  must remain fixture-legal; `toggle/install/update/onboarding` stay
  untyped by decision, recorded above), the profile-scope pin (allowlist
  MUST contain plugins.manage), pin-only presence table, and the no-claims
  check that no skills/plugins change-push notification exists in the
  fixture (`cron.changed`-style pins must not be invented).

## E3.1 config core typed surface (2026-10-15)

Traced mobile sources (read-only): `data/remote/HermesApiService.kt`
(config/raw/schema/defaults 546-572, env 817-833, credential pool 929-942,
gateway restart 422-429, action status 1010-1015), `data/model/{Config.kt,
EnvVarConfig.kt, CredentialPoolResponse.kt, CredentialPoolAddRequest.kt,
ActionResponse.kt, ActionStatusResponse.kt}`, the config-screen callers
(`ui/config/ConfigViewModel.kt:146/428/485`), plus the installed gateway
backend for the restart route (`~/.hermes/hermes-agent/hermes_cli/web_routers/actions.py:160-165`,
host trace = `hermes-agent 79b45d1647`, newer than the fixture snapshot's
`7cc3fb8c`). One bullet per fact.

- REST table (the card's table, re-verified verbatim — corrections below):

  | Verb | Path | Mobile fn | Body / Response |
  |---|---|---|---|
  | GET | api/config | getConfig (`:554`) | `Map<String, JsonElement>` |
  | GET | api/config | getSavedConfig (`:558`, `?profile=`, `?include_defaults=`) | same map |
  | PUT | api/config | updateConfig (`:570`) | `ConfigUpdateRequest` → Unit |
  | GET | api/config/raw | getRawConfig (`:547`) | `RawConfigResponse{path?, yaml?}` |
  | PUT | api/config/raw | updateRawConfig (`:550`) | `UpdateRawConfigRequest{yaml_text, profile?}` → Unit |
  | GET | api/config/schema | getConfigSchema (`:564`) | `ConfigSchemaResponse{fields, category_order}` |
  | GET | api/config/defaults | getConfigDefaults (`:567`) | `Map<String, JsonElement>` |
  | GET | api/env | getEnvVars (`:817`) | `Map<String, EnvVarConfig>` |
  | PUT | api/env | updateEnvVar (`:820`) | `EnvVarUpdate` → Unit |
  | DELETE | api/env | deleteEnvVar (`:830`) | `EnvVarDeleteRequest` — @HTTP DELETE **hasBody = true** → Unit |
  | POST | api/env/reveal | revealEnvVar (`:825`) | `EnvVarRevealRequest` → `EnvVarRevealResponse{key, value}` |
  | GET | api/credentials/pool | getCredentialPool (`:930`) | `CredentialPoolResponse` |
  | POST | api/credentials/pool | addCredentialPoolEntry (`:933`) | `CredentialPoolAddRequest` → `ActionResponse` |
  | DELETE | api/credentials/pool/{provider}/{index} | removeCredentialPoolEntry (`:938`) | `ActionResponse` |
  | POST | api/gateway/restart | restartGateway (`:428`) | see restart bullet below |
  | GET | api/actions/{name}/status | getActionStatus (`:1011`, `?lines=` default 200) | `ActionStatusResponse` |

- **restart ground-truth correction** (card table vs the two sources it
  cites: mobile says neither claim). Mobile `restartGateway` is a plain
  `@POST` with NO @Body → `Response<Unit>` (`HermesApiService.kt:428-429`;
  the bodyless-POST-422s + ActionResponse pairing echoes
  `ActionResponse.kt:17-19`, which is the `api/ops/backup` BackupRequest
  rule, and mobile's restart callers — `GatewayViewModel.kt:72`,
  `ChannelsViewModel.kt:318`, `KeysViewModel.kt:332`,
  `SystemViewModel.kt:400` — all send the bodyless POST). The installed
  backend route (today's truth) takes an optional `profile` QUERY param,
  declares NO body model and answers `{"ok": true, "pid": …, "name":
  "gateway-restart"}`. Desktop (union-safe per the card's step): POST with
  an EXPLICIT `{}` JSON body and a typed `ActionResponse` decode — `{}`
  cannot 422 a route without a body model and satisfies the
  body-required variant; the ActionResponse fields are all-optional so the
  ok/pid/name answer decodes. The raw config payload is YAML (`yaml_text`
  request / `yaml` response), never TOML — Rust names follow the wire.
- **remove-corrected pool row**: `removeCredentialPoolEntry` answers
  `ActionResponse` (`HermesApiService.kt:938-942`), not the card's "—";
  `addCredentialPoolEntry` likewise → `ActionResponse` (`:933-936`).
- **Map<String, JsonElement> payloads** decode into `serde_json::Map`
  (BTreeMap backing → SORTED keys). Client-side ordering delta, not wire
  shape (E2.5's alphabetical-wire note); the E3 screens may rely on the
  stable order only as a desktop convenience.
- **Config GET consolidation** (card decision): ONE typed
  `get_config(profile: Option<…>)` — the pair is omitted when None
  (Retrofit null-query parity). The in-scope config screen reads the plain
  `getConfig()` (`ConfigViewModel.kt:146/428/485` — no query at all);
  mobile `getSavedConfig`'s second query arg `include_defaults` (`Boolean
  = false`, `:558-561`) has ZERO consumers — `getSavedConfig(profile)` is
  only the MCP screen (`McpServersViewModel.kt:560`, outside E3 scope) —
  so `include_defaults` is NOT ported (recorded delta).
- **Request/response model shapes** (mobile `data/model/` field-for-field;
  all Kotlin names already snake on the wire, `OkHttpProvider.kt:74`
  SnakeCase strategy — no renaming surprises):
  `EnvVarConfig{is_set req, redacted_value?, description?, url?, category?,
  is_password req}`; `EnvVarUpdate/EnvVarDeleteRequest/EnvVarRevealRequest
  {key, profile?}`; `EnvVarRevealResponse{key, value}`; `SchemaField{type
  req, description?, category?, options?, searchable(=false), clearable(=false)}`
  (Kotlin `type` → Rust `field_type` + serde rename, CronBlueprintField
  precedent); null-only members of request structs serialize only when set
  (kotlinx encodeDefaults = false parity).
- **`CredentialPoolAddRequest{provider, api_key, label?}`** — the Kotlin
  property `apiKey` serializes as `api_key` (mobile SerialName + the REST
  Json SnakeCase strategy agree); the Rust field is named `api_key` and
  the wire name is pinned by the wiremock test. Credential values never
  enter fixtures/logs (example tokens only, house rule).
- **Reveal response carries a secret** (`EnvVarRevealResponse.value`): the
  typed client decodes it verbatim for the caller; nothing at info level
  may print it (protocol-notes security posture, AGENTS.md).
- **Action models** (shared with E3's setup/post-setup screens — mobile
  `ActionResponse.kt`/`ActionStatusResponse.kt` field-for-field):
  `ActionResponse{archive?, name?, ok?, pid?, error?, message?,
  uploaded_bytes?, update_command?}` (all optional); `ActionStatusResponse
  {exit_code?, lines?, name?, pid?, running?}`. Mobile's three
  getActionStatus call sites send ONLY the default (`lines=200`,
  `ActionProgressController.kt:108`, `SystemViewModel.kt:1072`,
  `ToolsetDetailViewModel.kt:294`); the typed client sends the pair and
  accepts an override.
- **NO change-push events exist for this surface**: the fixture's
  `x-notifications` carries no `config.changed`/`env.changed`/
  `skills.changed`/`plugins.changed`/`toolsets.changed` (verified in the
  vendored fixture, 2026-10-15) — every E3 REST family is manual-refresh
  with post-action re-list; the absence is pinned by a drift test that
  trips if upstream ADDS those notifications (then the manual-refresh
  decision gets re-evaluated, never silently consumed).
- **WS config pins (drift-only)**: `config.get`/`config.set` are already
  typed (T3, `src/methods.rs` `CONFIG_GET`/`CONFIG_SET`, profile wire-only
  and injected by the WS layer — mobile allowlist `WsMethods.kt:204-205`);
  the new drift gate pins their EXACT params tables from the fixture
  (`ConfigGetParams`: key required + cwd/session_id/profile optional;
  `ConfigSetParams`: key required + value/session_id/scope/
  confirm_expensive_model/profile optional). `config.show` (params:
  `profile` only, schema `additionalProperties: false`) and `reload.env`
  (params `{}`, result `{updated int}` required) are contract-present but
  UNCONSUMED by mobile (grep: no WsMethods constant, no caller) → PIN-ONLY:
  presence tests + this decision comment; NOT typed. `reload.mcp` sits in
  the fixture too and is deliberately outside this card's pin list.
## E3.2 model/toolsets/providers typed surface (2026-10-15)

Traced mobile sources (read-only): `data/remote/HermesApiService.kt`
(model 314-318/650-670, toolsets 498-529, oauth 780-812, actions 1010-1015),
`data/model/{Toolset,ToolsetConfig,ModelInfoResponse,ModelOption,
ModelAssignment,OAuthProvider,ActionStatusResponse,Profile}.kt`, the
consuming screens (`ui/model/ModelViewModel.kt` setModelAssignment overload
sites `:340/:402/:478/:518` + updateProfileModel `:627`, `ui/providers/
ProvidersViewModel.kt`, `ui/toolsets/{ToolsetsViewModel,ToolsetDetailViewModel}.kt`,
`ui/common/ActionProgressController.kt`), the WS side (`data/ws/
ModelOptionsRepository.kt`, `data/ws/ModelCatalogStore.kt`,
`data/ws/contract/{ConfigModel.kt, RpcMethod.kt:478-481}`, `data/ws/WsMethods.kt:187`),
plus the vendored fixture (`ModelOptionsParams`, `ModelOptionsResult`,
`ModelOptionProvider`, `ModelCapabilities`, `x-notifications`).
One bullet per fact.

### No change-push events (re-verified in the vendored fixture, 2026-10-15)
- `x-notifications` carries NO model/toolset/profile config-change
  notifications (`model.*`/`toolset*` absent entirely; the `moa.*` entries —
  `moa.aggregating`/`moa.phase`/`moa.progress`/`moa.reference` — are
  TURN-STREAMING payloads of the MoA fan-out, not config pushes). Every E3.2
  REST family is manual-refresh + post-action re-list; drift test pins the
  absence for the model/toolset clusters (invent nothing).
- Mobile's own refresh behavior confirms it: every action site re-loads via
  its ViewModel wrapper (e.g. `ProvidersViewModel.finishFlow` →
  `load(forceRefresh = true)`, `ModelViewModel.loadQuick()` aux/profile re-list).

### REST `api/model/*` (mobile table verbatim)
| Verb | Path | Mobile fn | Query / Body | Response |
|---|---|---|---|---|
| GET | api/model/info | getModelInfo (`:314`) | `?profile=` — OPTIONAL, omitted when None (mobile `getModelInfoCall` gets `requestScope.activeProfileId`, `ModelViewModel.kt:83-84/:306`) | `ModelInfoResponse` |
| GET | api/model/options | getModelOptions (`:650`) | `?refresh=` + `?include_unconfigured=` — BOTH always sent (mobile defaults false are real values, Retrofit non-null query parity) | `ModelOptionsResponse` |
| GET | api/model/auxiliary | getAuxiliaryModels (`:656`) | — | `AuxiliaryModelsResponse` |
| GET | api/model/moa | getMoaModels (`:659`) | — | `MoaConfigResponse` |
| PUT | api/model/moa | saveMoaModels (`:662`) | body = the WHOLE `MoaConfigResponse` (NOT MoaConfigPreset as the card table simplified — `@Body body: MoaConfigResponse`) | `MoaConfigResponse` |
| POST | api/model/set | setModelAssignment (`:667`) | body `ModelAssignmentRequest` | `ModelAssignmentResponse` |
- `api/model/info` is PUBLIC (no auth required; verified against the live
  gateway by mobile, `ModelInfoResponse.kt` header, 2026-07-25). The typed
  client still stamps its credential when one is set — the dashboard ignores it.
- `ModelInfoResponse` (`ModelInfoResponse.kt`, field-for-field): `model?`,
  `provider?`, `auto_context_length?`/`config_context_length?`/
  `effective_context_length?` (i64; Long), `capabilities?`
  (`ModelCapabilities`) — `effective_context_length` is the authoritative
  full-window number the model screen shows; per-session used tokens ride
  `SessionDetailResponse.last_prompt_tokens` (chat territory, NOT here).

### The four `setModelAssignment` call sites (mobile `ModelViewModel.kt`)
- `:340` main picker: `{scope: "main", provider, model}` (confirm_expensive_model
  default false → omitted from the wire, kotlinx encodeDefaults = false).
- `:402` confirm-resend over the same request:
  `{confirm_expensive_model: true, scope: "main", provider, model}` — the
  `confirm_required`/`confirm_message` flow: the dialog replies with
  `setMainModelWithConfirm` which re-POSTs with the flag true.
- `:478` aux task: `{scope: "auxiliary", task: <task>, provider, model}`.
- `:518` reset ALL aux tasks: `{scope: "auxiliary", task: "__reset__",
  provider: "", model: ""}` — empty strings REQUIRED members (no Kotlin
  defaults on scope/provider/model), so "" RODE the wire (not omission).
- `ModelAssignmentRequest` (wire): `confirm_expensive_model?` (def false →
  omitted-unless-true), `scope` + `provider` + `model` required,
  `base_url?`/`task?` optional.
- `ModelAssignmentResponse` (wire): `confirm_message?`, `confirm_required?`,
  `ok` (def false), `scope?`, `provider?`, `model?`, `tasks?` ([string]),
  `reset?` (all nullable except the `ok` default).

### REST `api/profiles` — the model-screen subset (Profile.kt:12-16/267-295)
- `GET api/profiles` → `ProfilesResponse{profiles: [ProfileInfo] required,
  bot_mode_protocol?}`; picker consumes ONLY `name` (the profile pick +
  the active-name match, `ModelViewModel.kt:161`) + `provider`/`model`
  (the pinned/current-match cues, `ModelScreen.kt:629/:830`). Carried
  subset: `ProfileInfo{name required, model?, provider?}`; the rest of the
  mobile struct (path, is_default, has_env, skill_count, gateway_running,
  description, display_name, description_auto, has_avatar, ui_meta +
  revisions maps, canonical_session, last_session, worker_session —
  `Profile.kt:17-...`) is NOT consumed by any E3.2 screen → tolerant-reader
  deltas, typed only when a consumer card needs them.
- `GET api/profiles/active` → `ActiveProfileResponse{active (required),
  current?}` — the screen reads `.active`.
- `POST api/profiles/active` — body `SetActiveProfileRequest{name}`;
  `Response<Unit>` (no content).
- `PUT api/profiles/{name}/model` — body `UpdateProfileModelRequest{provider,
  model}` (`ModelViewModel.kt:627`); `Response<Unit>`.
- OUT of scope (card-locked deltas; the profiles soul/description/
  rename/delete/describe-auto/setup-command REST + the WS `profiles.*`
  consumers are the separate ProfilesScreen/Bots surface): `POST
  api/profiles` create, GET/PUT `{name}/soul`, PUT `{name}/description`,
  PATCH `{name}` (rename), DELETE `{name}`, POST `{name}/describe-auto`,
  GET `{name}/setup-command` (mobile `HermesApiService.kt:440-495`); WS
  `profiles.configure`/`profiles.list` stay pin-only (below).

### REST `api/tools/toolsets*` (mobile `HermesApiService.kt:498-529`)
| Verb | Path | Mobile fn | Body | Response |
|---|---|---|---|---|
| GET | api/tools/toolsets | getToolsets (`:498`) | — | bare `List<Toolset>` |
| PUT | api/tools/toolsets/{name} | toggleToolset (`:501`) | `ToolsetToggleRequest{enabled, profile?}` | Unit |
| GET | api/tools/toolsets/{name}/config | getToolsetConfig (`:508`) | — | `ToolsetConfigResponse` |
| PUT | api/tools/toolsets/{name}/provider | selectToolsetProvider (`:513`) | `ToolsetProviderSelectRequest{provider, profile?}` | `ToolsetProviderSelectResponse` |
| PUT | api/tools/toolsets/{name}/env | saveToolsetEnv (`:519`) | `ToolsetEnvUpdateRequest{env: {KEY: value}, profile?}` | `ToolsetEnvUpdateResponse` |
| POST | api/tools/toolsets/{name}/post-setup | runToolsetPostSetup (`:525`) | `ToolsetPostSetupRequest{key, profile?}` | `ToolsetPostSetupResponse` |
- `Toolset` (`Toolset.kt` field-for-field): `name` + `enabled` required;
  `label?`, `description?`, `available?`, `configured?`, `tools?` ([string]).
- Mobile call sites NEVER set the request bodies' `profile` members
  (`ToolsetsViewModel.kt:85` sends enabled only; `ToolsetDetailViewModel.kt
  :132/:179/:268` send provider/env/key only) — the fields exist for a
  scoped surface mobile does not exercise; the typed structs carry them and
  the desktop UI may send when scoping.
- Env save: mobile sends ONE `{KEY: value}` pair per call
  (`ToolsetDetailViewModel.kt:179`) and never sends blank values (the VM
  guards `value.isBlank()`); response `{ok: def false, name?, saved:
  [string] def [], skipped: [string] def [], is_set: {KEY: bool} def {}}`
  — keys validated against the toolset category's env-var allowlist
  server-side, blank values mean "leave unchanged" (`ToolsetConfig.kt` doc).
- Provider select response carries `needs_nous_auth` (def false): a managed
  Nous row without Portal entitlement writes the keys but won't activate
  until sign-in (mobile builds the toast from it, `ToolsetDetailViewModel.kt
  :140-144`).
- Config response (`ToolsetConfig.kt`, backend contract verified there
  against hermes_cli/web_routers/tools.py): `name` required;
  `has_category` (def false), `providers` ([] def), `active_provider?`,
  `active_search_backend?`/`active_extract_backend?` (web toolset only —
  resolved like the runtime dispatchers). `ToolsetProvider{name required,
  badge?, tag?, env_vars ([] def), post_setup?, requires_nous_auth (def
  false), is_active (def false), status?}`; `ToolsetEnvVar{key required,
  prompt?, url?, default?, is_set (def false)}`.
- Post-setup: `{key}` → `{ok (def false), pid?, name?, key?}` and the
  screen tails `GET api/actions/{name}/status` (~1.2 s, until `running !=
  true`; `ToolsetDetailViewModel.kt:266-310`). The status TAIL struct is
  E3.1's (`ActionStatusResponse` in `src/rest/config.rs` — the E3.1 card
  table row marks it "shared with E3.7 post-setup"): NOT re-defined here;
  the single-definition rule applies to this crate. Default tail
  `lines=200` (mobile sends ONLY the default at
  `ToolsetDetailViewModel.kt:294`; the typed `get_action_status` accepts the
  override).
- Default expanded provider rule (screen logic, ports with E3.7): first
  provider where `is_active || name == active_provider`, else first.

### REST `api/providers/oauth*` (mobile `HermesApiService.kt:780-812`)
| Verb | Path | Mobile fn | Body | Response |
|---|---|---|---|---|
| GET | api/providers/oauth | getOAuthProviders (`:787`) | — | `OAuthProvidersResponse{providers}` |
| DELETE | api/providers/oauth/{provider_id} | disconnectOAuthProvider (`:790`) | — | Unit |
| POST | api/providers/oauth/{provider_id}/start | startOAuthLogin (`:795`) | — | `OAuthStartResponse` |
| POST | api/providers/oauth/{provider_id}/submit | submitOAuthCode (`:800`) | `{session_id, code}` | `OAuthSubmitResponse{ok, status?, message?}` |
| GET | api/providers/oauth/{provider_id}/poll/{session_id} | pollOAuthSession (`:806`) | — | `OAuthPollResponse` |
| DELETE | api/providers/oauth/sessions/{session_id} | cancelOAuthSession (`:812`) | — | `OAuthCancelResponse{ok, session_id?, message?}` |
- The card table omitted `cancel` — ported because the SAME screen consumes
  it (`ProvidersViewModel.cancelOAuthFlow`) and the struct lives in the card's
  port source (`OAuthProvider.kt`).
- Auth gating (mobile `HermesApiService.kt:780-784` comment): /start,
  /submit, /disconnect, /cancel are `_require_token`-gated; **poll is
  TOKENLESS** (read-only session state). The typed client stamps its
  credential on every call uniformly; the dashboard just doesn't require it
  for poll.
- `OAuthProvider` wire shape (`web_server.py list_oauth_providers`): `id`,
  `name`, `flow` ("pkce" | "device_code" | "external"), `cli_command`,
  `docs_url?`, `disconnect_hint?`, `disconnect_command?`, `disconnectable`
  (def true), `status`: `OAuthProviderStatus{logged_in (def false), source?,
  source_label?, token_preview?, expires_at (LENIENT), has_refresh_token?,
  last_refresh (LENIENT), error?}`. `expires_at`/`last_refresh` arrive as an
  ISO string OR a numeric epoch depending on the credential source — decoded
  through mobile's `LenientStringSerializer` (string | number | boolean →
  its string `content` form; null/non-primitive → absent). Desktop port:
  custom serde `LenientPrimitive` (`src/rest/model.rs`) on those two fields.
- `OAuthStartResponse` is flow-KEYED (one decoder for both shapes — mobile
  keeps union fields nullable): pkce → `{session_id, flow: "pkce",
  auth_url, expires_in}`; device_code → `{session_id, flow: "device_code",
  user_code, verification_url, expires_in, poll_interval}`; `expires_in` is
  int seconds. External providers never fire /start from the app — the
  backend 400s them and the screen shows `cli_command` directly
  (`ProvidersViewModel.startOAuthFlow`, first branch).
- `OAuthPollResponse`: `{session_id, status (def "pending"), error_message?,
  expires_at (FLOAT epoch seconds — web_server.py time.time(), Double?)}`.
  States the screen acts on (`ProvidersViewModel.pollSession:290-310`):
  `approved` → done; `denied`/`expired`/`error` → failure (message prefers
  `error_message`, fallback text "OAuth flow ended (status)"); anything else
  keeps polling (transient failures never kill the flow unless a hard 4xx).
- Submit request: mobile TRIMS and requires a non-blank code before the
  call (`submitOAuthCode:229-235`) — screen-side validation; the typed call
  takes the `{session_id, code}` pair.

### WS `model.options` (typed)
- Already in the mobile profile allowlist (`WsMethods.kt:187 —
  "model.options: @_profile_scoped") → the WS layer injects `profile`; the
  typed struct EXCLUDES it (T3 rule; `src/ws/channel.rs`
  PROFILE_SCOPED_METHODS carried it since T3).
- Fixture `ModelOptionsParams` (`additionalProperties: false`, NO required):
  `session_id` (string|null def null), `explicit_only`/`include_unconfigured`/
  `refresh` (bool def false). Mobile's typed class is `Boolean?`-keyed so an
  explicit false still rides while unset flags are omitted
  (`ConfigModel.kt:27-36`) — Rust `Option<bool>` + skip-none encodes
  identically.
- Mobile usage (`ModelOptionsRepository.kt:32`): WS-first (when connected),
  REST fallback; both paths send `include_unconfigured: false` and the
  caller's `refresh`. `ModelCatalogStore` drives it only via
  `load(refresh)` — `explicit_only`/`session_id` stay struct members mobile
  never fills (kept typed here for future consumers).
- Result: the fixture types `ModelOptionsResult{providers required, model
  def "", provider def ""}` while mobile passes the JsonElement through and
  decodes it into the SAME `ModelOptionsResponse` class the REST call uses
  (`RpcMethod.kt:478-481` + `ModelOptionsRepository.kt:30-33`) — the
  top-level `model`/`provider` keys exist only on the WS shape and are
  IGNORED by that decode. Desktop: `MODEL_OPTIONS: RpcMethod<ModelOptionsParams,
  ModelOptionsResponse>` reusing the REST struct (one struct, two transports,
  mobile parity); the `model`/`provider` keys decode away as unknown extras.
- No `model.options`-change subscription exists (`x-notifications` above);
  the refresh loop is screen-driven.

### Desktop decisions locked for E3.2
- REST typed surface: ONE new file `src/rest/model.rs` (the three clusters
  as sections: model/aux/moa, toolsets, oauth + the profiles subset) with
  impl blocks on the T4 `RestClient` (`request_json`/`request_unit`,
  url-crate query-pair encoding, `Response<Unit>` → unit calls accepting any
  2xx, 401 → typed `AuthExpired`, no retry — T4 policy). `ModelInfoResponse`
  + `ModelOptionsResponse` etc. re-exported from `rest::` and `lib.rs`.
- kotlinx `encodeDefaults = false` parity on request bodies: Kotlin-default
  members never ride the wire. `MoaConfigResponse` (the PUT body) models
  this EXACTLY with plain fields + `#[serde(default, skip_serializing_if =
  "omit_*_default")]` helpers (omit when equal to the Kotlin default — e.g.
  `degraded_reference_policy == "loud"`, `max_tokens == 4096`,
  `enabled == true`, empty `presets` map / `reference_models` list, default
  `aggregator` slot); Kotlin non-null members WITHOUT defaults
  (`scope`/`provider`/`model` + the request shapes' required members)
  serialize always, even as "" (the aux reset-all `__reset__` call proves
  the mobile surface sends "").
- `MoaConfigPreset` (mobile field-for-field): `reference_models:
  [MoaModelSlot]`, `aggregator`, `reference_temperature?`/
  `aggregator_temperature?`/`reference_timeout?` (Double? → f64; null =
  omitted from API calls — the provider default), `degraded_reference_policy`
  (def "loud"), `fanout?`, `max_tokens` (Int, def 4096), `enabled` (def
  true). `MoaConfigResponse` = the preset fields + `default_preset`/
  `active_preset` (def "") + `presets: Map<String, MoaConfigPreset>`.
- `ModelCapabilities` (one struct for BOTH surfaces — the REST
  `api/model/info` payload's capabilities + the providers' per-model maps):
  all fields optional (`fast?`, `reasoning?`, `can_disable_reasoning?`,
  `supports_tools?`, `supports_vision?`, `supports_reasoning?`,
  `context_window?`/`max_output_tokens?` (i64), `model_family?`) — the
  fixture's WS `ModelCapabilities` is the strict 4-field subset and
  upstream extras decode away. Alias rule:
  `ModelCapabilities::reasoning_support()` = `supports_reasoning ?:
  reasoning` (mobile `reasoningSupport`, `ModelOption.kt`). The pure
  enrichment helpers port too: `merged_with_canonical` (canonical
  catalog row wins per field), `with_model_info_capabilities` (enrich the
  matching provider's per-model capabilities from `api/model/info` —
  `ModelViewModel.kt:83-99` via `withModelInfoCapabilities`).
- Profiles subset struct set: `ProfilesResponse`/`ProfileInfo{name,
  model?, provider?}` (tolerant subset — see above), `ActiveProfileResponse`,
  `SetActiveProfileRequest`, `UpdateProfileModelRequest`.
- Wiremock tests: `tests/rest_model.rs` (own file — rest_auth.rs stays the
  auth/T4 + cron/kanban fixture surface; per-endpoint token-mode decodes +
  a cookie-mode sweep over EVERY E3.2 endpoint asserting the session cookie
  rides and NO Authorization header, + a 401 sweep proving typed
  AuthExpired, no retry). Fixture unchanged.
- Drift additions (`tests/contract_drift.rs`): model.options presence +
  EXACT params table minus the injected `profile` key (E1.1 rule, not the
  cron rule), profile-scope pin (allowlist MUST contain model.options),
  pin-only presence for `model.save_key`/`model.disconnect`/
  `profiles.configure`/`profiles.list` (contract-present, no E3.2 consumer
  — typed only when a later card needs them) + the no-model/toolset
  change-notification pin.
- Out of scope (recorded deltas): `PinnedModel` (mobile
  `AuthManager`-local pin list — no wire surface), the WS
  `profiles.*`/`model.save_key`/`model.disconnect` consumers, REST
  `api/model/options` consumers outside E3 (kanban model pickers reuse the
  typed surface when their cards land), `GET api/actions/{name}/status`
  (E3.1's ActionStatusResponse; the post-setup spawn here returns
  `{ok, pid, name, key}` and the tail is screen logic), and the
  `OAuthCancelResponse` screen flow states (E3.8's).

## E3.4 settings shell + config section

Mobile sources traced (read-only `../hermes_mobile/`):
`app/src/main/java/com/m57/hermescontrol/ui/config/ConfigScreen.kt`,
`ConfigViewModel.kt`, `ConfigFormData.kt`. REST surface: E3.1's
`crates/hermes-proto/src/rest/config.rs` (`get_config`/`update_config`/
`get_raw_config`/`update_raw_config`/`get_config_schema`/
`get_config_defaults`).

- **Shell container** (locked D3 block, this card only): `SCREENS` grows
  6→7 with `{id: "settings", label: "Settings"}` (Ctrl+7, after kanban);
  `settings_sections.rs` is a new append-only registry
  (`SETTINGS_SECTIONS: [Section; 1]`, this card lands only `config`) each
  row carrying `{id, label, qml_path}`; `settings.rs` is a Qt-free engine
  holding JUST the active-section string (no REST of its own — every
  section builds its own `RestClient` at activation, logs/cron
  precedent); `settings_bridge.rs` composes the active section's full
  `qrc:/qt/qml/...` URL from its `qml_path` so `SettingsScreen.qml`'s
  `Loader.source` never hardcodes a page name.
- **ConfigViewModel.loadAll trace** (`:111-304`): GET `api/config`
  (required, success publishes `values` immediately + `isLoading=false`),
  then schema (`getConfigSchema`) and defaults (`getConfigDefaults`)
  concurrently (SwrCache-backed, cache hit skips the network await). A
  config failure with NO cached values surfaces `errorMessage`; a failure
  WITH existing values keeps them and surfaces a toast instead (never a
  blank screen). Desktop delta (protocol-notes, recorded, not drift): the
  desktop engine (`crates/hermes-app/src/config.rs`) is a strictly serial
  inbox loop (sessions/logs precedent) — it fetches config, then schema
  (if not cached), then defaults (if not cached) in sequence, with no
  cross-profile SwrCache (a profile switch rebuilds the REST client the
  same way logs/cron do, so the cache would be stale anyway).
- **`ConfigFormData.kt` flatten/coverage pure functions ported verbatim**:
  `flattenConfig` (nested JSON object walk → dot-path leaves),
  `isCoveredBySchema` (ancestor-or-self against the schema key set),
  `collectUncoveredPaths` (sorted, feeds the desktop's trailing "Other"
  category), `ConfigRow.label` (last dot-path segment, `_`→space, first
  char uppercased), `ConfigRow.category` (field's `category` or
  `"general"`; `"Other"` when uncovered), `jsonText` (display text:
  `JsonPrimitive.content` / array-or-object `toString()`),
  `rowMatchesQuery` (key/label/description/category/value-text
  substring, ported minus the `options` sweep — the desktop editor shows
  no select-list text to search, recorded delta).
- **`saveConfig` trace** (`:401-458`): `buildChangeset` rebuilds a NESTED
  JSON map from the flat dot-path `pendingChanges` map and PUTs
  `api/config` with ONLY that changeset (`ConfigUpdateRequest{config:
  <changeset>, profile: None}` — the desktop has no profile-scoped PUT
  consumer, recorded delta) — never the whole config. On success,
  `pendingChanges` clears and the screen re-GETs `api/config` to
  reconcile with the server's authoritative state; on failure the toast
  reports the error and pendingChanges (and the just-edited view) are
  left exactly as they were (mobile keeps `it.values`; the desktop ported
  the same "never revert the user's typed edits on a failed save" rule).
  `config.rs::build_changeset`/`flatten_config` are unit-tested against
  this exact rebuild (`changeset_rebuilds_nested_shape_from_dot_paths`,
  `changeset_is_the_changed_keys_only`).
- **`toggleYamlMode`/`saveYamlConfig` trace** (`:353-514`): entering YAML
  mode GETs `api/config/raw` (`RawConfigResponse{path, yaml}`); leaving it
  clears `yamlText` locally (no fetch). `saveYamlConfig` PUTs
  `api/config/raw` (`UpdateRawConfigRequest{yaml_text, profile: None}`);
  on success it re-GETs `api/config`; on failure the toast reports the
  error and — the card's explicit acceptance criterion — the editor
  content is left EXACTLY as the user typed it (never reverted, never
  cleared). The desktop's `--settingssmoke` leg exercises a REAL failure
  via a fixture-only toggle (`fixture_set_raw_save_fails`) since the
  mobile source has no documented validation-failure branch of its own
  (recorded delta: the desktop still needs this arm for a real backend
  422).
- **Rendered semantics vs mobile Compose shapes** (card rule 7 — port the
  StateViews/Theme-token semantics, not the widget tree): mobile renders
  per-field-type Compose controls (`Switch` for boolean, two dropdown
  variants for `select`, a numeric field with intermediate-text handling,
  a monospace JSON text area for `object`/`list`, a plain
  `OutlinedTextField` otherwise — `ConfigScreen.kt:688-764`). The desktop
  renders ONE text field per row regardless of declared type and coerces
  the committed text through `config.rs::coerce_input(field_type, raw)`
  at commit time (`boolean`→bool parse, `integer`/`number`→numeric parse,
  else a string leaf) — recorded delta, no select/dropdown/JSON widgets
  in the MVP. Category tabs (`ConfigTabs`), the "Other" tab semantics,
  the modified-row indicator, the reset-to-default and clear-to-blank
  affordances, and the search-filters-across-categories vs
  tabs-filter-within-category split all port directly.
- **Out of scope / deltas recorded, not silently dropped**: mobile's
  `SwrCache<ConfigSchemaResponse>`/`SwrCache<Map<String, JsonElement>>`
  per-data-scope caches (no desktop store schema for this — every
  profile switch is a fresh fetch); the searchable/dropdown select
  widgets, the dedicated number-field intermediate-text state machine and
  the JSON object/list editor (desktop: one coerced text field for
  every type — see above); `resetCategoryToDefaults`'s mobile toast
  copy ("Reset N field(s) to defaults…") is ported verbatim
  (`config.rs::op_reset_category_to_defaults`) but its OutlinedButton
  affordance is not wired into `config.qml`'s MVP header (the engine op
  + unit test exist; the QML action is a follow-up, not a silent drop —
  `ConfigEngine::reset_category_to_defaults` is public and tested).
  Reasoning/model `config.get`/`config.set` WS paths: the mobile Config
  screen touches NEITHER — those are chat-side typed surfaces (T3), out
  of this card's scope entirely (confirmed by reading `ConfigViewModel.kt`
  end to end — no `WsClient`/`call_typed` import anywhere in it).
- **No change-push events** (card lock, corroborated again here): the
  E3.1 fixture's `x-notifications` carries no `config.changed` — every
  mutation is REST manual-refresh + post-action re-list (no WS arm
  anywhere in `config.rs`).
- **Smoke** (`--settingssmoke`, registered ONCE by this card in
  `container/run.sh` + the `smoke` dispatch chain, after kanbansmoke):
  `settings_smoke.rs` holds the append-only per-section Rust check table
  (`CHECKS`/`run_all`, run both as a plain `#[test]` and from the argv
  leg before the Qt pipeline spins up); `qml/SettingsSmoke.qml` drives the
  REAL `SettingsScreen.qml` + `qml/settings/config.qml` against the
  config engine's canned fixture (schema/config/defaults/raw, no sockets)
  and asserts: the category-grouped load + the "Other" tab; a field edit
  + Save PUTs `api/config` with the exact changed-keys-only body
  (asserted via the snapshot's `last_write_call` mirror, chatsmoke/
  cronsmoke "assert exact REST paths/methods" discipline;
  `lastWriteCall === "PUT api/config"`); the raw editor round-trip
  (`PUT api/config/raw`); the invalid-raw-save-keeps-content leg; and
  section selection resolving through the Rust-owned registry (today's
  sole `config` row — proving the switch mechanics a second E3.x section
  card will exercise for real once it lands).

## Skills section (E3.9 — decisions + traced facts before code, 2026-10-15)

Traced sources (READ-ONLY, `../hermes_mobile/app/src/main/java/com/m57/hermescontrol/ui/skills/`):
`SkillsViewModel.kt` (608 lines), `SkillsScreen.kt`, `SkillListFilter.kt`,
`SkillScanPresentation.kt`, `components/{InstalledSkillsView,HubBrowseView,
HubSkillCard,SkillCard,SkillEditorDialog,SkillPreviewDialog,SkillScanViews,
SourceChip,SourceBadge}.kt`; strings in `../hermes_mobile/app/src/main/res/values/strings.xml`
(`skills_*`, `detail_dialog_*`). REST tables are the E3.3 proto surface
(`crates/hermes-proto/src/rest/skills.rs`, §"Skills + plugins typed surface"):

Mobile facts (the port's semantics):
- Installed list: `loadSkills` (SkillsViewModel.kt:126-149) GET `api/skills`,
  error text "Failed to load skills: <msg>". Screen title/tabs: SkillsScreen.kt
  (two segmented modes INSTALLED | HUB, `setViewMode` :151-159 lazily loads
  installed or hub sources).
- Filters (SkillListFilter.kt:1-39): query matches `name` OR `description`
  (case-insensitive, blank = all); status ALL/ENABLED/DISABLED; category
  (`CATEGORY_ALL = "All"` = no filter); source (exact match). Category and
  source chips are the distinct sorted values (`extractCategories` /
  `extractSources`). Desktop port: identical rules, pure Rust, unit-tested.
- Card cues: toggle switch (SkillCard.kt:40); uninstall IconButton shown ONLY
  for `source == "hub"` (InstalledSkillsView.kt:157-165); SourceBadge maps
  `hub`→"hub"(INFO), `built-in`→"built-in", `optional`→"opt", other→raw
  (NEUTRAL) (SourceBadge.kt).
- Toggle (`toggleSkill` :434-473): OPTIMISTIC flip, PUT `api/skills/toggle`
  body `{name, enabled}`; on failure revert + toast "Failed to toggle skill:
  <msg>" (`revertSkillToggle` :475-489).
  DESKTOP DELTA: no optimistic flip — PUT, then re-list on success (card
  lock: every completed action re-lists); a failed toggle leaves the list
  untouched and shows the error inline.
- Content viewer/editor (`loadSkillContent` :491-526 GET `api/skills/content?name=`,
  error toast "Failed to load skill content: <msg>"; `saveSkillContent`
  :528-567 PUT `api/skills/content` body `{name, content}`, success toast
  "Skill saved successfully", failure "Failed to save skill content: <msg>").
  `SkillEditorDialog.kt:60-74` `hasChanges` = draft ≠ loaded text; cancel with
  changes opens the discard confirm (`skills_discard_title/message`,
  :160-181), cancel without changes closes. Desktop: same gate
  (`editorDirty` in the snapshot).
  DESKTOP DELTA: mobile does NOT re-list after a content save; the desktop
  re-lists (card lock). Save/cancel semantics otherwise verbatim.
- Hub search (`searchHub` :171-197): GET `api/skills/hub/search?q=` ONLY (no
  source/limit). Blank query clears results. Error "Search failed: <msg>".
  Results render as HubSkillCard (HubBrowseView.kt:140-160). Mobile ignores
  the response's `installed` map, `source_counts` and `timed_out`.
  DESKTOP DELTA (card semantics name them): the hub card shows an
  "installed" cue from the `installed` map, a per-source count line from
  `source_counts`, and a "timed out: <sources>" note from `timed_out`
  (partial answers stay valid, nothing is hidden).
- Landing (`loadHubSources` :215-241, GET `api/skills/hub/sources`): empty
  search state shows the sources (SourceChip) + featured list
  (HubBrowseView.kt:245-300; hint `skills_hub_landing_hint`). Error text
  "Failed to load hub sources: <msg>".
- SourceChip (SourceChip.kt): label = `label ?: id`, then suffix
  " · rate limited" (rateLimited) / " · offline" (available==false) /
  " · via index" (searchable==false), first match wins. Colour: rate-limited →
  warning, offline → error, else primary.
- Preview (`previewHubSkill` :304-343, GET `api/skills/hub/preview?identifier=`):
  opened by clicking a hub card; shows `skill_md` as the description
  (HubBrowseView.kt:175-190; falls back to the search snippet while loading).
  Error text via `hubPreviewError`.
- Scan (`scanHubSkill` :249-284, GET `api/skills/hub/scan?identifier=`): runs
  WITHOUT installing; result shown inside the hub detail dialog
  (HubBrowseView.kt:198-210, SkillScanSection). Presentation
  (SkillScanPresentation.kt + SkillScanViews.kt:96-270):
  * verdict label `Verdict: <verdict>`; verdict kind colour: safe→success,
    dangerous→error, anything else→warning (`resolveVerdictKind`);
  * policy chip: allow→"Install allowed" (success), ask→"Needs confirmation"
    (warning), block→"Install blocked" (error), other→raw text (neutral);
  * trust level line when non-blank; findings count plural "%d finding(s)";
  * severity tally chips for critical/high/medium/low with count > 0;
    "No risky patterns detected" when findings are empty;
  * `policy_reason` line when non-blank;
  * findings rows: severity chip, category, `file:line` (monospace), and the
    description when present (the wire shape has no description in the
    proto model — `SkillScanFinding` carries severity/category/file/line only;
    desktop shows the four wire fields, description omitted, recorded).
  Severity colour: critical/high→error, medium→warning, low/other→neutral.
- Install (`installSkill` :347-383, POST `api/skills/hub/install` body
  `{identifier}` — `profile` never populated): toast "Installed: <id>" or
  "Failed to install <id>: <msg>"; SUCCESS → `loadSkills(forceRefresh=true)`
  (the post-install re-list, :368-369). Install is NOT gated on the scan on
  mobile (the scan is an informational pre-check; the install button stays
  enabled). Desktop keeps that (scan = advisory, install not blocked by the
  verdict) — recorded so a reviewer does not "fix" it into a gate.
- Uninstall (`uninstallSkill` :385-420, POST `api/skills/hub/uninstall` body
  `{name}`): NO confirm on mobile. Toast "Uninstalled: <name>" / "Failed to
  uninstall <name>: <msg>"; success re-lists (:406).
  DESKTOP DELTA (card lock): uninstall is gated by a confirm step in the
  ENGINE (`request_uninstall` arms `pending_uninstall`, `confirm_uninstall`
  performs the POST; `cancel_uninstall` clears) so no write can happen
  without the explicit confirm, and the smoke asserts that.
- Update all (`updateSkillsFromHub` :569-587, POST `api/skills/hub/update`
  body `{}` — proto `update_skills_from_hub` sends the empty object): toast
  "Updating skills from hub…" then "Skills updated" + re-list, or
  "Update failed: <msg>". The result body (`ActionResponse`) is not parsed
  on mobile; desktop shows `ok`/`message`/`error` from it when present,
  else the mobile texts (recorded: nothing dropped, the body is advisory).
- Mobile has NO change-push: every refresh is a user action (proto notes
  §E3.3 — `x-notifications` carries no skills events).

Desktop decisions (locked by the card unless noted):
- Architecture: `skills.rs` (Qt-free engine: pure filter/cue/scan-presentation
  core + one serial tokio inbox task, mpsc snapshot pump, own per-profile
  `RestClient` attached through the profile store like `config.rs`),
  `skills_bridge.rs` (QObject, parallel-list properties per view, explicit
  `cxx_name` everywhere), `qml/settings/skills.qml` (Theme tokens only, dumb).
  One app-wide `Skills { id: skills }` in `main.qml` (config precedent) and
  one `skills.pumpSkills()` line in the 33 ms pump.
- Registry: `SETTINGS_SECTIONS` gains exactly one row `skills` appended after
  `config`. DELTA: `model` and `toolsets` (E3.6/E3.7) are still running in
  parallel and not in the table yet; append-only landing order means the
  final rail order is decided at merge (locked order config, model, toolsets,
  skills, plugins, providers, keys). Flagged in the handoff so the integrator
  can reorder the table if the siblings land after this one.
- Smoke: one `SmokeCheck` row (`skills::smoke_check`, pure: request bodies +
  paths + the confirm gate) and a skills phase appended to
  `SettingsSmoke.qml` after the config steps; the section switch to `skills`
  goes through the registry (`settings.setActiveSection("skills")`).
- Fixture mode (`--settingssmoke` only, in-memory like config): canned
  installed skills, one hub search result set, sources/featured, scan and
  preview bodies; `last_write_call` mirrors the exact `METHOD path` string,
  `last_write_body` the exact JSON body text, for the smoke's assertions.
- Every completed action re-lists; the engine serialises ops (one inbox), so
  a slow search delays a queued install (config precedent). Delta recorded.
- Scan / preview are single-slot (one identifier at a time, the latest
  request wins by identifier, mobile `hubPreviewIdentifier` parity).

### E3.9 as-built deltas (implementation, 2026-10-15)

- Toggle: PUT `api/skills/toggle` `{name, enabled}`, then re-list on success;
  the switch re-binds to `skillEnabled` after each click, so it shows the
  server state, never a stale flip (no optimistic update — see above).
- Uninstall confirm is an engine gate (`UninstallGate`, skills.rs): a
  non-hub name is refused with the toast "<name> is not a hub skill — it
  cannot be uninstalled" before any write; `confirm` consumes the armed
  name exactly once. Smoke leg: arming writes nothing, cancel keeps the
  skill, confirm POSTs `{name}` and re-lists.
- Content editor: a successful save keeps the editor open with the saved
  text as the new baseline (dirty clears) and re-lists; cancel discards the
  draft (reopen shows the saved body). The discard confirm is a QML popup
  gated on `editorDirty` (SkillEditorDialog.kt:60-74, :160-181).
- Scan findings show severity as text (`[medium] network — SKILL.md:12`),
  not the mobile severity colour chip. Delta: `resolveSeverityColor` is not
  ported (it had no caller on the desktop surface; removed rather than left
  dead). Tones that ARE ported: verdict (safe/dangerous/warn), policy chip
  (allow/ask/block), source cue (hub/built-in/opt), source chip suffixes.
- Hub result cards: source cue via the badge mapping (`hub`→accent), the
  "Installed · <scan_verdict>" cue from the search `installed` map, the
  per-source counts line and "Timed out: <sources>" note (see above).
- Update all: success toast = the response's `message`, else `error`, else
  "Skills updated" (the ActionResponse body is advisory; mobile ignores it).
- Registry position as landed: `skills` sits after `model`/`toolsets` and
  before `plugins`/`providers`/`keys` (locked order). The row carries
  `qml/settings/skills.qml`; the section page binds the app-wide `Skills`
  instance (main.qml) and the smoke driver's own instance.
- Smoke: 53 driver checks (SettingsSmoke.qml skills phase) + the
  `skills::smoke_check` table row; the fixture mutates in memory so the
  re-list assertions are real (install adds, uninstall removes, toggle flips).


## Toolsets section (E3.7 — traces + decisions before code, 2026-10-15)

Traced mobile sources (read-only): `ui/toolsets/ToolsetsViewModel.kt`
(toggle `:61-100`, load `:44-59`), `ui/toolsets/ToolsetDetailViewModel.kt`
(setToolset `:77`, loadConfig `:84`, selectProvider `:124`, saveEnvVar
`:168`, clearEnvVar `:203`, reveal/hide `:229-250`, runPostSetup + poll
`:258-317`, closePostSetup `:319`), `ui/toolsets/ToolsetsScreen.kt` (list rows, filter row
`:140-180`), `ui/toolsets/ToolsetDetailScreen.kt` (delete confirm
`:95-130`, provider card `:252-395`, env row `:396-530`, PostSetupRunner
`:578-660`, status text/type `:681-730`), `data/model/ToolsetConfig.kt`,
`data/remote/HermesApiService.kt:498-529,1010-1015`, `ui/common/
SharedComponents.kt:295-310` (StatusFilter). One bullet per fact.

### Toolset list (ToolsetsViewModel.kt)
- Load: `GET api/tools/toolsets` → bare `List<Toolset>` (`:44-59`); SWR cache
  per data scope. Desktop: no SWR (engine serial inbox, config/logs
  precedent); the list loads on section activation, re-loads after every
  completed toggle (see below).
- Row title: `label ?: name.replaceFirstChar(uppercase)` (ToolsetsScreen.kt
  `:150-152`). Body: `description?`, then `tools?` as a chip strip when
  non-empty (`:170-200`).
- Cues: the row's Switch is `enabled`; `available?` / `configured?` are
  decoded (E3.2 `Toolset`) but NOT rendered by the mobile list — desktop
  renders them as text cues in the list row (card brief asks for
  enabled/available/configured cues; recorded as a desktop addition, not a
  mobile behavior).
- Search: client-side over `name`, `label`, `description`
  (ToolsetsScreen.kt `:72-80`, case-insensitive contains).
- Status filter: `StatusFilter {ALL, ENABLED, DISABLED}` on `enabled`
  (SharedComponents.kt `:295-310`).
- Toggle: `PUT api/tools/toolsets/{name}` body `{enabled: !current}`
  (ToolsetsViewModel.kt `:61-100`, `ToolsetToggleRequest(targetEnabled)`).
  OPTIMISTIC: the row flips before the call; on failure it reverts and shows
  toast `Failed to toggle toolset: <msg>`. NO confirm dialog (non-destructive).
  Mobile does NOT re-list after a toggle success (it only re-writes its own
  cache); desktop re-loads the list after every completed toggle per the
  card's locked rule ("every completed action re-loads its view") — a
  delta that keeps the server as the source of truth.
- Row click → drill-in to detail keyed by `name` (ToolsetsScreen.kt `:160-168`).

### Toolset detail — config load (ToolsetDetailViewModel.kt `:55-100`)
- `GET api/tools/toolsets/{name}/config` → `ToolsetConfigResponse` (E3.2
  struct). `has_category`, `providers`, `active_provider?`,
  `active_search_backend?`, `active_extract_backend?` (web toolset only).
- Default expanded provider (claimed once per detail view; refreshes never
  yank the user's open/collapsed choice): first provider where
  `is_active || name == active_provider`, else the first provider
  (`ToolsetDetailViewModel.kt:84-116`). Implemented as
  `ToolsetConfigResponse::default_expanded_provider` (E3.2).
- Web-toolset chips: when `active_search_backend` / `active_extract_backend`
  are set, mobile shows `toolset_web_search_active` / `toolset_web_extract_active`
  label chips above the provider list (ToolsetDetailScreen.kt `:200-215`).
  Desktop renders the same two cues as text lines.
- Switching toolsets: mobile `setToolset(name)` drops ALL prior state
  (config, revealed secrets, running post-setup) so one toolset never bleeds
  into another (`:70-76`). Desktop: `setToolset` = a fresh detail snapshot.

### Provider select (`:124-166`)
- `PUT api/tools/toolsets/{name}/provider` body `{provider}` (provider only;
  `profile` never sent). Response `ToolsetProviderSelectResponse{ok, name?,
  provider?, needs_nous_auth (def false), feature?}`.
- Guard: a second select while one is in flight is ignored
  (`selectingProvider != null`); the button is disabled while selecting.
- Success toast: `needs_nous_auth` → `Backend set to <p> — needs Nous Portal
  sign-in to activate`; else `Backend set to <p>`. Failure toast `Failed to
  select backend: <msg>`.
- Optimistic local patch on success: `activeProvider = p`, `isActive` flipped
  per row (no reload). Desktop follows this and additionally re-loads the
  config after success (locked rule; cheap, and it refreshes
  `active_search_backend`).
- Nous cue: a provider with `requires_nous_auth` shows the sign-in hint text
  under the body (ToolsetDetailScreen.kt `:350-356`, `toolset_nous_signin_hint`).
  The `needs_nous_auth` response cue is surfaced in the toast only (mobile
  ToolsetConfig.kt comment: the keys are written but the row stays inactive
  until Portal sign-in).
- "Use this backend" button shown only when `!is_active` (`:344-348`).

### Env editor (`:168-250`, ToolsetDetailScreen.kt `:396-530`)
- Save: `PUT api/tools/toolsets/{name}/env` body `{env: {KEY: value}}` — ONE
  pair per call (`:179`). Blank input is never sent (`saveEnvVar` returns on
  `value.isBlank()`, `:172`). Blank = "leave unchanged" server-side
  (ToolsetConfig.kt `:17`). Response `ToolsetEnvUpdateResponse{ok, name?,
  saved [], skipped [], is_set {}}`.
- Success: toast `Saved <KEY>`; the row's `isSet` is patched to `true`
  (`patchEnvIsSet`). Failure: toast `Failed to save <KEY>: <msg>`.
  Desktop delta: patch `isSet` from the response `is_set[KEY]` when present
  (falls back to true), so a server-side skip is not shown as "set".
- Allowlist: the category env-var allowlist is enforced SERVER-side (the
  `skipped[]` answer). The mobile UI only offers the provider's declared
  `env_vars` keys, so desktop does NOT duplicate the allowlist client-side
  (no invented gate); the `skipped[]` list is shown in the toast.
- Reveal: `POST api/env/reveal` via E3.1's shared `reveal_env_var`
  (`EnvVarRevealRequest{key}`), NO confirm (`:229-240`). Enabled only when
  `is_set`. Revealed value shown monospace until hide. Reveal failure toast
  `Failed to reveal <KEY>: <msg>`. Secrets never logged.
- Clear: `DELETE api/env` with body `{key}` via E3.1's shared
  `delete_env_var` (`hasBody = true`). DESTRUCTIVE → CONFIRM dialog
  (`toolset_delete_env_title/message`, confirm button in the error color,
  cancel). Enabled only when `is_set`. On success: `isSet=false`, revealed
  value dropped, toast `Cleared <KEY>`. Failure toast `Failed to clear <KEY>: <msg>`.
- Edit row: a single-line field (`value` state) with save/cancel; visibility
  follows the reveal state.

### Post-setup runner (`:232-310`, ToolsetDetailScreen.kt `:578-660`)
- Shown when the provider has a `post_setup` key. Hint copy differs when
  `status == "ready"` (installed hint + badge `installed`).
- Run: `POST api/tools/toolsets/{name}/post-setup` body `{key}` →
  `ToolsetPostSetupResponse{ok, pid?, name?, key?}`. `ok != true` → toast
  `Failed to start setup: spawn rejected`; transport failure → toast
  `Failed to start setup: <msg>`; both clear the runner state.
- Poll: action name = `spawn.name ?: "tools-post-setup"`; loop `while
  isActive { delay(1200); GET api/actions/{name}/status }` (default
  `lines=200`, E3.1 `get_action_status`). A failed poll is SKIPPED silently
  and the loop continues (transient-failure tolerance). Each good answer
  copies `lines` (kept if absent), `running = (running == true)` and
  `exit_code`. TERMINAL = `running != true` (absent `running` counts as
  done) → `loadConfig()` (readiness pills refresh) and the loop ends.
- Exit cue: `exit_code == 0` → `toolset_post_setup_done_ok` (primary color),
  else `toolset_post_setup_done_fail` (error color).
- Re-entry: a second run while `running` is ignored; the Run button becomes a
  disabled "running" button with a spinner while running; the log tail (max
  180 dp, monospace, scroll) shows when running or lines exist.
- `closePostSetup` cancels the poll job and clears the runner state.
- Desktop: the poll is an engine-owned tokio task (ticks back into the engine
  inbox); the cadence (1200 ms, delay-first) and the terminal test are
  mirrored exactly. Desktop delta: none on the cadence. Like mobile, a failed poll tick is
  skipped and there is no retry cap; the operator stops watching with
  closePostSetup (which aborts the poll task).

### Shared-state rules (mobile ToolsetDetailViewModel NOTE block)
- The mobile VM is shared; the toolset name is set per entry (`setToolset`)
  — desktop keys the engine's detail state by toolset name the same way
  (switching the detail name resets the detail snapshot).

### Desktop decisions locked for E3.7
- Engine: `src/toolsets.rs` (Qt-free pure core + tokio engine task, the
  config.rs/logs.rs split). Bridge: `src/toolsets_bridge.rs` (ONE QObject
  `Toolsets` for both the list and the detail view — the detail page gets
  the same instance from the list page via a Loader property, so there is
  exactly one engine per section). QML: `qml/settings/toolsets.qml` (list +
  Loader) and `qml/settings/toolsets_detail.qml` (detail page).
- Rendering transport: a list of ROW JSON strings per view (`toolsetRows`,
  `providerRows`), parsed by QML with `JSON.parse`. Desktop delta from the
  config section's parallel-array precedent: provider → env-var is a
  two-level tree, parallel arrays cannot carry it without QML-side joins.
  QML parses; it does not filter, compute readiness, or validate.
- Readiness cues computed in Rust (`provider_status_text` /
  `provider_status_kind`): the `status` field (`ready` / `needs_keys` /
  `needs_auth` / `needs_setup`) with the legacy fallback (no `status` →
  ready iff no env vars or all set), mirroring `statusTextRes`/`statusType`.
- Destructive gate: `RequestDeleteEnv` → `pending_delete_key`; the actual
  DELETE only on `ConfirmDeleteEnv`; `CancelDeleteEnv` clears it. Reveal
  needs no gate (mobile parity).
- Post-setup poll: engine-owned tokio task holding an `Arc<RestClient>`;
  ticks are internal ops (`PostSetupTick`) into the engine inbox so the
  engine stays responsive while an install runs (mobile runs it on a
  separate coroutine too).
- No WS event arms (no change-push events exist — see E3.2 section).
- Smoke: canned in-memory fixture (two toolsets, one with providers + a
  post-setup key); the fixture records `last_write_call` / `last_write_body`
  exactly like the config fixture (path + method + body assertions); the
  Rust check table row asserts the pure math (env blank-skip body, toggle /
  provider / post-setup request JSON shapes, the poll terminal rule).
- Out of scope (recorded): the mobile `ToolsetDetailScreen` edit-row keyboard
  shortcuts and Compose animations; the `profile` scoping members (never set
  by mobile — desktop sends none).

## Plugins section (E3.10 — traced mobile facts before code, 2026-10-15)

Traced (read-only) from `../hermes_mobile/app/src/main/java/com/m57/hermescontrol/`:
`ui/plugins/PluginsViewModel.kt` (the whole VM), `ui/plugins/PluginsScreen.kt`,
`ui/plugins/components/{CatalogPluginsView,PluginDetailDialog}.kt`,
`data/ws/{PluginManageRepository,PluginRemovalRepository,PluginManageModels}.kt`,
`data/ws/contract/PluginsManageParams.kt`, `data/model/PluginInfo.kt`. REST
table + derivations are the E3.3 ones (§"Skills + plugins typed surface");
the bullets below record only what the E3.10 engine/UI consume.

### Installed list, derivations, row actions

- Load: `getPlugins()` = `GET api/dashboard/plugins/hub` → `plugins` +
  `orphan_dashboard_plugins` + `providers` (`PluginsViewModel.kt:139-203`).
  Orphans are mapped by mobile into synthetic `PluginInfo` rows (`:150-158`);
  desktop keeps them as read-only `name` + `description` rows (no actions),
  per the E3.3 note.
- Derived (engine pure fns, `PluginInfo.kt:20-29`): `enabled =
  runtime_status == "enabled"`; `installed = runtime_status in
  {enabled, disabled}`; `removable = can_remove && source in {user, git}`.
- Enable/disable toggle (`togglePlugin` `:327-370`): optimistic flip of
  `runtime_status` to `enabled`/`disabled`, then `POST .../{name}/enable`
  or `/disable`; failure reverts + toast. NO confirm dialog on mobile.
- Activate (`activatePlugin` `:372-386`, the button shown for NOT-installed
  rows, `PluginsScreen.kt:686-693`): `POST .../{name}/enable`, then re-list.
- Visibility (`togglePluginVisibility` `:566-592`): body
  `{"hidden": !user_hidden}` (`mapOf("hidden" to targetHidden)`); the button
  renders only when `installed && has_dashboard_manifest`
  (`PluginsScreen.kt:637`); success → toast + re-list.
- Rescan (`rescanPlugins` `:302-325`): `GET api/dashboard/plugins/rescan`,
  then re-list (`rescanBusy` gates the button).
- Refresh model: every completed action re-lists with `loadPlugins(forceRefresh
  = true)` (REST manual; no change-push events — E3.3 lock).
- Row busy: one row at a time (`rowBusy` = plugin name; `setRowBusy` /
  `clearRowBusy` `:614-620`); every row action is disabled while busy.
- Auth hint: `auth_required` → ERROR badge; `auth_command` shown as TEXT only
  (`PluginsScreen.kt:590-595,627-633`). Mobile never executes it — the desktop
  never executes it either (AGENTS: auth_required commands must not auto-run).
- Slots: `dashboard_manifest.slots` joined as a text line
  (`PluginsScreen.kt:616-624`).

### Uninstall (WS `plugins.manage` action `remove`)

- Gate: `requestRemovePlugin` only when `removable` (`:388-392`); confirm
  dialog (`PluginsScreen.kt:167-194`), then `confirmRemovePlugin` (`:399-482`).
- Wire: `PluginsManageParams(action="remove", name=<name>)` through
  `PluginRemovalRepository.remove` (`PluginRemovalRepository.kt:15-23`) →
  `PluginRemovalResult {ok, name?, error?}`. Failure toast
  `Failed to uninstall plugin: <error>`; success → re-list via REST
  (`getPlugins`) and toast `Plugin uninstalled successfully` (or the
  "still appears" warning when the row survives, `:450-455`).

### Update + consent (#1282)

- `updatePlugin(name)` (`:484-487`) sends `POST
  .../{name}/update` with `accept_capabilities = false`. If the result
  carries `consent_required`, the consent dialog opens with
  `capabilityDelta` lines (`delta_lines`, else `delta` rendered as
  `key: a, b`) (`:523-528`, `PluginsScreen.kt:136-165`). Confirm →
  `confirmPluginUpdate` re-posts with `accept_capabilities = true`
  (`:493-499`). `!ok` → toast `Failed to update plugin: <error|Update refused>`;
  `unchanged` → toast `Plugin is already up to date`; otherwise toast
  `Plugin updated successfully` + re-list. HTTP success alone is NOT success.
- The update button renders only for `installed && can_update_git`
  (`PluginsScreen.kt:657`).

### Catalog tab + install

- Catalog load: `GET api/dashboard/plugins/catalog` (`loadCatalog`
  `:629-658`, entries only; `removed` is not rendered on mobile).
- Filters (`PluginsScreen.kt:111-132`): query matches `displayName`,
  `description`, `maintainer`, or any `capabilities.provides_tools` entry
  (case-insensitive); tier chip `null | official | community`
  (`isOfficial = tier == "official"`).
- Row states (`CatalogPluginsView.kt:216-283`): `installed && update_available`
  → Update button; `installed` → installed badge; otherwise Install.
- Catalog install (`installCatalogPlugin` `:668-707`): `POST
  api/dashboard/agent-plugins/install` with `identifier = entry.repo ?: ""`,
  `catalog_name = entry.name`, `force` (true for the Update path), `enable =
  true`. Success → toast `Plugin "<displayName>" installed successfully` +
  re-list installed + re-list catalog (`isRefresh = true`).
- Catalog detail: mobile's `DetailDialog` over `toDetailRows()` (read-only;
  `PluginsScreen.kt:364-370`).
- URL install (`installPluginFromUrl` `:217-259`): `identifier` = trimmed
  input (empty → toast `Please enter a plugin identifier`), `force`,
  `enable` toggles; NO `catalog_name`. Success clears the input and re-lists.
- Mobile puts the URL install inside a `ModalBottomSheet`; the desktop
  renders it as an inline section on the Installed sub-view (layout delta).

### Providers editor (REST `PUT api/dashboard/plugin-providers`)

- `savePluginProviders` (`:269-300`): `memory_provider` = `""` when the
  built-in sentinel is selected (`PluginsUiState.MEMORY_PROVIDER_BUILTIN`),
  else the selected option; `context_engine` = selected engine (default
  `compressor`). Both keys ride verbatim (`""` is NOT null). Success → toast
  `Plugin providers saved` + re-list; failure → toast
  `Failed to save providers: <error>`.
- Options come from the hub's `providers.memory_options` /
  `context_options` (empty options → the whole section is hidden on mobile,
  `PluginsScreen.kt:271`).
- Delta (recorded, NOT ported): the "Manage" button that opens
  `MemoryProviderDetailKey` (`PluginsScreen.kt:422-437`) → the memory-provider
  detail screen (`api/memory/providers/*`) is out of E3 scope (E3.3 delta).

### Plugin settings (WS `plugins.manage`) + detail dialog

- Open (`openPluginDetail` `:709-753`): ANY row opens the detail dialog
  (installed, orphan) — mobile does not gate on `has_dashboard_manifest`.
  The dialog calls WS `plugins.manage` action `list` (profile injected by
  the WS layer) and matches `row.key == plugin.name || row.name == plugin.name`
  (`:722`). Settings render only when the matched row carries a non-empty
  `settings_schema` (`PluginDetailDialog.kt:144`); `has_dashboard_manifest`
  governs ONLY the visibility button. Recorded: the locked D3 wording
  ("settings dialog ONLY where the manifest shows a settings surface") is not
  what the mobile source does — the desktop follows the mobile source.
- Seed edits (`:723-734`): every NON-secret field →
  `value ?: default` rendered as text (`JsonPrimitive.content` for
  primitives, `toString()` for objects/arrays, `""` for null).
- Save (`savePluginSettings` `:775-899`), per schema field in order:
  - `SECRET`: NOT sent over WS. When the raw text is non-blank AND `env` is
    set → `PUT api/env` `EnvVarUpdate {key: env, value: raw}` (no `profile`,
    the E3.1 `update_env_var` client); a failing env write aborts the save with
    `Failed to update secret <env>: <error>`. Secret values never log.
  - `STRING`: `JsonPrimitive(raw)` (empty string IS sent).
  - `NUMBER`: `raw.trim()` → long, else double; blank → field omitted; a
    non-numeric non-blank value aborts with `<label>: expected a number`.
  - `BOOLEAN`: `raw.trim().equals("true", ignoreCase)` → JSON bool (always
    sent).
  - `ENUM`: when `choices` non-empty, `raw.trim()` must be one of them, else
    `<label>: must be one of <choices>`; sent as the trimmed string.
  - `JSON`: blank → `JsonPrimitive("")`; else `Json.parseToJsonElement(raw)`
    (parse error aborts the save with `Failed to save settings: <message>`).
- Non-empty `values` → WS `plugins.manage` `{action: "settings", key:
  canonicalKey (= row.key ?: name), values: {...}}` (`PluginManageRepository.
  saveSettings` `:24-36`). Result `{ok, name?, written?, plugin?, error?}`;
  `!ok` → `Failed to save settings: <error>`; a returned `plugin` replaces the
  row and re-seeds edits (toast `Plugin settings saved`). With NO typed
  values (secrets-only or empty schema) NO `settings` action is sent; the
  edits drop the secret keys and the toast is `Plugin settings saved`.
- `PluginSettingField` / `PluginSettingFieldType` / `AgentPluginRow` as
  already typed by E3.3 (`src/params.rs`); the typed `list`/`settings`/`remove`
  params for `plugins.manage` are the E3.3 `PluginsManageParams` (profile
  EXCLUDED — WS-injected).
- Server diagnostics: the row's `servers[]` render as one line per server
  (`state` → fixed copy, `sentence` appended) (`PluginDetailDialog.kt:130-270`).
  Mobile's copy table covers 7 states; the desktop covers the fixture's 9
  (E3.3 drift) — the two extra states fall back to the `unknown` line.

### Engine-layer decisions (locked D3 architecture, applied)

- Section files: `crates/hermes-app/src/plugins.rs` (Qt-free engine + pure
  fns), `plugins_bridge.rs` (QObject `Plugins`), `qml/settings/plugins.qml`;
  one `SETTINGS_SECTIONS` row + the qrc-map row (`build.rs`); smoke check
  appended to `settings_smoke.rs`; no new argv, no `run.sh` edit.
- REST: own per-profile `RestClient` (config.rs `op_activate` shape).
- WS: own `WsClient` per activated profile, used ONLY for `plugins.manage`
  (`list`/`settings`/`remove`). No WS event arms.
- Deltas recorded: SwrCache not ported (E3.4 precedent); the orphan rows are
  read-only; the install sheet is inline; the memory-provider detail link is
  out of scope; `auth_command` is displayed, never run.
- Confirm gates: remove (dialog) and update-consent (dialog) only — exactly
  the mobile gates. Enable/disable has NO confirm on mobile; the desktop
  matches (no confirm) and says so in the QML.

## E3.6 settings model section (2026-10-15)

Mobile sources traced (read-only `../hermes_mobile/`): `app/src/main/java/com/m57/hermescontrol/ui/model/ModelScreen.kt`,
`ui/model/ModelViewModel.kt`, and the three dialogs/cards the card named, which live under
`ui/model/components/` (card paths `ModelPickerDialog.kt`/`MoaConfigDialog.kt`/`ModelCapabilitySummary.kt`
are correct by filename only; the directory is `components/`). Engine wire shapes are E3.2's
`crates/hermes-proto/src/rest/model.rs` (table above, not repeated).

### Screen anatomy and what each control actually calls
- Settings card (`ModelScreen.kt` `ModelSettingsSection` :320-430): three rows — MAIN model
  (`Change` → `openMainModelPicker`), AUXILIARY tasks (`Configure` → `AuxTasksDialog`), MOA
  (`Configure`, enabled only once the MoA config loaded, value `"N ref · agg/short-model"`).
- Provider catalog (`ModelScreen.kt` `ProviderCard` :715+, `PinnedSectionCard` :579+): a model click
  calls `viewModel.selectModel(slug, model)` (:195, :230). The active profile is shown in the cards
  (`activeProfile?.provider == slug && activeProfile.model == model` :830) — "current" highlighting.
- Model picker (`components/ModelPickerDialog.kt`): reusable, used by the MAIN row (`:263-276`),
  the AUX change (`:289-300`); provider expansion + free-text search over provider name/slug/model
  (`filteredProvidersWithModels`); capability cue per row via `ModelCapabilitySummary`.
- Aux dialog (`ModelScreen.kt` `AuxTasksDialog` :478-575): six fixed tasks (`AUX_TASKS`,
  `ModelViewModel.kt:40-48`: vision, session_search, summarizer, code_exec, computer_use, web_search).
  Each row shows `auto (use main model)` or `provider · model|(provider default)`; `Change` →
  aux picker; footer `Reset all to auto` (`__reset__`).
- MoA dialog (`components/MoaConfigDialog.kt` :46-210 editor, :395-492 slot picker): preset chips
  (select), `Set default` / `Delete` (only when >1 preset), new-preset name + add (seeds from the
  current preset, else from the top-level config), reference list (`Change` per slot, `Remove` when
  >1), `Add reference` (appends a copy of the AGGREGATOR slot), aggregator `Change`; `Save` →
  `saveMoaConfig(draft)`; Cancel dismisses. Inline slot picker = provider/model search + `Back`.

### The five write call sites (what each user intent maps to)
- `ModelViewModel.kt:340` MAIN picker → `POST api/model/set {scope:"main", provider, model}`.
- `ModelViewModel.kt:402` MAIN confirm-resend → same request with `confirm_expensive_model: true`.
  Trigger: `:352` `confirm_required == true` → dialog (`modelPickerConfirmMessage`) → Continue
  re-POSTs; Cancel drops it (`dismissModelPickerConfirm`).
- `ModelViewModel.kt:478` AUX change → `POST api/model/set {scope:"auxiliary", task, provider, model}`.
- `ModelViewModel.kt:518` AUX reset-all → `POST api/model/set {scope:"auxiliary", task:"__reset__",
  provider:"", model:""}`.
- `ModelViewModel.kt:627` PROFILE model (the catalog click, `selectModel`) →
  `PUT api/profiles/{activeName}/model {provider, model}`; the active name is the cached
  `uiState.activeProfile.name` or a fresh `GET api/profiles/active` when uncached (:598-622).
- MoA save (`saveMoaConfig`, :558-589) → `PUT api/model/moa` with the WHOLE config (not a preset).
  No wire op for MoA preset selection/default/delete — those are draft-only (local to the dialog).

### Load and post-action reloads
- `loadAll` (:120-222): GET `api/profiles/active`, `api/profiles`, `api/model/auxiliary`,
  `api/model/moa` concurrently (phase 1, rendered as soon as they land), then the catalog
  (`ModelCatalogStore.ensureLoaded(forceRefresh = refresh)`, phase 2).
- `loadQuick` (:225-280, after every assignment/profile write): active profile + profiles +
  aux (NOT moa, NOT catalog). The MoA save does not re-list — it replaces `moaConfig` from the PUT
  response (:568-576).
- `loadModelCapabilities` (:282-319): `GET api/model/info` (`?profile=` when a scope is pinned).
  Its ONLY use on mobile is enrichment: `withModelInfoCapabilities` merges the canonical row into
  the matching provider's per-model capability map (:306-313). The screen never RENDERS
  `modelInfo` (grep-verified: no `modelInfo` reference in `ModelScreen.kt`).

### Delta — catalog transport (recorded, card-locked)
- Mobile's catalog is WS `model.options` through `ModelCatalogStore` + `ModelOptionsRepository`
  (`data/ws/ModelOptionsRepository.kt:22`, `ModelCatalogStore.kt:161-205`). The E3.6 card locks
  the desktop catalog to REST `GET api/model/options` (`refresh` + `include_unconfigured` both sent).
  The result shape is the same `ModelOptionsResponse` (E3.2 `rest/model.rs`), so the desktop never
  consumes the WS result here. WS is not used by the desktop Model section.
- Writes on mobile never go over WS config.set / model.* — the ViewModel's only write channel is REST
  (grep: no `WsClient`/`config.set` call in `ui/model/`). So the chat composer's model switch
  (session-scoped `/model`, mobile `ModelPickerDialog` reuse for in-session hot-swap, #589) stays
  out of this section (T8/chat territory, locked).

### Delta — card-spec items the mobile screen does not have
- "Worker-profile picker": mobile has NO profile picker on the model screen. `GET api/profiles` is
  read only to find the ACTIVE profile's row (`ModelViewModel.kt:160-165`); the profile SWITCH
  (`POST api/profiles/active`, `ProfileSwitchCoordinator.kt:60`) is a separate, app-wide flow not
  on this screen. Desktop shows the active profile's name + its model/provider and writes that
  profile's model (`:627`); no profile switching here (recorded, not dropped).
- "Info header with context lengths": mobile renders no `api/model/info` header (see above). The
  card's step-3 header is kept as a desktop addition: active main model + `effective_context_length`
  (plus the auto/config values); no new REST call (the same GET feeds the enrichment).
- Pinned models (`AuthManager.getPinnedModels`, `PinnedModel`, pin/unpin, 15-cap): mobile-local
  preference store with no wire surface (`ModelViewModel.kt:658-698`, the E3.2 "out of scope"
  recorded delta). Not ported here; the picker shows the full catalog only.
- Component paths: the card's three dialog/summary files are `ui/model/components/*.kt`.

### Desktop decisions locked for E3.6
- Engine `crates/hermes-app/src/model.rs` (Qt-free, serial inbox loop like config.rs); bridge
  `model_bridge.rs` (QObject `ModelSettings`, property/invokable names explicit `cxx_name`); QML
  `qml/settings/model.qml`. Section row `{id: "model", label: "Model", qml_path:
  "qml/settings/model.qml"}` appended after `config`.
- Write requests are built by PURE descriptors (`WriteCall`: method + path + JSON body) so the
  wire shape is asserted without sockets: `settings_smoke.rs` row `model section: write descriptors`.
- Picker target is an explicit engine state (`main | profile | aux:<task> | moa-ref:<i> | moa-agg`);
  every catalog click dispatches on it. The default target is `profile` (mobile's card click).
- MoA is an engine-owned DRAFT (`moa_saved` vs `moa_draft`). Preset/slot/default/delete edits never
  touch the wire; only Save PUTs the whole config. Numeric text inputs are parsed in the engine and
  surface a typed inline error (no silent coercion); Kotlin defaults (`loud`, 4096, enabled true)
  come from the proto types.
- No writes on load: `activate` + `refresh` issue only GETs (the load plan has no WriteCall).
- Fixture mode (`--settingssmoke` only) is in-memory canned REST, like config.rs.

## Keys section (E3.5 — decisions + traced facts before code, 2026-10-15)

Traced mobile sources (READ-ONLY, `../hermes_mobile/app/src/main/java/com/m57/hermescontrol/`):
`ui/keys/KeysViewModel.kt` (whole file), `ui/keys/KeysScreen.kt` (whole file),
`data/model/EnvVarConfig.kt` (EnvVarConfig / EnvVarRevealRequest /
EnvVarRevealResponse / EnvVarUpdate / EnvVarDeleteRequest), `res/values/strings.xml`
(`keys_*` strings, `:1351-1377`). REST surface: E3.1's
`crates/hermes-proto/src/rest/config.rs` (`get_env_vars` / `update_env_var` /
`delete_env_var` / `reveal_env_var` / `restart_gateway`).

- **Wire table (mobile verbatim, `HermesApiService` `:817-833`, `:428-429`)**:
  `GET api/env` → `Map<String, EnvVarConfig>`; `PUT api/env` body
  `EnvVarUpdate{key, value, profile?}` (any 2xx = success); `DELETE api/env`
  body `EnvVarDeleteRequest{key, profile?}` (`hasBody=true` — the DELETE
  carries JSON, see E3.1); `POST api/env/reveal` body
  `EnvVarRevealRequest{key, profile?}` → `EnvVarRevealResponse{key, value}`;
  `POST api/gateway/restart` with an explicit `{}` body (E3.1 restart
  correction; mobile posts it bodyless).
- **EnvVarConfig fields** (`EnvVarConfig.kt`): `is_set` (required),
  `redacted_value?`, `description?`, `url?`, `category?`, `is_password`
  (required). The `profile` field exists on every request model but the
  desktop has no profile-scoped env consumer — always omitted (same delta as
  E3.4 config).
- **Category grouping** (`KeysViewModel.buildCategoryList`): blank/absent
  category → `"Other"`; known order `CATEGORY_ORDER` = LLM Providers, Tool
  API Keys, Messaging Platforms, Agent Settings; any other category name
  sorted alphabetically AFTER the known ones; `Other` therefore sorts among
  the unknowns (alphabetical).
- **Search** (`KeysScreen.kt` filteredCategories): case-insensitive substring
  over the KEY NAME or the `description`; the category chip then filters
  within the search result. Empty result with rows present → "No matching
  keys" (`keys_no_matching_*`); zero env rows at all → "No environment keys
  reported" (`keys_empty_*`).
- **Display derivation** (`KeysScreen.kt` `EnvVarCard`): revealed value when
  revealed; else `redacted_value` (fallback `••••••••••••`) when `is_set`;
  else "Not configured" (`keys_label_not_configured`, dimmed). Status badge:
  "Configured" (SUCCESS) when `is_set`, else "Not Set" (WARNING). The
  reveal (eye) affordance and copy affordance show only when `is_set`
  (reveal) / revealed-and-non-empty (copy). `is_password` is decoded and
  carried but NOT used for display on mobile (both the add dialog and the
  inline edit field mask by default with an eye toggle regardless) — the
  desktop follows the same rule (recorded: no per-key widget switch).
- **Reveal** (`revealKey`/`hideKey`): reveal stores `revealedValues[key]`
  from the response; hide removes it. Failure toast `"Failed to reveal key:
  …"`. Copy copies the revealed value and toasts `keys_copied_toast`
  ("Copied key value to clipboard").
- **Edit** (`updateKey`, EnvVarCard inline form): `PUT api/env` with the
  typed value (no trim); success toast "Key updated successfully", then
  `keysChanged = true` and a forced re-list. Failure toast "Failed to update
  key: …".
- **Add** (`addKey`, AddKeyDialog): trims name and value; blank either →
  toast "Key and value are required" (no request). Success → dialog closes,
  fields cleared, toast "Key added successfully", `keysChanged = true`,
  forced re-list. Failure → toast "Failed to add key: …" (dialog stays open
  with its content — `isAddingKey` clears, `showAddDialog` stays true).
- **Delete with confirm** (`requestDeleteKey` → `confirmDeleteKey` →
  `deleteKey`): the confirm dialog (`keys_dialog_delete_*`, message names the
  key and says changes take effect after restart) is an engine-owned gate
  (`delete_target`): nothing hits the wire until confirm. `deletingKeys` set
  shows a spinner on that row; success → toast "Key deleted successfully",
  `keysChanged = true`, forced re-list; failure → toast "Failed to delete key:
  …".
- **Gateway restart prompt** (`RestartBanner`, `KeysScreen.kt`): pinned at
  the top of the list while `keysChanged` is true; copy
  `keys_restart_title` "Gateway restart required" + `keys_restart_desc`
  "Environment changes take effect after a gateway restart."; action
  `keys_restart_action` "Restart gateway". Mobile fires the restart WITHOUT a
  confirm; the card (locked) makes it CONFIRM-able on desktop — the engine
  owns a `restart_confirm` gate (request → dismiss | confirm). Success →
  `keysChanged = false`, toast "Gateway restart initiated"; failure → toast
  "Failed to restart gateway: …", banner stays. `isRestartingGateway` disables
  the button while in flight.
- **Load** (`loadKeys`): a SWR-cached fetch on mobile; desktop engine fetches
  straight (no cross-profile cache — same delta as E3.4). Spinner only while
  NO rows exist yet (`state.isLoading && !hasAnyVars` → skeleton, KeysScreen
  `:~196`); a re-list after a write keeps the existing rows on screen (the
  desktop's own choice, mirroring that cold-path-only skeleton). Failure with no rows →
  ErrorState "Failed to load keys: …" with retry; failure with rows → the
  error stays in the state (never blanks the list).
- **Auth**: a 401 on any call surfaces the typed message
  `AUTH_STALE_MESSAGE` ("Authentication token has expired. Please log in
  again.") and sets the stale-auth flag (E3.4 pattern).
- **Secret handling (house rule, card step 4)**: revealed values and the
  PUT `value` are never logged; the engine's snapshot carries the revealed
  value only to the GUI-thread bridge for display/copy. The snapshot and row
  types carry manual `Debug` impls that redact the revealed value, and the
  smoke/fixture reveal value is an obviously fake placeholder.

### Desktop decisions locked for E3.5

- Engine `crates/hermes-app/src/keys.rs` (Qt-free, tokio sidecar, mpsc
  snapshots — config.rs shape). Bridge `keys_bridge.rs` QObject named
  `EnvKeys` (QML id `envKeys`): the QML type name `Keys` collides with
  QtQuick's `Keys` attached property, so it is not used.
- Rows are parallel QStringList arrays (config/cron precedent); bool cells
  ride as `"true"`/`"false"`.
- Category filter: `activeCategory == ""` = All chip; counts ride as a
  parallel `categoryCounts` array. Group headers render inline in the list
  when showing All (mobile `SectionHeader` parity; the chips replace the
  icon set — recorded delta: no per-category icons on desktop).
- Mobile's per-category `toggleCategory` expand/collapse exists in the VM
  but the screen never calls it (grep-verified) — not ported.
- Add and edit field buffers (text the user is typing) live in QML, the same
  way E3.4 keeps its field text; the engine owns the validation, the
  pending/in-flight flags, the dialog-open flag and every wire call.
- Post-write re-list: forced re-GET, keeps rows visible (no spinner flip).
  A successful write also DROPS that key's revealed value (mobile keeps a
  stale revealed value after save until hidden — recorded delta, desktop is
  stricter on purpose so a revealed secret never outlives its write).
- Copy goes through QML `TextEdit.copy()` on a hidden field (Qt 6 QML has no
  clipboard object; the cxx-qt-lib clipboard binding is out of scope).
- Smoke: `keys.rs::smoke_check` (pure body pins via `serde_json::to_value` of
  the proto request types + one fixture engine run asserting exact
  `last_call` strings for PUT/DELETE/reveal/restart and both confirm gates)
  is the one row appended to `settings_smoke.rs::CHECKS`. The QML driver
  (`SettingsSmoke.qml`) grows only: the registry length 1→2 assertion and a
  switch to `keys` and back through the registry.
- Out of scope (recorded): credential pool, provider keys beyond `api/env`
  (other sections), WS events (none exist for env — E3.1 negative pin).

## Providers + credentials section (E3.8 — decisions before code, 2026-10-15)

Mobile sources traced (read-only `../hermes_mobile/app/src/main/java/com/m57/hermescontrol/`):
`ui/providers/ProvidersViewModel.kt` (394 lines), `ui/providers/ProvidersScreen.kt`
(523), `ui/system/SystemViewModel.kt` (credential-pool slice only: `:80-82`
form defaults, `:255-262` loadCredentials, `:520-582` update/add/remove),
`ui/system/SystemScreen.kt:135-150` (remove ConfirmDialog),
`ui/system/components/CredentialsSection.kt` (add form),
`ui/system/components/CredentialEntryRow.kt`, `data/model/OAuthProvider.kt`,
`data/model/CredentialPoolResponse.kt`. REST surface: E3.1
(`rest/config.rs` pool) + E3.2 (`rest/model.rs` oauth*), already typed.

### Provider catalog + status row (ProvidersScreen.kt:150-254, :492-523)
- Row status cue: `loggedIn` → icon CheckCircle + label "Connected"; not
  logged in + `flow == "external"` → Link icon + "External — connect via CLI";
  else Warning icon + "Not connected". Source line `providers_via` ("via %s")
  shown when `status.source_label` is set.
- Row action (first matching wins): any flow in progress (phase not
  IDLE/DONE) → disabled "In progress…" on EVERY row; `loggedIn` +
  `disconnectable` → "Disconnect" (confirm: see deltas); `loggedIn` +
  not disconnectable → `disconnect_hint` text only; not logged in →
  "How to connect" (external) / "Connect" (others).
- Mobile renders `disconnect_hint` only; `disconnect_command` is never
  rendered on mobile (grep-verified: no consumer in ProvidersScreen.kt).

### Connect flow (ProvidersViewModel.startOAuthFlow :153-222)
- `flow == "external"` → NO network; phase SHOW_CLI shows `cli_command`
  (ExternalFlowContent :360-379).
- Otherwise phase guard (STARTING/WAITING_CODE/POLLING → no-op), then
  `POST api/providers/oauth/{id}/start`. Success phase: pkce →
  WAITING_CODE, device_code → POLLING (+ poll starts), anything else → IDLE.
  Failure → IDLE with `flowErrorMessage` (**mobile never shows it**: the
  dialog mounts only when phase != IDLE — desktop delta, see below).
- pkce (PkceFlowContent :382-427): "Open browser to authorize" →
  `Intent.ACTION_VIEW(auth_url)` (`onOpenBrowser`, ProvidersScreen :87-98);
  paste field (label `providers_code_label`); Submit → `submitOAuthCode`.
- device_code (DeviceCodeFlowContent :430-490): `user_code` in a mono chip,
  `verification_url`, `Expires in %s` (formatExpiry :388-394: "`m min
  ss`" or "`ss`"), status line from `deviceStatusLabel` (:515-523:
  pending "Waiting for authorization…", approved "Approved", denied,
  expired, error; other values → no line).

### Submit (ProvidersViewModel.submitOAuthCode :229-270)
- `code = input.trim()`; blank → `flowErrorMessage = "Paste the authorization
  code first."` (no request).
- `POST api/providers/oauth/{id}/submit` body `{session_id, code}`.
  `ok == true` → finish("approved"); else `flowStatus = status ?: "error"`,
  `flowErrorMessage = message ?: "Submission rejected"`; transport failure →
  `flowStatus = "error"` + message.

### Poll (ProvidersViewModel.pollSession :272-330)
- Cadence: `delay((pollInterval ?: 5) * 1000)` BEFORE each poll, loop while
  phase == POLLING. Desktop: same default 5 s, floored at 1 s (a server 0
  must not spin the engine — delta).
- `GET api/providers/oauth/{id}/poll/{session_id}` (TOKENLESS per
  HermesApiService.kt:780-784 comment — the typed client still stamps creds
  uniformly).
- Status: `approved` → finish; `denied`/`expired`/`error` → phase ERROR with
  `error_message ?: "OAuth flow ended ($status)"`; anything else (incl.
  missing → "pending") keeps polling.
- Failure: HTTP 4xx (`code in 400..499`, incl. 401) → ERROR with the message;
  any other failure (transport/5xx) keeps polling.

### Finish / dismiss / cancel (:332-382)
- finish: cancel poll, reload providers (forced), phase DONE with
  `flowStatus = "approved"`, toast "OAuth connected". DONE dialog → Done
  button → dismiss.
- dismiss: phase IDLE, clears provider/start/session/code/status/error;
  NO network.
- cancel (dialog dismiss-request / Cancel button): phase IDLE, state
  cleared, and if `flowSessionId` non-empty → `DELETE
  api/providers/oauth/sessions/{session_id}` (fire-and-forget,
  errors swallowed: `safeApiCall` result ignored, :364-382).

### Disconnect (ProvidersViewModel.disconnectProvider :126-151)
- `DELETE api/providers/oauth/{id}` (Unit body). Success → toast
  "Disconnected" + forced reload. Failure → toast "Disconnect failed: $error".
  Mobile has NO confirm on this call (card asks for one — desktop delta).

### REST table (already typed in E3.2 `rest/model.rs:1030-1115`)
GET `api/providers/oauth` · POST `…/{id}/start` · POST `…/{id}/submit` ·
GET `…/{id}/poll/{session_id}` · DELETE `api/providers/oauth/{id}` · DELETE
`api/providers/oauth/sessions/{session_id}`.

### Credentials pool (SystemViewModel.kt slice; CredentialEntryRow.kt; CredentialsSection.kt)
- Load: `GET api/credentials/pool` → `providers[] {provider, entries[] {index,
  label, token_preview, auth_type, last_status}}` (`loadCredentials :255-262`
  is silent on failure on mobile — desktop surfaces it inline).
- Row (CredentialEntryRow.kt:24-57): title = `label` or `(API key <index>)`
  (`index ?: 0`); `token_preview` (masked) line; `last_status` badge (ok/
  valid/active → SUCCESS, error/invalid/expired → ERROR, else NEUTRAL);
  trash IconButton → remove.
- Add form (CredentialsSection.kt): provider TextField default `"openrouter"`
  (`SystemViewModel.kt:80`), API key (required), label (optional →
  `null` when blank). Add disabled while key blank or adding. Blank key →
  toast "Key/token is required" (`:537-540`). Body
  `CredentialPoolAddRequest{provider, apiKey → wire api_key, label?}`
  (`POST api/credentials/pool`). Success → clear key + label, toast
  "Credential added", reload. Failure → toast "Failed to add credential: …".
- Remove: ConfirmDialog (SystemScreen.kt:135-150, title "Remove credential",
  destructive) → `DELETE api/credentials/pool/{provider}/{index}` (answers
  `ActionResponse`). Success → toast "Credential removed" + reload.
- The key is typed once, sent once in the POST body, never logged, never
  re-displayed (only `token_preview` comes back).

### Desktop decisions locked for E3.8
- Provider OAuth connect opens the flow URL through the desktop browser
  mechanism (QML `Qt.openUrlExternally`, i.e. QDesktopServices/xdg-open) and
  then polls. The T7 "browser sign-in unsupported" limit applies only to the
  dashboard PKCE LOGIN, not to provider OAuth. Only start/submit/poll/cancel
  REST; no embedded browser.
- Engine = one tokio task (sessions/config precedent) owning its own
  per-profile `RestClient` (verbatim `op_activate` shape from config.rs).
  The poll cadence is a `tokio::select!` deadline armed ONLY while a
  device_code session is POLLING; no WS event arms; loads on activation.
- `auth_url` is opened only when it is an `http://`/`https://` URL with no
  whitespace/control characters (desktop hardening; mobile opens any
  string). A pkce start without a safe URL → ERROR inline.
- Snapshot values carry NO secrets: the pool add key crosses the bridge once
  as a QString into the POST body and is dropped; the engine stores only the
  derived `token_preview` (`…` + last 4 chars) for the fixture pool.

### Recorded deltas (not silently dropped)
- Start failure: mobile drops to IDLE and the error is invisible; desktop
  shows it inline (phase ERROR).
- Disconnect confirm (card-mandated; mobile none). Pool remove confirm is
  mobile-parity.
- `disconnect_command`: rendered after the hint (card step text) — mobile
  renders only the hint.
- Pool entries WITHOUT an `index` are listed but cannot be removed (the
  DELETE path needs an index): desktop hides their Remove button; mobile
  would send `index ?: 0`. Desktop never deletes index 0 by accident.
- Pool/providers load failures are inline (mobile: silent for pool).
- Desktop renders the add form's provider as a free TextField (mobile:
  same free text field) — no provider dropdown in either.

### Implementation deltas (E3.8 landed, 2026-10-15)
- Start failure and an unknown flow shape both surface as an inline ERROR
  in the flow panel (mobile drops to IDLE, so its error is never shown).
- The poll loop lives in the engine task as a `tokio::select!` deadline
  armed only while POLLING; it is disarmed on approve/fail/cancel/dismiss
  and on a profile switch.
- The pkce auth URL is opened only when it is an http(s) URL with no
  whitespace or control characters; otherwise the flow goes to ERROR.
  The QML opens it with `Qt.openUrlExternally` (QDesktopServices/xdg-open).
- The add-credential key is trimmed at both ends and is cleared from the form
  only after the engine accepts it, so a failed add keeps what was typed.
  Labels are trimmed; a blank label is omitted from the POST body.
- Pool entries without an index are listed as not removable. Remove on a
  negative index is refused with a toast and sends no request.
- Fixture-only `last_call` records mutating and flow calls only (start,
  submit, poll, cancel, disconnect, pool add/remove). Catalog and pool
  refresh GETs are not recorded, so the smoke asserts the last action.
- Registry: `providers` is appended after `config`. The locked order
  (config, model, toolsets, skills, plugins, providers, keys) needs the
  model/toolsets/skills/plugins rows inserted BEFORE `providers`.

## Plugins section (E3.10 — implementation facts, 2026-10-15)

Landed as: `crates/hermes-app/src/plugins.rs` (Qt-free engine + pure fns +
unit tests + `smoke_check`), `plugins_bridge.rs` (QObject `Plugins`),
`qml/settings/plugins.qml`, one `SETTINGS_SECTIONS` row (`plugins`), qrc +
bridge entries in `build.rs`, the smoke table row in `settings_smoke.rs`,
and `Plugins {}` + `pumpPlugins()` in `qml/main.qml`.

- Engine shape = config.rs: ops on an unbounded tokio channel, one serial
  task, flushed `PluginsSnapshot` over mpsc, GUI-thread `pumpPlugins()` on the
  app's 33 ms timer. Errors are typed-to-text and inline (`error`,
  `catalog_error`, detail `error`) or toast; auth-expired sets
  `error_auth_stale` and the connect copy.
- Transport: REST via the E3.3 typed client on the engine's own per-profile
  `RestClient` (config.rs ticket/token rules); WS `plugins.manage` via
  `call_typed(&PLUGINS_MANAGE, ..)` on the engine's own `WsClient`, used ONLY
  for `list` / `settings` / `remove`. The `WireAuth` recipe is a copy of
  cron.rs/sessions.rs (deliberate, sibling-engine parity).
- Settings env writes call E3.1's `update_env_var` (`PUT api/env`, no profile).
- Lists cross the bridge as JSON text (`pluginsJson`, `catalogJson`,
  `orphansJson`, `providersJson`, `consentJson`, `detailJson`); QML `JSON.parse`s
  them and re-assigns a list only when its text changed. Delta vs config's
  parallel QStringList shape: one property per card list keeps the bridge small
  and the Repeaters stable.
- Pure helpers (all unit-tested in plugins.rs): `is_enabled`, `is_installed`,
  `is_removable`, `catalog_display_name`, `catalog_is_official`,
  `catalog_matches`, `capability_delta_lines`, `install_body`,
  `catalog_install_body`, `providers_body`, `settings_seed`, `coerce_setting`,
  `plan_settings_save`, `manage_*_params`, `server_lines`, `match_row`,
  `plugin_row`, `orphan_rows`.
- `smoke_check` (registered in `settings_smoke.rs`) runs the SAME helpers over
  a canned hub, catalog, consent result and `plugins.manage` list/settings
  round-trip; asserts the exact visibility/providers/install REST bodies, the
  exact WS `settings`/`remove` params, the secret→env route, the seed values,
  and the remove gate. REST paths + methods are NOT re-asserted here (they are
  pinned by hermes-proto's wiremock tests from E3.3).
- Verified (clone at HEAD + this change, private podman volume): `container/run.sh
  smoke` gate (fmt, clippy --all-targets -D warnings, cargo test, color-literals,
  selftest, chat/sessions/logs/cron/kanban/settings smokes) — see the card
  summary for the exact result. `qmllint` on plugins.qml: no syntax errors (only
  the same unqualified-access/import warnings config.qml carries).
- Gap (recorded, not hidden): the `--settingssmoke` QML driver checks the
  registry row only; it does NOT load the plugins page or drive its dialogs at
  runtime. Runtime exercise of plugins.qml is pending a QML smoke leg.

Deltas vs mobile (each deliberate):
- Enable/disable: no optimistic flip; the row shows busy and the list is
  re-listed. Enable success toasts `Plugin enabled successfully`; disable is
  silent (mobile toggle is silent).
- Settings save validates EVERY field before any env write; mobile interleaves
  (a late validation error there leaves earlier secrets written).
- A failed `plugins.manage list` on detail open surfaces
  `Failed to load plugin settings: <err>` in the dialog; mobile swallows it.
- Settings form renders whenever the matched WS row carries a non-empty
  `settings_schema` (mobile parity); the detail dialog opens for every row.
  The D3 lock's wording ("only where the manifest shows a settings surface") is
  NOT what the mobile source does; `has_dashboard_manifest` gates only the
  visibility button here, exactly as on mobile.
- Install: URL install is an inline card (mobile: modal sheet); its input is
  cleared on success via the bridge's `installDoneSeq` (mobile parity).
- Orphan dashboard plugins: read-only name + description rows.
- Catalog `removed` entries are not rendered; the memory-provider "Manage"
  link is not ported (E3.3 delta); SwrCache not ported (E3.4 precedent).
- WS `plugins.manage` carries no profile key (WS injects only when a profile is
  set; the desktop connection model has no profile scoping — config.rs delta).
- Confirm gates: remove and update-consent only (mobile parity). Enable/disable
  has no confirm.
- `auth_command` is displayed as text, never executed.

Collision hotspots (shared with sibling E3 cards in the same working tree):
`build.rs`, `src/main.rs`, `src/settings_sections.rs`, `src/settings_smoke.rs`,
`qml/main.qml`, `qml/SettingsSmoke.qml`. The plugins edits there are additive
(one module line, one qml/bridge entry, one registry row between `skills` and
`providers`, one smoke row, one `Plugins {}` + one pump line, one ordering
assertion).

## Toolsets section — as landed (E3.7, 2026-10-15)

Files: `src/toolsets.rs` (Qt-free engine + pure core + smoke row),
`src/toolsets_bridge.rs` (QObject `Toolsets`, one app-level instance in
`main.qml` + the settingssmoke driver), `qml/settings/toolsets.qml` (list +
drill-in Loader), `qml/settings/toolsets_detail.qml` (detail page). Registry:
`toolsets` row sits after `config` and before `providers` (locked order).

### Desktop deltas (as landed; each one is intentional, none is silent)
- Rendering transport: one JSON string per row (`listRows`, `providerRows`);
  provider → env-var is nested, which parallel arrays cannot carry. QML
  `JSON.parse`s the entries and computes nothing.
- Readiness cue text + colour kind are computed in Rust from `status`
  (`provider_readiness`), strings from `strings.xml:968-971`; the legacy
  heuristic (no `status` → ready iff no env vars or all set) is kept.
- Completed-action reloads (card rule "every completed action re-loads its
  view"): toggle success re-lists; select / env save / env clear / post-setup
  terminal re-load the config. Mobile re-lists nothing after a toggle and
  patches `isSet` locally instead.
- Env save `isSet`: taken from the server answer (`is_set[KEY]`; a key in
  `skipped[]` is never shown as set; toast `Not saved KEY: skipped by the
  server`). Mobile sets `isSet=true` unconditionally.
- Env allowlist: enforced SERVER-side (`skipped[]`). The UI only offers the
  provider's declared `env_vars` keys, so no second client allowlist is
  invented.
- Blank env value: no request at all (`env_save_request` → None; mobile
  `saveEnvVar` guard, `ToolsetDetailViewModel.kt:172`).
- Destructive gate: Clear opens a confirm (mobile AlertDialog "Remove key?" /
  "This clears %1$s from the environment.") held as `pending_delete_key` in
  the engine; the DELETE goes out only on Confirm. Reveal has no gate (mobile
  parity). Revealed values ride the UI snapshot only and are never logged.
- Post-setup poll: engine-owned tokio task holding an `Arc<RestClient>`
  (not a clone of the client), ticks back through the engine inbox. Cadence
  1200 ms, delay-first; terminal = `running != true`; a failed tick is
  skipped (mobile parity, no retry cap). `closePostSetup` aborts the watcher
  only — the server-side action keeps running (same as mobile).
- Engine serialization: the engine is serial (config precedent). A slow toggle
  or reveal therefore queues behind it; post-setup never blocks the inbox.

### Fixture + smoke (what --settingssmoke proves for this section)
- Rust table row `toolsets::smoke_check` (pure): exact JSON bodies for toggle
  `{"enabled":…}`, provider `{"provider":…}`, env `{"env":{K:v}}`, post-setup
  `{"key":…}`; blank env → no request; poll terminal rule; readiness ladder;
  disabled filter. Plus unit tests (filter, title, readiness, Nous toast, env
  patch, select toast, post-setup copy) and a real fixture-engine test that
  drives the spawn → 1.2 s poll → terminal reload end-to-end.
- QML leg (driver steps 90–107, between the config leg and the providers
  leg): registry selection, list order + filter, toggle PUT body, detail
  provider matrix + cues, blank-save-sends-nothing, env PUT body, the
  confirm gate (open sends nothing, cancel sends nothing, confirm DELETEs the
  exact key), reveal/hide, Nous sign-in toast, select PUT body, post-setup
  POST body + terminal state, back to the list.
- Driver fix (shared file): the watchdog now counts as a failure. Before this,
  a hung leg printed `FAIL watchdog` and still reported `0 failed`.

### Gate evidence (private podman volume, clone of HEAD + this commit)
- `cargo fmt --check` clean; `cargo clippy -p hermes-app --all-targets -D
  warnings` clean; `cargo test -p hermes-app` 194 passed; color-literal guard
  clean; `--selftest` ok; `--settingssmoke` 45 checks, 0 failed;
  `cargo test -p hermes-proto` unaffected (153 + 30 + 55 + 9, 0 failed).
- Found and fixed during the gate: both new QML files were missing
  `import com.m57.rustyhermes 1.0` (Theme / state-view types unresolved).
### E3.6 landed — what shipped, the checks that ran, and the recorded deltas

Shipped (one commit): Qt-free engine `crates/hermes-app/src/model.rs` (+ `#[cfg(test)]`
engine tests), bridge `model_bridge.rs` (QObject `ModelSettings`, every property/invokable
`cxx_name`), page `qml/settings/model.qml` (Theme tokens only), registry row `model` directly
after `config` (locked order: config, model, toolsets, skills, plugins, providers, keys),
`main.qml` `ModelSettings` instance + pump line, and one `--settingssmoke` table row plus a
UI leg in `SettingsSmoke.qml` (the driver switches to `model` through the registry).

Checks run (container, per-card volume): `cargo fmt --check` clean; `cargo clippy -p hermes-app
--all-targets -- -D warnings` clean; `cargo test -p hermes-app` 194 passed (engine tests:
capability alias, cue rendering, catalog filter, aux auto/override rules, picker target
round-trip, request building, Kotlin MoA decode defaults, MoA draft edits, numeric refusal,
fixture load = GETs only, fixture confirm flow, fixture MoA draft-vs-save); `smoke` gate green
end to end; `--settingssmoke`: table row `model section: exact REST write descriptors +
Kotlin-default MoA body` ok, and the UI leg ok (page instantiated from the registry, fixture
load renders main/aux/catalog, loading issues no write, aux POST, expensive main confirm,
profile PUT, refused MoA number surfaces inline without a write).

Recorded deltas (not silently dropped):
- Catalog transport: desktop reads REST `GET api/model/options` (card lock); mobile reads WS
  `model.options` through `ModelCatalogStore`. Same `ModelOptionsResponse` shape.
- No worker-profile SWITCH on this page: mobile's model screen never calls
  `POST api/profiles/active` (that lives in `ProfileSwitchCoordinator.kt:60`). The desktop shows
  the active profile and writes that profile's model (`ModelViewModel.kt:627`).
- Pinned models (`AuthManager` pins, 15 cap) not ported: local preference store, no wire surface.
- Info header: the card's step-3 header is a desktop addition. Mobile never renders
  `api/model/info` (only the capability enrichment uses it, `ModelViewModel.kt:306-313`).
- MoA editor scope: mobile's dialog edits slots + presets + default only. The desktop also edits
  the preset temperatures, `degraded_reference_policy`, `fanout`, `max_tokens`, `enabled`
  (card scope). They round-trip from GET and PUT with the whole config.
- `degraded_reference_policy` is free text (no documented value set in the contract); blank = `loud`.
- `max_tokens` must be a whole number above zero; no upper bound (none is pinned by the contract).
- Preset order is key order (BTreeMap), not JSON insertion order. Adding a preset seeds from the
  selected preset (mobile `onAddPreset`); the top-level fallback leaves `reference_timeout` and
  `fanout` unset.
- Failure handling: a failed aux read clears the rows and surfaces the error (mobile is silent);
  a failed info read leaves the header blank without an error (mobile ignores it too).
- A dirty MoA draft survives a background reload (desktop choice; mobile's dialog re-seeds on
  reopen). Save replaces the draft with the PUT response (mobile parity).
- Fixture writes are recorded (`lastWriteCall`) and never persisted (canned, no sockets).
- Card paths: the three dialog/summary files live under `ui/model/components/`.

### E3.5 implementation deltas (landed, 2026-10-15)

- **Engine barrier**: every engine op answers with exactly one snapshot,
  including a rejected no-op (confirm without an open gate). The bridge and
  the smoke both wait on those snapshots instead of timing guesses.
- **`last_call` records wire WRITES only** (`PUT api/env`, `DELETE api/env`,
  `POST api/env/reveal`, `POST api/gateway/restart`); the post-write
  `GET api/env` re-list does not overwrite it, so the smoke can assert the
  write that caused the re-list.
- **Confirm gates are engine-owned**: `RequestDelete`/`DismissDelete`/
  `ConfirmDelete` and `RequestRestart`/`DismissRestart`/`ConfirmRestart`.
  Confirm without an open gate is a no-op (no DELETE, no POST).
- **Popups bind `visible`**, not `open` (QML `Popup` exposes no writable
  `open`; the `visible` binding stays intact because closes go through the
  buttons only, `closePolicy: NoAutoClose`).
- **Category selection** `activeCategory == ""` = All; a chip whose category
  disappeared after a delete falls back to All. Chip counts are unfiltered
  (mobile parity); group headers appear only under All with more than one
  category in the filtered view.
- **Registry order**: keys is the LAST seat (`config, providers, keys` in
  the current tree, the locked order from E3 decomposition). Note: the
  providers card's comment in `settings_sections.rs` says E3.5–E3.7 insert
  BEFORE providers; that contradicts the locked order and should be
  reconciled by the orchestrator.
- **Driver**: `SettingsSmoke.qml` keys steps run after the providers
  flow; the skills card chains after them.

## E3 integration pass (E3.11 — live isolated-dashboard facts, 2026-10-15)

Traced against `hermes dashboard --isolated --port 9219 --host 127.0.0.1`
(gate down, token mode, `auth_required: false`) plus wire probes of every
settings REST surface. Desktop clients cited as `crates/hermes-proto/src/rest/*`.

- **Kanban board writes need a clean env.** A dashboard started from a shell
  that carries `HERMES_DELEGATED_CHILD_CONTEXT` answers `POST
  api/plugins/kanban/boards` with 500 (`PermissionError: delegate_task child
  contexts cannot mutate Kanban tasks or boards`, `kanban_db.py:150`). Start the
  isolated instance with `env -u HERMES_DELEGATED_CHILD_CONTEXT …`. Harness
  fact, not a desktop bug; the E2.6 leg is green after the restart.
- **Rescan is GET.** `GET api/dashboard/plugins/rescan` → 200; `POST` → 405
  (`rest/plugins.rs:398`, client already GETs).
- **Agent-plugins have no REST list.** `GET api/dashboard/agent-plugins` → 404;
  the installed list is WS `plugins.manage` only (`plugins.rs`). enable/disable
  REST (`POST api/dashboard/agent-plugins/{name}/{enable,disable}`) → 200.
- **Disable is not an exact undo.** A plugin that starts `not enabled` (absent
  from the enabled set) reads `disabled` after enable→disable: the gateway
  records the disable in its disabled set. Mobile has the same semantics, so
  this is recorded, not "fixed". Isolated `chronos` is left `disabled`.
- **Raw YAML PUT body key is `yaml_text`** (`rest/config.rs` `UpdateRawConfigRequest`),
  not `yaml`. Same content → 200; invalid YAML → 400 and `GET api/config/raw`
  keeps the previous text.
- **Aux reset sentinel**: `POST api/model/set` with `task: "__reset__"` and
  empty provider/model returns every aux task to `auto` (`model.rs`
  `AUX_RESET_TASK`); a single-task set to the main model (`anthropic /
  claude-haiku-5-5` here) → 200 and reads back.
- **Read-only shapes confirmed live (200)**: `api/config`, `api/config/defaults`,
  `api/config/schema`, `api/config/raw`, `api/model/{info,options,auxiliary,moa}`,
  `api/tools/toolsets` (28 rows), `api/skills` (83), `api/skills/hub/{sources,search}`,
  `api/providers/oauth`, `api/credentials/pool`, `api/env` (names only logged),
  `api/dashboard/plugins/catalog` (614 entries), `api/profiles{,/active}`.


## Analytics typed surface (E4.1 — traced facts + as-built, 2026-10-15)

Scope: `crates/hermes-proto` typed values + drift tests only. No UI, engine,
or store change. Mobile paths are relative to `../hermes_mobile/app/src/main/java/com/m57/hermescontrol/`.

### REST `api/analytics/*`

- `GET api/analytics/usage` takes `days` (required, mobile `Int`) and
  `profile` (optional). Response = `AnalyticsResponse` {daily[], by_model[],
  totals, period_days, skills{summary, top_skills[]}, tools[]}. Mobile:
  `data/remote/HermesApiService.kt:322-326`, `data/model/AnalyticsResponses.kt`.
- `GET api/analytics/models` takes the same query. Response =
  `ModelsAnalyticsResponse` {models[], totals, period_days}; each model row
  carries `provider`, `tool_calls`, `last_used_at` (nullable) and
  `avg_tokens_per_session`. Mobile: `HermesApiService.kt:328-332`,
  `AnalyticsResponses.kt`.
- Profile scope: `/api/analytics` is in mobile's `PROFILE_SCOPED_PREFIXES`
  (`data/remote/ProfileScopeInterceptor.kt:29-70`). The interceptor appends
  `profile=<active>` when the URL has none and leaves an explicit `profile=`
  alone. Desktop delta (intentional): the desktop REST layer has NO
  path-prefix interceptor, and none of the existing REST modules use one. Each
  typed call takes `profile: Option<&str>` explicitly (same as
  `get_model_info`, `rest/model.rs`). A pinned profile is sent as
  `?profile=`, and `None` omits the key.
- Kotlin → Rust mapping: `Int`/`Long` → `i64`; `Double` → `f64`; non-null with
  a default → `#[serde(default)]`; `Double? = null` → `Option<f64>`. Field
  names are already snake_case on the wire, so no `rename` is needed.
- Traced fact: mobile has no `insights.get` consumer (zero hits under
  `data/ws/` for `insights`).

### WS `insights.get` (fixture `InsightsGetParams` :16973, `InsightsGetResult` :17004)

- Params: `days?`, `profile?`, `additionalProperties: false`, no required keys.
- Result: `days`, `sessions`, `messages`, ALL required and `integer`. Desktop
  decision: they are non-`Option` `i64`, so a payload missing one fails to
  decode. This matches the contract's required-ness and avoids inventing zeros.
  Locked by `insights_get_result_required_keys_are_non_optional`.
- Profile: NOT in mobile `PROFILE_SCOPED_METHODS` (`data/ws/WsMethods.kt:181+`),
  so the WS layer does NOT inject it. The typed param is explicit and optional,
  the same rule as `cron.manage`. Locked by a drift assertion that the method
  stays out of `ws::PROFILE_SCOPED_METHODS`.

### WS `session.usage` request (fixture `SessionUsageParams` :32546)

- Params: `session_id` (required), `profile?`. Explicit optional `profile`,
  NOT WS-injected (not in mobile `PROFILE_SCOPED_METHODS`). Constant name
  mobile: `WsMethods.kt:31` `SESSION_USAGE`; RPC name `session.usage`.
- Result `SessionUsageResult` (:32586) has `additionalProperties: true` and
  defaults on every member. Its properties are the `Usage` shape (:37780)
  plus `credits_lines`. Desktop decision: every member is `Option`. Mobile
  parses this by hand (`data/model/UsageSnapshotResponse.kt`
  `parseUsageSnapshot`) and merges partial pushes (`mergeWith`), so an omitted
  key must stay distinct from a real zero. This departs from the fixture's
  `default: 0`. Locked by `session_usage_result_covers_every_fixture_property`.

### Push `session.usage` (fixture `SessionUsagePayload` :32572, notification at :3682/:41039)

- `SessionUsagePayload`: `required: [usage]`, `additionalProperties: false`,
  description "`server._start_usage_ticker`". Mid-turn tick;
  `message.complete` carries the authoritative final usage.
- Mobile: `data/ws/EventParser.kt:341` → `WsEvent.SessionUsage(payload, sessionId)`.
  `parseUsageSnapshot` accepts both the nested `{usage:{…}}` envelope and a
  direct snapshot. The typed payload decodes only the nested fixture shape.
- `credits_lines` appears on the result shape only (fixture); the push `Usage`
  schema lacks it. The drift test pins `Usage` == result − `credits_lines`.

### Typed surface as landed

- `rest/analytics.rs`: `AnalyticsResponse` (+ daily/model/totals/skills/tools
  rows), `ModelsAnalyticsResponse` (+ model/totals rows); `RestClient::
  get_analytics_usage(days, profile)` and `get_analytics_models(days, profile)`.
- `params.rs`: `InsightsGetParams`/`InsightsGetResult`,
  `SessionUsageParams`/`SessionUsageResult`, `SessionUsagePayload`.
- `methods.rs`: `INSIGHTS_GET`, `SESSION_USAGE` (both in `typed_methods()` and
  `sample_params`). The push payload is not a method, so it has no descriptor.
- Tests: `contract_drift.rs` (E4.1 block: presence, exact key tables, required
  keys, the result⇄fixture round-trip, the push payload), `rest_analytics.rs`
  (wiremock: `days`/`profile` query contract, bearer, typed 401), and unit
  golden decodes in `rest/analytics.rs`. All example values only.

## Analytics engine (E4.2 — metrics + window cache, as-built, 2026-10-15)

- Trace: mobile `ui/analytics/AnalyticsViewModel.kt` (models fast, usage slow, prefetch of the other windows, stale-while-revalidate), `data/local/AnalyticsCacheStore.kt` (cache key `"$days:$profile"`), `ui/analytics/AnalyticsScreen.kt:58` (`DAY_OPTIONS` 7/30/90, default 30).
- Desktop as-built: `crates/hermes-app/src/analytics.rs`. Pure core `AnalyticsCore` (no I/O: hands out `Job`s, takes back `Fetched`); tokio task `AnalyticsEngine` runs them. Not wired to a bridge yet (E4.3); `main.rs` declares the module with `#[allow(dead_code)]` until then.
- Section state: `Section<T> = Empty | Loading{cached} | Ready(T) | Error{message, cached}`. A refresh keeps the previous data inside `Loading`/`Error`, so a view never blanks while revalidating.
- Two fetch lanes, one request in flight per lane. Models run on their own lane. A usage fetch for a window waits until that window's models fetch has settled (Ready or Error), so models always render first. A models failure does not block usage.
- Selecting a window revalidates it and moves its jobs to the front of both lanes. The other two windows are prefetched only while their sections are still `Empty`.
- Profile scope: `AnalyticsOp::SetProfile` carries the server-side profile name (`None` = default), which is what `?profile=` means on the wire. It is not the local connection-profile id, which only selects the REST client (`Activate`). A scope change clears the whole cache and bumps a generation counter. Results from the old generation are dropped, so a late response cannot repopulate the new scope.
- Cache: in memory only, no disk cache in E4 (per the card). `cache_key(days, profile)` yields `"30:"` for no profile and `"30:work"` for a named one. Blank or whitespace profile = no profile.
- Metrics (`analytics.rs`, raw f64, rounding only in `display_or_dash`, which renders `None` as "—"). Every divisor is guarded: zero, negative or non-finite inputs give `None`.
  - `cost_per_mtok_in` / `cost_per_mtok_out` = cost / (tokens / 1e6)
  - `cost_per_session` = cost / sessions; `cost_per_api_call` = cost / api_calls
  - `tokens_per_session` = (input + output) / sessions. Reasoning is excluded here and has its own column, `reasoning_per_session`. Reading of the card's "[+ reasoning, reported separately]": reasoning is not summed into the headline per-session figure.
  - `cache_hit_share` = cache_read / (input + cache_read)
  - `actual_vs_estimated` = actual / estimated, only when both are > 0
- Currency is the server's unit as received (USD in practice). The engine hard-codes no symbol.

## Token meter (E4.6 — as-built, 2026-10-15)

- Trace: mobile `data/model/UsageSnapshotResponse.kt` (`parseUsageSnapshot`,
  `mergeWith`), `data/ws/EventParser.kt:341` (`session.usage` →
  `WsEvent.SessionUsage`), `ui/chat/ChatWsEventReducer.kt:1359`
  (`onSessionUsage` → `applyUsageSnapshot`), `ui/chat/ChatViewModel.kt`
  `fetchContextUsage` (`SESSION_USAGE` request keyed on the RUNTIME session id,
  failures swallowed; compressions → "compressed ×N").
- Merge rule (port of `mergeWith`): each field keeps the incoming value, else the
  previous one. Explicit JSON `null` counts as omitted (serde decodes it to
  `None`; mobile's `num()`/`string()` readers return null for both). Locked by
  `usage::tests::explicit_null_is_treated_as_omitted` and the every-field test.
- Desktop as-built: `usage.rs` (`UsageSnapshot::merge_with`, `meter_rows`,
  `meter`). Engine: `session.usage` is requested (a) after a session binds
  (create or resume), (b) after each `message.complete`. Results return through
  the engine inbox (`ChatOp::UsageFetched`), dropped when the runtime binding
  changed. Pushes are parsed in `parse_gateway_event` (nested or direct shape;
  an undecodable payload is ignored) and merged by the reducer.
- Request uses `suppressErrorEvent` parity (`call_with_options(…, true)`): a
  failed read sets `usage_unavailable` on the meter only; the transcript and the
  shared error banner are untouched. The next successful read or push clears it.
- Gate: the strip renders nothing until the first successful snapshot; later
  missing fields render "—", never zero.
- Cost: `Est. cost` shows the backend `cost_usd` (+ `cost_status` when present).
  `Cost/1M` uses the E4.2 helpers `cost_per_mtok_in` / `cost_per_mtok_out`
  (`analytics.rs`), each side "—" when its token count is zero or missing.
- Not in the fixture contract: `credits_lines`, `dev_credits_spent_micros`,
  `active_subagents` are merged but not displayed.

## Analytics screen shell (E4.3 — as-built, 2026-10-15)

- Rail seat: `SCREENS` grows to 8 entries, `analytics` appended as the 8th seat
  (Ctrl+8, `nav.analytics`). Mobile grouping: `ui/analytics/AnalyticsScreen.kt`
  (`DayRangeSelector` l.276, `TotalsCard` l.305, `Metric` l.347,
  `DailyCostChart` l.372). The E3 "no further SCREENS entries" note covered the
  settings section cards, not the E4 epic.
- Day selector: `analytics.range_7` / `_30` / `_90` on Alt+1/2/3, scoped to the
  analytics screen only. Plain digits would type into text fields and Ctrl+digit
  is the rail. The action emits `Effect::AnalyticsRange(days)` →
  `analyticsRangeRequested(days)` on the shell; the page calls `selectWindow`.
- Insights header: `insights.get` (WS, `{days, profile: None}`) runs in the
  analytics engine on its own WS client, not in the window core, so the E4.2
  core tests keep their job counts. Mobile traced: `data/ws/` has no `insights`
  consumer, so the desktop header is a port of the contract, not of mobile UI.
  Credential: token mode reuses the token minted at wiring; ticket mode mints
  `api/auth/ws-ticket` off the REST cookie jar (sessions-engine classification).
- View model: `analytics::view_of` (pure) turns one snapshot into the strings the
  screen shows; the bridge serialises it as `viewJson`. Missing or guarded values
  are "—", never 0. Costs are the server's unit, unlabelled by the engine.
- Shown per window: totals (input, output, cache read, reasoning, sessions,
  API calls, estimated and actual cost), the normalised figures beside them
  (cost per 1M input/output tokens, tokens per session, reasoning per session,
  cost per session, cache hit share, actual ÷ estimated), and the daily chart
  (stacked input/output/cache-read/reasoning tokens, plus an estimated-cost bar
  per day).
- Live check (isolated dashboard, `hermes dashboard --isolated --port 9231`,
  `LIVE_ANALYTICS_*` env, `container/run.sh hostnet`): for 7/30/90 the view's
  totals equal the `api/analytics/usage` response fetched in the same run, and
  the header equals a live `insights.get`. That dashboard holds 3 days of data,
  so all three windows return the same daily rows. The totals also move while
  the dashboard is in use, which is why the check compares within one run.
  Test: `analytics::live_tests::live_totals_and_insights_match_the_dashboard`
  (ignored; needs the env).

## Analytics tools + skills breakdown (E4.5 — as-built, 2026-10-15)

- Source: `api/analytics/usage` (E4.1 typed surface); no second request. The
  bridge renders `tools[]` and `skills.{summary,top_skills}` from the response
  the engine already holds.
- Mobile trace: `ui/analytics/AnalyticsScreen.kt:535` `SkillRow` and `:572`
  `ToolRow` (name + "N calls • P% of total" / "N uses • P% of total"); models in
  `data/model/AnalyticsResponses.kt` (`AnalyticsSkills`, `AnalyticsSkillEntry`,
  `AnalyticsSkillsSummary`). Mobile's `SectionTitle` is private to each screen,
  so desktop defines a local `SectionTitle` in `AnalyticsScreen.qml`.
- `percentage` is 0–100 and server-computed (mobile renders `.toInt()` + "%").
  Desktop shows the server value to one decimal with `%` (`analytics::share_copy`)
  and never recomputes it, so the figure matches the web dashboard.
- `last_used_at` is nullable epoch seconds. `null`, non-finite and non-positive
  values all render "never" (`analytics::last_used_copy`); epoch 0 is never shown
  as a date. A real value renders `YYYY-MM-DD HH:MM UTC`
  (`analytics::format_utc_minute`; UTC, because there is no timezone database).
  Mobile shows neither the view/manage split nor `last_used_at`; desktop adds both.
- Summary: loads = `total_skill_loads`, edits = `total_skill_edits`, actions =
  `total_skill_actions`, distinct = `distinct_skills_used`. All server values.
- Empty vs error: "No tool calls in this window." and "No skill activity in this
  window." show only after a usage response has loaded with zero rows. Usage
  failure copy stays on the state line; before any data the sections stay blank.
- Tests: `analytics` unit tests (fixture rows, null/zero `last_used`, UTC
  formatting, share passthrough, server order, unloaded vs loaded); smoke
  `--analyticssmoke` checks the same fields on the rendered page; the live test
  compares the top tool, top skill and skill loads with the same window's usage.

## Per-model usage table (E4.4 — as-built, 2026-10-15)

- Source: `api/analytics/models` (E4.1 typed surface) when its list is
  non-empty; otherwise the `api/analytics/usage` `by_model` list. Mobile trace:
  `ui/analytics/AnalyticsScreen.kt:208-219` (models rows first, `by_model` when
  the models list is empty), row composables `:439` `ModelRow` and `:490`
  `ModelEntryRow`. Mobile's fallback is on an empty or missing list, not only on
  a failed call; the desktop follows it.
- Fallback rows carry only what `by_model` has (tokens, estimated cost,
  sessions, API calls). Provider, cache-read, reasoning, actual cost, average
  tokens per session and last used show "—". Cost per 1M input/output, cost per
  session and cost per API call are still derived (E4.2 functions).
- Metrics: cost per 1M input/output, cost per session, cost per API call and
  cache-hit share come from the E4.2 functions in `analytics.rs`. Average tokens
  per session is the server's `avg_tokens_per_session` for `/models` rows,
  shown only when the model has sessions.
- Last used: `last_used_at` null reads "never"; the fallback reads "—" (the
  field is absent, not null). Copy via `analytics::last_used_copy`.
- Sort: one column plus a direction, held by the bridge. A header click flips
  the active column; another column takes its default (text ascending, numeric
  largest first). Alt+S moves to the next column, Alt+D reverses. Missing values
  sort last in both directions. Ties break on model name ascending, then provider
  ascending, and never reverse with the direction.
- Live check (isolated `hermes dashboard --isolated --port 9241 --host
  127.0.0.1`, `container/run.sh hostnet`, test `analytics_models::tests::
  live_models_table`, ignored): 4 rows, matching `api/analytics/models?days=30`
  of the same run on every per-row field and on the derived metrics (recomputed
  independently from the response).
- Tests: `analytics_models` unit tests (source choice, fallback rows, zero
  denominators, sort ties and missing values, sort state transitions); the
  analytics smoke checks the rendered order, the Alt+S/Alt+D route and the
  zero-denominator "—".

## E4 integration pass (E4.7 — live facts, 2026-10-15)

- Isolated dashboard on 127.0.0.1:9219 (gate down, `auth_required: false`)
  does not write per-request access lines to its log, so request counts (e.g.
  "one fetch per window switch") cannot be read from the dashboard log. Count
  them in-process (engine unit tests against a mock dashboard) or through a
  proxy.
- The SPA session token is present in the HTML of `GET /` on the isolated
  dashboard as `__HERMES_SESSION_TOKEN__`. The analytics live tests take it as
  `LIVE_ANALYTICS_TOKEN`; extract it into the env without echoing it.
- `cargo test` takes a single name filter. The two ignored analytics live tests
  run together with `live_ -- --ignored`.
- Live usage meter (`chat_engine::tests::live_e2e_turn_fills_the_usage_meter`,
  claude-haiku-5-5): meter rows after one turn equal an independent
  `session.usage` read of the same session (In 6, Out 81, Calls 2, Cache hit 50%,
  Context 23.9k / 1M; est. cost and cost/1M show "—", cause not traced).
- Host desktop: launching `hermes-app` outside the container on the Wayland
  session raised a GNOME keyring unlock prompt ("Default keyring is locked") over
  the window. The app itself stores profiles file-backed (no keyring), so the
  prompt is unrelated to the app. Automation must not answer it.
- `--cronsmoke` prints `FAIL watchdog timeout — the cron smoke never finished
  (step 22)` after `40 cron smoke checks, 0 failed`; the process still exits 0.
  Pre-existing; noted here so the verdict is read from the exit code and the
  check count.
- E4.7 round 2 (GUI legs, host Wayland): `ProfileStore::open_default()` passed
  `None, None` to `paths::resolve_config_dir`, so every profile-backed screen
  (connect, logs, cron, kanban, config, keys, skills, plugins, providers,
  toolsets, analytics) reported "profile store unavailable: cannot resolve config
  dir". Fixed in d285b4a (`hermes-store/src/profiles.rs`): reads `XDG_CONFIG_HOME`
  / `HOME` like `store.rs::open_default`. Desktop sessions export an empty
  `XDG_CONFIG_HOME`; the resolver ignores non-absolute values per XDG.
- E4.7 round 2: the analytics engine cached its `ProfileStore` snapshot at first
  activation, so a profile selected later on the Connect screen was never seen
  (`analytics.rs` `op_activate`, `profiles.rs` `snapshot` is in-memory). Fixed in
  42938a4: the store is re-opened on each activation. Pages are recreated on every
  nav (`main.qml` StackView `replace`), so `AnalyticsScreen.qml` `onCompleted` →
  `activate("")` re-wires to the selected profile.
- E4.7 round 2: `select_window` revalidates the selected window (front of both
  lanes, `analytics.rs` `AnalyticsCore::select_window`) and prefetches the other
  windows only when their sections are empty. Observed on the wire through a
  logging proxy: first visit = 3 models + 3 usage (30/7/90), each 7d or 30d click =
  one `models?days=N` + one `usage?days=N` even when N is cached.
- E4.7 round 2: the Connect screen stayed on "Loading saved connections…" after a
  relaunch with saved profiles present (`ConnectScreen.qml` LoadingState visible
  while `profilesLoaded` is false; `connect.rs` `reload` → `ensure_store`). Not
  traced further; the card's GUI profile-switch leg could not be driven through it.

## Kanban keyboard + polish (QoL Q3 — as-built, 2026-10-20)

- Cards fit their column: the per-column card list width is the column's own
  width (`KanbanScreen.qml` `colCardsFlick.width`), not the board viewport. Card
  titles wrap to 2 lines, summaries to 3 (elided). Open columns grow to fill
  the viewport, never narrower than 260 px; the rest scrolls horizontally.
- Surfaces are not drag-scrollable: board columns, card lists and the detail
  page set `interactive: false`, so a drag over text only selects it. The wheel
  scrolls (`KanbanWheelScroll.qml`), Shift+wheel maps to the horizontal axis,
  and the scrollbars drag. Detail text is `SelectableText` (read-only TextEdit,
  `activeFocusOnPress: false` so a click does not steal board shortcuts).
- Keys: all 20 kanban bindings are `shortcuts.rs` entries scoped to
  `Screen("kanban")` (palette lists them there). Plain letters are text combos
  and only reach the registry when no text field has focus (a focused
  TextEdit/TextField accepts printable keys first). Ctrl+Enter is the one
  binding a text field must forward: `SubmitTextArea` passes it to
  `shell.handleKey`, so the registry, not a QML binding, decides `kanban.submit`.
- Dispatch: the registry resolves a key to `ActionId::Kanban*`; `execute_action`
  emits `Effect::Kanban(name)`; the shell signal `kanbanCommandRequested(name)`
  reaches the kanban page's `command(name)`. Board commands run while the board
  is the top of the stack; detail commands go to `KanbanTaskDetail.command`.
- Selection model: `kanban_nav.rs` (pure, unit-tested) owns the cursor as
  (column, row). Every column is a stop, including collapsed and empty ones, so
  `c` can expand a column the cursor sits on (flat index -1 = column ring, no
  card ring). The bridge publishes `selectedFlat` / `selectedCol`; a snapshot
  re-clamps the cursor. Mouse picks use `selectCard(flat)`.
- Mnemonics on a task: u Unblock, b Block (confirms), d Complete (summary),
  x Archive (confirms), t Triage, p Ready, a focus the answer field (blocked
  tasks only). Esc closes an open scrim first, then pops the detail.
- Source for the action set: `kanban.rs` `KanbanTaskAction` and the gate table
  (`detailActionLabels`); the page only forwards a label, the engine re-gates.
- Screenshot hook: `--screenshot kanban out.png --open-task <id>` opens that
  task's drill-in before the capture (Screenshot.qml; the Rust parser ignores
  the extra argv).
- Confirm prompt keys (registry scope `ConfirmDialog`): while the drill-in's confirm (Block or Archive) is open, Enter runs the gated action, Esc and Backspace cancel it. The detail reports the flag with `shell.setConfirmOpen`; the scope needs the kanban screen and no palette/switcher. Screenshot hook: `--screenshot kanban out.png --open-task <id> --confirm Archive` raises the prompt before the capture (`--overlay palette` adds the `?` list).

## Chat transcript view (card Q5)

- Rows are `ChatRow.qml` (one delegate, Loader per role) inside `ChatTranscript.qml`, shared by `ChatScreen` and `ChatSmoke`. The Flickable is `interactive: false`: a mouse drag selects text (read-only TextEdit, selectByMouse); scrolling is wheel (`KanbanWheelScroll`), scrollbar and keys.
- Stick-to-bottom: any upward `contentY` change that is not the auto-follow unsticks; reaching the end resticks. "Jump to latest" counts rows appended since unsticking.
- Bridge row arrays added with Q5: `rowRaws` (store plain text, the copy source), `rowTimes` (epoch ms as string; QML formats HH:MM), `rowReasonings` (agent reasoning for the "Thinking…" expander). Tool rows carry the pretty-printed payload in `rowRaws` (the expanded detail).
- Links: TextEdit has no linkColor and Qt paints anchors in its built-in blue. `ChatRow.linked()` adds the theme `colorLink` inline on each `<a href>` at render time.
- QML gotcha: `ChatTranscript { chat: chat }` self-resolves to the new object's own required `chat` property (null). ChatScreen routes the bridge through `readonly property var bridge`.
- Registry (chat scope): PgUp/PgDn (also from an empty composer), Ctrl+Home/End, Ctrl+Shift+C map to `chat.*` actions; the shell emits `chatCommandRequested(command)`; ChatScreen forwards it to the transcript.
- Q0 chatsmoke stall (root cause): step 2 required `chat.turning` at the moment the steered user row was pumped. The fixture turn finishes ~60 ms after the steer, so a snapshot carrying the steered row could arrive after the turn ended, and the step waited until the watchdog. The steer is now checked against the `turning` state captured at send time.

## Chat composer, drafts, recall and session switcher (QoL Q6 — as-built, 2026-10-20)

- Registry rows (shortcuts.rs): Ctrl+N `app.new_chat` is Always-scoped (global); the composer keys are chat-scoped rows the palette lists: Shift+Enter `chat.send` (keypad Shift+Enter too), Up `chat.recall_prev`, Down `chat.recall_next`, Esc `chat.escape`, Ctrl+. `chat.interrupt`, Ctrl+Shift+P `chat.toggle_processes`, Alt+Up/Down `chat.switch_prev`/`chat.switch_next`, Ctrl+K `chat.open_switcher`. Plain Enter is deliberately NOT a registry row (strict combo: the newline stays native).
- Composer-local keys: the composer forwards only Shift+Enter, Up/Down (empty or recalled composer) and PgUp/PgDn (empty composer) to `shell.handleKey`; everything else bubbles to the key sink. Esc is decided by the screen: `chat.escape` interrupts when `chat.turning`, otherwise focuses the transcript.
- Switcher is a modal in shell.rs (`Scope::Switcher`, like the palette): it blocks Main/Screen scopes while open, takes its own query, and commits through `Effect::OpenSession` + `Effect::ComposerFocus`. Its rows are pushed from QML as JSON (`setSwitcherSessions`) from the chat registry; relative times and fuzzy filtering live in switcher.rs (pure, reuses shortcuts `fuzzy_match`). Sessions registry entries now carry `updated_at` (mobile parity: the session list is most-recent-first, as `list_sessions` orders it).
- Recall walk: user rows of the bound session (oldest first) live in the chat bridge; Up steps older, Down steps newer and returns to an empty composer past the newest. Source: rows are the store rows, so the walk survives a restart once the session is resumed. Walk state resets on send, new chat and session switch.
- Drafts: unsent composer text is keyed by session id (`""` = new chat), stored in `drafts.json` next to `chat.db` (0600, atomic rename, corrupt file = empty). Smoke/screenshot runs use an in-memory store. The composer swaps drafts when the bound session id changes; a send clears the draft.
- Composer auto-grow: one line up to eight lines of `TextMetrics` height, then the TextArea scrolls internally.
- `--screenshot <screen> out.png --overlay palette|switcher` opens the palette (`?`) or switcher (Ctrl+K) through the registry before the capture; the Rust parser ignores the flag.

## Q7 app shell: window state, zoom, rail, global shortcuts

- Window state lives in `<XDG_CONFIG_HOME or ~/.config>/hermarchy/window.json` (`chrome.rs`): geometry (x/y omitted on Wayland), maximized flag, zoom percent, rail collapse and the last screen. Missing or out-of-range fields fall back to the defaults (1100x750, minimum 640x480). Selftest and unit tests never read the file; `--screenshot ... --zoom N --rail collapsed` seeds the temp config dir only.
- Zoom is a percent (70..200, steps 70/80/90/100/110/125/150/175/200) applied to the font and spacing tokens through `Theme.setZoomPercent`; the tokens are NOTIFY so every binding re-reads. Integer rounding keeps 100% identical to the Q1 scale.
- Registry rows added (Main scope, so they never fire over the palette): Ctrl+Tab / Ctrl+PgDn next screen, Ctrl+Shift+Tab / Ctrl+PgUp previous (both wrap), Ctrl+= / Ctrl+- / Ctrl+0 zoom, Ctrl+B rail collapse, Ctrl+, settings, F5 / Ctrl+R refresh (`app.refresh`, listed last so kanban F5 keeps its screen-scoped row). The palette alias is `?` and F1.
- `app.refresh` emits `refreshRequested`; main.qml runs the current screen bridge reload (chat.reloadSessions, sessions/logs/cron/kanban/analytics refresh, the active settings section bridge). Connect has nothing to reload.
- Connection indicator (rail foot): dot + profile + state word from `chat.gatewayLabel` through `Shell.connectionState` (connected / reconnecting; connecting shows as reconnecting; everything else is offline). Click goes to Connect.
- Rail hints show the registry sequence with `Ctrl+` shortened to `^` (`^1`); tooltips spell it out (`Chat (Ctrl+1)`).
- Window title is `Hermes — <screen or chat title> — <profile>`; the profile comes from `App.connectedName`.
- Not in Q7: status bar (toasts and last error stay on their screens) and tooltips on every icon button across screens.

## Approvals + clarify (card Q9 — trace + engine, 2026-10-21)

Traced mobile sources (`../hermes_mobile/`, read-only); contract = `crates/hermes-proto/tests/fixtures/openrpc.json`.

### Wire methods (RPC)

- `approval.pending` — params `{session_id, profile?}`, result `{approvals: PendingApproval[]}`. Contract: `ApprovalPendingParams` / `ApprovalPendingResult` (openrpc.json:5085, :5111). Mobile: `app/src/main/java/com/m57/hermescontrol/data/ws/contract/Approvals.kt` (`ApprovalPendingParams`), `ui/chat/ChatApprovalsDelegate.kt` (`replayPendingApproval`, `handleApprovalPendingResult`).
- `approval.received` — params `{session_id, request_id, profile?}`, result `{acknowledged}` (openrpc.json:46, :5128, :5159). Mobile sends it fire-and-forget only for LEGACY approval pushes (no server request id), when `request_id` and a session id are known: `ChatApprovalsDelegate.kt` `handleApprovalRequest`. Its comment: the backend's timeout clock starts on this ack.
- `approval.respond` — params `{session_id, choice?, all?, request_id?, profile?}`, result `{resolved: int}` (openrpc.json:64, :5270, :5333). Mobile uses it ONLY when the card has no server request id: `ChatApprovalsDelegate.kt` `respondToApproval`. After a successful respond it calls `approval.pending` again to surface the queue's next item. `resolved > 0` → system line "Approval submitted" (`handleApprovalRespondResult`).
- `clarify.respond` — NOT in the contract; untyped legacy fallback (`hermes-proto/src/methods.rs` `LEGACY_RESPOND_METHODS`). Mobile sends `{session_id, response, answer, question_id?, clarify_id?, request_id?}` one call per question for batches: `ui/chat/ChatClarifyDelegate.kt` `respondToClarifyBatch`.
- `clarify.lock` — in the contract (openrpc.json:334, `ClarifyLockParams` :7765, result `ClarifyLockResult` {status ok|expired, remaining}). Mobile has NO caller (grep of `app/src/main/java` for `clarify.lock` / `CLARIFY_LOCK` is empty). Not used by this card.

### Choices and the approval reply

- `ApprovalChoice` enum is `once | session | always | deny` (openrpc.json:5075). Mobile maps its legacy action `approve` to `once` (`respondToApproval`: `if (action == "approve") "once" else action`).
- Default `choices` when the payload omits them (mobile `EventParser.kt` `approval.request` branch and `ChatApprovalsDelegate.kt` `parseApprovalMap`, identical logic): `smart_denied == true` → `[once, deny]`; otherwise `once`, then `session` unless `allow_session == false`, then `always` unless `allow_permanent == false`, then `deny`.
- Replies carry `{choice, all: false}`; `all` is never true from mobile (`ChatApprovalsDelegate.kt` `respondToApproval`).

### Server requests (gateway → client, answered with the same JSON-RPC id)

- Method `approval` (x-server-requests, openrpc.json:40148). Params `ApprovalRequestParams` (openrpc.json:5173): `session_id, request_id` required; `command, description` default `""`; `choices` (ApprovalChoice[]); `allow_permanent, allow_session, smart_denied, tool_name, gateway_session_id` nullable; `additionalProperties: true`. Result `ApprovalResult {choice, all?}` (openrpc.json:5347). Mobile: `ui/chat/ChatViewModel.kt` `handleServerRequest` branch `"approval"` (copies `request.id` into `serverRequestId`), answered via `wsClient.respondToServerRequest(id, {choice, all:false})` → RPC result frame with the same id (`data/ws/RpcChannel.kt` `respondToServerRequest`).
- Method `clarify` (x-server-requests, openrpc.json:40166). Params `ClarifyRequestParams` (openrpc.json:7876): `session_id`, `questions: ClarifyQuestion[]` (`{qid, question, choices?, multi_select=false}`, openrpc :7837), optional `answers` = locks the server already accepted (reconnect replay only). Result `ClarifyResult {answers?}` (openrpc.json:7921); a response without `answers` is cancel-all. Mobile: `ChatViewModel.kt` `handleServerRequest` branch `"clarify"`.
- Clarify answer as a server-request result: single question → `{answer: "<text>"}`; batch → `{answers: {qid: "<text>", …}}` including locked answers (`ChatClarifyDelegate.kt` `respondToClarifyBatch`). Dismiss → `{}` (`ChatViewModel.kt` `dismissClarify`).
- `ChatViewModel.kt` `handleServerRequest` answers unknown server-request methods with JSON-RPC error `-32601 "no handler for server request: <method>"` (except the desktop-only `preview.*`/`terminal.read`/`window.read`/`tour` branch) — the desktop keeps its own notice for unsupported methods instead.

### Push events (legacy path, no server request id)

- `approval.request` event payload: `command, description, pattern_keys, request_id, choices, allow_permanent, allow_session, smart_denied` (`EventParser.kt` branch `"approval.request"`, ~L373-412). Maps to `WsEvent.ApprovalRequest`.
- `clarify.request` event payload: either `questions[]` (each `{qid, question, choices, multi_select}`) or the legacy `question|text`, `choices|options`, `qid|question_id`, `multi_select`, plus `clarify_id|request_id` (`EventParser.kt` `"clarify.request"`, ~L184-266).
- `clarify.expire` payload `request_id|clarify_id` → clears the clarify card when the id matches (`ChatWsEventReducer.kt` `onClarifyExpire`; `EventParser.kt` ~L268).
- `request.cancel` event payload `{id, method, reason}` → `WsEvent.ServerRequestCancelled` (`EventParser.kt` ~L274). `ChatViewModel.kt` `handleServerRequestCancelled`: method `approval` → remove the card whose `serverRequestId == id`; method `clarify` → clear the clarify request when its `serverRequestId == id`.
- `approval.cancelled` notification (x-notifications, openrpc.json:40414; payload `{session_id, stored_session_id, reason, cancelled_count, request_ids}`): mobile does NOT parse it (no reference under `app/src/main/java`); a cancelled approval is therefore only cleared by `request.cancel` on mobile. Desktop follows the same rule for this card and records the gap.

### Dedupe, upgrade and replay (mobile semantics to port)

- Dedupe: an incoming approval matches an existing card when `serverRequestId` matches OR `requestId` matches (`ChatApprovalsDelegate.kt` `handleApprovalRequest`). On a match that carries a server request id, the existing card is UPGRADED in place (command/description/patternKeys/choices/allow flags fall back to the old values; `serverRequestId` and `requestId` are set). A match without a server request id is dropped silently (no duplicate card).
- Surfacing a replayed approval (`session.info` `pending_approval`, `session.resume` payload, `approval.pending` result) is skipped when a card with the same `requestId` is already shown (`ChatApprovalsDelegate.kt` `maybeSurfacePendingApproval`, `handleApprovalPendingResult`).
- Reconnect sources, in mobile order: `session.info` / resume payload `pending_approval` (`ChatViewModel.kt` ~L1837 and ~L2315); the resume `open_requests` entries re-delivered as server requests with `replayed: true` (`RpcChannel.kt` ~L300-315, which is the same-id server request path); after a resume succeeds, `approval.pending` for the active session (`ChatViewModel.kt` ~L2345).
- Clarify replay: `open_requests` entries with method `clarify` are re-delivered only when `params.session_id` equals the runtime id (`ChatViewModel.kt` `restoreResumeClarifyRequest`). Locked answers in the replayed params are kept as `lockedAnswers` and never resent (`ChatClarifyDelegate.kt` `buildLegacyClarifyBatchResponses`).
- Mobile sends no `approval.received` for same-id server requests (the answer frame is the acknowledgement).

### Scope notes

- Credential prompts (`ui/chat/ChatCredentialPromptsDelegate.kt`) cover the `sudo`, `secret`, and `vault.*` server requests. They are OUT of scope for Q9 and remain on the notice path.
- Clarify UI: the wire has no free-text flag. `ChatClarifyDelegate.kt` lets the user type an answer for every unlocked question. The desktop `allow_free_text` is therefore always true for clarify prompts (mobile parity; decided for Q9).
- Batch clarify (more than one question) is a mobile feature. Q9 carried one question per prompt; Q10b (below) answers batches.

### Desktop decisions (card Q9 engine)

- Reply shapes. A server-request `clarify` is answered with `{"answer": "<text>"}` for its single question, as mobile does. The contract's `ClarifyResult` describes only `{answers}`; the desktop does not send `answers` for the single case, so this is a deliberate follow-the-mobile choice. Verify against a live gateway before relying on it (`hermes-proto` `ClarifyAnswer::to_result`).
- Legacy replies (no server request id) use `approval.respond` (typed, `ApprovalRespondParams`) and the untyped `clarify.respond` with mobile's field set. Success removes the card; after an approval the queue is re-read with `approval.pending`. Failure keeps the card and posts a notice.
- Server-request replies are JSON-RPC RESULT frames with the request's own id (`ApprovalAnswer` `{choice, all:false}`; `ClarifyAnswer`). A failed send (no open socket) keeps the card answerable.
- Choices: an answer must be one of the prompt's offered choices, or the engine refuses it with a notice. An empty `choices` array falls back to the mobile defaults (the wire field is not an answerable list when empty).
- Dedupe (`EngineState::upsert_prompt`): a match on `server_request_id` OR `request_id` is the same prompt. A match carrying a server request id upgrades the card (id stays stable); any other match is a duplicate.
- Removal: answered (server path: on a successful send; legacy: on the RPC result), `request.cancel` (by server request id), `clarify.expire` (by request id; no id clears all clarify prompts), and turn end (`message.complete` and `message.done` clear the list).
- Replay on (re)attach: `session.resume`'s `pending_approval` is surfaced, then `approval.pending` is read for the runtime id. Parked clarify requests come back through `open_requests` as same-id server requests, which the reducer dedupes. Server-request prompts are not filtered by session id (the replayed entries arrive before the resume result binds the runtime id; mobile's live path does not filter either).
- A clarify whose only question the server already locked (`answers` on a replay) is answered at once with the locked text, because there is no editable answer left and the gateway would otherwise wait forever. (Q10b: this auto-answer applies to single questions only; a batch waits for the user.)
- (Superseded by Q10: `approval.cancelled` is parsed now.) Was: `approval.cancelled` (x-notifications) is not parsed, matching mobile. A pending approval the gateway drops silently stays on the card until the turn ends or the next replay.
- Gap: the legacy (non-server-request) reply paths are compiled and unit-covered by parameter tests only. The fixture emits server-request prompts, so the legacy round trip has no offscreen or live verification yet.
- Fixture: `start_fixture_prompts` (bridge `startFixturePrompts`) emits one approval (`fx-approval-1`) and one clarify (`fx-clarify-1`) through the reducer. Answers are recorded on the fixture wire log as `server.respond <json>`.

## Inline approval and clarify UI (card Q10, 2026-10-21)

- Model moved out of `chat.rs` into `chat_prompts.rs` (pure refactor, `:recycle:` commit). The engine (`chat_engine.rs`) still answers prompts; the bridge publishes them as parallel rows.
- Bridge rows (`chat_bridge.rs`): `promptIds`, `promptKinds`, `promptTitles`, `promptDetails`, `promptChoices`, `promptFlags` (Q9) plus `promptLabels` (button text per choice, `choice_label`: once → "Allow once", session → "Allow for session", always → "Always allow", deny → "Deny") and `promptHints` (smart-denied hint, empty otherwise). Choice lists are U+001F-joined like Q9.
- Blocks (`qml/ChatPromptList.qml`, `qml/ChatPromptBlock.qml`): one block per pending prompt above the composer, oldest first. Approval: "Approval needed" heading, description, command in a read-only selectable mono TextEdit, smart-denied hint, one button per offered choice, keyboard hint line. Border 1px `Theme.colorWarning`. Clarify: question, choice buttons, free-text field (Enter submits, trimmed; empty input is ignored), border 1px `Theme.colorAccent`.
- Answering leaves a dim system row in the transcript (`chat_prompts::approval_record` / `clarify_record`): "Approved once: <command>", "Approved for session: …", "Always approved: …", "Denied: …", "Answered “<question>”: <text>". Server-request answers record only after the same-id result frame is written to the socket (`ChatOp::PromptSettled`, see the card t_e5756aea section at the end); legacy answers record when `approval.respond` / `clarify.respond` settles.
- Keys (registry, scope `Scope::ChatPrompt`: chat screen current, no popup, a prompt pending; the shell reports the flag through `shell.setPromptPending`, set by ChatScreen on attach and on every chat change): Alt+1..4 choose the n-th choice of the FIRST prompt, Alt+Y allow once, Alt+N deny, Tab moves focus into the first block. Ctrl+Enter is deliberately not an approve key. Alt chords and Tab are forwarded from the composer while a prompt waits. An allow-once on a clarify (no `once` choice) is a no-op and the key falls through.
- Notifications: a NEW approval (no matching card by server request id or request id; replays and same-id upgrades do not notify) fires `Notice::ApprovalNeeded` through the Q8 gate when the window is inactive. Summary "Hermes needs approval", body = the command (whitespace collapsed, cut). Rate key `approval:<session>`. Clarify prompts do not notify (not in the Q10 spec).
- `approval.cancelled` (x-notifications, payload `request_ids`) is now parsed (`GatewayEvent::ApprovalCancelled` → `EngineState::cancel_approvals`): listed approvals leave the transcript, clarify prompts and unlisted approvals stay. DEVIATION from mobile, which does not parse it (no reference under `app/src/main/java`); desktop follows the openrpc contract instead.
- Server-request `clarify` with more than one question is answerable since Q10b (no web-dashboard notice). The notice remains only for methods the desktop does not model.
- Capture: `--screenshot chat <out.png> --prompts approval|clarify` leaves exactly one prompt on screen (the other is answered first so its record row shows).
- Q8 leftovers NOT done in Q10: window urgency hint (`QWindow::alert`) and click-to-raise. Both need a C++ shim or a Qt-thread hop that this card did not build; the notification itself is in place.
- Open: clarify reply shape `{answer}` is still unverified against a live gateway (see docs/QOL-PLAN.md manual test checklist).

## Batch clarify (card Q10b, 2026-10-21)

- Model: `chat_prompts::ClarifyPrompt { questions: Vec<ClarifyItem>, batch }`. One question keeps `batch = false` (single shape, `{answer}` reply). Two or more set `batch = true` (`{answers: {qid: text}}` reply). Each `ClarifyItem` holds `qid`, `question`, `choices`, `multi_select` (default false), `lock` (`Open` / `Answered(text)` / `Skipped`) and the engine-owned `draft` (`selected` picks in pick order, `text`).
- Locks come from the server `clarify` params `answers` (replay). A non-null value is `Answered` (read-only, sent as-is in the batch reply). A null value is `Skipped` in a batch (left out of the reply, never re-sent separately). A single question ignores a skip lock so it stays answerable.
- Submit is allowed only when every OPEN question has a draft answer (`ClarifyPrompt::is_complete`). It sends ONE result `{answers: {...}}` containing the locked answers plus the new draft answers. The result frame carries the request's own id (server path); the legacy path sends one `clarify.respond` per open question (`buildLegacyClarifyBatchResponses` in mobile).
- Dismiss sends `{}` for both single and batch (`ClarifyAnswer::Dismiss`; mobile `ChatViewModel.kt` `dismissClarify`).
- Replay keeps the user's unsent drafts for questions the server did not lock (`merge_prompt_kind`).
- multi_select encoding (traced in mobile): `ClarifyBubble.kt` keeps `selectedChoicesByQid` as a Set built with `selectedSet + choice` / `selectedSet - choice`, so the order is PICK order (insertion order). `ChatClarifyDelegate.kt` and `ClarifyBubble.kt` join it as `(selectedList + custom).joinToString(", ")`, with the trimmed typed text LAST. Desktop: `chat_prompts::draft_answer` does the same (picks in pick order, then trimmed text, joined with ", "). A single-select question holds one choice; picking it again clears it.
- Display only (not on the wire): mobile's batch summary numbers the answers "1. …", "2. …" and marks empty ones "(Skipped)". Desktop's transcript record uses the Q10 clarify record format.

## Slash commands (QoL Q11 — trace + as-built, 2026-10-21)

Trace source: `../hermes_mobile` (read-only). Paths are relative to
`app/src/main/java/com/m57/hermescontrol/` unless noted.

### Mobile trace

- Parser: `ui/chat/SlashCommandDispatcher.kt` splits `/name args` (first
  token, lowercased). Client-side results: `/stop` Stop, `/interrupt`
  Interrupt, `/new` NewSession, `/fork` `/branch` SessionBranch, `/model`
  ModelSwitch, `/reasoning` ReasoningSwitch, `/update` Update, `/queue` `/q`
  QueuePrompt, `/resume` `/history` OpenHistory, `/btw` SideQuestion, `/undo`
  Undo, `/compress` `/compact` Compress. Every other name is `RpcDispatch`.
- Handling: `ui/chat/ChatViewModel.kt` `handleSlashCommand` (~L4199). The
  blocklist check comes first and answers "X is not supported on mobile"
  without any RPC; then `when (result)` (~L4259).
- Blocklist: `data/ws/CommandModels.kt` `CommandBlocklist.UNSUPPORTED` (31
  names: /clear /redraw /save /prompt /snapshot /handoff /journey /config
  /statusbar /timestamps /verbose /skin /indicator /busy /tools /toolsets
  /skills /pet /hatch /cron /reload /browser /plugins /billing /platforms
  /copy /paste /image /quit /logs /mouse). Hidden from the menu and refused
  at dispatch.
- Gateway path: `ChatViewModel.kt` `dispatchViaRpc` (~L4614).
  `slash.exec` with `{session_id, command}` where `command` is the typed line
  WITHOUT its leading slash (`data/ws/contract/ChatCommands.kt`
  `SlashExecParams`). On any exception it falls back to `command.dispatch`
  with `{name (no slash), arg, session_id}` (`CommandDispatchParams`). Output
  and `warning` are shown as a local assistant message.
- Own RPCs (not `slash.exec`): `/fork` `/branch` → `session.branch_whole`
  (fallback `session.branch`); `/model` and `/reasoning` → `config.set`
  (`ChatModelSwitchDelegate.kt`, `ChatViewModel.handleReasoningSlashCommand`);
  `/compress` → `session.compress`; `/queue` → `prompt.submit` with
  `queued=true`; `/btw` → `prompt.btw`; `/undo` → `command.dispatch` `undo`
  plus a composer prefill; `/update` → REST `POST /api/hermes/update`.
- Catalog: `commands.catalog` (`data/ws/WsMethods.kt:83`,
  `data/ws/contract/RpcMethod.kt:494`). Params `CommandsCatalogParams`
  `{session_id?, profile?}`. Result `CommandCatalog` (`data/ws/CommandModels.kt`):
  `pairs` = `[[name, description], ...]`, `sub` = subcommands per name,
  `canon`, `categories`. Schema: `crates/hermes-proto/tests/fixtures/openrpc.json`
  `CommandsCatalogResult` (~L8391).
- Menu: `ui/chat/components/ChatComposer.kt` (~L258-300). Shown while the
  text starts with `/` and has no space. Names = catalog pairs plus the
  hard-coded `/btw /queue /fork /model /new /stop`, minus the blocklist, then
  ranked by local use (`ChatInputPolicy.sortSlashSuggestions`,
  `data/local/SlashUsageStore.kt`). The hard-coded list is the static
  fallback when no catalog has arrived.

### Desktop as built

- `crates/hermes-app/src/slash.rs` is the pure module: `route`, `menu`,
  `suggest` (prefix matches before inside matches), `parse_catalog`
  (reads `sub` as the args hint, `<a|b>`), `help_text`, the notice texts and
  `exec_output`. The mirrored lists are `UNSUPPORTED` and `DEFERRED`.
- Local (no gateway call): `/new` (unbinds the chat, the next prompt creates
  the session), `/stop` (interrupt + `process.stop`), `/interrupt`, `/help`
  (system notice listing the menu).
- Gateway: `slash.exec` `{session_id, command}`; on error
  `command.dispatch` `{name, arg, session_id}`; 45 s timeout (mobile's slash
  worker limit). Output becomes a system notice; `warning` is prefixed.
  Structured `type` directives from `slash.exec` are shown as their output
  text only (mobile's `handleDispatchResult` is not ported).
- Deferred (typed → notice "X is not available in the desktop app yet", no
  call): `/model /reasoning /fork /branch /queue /q /btw /undo /compress
  /compact /update /resume /history`. Each needs the RPC or flow listed above.
- Unknown `/x` (not local, not in the catalog) → notice
  "Unknown command /x — type / to see commands". A slash line is never sent
  as a prompt.
- Catalog: `commands.catalog` `{}` is fetched on every `Connected` status
  (`chat_engine.rs` `handle_status` → `fetch_catalog`), cached per connection,
  cleared on activate. Until it answers, the menu holds the local commands
  only. The fixture gateway serves `/usage` only.
- Popup: rows come from the Rust `slash::suggest` through
  `Chat.slashSuggest(text)` (JSON `[{name,args,desc}]`). QML: `qml/SlashPopup.qml`,
  placed above the composer in `ChatScreen.qml`. Keys are registry rows in
  scope `SlashPopup` (open popup only, chat screen): `chat.slash_next` Down,
  `chat.slash_prev` Up, `chat.slash_accept` Tab/Enter, `chat.slash_close` Esc.
  The shell flag comes from `setSlashOpen`. Enter on a partial name completes
  to `/name `; Enter on an exact name sends it.
- Palette: the four popup keys are listed on the chat screen (`listed_actions`
  counts the scope as open there).
- Not ported (mobile parity gaps): usage-ranked menu order, the Bot Chat
  special case for `/new`, and the local echo of the typed command as a user
  bubble (desktop shows only the result notice).

## Connection and login hardening (mobile v3.0.1 security + auth — card t_df662fca, 2026-11-07)

Each mobile commit checked against `../hermes_mobile` (origin/main) and the desktop code.
Status: **ported**, **covered** (desktop already behaves as mobile after the fix),
or **N/A** (the surface does not exist on desktop; reason given).

- **d147b3e2 — cookie sent to non-server hosts — ported (guard + tests).** Mobile
  `data/remote/CookieManager.kt`, `PersistentCookieJar.kt`. Desktop has no shared
  cookie jar; the session lives in `RestClient.session_cookies` for one endpoint.
  Hardening now in `rest/mod.rs`: `RestClient::is_dashboard_origin` (scheme+host+port
  of the configured endpoint). `execute_url` stamps Bearer/Cookie and captures
  `Set-Cookie` only for that origin. Tests: `dashboard_origin_is_scheme_host_and_port`,
  `off_origin_request_gets_no_session_and_cannot_set_one`.
- **961d1daa — external hosts gaining wildcard session trust — ported with the same
  change.** Mobile `PersistentCookieJar.kt` (GHSA-2h88-cr8p-qm6g / jwpq). Desktop
  equivalent: a foreign host can neither receive the session nor feed it via
  `Set-Cookie`; a stored cookie from a host does not make it trusted (origin
  equality only). Covered by the same tests.
- **a96f326e — loopback session token login — ported (mode aligned).** Mobile
  `AuthLoginViewModel.kt` (#1687): gate-down (`auth_required: false`) must resolve to
  TOKEN_ONLY, not the ALL placeholder, and the token is the sign-in. Desktop
  `connect.rs` `open_gate_auth_mode()` now returns `"token"` for every gate-down
  probe (an embedded SPA token still pre-fills the field). Previously desktop mapped
  the no-SPA-token case to `"all"`, which also showed the basic/password fields; those
  send `auth/password-login`, which an ungated dashboard does not accept, so the form
  was a dead end. Test: `gate_down_without_spa_token_offers_token_login_only`
  (`connect.rs`, wiremock). This supersedes the earlier "covered, no change" verdict.
- **34a588d7 — read providers when a proxy gates /api/status with 401 — ported.**
  Mobile `ui/authlogin/GatewayAuth.kt` `probeGatewayAuth`. Desktop `RestClient::probe`:
  a 401 on `api/status` whose `api/auth/providers` lists providers returns a
  `Gate::Gated` result (`auth_required: true`, `browser_supported: false`). A 401 with
  no providers stays `AuthExpired`. Tests: `probe_proxy_gated_status_401_still_reads_providers`,
  `probe_status_401_without_providers_stays_auth_expired` (`tests/rest_auth.rs`).
- **ae028175 — offer sign-in providers in the re-login dialog — covered.** Mobile
  moved re-login into `ChatReloginController` with a dialog. Desktop has no re-login
  dialog: a typed `AuthExpired` (`UiError.auth_stale`, `chrome`/`connect.rs`) routes the
  user to the Connect screen, which re-probes and lists the gateway's providers
  (password form for password providers; browser ones are not supported, see below).
  The app-wide notice (80c7d295) points there.
- **4ea0f7c6 — Tailscale MagicDNS as local for the LAN gate — N/A.** Mobile
  `data/remote/LocalNetwork.kt` exists only for the Android 17 `ACCESS_LOCAL_NETWORK`
  runtime permission. Desktop has no such permission gate and no LAN check to
  adjust.
- **80c7d295 — app-wide connection-lost banner — ported (QML).** Mobile
  `ui/common/OfflineBanner.kt` + `HermesScaffold.kt`. Desktop `main.qml` shows a
  slim strip over the screen stack when a profile is connected
  (`app.connectedName !== ""`) and `chat.gatewayLabel` is `disconnected`,
  `reconnecting`, or `auth_expired`. It appears after 1 500 ms (mobile
  `OFFLINE_BANNER_DELAY_MS`) and stays hidden while `connecting`. Desktop has no
  per-chat banner, so the strip is shown on every screen, chat included (mobile
  opts chat out). Colors: `Theme.colorWarningContainer` / `colorOnWarning`.
- **6ef0b15b — retry a booting gateway on a short ceiling — ported.** Mobile
  `data/ws/ReconnectPolicy.kt` (`SERVER_NOT_READY_CEILING_MS = 3000`) and
  `WsTransport.kt`. Desktop: ticket mint 5xx now maps to
  `CredentialError::ServerNotReady` (408/429 stay `Transient`; the handshake's
  5xx and transport errors are unchanged). `ws/client.rs` routes it through
  `AttemptFailure::ServerNotReady` and calls `ReconnectPolicy::advance_server_not_ready()`,
  which pins the ceiling at 3 000 ms instead of doubling. `kanban_events.rs` treats
  it like `Transient` (the tail reconnects). Tests: `server_errors_are_server_not_ready`
  (`ws/credentials.rs`), `server_not_ready_pins_short_ceiling_instead_of_doubling`
  (`ws/reconnect.rs`).
- **4d7f680c — keep the UI responsive during browser sign-in — N/A.** The browser
  (native PKCE) sign-in flow is not ported to desktop (see the "Gateway REST API +
  auth" section; `browser_supported` is recorded but unused). The Android
  `LoginKeepAliveService` (foreground service) and `GatewayBrowserLogin` have no
  desktop counterpart until that flow lands. Revisit with the flow itself.

## Contract snapshot refresh — hermes-agent v0.22.7 (2026-11-07)

Traced mobile source (read-only, `../hermes_mobile` origin/main a63a830d): the vendored
fixture provenance `app/src/test/resources/gateway-contract/SOURCE`
(repo `NousResearch/hermes-agent`, ref `v0.22.7`, sha `b200f5bc…`, 2026-11-03,
path `apps/shared/src/gateway-contract.openrpc.json`) and the contract
`openrpc.json` on that branch. The desktop `fixtures/SOURCE` now carries the
same provenance. Supersedes the 2026-10-12 snapshot bullet above (`7cc3fb8c…`,
258 methods) for every fact below.

- Snapshot now: 259 methods, info title "Hermes TUI/Desktop gateway" (the
  `1.3.2` title suffix is gone), 16 `x-server-requests` (adds `setup_beat`,
  `theme.apply`, `theme.pick`), 78 `x-notifications` (adds `skills.changed`).
- Methods ADDED (no typed descriptor; none is consumed by mobile yet, grep of
  `app/src` on origin/main): `billing.keep_going_on_credits`,
  `groups.attachment.download|upload`, `groups.context`, `groups.discard`,
  `machine.facts`, `onboarding.set_run|skip|start`, `plugins.catalog.lookup`,
  `subagent.roster`. Pin-only: contract-present, no desktop caller.
- Methods REMOVED upstream: `browser.controller.detach|heartbeat|register|result`,
  `onboarding.ensure_setup_profile|ensure_setup_session|mark_seen|record_failed_start|reset_setup_profile`,
  `session.start_chat` (present in the 2026-10-12 fixture, never consumed by the
  desktop; see the T3 name correction above). Mobile origin/main has zero references to any of them
  (`git grep` on `app/src`). The desktop has NO typed params or descriptors for
  them (`grep` of `crates/`: none), so there was nothing to remove or mark
  legacy. The only remaining mentions are historical notes in this file and
  `docs/ARCHITECTURE.md`.
- `skills.changed` push (v0.22.7): "a skill root moved; refetch
  `commands.catalog`". Mobile origin/main does not consume it (no `skills.changed`
  literal in `app/src`). Desktop keeps the manual-refresh decision; the
  drift test pins it as contract-present with no consumer
  (`skills_changed_is_a_contract_notification_with_no_consumer`). Re-evaluate
  before wiring a consumer.
- `plugins.manage` gained two optional params, `inspected_sha` (string) and
  `names` (string array). Typed as `Option` on `PluginsManageParams` so the
  fixture-exact params gate stays green. Mobile never sends them (the install
  path is REST-only), so the desktop does not send them either.
- `SessionUsageResult` gained `credits_usage_window` (bool, result-only; the push
  `Usage` shape does not have it) and `plan_gauge` (`PlanGauge`: `id`, `label`,
  `used_bp` required upstream, `resets_at_ms` optional). Typed as `Option` members
  with a new `PlanGauge` struct. Source: fixture `SessionUsageResult`/`PlanGauge`.
- `SessionUsagePayload` relaxed: `usage` is no longer required upstream (no
  `required` array). The Rust type is now `Option<SessionUsageResult>`. The
  deprecated flat top-level counters (`input_tokens`, `plan_gauge`, ...) are not
  modelled (fixture marks them deprecated; the `usage` member is the read path,
  see the fixture description). The drift test pins the relaxed shape.
- `hermes-app` `UsageSnapshot::merge_with` (`crates/hermes-app/src/usage.rs`)
  merges the two new `SessionUsageResult` members (`credits_usage_window`,
  `plan_gauge`) like every other member: an omitted key keeps the previous
  value. Required for the struct literal to compile.

## Sessions history parity with mobile v3.0.1 (QoL card t_165a337e — decisions, 2026-11-07)

Scope check against `mobile` origin/main. Each upstream item is either recorded
as N/A with a reason or as deferred. Desktop Sessions = WS `session.list` +
`session.active_list` snapshot, flat list, search filter, read-only rows.

- **ecc05152 (#1642) status kinds — partial, rest N/A (owner decision 2026-11-09).**
  Desktop ships Running / Needs input only. The approval, clarify, done and failed
  chips are N/A on desktop for now. Mobile source:
  `app/src/main/java/com/m57/hermescontrol/data/model/SessionLiveStatus.kt`
  (WORKING, WAITING, WAITING_APPROVAL, WAITING_CLARIFY, DONE, FAILED) and
  `ui/sessions/SessionLiveStatusReducer.kt`. Desktop keeps Running / Needs input
  (`LiveStatus` in `sessions.rs`). Reason the approval/clarify split is not ported:
  the `session.active_list` wire only says `working`/`waiting`
  (`data/ws/SessionLiveStatusSource.kt`), and the approval/clarify events that
  refine it arrive on the owning chat transport, which the sessions engine's
  second connection never receives (see the sessions-engine notes above). DONE
  and FAILED derive from the shared-DB fields listed under 7166fa75, which desktop
  does not read. Revisit with a REST or event-fed source.
- **7166fa75 (#1732) shared unread and activity badges — N/A (owner decision 2026-11-09).**
  Not implemented: no REST list fetch and no read-marker PATCH on desktop. Mobile source: `data/session/SessionSharedStatus.kt`,
  `data/session/SessionReadMarker.kt`, `data/model/SessionListResponse.kt`
  (`last_activity_at`, `last_activity_description`, `last_read_at`, `unread`).
  Those fields exist only on the REST `GET api/sessions` row. The desktop
  sessions engine has no REST list fetch and the typed WS row
  (`hermes-proto` `SessionListRow`) carries none of them. Needs an owner
  decision on a REST list path and on the read-marker write (`PATCH`), which
  is a new write surface.
- **daab19e9 (#1647) reset sessions as independent conversations — N/A.**
  Mobile source: `data/model/SessionBranchTree.kt`, `SessionListResponse.kt`
  (`_reset_from`, `_branched_from`). Desktop builds no branch tree: every WS row
  is its own list entry, so a `/new` reset (same `parent_session_id`) already
  shows as a separate chat. Mobile's change fixes the tree grouping that desktop
  does not have. Re-check if a tree view is added.
- **0d690045 (#1654) stale rename snapshots, 0d3ac495 (#1663) fenced pin/archive/
  rename writes — N/A on the current screen.** Mobile sources:
  `ui/sessions/SessionEditSnapshot.kt`, `SessionsViewModel.kt`. The desktop
  Sessions screen has no rename, pin, or archive action, so there is no write to
  fence and no edit to snapshot. The gateway methods exist in the contract
  (`session.title`, `session.archive`, `session.set_hidden`) if an action surface
  is added later.
- **306aaff8 (#1633) scoped Undo for pin/archive, 7249078e prune archived chats,
  85fe38eb archive toggle placement — N/A (owner decision 2026-11-09).** Mobile sources:
  `ui/sessions/SessionHistoryUndo.kt`, `HistoryActionSnackbarHost.kt`,
  `SessionsScreen.kt`, `ui/sessions/components/SessionActionMenu.kt`. Desktop has no
  history-row pin or archive action, so there is nothing to undo, prune or relocate.
  Revisit only if a history-action menu is added.


## Canonical clarify (mobile v3.0.1, card t_9c6e0013, 2026-11-09)

Traced against `../hermes_mobile` origin/main (dev lags it; release line is origin/main).

- Capability gate: `client.capabilities` reply `canonical_clarify_batch` (contract `ClientCapabilitiesResult`) is stored per connection and reset on disconnect (`hermes-proto` `WsClient::canonical_clarify_batch`). Mobile: `data/ws/RpcChannel.kt` `canonicalClarifyBatch`. Each capability reply replaces the flag (not OR-ed).
- Session authority: `gateway.ready` payload `session_authority` (`WsClient::session_authority`). Mobile: `RpcChannel.kt` `sessionAuthority`.
- `prompt.submit` gets `clarify_batch: true` ONLY when both flags are set (`WsTransport.kt` `sendMessage`, #1769). The static contract's `PromptSubmitParams` does not list the key (`additionalProperties: false`), so `clarify_batch` is client-owned: it is left out of `keys()`/`all_fields_set` (mobile `GatewayContractTest` skips `prompt.submit` for the same reason).
- Batch (more than one question) WITH a server request id and the canonical flag: one `clarify.lock` per open question, in question order. Params `{request_id: <server request id>, question_id, answer}` (`contract/ClarifyLock.kt`; `ChatClarifyDelegate.kt` passes `serverRequestId`, not the clarify id). Locked questions are not re-sent. Result `status`: `ok` (with `remaining`; a non-empty `remaining` keeps the card open with "Questions still remaining"), `expired` (closes the card for good, "Clarify request expired"). Nothing sent (all locked) → one probe lock on the first question instead of inferring completion.
- Single owner prompt (`clarify.request` with `execution_generation`, no server request id): `clarify.respond` with EXACTLY `{session_id, execution_generation, prompt_id, answer}`; `prompt_id` = the clarify/request id (`ChatViewModel.kt`, `ChatClarifyDelegate.kt` `canonicalClarifyRespondParams`). The contract's `ClarifyRespondParams` is `additionalProperties: false`, so no legacy keys (`response`, `question_id`, `clarify_id`, `request_id`) ride along.
- Single server-request clarify keeps `server.respond {"answer": …}` in both modes. Mobile's origin/main `ChatViewModel.kt` sends that shape for a single server request even when the canonical flag is set (the canonical single path only runs when there is no server request id). The card's "use canonical when advertised" wording was therefore applied to the batch (`clarify.lock`) and the fenced owner prompt (`clarify.respond`), not to single server requests.
- Closing: `clarify.settled` (`prompt_id`, EventParser `clarify.settled` → `ClarifyExpire(settled = true)`) closes the request for good; `clarify.expire` and `request.cancel` do too. The desktop keeps a bounded closed-id set (`EngineState::closed_prompts`, 256) and drops any clarify whose server request id or request id is in it, so a replay never re-shows a card (mobile `settledClarifyIds`, #1779). A settled answer also closes the ids it answered (`ChatEngine::close_and_remove_prompt`).
- Fixture: the offscreen fixture models the canonical gateway (batch = `clarify.lock` wire lines); `EngineConfig { legacy_clarify: true }` restores the pre-canonical shapes for legacy coverage.
- Open: no live gateway was reachable from this sandbox, so the `t_a42750d4` check (single `{answer}` and the batch `clarify.lock` shape against a real v3.0.1 gateway) is NOT answered by live evidence here. The shapes above match the shipped mobile code and the contract snapshot.

## Stamped stream dedupe (mobile v3.0.1, card t_8967618d, 2026-11-09)

Traced against `../hermes_mobile` origin/main: `app/src/main/java/com/m57/hermescontrol/data/ws/StreamSegmentGate.kt`, `EventParser.kt` (stamp read at the `message.token`/`message.delta` and `message.start` branches), `ui/chat/ChatViewModel.kt` (gate call site and `markTurnCompleted` on `message.complete`); origin commits 46fed81a (#1757) and 72d0d3b5 (#1768).

- Stamp: `message.delta` (and the `message.token` alias) carries `turn_id` (non-empty string), `segment` (non-negative int) and `offset` (non-negative int, UTF-16 code units of that segment already sent). A frame without `turn_id` or `segment` is unstamped; a stamped frame without `offset` passes through unchanged. Desktop: `hermes-app/src/stream_gate.rs` `stamp_of`.
- Delta admission per turn: a full repeat of applied text is dropped; a partly re-sent chunk is trimmed to its unseen tail (offsets in UTF-16 units, so astral characters count as two); a newer segment must start at offset 0; a chunk starting past the applied end is a gap, which quarantines the turn (later deltas drop until completion) and triggers a transcript resync.
- `message.start` with a `turn_id` is dropped when that turn already started or completed, or when a newer turn was already observed. `message.complete` with a `turn_id` retires the turn (clears any quarantine; the completion text stays authoritative).
- Scope: the gate resets on profile wiring. Retention is bounded (50 sessions, 20 turns per session, LRU).
- Not ported yet: `message.interim` segment seals. Mobile uses them to advance the segment and reset the offset cursor. Desktop does not consume `message.interim` (it is ignored in `parse_gateway_event`), so a new segment is detected from the first stamped delta of that segment instead.
- Replay: the gate runs on the replay path (`session.events.since`) as well as the live path, so a reconnect that re-sends deltas cannot double the transcript.
## Mobile v3.0.1 parity: skills lock, plugins update-all, Kanban alerts (card t_b08e5145, 2026-11-07)

Traced against `../hermes_mobile` origin/main. Each upstream item is ported or recorded as not applicable here.

- **Skills lock** (mobile 88498748: `data/model/LockSkillRequest.kt`, `HermesApiService.kt` `PUT api/skills/lock`, `ui/skills/components/SkillDetailDialog.kt`). PORTED, REST only (not in the openrpc fixture). `Skill.locked` is optional (`None` on pre-lock gateways). `RestClient::lock_skill`; engine `SkillsOp::SetLocked` allows one write at a time and accepts the reply only when `ok` and `name` echo. The row button in `settings/skills.qml` replaces mobile's detail dialog. The profile is not sent: the REST client is already bound to the active profile.
- **Plugins Update all** (mobile b0743ab7: `data/ws/PluginManageRepository.kt` `updateAll`). PORTED, UNTYPED. `plugins.manage {action: "update_all"}`, reply `PluginUpdateAllResult` (tolerant reader, `hermes-proto/src/params.rs`). DRIFT: the fixture `PluginsAction` enum (`openrpc.json`, `PluginsAction`) lists neither `update_all` nor `auto_update`. The typed enum must stay a subset of the fixture (drift test), so the desktop sends both as untyped JSON (`plugins.rs` `manage_update_all_params`, `manage_auto_update_params`). Mobile's own `test/resources/gateway-contract/openrpc.json` lacks them too, so the upstream contract is behind the gateway. Confirm against a live gateway, then refresh the fixture.
- **Plugins auto-update switch** (mobile b0743ab7: `PluginAutoUpdateState`, `auto_apply` / `check_hours`). PORTED, UNTYPED for the same reason. Read on every plugin refresh; written with `{action: "auto_update", enable}`. Header switch in `settings/plugins.qml`. `check_hours` defaults to 24.
- **`plugins.catalog.lookup`** (mobile 2adf, backs the `hermes://plugin/install?catalog=` deep link). NOT PORTED, not applicable here: the desktop has no deep-link handler for `hermes://` URLs. The method is in the fixture (`openrpc.json`, `PluginCatalogLookupParams`) and stays untyped.
- **Kanban alerts switch** (mobile 44544cc9: `KanbanBackgroundAlertMonitor.kt`, `BehaviorSection.kt`). PORTED as an app-local switch, not gateway config: `window.json` key `kanbanAlerts` (default on), Settings → Desktop, `notify::Gate::set_kanban_enabled`. Off silences only the kanban notices (`KanbanBlocked`, `KanbanCompleted`); chat and approval notices keep firing.
- **Kanban background completion and attention alerts** (mobile 2a6e1fa9: `KanbanBackgroundAlertMonitor.kt`). PORTED on the desktop's events socket, not an Android foreground monitor. `kanban::completed_notice` fires for a fresh `completed` event on the selected board (same 120 s freshness as `blocked_notice`). The attention alert was already present as `blocked_notice`. Click opens the task (`Target::Kanban`). The rate key is per task.
- **Clarify card cleared after answer** (mobile c6e2a7c0: `ChatClarifyDelegate.kt` `SettledClarifyIds`, `canonicalClarifyRespondParams`). PARTIALLY PORTED. Ported: the settled-request memory (`chat_prompts.rs` `settled_clarify_ids`, cap 256). `upsert_prompt` drops a replayed `clarify.request` for a request that was answered, cancelled or expired. Test `answered_clarify_does_not_come_back_on_replay`. NOT ported: the canonical owner-prompt respond (`prompt_id` + `execution_generation` + `session_id` only). The desktop still answers server requests with `{answer}`, as before. The canonical shape needs a live gateway to verify; it is a follow-up.
- **MCP runtime status** (mobile f1b13702, `McpRuntimeStatusDecoder.kt`). Not in this card. The desktop has no MCP screen. Tracked by card t_48ed3eb9.
- **Team Gateway relay labels** (mobile aa9014a3). Not in this card. The desktop has no channels or messaging-platform screen. Tracked by card t_140a7d33.
## Team Gateway relay flags on messaging platforms (mobile v3.0.1, card t_140a7d33)

- `GET api/messaging/platforms` rows carry three relay flags, `disabled_by_relay`,
  `relay_fronted`, `relay_exclusive` (hermes-agent v0.23.0, mobile issue #461). Absent on older
  backends, so they decode as `false`. Source: mobile `aa9014a3`,
  `app/.../data/model/MessagingPlatform.kt`.
- Chip precedence (mobile `ui/channels/components/RelayChip.kt`, `relayChipFor`): exclusive →
  `ViaRelay`; else disabled_by_relay → `ManagedByRelay`; else fronted → `SharedBotOnly`; else `None`.
  Desktop port: `crates/hermes-proto/src/rest/messaging.rs` (`relay_chip_for`). No UI yet.
- Relay-exclusive switches the direct adapter off at every gateway start, so a `disabled` state on
  such a row is the relay's decision, not a user setting. The future Channels card must not offer a
  live toggle on `ViaRelay` rows.
## Profile PIN lock and device-local profile state (mobile v3.0.1 — card t_2082caf7, 2026-11-07)

Mobile sources (commit ids, all in `../hermes_mobile`): `4c271e2e` (#1652) PIN profile
lock, `profilelock/ProfileLock.kt` + `ProfileLockStore.kt`; `3e841c72` (#1765)
device-local active profile, `data/session/ActiveProfileSource.kt`;
`4434ebbc` (#1747/#1749) device-local agent display name,
`data/local/AgentDisplayName.kt`.

### Profile lock — ported (store + read path)

- Storage (owner decision, option B): `profile_lock.toml` (0600) in the config
  dir, sibling of `profiles.toml`. Stores only the PBKDF2-HMAC-SHA256 hash and
  the 16-byte salt, hex-encoded. The PIN is never written.
- Parameters match mobile: 120 000 iterations, 256-bit output, 4-8 digit PIN,
  5 failed attempts then a 30 s cooldown (`ProfileLock.MAX_ATTEMPTS`,
  `LOCKOUT_MS`). The compare is constant-time (mobile `MessageDigest.isEqual`).
- Fail closed (mobile `ProfileLockStore.read`): a present-but-malformed or
  incomplete policy file reads as enabled with no target. No PIN unlocks it.
  Recovery is deleting the file by hand. Too-new versions are refused.
- Gates exposed by `ProfileLock`: `allows_active_profile`, `allows_connection`
  (mobile `allowsActiveProfile` / `allowsConnection`).
- Crates added to `hermes-store`: `pbkdf2 0.12`, `sha2 0.10`, `getrandom 0.3`
  (all RustCrypto or already in the lock file).
- Not yet wired: the lock dialog, the navigation/route gate and the RPC gates
  (mobile `allows`, `allowsRpc`, `allowsSlashCommand`). Those need desktop UI
  work and a card of their own.

### System-auth app lock (mobile `58e5cd23`, #1622) — NOT ported

Owner decision: the Android system-auth app lock (`applock/AppLockStore`, the
biometric/device-credential prompt) is Android-only and is not ported. The
desktop profile PIN lock above is the only app-lock surface.

### Device-local active profile (mobile `3e841c72`, #1764/#1765) — read path ported

- Storage: `device.toml` (0600), `active_profile` keyed by connection profile
  id, and `agent_names` (see next bullet). Device-local, never sent to the
  server.
- Read path: `hermes-app` `model.rs` `fetch_active_profile` prefers the
  device-local pick for the wired connection. It falls back to the server's
  sticky active profile only when the device has no pick. Mobile's
  `ProfileSwitchCoordinator` no longer calls `POST api/profiles/active`. The
  desktop has no profile-switch writer yet, so nothing sets the device pick
  today. The write side (a profile picker that calls
  `DevicePrefs::set_active_profile`) needs a UI card.
- Desktop delta: no server `set_active_profile` call exists to remove, so
  nothing is deleted. The server's sticky profile is only read as fallback.

### Device-local agent display name (mobile `4434ebbc`, #1747) — store ported

- `DevicePrefs::resolved_agent_name` mirrors mobile `AgentDisplayName.resolve`:
  custom name, then profile name, then `Hermes` for the default or blank profile.
- Custom names are stored per connection + profile, using mobile's
  length-prefixed key (`agent_key`). They are trimmed and capped at 40 chars.
  A blank name clears the custom name. `rename_agent_name` moves a custom name
  when the server profile is renamed. The custom name never renames the server
  profile.
- Not yet wired: the agent-name dialog and the chat header label.
- Tool command detail: `tool.start` carries `context` (one-line description,
  e.g. the command) and `args` (`args.command` for bash). Desktop shows
  `context`, else `args.command`, as the tool block's detail line
  (`crates/hermes-proto/tests/fixtures/openrpc.json` ToolStartPayload;
  `crates/hermes-app/src/chat.rs` `tool_detail`).
- Live tool follow: `tool.progress` `{tool_id, name, preview}` arrives while a
  tool runs. `preview` is a short string, not a stdout stream; mobile shows it
  as a single line (`mobile/app/.../ui/chat/ToolBubble.kt`, `maxLines = 1`).
  Desktop shows the latest non-empty line of each preview on the running tool
  block (`chat.rs` `live_tail`). The preview is transient and never persisted;
  `tool.complete` clears it. Preview content for a real shell command is not
  verified here (no live gateway in the worker sandbox).
- `tool.generating` `{name}` (ToolGeneratingPayload) is still not handled by
  desktop; it only signals argument generation.
## Live subagent / background roster (mobile v3.0.1, card t_2ad6aca9, 2026-11-09)

- Source: mobile `data/ws/SubagentRosterDecoder.kt` (decoder), `SessionLiveStatusSource.fetchLiveWorkRoster` (-32601 = unsupported), and the ChatViewModel call sites.
- RPC: `subagent.roster` with `{}`; the result is `{sessions: [{session_id, subagents, background}]}`. `session_id` is the STORED id.
- Desktop port: `crates/hermes-app/src/live_work.rs` (pure decoder, classifier, badge copy). Counts are integers. Missing, non-numeric or negative counts read as 0, and a float such as `2.0` also reads as 0. Rows without live work are dropped. A reply with no `sessions` array is "unknown", so the last good badges are kept.
- Engine (`sessions.rs`): polled with the 30 s active-status backstop and on every list refresh. A valid reply replaces the whole map, so a conversation that empties clears its badge. A -32601 reply stops the polls until the next connect. Disconnect and auth-stale clear the map.
- UI: session rows show a subagent pill and a background pill (`SessionsScreen.qml`, `rowSubagents` / `rowBackground`). Empty strings hide a pill.
- Not done: no chat-header badge. The session row is the surface.
## Hosted rooms (groups.*, card t_ebf81ef4, 2026-11-09)

Traced against `../hermes_mobile` origin/main a63a830d. Plan and open questions: `docs/HOSTED-ROOMS-PLAN.md`.

- Capability gate: `groups.capabilities {profile}` is open only with `protocol_version == 2`, every name in `REQUIRED_METHODS`, the features `idempotent_send`, `monotonic_log`, `room_identity`, and `max_log_limit > 0`. Mobile: `data/ws/HostedRoomsSource.kt` `capabilities()`, `REQUIRED_METHODS`, `REQUIRED_FEATURES`. Desktop: `hermes-proto/src/hosted_rooms.rs` `gate()`.
- `-32601` on the probe means no hosted rooms (mobile `HostedRoomsSource.capabilities`). Desktop treats it as `HostedRoomsCapabilities::UNSUPPORTED`.
- `groups.*` is NOT in mobile's `PROFILE_SCOPED_METHODS` (`data/ws/WsMethods.kt`). Mobile sends `profile` explicitly; desktop does too and the WS layer must not inject it.
- `groups.context` routing fields are omitted when unset, so the server keeps its current routing (mobile `data/ws/contract/HostedRooms.kt` `HostedContextParams`).
- Mobile's "discard unsent messages" (927f5daa, `ui/bots/group/HostedRoomsController.kt` `cancelPendingSend`) sends no RPC. `groups.discard` has no mobile caller (`git grep` of `app/src` on origin/main). Product question open: see the plan doc §5.
- `groups.attachment.upload|download` have no mobile caller on origin/main (`git grep` of `app/src`). The contract sets no byte or type limit. Product question open: see the plan doc §5.
- Attachment bytes (`RoomAttachmentBytes.data_base64`, `GroupsAttachmentUploadParams.data_base64`) are redacted in `Debug` on desktop.
- **prompt.submit refusals — `SESSION_NOT_OWNED` / `SESSION_OWNER_UNCONFIRMED`.** A
  refusal is a JSON-RPC error with a code in 4000..=4999 and a string
  `error.data.reason`; only the string form counts (mobile `refusalReasonOf`).
  `SESSION_NOT_OWNED` = another window owns the chat, so the message was not sent.
  `SESSION_OWNER_UNCONFIRMED` = the owner did not confirm in time, so the message
  may already be queued (uncertain). Desktop maps them in `classify_submit_error`
  (chat_engine.rs). Traced in `../hermes_mobile` commits 7dd3dce1 and e5a3911b
  (`ui/chat/ChatSendStore.kt`, `ui/chat/ChatViewModel.kt`). `prompt.cancel` and
  `prompt.receipt` (mobile b79f32a4) have no call sites and no `admission_id` source
  in the contract, so desktop does not use them; `session.interrupt` stays the only
  cancel path (owner decision, card t_e2e60846).
## SSH tunnel transport (card t_b17d54ec, phases 1-2 — 2026-11-07)

Owner decisions Q1-Q4 are the recommended defaults (card comment 2026-11-07 11:17):
TOFU with user-confirmed `SHA256:` fingerprint, changed key = hard refuse; key
path (not key material) in the OS keyring; `russh`; password + key/passphrase.
Plan: `docs/ssh-tunnel-transport.md`.

- **Tunnel config model (no secrets) — `crates/hermes-store/src/ssh_tunnel.rs`.**
  Port of mobile `app/src/main/java/com/m57/hermescontrol/data/tunnel/SshTunnelConfig.kt`
  (mobile commit 01515c49, present at `../hermes_mobile`; `git -C ../hermes_mobile show 01515c49`
  lists it). Fields:
  `ssh_host`, `ssh_port` (22), `username`, `remote_host` (127.0.0.1),
  `remote_port` (9119), `auth` (`password` | `private_key{key_path}`). Passwords
  and passphrases are never serialized here.
- **Host-key trust file — `crates/hermes-store/src/known_hosts.rs`.** Mirrors mobile
  `app/src/main/java/com/m57/hermescontrol/data/tunnel/KnownHosts.kt` (`entryKey(host, keyType)`,
  `check(host, keyType, keyBase64)`, `without(host)`). Desktop behaviour:
  `check(host, port, key_type, fp) -> Match | Unknown(fp) | Changed{expected, presented}`;
  `accept_new(host, port, key_type, fp)` refuses to overwrite (a changed key needs an
  explicit `forget` first); `forget(host, port)` drops every key type for that
  `host:port`. Trust is per `(host, port, key_type)`, so a server offering both an
  Ed25519 and an RSA host key keeps one entry per type, and a changed key of one type
  leaves the other untouched. File `known_hosts` in the config dir, one
  `[host]:port keytype SHA256:<fp>` per line (brackets only for hosts containing `:`),
  atomic write 0600.
- **Deliberate divergence (malformed trust file).** Mobile `KnownHosts.parse` skips
  malformed lines (fewer than 3 fields, empty host/type/key). Desktop refuses the
  whole file on any malformed line, and `load` surfaces the error instead of treating
  the file as empty. A corrupt trust file must not silently weaken host-key checks.
  Chosen for safety; it is a divergence, not a port.
- **Other divergences from mobile.** Mobile stores the full base64 key; desktop
  stores the `SHA256:` fingerprint, which is what the user confirms. Mobile identity
  omits `:22`; desktop always writes `host:port`. Both are storage-format choices with
  no effect on match semantics.
- **Not yet linked to profiles.** Profile linkage (`ssh_tunnel` per profile, in a
  `tunnels.toml` sibling of `profiles.toml`) and the russh supervisor are the next
  slice: `ConnectionProfile` has 12 struct literals across hermes-app, so the
  linkage was kept out of this change.
## MCP servers section — runtime status + needs_auth (mobile v3.0.1 #419, card t_48ed3eb9, 2026-11-09)

Mobile source: `f1b13702` (#419, merged as #1774) on `origin/main`.
- `app/.../data/ws/McpRuntimeStatusDecoder.kt`: `mcp.servers.status` reply
  `{servers: [...], checked_at}`; rows keyed by name; `needs_auth` missing reads
  false; a reply without a `servers` array decodes to null (no evidence).
- `app/.../ui/mcp/McpJsonParser.kt` `McpHealthStatus.resolveForServer`: a runtime
  row is authoritative. `needs_auth` → sign-in; connected → healthy; `disabled`,
  `connecting`, `failed` → their own state; `configured`/`lazy` (never probed) →
  not connected, never an error. No row → legacy inference (desktop: Disabled
  when config-disabled, else Unknown; never Connected).
- `app/.../data/ws/WsMethods.kt`: `mcp.servers.status` is in the
  `PROFILE_SCOPED_METHODS` allowlist, so the WS layer injects `profile`; the typed
  params carry no `profile` member (drift test `mcp_servers_status_*`).
- `app/.../data/remote/HermesApiService.kt:574` `GET api/mcp/servers`; model
  `data/model/McpServer.kt`. Desktop decodes only the card fields (name, transport,
  enabled, status, error, auth, tools, source, plugin). `url`, `command`, `args`,
  `env`, `headers` are not decoded.

Desktop as built:
- Settings section `mcp` ("MCP"), registry row between `plugins` and `providers`
  (owner decision A, 2026-11-09). Page `qml/settings/mcp.qml`; engine
  `crates/hermes-app/src/mcp.rs`; bridge `mcp_bridge.rs`; REST
  `hermes-proto/src/rest/mcp.rs`; WS typed descriptor `MCP_SERVERS_STATUS`
  (`hermes-proto/src/methods.rs`, result in `params.rs`).
- Merge: config list (REST) + runtime rows (WS) by name. Config order is kept;
  runtime-only rows are appended. A failed runtime read clears the runtime
  evidence (no stale "connected"); the list still shows configured state and a
  warning line.
- Read-only. Add, test, delete, OAuth sign-in and the `mcp.servers.oauth.*`
  flow are follow-up cards. The needs_auth marker is shown; the in-app sign-in
  affordance is not.
- Not ported: mobile's "plugin-owned servers are read-only" disabled button
  (no button exists yet); mobile's `McpServerTestResponse` health test results
  (no test action on desktop yet).
- **334ebb92 — `session.export` chat export (#1656) — ported.** Mobile
  `app/.../ui/chat/ChatScreen.kt` (`chat_menu_export_chat`) calls `session.export`
  with `{session_id, format: "md", redact: true}` and shares the result's
  `content` (fallback `file`) as text; mobile `data/ws/contract/SessionExport.kt`
  holds the params/result. Desktop keeps the same request, takes `content`
  verbatim, and writes it to a file the user picks (default name = the
  result's `filename`, basename only). It has no `file` fallback because a
  server-side path cannot be read locally. `session.export` is in
  `PROFILE_SCOPED_METHODS` (mobile `WsMethods.PROFILE_SCOPED_METHODS`).
  Desktop code: `hermes-app/src/chat_export.rs`, `chat_engine.rs` (`request_export`),
  `chat_bridge.rs` (`exportSession`, `saveExport`, `exportReady`).
## Model picker and session model (mobile v3.0.1 — card t_b21eabfd, 2026-11-07)

- **02f68d21 — `/model reset` is a registry command — ported.** Mobile
  `ui/chat/ChatModelSwitchDelegate.kt` (`resetSessionModel` → `handleModelSwitch("/model reset")`)
  sends `config.set` `{key: "model", value: "reset", session_id}` (`ConfigModel.kt`). Desktop:
  `slash.rs` routes exactly `/model reset` to `Route::ModelReset` (`is_model_reset`), listed in
  the menu as `/model reset`; `/model <anything else>` stays deferred. `chat_engine.rs`
  `op_model_reset` makes the call, then refreshes `session.usage`. A non-`model` `key` in the
  answer is refused. The `value` echo is used only when it names a model (older gateways echo
  `reset`).
- **6687a3d1 — session model follows live usage — ported, reduced.** Mobile
  `ChatWsEventReducer.kt` `applyUsageSnapshot` (model rule: same label ignoring case, or the bare
  model under the current `provider/` prefix, keeps the label). Desktop: `chat.rs`
  `EngineState::follow_model` runs from `apply_usage`; the meter's Model row shows
  `session_model` (`usage.rs` `meter_for_session`). Not ported: mobile's turn-generation fencing
  (desktop has no per-turn usage payload path; `session.usage` is always a request), and the
  `confirmModelIfChanged` hook into the switch delegate (desktop has no chat switch delegate).
- **99c5c369 — provider on pinned picker rows — largely pre-existing.** Desktop picker rows already
  show the provider name (`CatalogRow.provider_name`, `pickerRowProviderNames`). Desktop has no
  pinned-model section, so there is no pinned row to label.
- **886d4c38 — Daybreak switch, capability-gated — ported.** Mobile `data/model/ModelOption.kt`
  `ModelCapabilities.daybreak` (per model, from the catalog; present-and-true = eligible, it does
  NOT mean enabled). Value: `config.get` / `config.set` with `key: "daybreak"`; the answer's
  `value` is a JSON boolean (strings accepted defensively; mobile `parseDaybreakConfigValue`).
  Writes send `value: "true"|"false"` (strings). Desktop: `rest/model.rs` `ModelCapabilities.daybreak`;
  `model.rs` `daybreak_listed` gates the switch; the Model engine owns a gateway WS wired from the
  same profile via `analytics::wire_rest` (`wire_ws`). `settings/model.qml` shows the switch only
  when `daybreakListed`. Mobile's generation fencing is not ported (the desktop engine applies
  ops serially).
- **ac9d06bb (#1576) — provider usage chip — ported.** Mobile `data/model/ProviderUsageStatus.kt`
  (`usageStatus`): a provider-wide `limit` (scope not `models`, or no model list) is active until
  `resets_at` (unreadable or missing = active); otherwise the tightest `usage.windows` entry
  (scope not `model`, reset not past) with `used_percent`, and the chip shows at ≤20% left
  (critical at ≤10%). Desktop: `rest/model.rs` `ProviderUsage` / `UsageWindow` / `ProviderLimit`;
  `model.rs` `provider_usage_status` + `usage_chip`. Chip text is English, times are UTC
  (`YYYY-MM-DD HH:MM UTC`), where mobile uses the device locale. Shown per picker row (the
  desktop picker is flat, with no provider headers), warn-colored when limited or critical.
- Traced fields: `resets_at` values are OffsetDateTime strings (`parse_rfc3339_epoch` accepts the
  same forms). Mobile source: `data/model/ProviderUsageStatus.kt`, `ui/model/components/ProviderUsageChip.kt`.
- **6687a3d1 composer model — ported (round 2).** Mobile `ComposerToolbar.kt` `currentSessionModel`
  shows the session model in the composer toolbar. Desktop: `ChatSnapshot.session_model` (typed, from
  `EngineState.session_model`) → `Chat.sessionModel` → a `Model: …` label above the composer
  (`ChatScreen.qml`, objectName `composerModel`). Fed by `session.usage` (`follow_model`) and the
  `/model reset` echo. ChatSmoke asserts the label value after the fixture turn's usage push.
- **886d4c38 Daybreak write encoding — verified (round 2).** Mobile `ChatModelSwitchDelegate.kt` sends
  `ConfigSetParams(key="daybreak", value=on.toString())`, a string `"true"|"false"`, and reads the answer's
  JSON boolean `value` (`parseDaybreakConfigValue`, strings accepted defensively). Desktop
  `model.rs op_set_daybreak` sends the same shape. Refused writes re-assert the switch from the confirmed
  `daybreakEnabled` on the next model push (`settings/model.qml` Connections).
- **1788396d — tool.complete top-level `image_path` (#459) — ported.** `image_path`
  sits next to `result` in the `tool.complete` envelope, not inside it. Mobile
  merges it into the result (`../hermes_mobile/app/src/main/java/com/m57/hermescontrol/ui/chat/ToolResultParser.kt`)
  and only accepts absolute image-extension paths (`tool/ToolViewBuilder.kt`).
  Desktop: `chat.rs::tool_image_path` (top-level first, `result.image_path` fallback),
  stored on `RowView.image_path` for live completion and replayed tool rows, rendered
  by `ChatRow.qml` as a `file://` image. MEDIA: directives are tracked separately (t_698ad908).
- **ee6d051d — resolve MEDIA: directives on every transcript path (#1696 / #724) — ported.**
  Mobile: `ui/chat/HostMediaExtractor.kt` (matcher + strip), `ui/chat/HostMediaAttachments.kt`
  (`withHostMedia`, one derivation for live seal/complete, REST and the Room cache),
  `data/remote/GatewayFileClient.kt` (`/api/files/download`, `/api/files/stream` for
  audio/video, `?path=` + `&token=` unless gated). Desktop: `crates/hermes-app/src/media.rs`
  (scanner, strip, `derive`, `download_url`, `resolve_urls`) and `chat.rs::render_agent`.
  Derivation runs on finished agent text only (sealed partials, completion, replay), never
  while streaming, so a half-typed directive never resolves. The store keeps the raw text
  (desktop's analogue of mobile `persistedContent`), so every reload re-derives. Visible
  text is the stripped text; `RowView.raw` (copy source) is stripped too. Files publish on
  `RowView.media`, URLs filled by the engine at snapshot time (`ChatSnapshot`), and are
  published to QML as `rowMedia` JSON (`[{url,name,image}]`). Images render inline
  (`ChatRow.qml`, width-capped); other files are chips that open the URL externally.
  Divergences: no `contentOffset` (desktop renders attachments below the text, not inline
  at the directive position); audio/video are chips, not players; gated/ticket profiles
  send no `token` and the QML loader does not carry the session cookie, so their MEDIA
  files will not load (follow-up: fetch through the authenticated REST client). A directive
  with no valid absolute path leaves the text untouched (mobile `withHostMedia` early return).

## Subagent roster badges (mobile v3.0.1 #387 — trace + as-built)

- Method `subagent.roster`, no params (profile-scoped by the gateway).
  Result `{sessions: [{session_id, subagents, background}]}`; `session_id` is
  the STORED id (the sessions row key). Mobile source:
  `mobile/app/src/main/java/com/m57/hermescontrol/data/ws/SubagentRosterDecoder.kt`
  (upstream commit 2ae29083).
- Decoder: rows without an id or with zero live work are dropped; a missing
  `sessions` array is "unknown" (not "empty"); missing/junk counts are 0.
- `-32601` (method not found) = gateway older than v0.22.6: stop asking on
  this connection. Other failures keep the last good counts.
- Desktop: `crates/hermes-app/src/live_work.rs` (decoder + badge copy), read by
  the sessions engine on connect, on each refresh, and on the 30 s poll. The
  map is replaced wholesale; a conversation that empties clears its badge.
  Shown as neutral pills on the session row (sessions screen only).


## Mobile v3.0.2 hosted-room lead lookup (card t_4c374536, 2026-11-11)

- Mobile source: upstream commit 93daabfb (refactor: untangle tool rendering, #1789),
  `app/src/main/java/com/m57/hermescontrol/ui/bots/group/HostedRoomsScreen.kt`, in
  `HostedRoomsContent`, the `confirmed.routing == "lead"` branch. The change swaps
  `state.snapshot?.room?.members` for `state.snapshot.room.members` (null-safety
  cleanup). The lookup is `.orEmpty().find { !memberId.isNullOrBlank() && memberId == confirmed.leadMemberId }`,
  rendering the "confirmed lead" label only when a member matches.
- Desktop: **no equivalent code path exists.** `crates/hermes-app` has no hosted-room
  snapshot, no room members model, no lead-member lookup, and no rooms QML. The only
  desktop hosted-room surface is the wire layer in `crates/hermes-proto/src/hosted_rooms.rs`
  (`RoomContext.lead_member_id` is a plain `String`, with no lookup over members).
- Verified, no change: (a) a lead-by-memberId lookup (non-blank memberId equal to
  leadMemberId) is not implemented on desktop, so there is nothing to diverge from;
  (b) with no loaded snapshot the desktop has no lookup to yield a stale or panicking
  lead. Desktop has no way to reach the path, so no unit test or smoke was added.
- Revisit when the hosted-rooms screen is built (HOSTED-ROOMS-PLAN.md section 1,
  "not built"). That card must implement the lookup with the same rule as above and
  test both the no-snapshot ("no lead") and lead-found cases.

## Mobile v3.0.2 choice row (card t_eb1bd4f5, 2026-11-11)

- Mobile source (traced on `origin/main`, not the local `dev` checkout):
  `app/src/main/java/com/m57/hermescontrol/ui/common/ExpressiveChoiceRow.kt`. The
  shared single-choice row is a `ButtonGroup` with `overflowIndicator = {}`, each
  option a `customItem { buttonGroupContent = ToggleButton(...), menuContent = {} }`,
  label `maxLines = 1, softWrap = false`, inside a horizontal scroll. Selection:
  `onCheckedChange` emits `onSelect(index)` only when `checked && !isSelected`.
- Desktop before this card: the approval and single-clarify choices were a `Flow` of
  `HButton`s in `qml/ChatPromptBlock.qml` (wraps onto extra lines, no overflow menu),
  and the MoA preset row in `qml/settings/model.qml` was a `Flow` too; a click
  re-emitted `moaSelectPreset` even on the selected preset.
- Desktop change: new `qml/HChoiceRow.qml` (registered in `build.rs`), an `HScrollView`
  (the `ScrollBar.horizontal` attached property exists only on ScrollView; a bare
  `Flickable` fails to load and takes the whole QML root down) that lays out one
  `HButton` per option on one line and scrolls sideways; focus via Tab scrolls the
  focused option into view. `picked(index, text)`
  fires only on a change (`index !== selectedIndex`). Prompt answers use
  `selectedIndex = -1`, so every click answers the prompt. The MoA row sets
  `selectedIndex` from `moaSelected` and emits only on change.
- Not changed: the multi-question (batch) chip rows in `ChatPromptBlock.qml` still use
  a `Flow` (multi-select toggles, not a single choice). Follow-up if it should scroll too.
- Fixture: the `fx-clarify-1` fixture (`src/chat_engine/fixtures.rs`) now carries six
  choices, including one long label, so `--screenshot chat --prompts clarify` shows
  the sideways scroll and no overflow affordance.
- Verified: `container/run.sh smoke` green (fmt, clippy -D warnings, 599 unit tests,
  colour-literal guard, selftest, chat/sessions/logs/cron/kanban/settings/analytics
  smokes). `--screenshot chat /tmp/shots/clarify-6-options-light.png --prompts clarify
  --theme-fixture light` shows all six options on one line, no overflow affordance,
  nothing clipped.
- Fixed later in card t_9605dcfa (see "Clarify hint key range" below): the hint text
  was stale. Digits 1–9 were already registered; only the hint said "Alt+1–4".

## Mobile v3.0.2 parity audit (card t_68b2cd1e, 2026-11-11)

Delta audited: mobile v3.0.1..origin/main (tag v3.0.2 = d4263490, main head c7233eaf), 6 commits.
Mobile source traced read-only from `../hermes_mobile`.

- Gateway contract (`app/src/test/resources/gateway-contract`): **unchanged** since v3.0.1. `git diff --stat v3.0.1..origin/main` lists no file under `app/src/test/resources`. No protocol drift, no contract change needed on desktop. Decision: verified no-op.
- `93daabfb` refactor, hosted-room lead-member lookup (`ui/bots/group/HostedRoomsScreen.kt`): decision **verified no-op**, see card t_4c374536 section above.
- `93daabfb` refactor, `ToolRendererRegistry.kt` deleted and `ToolCatalog.rendererFor(name)` replaces it (`ui/chat/tool/ToolViewBuilder.kt`): desktop has no name→renderer or name→icon table. Tool rows go through one generic path (`chat_rows.rs` builds `KIND_TOOL` rows; `qml/ChatRow.qml` shows a status glyph ✓ ✗ … ·, not a per-tool icon). Nothing to fold into a catalog. Decision: **verified no-op**.
- `93daabfb` refactor, `ChatModelSwitchDelegate` redundant `?.` removed on non-null daybreak `config.get`/`config.set` results: desktop `parse_daybreak_answer` (`crates/hermes-app/src/model.rs`) is total. A null answer, a missing `value`, or a non-bool/non-word `value` returns `None`, never panics. `sync_daybreak` keeps the last confirmed value on `None`. `op_set_daybreak` maps `None` to the "invalid config.set response" error and keeps the confirmed value. Existing tests cover `true`, `"off"`, `" YES "`, `3`, `"maybe"` and `{}`. Decision: **verified no-op**. An explicit null-literal test would add coverage but no behavior change, so it was not added (no code change this card).
- `93daabfb` refactor, `ui/common/ExpressiveChoiceRow.kt` (one-line choice options): decision **ported**, card t_eb1bd4f5 (`HChoiceRow.qml`, section above).
- `93daabfb` refactor, `applock/PrivateWindows.kt` import-only change, comment cleanups in Compose files, test-only changes (`ToolCatalogTest`, `SessionReadMarkerTest`, `ChatViewModelTest`): **skipped**, Android-only code or test with no desktop counterpart. The `ToolCatalogTest` change follows the registry refactor above, which has no desktop equivalent.
- `5e247c56` material3 1.5.0-rc01: **skipped**, Android-only dependency.
- `bcd90e21` latex 1.7.0: **skipped**, Android-only dependency.
- `c7233eaf` Gradle 9.9.0 wrapper and `libs.versions.toml`: **skipped**, Android build tooling.
- `d4263490` fastlane metadata and phone screenshots (`fastlane/.../en-US`): **skipped**, Play Store listing copy and Android screenshots.
- `c30988c9` landing page (`docs/index.html`) and README copy: **skipped**, mobile marketing copy, not desktop product docs.

Result: no desktop code changed by this card. The only desktop change from the v3.0.2 delta is the choice-row port (t_eb1bd4f5). No gateway-contract refresh is needed.

## Batch multi-select chips: one line, scroll (card t_a80f1d9b, 2026-11-11)

- Mobile source: multi-select chips are a Compose `FlowRow` that wraps (`app/src/main/java/com/m57/hermescontrol/ui/chat/components/ClarifyBubble.kt`, ~line 147). Desktop intentionally diverges here, per card t_a80f1d9b: the batch chips used a QML `Flow` and wrapped long lists; they now share `HChoiceRow.qml` in multi mode, one line per chip with horizontal scroll and no overflow affordance, matching the single-choice row (`ExpressiveChoiceRow.kt`, ported in t_eb1bd4f5).
- Multi-select semantics are unchanged: every click toggles its chip and emits `chat.toggleClarifyChoice`; Space on a focused chip is still the registry toggle (card t_1f7cf180).
- The chip row takes no Tab stop (`tabStops: false`): focus enters the section via `focusFirst()`, as before.
## Clarify hint key range (card t_9605dcfa, 2026-11-11)

Decision: keep the existing registry scheme, Alt+1..9 for choices (Card Q10b
batch clarify rows, `shortcuts.rs` `chat.prompt_choice_1`..`_9`). No new
modifier, no cap change. The hint was the bug: it hardcoded "Alt+1–4".

- Mobile reference: the choice row has no key hint of its own, so there is
  no mobile shape to match. Desktop-only UI text.
- `chat_prompts::choice_keys_hint(n)` derives the range from the same bound as
  `choice_position` (1..=9): "" for 0 choices, "Alt+1" for 1, "Alt+1–N" with
  N = min(n, 9). Options past 9 are mouse or Tab+Enter only.
- `prompt_choice_keys` names the widest question of a batch, since the keys
  answer whichever question is focused.
- The hint is built in `ChatPromptBlock.qml` from `chat.promptChoiceKeys(index)`
  (bridge invokable), and each part is omitted when empty: a free-text-only
  clarify no longer shows "choose".
- Unit tests: `choice_hint_names_exactly_the_keys_that_answer` and
  `prompt_hint_follows_the_real_option_count` (chat_prompts.rs).
- Shell tool rows (t_3db6ec4f, `crates/hermes-app/src/chat_terminal.rs`): the command block is read from `args.command` (else `context`) on `tool.start`, and the output from the `tool.complete` payload: `result` as an object (or a JSON string holding one) with `stdout` / `output` / `result_text`, `stderr`, `exit_code` / `exit`; a plain string `result` is stdout; optional `exit_codes` gives per-command codes. ASSUMED, not traced: the mobile tree has no shell-output shape (grep of ../hermes_mobile found none), so this follows the chatsmoke fixture and the terminal tool's own `{output, exit_code}` result. Confirm against a live gateway before relying on stdout/stderr separation (a combined `output` shows as stdout).
- Worker read-only view probe (t_d9c20e3c, run 222), NOT RUN: the card's live probe needs the Hermes gateway, which the card's sandbox cannot reach. Evidence: `~/.hermes` is absent, and 127.0.0.1:9119, :9219 and :9220 all refuse connections (ConnectionRefusedError). The run's `owner_admitted` event carries `session_id` `local-f291883935a146ebcf9d6ae77cc3c54f4c3eea1e5e5dbb9731f44921ea747c36`; that session lives in the host state DB (`/home/mmb/.hermes/state.db`). Checks still open: `session.history` returns full tool output, `session.events.since` with a `last_seen` watermark returns events while the worker runs, and the worker session appears in `session.list`. Shapes for the first two are documented from mobile source above (`session.events.since` at ~L348, `session.history` at ~L1371) but unverified live.

## Read-only worker view (card t_d9c20e3c, 2026-11-13)

- Live probe: WAIVED by the owner (Matthias, card comment 2026-11-13 13:04: "no gateway test", he verifies manually). The shapes below are NOT verified against a live gateway. The owner checks them by hand. Nothing here was probed from the sandbox.
- Worker session id: the newest `owner_admitted` event of the open task (`payload.session_id`, the run's session). Only read when the task has a run (`runs` non-empty), else hidden. Code: `kanban::worker_session_id`. The worker's runtime id and stored id are assumed equal for the event filter (unverified).
- `session.history {session_id}` → `{count, messages: [...]}`, rows consumed by `chat::build_canonical_rows` (same as `session.resume`). Shape from `params.rs` `SessionHistoryResult`; mobile source ref: `WsMethods.kt:9` (name constant) and the ~L1371 history shape noted above. Unverified live: whether full tool output is present in history rows.
- `session.events.since {session_id, last_seen?}` → `{events: [...], latest_seq, truncated, epoch}`. The viewer omits `last_seen` before the first batch. `truncated` or an epoch change → history refetch. Shape from `params.rs` `SessionEventsSinceResult`; mobile ref `SessionEventsSince.kt` (~L348 per the mobile note above). Unverified live: whether events for a session owned by another client are returned.
- Viewer calls only `session.history` and `session.events.since` (`worker_view::WATCH_METHODS` names all three, but `session.list` is NOT called by the viewer; it was a probe-only check). Never `session.resume`, `prompt.submit`, `session.steer`, `session.redirect`, `session.interrupt`, or approval/clarify answers. Pinned by `worker_view::tests::viewer_calls_only_read_methods`.
- Transport: the viewer opens its own WsClient per watch (`chat_engine::selected_watch_wire`, the selected saved profile). The chat engine's socket and session state are not touched. Closing the view aborts the poll task and disconnects.
- Store writes from the reducer are dropped (`WorkerWatch::apply_events`). The viewer never persists anything.
- Event shape for tool rows in the fixture (`worker_view::fixture_batches`) follows the chat fixture and the terminal-tool notes above (`tool.start` `context`, `tool.complete` `result.stdout`). Unverified against the live gateway.

## Maximized live worker log (card t_4379e8a5, 2026-11-14)

- Source: `GET api/plugins/kanban/tasks/{id}/log?tail=<n>&board=<slug>` (the existing expander's endpoint, `hermes-proto` `get_kanban_task_log`). Response fields used: `exists`, `size_bytes`, `truncated`, `content`.
- Default tail: 16384 bytes (the expander's tail, `kanban.rs` `LOG_TAIL_DEFAULT` in `kanban_log.rs`).
- "Load full log" tail: 1048576 bytes (1 MiB), PROVISIONAL. Owner decision (card comment 2026-11-14 08:51, option b). The server's maximum tail is NOT verified. Follow-up: probe `GET .../log?tail=100000000` against a live gateway, record the returned `size_bytes`/`truncated`, and set `LOG_TAIL_FULL` to the server's maximum if that is lower than 1 MiB. Not verified from the sandbox: no gateway is reachable from it.
- Live probe against a running worker: NOT RUN (the owner waived it; the fixture screenshot stands in). The live shapes of the `tail` and `truncated` responses are unverified beyond the existing REST test (`rest_auth.rs`, tail=16384).
- Polling: the QML timer (2.5 s) calls `kanban.logTick()` only while the view is visible and follow is on. The engine drops a tick while a poll is already queued (`log_busy`). Leaving the view stops the timer at once. Ops are serial, so a tick queued behind the close finds the view closed and fetches nothing.
- Change check: the engine strips ANSI (`kanban_log::strip_ansi`), then compares a digest and the text. Only a changed text bumps `logRev`; the QML sets the text only when `logRev` moved.
- Truncation: `meta_line` and `truncation_note` (kanban_log.rs) show the log size and the window. The gateway's `truncated` flag is the only truncation signal used.

## Clarify answers: ack before "Answered" (card t_e5756aea, 2026-11-14)

- Symptom traced: the desktop recorded "Answered …" for a server-request answer whose frame was never written. `respond_to_server_request` returned a status check made before the frame was queued, and `on_frame` dropped the frame silently when the connection was gone, so the transcript said answered while the gateway saw nothing. Captured in `~/container/agent_projects/rusty-hermes-divergingchats/`: a clarify ended `cancelled` after 1.4 s and 8 s, not at the ~90 s timeout.
- The protocol has no reply to a result frame (JSON-RPC: a same-id result is the answer, nothing comes back). The strongest ack available is the socket write. `WsClient::respond_to_server_request_acked` resolves `Ok` only after `stream.send` succeeds; a missing or broken socket is `Err`, never queued (`on_respond_frame`, test `server_request_answer_acks_only_when_written`).
- Every server-request answer (approval, single clarify, batch, dismiss) now goes through `ChatEngine::spawn_server_reply` and settles through `ChatOp::PromptSettled`: success records the row and removes the card; failure keeps the card with "Could not send the answer (…)". `clarify_inflight` refuses a second answer for the same card while the first is in flight.
- A success settles only a card that is still open. A card the gateway closed in flight (`clarify.settled`, `clarify.expire`, `request.cancel`) never shows "Answered" (test `fixture_clarify_late_or_failed_reply_never_records_answered`).
- Debug only: `HERMES_CLARIFY_TRACE=1` logs one line per server-request answer: the id and the result's key shape with string lengths (never the text). Use it for the live check: `[clarify-trace] server.respond id=<srq-…> result={answer(len=N)}`.
- Focus is not an answer: a clarify choice that holds focus is drawn with the focus border; Enter/Space on it only arms it (selected fill, `HChoiceRow.armOnKey`); a second Enter/Space on the armed choice answers. A click always answers. The clarify first choice is no longer drawn as the accent default (`primaryIndex -1`).
- Not verified: the gateway's reaction to the frame. No gateway is reachable from the sandbox, so "gateway acknowledged" is only the socket write here; the live check is an answer to a real clarify with `HERMES_CLARIFY_TRACE=1`.
- App rename (QoL Q14): the QML module id, the app id, the desktop file and the hicolor icon are `click.mmb2.hermarchy` (was `com.m57.rustyhermes`). The installed binary is `hermarchy` (`[[bin]]` in `crates/hermes-app/Cargo.toml`); the Cargo package stays `hermes-app`. The XDG state dir stays `rusty-hermes/` so existing chat.db, profiles and window state keep working. Source: LOCAL `crates/hermes-app/build.rs`, `packaging/click.mmb2.hermarchy.desktop`.

## Chat model and reasoning pickers (QoL Q23, card t_677e2213)

- Mobile sources traced (read-only `../hermes_mobile`): `ui/chat/components/ComposerToolbar.kt` (the pill, the level menu, `buildReasoningLabel`), `ui/chat/ChatViewModel.kt` (`REASONING_EFFORT_LEVELS`, `handleReasoningSlashCommand`), `ui/chat/ChatModelSwitchDelegate.kt` (`handleModelSwitch`, `sendSlashModel`, `setReasoningLevel`), `ui/kanban/KanbanModelOverride.kt` (`supportedKanbanReasoningEfforts`), `ui/model/components/ModelPickerDialog.kt`.
- Reasoning levels, mobile order and labels: `none` None, `minimal` Minimal, `low` Low, `medium` Med, `high` High, `xhigh` XHigh, `max` Max, `ultra` Ultra (`chat_model::REASONING_LEVELS`). Labels are mobile's; nothing is invented.
- Reasoning rule (mobile `supportedKanbanReasoningEfforts`): `reasoningSupport` false → no level and the side is disabled ("No reasoning"); `can_disable_reasoning` false → `none` is not offered ("reasoning always on"). Absent fields mean supported / can disable (full scale). `reasoningSupport` = `supports_reasoning ?: reasoning`.
- Capabilities of the session model come from the `model.options` catalog (WS, `MODEL_OPTIONS`, `include_unconfigured: false`), matched by `provider/model` label or the bare model name. Mobile also merges `api/model/info` for the current model; desktop does not (the catalog row alone decides, so a model the catalog omits gets the full scale).
- Session model switch: `config.set` `{key: "model", value: "<model> --provider <provider> --session", session_id}` (mobile `sendSlashModel` → `handleModelSwitch`). The label shown afterwards is `provider/model` (mobile `"$provider/$model"`). A typed `/model <args>` sends `<args>` as the value (mobile `handleModelSwitch`). `/model reset` is unchanged (`config.set` value `reset`).
- Reasoning write: `config.set` `{key: "reasoning", value: <level>, session_id, scope: "session"}`. A typed `/reasoning <value> [--global|--session]` sends the flag as the scope; a display value (show/hide/...) is sent with no scope unless one was typed (mobile `ChatViewModel.kt` `handleReasoningSlashCommand`). The answer must carry `key: "reasoning"` and a non-empty `value`; the echo is the new level.
- Reasoning read: `config.get` `{key: "reasoning", session_id}` → `{value, display}`; read on session bind and for the `/reasoning` status line (`reasoning: <value> · display <display>`).
- Gating (mobile `setReasoningLevel`): one reasoning write at a time (the pill is disabled while one is in flight); the capability checks are skipped for a global write.
- Not verified live: no gateway is reachable from the sandbox. The shapes above are the mobile contract; the picker's `config.set` answers and the `model.options` WS payload were not observed against a real gateway. Open: the wire-clamped level (`reasoning_effort_wire` in mobile `session.info`) is not shown; expensive-model confirmation (`confirm_expensive_model`) is not offered (a refused switch shows the gateway's error as a notice).

## Token connect and refresh: SPA re-mint first (QoL, card t_e2392829)

- **Acquire order.** Token-mode `connect_saved` and `refresh_saved` use the chat WS order (`chat_engine/transport.rs` `WireAuth::acquire`): `GET /` SPA re-mint first, then the stored token. Each candidate is checked with `GET api/sessions` as a bearer before it is accepted. A re-minted token the dashboard rejects falls through to the stored one. Both failing is the stale-token prompt (`AUTH_STALE`). Mobile source: `mobile/app/src/main/java/com/m57/hermescontrol/data/remote/DashboardSessionTokenRefresher.kt` (`refreshIfStale`).
- **Persist.** A token that differs from the stored one is saved, keeping the profile's other secrets. Token values are never logged. Gated (ticket) connects are unchanged.

## Model picker: pending pick and configured default (QoL, card t_d361c2b7)

- **Configured default source.** `model.options` (WS, `MODEL_OPTIONS`) carries the profile's configured default as TOP-LEVEL `provider` and `model` strings next to `providers` (contract snapshot `ModelOptionsResult`: `crates/hermes-proto/tests/fixtures/openrpc.json` and `../hermes_mobile/app/src/test/resources/gateway-contract/openrpc.json` both define `model`, `provider`, `providers`). Desktop reads them into `ModelOptionsResponse.provider` / `.model` and labels them `provider/model` (`chat_model::default_label`); a bare `model` when no provider is named; none when `model` is empty. The REST `api/model/auxiliary` `main: {provider, model}` pair is a different endpoint and is NOT the picker default. Not verified live (no gateway in the sandbox).
- **Header and picker.** Header label = session model, else the pending pick (empty chat), else the configured default flagged `(default)`. The picker opens on the row the header names (`current` flag on each row).
- **Empty-chat pick.** With no bound session, `config.set` is not sent; the pick is held as pending and the first send writes `config.set {key:"model", value: "<model> --provider <p> --session", session_id}` after the bind and before `prompt.submit`. A failed write shows a notice (`Could not set the model …. Message not sent.`), submits nothing, and keeps the pick pending for the next send. The pending pick is cleared on success, on `/new`, on a session switch, and by `/model reset` in an empty chat.

- Clarify session filter (card t_1423e202, mobile `ChatViewModel.restoreResumeClarifyRequest`): a clarify server request whose `params.session_id` names another session is dropped in `on_server_request` (`chat_engine/events.rs` `clarify_session_admits`). Live requests are compared against the bound runtime id at once. Replayed (`replayed: true`) requests are compared only once a runtime id is bound; before the bind they pass. A blank `session_id` passes, as for envelopes. Approvals are not filtered here.
- Reconnect re-attach (desktop, `chat_engine/session.rs` `reattach_open_requests`): on `Connected` with a bound runtime and stored session, the desktop calls `session.resume` (`omit_messages: true`) and ignores the body. Its `open_requests` re-deliver as `replayed: true` server requests; same-id requests upsert into the open card, so prompts survive the reconnect without duplicates. Full `resume_flow` is not used here because it clears the transcript and prompts.
- Reconnect re-attach fixture seam (card t_67bb7850): `ChatEngine::fixture_status` injects a connection status; fixture mode records `session.resume` on the wire log and re-delivers `FIXTURE_OPEN_REQUESTS` as replayed server requests, so the reconnect test drives the real `reattach_open_requests` and the session filter without a socket.
## Mid-session re-auth: one silent renewal (QoL, card t_30973a07)

- **Trigger.** A `ConnectionStatus::AuthExpired` (the WS credential acquire is 401/403, or the gateway closes 4401/4403) while the session was live in this connection generation. Startup auth failures never renew: the connect screen owns those.
- **One renewal per connected episode.** `chat_engine/events.rs` (`start_renewal`) runs the renewer once, then `ws.connect()` once. `Connected` re-arms the budget. A second auth failure after the renewal, or a failed renewal, lands in the existing auth-expired state (`AUTH_STALE_MESSAGE`, `error_auth_stale`) and nothing reconnects.
- **What renews.** Token mode: SPA re-mint (`GET /`), persisted to the profile store on success. Gated mode: `auth/password-login` with the keyring password and the stored username, no prompt, the new session cookie persisted. Gated profiles with `reprompt_on_expiry` or no stored password do not renew (auth-expired state). Renewal reasons are fixed strings; no token, cookie or password reaches a log or the UI. Code: `chat_engine/transport.rs` (`WireAuth::renew`, `renewer`).
- **Indicator.** The gateway label is `reauthenticating` while the renewal and its reconnect run; `chrome::connection_state` maps it to its own state, the rail dot uses `colorWarning` and reads "re-authenticating", and the offline banner reads "Re-authenticating…". Transitions of the reconnect do not move the label until it settles.
- **Not verified live.** Covered by engine tests against a loopback fake gateway (`chat_engine/tests.rs`, `reauth`). The gated keyring round trip still needs a real Secret Service, as for Q24.
## Token-mode credential order (card t_9c05441f)

- Saved token-mode connects (`connect_saved`, `refresh_saved`) acquire the token in the same order as the chat WS path: SPA re-mint first (`refresh_spa_token`, the embedded `__HERMES_SESSION_TOKEN__`), the stored token as fallback. A re-minted token is validated on `api/sessions` and persisted; a stored token is validated the same way, and when neither works the result is AUTH_STALE. Traced mobile source: `mobile/app/src/main/java/com/m57/hermescontrol/data/remote/DashboardSessionTokenRefresher.kt` (re-mint per refresh) and its test `DashboardSessionTokenRefresherTest.kt`. Desktop: `crates/hermes-app/src/connect.rs` `acquire_token`. Why: a dashboard that restarted with a new token made the stored-only check report a false "Authentication token has expired" while "Enter as X" (which re-mints) worked.
- Kanban board list (`GET /api/plugins/kanban/board`) task rows (`KanbanTask`, crates/hermes-proto/src/rest/kanban.rs) carry `created_at`, `started_at`, `link_counts`, `comment_count` and `latest_summary`, but NOT `model_override` / `provider_override` nor a last-comment snippet; those exist only on the full task (`KanbanTaskFull`). The Inbox (t_e7def01a) therefore shows no model override and no comment snippet on its cards, and makes no per-card REST calls.
