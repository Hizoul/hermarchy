//! Typed params/results for the traced MVP chat-method subset (mobile
//! `data/ws/contract/` classes), plus the `ContractParams` metadata trait the
//! fixture drift test reads.
//!
//! Conventions traced from mobile:
//! * Params: client→server; optional members are `Option` and **omitted when
//!   None** (kotlinx `encodeDefaults = false`); schema-required members are
//!   non-`Option`.
//! * Results: tolerant readers — every field `Option` with sane defaults, only
//!   fields callers actually read (mobile `SessionEventsSince.kt` comment).

use crate::methods::ContractParams;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `session.create` params (mobile `SessionPrompt.kt`): the subset mobile
/// sends. Omitted-but-contract-legal members are unknown to us, so callers
/// can never send accidentally-invalid keys (see drift test).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCreateParams {
    /// Declared surface — desktop clients send `"desktop"` on BOTH create and
    /// resume (`DESKTOP_SESSION_SOURCE`); an omitted source resolves from the
    /// host environment (`tui` on headless backends) and loses the
    /// `desktop_ui` toolset on resume (mobile issue #1450).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd_explicit: Option<bool>,
}

impl ContractParams for SessionCreateParams {
    fn all_fields_set() -> Self {
        Self {
            source: Some(String::new()),
            profile: Some(String::new()),
            title: Some(String::new()),
            hidden: Some(true),
            cwd: Some(String::new()),
            cwd_explicit: Some(true),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("source", false),
            ("profile", false),
            ("title", false),
            ("hidden", false),
            ("cwd", false),
            ("cwd_explicit", false),
        ]
    }
}

/// Declared surface for sessions this client mints or resumes: a constant so
/// the create and resume call sites cannot drift apart (mobile parity).
pub const DESKTOP_SESSION_SOURCE: &str = "desktop";

/// `session.resume` params (mobile `SessionPrompt.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionResumeParams {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omit_messages: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl ContractParams for SessionResumeParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
            omit_messages: Some(true),
            profile: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("session_id", true),
            ("source", false),
            ("omit_messages", false),
            ("profile", false),
        ]
    }
}

/// `prompt.submit` params (mobile `PromptSubmitParams` + `WsTransport.sendMessage`:
/// `queued` is sent only when true).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptSubmitParams {
    pub session_id: String,
    /// Non-Option like mobile (always sent, may be empty when only attachments).
    #[serde(default)]
    pub text: String,
    /// Queue flag: serialized ONLY when true (mobile `WsTransport.sendMessage`
    /// does `queued.takeIf { it }` — an explicit `false` never hits the wire).
    #[serde(skip_serializing_if = "queue_hidden")]
    pub queued: Option<bool>,
    /// Canonical batch clarify flag (mobile `PromptSubmitParams.clarifyBatch`):
    /// serialized ONLY when true, and only on a session-authority gateway that
    /// advertised `canonical_clarify_batch` (mobile `WsTransport.sendMessage`).
    #[serde(default, skip_serializing_if = "clarify_batch_hidden")]
    pub clarify_batch: Option<bool>,
}

/// skip predicate for `prompt.submit.queued` (mobile parity above).
fn queue_hidden(queued: &Option<bool>) -> bool {
    !matches!(queued, Some(true))
}

/// skip predicate for `prompt.submit.clarify_batch` (`true.takeIf { ... }`).
fn clarify_batch_hidden(clarify_batch: &Option<bool>) -> bool {
    !matches!(clarify_batch, Some(true))
}

/// `prompt.submit` is client-owned, like mobile's `GatewayContractTest`
/// treats it: the static contract's `PromptSubmitParams` (additionalProperties
/// false) does not list `clarify_batch`. The flag is sent only on a
/// session-authority gateway that advertised `canonical_clarify_batch`, and
/// that gateway accepts it (checked against real frames in mobile). So
/// `clarify_batch` stays out of the static key table and of
/// `all_fields_set`, and the drift test does not see it.
impl ContractParams for PromptSubmitParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            text: String::new(),
            queued: Some(true),
            clarify_batch: None,
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("text", false), ("queued", false)]
    }
}

/// `clarify.lock` params (mobile `ClarifyLockParams`): lock one answer of a
/// batch clarify request. `answer` is sent as typed; the gateway keeps the
/// batch editable until every question is locked.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClarifyLockParams {
    pub request_id: String,
    pub question_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl ContractParams for ClarifyLockParams {
    fn all_fields_set() -> Self {
        Self {
            request_id: String::new(),
            question_id: String::new(),
            answer: Some(String::new()),
            profile: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("request_id", true),
            ("question_id", true),
            ("answer", false),
            ("profile", false),
        ]
    }
}

/// `clarify.lock` result (mobile `ClarifyLockResult`): `ok` accepted (with
/// the questions still `remaining` when the batch is not settled yet),
/// `expired` when the request ended on the gateway.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClarifyLockResult {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<Vec<String>>,
}

/// `session.interrupt` params (mobile `SessionControl.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionInterruptParams {
    pub session_id: String,
}

impl ContractParams for SessionInterruptParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true)]
    }
}

/// Shared params for `session.steer` / `session.redirect`
/// (mobile `SessionCorrectionParams`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCorrectionParams {
    pub session_id: String,
    pub text: String,
}

impl ContractParams for SessionCorrectionParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            text: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("text", true)]
    }
}

/// `session.events.since` params (mobile `SessionEventsSince.kt`). NO profile
/// field: profile is injected by the WS layer only.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionEventsSinceParams {
    pub session_id: String,
    /// Per-session event seq watermark; omit (None) for a full refetch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<i64>,
}

impl ContractParams for SessionEventsSinceParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            last_seen: Some(0),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("last_seen", false)]
    }
}

/// `config.get` params (mobile `ConfigModel.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ConfigGetParams {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

impl ContractParams for ConfigGetParams {
    fn all_fields_set() -> Self {
        Self {
            key: String::new(),
            session_id: Some(String::new()),
            cwd: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("key", true), ("session_id", false), ("cwd", false)]
    }
}

/// `config.set` params (mobile `ConfigModel.kt`): `key`/`value` always
/// encoded, the rest omitted when None. `profile` injected by the WS layer
/// only — not a field.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ConfigSetParams {
    pub key: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_expensive_model: Option<bool>,
}

impl ContractParams for ConfigSetParams {
    fn all_fields_set() -> Self {
        Self {
            key: String::new(),
            value: String::new(),
            session_id: Some(String::new()),
            scope: Some(String::new()),
            confirm_expensive_model: Some(true),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("key", true),
            ("value", true),
            ("session_id", false),
            ("scope", false),
            ("confirm_expensive_model", false),
        ]
    }
}

/// `client.capabilities` params (mobile `ConfigModel.kt`): sent right after
/// `gateway.ready`; the result's `declines_not_shown` is parsed separately.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClientCapabilitiesParams {
    pub server_requests: bool,
}

impl ContractParams for ClientCapabilitiesParams {
    fn all_fields_set() -> Self {
        Self {
            server_requests: true,
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("server_requests", true)]
    }
}

// ── Ops RPC subset (E1.1) ───────────────────────────────────────────────────

/// `session.list` params (fixture `SessionListParams`): title filter, page
/// limit and the hidden-rows switch, all optional. Profile-scoped on mobile
/// (`data/ws/WsMethods.kt:186` allowlist) → NO profile field; the WS layer
/// injects it (`decorate_profile`, T3 decision). Mobile sends the empty
/// `data object SessionListParams` (`SessionMisc.kt`); the desktop adds the
/// contract-legal optional members for E1.2 paging/search.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionListParams {
    /// Exact title match — the "title lookup" path (`SessionListRow
    /// .resolved_id` only fills when one was given).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Page size cap (integer on the wire). None = gateway default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<i64>,
    /// Include hidden sessions (background/agent internals); default false
    /// on the gateway side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_hidden: Option<bool>,
}

impl ContractParams for SessionListParams {
    fn all_fields_set() -> Self {
        Self {
            title: Some(String::new()),
            limit: Some(1),
            include_hidden: Some(false),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("title", false),
            ("limit", false),
            ("include_hidden", false),
        ]
    }
}

