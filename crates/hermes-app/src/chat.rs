//! Chat engine + transcript reducer (card T8) — Qt-free logic, ported from
//! the mobile chat stack (traces in docs/protocol-notes.md § Chat streaming
//! UI + persistence, which carries every decision referenced here).
//!
//! Split mirrors T7 (connect.rs / qobjects.rs): pure logic + the tokio engine
//! live here; the QML-facing bridge lives in [`crate::chat_bridge`]. The
//! engine owns one tokio runtime and drives the WS client (hermes-proto) +
//! both store handles (hermes-store chat.db + profiles); it streams
//! [`ChatSnapshot`]s over a std mpsc that the bridge pump drains on the GUI
//! thread.
//!
//! Everything is fed through ONE inbox channel (`while let Some(msg) =
//! inbox.recv()`), so the reducer runs strictly serially with no shared
//! locks: ops from the bridge, WS events/status from small forwarder tasks,
//! fixture events from the canned --chatsmoke gateway, and self-directed
//! ops (resync after a missed-event window). Pure logic is unit-testable
//! without sockets or stores.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::params::{ProcessEntry, SessionUsageResult};
use hermes_proto::ws::{ConnectionStatus, CredentialSource, WsConfig};
use hermes_store::{Message, Provenance, Role, SessionRecord, Store, ToolStatus};
use serde_json::{Value, json};

use crate::chat_prompts::{
    PendingPrompt, approval_prompt, clarify_prompt, clarify_questions_from_push,
};
use crate::chat_terminal;
use crate::usage::{UsageMeter, UsageSnapshot};

pub(crate) use crate::chat_rows::*;

/// Gateway turn-outcome sentinels that arrive as assistant text but are
/// notices, not prose (mobile `GatewayNotice.kt` #1433): the repetition-guard
/// banner and the `interrupt_text` / `close_interrupted_tool_sequence`
/// closes.
pub const REPETITION_LOOP_INTERRUPTED: &str =
    "[the reply degenerated into a repetition loop and was interrupted]";

pub fn is_interrupt_sentinel(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed == REPETITION_LOOP_INTERRUPTED {
        return true;
    }
    // "Operation interrupted." / "Operation interrupted: <reason>." /
    // "Operation interrupted during retry (…)." — mobile regex
    // ^Operation interrupted(?:\.|(?::| during) [^\n]*\.)$, hand-rolled.
    operation_interrupted_matches(trimmed)
}

fn operation_interrupted_matches(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("Operation interrupted") else {
        return false;
    };
    if rest == "." {
        return true;
    }
    if trimmed.contains('\n') || !trimmed.ends_with('.') {
        return false;
    }
    // ": <reason>." or " during <reason>." — non-empty, newline-free reason.
    let tail = rest
        .strip_prefix(':')
        .or_else(|| rest.strip_prefix(" during"));
    tail.map(str::trim_start)
        .is_some_and(|t| !t.trim_end_matches('.').is_empty())
}

/// Port of mobile `normalizedGatewayNotice`: an assistant row carrying an
/// interrupt sentinel becomes a SYSTEM notice row — the gateway persists the
/// interrupted turn's close as an assistant row that has no canonical
/// position, so as prose it would jump to the transcript tail on merges.
pub fn normalize_gateway_notice(role: Role, content: &str) -> Role {
    if role == Role::Assistant && is_interrupt_sentinel(content) {
        Role::System
    } else {
        role
    }
}

/// Issue-#842 strip: `message.complete` carries the FULL final text, which
/// often repeats the interim narration already sealed into orphan bubbles at
/// each tool.start. When the complete text begins with the concatenation of
/// that sealed narration, the prefix is removed so every line renders exactly
/// once (orphan bubble + remainder).
pub fn strip_sealed_orphan_prefix(text: &str, sealed_contents: &[String]) -> String {
    if sealed_contents.is_empty() {
        return text.to_owned();
    }
    let prefix = sealed_contents.join("");
    if prefix.is_empty() || !text.starts_with(&prefix) {
        return text.to_owned();
    }
    text[prefix.len()..].to_owned()
}

/// Local row id minter: `m-<hex>` (time nanos + counter; no uuid dep).
pub fn new_row_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("m-{nanos:x}{seq:x}")
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default()
}

// ── Gateway event subset (mobile EventParser port for the reducer) ──────────

