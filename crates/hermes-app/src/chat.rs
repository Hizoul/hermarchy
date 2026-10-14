//! Chat engine + transcript reducer (card T8) — Qt-free logic, ported from
//! the mobile chat stack (traces in docs/protocol-notes.md § Chat streaming).
//!
//! Split (mirrors T7's connect.rs / qobjects.rs): everything here is plain
//! Rust + tokio; the QML bridge lives in [`crate::chat_bridge`]. The engine
//! owns one tokio runtime, the WS client handle (hermes-proto), both store
//! handles (hermes-store chat.db + profiles) and streams [`ChatSnapshot`]s
//! over a std mpsc that the bridge pump drains on the GUI thread.
//!
//! Pure logic is kept in free functions + [`EngineState`] methods so unit
//! tests drive the reducer without sockets or stores:
//! * [`render_agent_text`] — minimal markdown → RichText HTML (decision in
//!   protocol-notes: paragraph / bold / inline+block code; not monospaced —
//!   T10 owns the font token),
//! * [`is_interrupt_sentinel`] / [`normalize_gateway_notice`] — GatewayNotice
//!   ports (interrupt sentinels become SYSTEM notices, never assistant prose),
//! * [`strip_sealed_orphan_prefix`] — issue #842 (the complete payload repeats
//!   text already sealed at tool.start),
//! * [`EngineState::reduce`] — the event reducer (message/tool lifecycle,
//!   notices, resync) returning store write actions,
//! * [`canonical_message`] + [`EngineState::apply_canonical_history`] — the
//!   resume-result merge (canonical rows key as `rest-<storedId>-<rowId>`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::methods as rpc;
use hermes_proto::params::{
    DESKTOP_SESSION_SOURCE, PromptSubmitParams, SessionCorrectionParams, SessionCreateParams,
    SessionCreateResult, SessionEventsSinceParams, SessionEventsSinceResult, SessionInterruptParams,
    SessionInterruptResult, SessionCorrectionResult, SessionResumeParams, SessionResumeResult,
};
use hermes_proto::rest::{AuthMode, RestClient, RestError, ServerEndpoint};
use hermes_proto::ws::{
    CallbackSource, ConnectionStatus, Credential, CredentialError, CredentialSource, RpcCallError,
    WsClient, WsConfig, WsIncoming,
};
use hermes_store::{Message, Provenance, Role, SessionRecord, Store, ToolStatus, canonical_message_order};
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast, mpsc, watch};

// ── Transcript row view (bridge-mirroring types) ─────────────────────────────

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

/// One transcript row as the bridge model renders it. `text` is ALREADY
/// rendered for the view (RichText HTML for agent rows; escaped plain text
/// elsewhere; tool rows carry `name · status`). The plain (unrendered) text
/// lives only in the persisted [`Message`].
#[derive(Debug, Clone, PartialEq)]
pub struct RowView {
    pub id: String,
    pub kind: &'static str,
    pub text: String,
    pub status: &'static str,
}

impl RowView {
    fn from_message(message: &Message) -> RowView {
        let kind = match message.role {
            Role::User => KIND_USER,
            Role::Assistant => KIND_AGENT,
            Role::Tool => KIND_TOOL,
            Role::System => KIND_SYSTEM,
        };
        let text = render_row_text(message);
        let status = if message.is_streaming {
            STATUS_STREAMING
        } else {
            match message.tool_status {
                Some(ToolStatus::Running) => STATUS_RUNNING,
                Some(ToolStatus::Completed) => STATUS_COMPLETED,
                Some(ToolStatus::Failed) => STATUS_FAILED,
                None => "",
            }
        };
        RowView {
            id: message.id.clone(),
            kind,
            text,
            status,
        }
    }
}

/// Plain → rendered text per row kind (store content stays plain; the view
/// transform lives here so reloads re-render).
fn render_row_text(message: &Message) -> String {
    match message.role {
        Role::Agentless => unreachable!("matches below are total"),
        Role::Tool => {
            let name = message.tool_name.clone().unwrap_or_else(|| "tool".into());
            let status = message
                .tool_status
                .map(|s| s.as_str().to_ascii_lowercase())
                .unwrap_or_else(|| "done".into());
            format!("{name} · {status}")
        }
        _ => {
            if message.role == Role::Assistant {
                render_agent_text(&message.content)
            } else {
                escape_html(&message.content)
            }
        }
    }
}