/// `session.history` / `session.status` params (mobile `SessionMisc.kt`
/// `SessionIdParams` shape, fixture mirrors it): only the required
/// session id. `session.status` IS profile-scoped on mobile
/// (`WsMethods.kt:197`, already in the WS-layer allowlist);
/// `session.history` is a mobile-unused name constant (`WsMethods.kt:9`) with
/// no allowlist entry — the WS layer must NOT inject a profile for it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionIdParams {
    pub session_id: String,
}

impl ContractParams for SessionIdParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true)]
    }
}

/// `process.list` params (fixture `ProcessListParams`): session_id required.
/// NOT profile-scoped — the process.\* methods carry `session_id` explicitly
/// and are absent from mobile's allowlist (`WsMethods.kt:181-228`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProcessListParams {
    pub session_id: String,
}

impl ContractParams for ProcessListParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true)]
    }
}

/// `process.kill` params (mobile `ProcessKillParams.kt` field-for-field).
/// NOT profile-scoped (see [`ProcessListParams`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProcessKillParams {
    pub session_id: String,
    /// The STABLE process id — the gateway's process-registry key, which is
    /// the `session_id` field of the owning `ProcessEntry` row (mobile
    /// `ProcessInfo.kt` doc: "Stable process id used by process.kill").
    pub process_id: String,
}

impl ContractParams for ProcessKillParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            process_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("process_id", true)]
    }
}

/// `process.stop` params: `session_id` OPTIONAL on the contract and omitted
/// by mobile (`ProcessStop.kt`: the object-params `{}` kills every
/// background process — the `/stop` path, `ChatViewModel.kt:5011-5029`).
/// NOT profile-scoped.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProcessStopParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

impl ContractParams for ProcessStopParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", false)]
    }
}

// ── Results (tolerant readers) ──────────────────────────────────────────────

/// `session.create` result (mobile `SessionPrompt.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCreateResult {
    /// Runtime session id — the id every subsequent RPC/event references.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Persisted (stored) session id — the restart-surviving identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_session_id: Option<String>,
}

/// `session.resume` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionResumeResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// `prompt.submit` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PromptSubmitResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// `session.interrupt` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionInterruptResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// `session.steer` / `session.redirect` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCorrectionResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// `session.events.since` result: the same event-envelope objects the gateway
/// pushes as notifications, plus replay telemetry (mobile `SessionEventsSince.kt`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionEventsSinceResult {
    /// Raw event objects (`{type, session_id, seq, payload}`) — pass through
    /// to the shared event parser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_seq: Option<i64>,
    /// True when the replay buffer could not cover the gap — the client must
    /// refetch history (mobile `ReplayTracker` → transcript resync).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Replay-epoch marker; an epoch change also forces a full resync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<String>,
}

/// One row of the `session.list` result (fixture `SessionListRow` — the
/// gateway's `_session_row_summary` projection, only `id` required). This is
/// the SMALLER WS projection, not the richer REST `SessionInfo`
/// (`SessionListResponse.kt`): fields the row carries there (pinned, hidden,
/// last_active, model …) are absent from the WS contract and must not be
/// invented here.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionListRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Only set on a title lookup that followed a compression lineage to
    /// its tip (fixture description).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Epoch start (number on the wire, gateway default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_count: Option<i64>,
    /// Live (still-running turn) message count when the gateway reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_message_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Wire key `_lineage_root_id`: original root id of a
    /// compression-projected row (mobile `SessionInfo` `_lineage_root_id`,
    /// typed field `lineageRootId` — Rust mirrors the typed name, not the
    /// wire underscore).
    #[serde(
        default,
        rename = "_lineage_root_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub lineage_root_id: Option<String>,
}

/// `session.list` result (fixture `SessionListResult`, required: `sessions`).
/// Reader stays optional/tolerant per the crate convention.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionListResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<Vec<SessionListRow>>,
}

/// `session.history` result (fixture `SessionHistoryResult`, required:
/// `count` + `messages`). Messages stay raw gateway `TranscriptMessage`
/// objects — the same rows the `session.resume` result carries — so the
/// chat side's `build_canonical_rows` consumes them unchanged (T8 shape,
/// `crates/hermes-app/src/chat.rs`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionHistoryResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<Vec<serde_json::Value>>,
}

/// `session.status` result (fixture `SessionStatusResult`, required:
/// `output` — the rendered /status text).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionStatusResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// One gateway background process (fixture `ProcessEntry` + mobile
/// `data/model/ProcessInfo.kt` field-for-field). Only `session_id` is
/// required upstream; everything else is Optional on the wire and unknown
/// extra keys are legal (`additionalProperties: true`) — tolerate them by
/// ignoring. `session_id` on the row is the STABLE PROCESS id — the value
/// that `process.kill.process_id` carries (mobile `ProcessInfo.sessionId`
/// doc), NOT the session's own id.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProcessEntry {
    /// Stable process id (a.k.a. the `process_id` for `process.kill`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// First 200 chars of the spawned command line (mobile `title` is
    /// derived from its first line, E1.3 presentation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Working directory the process was launched in (null detached).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// OS pid (null for detached / not-yet-spawned).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i64>,
    /// ISO-8601 local timestamp string from the backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// Backend-computed seconds since spawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uptime_seconds: Option<i64>,
    /// `"running"` or `"exited"` (backend default `"running"`; mobile
    /// `isRunning` treats anything ≠ `"exited"` as running).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Last 200 chars of buffered output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_preview: Option<String>,
    /// Last 4000 chars of buffered output (E1.3 expanded view).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tail: Option<String>,
    /// Present only when status == "exited".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    /// True when surfaced only because it shares the gateway session (not
    /// this task's process) — the "possibly-forgotten" cue (mobile
    /// `ProcessInfo.sessionScoped`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_scoped: Option<bool>,
}

/// `process.list` result — contract ugliness: NO required keys (the gateway
/// may omit `processes` entirely, mobile `parseProcessList` tolerates it).
/// Callers must treat None as an empty list, never an error (E1.3 rule).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProcessListResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processes: Option<Vec<ProcessEntry>>,
}

/// `process.kill` result (fixture `ProcessKillResult`, required: `status` —
/// enum `killed|already_exited|not_found|error`). Reader keeps the fields
/// the UI acts on; the `session_id`/`command`/`completion_reason`/
/// `termination_source` extras are deliberately not carried
/// (tolerant-reader rule, recorded in protocol-notes).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProcessKillResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Buffered output snapshot of the killed process (mobile shows it on
    /// request; the fixture's richer tail rides `output`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    /// Failure message riding the `"error"` status (fixture description).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `process.stop` result (fixture `ProcessStopResult`, required: `killed`;
/// mobile reads `killed ?: 0`, `ChatViewModel.kt:5014-5017`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProcessStopResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed: Option<i64>,
}

// ── Scheduling: `cron.manage` (E2.1) ────────────────────────────────────────

/// `cron.manage` action (fixture `CronAction`, default `"list"`) — the exact
/// enum of the gateway cron-tool verb.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CronAction {
    #[default]
    #[serde(rename = "list")]
    List,
    #[serde(rename = "add")]
    Add,
    #[serde(rename = "remove")]
    Remove,
    #[serde(rename = "pause")]
    Pause,
    #[serde(rename = "resume")]
    Resume,
}

impl CronAction {
    /// Every wire value in contract-declaration order (the drift test
    /// compares this against the fixture's `CronAction` enum).
    pub const WIRE_VALUES: &'static [&'static str] = &["list", "add", "remove", "pause", "resume"];
}

/// Contract `anyOf: bool | string` member (`cron.manage` `include_disabled` /
/// `continuity`): the backend accepts backend-coercible strings, typed Rust
/// sends the native bool; decoding tolerates both (E2.1 rule).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CronToggleValue {
    Bool(bool),
    Text(String),
}

/// Contract `anyOf: integer | string | null` member (`repeat` on
/// `cron.manage` params and on `CronJobRow`): native int out; decoding
/// tolerates int or string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CronIntOrString {
    Int(i64),
    Text(String),
}