/// Typed subset of gateway push events the T8 reducer consumes (mobile
/// `EventParser.kt` branches for the traced types; untraced types read as
/// None → ignored: the recorded MVP subset).
#[derive(Debug, Clone)]
pub enum GatewayEvent {
    MessageStart,
    Token {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ReasoningAvailable {
        text: Option<String>,
    },
    MessageComplete {
        text: String,
        reasoning: Option<String>,
        completion_id: Option<String>,
        usage: Option<Value>,
    },
    MessageDone,
    ToolStart {
        name: Option<String>,
        tool_id: Option<String>,
        payload: Value,
    },
    ToolComplete {
        name: Option<String>,
        tool_id: Option<String>,
        payload: Value,
    },
    /// Live tool output preview (`tool.progress`; transient, never persisted).
    ToolProgress {
        tool_id: Option<String>,
        preview: Option<String>,
    },
    StatusUpdate {
        kind: Option<String>,
        text: Option<String>,
    },
    GatewayError {
        message: Option<String>,
    },
    SessionTitle {
        stored_id: String,
        title: String,
    },
    /// Gateway→client request (approval/clarify/…) — not answerable in the
    /// MVP UI, so it becomes a once-per-id transcript pointer.
    ServerRequestNotice {
        id: String,
        method: String,
    },
    /// A scheduled/background job finished on the gateway (mobile
    /// `WsEvent.BackgroundComplete`, #527). No transcript row on desktop:
    /// the engine reacts with a processes-panel re-list (E1.3 event-driven
    /// trigger, protocol-notes).
    BackgroundComplete,
    /// `session.usage` push (E4.6): a mid-turn cumulative tick. Merged into
    /// the meter snapshot; never a transcript row.
    SessionUsage {
        usage: Box<SessionUsageResult>,
    },
    /// A gateway prompt is waiting for the user (card Q9): the legacy
    /// `approval.request` / `clarify.request` push, a same-id server request,
    /// or a reconnect replay. The reducer dedupes it (see
    /// [`EngineState::upsert_prompt`]).
    PromptRequested {
        prompt: Box<PendingPrompt>,
    },
    /// The gateway withdrew a pending server request (`request.cancel`).
    RequestCancelled {
        server_request_id: String,
    },
    /// `clarify.expire`: the wait for a clarify ended on the gateway.
    ClarifyExpired {
        request_id: Option<String>,
    },
    /// `clarify.settled` (canonical owner): the prompt is gone for good, so
    /// the card closes and its id is never re-shown (mobile
    /// `ClarifyExpire(settled = true)`).
    ClarifySettled {
        request_id: Option<String>,
    },
    /// `approval.cancelled` (x-notifications): the gateway dropped these
    /// approval requests (`request_ids`). Card Q10: mobile does not parse it;
    /// desktop follows the contract so a cancelled card leaves the transcript.
    ApprovalCancelled {
        request_ids: Vec<String>,
    },
}

/// A (replayed or live) event with its seq — the watermark input of
/// [`EngineState::reduce`].
#[derive(Debug, Clone)]
pub struct TimedEvent {
    pub seq: Option<i64>,
    pub event: GatewayEvent,
}

pub(crate) fn payload_str(payload: Option<&Value>, key: &str) -> Option<String> {
    payload
        .and_then(|p| p.get(key))
        .and_then(Value::as_str)
        .map(|s| s.to_owned())
        .filter(|s| !s.trim().is_empty())
}

/// Parse one push envelope into the reducer subset (mobile EventParser
/// semantics; `message.delta` behaves like `message.token`).
pub fn parse_gateway_event(envelope: &EventEnvelope) -> Option<GatewayEvent> {
    let event_type = envelope.event_type.as_deref()?;
    let payload = envelope.payload.as_ref();
    match event_type {
        "message.start" => Some(GatewayEvent::MessageStart),
        "message.token" | "message.delta" => Some(GatewayEvent::Token {
            text: payload_str(payload, "text").unwrap_or_default(),
        }),
        "reasoning.delta" | "thinking.delta" => Some(GatewayEvent::ReasoningDelta {
            text: payload_str(payload, "text").unwrap_or_default(),
        }),
        "reasoning.available" => Some(GatewayEvent::ReasoningAvailable {
            text: payload_str(payload, "text"),
        }),
        "message.complete" => Some(GatewayEvent::MessageComplete {
            text: payload
                .and_then(|p| p.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            reasoning: payload_str(payload, "reasoning"),
            completion_id: payload_str(payload, "completion_id"),
            usage: payload.and_then(|p| p.get("usage")).cloned(),
        }),
        "message.done" => Some(GatewayEvent::MessageDone),
        "tool.start" => Some(GatewayEvent::ToolStart {
            name: payload_str(payload, "name"),
            tool_id: payload_str(payload, "tool_id"),
            payload: payload.cloned().unwrap_or_else(|| json!({})),
        }),
        "tool.complete" => Some(GatewayEvent::ToolComplete {
            name: payload_str(payload, "name"),
            tool_id: payload_str(payload, "tool_id"),
            payload: payload.cloned().unwrap_or_else(|| json!({})),
        }),
        "tool.progress" => Some(GatewayEvent::ToolProgress {
            tool_id: payload_str(payload, "tool_id"),
            preview: payload_str(payload, "preview"),
        }),
        "status.update" => Some(GatewayEvent::StatusUpdate {
            kind: payload_str(payload, "kind").or_else(|| payload_str(payload, "status")),
            text: payload_str(payload, "text"),
        }),
        "error" => Some(GatewayEvent::GatewayError {
            message: payload_str(payload, "message").or_else(|| payload_str(payload, "error")),
        }),
        "session.title" => Some(GatewayEvent::SessionTitle {
            stored_id: payload_str(payload, "session_id")
                .or_else(|| payload_str(payload, "stored_session_id"))?,
            title: payload_str(payload, "title")?,
        }),
        "background.complete" => Some(GatewayEvent::BackgroundComplete),
        // Nested `{usage:{…}}` (fixture push shape) or a direct snapshot —
        // mobile `parseUsageSnapshot` accepts both. A payload that does not
        // decode is ignored (the meter keeps its last values).
        "session.usage" => {
            let raw = payload.and_then(|p| p.get("usage")).or(payload)?.clone();
            serde_json::from_value::<SessionUsageResult>(raw)
                .ok()
                .map(|usage| GatewayEvent::SessionUsage {
                    usage: Box::new(usage),
                })
        }
        "approval.request" => Some(GatewayEvent::PromptRequested {
            prompt: Box::new(approval_prompt(None, payload?)?),
        }),
        "clarify.request" => {
            let payload = payload?;
            // Canonical owner prompts name themselves `prompt_id` and carry
            // the `execution_generation` fence (mobile EventParser #1779).
            let request_id = payload_str(Some(payload), "clarify_id")
                .or_else(|| payload_str(Some(payload), "request_id"))
                .or_else(|| payload_str(Some(payload), "prompt_id"));
            let generation = payload.get("execution_generation").and_then(Value::as_i64);
            let questions = clarify_questions_from_push(payload);
            match clarify_prompt(None, request_id.clone(), &questions, None) {
                Some(mut prompt) => {
                    if let crate::chat_prompts::PromptKind::Clarify(clarify) = &mut prompt.kind {
                        clarify.execution_generation = generation;
                    }
                    Some(GatewayEvent::PromptRequested {
                        prompt: Box::new(prompt),
                    })
                }
                // No questions at all: nothing to answer; the once-per-id
                // notice keeps the wait visible.
                None => Some(GatewayEvent::ServerRequestNotice {
                    id: request_id.unwrap_or_else(|| "clarify".to_owned()),
                    method: "clarify".to_owned(),
                }),
            }
        }
        "clarify.expire" => Some(GatewayEvent::ClarifyExpired {
            request_id: payload_str(payload, "request_id")
                .or_else(|| payload_str(payload, "clarify_id"))
                .or_else(|| payload_str(payload, "prompt_id")),
        }),
        "clarify.settled" => Some(GatewayEvent::ClarifySettled {
            request_id: payload_str(payload, "prompt_id")
                .or_else(|| payload_str(payload, "clarify_id"))
                .or_else(|| payload_str(payload, "request_id")),
        }),
        "approval.cancelled" => Some(GatewayEvent::ApprovalCancelled {
            request_ids: payload
                .and_then(|p| p.get("request_ids"))
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_str().filter(|s| !s.is_empty()).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default(),
        }),
        "request.cancel" => Some(GatewayEvent::RequestCancelled {
            server_request_id: payload_str(payload, "id")?,
        }),
        _ => None,
    }
}

// ── Bridge snapshot types ───────────────────────────────────────────────────

/// One entry of the local session registry as the picker renders it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEntry {
    pub session_id: String,
    pub title: String,
    /// Last update of the session (epoch ms) — the switcher's relative time.
    pub updated_at: i64,
}

// ── Processes panel (E1.3) ──────────────────────────────────────────────────

/// One background-process row of the chat-attached processes panel: the
/// PRE-COMPUTED display strings (QML is dumb). Derivations mirror mobile
/// `ProcessInfo` + `ProcessInspectionCard.subtitle` parity (mobile paths
/// cited in the protocol-notes E1.3 section); `tail` is the expanded
/// `output_tail` view.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessView {
    /// Stable process id — the value `process.kill.process_id` carries
    /// (mobile ProcessInfo doc; NOT the owning session).
    pub process_id: String,
    pub title: String,
    /// Normalized `running` | `exited` (mobile isRunning reads anything
    /// that is not "exited" as running; an absent status runs).
    pub status: String,
    /// `"pid <n> · <uptime> · <cwd>"` (+ `" · exit <code>"` on exited rows)
    /// — only the parts the gateway reported.
    pub detail: String,
    /// Buffered `output_tail` (empty when none) — the expanded row view.
    pub tail: String,
    /// `session_scoped` — the "possibly-forgotten" cue.
    pub scoped: bool,
}

/// Build the panel rows from decoded `process.list` entries. Absent fields
/// collapse per mobile parity: only the parts the gateway reported render.
pub fn process_views(entries: &[ProcessEntry]) -> Vec<ProcessView> {
    entries.iter().map(process_view).collect()
}