// ── Pure presentation helpers ────────────────────────────────────────────────

/// Escape a plain string for Qt RichText consumption.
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

/// Minimal markdown → RichText-safe HTML (decision in protocol-notes):
/// fenced ``` blocks → `<pre>…</pre>` (unclosed fence streams as code),
/// paragraphs: lines escaped, `<br>` between lines, `**bold**` → `<b>…</b>`,
/// single-backtick `` `code` `` → `<code>…</code>`. No nesting support.
pub fn render_agent_text(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + 16);
    let mut in_code = false;
    let mut code_lines: Vec<String> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();

    let flush_paragraph = |out: &mut String, paragraph: &mut Vec<String>| {
        if paragraph.is_empty() {
            return;
        }
        let joined = paragraph.join("<br>");
        paragraph.clear();
        out.push_str("<p>");
        out.push_str(&joined);
        out.push_str("</p>");
    };

    for line in src.split('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_code {
                // Closing fence: emit the accumulated block (raw newlines).
                out.push_str("<pre>");
                out.push_str(&escape_html(&code_lines.join("\n")));
                out.push_str("</pre>");
                code_lines.clear();
            } else {
                flush_paragraph(&mut out, &mut paragraph);
            }
            in_code = !in_code;
            continue;
        }
        if in_code {
            code_lines.push(line.to_owned());
        } else {
            paragraph.push(render_inline(trimmed));
        }
    }
    if in_code && !code_lines.is_empty() {
        // Unclosed fence (streaming tail): still render as a code block.
        out.push_str("<pre>");
        out.push_str(&escape_html(&code_lines.join("\n")));
        out.push_str("</pre>");
    }
    if !in_code {
        flush_paragraph(&mut out, &mut paragraph);
    }
    out
}

/// One paragraph line: escape, then `**…**` and backtick segments. Splits on
/// the markers; even/odd alternation (segments never nest — documented).
fn render_inline(line: &str) -> String {
    fn alternate(line: &str, marker: char, wrap: (&str, &str)) -> String {
        let mut out = String::with_capacity(line.len());
        let mut bold = false;
        for segment in line.split(marker) {
            if bold {
                out.push_str(wrap.0);
                out.push_str(segment);
                out.push_str(wrap.1);
            } else {
                out.push_str(segment);
            }
            bold = !bold;
        }
        out
    }
    // Escape first (markers ` and * are not HTML-special and survive), then
    // the tags wrap the ESCAPED content.
    let escaped = escape_html(line);
    let bolded = alternate(&escaped, '*', ("<b>", "</b>"));
    let _ = alternate(&bolded, '`', ("<code>", "</code>"));
    alternate(&bolded, '`', ("<code>", "</code>"))
}

/// Gateway turn-outcome sentinels that arrive as assistant text but are
/// notices (mobile `GatewayNotice.kt` #1433): repetition-loop banner + the
/// `interrupt_text` / `close_interrupted_tool_sequence` closes.
pub const REPETITION_LOOP_INTERRUPTED: &str =
    "[the reply degenerated into a repetition loop and was interrupted]";

pub fn is_interrupt_sentinel(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed == REPETITION_LOOP_INTERRUPTED {
        return true;
    }
    // Operation interrupted. / Operation interrupted: <reason>. / … during retry (…).
    operation_interrupted_matches(trimmed)
}

fn operation_interrupted_matches(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("Operation interrupted") else {
        return false;
    };
    if !trimmed.contains('\n') {
        if rest == "." {
            return true;
        }
        let tail = if let Some(after_colon) = rest.strip_prefix(":") {
            let after_space = after_colon.strip_prefix(' ').unwrap_or(after_colon);
            if after_space.is_empty() {
                return false;
            }
            Some(after_space)
        } else if let Some(after_during) = rest.strip_prefix(" during") {
            let after_space = after_during.strip_prefix(' ').unwrap_or(after_during);
            if after_space.is_empty() {
                return false;
            }
            Some(after_space)
        } else if let Some(after_space) = rest.strip_prefix(' ') {
            // Legacy close in between the strict shapes: `Operation interrupted x.`
            Some(after_space)
        } else {
            Some(rest)
        };
        if let Some(tail) = tail {
            return tail.ends_with('.') && tail.len() > 1;
        }
    }
    false
}