/// `cron.manage` params (fixture `CronManageParams`): every member optional
/// with a fixture default, `additionalProperties: false` — `action` defaults
/// to "list" upstream when omitted. `profile` is a REAL contract member here
/// (a caller pinning a cron scope sends it explicitly); cron.manage is
/// ABSENT from mobile's profile allowlist (`data/ws/WsMethods.kt:181-228`), so
/// the WS layer must NOT auto-inject (pinned by
/// `tests/contract_drift.rs::scheduling_profile_scope_stays_explicit`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CronManageParams {
    /// None ⇒ the gateway default `"list"` (never serialized as a null key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<CronAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// bool-or-string contract; native bool out, both tolerated in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_disabled: Option<CronToggleValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// int-or-string contract; native int out, both tolerated in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<CronIntOrString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity: Option<CronToggleValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver: Option<String>,
    /// Explicit cron-store scope (see struct doc): optional on the contract,
    /// sent by callers — never injected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl ContractParams for CronManageParams {
    fn all_fields_set() -> Self {
        Self {
            action: Some(CronAction::List),
            name: Some(String::new()),
            include_disabled: Some(CronToggleValue::Bool(false)),
            schedule: Some(String::new()),
            prompt: Some(String::new()),
            repeat: Some(CronIntOrString::Int(0)),
            continuity: Some(CronToggleValue::Bool(false)),
            deliver: Some(String::new()),
            profile: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("action", false),
            ("name", false),
            ("include_disabled", false),
            ("schedule", false),
            ("prompt", false),
            ("repeat", false),
            ("continuity", false),
            ("deliver", false),
            ("profile", false),
        ]
    }
}

/// One WS `cron.manage` row (fixture `CronJobRow`: required `job_id` only,
/// `additionalProperties: true`) — NOT the richer REST `CronJob`
/// (`src/rest/cron.rs`, mobile `data/model/CronJob.kt`): the WS row spells
/// `job_id`, carries `last_fire_error` as a plain STRING, `repeat` as
/// int-or-string, and `monitor_state` as arbitrary JSON. Unknown extra keys
/// tolerated by ignoring (fixture `additionalProperties: true`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CronJobRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<CronIntOrString>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivery_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivery_unverified: Option<Vec<String>>,
    /// Plain string on the WS row (fixture `last_fire_error: string|null`);
    /// the REST `CronJob` carries the nested object instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fire_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_state: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_agent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_toolsets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_from: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach_to_session: Option<bool>,
}

/// `cron.manage` result (fixture `CronManageResult`): pass-through of the
/// gateway cron-tool JSON — `additionalProperties: true`, NO required fields.
/// Reader is strictly the fields the E2 cron screen reads; the remaining
/// pass-through keys (`job`, `job_id`, `message`, `guidance`, `removed_job`, …)
/// are deliberately untyped here (tolerant-reader rule, protocol-notes).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CronManageResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jobs: Option<Vec<CronJobRow>>,
    /// Non-null when the call was profile-scoped (the scope name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped: Option<String>,
}

// ── Plugins: `plugins.manage` (E3.3) ────────────────────────────────────────

/// `plugins.manage` action values the mobile surface ACTUALLY exercises over
/// the WS method, exactly: `list` + `settings`
/// (`data/ws/PluginManageRepository.kt`) and `remove`
/// (`data/ws/PluginRemovalRepository.kt:23` — the uninstall path; the REST
/// plugin surface has NO uninstall). The remaining fixture `PluginsAction`
/// values (`toggle`, `install`, `update`, `onboarding`) are mobile-REST-only
/// and stay UNTYPED here (drift test pins the subset relation, not equality —
/// contract grows are safe; upstream REMOVAL of one of these three breaks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PluginsAction {
    #[default]
    #[serde(rename = "list")]
    List,
    #[serde(rename = "settings")]
    Settings,
    #[serde(rename = "remove")]
    Remove,
}

impl PluginsAction {
    /// The three typed wire values (declaration order).
    pub const WIRE_VALUES: &'static [&'static str] = &["list", "settings", "remove"];
}

/// `plugins.manage` params (fixture `PluginsManageParams`,
/// `additionalProperties: false`, no required keys — `action` always
/// encoded by the client, never as a null key). Mobile contract class
/// `data/ws/contract/PluginsManageParams.kt` types `action: String`; the
/// desktop narrows it to [`PluginsAction`].
///
/// `profile` is EXCLUDED on purpose (`plugins.manage` IS in mobile's
/// `PROFILE_SCOPED_METHODS`, `WsMethods.kt:228` — "methods_tools.py:
/// @_scoped_rpc" — and in the desktop allowlist shipped with T3,
/// `src/ws/channel.rs`): the WS layer injects the active profile exactly
/// like `session.*`/`projects.*`; a struct field would let callers send it
/// twice (T3 rule, pinned by the drift test — the fixture's `profile` key
/// is subtracted, the E1.1 rule; NOT the cron rule).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginsManageParams {
    /// The verb; omitted members of the action family stay home (mobile:
    /// "every other field is omitted when null").
    pub action: PluginsAction,
    /// `toggle` target key on mobile's settings path — the canonical key
    /// (`AgentPluginRow.key`) for `settings` (falls back to `name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    /// Mobile `ref` member (keyword in Rust): wire key `ref` via the rename.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept_capabilities: Option<bool>,
    /// `settings` values `{setting_key: value}` — non-secret schema keys
    /// only; arbitrary JSON values (mobile `JsonObject`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<serde_json::Map<String, Value>>,
    /// Contract v0.22.7 (`inspected_sha`): the SHA a reviewed install must
    /// match. Not sent by mobile (mobile's install path is REST-only); typed
    /// so the fixture-exact params gate stays green.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inspected_sha: Option<String>,
    /// Contract v0.22.7 (`names`): multi-name remove/toggle. Not sent by
    /// mobile; typed for the same fixture-exact gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
}

impl ContractParams for PluginsManageParams {
    fn all_fields_set() -> Self {
        let mut values = serde_json::Map::new();
        values.insert("k".to_owned(), Value::Null);
        Self {
            action: PluginsAction::List,
            key: Some(String::new()),
            name: Some(String::new()),
            enable: Some(false),
            identifier: Some(String::new()),
            repo: Some(String::new()),
            catalog_name: Some(String::new()),
            force: Some(false),
            reference: Some(String::new()),
            accept_capabilities: Some(false),
            values: Some(values),
            inspected_sha: Some(String::new()),
            names: Some(vec![String::new()]),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("action", false),
            ("key", false),
            ("name", false),
            ("enable", false),
            ("identifier", false),
            ("repo", false),
            ("catalog_name", false),
            ("force", false),
            ("ref", false),
            ("accept_capabilities", false),
            ("values", false),
            ("inspected_sha", false),
            ("names", false),
        ]
    }
}

/// One `plugins.manage` row — the fixture `AgentPluginRow` (WS shape, NOT
/// the REST `PluginInfo` in `src/rest/plugins.rs`: `status` vs
/// `runtime_status`, `key` + settings schema vs dashboard manifest). All
/// fields tolerant (`name` required upstream but read as an Option like
/// every E1.1 row struct). `value`/`default` of the fields ride raw JSON.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AgentPluginRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_desktop_half: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub servers: Option<Vec<PluginServerRow>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_schema: Option<Vec<PluginSettingField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_available: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_sha: Option<String>,
}

/// One MCP-ish server row of an agent plugin (fixture `PluginServerRow`,
/// mobile `data/ws/PluginManager...` — `data/ws/PluginManageModels.kt`):
/// `name` + `state` + `sentence` are required upstream; tolerant reader
/// keeps Option.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginServerRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<PluginServerState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<String>,
}

/// Server-connection state of a plugin's backend server. Contract lock:
/// EXACTLY the fixture's nine values (fixture 1.3.2), which is a SUPERSET
/// of mobile's seven-valued enum (`hermes_not_connected` +
/// `unsupported_gpu` are newer — mobile cannot decode rows carrying either,
/// a recorded live mobile bug class; protocol-notes "E3.3").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginServerState {
    #[serde(rename = "connected")]
    Connected,
    #[serde(rename = "app_not_running")]
    AppNotRunning,
    #[serde(rename = "hermes_not_connected")]
    HermesNotConnected,
    #[serde(rename = "endpoint_unavailable")]
    EndpointUnavailable,
    #[serde(rename = "no_interactive_session")]
    NoInteractiveSession,
    #[serde(rename = "version_too_old")]
    VersionTooOld,
    #[serde(rename = "missing_app")]
    MissingApp,
    #[serde(rename = "unsupported_gpu")]
    UnsupportedGpu,
    #[serde(rename = "unknown")]
    Unknown,
}

