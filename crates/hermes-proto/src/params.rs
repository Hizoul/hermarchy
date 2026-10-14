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
}

/// skip predicate for `prompt.submit.queued` (mobile parity above).
fn queue_hidden(queued: &Option<bool>) -> bool {
    !matches!(queued, Some(true))
}

impl ContractParams for PromptSubmitParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            text: String::new(),
            queued: Some(true),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("text", false), ("queued", false)]
    }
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
        };
        assert_eq!(wire(&p), json!({"session_id": "s", "text": "hi"}));
        let blank_serializes = PromptSubmitParams {
            session_id: "s".into(),
            text: String::new(),
            queued: None,
        };
        assert_eq!(
            wire(&blank_serializes),
            json!({"session_id": "s", "text": ""})
        );
        let queued_flag_only_when_true = PromptSubmitParams {
            session_id: "s".into(),
            text: "x".into(),
            queued: Some(true),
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
}