/// Port of mobile `normalizedGatewayNotice`: an assistant row carrying an
/// interrupt sentinel becomes a SYSTEM notice row (the gateway persists the
/// interrupted turn's close as an assistant row that never has a canonical
/// position — rendering it as prose would jump it to the tail on merges).
pub fn normalize_gateway_notice(role: Role, content: &str) -> Role {
    if role == Role::Assistant && is_interrupt_sentinel(content) {
        Role::System
    } else {
        role
    }
}

/// Issue-#842 strip: `message.complete` carries the FULL final text, which
/// often repeats the interim narration already sealed into orphan bubbles at
/// each tool.start. Remove the concatenated sealed prefix when it matches.
pub fn strip_sealed_orphan_prefix(
    text: &str,
    sealed_contents: &[String],
) -> String {
    if sealed_contents.is_empty() {
        return text.to_owned();
    }
    let prefix = sealed_contents.join("");
    if prefix.is_empty() || !text.starts_with(&prefix) {
        return text.to_owned();
    }
    text.strip_prefix(&prefix).unwrap_or(text).to_owned()
}

/// Local row id minter: `m-<hex>` (time nanos + counter; ProfileStore::new_id
/// pattern, no uuid dependency).
pub fn new_row_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("m-{nanos:x}{seq:x}")
}

// ── Gateway event subset (mobile EventParser port for the reducer) ──────────

/// Typed subset of gateway push events the T8 reducer consumes (mobile
/// `EventParser.kt` branches for the traced types; anything else is None →
/// recorded as ignored in protocol-notes).
#[derive(Debug, Clone)]
pub enum GatewayEvent {
    MessageStart,
    Token { text: String },
    ReasoningDelta { text: String },
    ReasoningAvailable { text: Option<String> },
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
    StatusUpdate {
        kind: Option<String>,
        text: Option<String>,
    },
    GatewayError { message: Option<String> },
    SessionTitle { stored_id: String, title: String },
    ServerRequest { id: String, method: String },
}

fn payload_str(payload: Option<&Value>, key: &str) -> Option<String> {
    payload
        .and_then(|p| p.get(key))
        .and_then(Value::as_str)
        .map(|s| s.to_owned())
        .filter(|s| !s.is_empty())
}

/// Parse one push envelope into the reducer subset (mobile EventParser
/// semantics for the traced types; `message.delta` behaves like token).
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
        "message.complete" => {
            let payload = payload?;
            Some(GatewayEvent::MessageComplete {
                text: payload.get("text").and_then(Value::as_str).unwrap_or(""),
                reasoning: payload_str(payload, "reasoning"),
                completion_id: payload_str(payload, "completion_id"),
                usage: payload.get("usage").cloned(),
            })
        }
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
        _ => None,
    }
}

// ── Bridge snapshot types ────────────────────────────────────────────────────

/// One entry of the local session registry as the picker renders it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEntry {
    pub session_id: String,
    pub title: String,
}

/// Everything the Chat bridge renders, in one type. The engine emits this
/// after every processed batch (one per pump at 33 ms worst case).
#[derive(Debug, Clone)]
pub struct ChatSnapshot {
    pub rows: Vec<RowView>,
    /// A session is bound (created/resumed) in this run.
    pub active: bool,
    pub stored_id: String,
    pub title: String,
    /// Gateway state label: disconnected/connecting/connected/reconnecting/auth_expired.
    pub gateway_label: &'static str,
    /// The dashboard REST connection is usable (composer enabled).
    pub can_submit: bool,
    pub turning: bool,
    /// Transient live status (compaction), cleared by "ready"/turn events.
    pub status_label: String,
    pub error: String,
    pub sessions: Vec<SessionEntry>,
}

impl ChatSnapshot {
    fn empty() -> ChatSnapshot {
        ChatSnapshot {
            rows: Vec::new(),
            active: false,
            stored_id: String::new(),
            title: String::new(),
            gateway_label: "disconnected",
            can_submit: false,
            turning: false,
            status_label: String::new(),
            error: String::new(),
            sessions: Vec::new(),
        }
    }
}

// ── Engine ops (GUI thread → engine) ────────────────────────────────────────