impl PluginServerState {
    /// Every wire value in contract-declaration order (the drift test
    /// compares this against the fixture's `PluginServerState` enum).
    pub const WIRE_VALUES: &'static [&'static str] = &[
        "connected",
        "app_not_running",
        "hermes_not_connected",
        "endpoint_unavailable",
        "no_interactive_session",
        "version_too_old",
        "missing_app",
        "unsupported_gpu",
        "unknown",
    ];
}

/// One `config_schema` key of a plugin manifest (fixture
/// `PluginSettingField`, mobile `data/ws/PluginManageModels.kt`
/// field-for-field): `string|number|boolean|enum|secret|json` types;
/// `secret` fields carry NO value — `env` names the `.env` variable and
/// `has_value` whether it is set (SECRET settings route to the `api/env`
/// cluster, another E3 card; see protocol-notes).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PluginSettingField {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Kotlin property `type` (keyword in Rust) — wire key `type`
    /// (cron `CronBlueprintField.field_type` precedent).
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub field_type: Option<PluginSettingFieldType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_value: Option<bool>,
}

/// `PluginSettingField.type` values — EXACTLY the fixture enum (fixture ==
/// mobile here).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginSettingFieldType {
    #[serde(rename = "string")]
    String,
    #[serde(rename = "number")]
    Number,
    #[serde(rename = "boolean")]
    Boolean,
    #[serde(rename = "enum")]
    Enum,
    #[serde(rename = "secret")]
    Secret,
    #[serde(rename = "json")]
    Json,
}

impl PluginSettingFieldType {
    /// Every wire value (the drift test compares against the fixture).
    pub const WIRE_VALUES: &'static [&'static str] =
        &["string", "number", "boolean", "enum", "secret", "json"];
}

/// One plugin the unattended `update_all` sweep touched (mobile
/// `PluginUpdateAllRow`). `status == "needs_review"` means the update
/// widened a pin or failed the caution scan and waits for the plugin's own
/// update flow; nothing is accepted on the user's behalf.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginUpdateAllRow {
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub detail: String,
}

/// One installed plugin the sweep left alone, with the backend's reason
/// (mobile `PluginUpdateAllSkip`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginUpdateAllSkip {
    pub name: String,
    #[serde(default)]
    pub reason: String,
}

/// `plugins.manage {action: "update_all"}` result (mobile
/// `PluginUpdateAllResult`). Tolerant reader: every key defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PluginUpdateAllResult {
    #[serde(default)]
    pub results: Vec<PluginUpdateAllRow>,
    #[serde(default)]
    pub skipped: Vec<PluginUpdateAllSkip>,
    #[serde(default)]
    pub current: i64,
}

/// `plugins.manage {action: "auto_update"}` state (mobile
/// `PluginAutoUpdateState`): the profile's `plugins.auto_apply` switch and
/// the check cadence in hours (the backend default is 24).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAutoUpdateState {
    #[serde(default, rename = "auto_apply")]
    pub auto_apply: bool,
    #[serde(default = "default_check_hours")]
    pub check_hours: i64,
}

fn default_check_hours() -> i64 {
    24
}

impl Default for PluginAutoUpdateState {
    fn default() -> Self {
        Self {
            auto_apply: false,
            check_hours: default_check_hours(),
        }
    }
}

/// `plugins.manage` result (fixture `PluginsManageResult`,
/// `additionalProperties: false`, NO required keys — `{}` legal, the
/// tolerant pass-through the card mandates). Reader is exactly the fields
/// the mobile consumers read (`PluginManageRepository` list/settings +
/// `PluginRemovalRepository` remove): the fixture's remaining keys
/// (`user_count`, `bundled_count`, `restart_required`, `gateway_reloaded`,
/// `activation`, `warnings`, `missing_env`, `python_dependencies`,
/// `known_issues`, `after_install_path`, `enabled`, `plugin_name`,
/// `onboarding`) stay untyped here (tolerant-reader rule; extend only when
/// a plugins-engine card consumes them).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PluginsManageResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<Vec<AgentPluginRow>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchanged: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<AgentPluginRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<std::collections::HashMap<String, Vec<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_lines: Option<Vec<String>>,
    /// `remove` answered plus the removed plugin was the live
    /// memory.provider (fixture description).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleared_memory_provider: Option<bool>,
}

// ── Model options (E3.2) ─────────────────────────────────────────────────────

/// `model.options` params (fixture `ModelOptionsParams`): `additionalProperties:
/// false`, NO required keys — mobile `ModelOptionsParams` (`ConfigModel.kt:31-36`)
/// keeps every member `Boolean?`/`String?` so an EXPLICIT false still rides
/// while an unset flag is omitted; Rust `Option<bool>` + skip-none encodes
/// identically. `profile` is a wire-only injected member (mobile allowlist
/// `WsMethods.kt:187`, "model.options: @_profile_scoped") — deliberately NOT a
/// struct field (T3 rule; drift test subtracts it like the E1.1 session gates).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModelOptionsParams {
    /// Mobile never fills it (profile-configured inventory — issue #1164);
    /// carried typed for future session-scoped callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_unconfigured: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
}

impl ContractParams for ModelOptionsParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: Some(String::new()),
            explicit_only: Some(false),
            include_unconfigured: Some(false),
            refresh: Some(false),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("session_id", false),
            ("explicit_only", false),
            ("include_unconfigured", false),
            ("refresh", false),
        ]
    }
}

// ── Analytics + token usage (E4.1) ───────────────────────────────────────────

/// `insights.get` params (fixture `InsightsGetParams`, `additionalProperties:
/// false`, no required keys). `profile` is an EXPLICIT optional member: the
/// method is not in mobile's `PROFILE_SCOPED_METHODS` (no mobile consumer), so
/// the WS layer does not inject it — same rule as `cron.manage`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InsightsGetParams {
    /// Trailing window in days; None ⇒ gateway default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl ContractParams for InsightsGetParams {
    fn all_fields_set() -> Self {
        Self {
            days: Some(0),
            profile: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("days", false), ("profile", false)]
    }
}

/// `insights.get` result (fixture `InsightsGetResult`): `days`, `sessions`,
/// `messages` are ALL schema-required, so they are non-`Option` — a payload
/// missing one fails to decode rather than reading as a fabricated zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InsightsGetResult {
    pub days: i64,
    pub sessions: i64,
    pub messages: i64,
}

/// `session.usage` request params (fixture `SessionUsageParams`): `session_id`
/// required; `profile` an explicit optional member (not in mobile's
/// `PROFILE_SCOPED_METHODS`, so never WS-injected).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUsageParams {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl ContractParams for SessionUsageParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            profile: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("profile", false)]
    }
}

/// One cumulative usage snapshot — the `session.usage` RESULT (fixture
/// `SessionUsageResult`, `additionalProperties: true`, every member defaulted)
/// and the `usage` member of the push payload (fixture `Usage`). Every member
/// is `Option`: mobile merges incremental pushes (`UsageSnapshotResponse.kt`
/// `mergeWith`), so an omitted key must stay distinct from a real zero.
/// `credits_lines` is only on the result shape (fixture), tolerated as absent
/// on the push.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionUsageResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calls: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compressions: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_used: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_max: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_percent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_estimated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_pct: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_latency_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_tps: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_subagents: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dev_credits_spent_micros: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits_lines: Option<Vec<String>>,
    /// Contract v0.22.7, result-only (absent from the push `Usage` shape).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits_usage_window: Option<bool>,
    /// Contract v0.22.7: window plan allowance for the status bar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_gauge: Option<PlanGauge>,
}

/// Fixture `PlanGauge` (`gateway/session_usage.py::plan_gauge`): a window
/// plan's allowance. `id`/`label`/`used_bp` are required upstream; read as
/// `Option` like every other usage member (mobile merges partial frames).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlanGauge {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Used allowance in basis points (1/100 of a percent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_bp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_ms: Option<i64>,
}