fn process_view(entry: &ProcessEntry) -> ProcessView {
    let command = entry.command.as_deref().unwrap_or("");
    let first_line = command.lines().next().unwrap_or("").trim();
    let title = if first_line.is_empty() {
        "background process"
    } else {
        first_line
    };
    let exited = entry.status.as_deref() == Some("exited");
    let status = if exited { "exited" } else { "running" };
    let mut parts: Vec<String> = Vec::new();
    if let Some(pid) = entry.pid {
        parts.push(format!("pid {pid}"));
    }
    if let Some(seconds) = entry.uptime_seconds {
        parts.push(format_process_uptime(seconds));
    }
    if let Some(cwd) = entry.cwd.as_deref()
        && !cwd.is_empty()
    {
        parts.push(cwd.to_owned());
    }
    if exited && let Some(code) = entry.exit_code {
        parts.push(format!("exit {code}"));
    }
    ProcessView {
        process_id: entry.session_id.clone().unwrap_or_default(),
        title: title.to_owned(),
        status: status.to_owned(),
        detail: parts.join(" · "),
        tail: entry.output_tail.clone().unwrap_or_default(),
        scoped: entry.session_scoped.unwrap_or(false),
    }
}

/// Count the running rows of a panel snapshot (the Stop-all enablement).
pub fn running_process_count(processes: &[ProcessView]) -> usize {
    processes.iter().filter(|p| p.status == "running").count()
}

/// Mobile `formatProcessUptime` parity: `Ns` under a minute, `Nm Ms` under
/// an hour, `Nh Mm` past that.
pub(crate) fn format_process_uptime(seconds: i64) -> String {
    let minutes = seconds / 60;
    match minutes {
        m if m <= 0 => format!("{seconds}s"),
        m if m < 60 => format!("{m}m {}s", seconds % 60),
        m => format!("{}h {}m", m / 60, m % 60),
    }
}

/// The `/stop` outcome copy (mobile `stopSessionAndProcesses`, verbatim).
pub fn stop_notice_text(killed: i64) -> String {
    match killed {
        0 => "No background processes to stop.".to_owned(),
        1 => "Stopped 1 background process.".to_owned(),
        n => format!("Stopped {n} background processes."),
    }
}

/// Everything the Chat bridge renders, in one type. The engine emits this
/// after every processed message (at most one per pump window).
#[derive(Debug, Clone)]
pub struct ChatSnapshot {
    pub rows: Vec<RowView>,
    /// A session is bound (created/resumed) in this run.
    pub active: bool,
    pub stored_id: String,
    pub title: String,
    /// Gateway state: disconnected/connecting/connected/reconnecting/auth_expired.
    pub gateway_label: &'static str,
    /// The composer may submit (profile active + gateway usable).
    pub can_submit: bool,
    /// The agent is streaming or a delivery is outstanding.
    pub turning: bool,
    /// Transient live status (compaction); cleared by ready/turn-end events.
    pub status_label: String,
    /// The turn indicator's label (see [`thinking_label`]); "" when idle.
    pub thinking_label: String,
    pub error: String,
    /// True when the last failure was a stale credential (T4 typed message;
    /// the connect screen owns re-auth).
    pub error_auth_stale: bool,
    /// True when the error is the another-window refusal: the error surface
    /// offers a new conversation.
    pub error_offers_new_chat: bool,
    pub sessions: Vec<SessionEntry>,
    // ── processes panel (E1.3) — the panel's OWN data, pre-rendered ──
    pub processes: Vec<ProcessView>,
    /// `processes` rows still `running` (Stop-all enablement).
    pub proc_running_count: usize,
    /// Pending approvals / clarify questions (card Q9), in arrival order.
    pub prompts: Vec<PendingPrompt>,
    // ── token meter (E4.6): the header strip's OWN pre-formatted rows ──
    pub usage: UsageMeter,
    /// A finished chat export, set on exactly one snapshot (the flush that
    /// follows the result). The bridge drains every snapshot, so it never
    /// misses it even when a newer snapshot coalesces over it.
    pub export: Option<crate::chat_export::ExportFile>,
    /// The session's model label (mobile `currentSessionModel`): the
    /// composer toolbar shows it. None until live usage or a `/model reset`
    /// echo names a model.
    pub session_model: Option<String>,
    /// The model the header and picker show: the session's label, else the
    /// pending pick (an empty chat), else the configured default
    /// (`model_is_default`). Empty when none is known (the placeholder).
    pub model_label: String,
    pub model_is_default: bool,
    /// The switch generation the transcript rows belong to (see
    /// `ChatEngine::switch_gen`). The bridge shows rows only when this is the
    /// newest switch and `loading` is false.
    pub rows_gen: u64,
    /// A session switch is loading its history: the rows are not ready yet.
    pub loading: bool,
    /// Q23: the reasoning pill's state and the offered levels (see
    /// `chat_model::ReasoningView`).
    pub reasoning: crate::chat_model::ReasoningView,
    /// Q23: a request to open a picker (`"model#3"` or `"reasoning#4"`). A new
    /// value per request, so the screen opens the picker once per request.
    /// Empty until the first request.
    pub picker_request: String,
}

impl ChatSnapshot {
    // Built by the engine task; see EngineTask::snapshot.
}

// ── Engine ops (bridge → engine) ────────────────────────────────────────────

