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
use hermes_proto::ws::{CredentialSource, WsConfig};
use hermes_store::{Message, Provenance, Role, SessionRecord, Store, ToolStatus};
use serde_json::{Value, json};

use crate::chat_prompts::{
    PendingPrompt, approval_prompt, clarify_prompt, clarify_questions_from_push,
};
use crate::media::{self, MediaRef};
use crate::usage::{UsageMeter, UsageSnapshot};

// ── Transcript row view (bridge-mirroring types) ────────────────────────────

/// Kind strings for [`RowView`] (mobile MessageRole subset; assistant=agent).
pub const KIND_USER: &str = "user";
pub const KIND_AGENT: &str = "agent";
pub const KIND_TOOL: &str = "tool";
pub const KIND_SYSTEM: &str = "system";

/// Per-row status strings (mobile ToolStatus + streaming flag).
pub const STATUS_STREAMING: &str = "streaming";
pub const STATUS_RUNNING: &str = "running";
pub const STATUS_COMPLETED: &str = "completed";
pub const STATUS_FAILED: &str = "failed";
/// User row whose `prompt.submit` failed with an unconfirmed owner refusal
/// (`SESSION_OWNER_UNCONFIRMED`): it may already be queued on the server.
pub const STATUS_UNCERTAIN: &str = "uncertain";
/// User row refused because another window owns the chat (`SESSION_NOT_OWNED`):
/// it was not sent; the row stays visible so its text can be copied.
pub const STATUS_REJECTED: &str = "rejected";

/// One transcript row as the bridge model renders it. `text` is ALREADY
/// rendered for the view (RichText HTML for agent rows, escaped plain text
/// elsewhere, `name · status` for tools); the PLAIN text lives only in the
/// persisted [`Message`] — the view transform re-runs on every reload.
/// `key` is the stable match key of idempotent event matching (tool rows:
/// the tool_call_id or, when the payload lacks one, the tool name; agent
/// rows: the completion id once known).
#[derive(Debug, Clone, PartialEq)]
pub struct RowView {
    pub id: String,
    pub kind: &'static str,
    pub text: String,
    pub status: &'static str,
    pub key: String,
    /// Plain text of each code block in `text`, in order (card Q4: the
    /// "copy code" source; published as the parallel `rowCodeBlocks`).
    pub code_blocks: Vec<String>,
    /// Q5: the store's plain text for this row (agent markdown source,
    /// tool detail, user/system text) — the COPY source, never the HTML.
    pub raw: String,
    /// Q5: epoch milliseconds of the row (store `timestamp`); QML formats
    /// it as a local HH:MM. 0 = unknown.
    pub timestamp: i64,
    /// Q5: the row's reasoning trace (agent rows; "" otherwise) for the
    /// collapsed "Thinking…" expander.
    pub reasoning: String,
    /// Tool rows: the command or context the tool was started with (the
    /// payload's `context`, else `args.command`); "" otherwise. Stable for
    /// the life of the call.
    pub detail: String,
    /// Tool rows while running: the latest non-empty line of the gateway's
    /// `tool.progress` preview (live follow). Cleared on tool.complete.
    pub preview: String,
    /// Host image a tool result produced or looked at (mobile #459); "" when
    /// the row carries none. Derived from the persisted payload, so live and
    /// replayed rows agree.
    pub image_path: String,
    /// mobile #1696: host files named by `MEDIA:` directives in a FINISHED
    /// agent row (images inline, other files as chips). Empty for every other
    /// row. Derived from the stored text, so live and replayed rows agree.
    pub media: Vec<MediaRef>,
}

/// Agent-row view fields for a finished assistant text: markdown HTML plus
/// the `MEDIA:` derivation (mobile `withHostMedia`). `plain` is the visible
/// text the row shows and copies; the store keeps the raw text untouched.
pub(crate) struct AgentRender {
    pub html: String,
    pub code_blocks: Vec<String>,
    pub plain: String,
    pub media: Vec<MediaRef>,
}

pub(crate) fn render_agent(raw: &str) -> AgentRender {
    let (body, media) = match media::derive(raw) {
        Some(derived) => (derived.text, derived.media),
        None => (raw.to_owned(), Vec::new()),
    };
    let rendered = crate::markdown::render(&body);
    AgentRender {
        html: rendered.html,
        code_blocks: rendered.code_blocks,
        plain: body,
        media,
    }
}

/// Re-render an agent row as FINISHED (seal / complete). Streaming rows keep
/// the raw text until sealed, so a half-typed `MEDIA:` never resolves early.
fn finish_agent_view(row: &mut RowView, plain: &str) {
    let agent = render_agent(plain);
    row.text = agent.html;
    row.code_blocks = agent.code_blocks;
    row.raw = agent.plain;
    row.media = agent.media;
}