/// `session.usage` push payload (fixture `SessionUsagePayload`). Upstream
/// relaxed `usage` to OPTIONAL (no `required` array; `additionalProperties:
/// false` at the top level, the deprecated flat counters are not modelled).
/// Mid-turn tick; `message.complete` carries the authoritative final usage.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionUsagePayload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<SessionUsageResult>,
}

// ── Approvals + clarify (card Q9; docs/protocol-notes.md § Approvals + clarify)

/// `approval.pending` params (mobile `ApprovalPendingParams`). Not in
/// `PROFILE_SCOPED_METHODS`, so no `profile` member.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApprovalPendingParams {
    pub session_id: String,
}

impl ContractParams for ApprovalPendingParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true)]
    }
}

/// `approval.pending` result (mobile `ApprovalPendingResult`): the unresolved
/// queue. Tolerant reader — an absent `approvals` reads as an empty queue.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ApprovalPendingResult {
    #[serde(default)]
    pub approvals: Vec<PendingApproval>,
}

/// One queue entry (contract `PendingApproval`; the key set is owned by the
/// approval tool, so every member is an optional reader).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PendingApproval {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern_keys: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_permanent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_session: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smart_denied: Option<bool>,
}

/// `approval.received` params (mobile `ApprovalReceivedParams`): the legacy
/// approval card is on screen, so the backend's timeout clock may start.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApprovalReceivedParams {
    pub session_id: String,
    pub request_id: String,
}

impl ContractParams for ApprovalReceivedParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            request_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("request_id", true)]
    }
}

/// `approval.received` result (contract `ApprovalReceivedResult`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApprovalReceivedResult {
    #[serde(default)]
    pub acknowledged: bool,
}

/// `approval.respond` params (mobile `ApprovalRespondParams`). `choice` is one
/// of the offered choices (`once | session | always | deny`); `all` resolves
/// every pending approval, `request_id` one specific entry; neither = oldest.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApprovalRespondParams {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl ContractParams for ApprovalRespondParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            choice: Some(String::new()),
            all: Some(false),
            request_id: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("session_id", true),
            ("choice", false),
            ("all", false),
            ("request_id", false),
        ]
    }
}

/// `approval.respond` result (contract `ApprovalRespondResult`): how many
/// pending approvals the call resolved. 0 means nothing was pending.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApprovalRespondResult {
    #[serde(default)]
    pub resolved: i64,
}

/// Server request `approval` params (contract `ApprovalRequestParams`,
/// `additionalProperties: true`). Tolerant reader: every member defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ApprovalRequestParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_permanent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_session: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smart_denied: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern_keys: Option<Vec<String>>,
}

/// Answer to the server request `approval` (contract `ApprovalResult`):
/// the JSON-RPC RESULT frame with the request's own id. Mobile always sends
/// `all: false` ([`ApprovalAnswer::choice`] does the same).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalAnswer {
    pub choice: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all: Option<bool>,
}

impl ApprovalAnswer {
    pub fn choice(choice: &str) -> Self {
        Self {
            choice: choice.to_owned(),
            all: Some(false),
        }
    }
}

/// One question of a `clarify` request (contract `ClarifyQuestion`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClarifyQuestion {
    pub qid: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<Vec<String>>,
    #[serde(default)]
    pub multi_select: bool,
}

/// Server request `clarify` params (contract `ClarifyRequestParams`).
/// `answers` rides only on a reconnect replay: locks the server already
/// accepted (a `null` value = skipped).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClarifyRequestParams {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub questions: Vec<ClarifyQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<std::collections::BTreeMap<String, Option<String>>>,
}

/// Answer to the server request `clarify`, as the JSON-RPC result body.
/// Mobile sends `{answer}` for a single question and `{answers: {qid: …}}`
/// for a batch (`ChatClarifyDelegate.kt` `respondToClarifyBatch`); the
/// contract's `ClarifyResult` names only `answers`, see protocol-notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClarifyAnswer {
    /// One question: the answer text.
    Single(String),
    /// Batch: qid → answer text (locked answers included by the caller).
    Batch(std::collections::BTreeMap<String, String>),
    /// Dismiss: the empty body (mobile `dismissClarify`).
    Dismiss,
}

impl ClarifyAnswer {
    /// The JSON-RPC result body for this answer.
    pub fn to_result(&self) -> serde_json::Value {
        match self {
            Self::Single(answer) => serde_json::json!({ "answer": answer }),
            Self::Batch(answers) => serde_json::json!({ "answers": answers }),
            Self::Dismiss => serde_json::json!({}),
        }
    }
}

// ── MCP runtime status (mobile #419) ─────────────────────────────────────────

/// `mcp.servers.status` params (fixture `ProfileParams`): no typed members.
/// The WS layer injects the active profile (`PROFILE_SCOPED_METHODS`), so no
/// `profile` key is declared here.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpServersStatusParams {}

impl ContractParams for McpServersStatusParams {
    fn all_fields_set() -> Self {
        Self {}
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[]
    }
}

/// One `mcp.servers.status` row (fixture `McpServerRuntimeRow`): the backend's
/// cached runtime view of one configured server. Tolerant reader: only the
/// fields the screen reads are typed; a missing key takes its default, and a
/// row without a name is skipped by the app.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpServerRuntimeRow {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub transport: Option<String>,
    #[serde(default)]
    pub tools: i64,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub disabled: bool,
    /// One of connected | disabled | connecting | failed | lazy | configured
    /// (fixture `McpRuntimeStatus`). Kept as text so an unknown future value
    /// degrades to "unknown" instead of failing the whole reply.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub plugin: Option<String>,
    /// The backend parked the server on a rejected OAuth credential. Older
    /// backends omit it, so a missing key reads as `false`.
    #[serde(default)]
    pub needs_auth: bool,
}

/// `mcp.servers.status` result (fixture `McpServersStatusResult`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpServersStatusResult {
    #[serde(default)]
    pub servers: Vec<McpServerRuntimeRow>,
    #[serde(default)]
    pub checked_at: Option<i64>,
}

#[cfg(test)]
mod approval_clarify_tests {
    use super::*;
    use crate::methods::{APPROVAL_PENDING, APPROVAL_RESPOND};
    use serde_json::json;

    #[test]
    fn approval_respond_omits_unset_optionals() {
        let params = ApprovalRespondParams {
            session_id: "s1".into(),
            choice: Some("once".into()),
            all: None,
            request_id: None,
        };
        let encoded = APPROVAL_RESPOND.encode_params(&params).unwrap();
        assert_eq!(encoded, json!({"session_id": "s1", "choice": "once"}));
    }

    #[test]
    fn approval_respond_request_id_targets_one_pending() {
        let params = ApprovalRespondParams {
            session_id: "s1".into(),
            choice: Some("always".into()),
            all: Some(false),
            request_id: Some("req-7".into()),
        };
        let encoded = APPROVAL_RESPOND.encode_params(&params).unwrap();
        assert_eq!(
            encoded,
            json!({"session_id": "s1", "choice": "always", "all": false, "request_id": "req-7"})
        );
    }

    #[test]
    fn approval_respond_result_reads_resolved_count() {
        let result: ApprovalRespondResult = APPROVAL_RESPOND
            .decode_result(json!({"resolved": 1}))
            .unwrap();
        assert_eq!(result.resolved, 1);
        let empty: ApprovalRespondResult = APPROVAL_RESPOND.decode_result(json!({})).unwrap();
        assert_eq!(empty.resolved, 0, "absent resolved reads as zero");
    }

    #[test]
    fn approval_pending_result_tolerates_partial_entries() {
        let raw = json!({"approvals": [
            {"request_id": "req-1", "command": "make clean", "choices": ["once", "deny"], "smart_denied": true},
            {"request_id": "req-2", "tool_name": "bash"}
        ]});
        let result: ApprovalPendingResult = APPROVAL_PENDING.decode_result(raw).unwrap();
        assert_eq!(result.approvals.len(), 2);
        assert_eq!(result.approvals[0].request_id.as_deref(), Some("req-1"));
        assert_eq!(result.approvals[0].smart_denied, Some(true));
        assert_eq!(result.approvals[1].choices, None);
        let none: ApprovalPendingResult = APPROVAL_PENDING.decode_result(json!({})).unwrap();
        assert!(none.approvals.is_empty());
    }