#[derive(Debug)]
pub enum ChatOp {
    /// Attach to a saved connection profile (secrets come from the profile
    /// store — never through QML).
    Activate {
        profile_id: String,
    },
    /// Composer send (pre-validated by the bridge on the GUI thread).
    /// `steer` = the turn is already streaming → `session.steer`.
    Send {
        text: String,
        steer: bool,
    },
    /// Composer Queue key (card t_aaa23a8e): `text` waits in the bound
    /// session's FIFO while a turn runs and is sent when that turn ends.
    /// Idle, slash lines and blank text take the Send path at once.
    Queue {
        text: String,
    },
    Interrupt,
    NewSession,
    /// Session switch / restore (stored id). `generation` is the switch generation
    /// the request was made under; a superseded request is dropped.
    ResumeSession {
        session_id: String,
        generation: u64,
    },
    /// (Re)load the registry from the store.
    ReloadSessions,
    /// --chatsmoke: canned gateway, in-memory only.
    StartFixture,
    // ── processes panel (E1.3) ──
    /// Refresh the ACTIVE session's background processes (`process.list`);
    /// the session derives engine-side from the live binding (mobile
    /// `refresh(runtimeSessionId())` parity — the bridge carries no session
    /// state).
    RefreshProcesses,
    /// Kill ONE background process (`process.kill {session_id, process_id}`
    /// — the session id derives engine-side as above; `process_id` is the
    /// row's stable id).
    KillProcess {
        process_id: String,
    },
    /// `/stop` parity (mobile `stopSessionAndProcesses`): interrupt the live
    /// turn through the composer-Stop path AND kill every background
    /// process with the global `process.stop {}` (session_id omitted).
    StopAllProcesses,
    /// Result of a `session.usage` request (E4.6), posted back by the spawned
    /// fetch task. `usage` is None on any failure (RPC error, timeout,
    /// decode). `runtime_id` is the binding the request was made for: a
    /// result for a binding that has since changed is dropped.
    UsageFetched {
        runtime_id: String,
        usage: Option<Box<SessionUsageResult>>,
    },
    /// Chat menu "Export": export the stored session (mobile
    /// `chat_menu_export_chat`). The result comes back as `ExportFetched`.
    ExportSession,
    /// A `session.export` result (or its failure text), posted by the
    /// request task. Success is saved by the bridge after a file dialog.
    ExportFetched {
        result: Result<crate::chat_export::ExportFile, String>,
    },
    /// Answer a pending approval by choice (card Q9). The choice must be one
    /// the prompt offers; otherwise the prompt is left alone.
    AnswerApproval {
        prompt_id: String,
        choice: String,
    },
    /// Answer a pending clarify question with free text or one of its choices.
    AnswerClarify {
        prompt_id: String,
        text: String,
    },
    /// Batch clarify (card Q10b): pick or unpick one choice of one question.
    ClarifyToggle {
        prompt_id: String,
        qid: String,
        choice: String,
    },
    /// Batch clarify (card Q10b): replace one question's typed draft.
    ClarifyText {
        prompt_id: String,
        qid: String,
        text: String,
    },
    /// Batch clarify (card Q10b): submit every answer as one reply.
    ClarifySubmit {
        prompt_id: String,
    },
    /// Clarify dismiss (card Q10b): reply with the empty answer.
    ClarifyDismiss {
        prompt_id: String,
    },
    /// A canonical batch ended on the gateway (`clarify.lock` status
    /// `expired`): the card closes for good and `notice` is shown.
    ClarifyClosed {
        prompt_id: String,
        notice: String,
    },
    /// Result of a legacy (no server request id) prompt reply, posted back by
    /// the spawned RPC task. `error` = None means the gateway accepted it.
    PromptSettled {
        prompt_id: String,
        /// The transcript record to leave once the gateway accepted the reply.
        record: String,
        error: Option<String>,
    },
    /// --chatsmoke / tests: emit one canned approval and one canned clarify
    /// through the reducer (fixture mode only).
    FixturePrompts,
    /// Tests/chatsmoke only: a connection status change through the fixture
    /// channel (card t_67bb7850). Dropped outside fixture mode.
    FixtureStatus(ConnectionStatus),
    /// --screenshot only: put the chat in the auth-expired state (the same
    /// AUTH_STALE banner a stale token produces), fixture mode only.
    FixtureAuthStale,
    /// Q23: switch the session model. `spec` is the `config.set` value (the
    /// picker builds `model --provider P --session`; a typed `/model` passes
    /// its own text). `label` is the `provider/model` label to show on success,
    /// None for a typed value (live usage names the model then).
    SetSessionModel {
        spec: String,
        label: Option<String>,
        notify: bool,
    },
    /// The `config.set` for a model switch answered (runtime-checked).
    SessionModelSet {
        runtime_id: String,
        label: Option<String>,
        notify: bool,
        result: Result<Value, String>,
    },
    /// Q23: write the reasoning level (or a display value, as typed).
    /// `scope` is `session` or `global`; `enforce` applies the capability
    /// checks (mobile: skipped for global writes); `notify` posts the result
    /// as a system notice (typed slash commands do, the pickers do not).
    SetReasoning {
        value: String,
        scope: String,
        enforce: bool,
        notify: bool,
    },
    /// The `config.set` for a reasoning write answered (runtime-checked).
    ReasoningSet {
        runtime_id: String,
        value: String,
        notify: bool,
        result: Result<Value, String>,
    },
    /// The `config.get` for the reasoning level answered.
    ReasoningRead {
        runtime_id: String,
        notify: bool,
        result: Result<Value, String>,
    },
    /// Q23: fetch the model catalog (`model.options`) for the picker and the
    /// reasoning rule. The fetch lands as `ModelsLoaded`.
    RefreshModels,
    /// The model catalog was updated by a fetch (marks the snapshot dirty).
    ModelsLoaded,
}

// ── Reducer state ───────────────────────────────────────────────────────────

/// Store writes the reducer wants, in application order. `Persist` is boxed
/// (Message is ~300 bytes — the write pipeline moves the enum around).
#[derive(Debug)]
pub enum WriteAction {
    Persist(Box<Message>),
    UpsertSession(SessionRecord),
    /// Move an unconfirmed row to its session key (late session binding).
    Rekey {
        id: String,
        to_session: String,
    },
}

/// A sealed interim bubble: id + the PLAIN streamed text (the #842 strip
/// input; the view text is rendered HTML).
#[derive(Debug, Clone, PartialEq)]
pub struct SealedOrphan {
    pub id: String,
    pub plain: String,
}

/// The open streaming row: view id + the PLAIN accumulated text persisted on
/// seal (mobile streamingMessage semantics).
#[derive(Debug, Clone, PartialEq)]
pub struct StreamingRow {
    pub id: String,
    pub plain: String,
}

/// Mobile `applyUsageSnapshot` "unchanged" test: the same label ignoring
/// case, or the bare model under the current `provider/` prefix.
pub fn model_label_unchanged(current: &str, reported: &str) -> bool {
    if reported.eq_ignore_ascii_case(current) {
        return true;
    }
    current
        .split_once('/')
        .is_some_and(|(_, bare)| reported.eq_ignore_ascii_case(bare))
}

/// A model pick waiting for its session: the `config.set` value (the
/// `model_set_value` line) and the label the header shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingModel {
    pub spec: String,
    pub label: String,
}

/// Reducer-owned state: session binding + transcript mirror + turn state.
#[derive(Debug, Default)]
pub struct EngineState {
    pub stored_id: String,
    pub runtime_id: String,
    pub runtime_stale: bool,
    pub title: String,
    /// Store-mirror rows in view order (resets load store-ordered rows).
    pub rows: Vec<RowView>,
    /// The OPEN streaming row while a turn streams (mobile streamingMessage).
    pub streaming: Option<StreamingRow>,
    /// Shared reasoning buffer of the current turn (mobile streamingState
    /// reasoningText; survives across tool calls; cleared by
    /// message.start/complete).
    pub reasoning: String,
    /// Sealed interim bubbles this turn (#842 strip input).
    pub sealed_orphans: Vec<SealedOrphan>,
    /// Notice dedupe keys within the current turn + per-id server-request
    /// keys.
    pub noticed_once: Vec<String>,
    pub status_label: String,
    pub error: String,
    pub error_auth_stale: bool,
    /// Process-lifetime seq watermark per STORED session id (replay input).
    pub seen_seqs: HashMap<String, i64>,
    pub epoch: Option<String>,
    /// E4.6 meter: the merged cumulative snapshot for the bound session
    /// (None until the first successful `session.usage`).
    pub usage: Option<UsageSnapshot>,
    /// E4.6: the last `session.usage` request failed and no push has landed
    /// since. Meter-local only — never the transcript error surface.
    pub usage_unavailable: bool,
    /// The session's model label (mobile `currentSessionModel`): follows the
    /// model that live `session.usage` reports, and the echo of a
    /// `/model reset`. None until one of them reports a model.
    pub session_model: Option<String>,
    /// QoL: a model picked in an empty chat, applied (`config.set`) when the
    /// first send binds the session. Cleared on /new, on a session switch and
    /// on a successful apply.
    pub pending_model: Option<PendingModel>,
    /// Q23: the session's reasoning level as the gateway reports it, and the
    /// write in flight (`config.set` key `reasoning`).
    pub reasoning_level: Option<String>,
    pub reasoning_pending: Option<String>,
    /// Pending approvals / clarify questions, in arrival order (card Q9).
    pub prompts: Vec<PendingPrompt>,
    /// Gateway request ids closed for good (answered, settled, expired or
    /// cancelled). A replay of a closed id never re-shows its card (mobile
    /// `settledClarifyIds`, #1779). Bounded: oldest first.
    pub closed_prompts: VecDeque<String>,
}

impl EngineState {
    /// Merge a `session.usage` snapshot (request result or push) into the
    /// meter. Any successful snapshot clears the unavailable flag.
    pub fn apply_usage(&mut self, incoming: SessionUsageResult) {
        self.follow_model(incoming.model.as_deref());
        let merged = UsageSnapshot(incoming).merge_with(self.usage.as_ref());
        self.usage = Some(merged);
        self.usage_unavailable = false;
    }