/// Tool-row detail from a tool payload: `context` (gateway's one-line
/// description, e.g. the command), else `args.command`. Empty when neither.
pub(crate) fn tool_detail(payload: &Value) -> String {
    payload
        .get("context")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            payload
                .get("args")
                .and_then(|a| a.get("command"))
                .and_then(Value::as_str)
        })
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Image extensions a tool result may point at (lowercase, no dot).
const TOOL_IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"];

/// The host image path of a `tool.complete` payload (mobile #459): the
/// top-level `image_path` (envelope metadata next to `result`), falling back
/// to `result.image_path`. Only absolute paths to image files qualify — a
/// generic `path`/`url` (read_file, directory listings) never renders.
pub(crate) fn tool_image_path(payload: &Value) -> Option<String> {
    let candidate = payload
        .get("image_path")
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .get("result")
                .and_then(|r| r.get("image_path"))
                .and_then(Value::as_str)
        })?
        .trim();
    let bytes = candidate.as_bytes();
    let is_windows_abs = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if !(candidate.starts_with('/') || is_windows_abs) {
        return None;
    }
    let ext = candidate
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())?;
    TOOL_IMAGE_EXTS
        .contains(&ext.as_str())
        .then(|| candidate.to_owned())
}

/// Latest non-empty line of a progress preview, capped for one-line display.
pub(crate) fn live_tail(preview: &str) -> String {
    preview
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(200).collect())
        .unwrap_or_default()
}

impl RowView {
    /// Store row → view row (rows render fresh from the plain store text).
    pub fn from_message(message: &Message) -> RowView {
        let kind = match message.role {
            Role::User => KIND_USER,
            Role::Assistant => KIND_AGENT,
            Role::Tool => KIND_TOOL,
            Role::System => KIND_SYSTEM,
        };
        let key = match kind {
            KIND_TOOL => {
                if message.tool_call_id.is_empty() {
                    message.tool_name.clone().unwrap_or_default()
                } else {
                    message.tool_call_id.clone()
                }
            }
            KIND_AGENT => message.completion_id.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let agent = (message.role == Role::Assistant).then(|| render_agent(&message.content));
        let (text, code_blocks, raw, media) = match agent {
            Some(agent) => (agent.html, agent.code_blocks, agent.plain, agent.media),
            None => {
                let (text, code_blocks) = render_row(message);
                (text, code_blocks, message.content.clone(), Vec::new())
            }
        };
        // Stored tool rows keep the payload JSON as their content, so the
        // command survives a reload (the live preview does not persist).
        let detail = if kind == KIND_TOOL {
            serde_json::from_str::<Value>(&message.content)
                .map(|v| tool_detail(&v))
                .unwrap_or_default()
        } else {
            String::new()
        };
        // Image a tool result points at (mobile #459), from the stored payload.
        let image_path = if kind == KIND_TOOL {
            serde_json::from_str::<Value>(&message.content)
                .ok()
                .and_then(|v| tool_image_path(&v))
                .unwrap_or_default()
        } else {
            String::new()
        };
        RowView {
            id: message.id.clone(),
            kind,
            image_path,
            text,
            status: row_status(message),
            key,
            code_blocks,
            raw,
            timestamp: message.timestamp,
            reasoning: if kind == KIND_AGENT {
                message.reasoning_text.clone()
            } else {
                String::new()
            },
            detail,
            preview: String::new(),
            media,
        }
    }
}

fn row_status(message: &Message) -> &'static str {
    if message.is_streaming {
        return STATUS_STREAMING;
    }
    match message.tool_status {
        Some(ToolStatus::Running) => STATUS_RUNNING,
        Some(ToolStatus::Completed) => STATUS_COMPLETED,
        Some(ToolStatus::Failed) => STATUS_FAILED,
        None => "",
    }
}

/// Store row → rendered view text and code blocks (`markdown::render` for
/// agent rows — markdown is a VIEW transform; the store holds plain text only).
pub(crate) fn render_row(message: &Message) -> (String, Vec<String>) {
    match message.role {
        Role::Assistant => {
            let agent = render_agent(&message.content);
            (agent.html, agent.code_blocks)
        }
        Role::Tool => {
            let name = message.tool_name.clone().unwrap_or_else(|| "tool".into());
            let status = message
                .tool_status
                .map(|s| s.as_str().to_ascii_lowercase())
                .unwrap_or_else(|| "done".to_owned());
            (format!("{name} · {status}"), Vec::new())
        }
        _ => (escape_html(&message.content), Vec::new()),
    }
}

// ── Pure presentation helpers ───────────────────────────────────────────────