#[derive(Debug)]
pub enum ChatOp {
    /// Attach the chat engine to a saved connection profile (id — secrets
    /// are read from the store, never passed through QML).
    Activate { profile_id: String },
    /// Composer send (validation done by the bridge on GUI thread).
    Send { text: String },
    Interrupt,
    NewSession,
    /// Session switch / restore (stored id).
    ResumeSession { session_id: String },
    /// (Re)load the registry from the store.
    ReloadSessions,
    /// --chatsmoke: canned gateway, in-memory only.
    StartFixture,
}

// ── Reducer state ────────────────────────────────────────────────────────────

/// What the reducer produced for the store (ordered; the engine applies
/// sequentially to keep rows consistent with the transcript).
#[derive(Debug)]
pub enum WriteAction {
    Persist(Message),
    /// Delete a superseded live row (never confirmed = rest_id NULL).
    DeleteLiveRow(String),
    UpsertSession(SessionRecord),
}

/// Reducer-owned state: session binding + transcript + turn state.
#[derive(Debug, Default)]
pub struct EngineState {
    pub stored_id: String,
    pub runtime_id: String,
    pub runtime_stale: bool,
    pub title: String,
    /// Transcript == store-mirror (rows in store order after Reset loads).
    pub rows: Vec<RowView>,
    /// Id of the OPEN streaming row while a turn streams (mobile
    /// streamingMessage semantics).
    pub streaming: Option<RowRef>,
    /// Shared reasoning buffer of the current turn (mobile shared reasoning
    /// text; survives across tool calls, cleared by message.start).
    pub reasoning: String,
    /// Ids of sealed orphan bubbles this turn (strip input).
    pub sealed_orphans: Vec<String>,
    /// Notice dedupe within the current turn (mobile turnStart check).
    pub turn_notice_keys: Vec<String>,
    /// Live status label (compaction).
    pub status_label: String,
    /// Error surface (last gateway / engine error).
    pub error: String,
    pub error_auth_stale: bool,
    /// Process-lifetime seq watermark per stored session id (backfill input).
    pub seen_seqs: HashMap<String, i64>,
    pub epoch: Option<String>,
}

/// The open streaming row's persisted-relevant fields (kept on RowView + its
/// completion id once final). Only identity survives.
#[derive(Debug, Clone, PartialEq)]
pub struct RowRef {
    pub id: String,
}

impl EngineState {
    /// Session filter (mobile isCurrentSession): blank envelope session ids
    /// pass; bound events for the current runtime pass; everything else
    /// drops.
    fn accepts(&self, session_id: Option<&str>, runtime: &str) -> bool {
        match session_id {
            Some(sid) if !sid.is_empty() => runtime.is_empty() || sid == runtime,
            _ => true,
        }
    }

    fn row_by_id(&self, id: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.id == id)
    }

    fn append_row(&mut self, row: RowView) {
        self.rows.push(row);
    }

    fn streaming_row(&self) -> Option<&RowView> {
        let id = self.streaming.as_ref()?.id.clone();
        let idx = self.row_by_id(&id)?;
        self.rows.get(idx)
    }

    /// Finalize the streaming row in place (status → done) and drop the
    /// streaming pointer. Returns the row's id when one was open.
    fn seal_streaming(&mut self, persist: &mut Vec<WriteAction), stored_id: &str, timestamp: i64) -> Option<String> {
        let row_ref = self.streaming.take()?;
        let Some(idx) = self.row_by_id(&row_ref.id) else {
            return Some(row_ref.id);
        };
        let row = self.rows[idx].clone();
        self.rows[idx].status = "";
        // Persist the sealed partial as the finalized assistant row.
        let completion = self.pending_completion.take().unwrap_or_else(|| {
            // Mobile: mint one client-side when the event had none.
            String::new()
        });
        let message = Message {
            id: row.id.clone(),
            session_id: stored_id.to_owned(),
            role: Role::Assistant,
            content: row.text.clone(),
            reasoning_text: self.reasoning.clone(),
            timestamp,
            is_streaming: false,
            completion_id: if completion.is_empty() { None } else { Some(completion) },
            ..Message::new(row.id.clone(), stored_id.to_owned(), Role::Assistant, row.text.clone(), timestamp)
        };
        persist.push(WriteAction::Persist(message));
        Some(row.id)
    }
}