    /// Session filter (mobile isCurrentSession): blank envelope session ids
    /// pass; events bound to the current runtime pass; anything bound to a
    /// session the app is not showing drops (including while nothing is
    /// bound).
    pub fn accepts(&self, session_id: Option<&str>) -> bool {
        match session_id {
            Some(sid) if !sid.is_empty() => self.runtime_id == sid,
            _ => true,
        }
    }

    /// Append a user row + the LOCAL_PENDING persist action (mobile
    /// persist-then-send parity). Returns the row id.
    pub fn append_user_row(&mut self, writes: &mut Vec<WriteAction>, text: &str) -> String {
        let id = new_row_id();
        let mut message = Message::new(
            id.clone(),
            self.stored_id.clone(),
            Role::User,
            text.to_owned(),
            now_ms(),
        );
        message.provenance = Provenance::LocalPending;
        self.rows.push(RowView {
            image_path: String::new(),
            detail: String::new(),
            preview: String::new(),
            terminal: None,
            media: Vec::new(),
            id: id.clone(),
            kind: KIND_USER,
            text: escape_html(text),
            status: "",
            key: String::new(),
            code_blocks: Vec::new(),
            raw: text.to_owned(),
            timestamp: now_ms(),
            reasoning: String::new(),
        });
        writes.push(WriteAction::Persist(Box::new(message)));
        id
    }

    /// Append a SYSTEM notice row (persist + dedupe per key; an identical
    /// tail row — replayed notice — suppresses the duplicate).
    pub fn push_notice(&mut self, writes: &mut Vec<WriteAction>, key: &str, display: &str) {
        if self.noticed_once.iter().any(|k| k == key) {
            return;
        }
        if self
            .rows
            .last()
            .is_some_and(|r| r.kind == KIND_SYSTEM && unescape_html(&r.text) == display)
        {
            return;
        }
        self.noticed_once.push(key.to_owned());
        let id = new_row_id();
        self.rows.push(RowView {
            image_path: String::new(),
            detail: String::new(),
            preview: String::new(),
            terminal: None,
            media: Vec::new(),
            id: id.clone(),
            kind: KIND_SYSTEM,
            text: escape_html(display),
            status: "",
            key: String::new(),
            code_blocks: Vec::new(),
            raw: display.to_owned(),
            timestamp: now_ms(),
            reasoning: String::new(),
        });
        writes.push(WriteAction::Persist(Box::new(Message::new(
            id,
            self.stored_id.clone(),
            Role::System,
            display.to_owned(),
            now_ms(),
        ))));
    }

    /// Seal the OPEN streaming row: flip the view row to done and persist the
    /// PLAIN partial with the shared reasoning (interrupt / message.done).
    pub fn seal_streaming(&mut self, writes: &mut Vec<WriteAction>) {
        let Some(stream) = self.streaming.take() else {
            return;
        };
        if stream.plain.is_empty() {
            self.rows.retain(|r| r.id != stream.id);
            return;
        }
        if let Some(idx) = self.rows.iter().position(|r| r.id == stream.id) {
            self.rows[idx].status = "";
            finish_agent_view(&mut self.rows[idx], &stream.plain);
        }
        let mut message = Message::new(
            stream.id.clone(),
            self.stored_id.clone(),
            Role::Assistant,
            stream.plain.clone(),
            now_ms(),
        );
        message.reasoning_text = self.reasoning.clone();
        writes.push(WriteAction::Persist(Box::new(message)));
    }

    /// Seal a streamed partial as its OWN row (tool.start orphan; the stream
    /// pointer is still OPEN and stays open — one agent row per streamed
    /// chunk, sealed in order).
    fn seal_as_orphan(&mut self, writes: &mut Vec<WriteAction>) {
        let Some(stream) = self.streaming.clone() else {
            return;
        };
        if stream.plain.is_empty() {
            return;
        }
        self.sealed_orphans.push(SealedOrphan {
            id: stream.id.clone(),
            plain: stream.plain.clone(),
        });
        if let Some(idx) = self.rows.iter().position(|r| r.id == stream.id) {
            self.rows[idx].status = "";
            finish_agent_view(&mut self.rows[idx], &stream.plain);
        }
        let mut message = Message::new(
            stream.id.clone(),
            self.stored_id.clone(),
            Role::Assistant,
            stream.plain.clone(),
            now_ms(),
        );
        message.reasoning_text = self.reasoning.clone();
        writes.push(WriteAction::Persist(Box::new(message)));
    }

    /// Seal a streamed partial as its OWN row AND drop the stream pointer
    /// (timeout-interrupted turns with the sentinel still flowing).
    fn seal_and_close_stream(&mut self, writes: &mut Vec<WriteAction>) {
        self.seal_as_orphan(writes);
        if let Some(stream) = self.streaming.take()
            && stream.plain.is_empty()
        {
            self.rows.retain(|r| r.id != stream.id);
        }
    }

    /// Re-render the streaming row from the plain buffer (the view text is
    /// always the rendered form).
    fn sync_streaming_view(&mut self) {
        let Some(stream) = self.streaming.clone() else {
            return;
        };
        let rendered = crate::markdown::render(&stream.plain);
        match self.rows.iter_mut().find(|r| r.id == stream.id) {
            Some(row) => {
                row.raw = stream.plain.clone();
                row.reasoning = self.reasoning.clone();
                if row.text != rendered.html {
                    row.text = rendered.html;
                    row.code_blocks = rendered.code_blocks;
                }
            }
            None => self.rows.push(RowView {
                image_path: String::new(),
                detail: String::new(),
                preview: String::new(),
                terminal: None,
                media: Vec::new(),
                id: stream.id.clone(),
                kind: KIND_AGENT,
                text: rendered.html,
                status: STATUS_STREAMING,
                key: String::new(),
                code_blocks: rendered.code_blocks,
                raw: stream.plain.clone(),
                timestamp: now_ms(),
                reasoning: self.reasoning.clone(),
            }),
        }
    }

    /// RUNNING-first tool row match (mobile findToolIndex): the stable tool
    /// id first, then the RUNNING name match.
    fn find_tool_row(&self, tool_id: &Option<String>, status: &str) -> Option<usize> {
        let by_id = tool_id.as_deref().filter(|t| !t.is_empty()).and_then(|t| {
            self.rows
                .iter()
                .position(|r| r.kind == KIND_TOOL && r.key == t)
        });
        by_id.or_else(|| {
            self.rows
                .iter()
                .position(|r| r.kind == KIND_TOOL && (status.is_empty() || r.status == status))
        })
    }

    /// Remove a lingering empty stream row (tokens never arrived).
    fn remove_empty_stream_row(&mut self) {
        if let Some(idx) = self
            .rows
            .iter()
            .position(|r| r.kind == KIND_AGENT && r.status == STATUS_STREAMING && r.text.is_empty())
        {
            self.rows.remove(idx);
        }
    }

    /// Load the transcript mirror from the store (store-ordered rows).
    pub fn load_rows_from_store(&mut self, store: &Store) -> Result<(), String> {
        let stored = self.stored_id.clone();
        let messages = store
            .messages_for_session(stored)
            .map_err(|e| e.to_string())?;
        self.rows = messages.iter().map(RowView::from_message).collect();
        Ok(())
    }