    #[test]
    fn approval_answer_serializes_the_contract_result() {
        let answer = ApprovalAnswer::choice("session");
        assert_eq!(
            serde_json::to_value(&answer).unwrap(),
            json!({"choice": "session", "all": false})
        );
    }

    #[test]
    fn approval_request_params_decode_the_server_request() {
        let raw = json!({
            "session_id": "s1",
            "request_id": "req-9",
            "command": "make install",
            "description": "install step",
            "choices": ["once", "deny"],
            "allow_permanent": false,
            "smart_denied": true,
            "tool_name": "terminal",
            "extra": "ignored"
        });
        let params: ApprovalRequestParams = serde_json::from_value(raw).unwrap();
        assert_eq!(params.request_id.as_deref(), Some("req-9"));
        assert_eq!(
            params.choices.as_deref(),
            Some(&["once".to_owned(), "deny".to_owned()][..])
        );
        assert_eq!(params.allow_permanent, Some(false));
        assert_eq!(params.smart_denied, Some(true));
        assert_eq!(params.allow_session, None);
    }

    #[test]
    fn clarify_request_decodes_questions_and_replay_locks() {
        let raw = json!({
            "session_id": "s1",
            "questions": [
                {"qid": "q0", "question": "Which branch?", "choices": ["main", "dev"]},
                {"qid": "q1", "question": "Why?", "multi_select": true}
            ],
            "answers": {"q0": "dev", "q1": null}
        });
        let params: ClarifyRequestParams = serde_json::from_value(raw).unwrap();
        assert_eq!(params.questions.len(), 2);
        assert_eq!(params.questions[0].choices.as_ref().map(Vec::len), Some(2));
        assert!(
            !params.questions[0].multi_select,
            "multi_select defaults to false"
        );
        assert!(params.questions[1].multi_select);
        let locks = params.answers.expect("replay carries locks");
        assert_eq!(locks.get("q0"), Some(&Some("dev".to_owned())));
        assert_eq!(
            locks.get("q1"),
            Some(&None),
            "a null lock is a skipped answer"
        );
    }

