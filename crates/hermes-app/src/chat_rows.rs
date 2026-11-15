//! Transcript row view (card t_b6967cef split from `chat.rs`, no behaviour
//! change): the bridge-mirroring [`RowView`], the store-row builders that
//! fill it, and the presentation helpers (tool detail / image path, live
//! tail, MEDIA-aware agent rendering, HTML escaping).

use hermes_store::{Message, Role, ToolStatus};
use serde_json::Value;

use crate::chat_terminal::{self, TerminalView};
use crate::media::{self, MediaRef};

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
    /// Shell tool rows: the command block (commands with pipeline markers,
    /// full output, exit). `None` for every other row.
    pub terminal: Option<TerminalView>,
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
pub(crate) fn finish_agent_view(row: &mut RowView, plain: &str) {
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

/// One emoji per tool type (owner decision, card t_db4fd650): terminal 💻,
/// execute_code ▶️, read_file 📄, write/edit/patch ✏️, search 🔍, web 🌐,
/// everything else 🔧.
pub(crate) fn tool_emoji(name: &str) -> &'static str {
    if crate::chat_terminal::is_shell_tool(name) {
        return "💻";
    }
    match name {
        "terminal" => "💻",
        "execute_code" => "▶️",
        "read_file" => "📄",
        "write_file" | "edit_file" | "patch" => "✏️",
        "search_files" | "session_search" => "🔍",
        "web_search" | "web_extract" => "🌐",
        _ => "🔧",
    }
}

/// Tool-row header text: `<emoji> <name> · <status>`.
pub(crate) fn tool_text(name: &str, status: &str) -> String {
    format!("{} {name} · {status}", tool_emoji(name))
}

/// The tool name of a header built by [`tool_text`] (emoji and status
/// stripped); `None` for an empty name.
pub(crate) fn tool_name_of_text(text: &str) -> Option<&str> {
    let head = text.split(" · ").next().unwrap_or("").trim();
    let name = head.split_once(' ').map_or(head, |(_, n)| n).trim();
    (!name.is_empty()).then_some(name)
}

/// Result text of a finished non-shell tool row, from its stored payload JSON
/// (`raw`): a string `result`, or the `output` / `content` / `error` string of
/// an object `result`. Long output is cut at [`TOOL_RESULT_CAP`] characters
/// (the raw JSON toggle always shows the whole payload). "" when none.
pub(crate) fn tool_result_text(raw: &str) -> String {
    let Ok(payload) = serde_json::from_str::<Value>(raw) else {
        return String::new();
    };
    let result = payload.get("result");
    let text = match result {
        Some(Value::String(s)) => s.as_str(),
        Some(obj @ Value::Object(_)) => ["output", "content", "error"]
            .iter()
            .find_map(|key| obj.get(*key).and_then(Value::as_str))
            .unwrap_or(""),
        _ => "",
    };
    let trimmed = text.trim_end();
    if trimmed.chars().count() <= TOOL_RESULT_CAP {
        return trimmed.to_owned();
    }
    let mut cut: String = trimmed.chars().take(TOOL_RESULT_CAP).collect();
    cut.push_str("\n…");
    cut
}

/// Character cap for a tool row's result text in the transcript.
pub(crate) const TOOL_RESULT_CAP: usize = 4000;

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
        // Shell tool rows: the command block, from the stored payload (the
        // complete payload carries the command merged in, see `with_command`).
        let terminal = (kind == KIND_TOOL)
            .then(|| serde_json::from_str::<Value>(&message.content).ok())
            .flatten()
            .and_then(|v| chat_terminal::result_view(message.tool_name.as_deref(), &v));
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
            terminal,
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
            (tool_text(&name, &status), Vec::new())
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
            let name = tool_name_of_text(&r.text).unwrap_or("tool");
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