    /// Fresh turn/session state (session switch): keep per-session
    /// watermark + epoch maps; drop binding/transcript/turn state.
    pub fn reset_for_session(&mut self, stored_id: &str) {
        let seen_seqs = self.seen_seqs.clone();
        let epoch = self.epoch.clone();
        *self = EngineState {
            stored_id: stored_id.to_owned(),
            seen_seqs,
            epoch,
            ..EngineState::default()
        };
    }

    /// Bind the active session to a runtime id (create/resume completion).
    /// A different runtime drops the previous session's model label.
    pub fn bind_runtime(&mut self, runtime_id: &str, stale: bool) {
        if self.runtime_id != runtime_id {
            self.session_model = None;
            self.reasoning_level = None;
            self.reasoning_pending = None;
        }
        self.runtime_id = runtime_id.to_owned();
        self.runtime_stale = stale;
    }

    /// Adopt a model reported by live usage (mobile `applyUsageSnapshot`
    /// model rule). A report that names the current label, or its bare
    /// model part under a `provider/` prefix, keeps the label as it is.
    pub fn follow_model(&mut self, reported: Option<&str>) {
        let Some(raw) = reported.map(str::trim).filter(|m| !m.is_empty()) else {
            return;
        };
        let unchanged = self
            .session_model
            .as_deref()
            .is_some_and(|current| model_label_unchanged(current, raw));
        if !unchanged {
            self.session_model = Some(raw.to_owned());
        }
    }
}

/// One silent renewal of the session credential after a mid-session auth
/// failure (card t_30973a07). Token mode re-mints the SPA token; gated mode
/// signs in again with the keyring password. `Err` carries a fixed,
/// secret-free reason. The engine calls it at most once per connected episode.
pub type Renewer = std::sync::Arc<
    dyn Fn() -> futures_util::future::BoxFuture<'static, Result<(), String>> + Send + Sync,
>;

/// Test seams for the engine: fixture mode, an explicit WS config / credential
/// source override, temp store dirs.
#[derive(Default)]
pub struct EngineConfig {
    /// Renewal seam (see [`Renewer`]). `None` = a mid-session 401 goes straight
    /// to the auth-expired state.
    pub renewer: Option<Renewer>,
    pub fixture: bool,
    pub ws_config: Option<WsConfig>,
    pub credential: Option<Box<dyn CredentialSource>>,
    /// Chat-db directory override (tests: a fresh temp dir). `None` = the
    /// XDG-managed default.
    pub store_dir: Option<std::path::PathBuf>,
    /// Profiles dir override (tests).
    pub profiles_dir: Option<std::path::PathBuf>,
    /// Fixture mode keeps its opened store instead of dropping both handles
    /// (engine tests round-trip persistence without sockets; the shipped
    /// --chatsmoke stays in-memory).
    pub fixture_persist: bool,
    /// Fixture mode only: answer with the pre-canonical clarify shapes
    /// (`server.respond {answers}`, per-question `clarify.respond`) instead of
    /// the v3.0.1 canonical ones (`clarify.lock`, the generation fence).
    pub legacy_clarify: bool,
}

// ── The reducer (mobile ChatWsEventReducer subset) ──────────────────────────

/// The reducer: mutates state, returns the store writes in application order.
/// Watermark: every accepted event (live or replayed) advances the
/// session-level watermark of the ACTIVE transcript.
pub fn reduce(state: &mut EngineState, event: &TimedEvent) -> Vec<WriteAction> {
    let mut writes = Vec::new();
    if let Some(seq) = event.seq
        && !state.stored_id.is_empty()
    {
        let entry = state.seen_seqs.entry(state.stored_id.clone()).or_insert(0);
        *entry = (*entry).max(seq);
    }
    reduce_event(state, event, &mut writes);
    writes
}

