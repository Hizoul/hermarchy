# Hosted rooms (groups.*) — desktop plan

Card t_ebf81ef4. Mobile reference: `../hermes_mobile` origin/main a63a830d (dev lags it).
Upstream commits traced: 2dad0b8d (capability-gated transport), 223d5b3c (shared
room context and lead routing), 54889f29 (member progress), 927f5daa (target
state and discard of unsent messages), 91ec20ab / a63a830d (attention line).

## 1. Status

| Slice | State |
| --- | --- |
| Wire types + typed descriptors for `groups.capabilities`, `groups.context`, `groups.discard`, `groups.attachment.upload`, `groups.attachment.download` | done, `crates/hermes-proto/src/hosted_rooms.rs`, `methods.rs` |
| Capability gate (`hosted_rooms::gate`) | done, pure function, unit-tested |
| Runtime probe, per-connection flag (`WsClient::probe_hosted_rooms`, `WsClient::hosted_rooms`) | done, `crates/hermes-proto/src/ws/client.rs`; on demand, not automatic on connect |
| Any hosted-room UI (list, state, log, send, context panel) | **not built**; desktop has no rooms surface today |
| `groups.list / state / log / send / stop / retry / approve` typed descriptors | **not built**; only their names are in `REQUIRED_METHODS` |

## 2. Capability gate

Mobile source: `data/ws/HostedRoomsSource.kt` `capabilities()`.

Probe: `groups.capabilities { profile }`, with `profile` set explicitly to the
active profile (see §4). The reply is open only when all of these hold:

1. `protocol_version == 2`
2. `methods` contains every name in `REQUIRED_METHODS`
   (`groups.capabilities`, `list`, `state`, `send`, `log`, `stop`, `retry`, `approve`)
3. `features` contains `idempotent_send`, `monotonic_log`, `room_identity`
4. `max_log_limit > 0`

Mapping of the gate result (`HostedRoomsCapabilities`):

- `supported` = all four rules above.
- `driver` = reply `driver` (mobile uses it to enable writes).
- `max_log_limit` = reply value (the caller clamps page size to it).
- `context`, `discard`, `attachment_upload`, `attachment_download` = the method is
  advertised. Every flag is `false` when `supported` is `false`, so a caller
  needs only one check.

Failure rules:

- A JSON-RPC `-32601` (method not found) on the probe means "no hosted rooms":
  treat as `UNSUPPORTED`, do not show an error. Mobile does the same.
- Any other error keeps the previous state and is shown only where the user
  asked for rooms.
- The flag is per connection and resets on disconnect, like
  `canonical_clarify_batch` (`ws/client.rs`). Each reply replaces it.
- Implemented as `WsClient::probe_hosted_rooms()` (async, on the live
  connection) and `WsClient::hosted_rooms()` (sync read, starts closed). The
  probe is on demand: nothing calls it on connect yet, so no extra frame is
  sent at handshake. Outcomes: a decoded reply is gated; `-32601` or an
  undecodable reply closes the gate; a transport error or other RPC error keeps
  the previous value; a probe that finishes after the connection generation
  changed is not stored.

UI rule: **a hosted-room surface is shown only when `supported == true`.** When
the gateway does not advertise groups, no rooms entry appears anywhere. Today
there is no surface, so this rule has no consumer yet. It becomes binding for
the first surface.

## 3. RPC set

| Method | Params (fixture) | Result | Desktop | Mobile caller |
| --- | --- | --- | --- | --- |
| `groups.capabilities` | `profile?` | `GroupsCapabilitiesResult` | typed, gate | yes |
| `groups.context` | `room_id, event_id, purpose, notes` required; `profile?, routing?, lead_member_id?` | `{context, event}` | typed | yes (223d5b3c) |
| `groups.discard` | `room_id, member_id, task_id, execution_generation` required; `profile?` | `{discarded=true, task}` | typed | **none** |
| `groups.attachment.upload` | `room_id, upload_id, kind, name, mime, data_base64` required; `profile?` | `RoomAttachment` | typed | **none** |
| `groups.attachment.download` | `room_id, event_id, attachment_id` required; `profile?` | `RoomAttachmentBytes` | typed | **none** |

Idempotency: `groups.context` takes a client `event_id`. Retrying the same
`event_id` is safe (the server returns the existing receipt).

Null routing fields are omitted, not sent as null, so the server keeps its
current routing. `routing` is `everyone | lead`.

`RoomAttachmentBytes` and `GroupsAttachmentUploadParams` carry file bytes.
Their `Debug` output is redacted to a byte count. Do not log them.

## 4. Decisions made in this slice

Slice 2 (runtime probe, per-connection flag). Owner decisions from the card
comment (2026-11-09 22:07): discard is local-forget only (no `groups.discard`
call), attachments are deferred (no upload/download wiring), and no rooms UI is
built here. Those are recorded in §5 below.


- **Profile is explicit, not WS-injected.** Mobile's `PROFILE_SCOPED_METHODS`
  (`WsMethods.kt`) does not list `groups.*`, and mobile sends `profile` itself.
  The typed params keep an optional `profile` field, and the WS layer must not
  inject it. The drift test pins this through the param tables.
- **Gate is pure and separate from transport.** `hosted_rooms::gate` takes a
  decoded reply. The probe call and the per-connection flag are a later slice.
- **Descriptors for contract-only methods are added now.** `groups.discard` and
  the attachment pair match the fixture exactly, so a later decision (§5) does
  not need a re-pin. Nothing calls them yet.

## 5. Product questions (owner)

**Answered 2026-11-09:** 1a (local discard only), 2a (attachments deferred),
3c (transport and gate here, UI in a later card). The options below are kept
for the record.

Needed before any UI or any caller for §3's "none" rows. Each is a `needs_input`
block on the card.

1. **Discard semantics.** Mobile's "discard unsent messages" (927f5daa,
   `HostedRoomsController.cancelPendingSend`) only forgets the local pending
   send. It sends no RPC and cancels no room work. `groups.discard` exists in the
   contract, and mobile never calls it.
   - (a) Mirror mobile: local forget only, no `groups.discard` call.
   - (b) Add `groups.discard` to cancel one member's task (needs a per-task
     control in the rooms UI).
   - (c) Both: local forget for unsent sends, and server discard for a running task.
2. **Attachments.** Contract has upload and download, with no size or type limit
   in the schema. Mobile has no caller.
   - (a) Defer: no attachment work this round.
   - (b) Download only, to view attachments in the room log.
   - (c) Upload and download. Also needs the byte limit and the allowed `kind`
     values (the gateway's limit is not in the contract).
3. **Scope of the UI in this card.** Desktop has no rooms screen.
   - (a) Full hosted-rooms screen (list, state, log, send, context, progress), mobile parity. Large; split into follow-up cards.
   - (b) Context panel only (`groups.context`), gated and hidden otherwise.
   - (c) Stop at the transport and gate in this card; open a UI card after a decision.

## 6. Verification

- `container/run.sh cargo test -p hermes-proto` green: 182 unit tests, the 38
  contract-drift tests, and the rest of the crate. Gate tests in
  `hosted_rooms.rs` cover each required method, feature and rule, plus partial
  replies, redacted `Debug` and the omitted-routing wire shape.
- Full `container/run.sh smoke` is run before completion (see the card summary).
