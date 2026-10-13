# Rusty Hermes Desktop — Protocol & Store Notes

Worker-maintained record of traced RPC/REST/UI/store facts, one bullet per fact,
citing the mobile source path traced (AGENTS.md). Created with card T9;
protocol sections (gateway methods, REST endpoints, WS events) land with their
cards (T3/T4/T5) rather than being pre-sketched here.

## Store (card T9 — chat history store, rusqlite)

Traced mobile sources (`../mobile/`, read-only):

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
    exactly one dedicated thread for the life of the store (PLAN.md process
    rule); callers talk via a cheap-clone handle over a job channel.
  - Db path: `<config>/rusty-hermes/chat.db` where config = `XDG_CONFIG_HOME`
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