fn reduce_event(state: &mut EngineState, event: &TimedEvent, writes: &mut Vec<WriteAction>) {
    match &event.event {
        GatewayEvent::MessageStart => {
            // Seal a streamed orphan text (#771/#842) or drop the empty row;
            // then open a clean one.
            reduce_stream_edge(state, writes);
            state.reasoning.clear();
            state.noticed_once.clear();
            let id = new_row_id();
            state.streaming = Some(StreamingRow {
                id: id.clone(),
                plain: String::new(),
            });
            state.rows.push(RowView {
                image_path: String::new(),
                detail: String::new(),
                preview: String::new(),
                terminal: None,
                media: Vec::new(),
                id,
                kind: KIND_AGENT,
                text: String::new(),
                status: STATUS_STREAMING,
                key: String::new(),
                code_blocks: Vec::new(),
                raw: String::new(),
                timestamp: now_ms(),
                reasoning: String::new(),
            });
        }
        GatewayEvent::Token { text } => {
            if let Some(stream) = state.streaming.as_mut() {
                stream.plain.push_str(text);
            } else {
                // flushTokens fallback: tokens without a message.start still
                // open a stream row.
                state.streaming = Some(StreamingRow {
                    id: new_row_id(),
                    plain: String::new(),
                });
                if let Some(stream) = state.streaming.as_mut() {
                    stream.plain.push_str(text);
                }
            }
            state.sync_streaming_view();
        }
        GatewayEvent::ReasoningDelta { text } => state.reasoning.push_str(text),
        GatewayEvent::ReasoningAvailable { text } => {
            // Authoritative fill (#842): the gateway re-sends the interim
            // narration right before each tool.start — an exact echo of the
            // streamed body is NOT reasoning; keep the delta trace instead.
            let Some(text) = text else { return };
            let echo = state
                .streaming
                .as_ref()
                .map(|s| s.plain.trim())
                .unwrap_or_default();
            if text.trim() != echo {
                state.reasoning = text.clone();
            }
        }
        GatewayEvent::MessageComplete {
            text,
            reasoning,
            completion_id,
            usage,
        } => reduce_complete(state, writes, text, reasoning, completion_id, usage),
        GatewayEvent::MessageDone => {
            // The turn ended: any prompt still open was resolved or dropped.
            state.prompts.clear();
            if let Some(stream) = state.streaming.take() {
                if stream.plain.is_empty() {
                    state.rows.retain(|r| r.id != stream.id);
                } else {
                    seal_streamed_row(state, writes, &stream);
                }
            } else {
                state.remove_empty_stream_row();
            }
            state.reasoning.clear();
        }
        GatewayEvent::ToolStart {
            name,
            tool_id,
            payload,
        } => {
            // Seal an interim streamed partial first (#771): it becomes its
            // own agent row, and the sealed text is the #842 strip input.
            // The stream pointer REOPENS right away (mobile streamingMessage
            // semantics: ONE live agent row per turn — the turn stays
            // `turning` across tool runs, and the fresh stream row fills
            // when the post-tool tokens arrive).
            reduce_stream_edge(state, writes);
            let fresh_id = new_row_id();
            state.streaming = Some(StreamingRow {
                id: fresh_id.clone(),
                plain: String::new(),
            });
            state.rows.push(RowView {
                image_path: String::new(),
                detail: String::new(),
                preview: String::new(),
                terminal: None,
                media: Vec::new(),
                id: fresh_id,
                kind: KIND_AGENT,
                text: String::new(),
                status: STATUS_STREAMING,
                key: String::new(),
                code_blocks: Vec::new(),
                raw: String::new(),
                timestamp: now_ms(),
                reasoning: String::new(),
            });
            let row_id = tool_id
                .clone()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(new_row_id);
            let display = name.clone().unwrap_or_else(|| "tool".into());
            let mut message = Message::new(
                row_id.clone(),
                state.stored_id.clone(),
                Role::Tool,
                serde_json::to_string(payload).unwrap_or_else(|_| "{}".into()),
                now_ms(),
            );
            message.tool_name = Some(display.clone());
            message.tool_call_id = tool_id.clone().unwrap_or_default();
            message.tool_status = Some(ToolStatus::Running);
            message.is_streaming = true;
            state.rows.push(RowView {
                image_path: String::new(),
                media: Vec::new(),
                id: row_id,
                kind: KIND_TOOL,
                text: tool_text(&display, STATUS_RUNNING),
                status: STATUS_RUNNING,
                key: message.tool_call_id.clone(),
                code_blocks: Vec::new(),
                raw: serde_json::to_string_pretty(payload).unwrap_or_default(),
                timestamp: now_ms(),
                reasoning: String::new(),
                detail: tool_detail(payload),
                preview: String::new(),
                terminal: chat_terminal::start_view(name.as_deref(), payload),
            });
            writes.push(WriteAction::Persist(Box::new(message)));
        }
        GatewayEvent::ToolProgress { tool_id, preview } => {
            // Live follow: the running row shows the preview's latest line.
            // Transient: no write, so the store keeps only start/complete.
            let running = state
                .find_tool_row(tool_id, STATUS_RUNNING)
                .filter(|&idx| state.rows[idx].status == STATUS_RUNNING);
            if let Some(idx) = running {
                let tail = live_tail(preview.as_deref().unwrap_or(""));
                if let Some(view) = state.rows[idx].terminal.as_mut() {
                    view.live = tail.clone();
                }
                state.rows[idx].preview = tail;
            }
        }
        GatewayEvent::ToolComplete {
            name,
            tool_id,
            payload,
        } => {
            let Some(idx) = state
                .find_tool_row(tool_id, STATUS_RUNNING)
                .or_else(|| state.find_tool_row(tool_id, ""))
            else {
                return;
            };
            let id = state.rows[idx].id.clone();
            let display = name.clone().unwrap_or_else(|| "tool".into());
            state.rows[idx].status = STATUS_COMPLETED;
            state.rows[idx].text = tool_text(&display, STATUS_COMPLETED);
            state.rows[idx].raw = serde_json::to_string_pretty(payload).unwrap_or_default();
            state.rows[idx].preview.clear();
            state.rows[idx].image_path = tool_image_path(payload).unwrap_or_default();
            match state.rows[idx].terminal.as_mut() {
                Some(view) => view.apply_result(payload),
                None => {
                    state.rows[idx].terminal = chat_terminal::result_view(name.as_deref(), payload);
                }
            }
            if let Some(tool_id) = tool_id {
                state.rows[idx].key = tool_id.clone();
            }
            let stored = chat_terminal::with_command(payload, &state.rows[idx].detail);
            let mut message = Message::new(
                id,
                state.stored_id.clone(),
                Role::Tool,
                serde_json::to_string(&stored).unwrap_or_else(|_| "{}".into()),
                now_ms(),
            );
            message.tool_name = name.clone();
            message.tool_call_id = tool_id.clone().unwrap_or_default();
            message.tool_status = Some(ToolStatus::Completed);
            writes.push(WriteAction::Persist(Box::new(message)));
        }
        GatewayEvent::StatusUpdate { kind, text } => match kind.as_deref() {
            Some("compacting") | Some("compressing") => {
                state.status_label = text
                    .clone()
                    .unwrap_or_else(|| "Compressing context…".into());
            }
            Some("ready") => state.status_label.clear(),
            Some(kind @ ("compacted" | "goal" | "loop" | "warn" | "fallback")) => {
                if kind == "compacted" {
                    state.status_label.clear();
                }
                if let Some(text) = text {
                    state.push_notice(writes, text, text);
                }
            }
            _ => {}
        },
        GatewayEvent::GatewayError { message } => {
            state.error = format!(
                "Backend error: {}",
                message
                    .clone()
                    .unwrap_or_else(|| "Unknown gateway error".into())
            );
        }
        GatewayEvent::SessionTitle { stored_id, title } => {
            // The payload id is the STORED key (mobile #1463): update the
            // picker + active title when it is this transcript.
            if *stored_id == state.stored_id {
                state.title = title.clone();
            }
            writes.push(WriteAction::UpsertSession(SessionRecord {
                session_id: stored_id.clone(),
                title: title.clone(),
                created_at: now_ms(),
                updated_at: now_ms(),
            }));
        }
        GatewayEvent::ServerRequestNotice { id, method } => {
            let key = format!("srq-{id}");
            let display =
                format!("Pending server request ({method}) — respond to it in the web dashboard.");
            state.push_notice(writes, &key, &display);
        }
        // Non-transcript event (E1.3): the panel's re-list lives in the
        // ENGINE (apply_gateway_event intercept); the reducer only needs the
        // variant to exist for the match to stay exhaustive.
        GatewayEvent::BackgroundComplete => {}
        // Q9 prompts: no transcript row; the pending list is the state.
        GatewayEvent::PromptRequested { prompt } => {
            state.upsert_prompt(prompt.as_ref().clone());
        }
        GatewayEvent::RequestCancelled { server_request_id } => {
            state.close_prompt(server_request_id);
            state.remove_prompts_for_server_request(server_request_id)
        }
        GatewayEvent::ClarifyExpired { request_id } => {
            if let Some(id) = request_id {
                state.close_prompt(id);
            }
            state.expire_clarify(request_id.as_deref());
        }
        GatewayEvent::ClarifySettled { request_id } => {
            if let Some(id) = request_id {
                state.close_prompt(id);
            }
            state.expire_clarify(request_id.as_deref());
        }
        GatewayEvent::ApprovalCancelled { request_ids } => {
            state.cancel_approvals(request_ids);
        }
        // Non-transcript (E4.6): the meter merges the push; no row, no write.
        GatewayEvent::SessionUsage { usage } => state.apply_usage(usage.as_ref().clone()),
    }
}

/// Edge shared by message.start and tool.start: whatever streamed so far
/// becomes its own sealed agent row (or an empty row vanishes).
fn reduce_stream_edge(state: &mut EngineState, writes: &mut Vec<WriteAction>) {
    let Some(stream) = state.streaming.take() else {
        return;
    };
    if stream.plain.is_empty() {
        state.rows.retain(|r| r.id != stream.id);
        return;
    }
    state.sealed_orphans.push(SealedOrphan {
        id: stream.id.clone(),
        plain: stream.plain.clone(),
    });
    seal_streamed_row(state, writes, &stream);
}

/// Finalize a streamed row: status → done + persist with the shared
/// reasoning (the row id stays the live/render key; a canonical binding
/// happens at resync via the merged history).
fn seal_streamed_row(
    state: &mut EngineState,
    writes: &mut Vec<WriteAction>,
    stream: &StreamingRow,
) {
    if let Some(idx) = state.rows.iter().position(|r| r.id == stream.id) {
        state.rows[idx].status = "";
        finish_agent_view(&mut state.rows[idx], &stream.plain);
    }
    let mut message = Message::new(
        stream.id.clone(),
        state.stored_id.clone(),
        Role::Assistant,
        stream.plain.clone(),
        now_ms(),
    );
    message.reasoning_text = state.reasoning.clone();
    writes.push(WriteAction::Persist(Box::new(message)));
}