/// Label for the live turn indicator. Empty while no turn is open; "Running
/// <tool>…" while a tool row is running (the tool name is the row text's
/// part before " · "); otherwise "Thinking…".
pub fn thinking_label(rows: &[RowView], turning: bool) -> String {
    if !turning {
        return String::new();
    }
    rows.iter()
        .rev()
        .find(|r| r.kind == KIND_TOOL && r.status == STATUS_RUNNING)
        .map(|r| {
            let name = r.text.split(" · ").next().unwrap_or("tool").trim();
            let name = if name.is_empty() { "tool" } else { name };
            format!("Running {name}…")
        })
        .unwrap_or_else(|| "Thinking…".to_owned())
}

/// Escape a plain string for Qt RichText consumption (paragraph lines).
pub fn escape_html(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for ch in src.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Reverse [`escape_html`] (notice dedupe compares a rendered tail row
/// against the plain notice key).
pub(crate) fn unescape_html(src: &str) -> String {
    src.replace("&quot;", "\"")
        .replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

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
    Interrupt,
    NewSession,
    /// Session switch / restore (stored id).
    ResumeSession {
        session_id: String,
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

/// Test seams for the engine: fixture mode, an explicit WS config / credential
/// source override, temp store dirs.
#[derive(Default)]
pub struct EngineConfig {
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
                text: format!("{display} · {STATUS_RUNNING}"),
                status: STATUS_RUNNING,
                key: message.tool_call_id.clone(),
                code_blocks: Vec::new(),
                raw: serde_json::to_string_pretty(payload).unwrap_or_default(),
                timestamp: now_ms(),
                reasoning: String::new(),
                detail: tool_detail(payload),
                preview: String::new(),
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
                state.rows[idx].preview = live_tail(preview.as_deref().unwrap_or(""));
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
            state.rows[idx].text = format!("{display} · {STATUS_COMPLETED}");
            state.rows[idx].raw = serde_json::to_string_pretty(payload).unwrap_or_default();
            state.rows[idx].preview.clear();
            state.rows[idx].image_path = tool_image_path(payload).unwrap_or_default();
            if let Some(tool_id) = tool_id {
                state.rows[idx].key = tool_id.clone();
            }
            let mut message = Message::new(
                id,
                state.stored_id.clone(),
                Role::Tool,
                serde_json::to_string(payload).unwrap_or_else(|_| "{}".into()),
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
            None => state.rows.push(RowView {
                image_path: String::new(),
                detail: String::new(),
                preview: String::new(),
                id: row_id.clone(),
                kind: KIND_AGENT,
                text: rendered.html,
                status: "",
                key: completion_id.clone().unwrap_or_default(),
                code_blocks: rendered.code_blocks,
                raw: final_text.clone(),
                timestamp: now_ms(),
                reasoning: row_reasoning,
            }),
            None => {
                let agent = render_agent(&final_text);
                state.rows.push(RowView {
                    image_path: String::new(),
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
        let mut content = row
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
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
mod tests {
    use super::*;

    fn reducer_event(state: &mut EngineState, event: GatewayEvent) -> Vec<WriteAction> {
        reduce(state, &TimedEvent { seq: None, event })
    }

    // ── presentation ─────────────────────────────────────────────────────

    #[test]
    fn escape_html_neutralizes_markup() {
        assert_eq!(escape_html("<b>&\"</b>"), "&lt;b&gt;&amp;&quot;&lt;/b&gt;");
    }

    #[test]
    fn agent_rows_carry_their_code_blocks_and_other_rows_do_not() {
        let agent = Message::new(
            "m-agent".into(),
            "s".into(),
            Role::Assistant,
            "see:\n\n```sh\nls -la\n```\n".into(),
            0,
        );
        let row = RowView::from_message(&agent);
        assert_eq!(row.code_blocks, vec!["ls -la".to_owned()]);
        assert!(row.text.contains("<pre>ls -la</pre>"), "{}", row.text);

        let user = Message::new("m-user".into(), "s".into(), Role::User, "```x```".into(), 0);
        let row = RowView::from_message(&user);
        assert!(row.code_blocks.is_empty());
        assert_eq!(row.text, "```x```");
    }

    #[test]
    fn interrupt_sentinel_regex_matches_the_mobile_shape() {
        assert!(is_interrupt_sentinel("Operation interrupted."));
        assert!(is_interrupt_sentinel(
            "Operation interrupted: user request."
        ));
        assert!(is_interrupt_sentinel(
            "Operation interrupted during retry (upstream)."
        ));
        assert!(!is_interrupt_sentinel("Operation interrupted:"));
        assert!(!is_interrupt_sentinel("interrupted."));
        assert!(!is_interrupt_sentinel("The operation interrupted nothing."));
        assert!(is_interrupt_sentinel(REPETITION_LOOP_INTERRUPTED));
    }

    // ── reducer flows ────────────────────────────────────────────────────

    #[test]
    fn tokens_without_start_open_a_stream_row() {
        let mut state = EngineState::default();
        let writes = reducer_event(&mut state, GatewayEvent::Token { text: "hi".into() });
        assert!(writes.is_empty(), "nothing persists mid-token");
        assert_eq!(state.rows.len(), 1);
        assert_eq!(state.rows[0].kind, KIND_AGENT);
        assert_eq!(state.rows[0].status, STATUS_STREAMING);
        assert_eq!(state.rows[0].text, "<p>hi</p>");
    }

    #[test]
    fn message_start_seals_the_previous_partial() {
        let mut state = EngineState::default();
        state.bind_runtime("rt-1", false);
        reducer_event(&mut state, GatewayEvent::MessageStart);
        reducer_event(
            &mut state,
            GatewayEvent::Token {
                text: "part".into(),
            },
        );
        let writes = reducer_event(&mut state, GatewayEvent::MessageStart);
        // The partial streamed text persists when the next message opens.
        let sealed = writes
            .iter()
            .filter_map(|w| match w {
                WriteAction::Persist(m) if m.role == Role::Assistant => Some(m.clone()),
                _ => None,
            })
            .next()
            .expect("the streamed partial persists");
        assert_eq!(sealed.content, "part");
        assert_eq!(state.rows.len(), 2, "sealed + fresh stream row");
        assert_eq!(state.rows[0].status, "", "the sealed row is done");
        assert_eq!(state.rows[1].status, STATUS_STREAMING);
    }

    #[test]
    fn complete_strips_the_sealed_orphan_prefix() {
        let mut state = EngineState::default();
        reducer_event(&mut state, GatewayEvent::MessageStart);
        let narration = "I'll check the system state for you.\n".to_owned();
        reducer_event(
            &mut state,
            GatewayEvent::Token {
                text: narration.clone(),
            },
        );
        // tool.start seals the partial (#771)…
        let writes = reducer_event(
            &mut state,
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("t1".into()),
                payload: json!({"command": "true"}),
            },
        );
        assert!(writes.iter().any(|w| matches!(
            w,
            WriteAction::Persist(m) if m.role == Role::Assistant && m.content == narration
        )));
        // …the stream reopens right away (turn stays active across tools)…
        assert!(state.streaming.is_some());
        reducer_event(
            &mut state,
            GatewayEvent::Token {
                text: "The answer is **final**.\n".into(),
            },
        );
        // …and the completion carries the FULL text (narration repeated,
        // #842): the strip removes exactly the sealed prefix.
        let writes = reducer_event(
            &mut state,
            GatewayEvent::MessageComplete {
                text: format!("{narration}The answer is **final**.\n"),
                reasoning: Some("trace".into()),
                completion_id: Some("c1".into()),
                usage: Some(json!({"output_tokens": 7, "avg_tps": 3.5})),
            },
        );
        let persisted = writes
            .iter()
            .filter_map(|w| match w {
                WriteAction::Persist(m) if m.role == Role::Assistant => Some(m.clone()),
                _ => None,
            })
            .next()
            .expect("the final agent row persists");
        assert_eq!(
            persisted.content, "The answer is **final**.\n",
            "#842 strip"
        );
        assert_eq!(persisted.completion_id.as_deref(), Some("c1"));
        assert_eq!(persisted.token_count, Some(7));
        // The view row re-renders: the strip happened on the plain text.
        let final_view = state
            .rows
            .iter()
            .find(|r| r.key == "c1")
            .expect("final row visible");
        assert!(
            final_view.text.contains("<b>"),
            "markdown is a view transform"
        );
        assert!(
            !final_view.text.contains("I'll check"),
            "#842 strip renders once"
        );
        assert!(state.sealed_orphans.is_empty());
    }

    #[test]
    fn tool_image_path_accepts_only_absolute_image_files() {
        // Top-level image_path (envelope metadata) qualifies.
        assert_eq!(
            tool_image_path(&json!({"image_path": "/tmp/shot.PNG"})).as_deref(),
            Some("/tmp/shot.PNG")
        );
        // Fallback: result.image_path.
        assert_eq!(
            tool_image_path(&json!({"result": {"image_path": "/a/b.jpeg"}})).as_deref(),
            Some("/a/b.jpeg")
        );
        assert_eq!(
            tool_image_path(&json!({"image_path": "C:\\x\\y.webp"})).as_deref(),
            Some("C:\\x\\y.webp")
        );
        // Relative, non-image, or generic path/url fields never render.
        assert_eq!(tool_image_path(&json!({"image_path": "shot.png"})), None);
        assert_eq!(
            tool_image_path(&json!({"image_path": "/a/notes.txt"})),
            None
        );
        assert_eq!(tool_image_path(&json!({"path": "/a/b.png"})), None);
        assert_eq!(tool_image_path(&json!({"url": "https://x/y.png"})), None);
        assert_eq!(tool_image_path(&json!({"image_path": ""})), None);
    }

    #[test]
    fn replayed_tool_rows_carry_the_stored_image_path() {
        let content = json!({"name": "vision", "image_path": "/srv/out/chart.gif"}).to_string();
        let message = Message::new("m1".into(), "s1".into(), Role::Tool, content, 0);
        assert_eq!(
            RowView::from_message(&message).image_path,
            "/srv/out/chart.gif"
        );
        let plain = Message::new("m2".into(), "s1".into(), Role::Tool, "{}".into(), 0);
        assert_eq!(RowView::from_message(&plain).image_path, "");
    }

    #[test]
    fn live_tool_complete_sets_the_row_image_path() {
        let mut state = EngineState::default();
        reducer_event(
            &mut state,
            GatewayEvent::ToolStart {
                name: Some("vision_analyze".into()),
                tool_id: Some("call-9".into()),
                payload: json!({}),
            },
        );
        reducer_event(
            &mut state,
            GatewayEvent::ToolComplete {
                name: Some("vision_analyze".into()),
                tool_id: Some("call-9".into()),
                payload: json!({"result": {"ok": true}, "image_path": "/tmp/cap.png"}),
            },
        );
        let tool = state
            .rows
            .iter()
            .find(|r| r.kind == KIND_TOOL)
            .expect("the tool row");
        assert_eq!(tool.image_path, "/tmp/cap.png");
    }

    #[test]
    fn tool_complete_matches_running_first_then_any() {
        let mut state = EngineState::default();
        // Two tools share a payload with NO stable ids: the complete event
        // with a NEW id must still land on the RUNNING row (findToolIndex).
        // tool.start also reopens the stream row (turn stays active).
        reducer_event(
            &mut state,
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: None,
                payload: json!({}),
            },
        );
        reducer_event(
            &mut state,
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: None,
                payload: json!({"exit": 0}),
            },
        );
        let tool = state
            .rows
            .iter()
            .find(|r| r.kind == KIND_TOOL)
            .expect("the tool row");
        assert_eq!(tool.status, STATUS_COMPLETED);
        assert_eq!(tool.text, "bash · completed");
        assert!(
            state.streaming.is_some(),
            "the per-turn stream row stays open across tools"
        );
    }

    #[test]
    fn tool_rows_keep_their_command_and_stream_the_live_tail() {
        let mut state = EngineState::default();
        reducer_event(
            &mut state,
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("t1".into()),
                payload: json!({"context": "df -h /", "args": {"command": "df -h /"}}),
            },
        );
        reducer_event(
            &mut state,
            GatewayEvent::ToolProgress {
                tool_id: Some("t1".into()),
                preview: Some("header\n\n/dev/sda1  43%  \n".into()),
            },
        );
        let tool = state.rows.iter().find(|r| r.kind == KIND_TOOL).unwrap();
        assert_eq!(tool.detail, "df -h /");
        assert_eq!(tool.preview, "/dev/sda1  43%");
        assert_eq!(
            tool.text, "bash · running",
            "the header keeps name + status"
        );

        reducer_event(
            &mut state,
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("t1".into()),
                payload: json!({"exit": 0}),
            },
        );
        let tool = state.rows.iter().find(|r| r.kind == KIND_TOOL).unwrap();
        assert_eq!(tool.detail, "df -h /", "the command survives completion");
        assert!(tool.preview.is_empty(), "the live tail ends with the call");
    }

    #[test]
    fn progress_for_a_finished_tool_is_ignored() {
        let mut state = EngineState::default();
        reducer_event(
            &mut state,
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("t1".into()),
                payload: json!({}),
            },
        );
        reducer_event(
            &mut state,
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("t1".into()),
                payload: json!({}),
            },
        );
        reducer_event(
            &mut state,
            GatewayEvent::ToolProgress {
                tool_id: Some("t1".into()),
                preview: Some("late line".into()),
            },
        );
        let tool = state.rows.iter().find(|r| r.kind == KIND_TOOL).unwrap();
        assert!(tool.preview.is_empty());
    }

    #[test]
    fn tool_detail_prefers_context_then_args_command() {
        assert_eq!(tool_detail(&json!({"context": " ls "})), "ls");
        assert_eq!(tool_detail(&json!({"args": {"command": "pwd"}})), "pwd");
        assert_eq!(tool_detail(&json!({"context": "  "})), "");
        assert_eq!(live_tail("a\n\n  b  \n\n"), "b");
    }

    #[test]
    fn interrupted_close_becomes_a_system_notice() {
        let mut state = EngineState::default();
        reducer_event(&mut state, GatewayEvent::MessageStart);
        reducer_event(
            &mut state,
            GatewayEvent::Token {
                text: "partial".into(),
            },
        );
        let writes = reducer_event(
            &mut state,
            GatewayEvent::MessageComplete {
                text: "Operation interrupted.".into(),
                reasoning: None,
                completion_id: None,
                usage: None,
            },
        );
        // The partial STREAMED text persisted + the sentinel became a SYSTEM
        // row (no assistant row for the sentinel).
        assert!(writes.iter().any(|w| matches!(
            w,
            WriteAction::Persist(m) if m.role == Role::Assistant && m.content == "partial"
        )));
        assert!(writes.iter().any(|w| matches!(
            w,
            WriteAction::Persist(m) if m.role == Role::System && m.content == "Operation interrupted."
        )));
        assert!(!writes.iter().any(
            |w| matches!(w, WriteAction::Persist(m) if m.role == Role::Assistant
                    && m.content.contains("interrupted"))
        ));
        assert!(state.streaming.is_none(), "the turn closed");
    }

    #[test]
    fn thinking_label_follows_turn_and_running_tool() {
        let row = |kind: &'static str, text: &str, status: &'static str| RowView {
            image_path: String::new(),
            id: String::new(),
            kind,
            text: text.to_owned(),
            status,
            key: String::new(),
            code_blocks: Vec::new(),
            raw: String::new(),
            timestamp: 0,
            reasoning: String::new(),
            detail: String::new(),
            preview: String::new(),
        };
        let idle = vec![row(KIND_AGENT, "done", "")];
        assert_eq!(thinking_label(&idle, false), "");
        assert_eq!(thinking_label(&idle, true), "Thinking…");
        let running = vec![
            row(KIND_TOOL, "terminal · completed", STATUS_COMPLETED),
            row(KIND_TOOL, "bash · running", STATUS_RUNNING),
        ];
        assert_eq!(thinking_label(&running, true), "Running bash…");
        assert_eq!(thinking_label(&running, false), "");
        let done = vec![row(KIND_TOOL, "bash · completed", STATUS_COMPLETED)];
        assert_eq!(thinking_label(&done, true), "Thinking…");
    }

    #[test]
    fn status_updates_shape_labels_and_notices() {
        let mut state = EngineState::default();
        reducer_event(
            &mut state,
            GatewayEvent::StatusUpdate {
                kind: Some("compacting".into()),
                text: None,
            },
        );
        assert_eq!(state.status_label, "Compressing context…");
        let writes = reducer_event(
            &mut state,
            GatewayEvent::StatusUpdate {
                kind: Some("warn".into()),
                text: Some("quota low".into()),
            },
        );
        assert!(writes.iter().any(|w| matches!(
            w,
            WriteAction::Persist(m) if m.role == Role::System && m.content == "quota low"
        )));
        reducer_event(
            &mut state,
            GatewayEvent::StatusUpdate {
                kind: Some("ready".into()),
                text: None,
            },
        );
        assert!(state.status_label.is_empty());
    }

    #[test]
    fn notices_dedupe_per_key_and_tail() {
        let mut state = EngineState::default();
        let mut writes = Vec::new();
        state.push_notice(&mut writes, "k1", "once");
        state.push_notice(&mut writes, "k1", "once");
        assert_eq!(writes.len(), 1, "same key dedupes");
        assert_eq!(state.rows.len(), 1);
        // An IDENTICAL tail row (replayed notice) suppresses too.
        state.push_notice(&mut writes, "k2", "once");
        assert_eq!(writes.len(), 1, "identical tail suppressed");
    }

    #[test]
    fn watermark_advances_monotonically() {
        let mut state = EngineState {
            stored_id: "s1".into(),
            ..EngineState::default()
        };
        let seqs = [5i64, 2, 9];
        for seq in seqs {
            let _ = reduce(
                &mut state,
                &TimedEvent {
                    seq: Some(seq),
                    event: GatewayEvent::MessageDone,
                },
            );
        }
        assert_eq!(state.seen_seqs.get("s1"), Some(&9));
    }

    #[test]
    fn accepts_filters_by_runtime_binding() {
        let mut state = EngineState::default();
        // Nothing bound: named sessions are NOT ours — only blanks pass
        // (mobile isCurrentSession parity).
        assert!(!state.accepts(Some("anything")));
        state.bind_runtime("rt-1", false);
        assert!(state.accepts(Some("rt-1")));
        assert!(state.accepts(None));
        assert!(state.accepts(Some("")));
        assert!(!state.accepts(Some("rt-2")));
    }

    // ── token meter (E4.6): session.usage push → merged snapshot ─────────

    fn usage_envelope(payload: Value) -> EventEnvelope {
        EventEnvelope {
            event_type: Some("session.usage".to_owned()),
            session_id: Some("rt-1".to_owned()),
            seq: None,
            payload: Some(payload),
        }
    }

    #[test]
    fn session_usage_push_parses_nested_and_direct_shapes() {
        let nested = parse_gateway_event(&usage_envelope(
            json!({"usage": {"input": 10, "compressions": 1}}),
        ));
        assert!(matches!(
            nested,
            Some(GatewayEvent::SessionUsage { ref usage }) if usage.input == Some(10)
        ));
        let direct = parse_gateway_event(&usage_envelope(json!({"output": 7})));
        assert!(matches!(
            direct,
            Some(GatewayEvent::SessionUsage { ref usage }) if usage.output == Some(7)
        ));
    }

    #[test]
    fn session_usage_push_that_does_not_decode_is_ignored() {
        // A wrongly typed member fails the typed decode: no event, no meter
        // change (the last good values stay).
        let bad = parse_gateway_event(&usage_envelope(json!({"usage": {"input": "lots"}})));
        assert!(bad.is_none());
    }

    #[test]
    fn partial_pushes_merge_and_keep_omitted_values() {
        let mut state = EngineState::default();
        reducer_event(
            &mut state,
            GatewayEvent::SessionUsage {
                usage: Box::new(SessionUsageResult {
                    model: Some("m".to_owned()),
                    input: Some(100),
                    compressions: Some(1),
                    ..SessionUsageResult::default()
                }),
            },
        );
        reducer_event(
            &mut state,
            GatewayEvent::SessionUsage {
                usage: Box::new(SessionUsageResult {
                    input: Some(180),
                    ..SessionUsageResult::default()
                }),
            },
        );
        let merged = state.usage.as_ref().expect("usage merged").0.clone();
        assert_eq!(merged.input, Some(180), "latest tick wins");
        assert_eq!(merged.model.as_deref(), Some("m"), "omitted model kept");
        assert_eq!(merged.compressions, Some(1), "omitted compressions kept");
    }

    #[test]
    fn usage_push_never_writes_a_transcript_row() {
        let mut state = EngineState::default();
        let writes = reducer_event(
            &mut state,
            GatewayEvent::SessionUsage {
                usage: Box::new(SessionUsageResult {
                    input: Some(5),
                    ..SessionUsageResult::default()
                }),
            },
        );
        assert!(writes.is_empty());
        assert!(state.rows.is_empty());
        assert!(!state.usage_unavailable);
    }

    #[test]
    fn a_successful_push_clears_the_meter_failure_flag() {
        let mut state = EngineState {
            usage_unavailable: true,
            ..EngineState::default()
        };
        state.apply_usage(SessionUsageResult {
            calls: Some(1),
            ..SessionUsageResult::default()
        });
        assert!(!state.usage_unavailable);
        assert_eq!(state.usage.as_ref().and_then(|u| u.0.calls), Some(1));
    }

    // ── canonical history ────────────────────────────────────────────────

    #[test]
    fn canonical_rows_key_on_the_stored_session() {
        let rows = build_canonical_rows(
            "stored-1",
            &[
                json!({"row_id": 1, "role": "user", "text": "hi", "timestamp": 100.0}),
                json!({"row_id": 2, "role": "tool", "content": "{\"exit\":0}", "name": "bash",
                       "tool_call_id": "t1", "timestamp": 200.0}),
                json!({"row_id": 3, "role": "assistant", "text": "Operation interrupted."}),
                json!({"row_id": 4, "role": "user", "text": ""}), // empty → skipped
                json!({"role": "user", "text": "no row id"}),     // skipped
            ],
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].id, "rest-stored-1-1");
        assert_eq!(rows[0].session_id, "stored-1");
        assert_eq!(rows[1].role, Role::Tool);
        assert_eq!(rows[1].tool_status, Some(ToolStatus::Completed));
        // The interrupt sentinel normalized to SYSTEM on the canonical path.
        assert_eq!(rows[2].role, Role::System);
    }

    // ── live usage drives the session model (mobile #1721) ───────────────

    fn usage_model(model: &str) -> SessionUsageResult {
        SessionUsageResult {
            model: Some(model.to_owned()),
            ..SessionUsageResult::default()
        }
    }

    #[test]
    fn live_usage_sets_and_follows_the_session_model() {
        let mut state = EngineState::default();
        assert_eq!(state.session_model, None);
        state.apply_usage(usage_model("anthropic/claude-a"));
        assert_eq!(state.session_model.as_deref(), Some("anthropic/claude-a"));
        state.apply_usage(usage_model("gpt-b"));
        assert_eq!(state.session_model.as_deref(), Some("gpt-b"));
        // The meter's Model row is the same label.
        let rows = crate::usage::meter_rows(state.usage.as_ref().expect("usage"));
        assert_eq!(rows[0], ("Model".to_owned(), "gpt-b".to_owned()));
    }

    #[test]
    fn a_bare_report_keeps_a_prefixed_label() {
        let mut state = EngineState {
            session_model: Some("anthropic/claude-a".into()),
            ..EngineState::default()
        };
        state.follow_model(Some("CLAUDE-A"));
        assert_eq!(state.session_model.as_deref(), Some("anthropic/claude-a"));
        state.follow_model(Some("  claude-a  "));
        assert_eq!(state.session_model.as_deref(), Some("anthropic/claude-a"));
        state.follow_model(Some("claude-b"));
        assert_eq!(state.session_model.as_deref(), Some("claude-b"));
    }

    #[test]
    fn blank_or_missing_reports_never_clear_the_label() {
        let mut state = EngineState {
            session_model: Some("m".into()),
            ..EngineState::default()
        };
        state.follow_model(None);
        state.follow_model(Some("   "));
        assert_eq!(state.session_model.as_deref(), Some("m"));
    }

    #[test]
    fn binding_a_different_runtime_drops_the_session_model() {
        let mut state = EngineState::default();
        state.bind_runtime("rt-1", false);
        state.session_model = Some("m".into());
        state.bind_runtime("rt-1", false);
        assert_eq!(
            state.session_model.as_deref(),
            Some("m"),
            "same runtime keeps it"
        );
        state.bind_runtime("rt-2", false);
        assert_eq!(state.session_model, None);
    }

    #[test]
    fn model_label_unchanged_rules() {
        assert!(model_label_unchanged("a/b", "A/B"));
        assert!(model_label_unchanged("p/m", "m"));
        assert!(!model_label_unchanged("m", "p/m"));
        assert!(!model_label_unchanged("p/x", "m"));
    }
}

#[cfg(test)]
mod media_tests {
    use super::*;

    fn reducer_event(state: &mut EngineState, event: GatewayEvent) -> Vec<WriteAction> {
        reduce(state, &TimedEvent { seq: None, event })
    }

    #[test]
    fn replayed_agent_rows_resolve_media_and_keep_the_raw_store_text() {
        let message = Message::new(
            "m1".into(),
            "s1".into(),
            Role::Assistant,
            "Chart ready.\nMEDIA: /srv/out/chart.png".into(),
            0,
        );
        let row = RowView::from_message(&message);
        assert_eq!(row.raw, "Chart ready.");
        assert!(!row.text.contains("MEDIA"), "{}", row.text);
        assert_eq!(row.media.len(), 1);
        assert!(row.media[0].image);
        assert_eq!(message.content, "Chart ready.\nMEDIA: /srv/out/chart.png");
    }

    #[test]
    fn plain_agent_rows_carry_no_media() {
        let message = Message::new(
            "m2".into(),
            "s1".into(),
            Role::Assistant,
            "hi **there**".into(),
            0,
        );
        let row = RowView::from_message(&message);
        assert!(row.media.is_empty());
        assert_eq!(row.raw, "hi **there**");
    }

    #[test]
    fn live_complete_resolves_media_and_persists_the_directive() {
        let mut state = EngineState::default();
        reducer_event(&mut state, GatewayEvent::MessageStart);
        reducer_event(
            &mut state,
            GatewayEvent::Token {
                text: "Report:\nMEDIA: /srv/report.pdf\n".into(),
            },
        );
        // Streaming rows keep the raw text until sealed.
        assert!(state.rows.iter().all(|r| r.media.is_empty()));
        let writes = reducer_event(
            &mut state,
            GatewayEvent::MessageComplete {
                text: "Report:\nMEDIA: /srv/report.pdf\n".into(),
                reasoning: None,
                completion_id: Some("c9".into()),
                usage: None,
            },
        );
        let persisted = writes
            .iter()
            .find_map(|w| match w {
                WriteAction::Persist(m) if m.role == Role::Assistant => Some(m.clone()),
                _ => None,
            })
            .expect("agent row persists");
        assert!(persisted.content.contains("MEDIA: /srv/report.pdf"));
        let view = state.rows.iter().find(|r| r.key == "c9").expect("view row");
        assert_eq!(view.raw, "Report:");
        assert!(!view.text.contains("MEDIA"), "{}", view.text);
        assert_eq!(view.media.len(), 1);
        assert!(!view.media[0].image);
        assert_eq!(view.media[0].name, "report.pdf");
    }

    #[test]
    fn sealed_partials_resolve_media_when_the_turn_moves_on() {
        let mut state = EngineState::default();
        reducer_event(&mut state, GatewayEvent::MessageStart);
        reducer_event(
            &mut state,
            GatewayEvent::Token {
                text: "Here it is.\nMEDIA: /tmp/shot.png".into(),
            },
        );
        reducer_event(
            &mut state,
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("t1".into()),
                payload: json!({"command": "true"}),
            },
        );
        let sealed = state
            .rows
            .iter()
            .find(|r| r.kind == KIND_AGENT && r.raw == "Here it is.")
            .expect("sealed partial row");
        assert_eq!(sealed.media.len(), 1);
        assert_eq!(sealed.media[0].path, "/tmp/shot.png");
    }
}