    #[test]
    fn clarify_answer_bodies_match_mobile_shapes() {
        assert_eq!(
            ClarifyAnswer::Single("dev".into()).to_result(),
            json!({"answer": "dev"})
        );
        let mut batch = std::collections::BTreeMap::new();
        batch.insert("q0".to_owned(), "dev".to_owned());
        batch.insert("q1".to_owned(), "yes".to_owned());
        assert_eq!(
            ClarifyAnswer::Batch(batch).to_result(),
            json!({"answers": {"q0": "dev", "q1": "yes"}})
        );
        assert_eq!(ClarifyAnswer::Dismiss.to_result(), json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire<T: Serialize>(v: &T) -> serde_json::Value {
        serde_json::to_value(v).expect("serialize")
    }

    #[test]
    fn session_create_omits_unset() {
        let v = wire(&SessionCreateParams {
            source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
            ..Default::default()
        });
        assert_eq!(v, json!({"source": "desktop"}));
    }

    #[test]
    fn resume_required_session_id() {
        let ok: SessionResumeParams =
            serde_json::from_value(json!({"session_id": "abc"})).expect("missing optionals ok");
        assert_eq!(ok.source, None);
        assert!(serde_json::from_value::<SessionResumeParams>(json!({})).is_err());
        let raw = serde_json::to_string(&SessionResumeParams {
            session_id: "abc".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(raw, r#"{"session_id":"abc"}"#);
    }

    #[test]
    fn prompt_submit_text_always_sent() {
        let p = PromptSubmitParams {
            session_id: "s".into(),
            text: "hi".into(),
            queued: None,
            clarify_batch: None,
        };
        assert_eq!(wire(&p), json!({"session_id": "s", "text": "hi"}));
        let blank_serializes = PromptSubmitParams {
            session_id: "s".into(),
            text: String::new(),
            queued: None,
            clarify_batch: None,
        };
        assert_eq!(
            wire(&blank_serializes),
            json!({"session_id": "s", "text": ""})
        );
        let queued_flag_only_when_true = PromptSubmitParams {
            session_id: "s".into(),
            text: "x".into(),
            queued: Some(true),
            clarify_batch: None,
        };
        assert_eq!(
            wire(&queued_flag_only_when_true),
            json!({"session_id": "s", "text": "x", "queued": true})
        );
        // Mobile parity: `queued.takeIf { it }` — an explicit false never goes out.
        let no_false_when_false = PromptSubmitParams {
            session_id: "s".into(),
            text: "x".into(),
            queued: Some(false),
            clarify_batch: None,
        };
        assert_eq!(
            wire(&no_false_when_false),
            json!({"session_id": "s", "text": "x"})
        );
    }

    #[test]
    fn events_since_roundtrip() {
        let p = SessionEventsSinceParams {
            session_id: "s".into(),
            last_seen: Some(41),
        };
        assert_eq!(wire(&p), json!({"session_id": "s", "last_seen": 41}));

        let r: SessionEventsSinceResult = serde_json::from_value(json!({
            "events": [{"type": "message.start"}, {"type": "message.token", "payload": {"text": "a"}}],
            "latest_seq": 42, "truncated": false, "epoch": "e1"
        }))
        .unwrap();
        assert_eq!(r.latest_seq, Some(42));
        assert_eq!(r.epoch.as_deref(), Some("e1"));
        assert_eq!(r.events.as_ref().map(Vec::len), Some(2));

        let bare: SessionEventsSinceResult = serde_json::from_value(json!({})).unwrap();
        assert_eq!(bare, SessionEventsSinceResult::default());
    }

    #[test]
    fn config_get_missing_key_fails() {
        assert!(serde_json::from_value::<ConfigGetParams>(json!({"k": "reasoning"})).is_err());
        let ok: ConfigGetParams = serde_json::from_value(json!({"key": "reasoning"})).unwrap();
        assert_eq!(ok.key, "reasoning");
    }

    #[test]
    fn config_set_value_required_rust_side() {
        let p = ConfigSetParams {
            key: "reasoning".into(),
            value: "high".into(),
            session_id: Some("s".into()),
            scope: Some("session".into()),
            confirm_expensive_model: None,
        };
        let v = wire(&p);
        assert_eq!(
            v,
            json!({"key":"reasoning","value":"high","session_id":"s","scope":"session"})
        );
        let back: ConfigSetParams = serde_json::from_value(v).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn cron_action_serializes_to_the_tracked_wire_values() {
        // The const powering the drift test must cover exactly the variants.
        for (value, expected) in [
            (CronAction::List, "list"),
            (CronAction::Add, "add"),
            (CronAction::Remove, "remove"),
            (CronAction::Pause, "pause"),
            (CronAction::Resume, "resume"),
        ] {
            assert_eq!(
                serde_json::to_value(value).unwrap(),
                json!(expected),
                "cron action rename drifted from CronAction::WIRE_VALUES"
            );
        }
        assert_eq!(CronAction::WIRE_VALUES.len(), 5);
    }

    #[test]
    fn cron_params_roundtrip_bool_or_string_members() {
        // Params: native-out / tolerant-in.
        let p: CronManageParams = serde_json::from_value(json!({
            "action": "add", "name": "n", "include_disabled": true,
            "schedule": "0 9 * * *", "prompt": "p",
            "repeat": "hourly", "continuity": "true",
            "deliver": "telegram", "profile": "work"
        }))
        .expect("coercible strings tolerated, native bools tolerated");
        assert_eq!(p.action, Some(CronAction::Add));
        assert_eq!(p.include_disabled, Some(CronToggleValue::Bool(true)));
        assert_eq!(p.repeat, Some(CronIntOrString::Text("hourly".into())));
        assert_eq!(p.continuity, Some(CronToggleValue::Text("true".into())));

        // Typed send stays native on the wire.
        let out = serde_json::to_value(CronManageParams {
            action: Some(CronAction::Remove),
            name: Some("n".into()),
            repeat: Some(CronIntOrString::Int(2)),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            out,
            json!({"action": "remove", "name": "n", "repeat": 2}),
            "no null keys for unset members"
        );

        // Empty params → {} decodes; default action = list (gateway side).
        assert_eq!(
            serde_json::from_value::<CronManageParams>(json!({})).unwrap(),
            CronManageParams::default()
        );
        assert_eq!(
            serde_json::to_value(CronManageParams::default()).unwrap(),
            json!({})
        );
    }

    #[test]
    fn cron_result_and_row_decode_tolerantly() {
        // Result: pass-through JSON, no required fields, unknown keys ignored.
        let r: CronManageResult = serde_json::from_value(json!({
            "success": true, "count": 1, "scoped": "work",
            "jobs": [{"job_id": "j1", "schedule": "0 9 * * *", "repeat": 3,
                      "enabled": true, "monitor_state": {"v": 1},
                      "last_fire_error": "gateway unreachable at 09:00",
                      "extra_unknown": ["tolerated"]}],
            "job_id": "j9", "guidance": {"deep": true}
        }))
        .unwrap();
        assert_eq!(r.success, Some(true));
        assert_eq!(r.count, Some(1));
        assert_eq!(r.scoped.as_deref(), Some("work"));
        let row = &r.jobs.as_ref().unwrap()[0];
        assert_eq!(row.job_id.as_deref(), Some("j1"));
        assert_eq!(row.repeat, Some(CronIntOrString::Int(3)));
        assert_eq!(
            row.last_fire_error.as_deref(),
            Some("gateway unreachable at 09:00"),
            "WS row carries the fire error as a plain string"
        );
        assert!(row.monitor_state.is_some());

        // Empty pass-through result decodes to default (tolerant).
        assert_eq!(
            serde_json::from_value::<CronManageResult>(json!({})).unwrap(),
            CronManageResult::default()
        );
        // The typed send shape of an all-fields sample: keys exactly as
        // declared (the drift test cross-checks against the fixture).
        let sample = serde_json::to_value(CronManageParams::all_fields_set()).unwrap();
        assert!(
            sample.get("profile").is_some(),
            "profile is a declared member"
        );
    }

    #[test]
    fn client_capabilities_shape() {
        assert_eq!(
            wire(&ClientCapabilitiesParams {
                server_requests: true
            }),
            json!({"server_requests": true})
        );
    }

    #[test]
    fn create_result_reads_both_ids() {
        let r: SessionCreateResult = serde_json::from_value(json!({
            "session_id": "runtime-1", "stored_session_id": "stored-1", "extra": true
        }))
        .unwrap();
        assert_eq!(r.session_id.as_deref(), Some("runtime-1"));
        assert_eq!(r.stored_session_id.as_deref(), Some("stored-1"));
    }

    // ── Ops RPC subset (E1.1) ───────────────────────────────────────────────

    #[test]
    fn session_list_params_omit_unset() {
        assert_eq!(wire(&SessionListParams::default()), json!({}));
        let p = SessionListParams {
            title: Some("nowcast".into()),
            limit: Some(25),
            include_hidden: Some(true),
        };
        assert_eq!(
            wire(&p),
            json!({"title": "nowcast", "limit": 25, "include_hidden": true})
        );
        // Mobile parity: the bare `data object SessionListParams` call
        // (`SessionMisc.kt` → ChatViewModel.loadSessions) serializes `{}`.
    }

    #[test]
    fn session_list_rows_are_the_ws_projection() {
        // Only `id` required upstream; every other field tolerated absent.
        let minimal: SessionListRow = serde_json::from_value(json!({"id": "s1"})).unwrap();
        assert_eq!(minimal.id.as_deref(), Some("s1"));
        assert_eq!(minimal.title, None);

        let full: SessionListRow = serde_json::from_value(json!({
            "id": "s1", "resolved_id": "s1-real", "title": "T", "preview": "P",
            "started_at": 1_760_000_000.0, "message_count": 12,
            "live_message_count": 3, "source": "desktop", "_lineage_root_id": "root-1"
        }))
        .unwrap();
        assert_eq!(full.resolved_id.as_deref(), Some("s1-real"));
        assert_eq!(full.message_count, Some(12));
        assert_eq!(full.lineage_root_id.as_deref(), Some("root-1"));
    }

    #[test]
    fn session_id_params_require_session_id() {
        assert!(serde_json::from_value::<SessionIdParams>(json!({})).is_err());
        let ok: SessionIdParams = serde_json::from_value(json!({"session_id": "s1"})).unwrap();
        assert_eq!(wire(&ok), json!({"session_id": "s1"}));
    }

    #[test]
    fn session_history_and_status_results_decode() {
        let h: SessionHistoryResult = serde_json::from_value(json!({
            "count": 2,
            "messages": [
                {"row_id": 1, "role": "user", "text": "hi"},
                {"row_id": 2, "role": "assistant", "text": "yo"}
            ]
        }))
        .unwrap();
        assert_eq!(h.count, Some(2));
        assert_eq!(h.messages.as_ref().map(Vec::len), Some(2));

        let s: SessionStatusResult = serde_json::from_value(json!({"output": "busy"})).unwrap();
        assert_eq!(s.output.as_deref(), Some("busy"));
        // Tolerant-reader parity: a bare result decodes empty, never errors.
        assert_eq!(
            serde_json::from_value::<SessionStatusResult>(json!({})).unwrap(),
            SessionStatusResult::default()
        );
    }

    #[test]
    fn process_params_round_trip() {
        assert_eq!(
            wire(&ProcessKillParams {
                session_id: "s1".into(),
                process_id: "p1".into(),
            }),
            json!({"session_id": "s1", "process_id": "p1"})
        );
        // `/stop` parity: omitted session_id (mobile sends the data object),
        // never a null key.
        assert_eq!(wire(&ProcessStopParams::default()), json!({}));
        let scoped = ProcessStopParams {
            session_id: Some("s1".into()),
        };
        assert_eq!(wire(&scoped), json!({"session_id": "s1"}));
        assert!(serde_json::from_value::<ProcessListParams>(json!({})).is_err());
    }

    #[test]
    fn process_entry_is_tolerantly_required_session_id_only() {
        // Only `session_id` is required; unknown extra keys (gateway rides
        // `additionalProperties: true`) must be ignored, not rejected.
        let e: ProcessEntry = serde_json::from_value(json!({
            "session_id": "p1",
            "command": "sleep 30\necho done",
            "cwd": "/tmp", "pid": 4321,
            "started_at": "2026-10-14T09:00:00", "uptime_seconds": 12,
            "status": "exited", "exit_code": 0,
            "output_preview": "…", "output_tail": "…",
            "session_scoped": true,
            "owner_task_id": "task-9",
            "watch_patterns": null,
        }))
        .unwrap();
        assert_eq!(e.session_id.as_deref(), Some("p1"));
        assert_eq!(e.status.as_deref(), Some("exited"));
        assert_eq!(e.pid, Some(4321));

        let bare: ProcessEntry = serde_json::from_value(json!({"session_id": "p2"})).unwrap();
        assert_eq!(bare.session_id.as_deref(), Some("p2"));
        assert_eq!(bare.status, None);
    }

    #[test]
    fn process_list_result_absent_processes_decode_empty() {
        // Contract ugliness: `ProcessListResult` has NO required fields —
        // `{}` decodes to None, which callers treat as an empty list.
        let empty: ProcessListResult = serde_json::from_value(json!({})).unwrap();
        assert_eq!(empty.processes, None);
        let one: ProcessListResult =
            serde_json::from_value(json!({"processes": [{"session_id": "p1"}]})).unwrap();
        assert_eq!(one.processes.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn process_kill_and_stop_results_decode() {
        let k: ProcessKillResult = serde_json::from_value(json!({
            "status": "killed", "command": "top", "exit_code": 143,
            "completion_reason": "sigterm", "output": "…", "error": null
        }))
        .unwrap();
        assert_eq!(k.status.as_deref(), Some("killed"));
        assert_eq!(k.exit_code, Some(143));

        let not_found: ProcessKillResult =
            serde_json::from_value(json!({"status": "not_found", "error": "no such process"}))
                .unwrap();
        assert_eq!(not_found.status.as_deref(), Some("not_found"));

        let stop: ProcessStopResult = serde_json::from_value(json!({"killed": 3})).unwrap();
        assert_eq!(stop.killed, Some(3));
        assert_eq!(
            serde_json::from_value::<ProcessStopResult>(json!({})).unwrap(),
            ProcessStopResult::default()
        );
        // Mobile `killed ?: 0` parity helper shape.
        assert_eq!(stop.killed.unwrap_or(0), 3);
        assert_eq!(ProcessStopResult::default().killed.unwrap_or(0), 0);
    }

    // ── Plugins: plugins.manage (E3.3) ──────────────────────────────────────

    #[test]
    fn plugins_action_serializes_to_the_typed_wire_values() {
        for (value, expected) in [
            (PluginsAction::List, "list"),
            (PluginsAction::Settings, "settings"),
            (PluginsAction::Remove, "remove"),
        ] {
            assert_eq!(
                serde_json::to_value(value).unwrap(),
                serde_json::json!(expected),
                "plugins action rename drifted from PluginsAction::WIRE_VALUES"
            );
        }
        assert_eq!(PluginsAction::WIRE_VALUES.len(), 3);

        // The typed subset DECODES the fixture's live values exactly.
        for wire in PluginsAction::WIRE_VALUES {
            let decoded: PluginsAction = serde_json::from_value(serde_json::json!(wire)).unwrap();
            assert_eq!(
                serde_json::to_value(decoded).unwrap(),
                serde_json::json!(wire)
            );
        }
    }

    #[test]
    fn plugins_manage_params_wire_shape() {
        // settings action (mobile saveSettings): key + values + NOTHING else;
        // NO `profile` key ever — the WS layer injects it (T3 rule).
        let mut values = serde_json::Map::new();
        values.insert("interval".into(), serde_json::json!(30));
        values.insert("mode".into(), serde_json::json!("fast"));
        let out = serde_json::to_value(PluginsManageParams {
            action: PluginsAction::Settings,
            key: Some("kanban".into()),
            values: Some(values),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            out,
            serde_json::json!({
                "action": "settings", "key": "kanban",
                "values": {"interval": 30, "mode": "fast"}
            }),
            "no profile key, no null keys for unset members"
        );
        assert!(out.get("profile").is_none());

        // remove action (mobile PluginRemovalRepository).
        let remove = serde_json::to_value(PluginsManageParams {
            action: PluginsAction::Remove,
            name: Some("achievements".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            remove,
            serde_json::json!({"action": "remove", "name": "achievements"})
        );

        // Bare list action.
        assert_eq!(
            serde_json::to_value(PluginsManageParams::default()).unwrap(),
            serde_json::json!({"action": "list"})
        );

        // Decode side: the full FIXTURE member set decodes (unknown keys
        // tolerated); a NON-typed action value (`install` — fixture-legal,
        // mobile-REST-only) FAILS the strict enum decode, exactly the
        // contract-lock rule for params (the drift test pins the subset).
        let full: PluginsManageParams = serde_json::from_value(serde_json::json!({
            "action": "settings", "profile": "work", "key": "k", "name": "n",
            "enable": true, "identifier": "i", "repo": "r", "catalog_name": "c",
            "force": true, "ref": "v1", "accept_capabilities": false,
            "values": {}, "unknown_key": "tolerated-params"
        }))
        .expect("all fixture members decode");
        assert_eq!(full.action, PluginsAction::Settings);
        assert_eq!(full.reference.as_deref(), Some("v1"));
        assert!(
            serde_json::from_value::<PluginsManageParams>(serde_json::json!({"action": "install"}))
                .is_err(),
            "untyped fixture actions must not silently decode to a default verb"
        );
    }

    #[test]
    fn plugin_update_all_and_auto_update_read_tolerantly() {
        // Full sweep reply: the mobile field names, snake_case on the wire.
        let sweep: PluginUpdateAllResult = serde_json::from_value(serde_json::json!({
            "results": [
                {"name": "a", "status": "updated", "detail": "1.1"},
                {"name": "b", "status": "needs_review"}
            ],
            "skipped": [{"name": "c", "reason": "pinned"}],
            "current": 4
        }))
        .unwrap();
        assert_eq!(sweep.results.len(), 2);
        assert_eq!(sweep.results[1].status, "needs_review");
        assert_eq!(sweep.results[1].detail, "", "detail defaults");
        assert_eq!(sweep.skipped[0].reason, "pinned");
        assert_eq!(sweep.current, 4);
        // `{}` is legal: every key defaults.
        let empty: PluginUpdateAllResult = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, PluginUpdateAllResult::default());
        // Auto-update: `auto_apply` is the wire key; `check_hours` defaults to 24.
        let state: PluginAutoUpdateState =
            serde_json::from_value(serde_json::json!({"auto_apply": true})).unwrap();
        assert!(state.auto_apply);
        assert_eq!(state.check_hours, 24);
        let explicit: PluginAutoUpdateState =
            serde_json::from_value(serde_json::json!({"auto_apply": false, "check_hours": 6}))
                .unwrap();
        assert_eq!(explicit.check_hours, 6);
    }

    #[test]
    fn plugins_manage_result_reads_the_mobile_consumers_fields() {
        let r: PluginsManageResult = serde_json::from_value(serde_json::json!({
            "plugins": [{
                "name": "kanban", "key": "kanban", "status": "enabled", "portable": true,
                "servers": [{"name": "kanban-mcp", "state": "hermes_not_connected",
                             "sentence": "waiting"}],
                "settings_schema": [
                    {"key": "interval", "type": "number", "label": "Interval",
                     "description": "", "required": false, "value": 30, "default": 60,
                     "choices": null, "env": null, "has_value": true},
                    {"key": "token", "type": "secret", "label": "Token",
                     "env": "KANBAN_TOKEN", "has_value": true}
                ],
                "unknown": "tolerated"
            }],
            "ok": false, "consent_required": true,
            "delta": {"tools": ["kanban.board"]}, "delta_lines": ["tools: +kanban.board"],
            "cleared_memory_provider": true, "sha": "abc", "written": ["settings"],
            "user_count": 3, "restart_required": false, "activation": {"v": 1}
        }))
        .unwrap();
        let row = &r.plugins.as_ref().unwrap()[0];
        assert_eq!(row.key.as_deref(), Some("kanban"));
        let server = &row.servers.as_ref().unwrap()[0];
        assert_eq!(
            server.state,
            Some(PluginServerState::HermesNotConnected),
            "fixture-era state decodes (mobile's 7-value enum cannot)"
        );
        let fields = row.settings_schema.as_ref().unwrap();
        assert_eq!(fields[0].field_type, Some(PluginSettingFieldType::Number));
        assert_eq!(fields[1].field_type, Some(PluginSettingFieldType::Secret));
        assert_eq!(fields[1].env.as_deref(), Some("KANBAN_TOKEN"));
        assert_eq!(r.consent_required, Some(true));
        assert_eq!(r.cleared_memory_provider, Some(true));

        // Empty pass-through result decodes to default (tolerant).
        assert_eq!(
            serde_json::from_value::<PluginsManageResult>(serde_json::json!({})).unwrap(),
            PluginsManageResult::default()
        );
        assert!(serde_json::to_value(PluginsManageParams::all_fields_set()).is_ok());
    }
}

#[cfg(test)]
mod clarify_lock_wire_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clarify_lock_params_omit_unset_answer_and_profile() {
        let lock = ClarifyLockParams {
            request_id: "srv-1".into(),
            question_id: "q1".into(),
            answer: None,
            profile: None,
        };
        assert_eq!(
            serde_json::to_value(&lock).unwrap(),
            json!({"request_id": "srv-1", "question_id": "q1"})
        );
        let result: ClarifyLockResult =
            serde_json::from_value(json!({"status": "ok", "remaining": ["q2"]})).unwrap();
        assert_eq!(result.status, "ok");
        assert_eq!(result.remaining, Some(vec!["q2".to_owned()]));
    }

    #[test]
    fn prompt_submit_clarify_batch_is_sent_only_when_true() {
        let plain = PromptSubmitParams {
            session_id: "s".into(),
            text: "hi".into(),
            queued: None,
            clarify_batch: None,
        };
        assert!(
            serde_json::to_value(&plain)
                .unwrap()
                .get("clarify_batch")
                .is_none()
        );
        let flagged = PromptSubmitParams {
            clarify_batch: Some(true),
            ..plain
        };
        assert_eq!(
            serde_json::to_value(&flagged).unwrap()["clarify_batch"],
            json!(true)
        );
    }
}