#[allow(clippy::too_many_arguments)]
fn reduce_complete(
    state: &mut EngineState,
    writes: &mut Vec<WriteAction>,
    text: &str,
    reasoning: &Option<String>,
    completion_id: &Option<String>,
    usage: &Option<Value>,
) {
    // The completed turn cannot be waiting on a prompt any more.
    state.prompts.clear();
    if is_interrupt_sentinel(text) {
        // Interrupted close: a live interrupt already sealed the partial; a
        // timeout-interrupted turn still has one open — seal it, then the
        // sentinel becomes a SYSTEM notice.
        state.seal_and_close_stream(writes);
        state.reasoning.clear();
        state.sealed_orphans.clear();
        state.push_notice(writes, text.trim(), text.trim());
        return;
    }

    // Strip the sealed prefix so narration renders exactly once (#842).
    let sealed: Vec<String> = state
        .sealed_orphans
        .iter()
        .map(|o| o.plain.clone())
        .collect();
    let final_text = strip_sealed_orphan_prefix(text, &sealed);
    let stream = state.streaming.take();
    if final_text.is_empty() {
        // Fully covered by sealed bubbles: nothing new to render; the empty
        // stream row leaves with the turn.
        if let Some(stream) = stream {
            state.rows.retain(|r| r.id != stream.id);
        }
    } else {
        let row_id = stream.map(|s| s.id).unwrap_or_else(new_row_id);
        let row_reasoning = reasoning.clone().unwrap_or_else(|| state.reasoning.clone());
        match state.rows.iter_mut().find(|r| r.id == row_id) {
            Some(row) => {
                finish_agent_view(row, &final_text);
                row.reasoning = row_reasoning.clone();
                row.status = "";
                if let Some(key) = completion_id {
                    row.key = key.clone();
                }
            }
            None => {
                let agent = render_agent(&final_text);
                state.rows.push(RowView {
                    image_path: String::new(),
                    detail: String::new(),
                    preview: String::new(),
                    terminal: None,
                    media: agent.media,
                    id: row_id.clone(),
                    kind: KIND_AGENT,
                    text: agent.html,
                    status: "",
                    key: completion_id.clone().unwrap_or_default(),
                    code_blocks: agent.code_blocks,
                    raw: agent.plain,
                    timestamp: now_ms(),
                    reasoning: row_reasoning,
                })
            }
        }
        let mut message = Message::new(
            row_id,
            state.stored_id.clone(),
            Role::Assistant,
            final_text.clone(),
            now_ms(),
        );
        // Reasoning fill: the payload trace (authoritative) falls back to the
        // shared delta buffer.
        message.reasoning_text = reasoning
            .clone()
            .filter(|r| !r.trim().is_empty())
            .unwrap_or_else(|| state.reasoning.clone());
        message.completion_id = completion_id.clone();
        if let Some(usage) = usage {
            message.token_count = usage
                .get("output_tokens")
                .and_then(Value::as_i64)
                .and_then(|t| i32::try_from(t).ok());
            message.tps = usage
                .get("avg_tps")
                .and_then(Value::as_f64)
                .filter(|t| t.is_finite() && *t > 0.0);
        }
        writes.push(WriteAction::Persist(Box::new(message)));
    }
    state.reasoning.clear();
    state.sealed_orphans.clear();
    state.noticed_once.clear();
}

// ── Canonical history (resume-result merge) ─────────────────────────────────

/// Prose text of a non-tool transcript row. `text` is the gateway projection;
/// stored user/assistant rows can arrive with `text` missing or empty while
/// the prose sits in `content` (string, or a list of `{type:"text"}` blocks,
/// as mobile reads it). A non-empty `text` always wins.
pub(crate) fn prose_text(row: &Value) -> String {
    if let Some(text) = row
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        return text.to_owned();
    }
    match row.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// Convert a resume-result `messages[]` (gateway TranscriptMessage
/// projection, fixture-verified shape) into canonical store rows: each
/// becomes `id = rest-<storedId>-<row_id>` with `rest_id = None` (the
/// canonical id IS the row id — replaceCanonicalHistory parity); the desktop
/// prefixes with the STORED session because the store is keyed by stored
/// sessions. Rows without a row id are skipped (no stable identity).
pub fn build_canonical_rows(stored_id: &str, messages: &[Value]) -> Vec<Message> {
    let mut out = Vec::new();
    for row in messages {
        let Some(row_id) = row.get("row_id").and_then(Value::as_i64) else {
            continue;
        };
        let role_raw = row
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut role = match role_raw.as_str() {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "tool" => Role::Tool,
            _ => Role::System,
        };
        // TranscriptMessage.text is the projectable row text; TOOL rows carry
        // raw `content` (JSON) instead. Assistant detail sidecars (reasoning,
        // …) ride as extra keys.
        let mut content = prose_text(row);
        if role == Role::Tool {
            content = match row.get("content") {
                Some(Value::String(raw)) => raw.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
        }
        // Interrupt sentinels persist as assistant rows without a canonical
        // position; normalized to SYSTEM on every path.
        role = normalize_gateway_notice(role, &content);
        if role != Role::Tool && content.is_empty() {
            continue;
        }
        let timestamp = row
            .get("timestamp")
            .and_then(Value::as_f64)
            .map(|t| t as i64)
            .unwrap_or_else(now_ms);
        let mut message = Message::new(
            format!("rest-{stored_id}-{row_id}"),
            stored_id.to_owned(),
            role,
            content,
            timestamp,
        );
        message.reasoning_text = row
            .get("reasoning")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        message.display_kind = row
            .get("display_kind")
            .and_then(Value::as_str)
            .map(|s| s.to_owned());
        message.tool_name = row.get("name").and_then(Value::as_str).map(str::to_owned);
        message.tool_call_id = row
            .get("tool_call_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if role == Role::Tool {
            message.tool_status = Some(ToolStatus::Completed);
        }
        out.push(message);
    }
    out
}

/// Supersede keys per canonical row (plain data moved into the store closure;
/// Message itself need not be serializable).
pub(crate) struct MergeKey {
    pub id: String,
    pub role: &'static str,
    pub tool_call_id: String,
    pub content: String,
}

/// Apply canonical history onto the store: upsert the rows, then delete the
/// live rows they supersede (mobile merge identities): the rest-id-bound row,
/// the stable tool_call_id twin, or the exact (role, content) twin for live
/// rows. One transaction, on the store's owner thread.
pub fn merge_canonical_rows(
    store: &Store,
    stored_id: &str,
    canonical: Vec<Message>,
) -> Result<(), String> {
    if canonical.is_empty() {
        return Ok(());
    }
    store
        .upsert_messages(canonical.clone())
        .map_err(|e| e.to_string())?;
    let keys: Vec<MergeKey> = canonical
        .iter()
        .map(|row| MergeKey {
            id: row.id.clone(),
            role: row.role.as_str(),
            tool_call_id: row.tool_call_id.clone(),
            content: row.content.clone(),
        })
        .collect();
    let stored = stored_id.to_owned();
    store
        .call(move |conn| {
            use rusqlite::params;
            let tx = conn.unchecked_transaction()?;
            for key in &keys {
                tx.execute(
                    "DELETE FROM chat_messages
                     WHERE session_id = ?1 AND id != ?2
                       AND id NOT LIKE 'rest-%'
                       AND (rest_id = ?2
                            OR (role = ?3 AND tool_call_id != '' AND tool_call_id = ?4)
                            OR (role = ?3 AND rest_id IS NULL AND content = ?5))",
                    params![stored, key.id, key.role, key.tool_call_id, key.content],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod media_tests;
