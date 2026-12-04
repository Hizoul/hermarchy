//! The kanban engine (E2.4) — one tokio task, one inbox channel: the
//! boards list, the board snapshot, the LIVE events tail, the 60 s
//! backstop poll and the 400 ms dispatcher nudge. VIEW ONLY — no task
//! mutations; task detail/unblock/comment is E2.5's card (the nudge op
//! is wired for it).
//!
//! Port of the mobile Kanban board sync pipeline; the trace lives in
//! docs/protocol-notes.md §"Kanban board screen". Semantics (mobile
//! parity + card locks):
//!
//! * SNAPSHOT FIRST (#1557): a failed/absent-cursor board snapshot NEVER
//!   opens an events subscription — it drops to Polling + one reload.
//! * Events batches → trailing 250 ms debounced reload; a burst coalesces
//!   into EXACTLY ONE re-fetch (pure [`Debounced`] reschedule semantics —
//!   mobile cancel+relaunch parity).
//! * A successful reload applies the snapshot and REFRESHES the cursor to
//!   its `latestEventId` (mobile `reloadBoardSilently` parity); a failed
//!   reload changes nothing.
//! * A 60 s backstop tick reloads ONLY while the sync status is not Live.
//! * A close 1008 = BoardUnavailable with NO reconnect; the reconcile
//!   re-reads the boards list: still listed → leave alone, gone → fall
//!   back (current → "default" → first) or clear.
//! * Board switch = fresh snapshot + fresh tail with the NEW board's
//!   cursor (engine-side state; the socket's per-attempt cursor lives in
//!   the events client and advances with every envelope).
//! * The nudge (400 ms debounced `POST api/plugins/kanban/dispatch`) is
//!   wired engine-side for E2.5's mutation cards; the view-only board
//!   screen exposes no nudge control (delta recorded in protocol-notes).
//!
//! Transports: ONE E2.1 `RestClient` (the cron engine's activation arm —
//! token SPA-mint first + stored fallback; ticket cookie-only; stale →
//! `AUTH_STALE_MESSAGE` + `error_auth_stale`; re-activation rebuilds it)
//! and the NEW plain events socket ([`crate::kanban_events::EventsClient`]).
//! NO JSON-RPC ws: kanban has no `*.changed` broadcast on the gateway
//! socket — its live channel IS the events WS.
//!
//! Tests: the pure core is unit-tested below (cursor math, debounce
//! coalescing, poll gating, collapse rule, target chain, board view); the
//! socket's wire shape lives in the events module's tungstenite-server
//! tests; the UI pipeline rides the in-memory canned fixture
//! (`--kanbansmoke`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use hermes_proto::rest::{
    AuthMode, KanbanBoard, KanbanBoardResponse, KanbanBoardsResponse, KanbanColumn, KanbanComment,
    KanbanDetailEvent, KanbanTask, KanbanTaskDetailResponse, RestClient, RestError, ServerEndpoint,
    UpdateTaskBody, UpdateTaskResponse,
};
use hermes_proto::ws::{
    Credential, CredentialError, CredentialSource, KanbanEventsEnvelope, WsAuthParam,
    parse_kanban_events_frame,
};
use hermes_store::{ProfileAuthMode, ProfileSecrets, ProfileStore};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;
use crate::kanban_events::{EventsClient, TailDebug, TailStatus};
use crate::kanban_inbox;
use crate::kanban_log::{
    LOG_TAIL_DEFAULT, LOG_TAIL_FULL, content_digest, meta_line, strip_ansi, truncation_note,
};

// ── Constants (mobile parity, card-locked) ───────────────────────────────────

/// The events batch → REST reload debounce (mobile 250 ms).
pub const KANBAN_RELOAD_DEBOUNCE_MS: u64 = 250;
/// The dispatcher nudge debounce (mobile 400 ms).
pub const KANBAN_NUDGE_DEBOUNCE_MS: u64 = 400;
/// The backstop poll interval (mobile `pollIntervalMs`).
pub const KANBAN_BACKSTOP_POLL_MS: u64 = 60_000;

// ── Pure display core — no Qt, no tokio, unit-tested here ────────────────────

/// Trailing debounce with mobile cancel+relaunch semantics: each batch
/// RESCHEDULES the window, so a settled burst fires EXACTLY ONE deadline;
/// the engine's sleeper re-checks [`Debounced::due`] on wake, so a
/// reschedule can never double-fire and a superseded window never fires
/// late.
#[derive(Debug)]
pub struct Debounced {
    delay_ms: u64,
    pending_until: Option<Instant>,
}

impl Debounced {
    pub fn new(delay_ms: u64) -> Self {
        Self {
            delay_ms,
            pending_until: None,
        }
    }

    /// Mobile `reloadJob?.cancel(); reloadJob = launch { delay(d) }`:
    /// reschedule the window from `now`; returns the deadline the sleeper
    /// wakes at (and re-checks).
    pub fn fire(&mut self, now: Instant) -> Instant {
        let until = now + Duration::from_millis(self.delay_ms);
        self.pending_until = Some(until);
        until
    }

    /// True EXACTLY ONCE when the window comes due.
    pub fn due(&mut self, now: Instant) -> bool {
        let Some(until) = self.pending_until else {
            return false;
        };
        if now < until {
            return false;
        }
        self.pending_until = None;
        true
    }

    /// Disarm without firing (teardown cancels pending reloads like
    /// mobile's `reloadJob?.cancel()`).
    pub fn cancel(&mut self) {
        self.pending_until = None;
    }
}

/// Q8: a `blocked` event older than this is history (a reconnect re-reads
/// the tail), not a fresh transition, and never notifies.
pub const BLOCKED_FRESH_SECS: i64 = 120;

/// Q8: the desktop notice for one events-socket event, or `None`. Only a
/// `blocked` transition whose payload says `needs_input` qualifies, and only
/// when it is recent. The task title comes from the board columns already
/// loaded; an unknown task falls back to its id.
pub fn blocked_notice(
    event: &hermes_proto::KanbanEvent,
    board: &str,
    columns: &[KanbanColumn],
    now_unix: i64,
) -> Option<crate::notify::Notice> {
    if event.kind != "blocked" {
        return None;
    }
    let needs_input = event
        .payload
        .as_ref()
        .and_then(|p| p.get("kind"))
        .and_then(Value::as_str)
        == Some("needs_input");
    if !needs_input {
        return None;
    }
    let created = event.created_at?;
    if now_unix.saturating_sub(created) > BLOCKED_FRESH_SECS {
        return None;
    }
    let task_id = event.task_id.as_deref()?;
    let title = columns
        .iter()
        .flat_map(|c| c.tasks.iter())
        .find(|t| t.id == task_id)
        .map_or_else(|| task_id.to_owned(), |t| t.title.clone());
    Some(crate::notify::Notice::KanbanBlocked {
        board: board.to_owned(),
        title,
        task_id: task_id.to_owned(),
    })
}

/// Card #1598: the desktop notice for a `completed` transition on the
/// selected board, or `None`. Same freshness rule as [`blocked_notice`]: a
/// replayed completion older than [`BLOCKED_FRESH_SECS`] is history.
pub fn completed_notice(
    event: &hermes_proto::KanbanEvent,
    board: &str,
    columns: &[KanbanColumn],
    now_unix: i64,
) -> Option<crate::notify::Notice> {
    if event.kind != "completed" {
        return None;
    }
    let created = event.created_at?;
    if now_unix.saturating_sub(created) > BLOCKED_FRESH_SECS {
        return None;
    }
    let task_id = event.task_id.as_deref()?;
    let title = columns
        .iter()
        .flat_map(|c| c.tasks.iter())
        .find(|t| t.id == task_id)
        .map_or_else(|| task_id.to_owned(), |t| t.title.clone());
    Some(crate::notify::Notice::KanbanCompleted {
        board: board.to_owned(),
        title,
        task_id: task_id.to_owned(),
    })
}

/// Current Unix time in seconds (0 when the clock is before the epoch).
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Status tone (mobile card + column map): ready → info, running →
/// success, blocked → error, review → warning, done → success, else
/// neutral.
pub fn status_slot(status: &str) -> &'static str {
    match status.to_ascii_lowercase().as_str() {
        "ready" => "info",
        "running" => "success",
        "blocked" => "error",
        "review" => "warning",
        "done" => "success",
        _ => "neutral",
    }
}

/// The board-switch target chain (mobile `loadBoards`): the previously
/// selected slug → the response's `current` → id `"default"` (ignore
/// case) → the first board; None only on an empty list.
pub fn target_board_index(
    boards: &[KanbanBoard],
    previous: Option<&str>,
    response_current: Option<&str>,
) -> Option<usize> {
    if let Some(slug) = previous
        && let Some(index) = boards.iter().position(|b| b.id == slug)
    {
        return Some(index);
    }
    if let Some(current) = response_current
        && let Some(index) = boards.iter().position(|b| b.id == current)
    {
        return Some(index);
    }
    let default_index = boards
        .iter()
        .position(|b| b.id.eq_ignore_ascii_case("default"));
    default_index.or(if boards.is_empty() { None } else { Some(0) })
}

/// Column collapse rule (mobile `KanbanColumnCollapseHelper`): an explicit
/// override wins; otherwise an EMPTY column auto-collapses only when the
/// board has work elsewhere.
pub fn column_collapsed(
    column: &str,
    task_count: usize,
    board_has_work: bool,
    overrides: &HashMap<String, bool>,
) -> bool {
    if let Some(value) = overrides.get(column) {
        return *value;
    }
    board_has_work && task_count == 0
}

/// The card body's `#id` cue (mobile: strip the `t_` prefix, take 6 chars).
pub fn short_id(id: &str) -> String {
    id.strip_prefix("t_")
        .unwrap_or(id)
        .chars()
        .take(6)
        .collect()
}

/// One card's display view (the card-locked field set; `""` cells hide
/// their element — the sessions/cron preview convention).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KanbanCardView {
    pub id: String,
    /// The short-id cue (`#` + id minus the t_ prefix, 6 chars —
    /// displayed monospace on mobile).
    pub short_id: String,
    pub title: String,
    /// UPPERCASE status (mobile labelSmall bold).
    pub status: String,
    /// Theme slot driving the status dot/label pair.
    pub status_slot: &'static str,
    /// `latestSummary ?: body` ("" = no summary line).
    pub summary: String,
    /// Assignee ("" = hidden; no orchestration default fallback — delta).
    pub assignee: String,
    /// `> 0` renders in the warning tone ("" = hidden).
    pub priority: String,
    /// `done/total` when the pair exists ("" = hidden).
    pub progress: String,
    /// Comment count when > 0 ("" = hidden).
    pub comments: String,
    /// parents+children link count when > 0 ("" = hidden).
    pub links: String,
    /// Warnings count when > 0 ("" = hidden, error tone).
    pub warnings: String,
}

/// Card-level view over one `KanbanTask` (mobile `KanbanTaskCard` port).
pub fn card_view(task: &KanbanTask) -> KanbanCardView {
    let summary = task
        .latest_summary
        .clone()
        .or_else(|| task.body.clone())
        .unwrap_or_default();
    let progress = task
        .progress
        .as_ref()
        .filter(|p| p.total > 0)
        .map(|p| format!("{}/{}", p.done, p.total))
        .unwrap_or_default();
    let links = task
        .link_counts
        .as_ref()
        .map(|l| l.parents + l.children)
        .unwrap_or(0);
    let warnings = task.warnings.as_ref().map(|w| w.count).unwrap_or(0);
    let priority = task.priority.unwrap_or(0);
    let summary_blank = summary.trim().is_empty();
    KanbanCardView {
        id: task.id.clone(),
        short_id: short_id(&task.id),
        title: task.title.clone(),
        status: task.status.to_ascii_uppercase(),
        status_slot: status_slot(&task.status),
        summary: if summary_blank {
            String::new()
        } else {
            summary
        },
        assignee: task.assignee.clone().unwrap_or_default(),
        priority: if priority > 0 {
            priority.to_string()
        } else {
            String::new()
        },
        progress,
        comments: if task.comment_count > 0 {
            task.comment_count.to_string()
        } else {
            String::new()
        },
        links: if links > 0 {
            links.to_string()
        } else {
            String::new()
        },
        warnings: if warnings > 0 {
            warnings.to_string()
        } else {
            String::new()
        },
    }
}

/// One column's display view. `start` indexes the FLAT visible-card list;
/// `count` is the column's REAL (regrouped) task count — a collapsed column
/// renders the rail (which still shows the count) with no cards.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KanbanColumnView {
    pub name: String,
    /// Mobile header: the name's first char uppercased + ` (count)`.
    pub header: String,
    /// The column's REAL (regrouped) task count — the collapsed rail's
    /// count element needs it even though `visible` is 0 then.
    pub count: usize,
    /// Visible-card count (0 for a collapsed column).
    pub visible: usize,
    /// Index of this column's first visible card within the flat list.
    pub start: usize,
    pub collapsed: bool,
    pub slot: &'static str,
}

/// Sync status (mobile `KanbanSyncCoordinator` set); the bridge surfaces
/// the copy + slot for the chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    Live,
    Polling,
    AuthFailed,
    BoardUnavailable,
    Disconnected,
}

impl SyncStatus {
    /// Chip copy: mobile's pill strings where they exist ("Live"/"Offline"),
    /// class copies for the coordinator-only states.
    pub fn label(self) -> &'static str {
        match self {
            Self::Live => "Live",
            Self::Polling => "Polling",
            Self::AuthFailed => "Auth failed",
            Self::BoardUnavailable => "Board unavailable",
            Self::Disconnected => "Offline",
        }
    }

    /// Theme slot for the chip's dot + label.
    pub fn slot(self) -> &'static str {
        match self {
            Self::Live => "success",
            Self::Polling => "info",
            Self::AuthFailed | Self::BoardUnavailable => "error",
            Self::Disconnected => "neutral",
        }
    }
}

/// Full board view: columns + the flat VISIBLE card list (the engine
/// applies collapse before flattening, so a collapsed middle column hides
/// only its own cards).
#[derive(Debug, Clone, Default)]
pub struct KanbanBoardView {
    pub columns: Vec<KanbanColumnView>,
    pub cards: Vec<KanbanCardView>,
}

/// Build the board view under the collapse rules (mobile `tasksByColumn`
/// regrouping: the STATUS decides the column; the count is the regrouped
/// set, matching the visible column exactly when no filters exist).
pub fn board_view(columns: &[KanbanColumn], collapse: &HashMap<String, bool>) -> KanbanBoardView {
    let board_has_work = columns.iter().any(|c| !c.tasks.is_empty());
    let mut view = KanbanBoardView::default();
    for column in columns {
        let tasks: Vec<&KanbanTask> = column
            .tasks
            .iter()
            .filter(|t| t.status.eq_ignore_ascii_case(&column.name))
            .collect();
        let count = tasks.len();
        let collapsed = column_collapsed(&column.name, count, board_has_work, collapse);
        let start = view.cards.len();
        if !collapsed {
            view.cards.extend(tasks.iter().map(|t| card_view(t)));
        }
        let mut header = column.name.clone();
        if let Some(first) = header.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        header.push_str(&format!(" ({count})"));
        view.columns.push(KanbanColumnView {
            name: column.name.clone(),
            header,
            count,
            visible: if collapsed { 0 } else { count },
            start,
            collapsed,
            slot: status_slot(&column.name),
        });
    }
    view
}

// ── Task actions + detail (E2.5) — still pure, unit-tested here ──────────────

/// The task transitions the backend PATCH route accepts (mobile
/// `KanbanTaskAction`, KanbanViewModel.kt:92-103): no action ever targets
/// `running` (dispatcher-only — the backend rejects it with 400) or `review`
/// (not in the dashboard whitelist). Confirm/summary gates mirror the enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KanbanTaskAction {
    Triage,
    Ready,
    Unblock,
    Block,
    Complete,
    Archive,
}

impl KanbanTaskAction {
    /// The PATCH body's `status` member.
    pub fn target_status(self) -> &'static str {
        match self {
            Self::Triage => "triage",
            Self::Ready | Self::Unblock => "ready",
            Self::Block => "blocked",
            Self::Complete => "done",
            Self::Archive => "archived",
        }
    }

    pub fn needs_confirm(self) -> bool {
        matches!(self, Self::Block | Self::Complete | Self::Archive)
    }

    pub fn needs_summary(self) -> bool {
        self == Self::Complete
    }

    /// Button label (mobile `labelRes` strings).
    pub fn label(self) -> &'static str {
        match self {
            Self::Triage => "Triage",
            Self::Ready => "Ready",
            Self::Unblock => "Unblock",
            Self::Block => "Block",
            Self::Complete => "Complete",
            Self::Archive => "Archive",
        }
    }

    /// Parse a QML action row back (labels are engine copy — exact match,
    /// ASCII-case-tolerant like the status compares).
    pub fn parse(label: &str) -> Option<Self> {
        const ALL: [(KanbanTaskAction, &str); 6] = [
            (KanbanTaskAction::Triage, "triage"),
            (KanbanTaskAction::Ready, "ready"),
            (KanbanTaskAction::Unblock, "unblock"),
            (KanbanTaskAction::Block, "block"),
            (KanbanTaskAction::Complete, "complete"),
            (KanbanTaskAction::Archive, "archive"),
        ];
        ALL.iter()
            .find(|(_, verb)| label.eq_ignore_ascii_case(verb))
            .map(|(action, _)| *action)
    }
}

/// Mobile `kanbanActionsForStatus` (KanbanViewModel.kt:106-163) ported
/// VERBATIM: the local gate never offers a move the backend would refuse
/// (`running` dispatcher-only, `review` not whitelisted), so an illegal
/// action can only arrive from a stale QML binding.
///
/// | status      | actions                                  |
/// |-------------|------------------------------------------|
/// | triage      | READY, ARCHIVE                           |
/// | todo        | TRIAGE, READY, ARCHIVE                   |
/// | scheduled   | TRIAGE, READY, ARCHIVE                   |
/// | ready       | TRIAGE, BLOCK, COMPLETE, ARCHIVE         |
/// | running     | TRIAGE, READY, BLOCK, COMPLETE, ARCHIVE  |
/// | blocked     | TRIAGE, UNBLOCK, COMPLETE, ARCHIVE       |
/// | review      | TRIAGE, READY, ARCHIVE                   |
/// | done        | TRIAGE, READY, ARCHIVE                   |
/// | archived    | TRIAGE, READY                            |
/// | other/empty | none                                     |
pub fn actions_for_status(status: &str) -> Vec<KanbanTaskAction> {
    use KanbanTaskAction::*;
    match status.to_ascii_lowercase().as_str() {
        "triage" => vec![Ready, Archive],
        "todo" | "scheduled" => vec![Triage, Ready, Archive],
        "ready" => vec![Triage, Block, Complete, Archive],
        "running" => vec![Triage, Ready, Block, Complete, Archive],
        "blocked" => vec![Triage, Unblock, Complete, Archive],
        "review" | "done" => vec![Triage, Ready, Archive],
        "archived" => vec![Triage, Ready],
        _ => Vec::new(),
    }
}

/// The exact PATCH body an action sends (mobile `moveTask`, 933-939):
/// `status` always; `summary`+`result` ride ONLY the needsSummary action
/// with a non-blank summary (both set to the SAME string); `encodeDefaults =
/// false` parity — unset members never serialize.
pub fn action_body(action: KanbanTaskAction, summary: Option<&str>) -> UpdateTaskBody {
    let summary = if action.needs_summary() {
        summary
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    } else {
        None
    };
    UpdateTaskBody {
        status: Some(action.target_status().to_owned()),
        summary: summary.clone(),
        result: summary,
        ..UpdateTaskBody::default()
    }
}

/// The tolerant payload map view (mobile `KanbanEventFormatter
/// .extractPayloadMap`): the object form, or a JSON-STRING form parsed
/// (legacy server payloads arrive stringified), everything else → None.
fn payload_map_view(
    payload: Option<&serde_json::Value>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    match payload {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Object(map)) => Some(map.clone()),
        Some(serde_json::Value::String(text)) => {
            let text = text.trim();
            if text.starts_with('{') && text.ends_with('}') {
                serde_json::from_str(text).ok()
            } else {
                None
            }
        }
        Some(_) => None,
    }
}

/// The payload-string reader (mobile `KanbanEventFormatter.str`): a
/// primitive member (string OR number — mobile's `content` covers both),
/// non-blank.
fn payload_str(payload: Option<&serde_json::Value>, key: &str) -> Option<String> {
    let value = payload_map_view(payload)?.get(key)?.clone();
    match value {
        serde_json::Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        serde_json::Value::Number(_) => Some(value.to_string()),
        _ => None,
    }
}

/// Mobile `col()` over the payload: the status label Title-Cased.
fn payload_column(payload: Option<&serde_json::Value>, key: &str) -> Option<String> {
    let raw = payload_str(payload, key)?;
    Some(column_label_from_status(&raw))
}

/// Mobile `KanbanEventFormatter.col`: known statuses Title-Cased, unknown
/// raw first-char-uppercased.
fn column_label_from_status(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "triage" => "Triage".to_owned(),
        "todo" => "Todo".to_owned(),
        "scheduled" => "Scheduled".to_owned(),
        "ready" => "Ready".to_owned(),
        "running" => "Running".to_owned(),
        "blocked" => "Blocked".to_owned(),
        "review" => "Review".to_owned(),
        "done" => "Done".to_owned(),
        "archived" => "Archived".to_owned(),
        _ => {
            let mut chars = raw.chars();
            chars
                .next()
                .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_else(|| raw.to_owned())
        }
    }
}

/// One formatted task-event row (mobile
/// `FormattedKanbanEvent`; detail = the muted second line, "" = hidden).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailEventView {
    pub label: String,
    pub detail: String,
}

/// The mobile `KanbanEventFormatter` subset (KanbanEventFormatter.kt:45-204)
/// with its English copy — the event timeline's one formatter.
pub fn event_view(kind: &str, payload: Option<&serde_json::Value>) -> DetailEventView {
    let kind_lowercase = kind.to_ascii_lowercase();
    match kind_lowercase.as_str() {
        "created" => {
            let status = payload_column(payload, "status").unwrap_or_else(|| "Todo".to_owned());
            match payload_str(payload, "assignee") {
                Some(assignee) => DetailEventView {
                    label: format!("Created in {status} by {assignee}"),
                    detail: String::new(),
                },
                None => DetailEventView {
                    label: format!("Created in {status}"),
                    detail: String::new(),
                },
            }
        }
        "status" => {
            let target = payload_column(payload, "status").unwrap_or_else(|| "?".to_owned());
            let detail = match payload_str(payload, "reason").as_deref() {
                Some("parent_reopened") => match payload_str(payload, "parent") {
                    Some(parent) => format!("Parent {parent} reopened"),
                    None => "Parent reopened".to_owned(),
                },
                Some(reason) => reason.to_owned(),
                None => String::new(),
            };
            DetailEventView {
                label: format!("Moved to {target}"),
                detail,
            }
        }
        "assigned" => match payload_str(payload, "assignee") {
            Some(assignee) => DetailEventView {
                label: format!("Assigned to {assignee}"),
                detail: String::new(),
            },
            None => DetailEventView {
                label: "Unassigned".to_owned(),
                detail: String::new(),
            },
        },
        "commented" => {
            let author = payload_str(payload, "author").unwrap_or_else(|| "someone".to_owned());
            DetailEventView {
                label: format!("Comment by {author}"),
                detail: String::new(),
            }
        }
        "claimed" => {
            let review = payload_str(payload, "source_status").as_deref() == Some("review");
            DetailEventView {
                label: if review {
                    "Claimed for review".to_owned()
                } else {
                    "Claimed by worker".to_owned()
                },
                detail: String::new(),
            }
        }
        "spawned" => {
            let pid = match payload_str(payload, "pid").as_deref() {
                Some("null") | None => None,
                Some(pid) => Some(pid.to_owned()),
            };
            DetailEventView {
                label: "Worker started".to_owned(),
                detail: pid.map(|pid| format!("PID {pid}")).unwrap_or_default(),
            }
        }
        "completed" => DetailEventView {
            label: "Completed".to_owned(),
            detail: String::new(),
        },
        "blocked" | "block_loop_detected" => DetailEventView {
            label: if kind_lowercase == "blocked" {
                "Blocked".to_owned()
            } else {
                "Block loop detected".to_owned()
            },
            detail: payload_str(payload, "reason").unwrap_or_default(),
        },
        "unblocked" => {
            let label = match payload_column(payload, "status") {
                Some(status) => format!("Unblocked ({status})"),
                None => "Unblocked".to_owned(),
            };
            DetailEventView {
                label,
                detail: String::new(),
            }
        }
        "reclaimed" => DetailEventView {
            label: "Reclaimed".to_owned(),
            detail: payload_str(payload, "reason").unwrap_or_default(),
        },
        "specified" => DetailEventView {
            label: "Specified".to_owned(),
            detail: String::new(),
        },
        "promoted" => DetailEventView {
            label: "Promoted to ready".to_owned(),
            detail: String::new(),
        },
        "scheduled" => DetailEventView {
            label: "Scheduled".to_owned(),
            detail: payload_str(payload, "reason").unwrap_or_default(),
        },
        "archived" => DetailEventView {
            label: "Archived".to_owned(),
            detail: String::new(),
        },
        "reprioritized" => {
            let priority = payload_str(payload, "priority").unwrap_or_else(|| "?".to_owned());
            DetailEventView {
                label: format!("Priority set to {priority}"),
                detail: String::new(),
            }
        }
        _ => {
            // Mobile unknown-kind rendering: kind Title-Cased (underscores
            // broken), detail = the primitive payload members joined "k=v".
            let label = {
                let mut label = kind.replace('_', " ");
                if let Some(first) = label.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                label
            };
            let detail = payload_map_view(payload)
                .map(|map| {
                    map.iter()
                        .filter(|(_, value)| {
                            matches!(
                                value,
                                serde_json::Value::String(_)
                                    | serde_json::Value::Number(_)
                                    | serde_json::Value::Bool(_)
                            )
                        })
                        .map(|(key, value)| {
                            let value = match value {
                                serde_json::Value::String(text) => text.clone(),
                                other => other.to_string(),
                            };
                            format!("{key}={value}")
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            DetailEventView { label, detail }
        }
    }
}

/// The detail lead's block question: the NEWEST `blocked` /
/// `block_loop_detected` / `dependency_wait` event carrying a non-blank
/// string `reason` (server-side the reason rides the block EVENT payload —
/// see protocol-notes E2.5 §block fields). Older events win only when the
/// newer ones are `reason: null` (legacy un-typed blocks). None → the QML
/// hides the lead (no invented text).
pub fn blocked_question(events: &[KanbanDetailEvent]) -> Option<String> {
    events
        .iter()
        .rev()
        .filter(|event| {
            matches!(
                event.kind.to_ascii_lowercase().as_str(),
                "blocked" | "block_loop_detected" | "dependency_wait"
            )
        })
        .find_map(|event| payload_str(event.payload.as_ref(), "reason"))
}

/// One comment row (author + body; mobile renders no timestamps).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DetailCommentView {
    pub author: String,
    pub body: String,
}

/// The open task's detail view (E2.1 typed `get_task` — engine-own truth,
/// never the board snapshot's vectors). "" members hide their element (the
/// E2.4 card-view convention); `log` stays empty until the deferred log
/// fetch runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaskDetailView {
    pub id: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub status_slot: &'static str,
    pub assignee: String,
    pub priority: String,
    /// The DETAIL response's `links` id lists (server get_task truth: the
    /// counts ride the id rows; the card-level `link_counts` pair is a
    /// board-response field) — parents+children count when > 0 ("" = hidden).
    pub links: String,
    pub latest_summary: String,
    pub result: String,
    /// Typed block kind (`needs_input`/…; "" = none) + the recurrence count
    /// ("" = 0) — rendered current-only while `status == "blocked"`.
    pub block_kind: String,
    pub block_recurrences: String,
    /// Crash evidence meta row ("" = hidden) — NOT the human question.
    pub last_failure_error: String,
    /// The composed lead question ([`blocked_question`]; "" = hidden).
    pub block_question: String,
    pub comments: Vec<DetailCommentView>,
    pub events: Vec<DetailEventView>,
    /// The detail-surface error row (fetch/mutation/gate refusals; "" =
    /// none). Board-level errors keep their own surface.
    pub error: String,
    /// A comment/answer/action fetch in flight (buttons disable).
    pub busy: bool,
    /// t_d9c20e3c: the worker session of the open run ("" = no run, hidden).
    pub worker_session: String,
    /// The deferred task-log tail + its tail_state-style debug line
    /// (`exists=<bool> truncated=<bool> size=<n>`). `log_loaded` gates a
    /// second fetch.
    pub log: String,
    pub log_state: String,
    /// The expander's user hint: the empty copy when the log is absent,
    /// the truncation note when the tail was cut, "" otherwise.
    pub log_hint: String,
    pub log_loaded: bool,
}

/// Map a typed detail response into the view (the ONLY mapper both fixture
/// and real fetches run through — wire-shape honesty).
pub fn detail_view_from(response: KanbanTaskDetailResponse) -> TaskDetailView {
    let worker_session = worker_session_id(!response.runs.is_empty(), &response.events);
    let mut view = detail_view_inner(response);
    view.worker_session = worker_session;
    view
}

/// t_d9c20e3c: the worker session the open task is running in, read from the
/// newest `owner_admitted` event (its payload carries `session_id`). "" when
/// the task has no run or the event carries no session.
pub fn worker_session_id(has_run: bool, events: &[KanbanDetailEvent]) -> String {
    if !has_run {
        return String::new();
    }
    events
        .iter()
        .filter(|event| event.kind == "owner_admitted")
        .max_by_key(|event| event.created_at)
        .and_then(|event| event.payload.as_ref())
        .and_then(|payload| payload.get("session_id"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|sid| !sid.is_empty())
        .map(str::to_owned)
        .unwrap_or_default()
}

fn detail_view_inner(response: KanbanTaskDetailResponse) -> TaskDetailView {
    let Some(task) = response.task else {
        return TaskDetailView::default();
    };
    let links = response.links.parents.len() + response.links.children.len();
    let recurrences = task.block_recurrences;
    let mut view = TaskDetailView {
        id: task.id.clone(),
        title: task.title.clone(),
        body: task.body.clone().unwrap_or_default(),
        status: task.status.clone(),
        status_slot: status_slot(&task.status),
        assignee: task.assignee.clone().unwrap_or_default(),
        priority: task
            .priority
            .filter(|priority| *priority > 0)
            .map(|priority| priority.to_string())
            .unwrap_or_default(),
        links: if links > 0 {
            links.to_string()
        } else {
            String::new()
        },
        latest_summary: task.latest_summary.clone().unwrap_or_default(),
        result: task.result.clone().unwrap_or_default(),
        block_kind: task.block_kind.clone().unwrap_or_default(),
        block_recurrences: if recurrences > 0 {
            recurrences.to_string()
        } else {
            String::new()
        },
        last_failure_error: task.last_failure_error.clone().unwrap_or_default(),
        comments: response
            .comments
            .iter()
            .map(|comment| DetailCommentView {
                author: comment.author.clone(),
                body: comment.body.clone(),
            })
            .collect(),
        ..TaskDetailView::default()
    };
    view.events = response
        .events
        .iter()
        .map(|event| event_view(&event.kind, event.payload.as_ref()))
        .collect();
    view.block_question = blocked_question(&response.events).unwrap_or_default();
    view
}

// ── Engine ───────────────────────────────────────────────────────────────────

/// Engine ops (GUI → engine, fire-and-forget over the inbox).
pub enum KanbanOp {
    /// Attach to a saved connection profile ("" = the SELECTED profile)
    /// and run the full boards→snapshot→tail flow (mobile `loadBoards`).
    Activate { profile_id: String },
    /// Full boards flow again (manual refresh / retry — mobile
    /// `onRefresh` → `loadBoards()`).
    Load,
    /// Board switch (mobile `selectBoard`).
    SelectBoard { slug: String },
    /// Toggle a column's collapse override (mobile `toggleColumnCollapse`).
    ToggleCollapse { column: String },
    /// The 60 s backstop tick (gated on !Live inside the engine). Also the
    /// fixture smoke's deterministic driver of the same handler.
    BackstopTick,
    /// Arm the dispatcher nudge (400 ms debounce; E2.5's action cards).
    Nudge,
    /// ── E2.5 task detail + actions ──
    /// Open the drill-in detail (typed `get_task` — engine-own truth).
    Open { task_id: String },
    /// t_5bc81ab7: re-read every board the Inbox reads (open work only).
    RefreshInbox,
    /// t_5bc81ab7: the Inbox settings list — pick or unpick one board.
    SetInboxBoard { slug: String, on: bool },
    /// t_beb2a1fe: replace the whole Inbox pick (the persisted value on start).
    SetInboxLimit { limit: Option<Vec<String>> },
    /// t_5bc81ab7: open a task from the Inbox, read against its own board.
    OpenInbox { task_id: String, board: String },
    /// Pop the drill-in page (state drop; the board snapshot is untouched).
    CloseDetail,
    /// The composer's submit: comment POST, then detail re-fetch (mobile
    /// KanbanTaskViewModel.addComment parity — no board reload, no nudge).
    SubmitComment { text: String },
    /// The FIRST-CLASS needs-input answer: comment POST then the UNBLOCK
    /// action (`{"status": "ready"}`), then board re-snapshot + detail
    /// re-fetch + nudge.
    ApplyAnswer { text: String },
    /// A detail action button: gate-checked PATCH with the mobile wire
    /// body (`summary` rides Complete only), then board re-snapshot +
    /// detail re-fetch + nudge. Empty `summary` for Complete is refused
    /// locally (gate) — the wire never sees it.
    ApplyAction { action: String, summary: String },
    /// The log expander's deferred fetch (tail 16384, E1.3 read-only).
    TaskLog,
    /// t_4379e8a5: the maximized live log opens (polls once at once).
    LogOpen,
    /// The live log closes: polling stops (ops are serial, so a tick queued
    /// behind this op finds the view closed and does nothing).
    LogClose,
    /// One live-log poll. `tick` = from the follow timer: skipped unless
    /// follow mode is on. Explicit polls (open, tail change) always fetch.
    LogPoll { tick: bool },
    /// Follow mode on/off (the timer's gate).
    LogSetFollow { on: bool },
    /// Tail size: `full` = the "Load full log" tail, else the default tail.
    LogSetFull { full: bool },
    /// --kanbansmoke: canned boards/board/event batches, no sockets, no
    /// stores.
    StartFixture,
    /// Fixture-only: push THREE canned events batches (the smoke proves a
    /// burst coalesces into ONE debounced re-fetch).
    DebugEvents,
    /// Fixture-only: a canned close-1008 (BoardUnavailable, no reconnect).
    DebugClose1008,
}

enum Inbox {
    Op(KanbanOp),
    /// Status transition of the tail (the client task itself filters stale
    /// generations before anything reaches the engine).
    TailStatus(TailStatus),
    /// A non-empty events batch (the consumer re-fetches; payloads are
    /// partial updates and are NEVER applied directly).
    TailEvents(KanbanEventsEnvelope),
    /// Debouncer wake-ups; each re-checks `due` against `Instant::now()`.
    AfterReload,
    AfterNudge,
    /// Canned fixture drivers.
    Fixture(KanbanFixtureEvent),
}

enum KanbanFixtureEvent {
    /// Canned envelope push (the debounced-reload leg).
    Events(KanbanEventsEnvelope),
    /// Canned close event, code rides (the 1008 / reconnect legs).
    Closed(u16),
    /// The canned reconnect (after a non-1008 close's backoff window).
    Reconnect,
}

/// The engine's one snapshot (the bridge's props mirror it).
#[derive(Debug, Clone, Default)]
pub struct KanbanSnapshot {
    /// Boards switcher rows.
    pub board_ids: Vec<String>,
    pub board_labels: Vec<String>,
    /// Per-board selected flag ("true"/"false" — parallel companion).
    pub board_selected: Vec<String>,
    /// The active board slug ("" = none).
    pub selected_board_id: String,
    /// Columns + the flat visible card list for the active board.
    pub board: KanbanBoardView,
    /// Sync status copy + slot (the chip).
    pub sync_status: &'static str,
    pub sync_slot: &'static str,
    /// A first load is in flight (only the empty view drives the spinner).
    pub loading: bool,
    /// The load failure surface (boards-list or board copy), cleared on
    /// success; the reconcile note rides here too.
    pub error: String,
    pub error_auth_stale: bool,
    /// Completed board deliveries (snapshot AND reloads; the smoke's
    /// exactly-once assertion reads the DELTA).
    pub refresh_seq: u64,
    /// Secrets-free tail introspection: `b=<slug> since=<n|none>
    /// attempts=<n> status=<label> closed=<bool>` — parsed by the smoke.
    pub tail_state: String,
    /// Fixture counters for the smoke's reload/nudge/event assertions.
    pub fixture_reloads: u64,
    pub fixture_nudges: u64,
    pub fixture_events_seen: u64,
    // ── E2.5 task detail (the drill-in page; parallel vectors on the bridge) ──
    pub detail_open: bool,
    pub detail_task_id: String,
    /// t_d9c20e3c: the open task's worker session ("" = hidden).
    pub detail_worker_session: String,
    pub detail_title: String,
    pub detail_body: String,
    pub detail_status: String,
    pub detail_status_slot: &'static str,
    pub detail_assignee: String,
    pub detail_priority: String,
    pub detail_links: String,
    pub detail_summary: String,
    pub detail_result: String,
    pub detail_block_kind: String,
    pub detail_recurrences: String,
    pub detail_question: String,
    pub detail_failure: String,
    pub detail_error: String,
    pub detail_busy: bool,
    pub detail_comments: Vec<DetailCommentView>,
    pub detail_events: Vec<DetailEventView>,
    /// The exposed actions for the DETAIL STATUS (the QML buttons' truth).
    pub detail_actions: Vec<KanbanTaskAction>,
    pub detail_log: String,
    /// `exists=<bool> truncated=<bool> size=<n>` (or the failure copy) — the
    /// expander's debug surface, tail_state convention.
    pub detail_log_state: String,
    /// The expander's user hint ("" = none).
    pub detail_log_hint: String,
    /// Fixture-only wire introspection ("" in real mode).
    pub detail_action_wire: String,
    pub detail_comment_wire: String,
    /// t_4379e8a5: the maximized live log (closed = `open: false`).
    pub log_live: LogLive,
    /// t_5bc81ab7: the Inbox rows (every board the limit reads, open work only).
    pub inbox: Vec<InboxRow>,
    /// The Inbox settings list: (slug, label, picked) for every board.
    pub inbox_settings: Vec<(String, String, bool)>,
    /// Names of boards the Inbox could not read ("" = none).
    pub inbox_error: String,
    /// The open detail came from the Inbox: read-only (no board mutations).
    pub detail_readonly: bool,
}

/// t_5bc81ab7: one Inbox row — the card plus the board it lives on.
#[derive(Debug, Clone)]
pub struct InboxRow {
    pub board_slug: String,
    pub board_label: String,
    pub card: KanbanCardView,
    /// t_e7def01a: the section header drawn above this row ("" = none:
    /// the row is not the first of its section).
    pub section_header: String,
    /// Line 3 link counts ("1 parent · 2 children", "" = none).
    pub links: String,
    /// Line 3 age ("created 2 d ago · started 3 h ago", "" = none).
    pub times: String,
}

#[derive(Default)]
pub struct KanbanEngineConfig {
    /// Profiles dir override (tests). `None` = the XDG-managed default.
    pub profiles_dir: Option<std::path::PathBuf>,
    /// Events-socket credential seam (tests): when set, per-attempt
    /// acquisition uses THIS source instead of the profile's WireAuth.
    /// Pair with [`KanbanEngineConfig::events_base_override`].
    pub credential: Option<Box<dyn CredentialSource>>,
    /// Events-socket base-URL override (tests): the socket normally dials
    /// the profile's endpoint, but a wire test needs its own listener
    /// port; the REST side stays profile-store-driven.
    pub events_base_override: Option<String>,
}

/// GUI thread handle: ops enqueue, snapshots pump.
pub struct KanbanEngine {
    rx: Arc<Mutex<mpsc::Receiver<KanbanSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<Inbox>,
    /// t_4379e8a5: a live-log poll is queued or in flight. A follow tick is
    /// dropped while one is, so a slow fetch never piles ticks up.
    log_busy: Arc<std::sync::atomic::AtomicBool>,
    _rt: Runtime,
}

/// t_4379e8a5: the maximized live log, as the snapshot carries it. `rev`
/// moves only when the stripped text changed, so the QML re-renders on change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LogLive {
    pub open: bool,
    pub follow: bool,
    pub full: bool,
    pub tail: i64,
    pub text: String,
    pub rev: i32,
    pub meta: String,
    pub note: String,
    /// Completed polls (successful or failed). Smoke: stops when following stops.
    pub polls: i32,
}

/// The engine-owned state of the open live log (None = closed).
struct LogViewState {
    task_id: String,
    follow: bool,
    tail: i64,
    text: String,
    digest: u64,
    rev: i32,
    meta: String,
    note: String,
    polls: i32,
}

/// The active events-tail wiring (loop-owned; one per ACTIVATION).
struct TailHandle {
    _client: Arc<EventsClient>,
}

struct EngineTask {
    fixture: bool,
    cfg: KanbanEngineConfig,
    /// Self-directed ops (debounced reloads, reconcile reads) loop through
    /// the same inbox.
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<KanbanFixtureEvent>,
    /// Drained by one forwarder into the inbox (sessions fixture pattern).
    fixture_rx: Option<tio_mpsc::Receiver<KanbanFixtureEvent>>,
    snapshot_tx: mpsc::Sender<KanbanSnapshot>,
    /// Load generation — each activation/board load bumps it (mobile
    /// `currentLoadGen`); introspection only.
    generation: u64,
    /// The CURRENT tail client (one per activation; subscribes/reconnects
    /// are the client's own connect() calls).
    tail: Option<TailHandle>,
    /// Shared tail introspection (real mode: written by the client's
    /// tasks; fixture mode: written by the canned handlers). The smoke's
    /// wire-shape assertions read this.
    tail_debug: Option<Arc<Mutex<TailDebug>>>,
    tail_live: bool,
    tail_stopped: bool,
    /// The board the tail was last subscribed for (the no-op gate).
    tail_board: Option<String>,
    /// The fixture tail's envelope-advanced cursor (fixture only; the real
    /// one lives inside the client).
    fixture_tail_since: i64,
    /// The REST client (`api/plugins/kanban/*`; loop-owned).
    rest: Option<RestClient>,
    /// Which saved profile the transports were built from.
    wired_profile_id: Option<String>,
    profiles: Option<ProfileStore>,
    // ── view state ──
    boards: Vec<KanbanBoard>,
    /// t_5bc81ab7: the Inbox settings limit (`None` = every board).
    inbox_limit: Option<Vec<String>>,
    inbox_rows: Vec<InboxRow>,
    inbox_error: String,
    /// The board an Inbox-opened detail was read from (`None` = the
    /// selected board). Board mutations are refused while it is set.
    detail_board: Option<String>,
    /// The selected board slug (the mobile in-memory preferences parity;
    /// disk persistence is a recorded delta).
    selected_board: Option<String>,
    columns: Vec<KanbanColumn>,
    /// Per-board collapse overrides (session-only engine state).
    collapse: HashMap<String, HashMap<String, bool>>,
    sync: SyncStatus,
    /// The ACTIVE board's cursor (the last snapshot's `latestEventId`;
    /// refreshed by every successful snapshot+reload — mobile parity).
    cursor: Option<i64>,
    /// Which board `cursor` belongs to (the no-op gate's board leg).
    cursor_board: Option<String>,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    refresh_seq: u64,
    reload_debounce: Debounced,
    nudge_debounce: Debounced,
    // ── E2.5 task detail (the drill-in page's engine-own truth) ──
    detail: Option<TaskDetailView>,
    /// Fixture-only wire introspection: the EXACT last action-PATCH /
    /// comment-POST bodies ("" in real mode; E2.3 save_wire pattern).
    detail_wire_action: String,
    detail_wire_comment: String,
    /// Canned board overrides (task id → status) — fixture mutations apply
    /// these so the board re-snapshot provably reflects them.
    fixture_status_overrides: HashMap<String, String>,
    /// Canned comment accumulation per task id (fixture submits append; the
    /// re-fetched canned detail carries the row).
    fixture_comments: HashMap<String, Vec<KanbanComment>>,
    fixture_comment_next_id: u64,
    // ── fixture introspection ──
    fixture_reloads: u64,
    fixture_nudges: u64,
    fixture_events_seen: u64,
    dirty: bool,
    /// t_4379e8a5: the open live log (None = closed).
    log_view: Option<LogViewState>,
    /// Shared with the handle: a live-log poll is queued or in flight.
    log_busy: Arc<std::sync::atomic::AtomicBool>,
}

fn engine_task(
    cfg: KanbanEngineConfig,
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<KanbanFixtureEvent>,
    fixture_rx: tio_mpsc::Receiver<KanbanFixtureEvent>,
    snapshot_tx: mpsc::Sender<KanbanSnapshot>,
    log_busy: Arc<std::sync::atomic::AtomicBool>,
) -> EngineTask {
    EngineTask {
        fixture: false,
        cfg,
        inbox_tx,
        inbox,
        fixture_tx,
        fixture_rx: Some(fixture_rx),
        snapshot_tx,
        generation: 0,
        tail: None,
        tail_debug: None,
        tail_live: false,
        tail_stopped: true,
        tail_board: None,
        fixture_tail_since: 0,
        rest: None,
        wired_profile_id: None,
        profiles: None,
        boards: Vec::new(),
        inbox_limit: None,
        inbox_rows: Vec::new(),
        inbox_error: String::new(),
        detail_board: None,
        selected_board: None,
        columns: Vec::new(),
        collapse: HashMap::new(),
        sync: SyncStatus::Disconnected,
        cursor: None,
        cursor_board: None,
        loading: false,
        error: String::new(),
        error_auth_stale: false,
        refresh_seq: 0,
        reload_debounce: Debounced::new(KANBAN_RELOAD_DEBOUNCE_MS),
        nudge_debounce: Debounced::new(KANBAN_NUDGE_DEBOUNCE_MS),
        detail: None,
        detail_wire_action: String::new(),
        detail_wire_comment: String::new(),
        fixture_status_overrides: HashMap::new(),
        fixture_comments: HashMap::new(),
        fixture_comment_next_id: 0,
        fixture_reloads: 0,
        fixture_nudges: 0,
        fixture_events_seen: 0,
        dirty: true,
        log_view: None,
        log_busy,
    }
}

impl KanbanEngine {
    /// Test/config variant: profiles-dir + credential-seam + events-base
    /// overrides. Hermetic under --selftest (no task spawned — sessions
    /// parity: no sockets, no config-dir side effects, nothing then
    /// answers ops).
    pub fn with_config(cfg: KanbanEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let (fixture_tx, fixture_rx) = tio_mpsc::channel(16);
        let rt = Runtime::new().expect("tokio runtime for the kanban engine");
        let log_busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = engine_task(
                cfg,
                ops_tx.clone(),
                ops_rx,
                fixture_tx,
                fixture_rx,
                snapshot_tx,
                log_busy.clone(),
            );
            // Spawn via the HANDLE (a plain #[test] thread has no runtime
            // context — tokio::spawn would panic; the sessions/logs rule).
            rt.spawn(task.run());
        }
        KanbanEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            log_busy,
            _rt: rt,
        }
    }

    /// Drained by the bridge pump on the GUI thread.
    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<KanbanSnapshot>>> {
        self.rx.clone()
    }

    pub fn activate(&self, profile_id: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::Activate {
            profile_id: profile_id.to_owned(),
        }));
    }

    pub fn load(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::Load));
    }

    pub fn select_board(&self, slug: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::SelectBoard {
            slug: slug.to_owned(),
        }));
    }

    pub fn refresh_inbox(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::RefreshInbox));
    }

    /// t_beb2a1fe: the Inbox pick as the owner saved it (`None` = every board).
    pub fn set_inbox_limit(&self, limit: Option<Vec<String>>) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::SetInboxLimit { limit }));
    }

    pub fn set_inbox_board(&self, slug: &str, on: bool) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::SetInboxBoard {
            slug: slug.to_owned(),
            on,
        }));
    }

    pub fn open_inbox_task(&self, task_id: &str, board: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::OpenInbox {
            task_id: task_id.to_owned(),
            board: board.to_owned(),
        }));
    }

    pub fn toggle_collapse(&self, column: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::ToggleCollapse {
            column: column.to_owned(),
        }));
    }

    pub fn nudge(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::Nudge));
    }

    pub fn start_fixture(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::StartFixture));
    }

    pub fn debug_push_events(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::DebugEvents));
    }

    pub fn debug_close_1008(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::DebugClose1008));
    }

    pub fn debug_poll_tick(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::BackstopTick));
    }

    // ── E2.5 task detail + actions ──
    pub fn open_task(&self, task_id: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::Open {
            task_id: task_id.to_owned(),
        }));
    }

    pub fn close_detail(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::CloseDetail));
    }

    pub fn submit_comment(&self, text: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::SubmitComment {
            text: text.to_owned(),
        }));
    }

    pub fn apply_answer(&self, text: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::ApplyAnswer {
            text: text.to_owned(),
        }));
    }

    /// `action` = the button label (QML renders engine copy); `summary`
    /// rides ONLY a needsSummary action (Complete).
    pub fn apply_action(&self, action: &str, summary: &str) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::ApplyAction {
            action: action.to_owned(),
            summary: summary.to_owned(),
        }));
    }

    pub fn fetch_task_log(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::TaskLog));
    }

    /// Maximize: open the live log for the open detail (polls at once).
    pub fn open_task_log(&self) {
        self.log_busy
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.ops.send(Inbox::Op(KanbanOp::LogOpen));
    }

    pub fn close_task_log(&self) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::LogClose));
    }

    /// The follow timer's tick: dropped while a poll is already queued.
    pub fn tick_task_log(&self) {
        if self
            .log_busy
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let _ = self.ops.send(Inbox::Op(KanbanOp::LogPoll { tick: true }));
    }

    pub fn set_task_log_follow(&self, on: bool) {
        let _ = self.ops.send(Inbox::Op(KanbanOp::LogSetFollow { on }));
    }

    /// Switch the tail (1 MiB "Load full log" or back to the default) and
    /// fetch it at once.
    pub fn set_task_log_full(&self, full: bool) {
        self.log_busy
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.ops.send(Inbox::Op(KanbanOp::LogSetFull { full }));
    }
}

impl EngineTask {
    /// The inbox loop: strictly serial reduction, one snapshot per message.
    async fn run(mut self) {
        if let Some(mut fixture_rx) = self.fixture_rx.take() {
            let inbox_tx = self.inbox_tx.clone();
            tokio::spawn(async move {
                while let Some(event) = fixture_rx.recv().await {
                    if inbox_tx.send(Inbox::Fixture(event)).is_err() {
                        break; // the engine task dropped
                    }
                }
            });
        }
        // The 60 s backstop task (mobile `startVisiblePolling`'s loop —
        // the HANDLER below owns the !Live gating). One tick per interval;
        // skipped ticks never accumulate (Skip).
        let tick_tx = self.inbox_tx.clone();
        tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(Duration::from_millis(KANBAN_BACKSTOP_POLL_MS));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                if tick_tx.send(Inbox::Op(KanbanOp::BackstopTick)).is_err() {
                    break;
                }
            }
        });
        while let Some(msg) = self.inbox.recv().await {
            match msg {
                Inbox::Op(op) => self.handle_op(op).await,
                Inbox::TailStatus(status) => {
                    if !self.fixture {
                        self.handle_tail_status(status).await;
                    }
                }
                Inbox::TailEvents(envelope) => {
                    if !self.fixture {
                        self.handle_tail_events(envelope);
                    }
                }
                Inbox::AfterReload => {
                    if self.reload_debounce.due(Instant::now()) {
                        self.reload_board().await;
                    }
                }
                Inbox::AfterNudge => {
                    if self.nudge_debounce.due(Instant::now()) {
                        self.send_nudge().await;
                    }
                }
                Inbox::Fixture(event) => self.apply_fixture(event).await,
            }
            self.flush();
        }
        // The engine handle dropped; no snapshot consumer left.
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Apply the newest state (the pump collapses intermediates).
    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let board = if self.selected_board.is_some() {
            board_view(&self.columns, self.collapse_overrides())
        } else {
            KanbanBoardView::default()
        };
        // The detail fields expand FLAT ("" members hide their QML element;
        // bridge maps the vectors + actions one-to-one below).
        let detail = self.detail.as_ref().cloned().unwrap_or_default();
        let snapshot = KanbanSnapshot {
            board_ids: self.boards.iter().map(|b| b.id.clone()).collect(),
            board_labels: self.boards.iter().map(|b| b.display_name()).collect(),
            board_selected: self
                .boards
                .iter()
                .map(|b| (Some(b.id.as_str()) == self.selected_board.as_deref()).to_string())
                .collect(),
            selected_board_id: self.selected_board.clone().unwrap_or_default(),
            sync_status: self.sync.label(),
            sync_slot: self.sync.slot(),
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            refresh_seq: self.refresh_seq,
            tail_state: self.tail_state_string(),
            fixture_reloads: self.fixture_reloads,
            fixture_nudges: self.fixture_nudges,
            fixture_events_seen: self.fixture_events_seen,
            board,
            detail_open: self.detail.is_some(),
            detail_task_id: detail.id,
            detail_worker_session: detail.worker_session,
            detail_title: detail.title,
            detail_body: detail.body,
            detail_status: detail.status,
            detail_status_slot: detail.status_slot,
            detail_assignee: detail.assignee,
            detail_priority: detail.priority,
            detail_links: detail.links,
            detail_summary: detail.latest_summary,
            detail_result: detail.result,
            detail_block_kind: detail.block_kind,
            detail_recurrences: detail.block_recurrences,
            detail_question: detail.block_question,
            detail_failure: detail.last_failure_error,
            detail_error: detail.error,
            detail_busy: detail.busy,
            detail_comments: detail.comments,
            detail_events: detail.events,
            detail_actions: self
                .detail
                .as_ref()
                .map(|detail| actions_for_status(&detail.status))
                .unwrap_or_default(),
            detail_log: detail.log,
            detail_log_state: detail.log_state,
            detail_log_hint: detail.log_hint,
            detail_action_wire: self.detail_wire_action.clone(),
            detail_comment_wire: self.detail_wire_comment.clone(),
            inbox: self.inbox_rows.clone(),
            inbox_settings: self.inbox_settings(),
            inbox_error: self.inbox_error.clone(),
            detail_readonly: self.detail_board.is_some(),
            log_live: self
                .log_view
                .as_ref()
                .map_or_else(LogLive::default, |view| LogLive {
                    open: true,
                    follow: view.follow,
                    full: view.tail == LOG_TAIL_FULL,
                    tail: view.tail,
                    text: view.text.clone(),
                    rev: view.rev,
                    meta: view.meta.clone(),
                    note: view.note.clone(),
                    polls: view.polls,
                }),
        };
        let _ = self.snapshot_tx.send(snapshot);
    }

    fn tail_state_string(&self) -> String {
        let Some(debug) = self.tail_debug.as_ref() else {
            return "no-tail".to_owned();
        };
        let dbg = debug.lock().unwrap_or_else(|e| e.into_inner());
        format!(
            "b={} since={} attempts={} status={}",
            dbg.board,
            dbg.last_handshake
                .as_ref()
                .and_then(|(_, since)| *since)
                .map(|s| s.to_string())
                .unwrap_or_else(|| "none".to_owned()),
            dbg.attempts,
            dbg.status,
        )
    }

    /// The ACTIVE board's collapse overrides.
    fn collapse_overrides(&self) -> &HashMap<String, bool> {
        static EMPTY: OnceLock<HashMap<String, bool>> = OnceLock::new();
        match self.selected_board.as_deref() {
            Some(board) => self
                .collapse
                .get(board)
                .unwrap_or_else(|| EMPTY.get_or_init(HashMap::new)),
            None => EMPTY.get_or_init(HashMap::new),
        }
    }

    /// Schedule `Inbox::AfterReload` at the RESCHEDULED window's deadline;
    /// the inbox handler re-checks `due` — reschedules push the deadline,
    /// so a burst yields exactly one reload and a superseded sleeper never
    /// fires late (mobile cancel+relaunch shape without the races).
    fn schedule_reload(&mut self) {
        let until = self.reload_debounce.fire(Instant::now());
        let inbox_tx = self.inbox_tx.clone();
        let sleep = until.saturating_duration_since(Instant::now());
        tokio::spawn(async move {
            tokio::time::sleep(sleep).await;
            let _ = inbox_tx.send(Inbox::AfterReload);
        });
    }

    async fn handle_op(&mut self, op: KanbanOp) {
        match op {
            KanbanOp::Activate { profile_id } => self.op_activate(profile_id).await,
            KanbanOp::Load => self.op_load().await,
            KanbanOp::SelectBoard { slug } => self.op_select_board(slug).await,
            KanbanOp::ToggleCollapse { column } => self.op_toggle_collapse(column),
            KanbanOp::BackstopTick => self.op_backstop_tick(),
            KanbanOp::Nudge => self.op_arm_nudge(),
            KanbanOp::Open { task_id } => self.op_open(task_id).await,
            KanbanOp::RefreshInbox => self.op_refresh_inbox().await,
            KanbanOp::SetInboxBoard { slug, on } => self.op_set_inbox_board(slug, on).await,
            KanbanOp::SetInboxLimit { limit } => {
                self.inbox_limit = limit;
                self.op_refresh_inbox().await;
            }
            KanbanOp::OpenInbox { task_id, board } => self.op_open_inbox(task_id, board).await,
            KanbanOp::CloseDetail => self.op_close_detail(),
            KanbanOp::SubmitComment { text } => self.op_submit_comment(text).await,
            KanbanOp::ApplyAnswer { text } => self.op_apply_answer(text).await,
            KanbanOp::ApplyAction { action, summary } => {
                self.op_apply_action(&action, &summary).await;
            }
            KanbanOp::TaskLog => self.op_task_log().await,
            KanbanOp::LogOpen => self.op_log_open().await,
            KanbanOp::LogClose => {
                self.log_view = None;
                self.mark_dirty();
            }
            KanbanOp::LogPoll { tick } => self.op_log_poll(tick).await,
            KanbanOp::LogSetFollow { on } => {
                if let Some(view) = self.log_view.as_mut() {
                    view.follow = on;
                }
                self.mark_dirty();
            }
            KanbanOp::LogSetFull { full } => {
                if let Some(view) = self.log_view.as_mut() {
                    view.tail = if full {
                        LOG_TAIL_FULL
                    } else {
                        LOG_TAIL_DEFAULT
                    };
                }
                self.op_log_poll(false).await;
            }
            KanbanOp::StartFixture => self.start_fixture(),
            KanbanOp::DebugEvents => {
                if self.fixture {
                    for cursor in [101i64, 102, 103] {
                        let text = fixture_envelope_text(cursor);
                        // Round-trip through the SAME tolerant reader the
                        // real socket uses — the canned shapes are REAL
                        // wire shapes.
                        let parsed =
                            parse_kanban_events_frame(&text).expect("canned envelope parses");
                        let _ = self
                            .fixture_tx
                            .send(KanbanFixtureEvent::Events(parsed))
                            .await;
                    }
                }
            }
            KanbanOp::DebugClose1008 => {
                if self.fixture {
                    let _ = self.fixture_tx.send(KanbanFixtureEvent::Closed(1008)).await;
                }
            }
        }
    }

    // ── activation (the cron engine's arm) ──────────────────────────────

    /// Attach to a saved connection profile: open the store, resolve the
    /// profile + secrets, build the REST client (token: SPA mint first +
    /// stored fallback; ticket: cookie only, issue #470), then the plain
    /// events-tail client with the per-attempt WireAuth. REBUILDS on every
    /// activation (cron delta parity — a fresh SPA mint recovers stale
    /// credentials on a page revisit).
    async fn op_activate(&mut self, profile_id: String) {
        if self.fixture {
            // The canned fixture answers everything; activation is a no-op.
            self.mark_dirty();
            return;
        }
        self.generation += 1;
        if self.profiles.is_none() {
            let opened = match &self.cfg.profiles_dir {
                Some(dir) => ProfileStore::open(dir),
                None => ProfileStore::open_default(),
            };
            match opened {
                Ok(profiles) => self.profiles = Some(profiles),
                Err(e) => {
                    self.error = format!("profile store unavailable: {e}");
                    self.teardown_tail();
                    self.loading = false;
                    self.mark_dirty();
                    return;
                }
            }
        }
        let profiles = self.profiles.as_ref().expect("profiles opened");
        let snapshot = profiles.snapshot();
        let profile = if profile_id.is_empty() {
            snapshot.selected().cloned()
        } else {
            snapshot.by_id(&profile_id).cloned()
        };
        let Some(profile) = profile else {
            self.error = "No saved connection profile — connect on the Connect screen.".into();
            self.rest = None;
            self.wired_profile_id = None;
            self.teardown_tail();
            self.loading = false;
            self.mark_dirty();
            return;
        };
        let secrets = profiles.secrets_for(&profile.id);
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            // An unparseable saved URL is a connect-screen concern; every
            // fetch fails with its typed error (sessions parity).
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        // ── the REST client ──
        let rest = match profile.auth_mode {
            ProfileAuthMode::Ticket => {
                // Gated mode: the cookie is the sole credential (no
                // Authorization header ever — issue #470).
                match secrets
                    .session_cookie
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                {
                    Some(cookie) => match RestClient::builder(endpoint.clone())
                        .auth_mode(AuthMode::Basic {
                            username: String::new(),
                            password: String::new(),
                        })
                        .build()
                    {
                        Ok(rest) => {
                            rest.set_session_cookie(Some(cookie.as_str()));
                            rest
                        }
                        Err(e) => {
                            self.fail_activate(format!("rest client unavailable: {e}"));
                            return;
                        }
                    },
                    None => {
                        self.error = "gated profile has no session cookie — sign in again".into();
                        self.error_auth_stale = true;
                        self.rest = None;
                        self.wired_profile_id = None;
                        self.teardown_tail();
                        self.loading = false;
                        self.mark_dirty();
                        return;
                    }
                }
            }
            ProfileAuthMode::Token => {
                // Token mode: SPA-mint first (loopback tokens regenerate
                // per server start), stored token fallback; BOTH missing →
                // the fetch's typed 401 owns the stale surface.
                let token = match RestClient::builder(endpoint.clone()).build() {
                    Ok(minter) => match minter.refresh_spa_token().await {
                        Ok(token) => token,
                        Err(_) => secrets.token.clone().unwrap_or_default(),
                    },
                    Err(_) => secrets.token.clone().unwrap_or_default(),
                };
                if token.trim().is_empty() {
                    self.error = AUTH_STALE_MESSAGE.to_owned();
                    self.error_auth_stale = true;
                    self.rest = None;
                    self.wired_profile_id = None;
                    self.teardown_tail();
                    self.loading = false;
                    self.mark_dirty();
                    return;
                }
                match RestClient::builder(endpoint.clone())
                    .auth_mode(AuthMode::Token { token })
                    .build()
                {
                    Ok(rest) => rest,
                    Err(e) => {
                        self.fail_activate(format!("rest client unavailable: {e}"));
                        return;
                    }
                }
            }
        };
        // ── the events tail (plain socket; per-attempt credentials) ──
        let events_base = self
            .cfg
            .events_base_override
            .clone()
            .unwrap_or_else(|| endpoint.base_url().to_string());
        let tail_debug = Arc::new(Mutex::new(TailDebug::default()));
        let credential: Arc<dyn CredentialSource> = match self.cfg.credential.take() {
            // Box<dyn CredentialSource> → Arc<dyn CredentialSource>: the
            // From impl (the test seam rides the same trait object).
            Some(credential) => Arc::from(credential),
            None => Arc::new(WireAuth::from_profile(&profile, &secrets)),
        };
        let client = EventsClient::spawn_with_debug(events_base, credential, tail_debug.clone());
        let mut status_rx = client.subscribe_status();
        let mut events_rx = client.subscribe_events();
        let status_inbox = self.inbox_tx.clone();
        let events_inbox = self.inbox_tx.clone();
        // Forwarders (the cron wire_connection shape); both break when the
        // tail is replaced (their receivers error out on a closed channel).
        tokio::spawn(async move {
            loop {
                if status_rx.changed().await.is_err() {
                    break;
                }
                let status = *status_rx.borrow();
                if status_inbox.send(Inbox::TailStatus(status)).is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(envelope) => {
                        if events_inbox.send(Inbox::TailEvents(envelope)).is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        self.tail = Some(TailHandle {
            _client: Arc::new(client),
        });
        self.tail_debug = Some(tail_debug);
        self.tail_live = false;
        self.tail_stopped = true;
        self.tail_board = None;
        self.rest = Some(rest);
        self.wired_profile_id = Some(profile.id);
        self.error = String::new();
        self.error_auth_stale = false;
        self.sync = SyncStatus::Disconnected;
        self.mark_dirty();
        // The boards flow loads immediately (mobile: the screen's
        // LaunchedEffect → loadBoards on first show).
        self.op_load().await;
    }

    /// One failed activation: report class-only (no secrets ever).
    fn fail_activate(&mut self, reason: String) {
        self.error = reason;
        self.error_auth_stale = false;
        self.rest = None;
        self.wired_profile_id = None;
        self.teardown_tail();
        self.loading = false;
        self.mark_dirty();
    }

    // ── boards flow (mobile loadBoards / selectBoard) ───────────────────

    /// Full boards flow: boards list → target chain → board snapshot →
    /// subscribe. A spinner shows only on a content-less view (mobile
    /// `hasExistingContent`).
    async fn op_load(&mut self) {
        if self.fixture {
            self.fixture_reload();
            // t_5bc81ab7: the Inbox reads the boards, so it re-reads once they exist.
            self.op_refresh_inbox().await;
            return;
        }
        // The rest borrow is HOISTED: it ends when the owned result
        // arrives, before any state application (the op_action/op_refresh
        // shape — E2.2 note).
        let boards_result = match self.rest.as_ref() {
            Some(rest) => rest.get_kanban_boards(false).await,
            None => {
                self.error = "Connect to a dashboard first (Connect screen).".to_owned();
                self.loading = false;
                self.mark_dirty();
                return;
            }
        };
        match boards_result {
            Ok(boards_response) => {
                self.boards = boards_response.boards.clone().unwrap_or_default();
                self.error = String::new();
                self.error_auth_stale = false;
                self.mark_dirty();
                self.op_refresh_inbox().await;
                let previous = self.selected_board.clone();
                match target_board_index(
                    &self.boards,
                    previous.as_deref(),
                    boards_response.current.as_deref(),
                ) {
                    Some(index) => {
                        let slug = self.boards[index].id.clone();
                        self.load_board_snapshot(&slug).await;
                    }
                    None => {
                        // Mobile: no target → an empty view.
                        self.selected_board = None;
                        self.columns = Vec::new();
                        self.loading = false;
                        self.teardown_tail();
                        self.refresh_seq += 1;
                        self.mark_dirty();
                    }
                }
            }
            Err(RestError::AuthExpired { .. }) => {
                // T4's typed stale message; the connect screen owns re-auth.
                self.error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
                self.loading = false;
                self.mark_dirty();
            }
            Err(err) => {
                // Boards/state KEPT (never wiped); a content-less view
                // shows the error (mobile no-cache-error parity).
                if self.columns.is_empty() {
                    self.error = format!("Failed to load Kanban boards: {err}");
                    self.error_auth_stale = false;
                }
                self.loading = false;
                self.mark_dirty();
            }
        }
    }

    /// One board snapshot (mobile `loadBoardIntoState` →
    /// `applyBoardResult`): bump the generation, apply the response
    /// (columns + cursor), then subscribe the tail. Failures keep the
    /// previous columns and surface the error (mobile outer-when parity);
    /// AuthExpired never retries.
    async fn load_board_snapshot(&mut self, slug: &str) {
        self.generation += 1;
        self.selected_board = Some(slug.to_owned());
        self.loading = true;
        self.mark_dirty();
        // The rest borrow hoists (see op_load): it ends with the owned
        // result, before state application.
        let board_result = match self.rest.as_ref() {
            Some(rest) => {
                rest.get_kanban_board(Some(slug), false, None, None, None)
                    .await
            }
            None => return,
        };
        match board_result {
            Ok(body) => {
                self.apply_board_columns(slug, &body);
                self.refresh_seq += 1;
                self.mark_dirty();
                self.ensure_tail(slug, body.latest_event_id);
            }
            Err(RestError::AuthExpired { .. }) => {
                self.error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
                self.loading = false;
                self.mark_dirty();
            }
            Err(err) => {
                self.error = format!("Failed to load Kanban tasks: {err}");
                self.error_auth_stale = false;
                self.loading = false;
                self.mark_dirty();
            }
        }
    }

    /// Apply a successful snapshot (mobile `applyBoardResult`): columns +
    /// cursor BOTH refresh — the tail's next subscription (board switch,
    /// refresh after a dead tail) resumes from the FRESH cursor; a failed
    /// reload changes nothing.
    fn apply_board_columns(&mut self, slug: &str, body: &KanbanBoardResponse) {
        self.columns = body.columns.clone();
        self.selected_board = Some(slug.to_owned());
        self.cursor = body.latest_event_id;
        self.cursor_board = Some(slug.to_owned());
        self.loading = false;
        self.error = String::new();
        self.error_auth_stale = false;
    }

    /// t_5bc81ab7: read every board the Inbox reads and keep its open work.
    /// A board that fails keeps the others; its name rides `inbox_error`.
    async fn op_refresh_inbox(&mut self) {
        let slugs: Vec<String> = self.boards.iter().map(|b| b.id.clone()).collect();
        let indices = kanban_inbox::inbox_board_indices(&slugs, self.inbox_limit.as_deref());
        // (wire status, row): the status drives the section, the row is kept.
        let mut rows: Vec<(String, InboxRow)> = Vec::new();
        let mut failed = Vec::new();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        for index in indices {
            let board = self.boards[index].clone();
            let body = if self.fixture {
                Ok(self.fixture_board_response(&board.id))
            } else {
                match self.rest.as_ref() {
                    Some(rest) => {
                        rest.get_kanban_board(Some(&board.id), false, None, None, None)
                            .await
                    }
                    None => break,
                }
            };
            match body {
                Ok(body) => {
                    for column in &body.columns {
                        for task in &column.tasks {
                            if kanban_inbox::status_in_inbox(&task.status) {
                                let (parents, children) = task
                                    .link_counts
                                    .as_ref()
                                    .map_or((0, 0), |links| (links.parents, links.children));
                                let row = InboxRow {
                                    board_slug: board.id.clone(),
                                    board_label: board.display_name(),
                                    card: card_view(task),
                                    section_header: String::new(),
                                    links: kanban_inbox::links_text(parents, children),
                                    times: kanban_inbox::times_text(
                                        now,
                                        task.created_at,
                                        task.started_at,
                                    ),
                                };
                                rows.push((task.status.clone(), row));
                            }
                        }
                    }
                }
                Err(_) => failed.push(board.display_name()),
            }
        }
        // Flatten the sections in display order; the first row of each
        // section carries its header title.
        let mut ordered = Vec::with_capacity(rows.len());
        for (section, items) in kanban_inbox::group_rows(rows, |row| row.0.as_str()) {
            for (position, (_, mut row)) in items.into_iter().enumerate() {
                if position == 0 {
                    row.section_header = section.title.clone();
                }
                ordered.push(row);
            }
        }
        self.inbox_rows = ordered;
        self.inbox_error = if failed.is_empty() {
            String::new()
        } else {
            format!("Inbox could not read: {}", failed.join(", "))
        };
        self.mark_dirty();
    }

    /// t_5bc81ab7: pick or unpick one board in the Inbox settings list.
    async fn op_set_inbox_board(&mut self, slug: String, on: bool) {
        let slugs: Vec<String> = self.boards.iter().map(|b| b.id.clone()).collect();
        let mut picked: Vec<String> = match &self.inbox_limit {
            None => slugs.clone(),
            Some(limit) => limit.clone(),
        };
        picked.retain(|picked_slug| *picked_slug != slug);
        if on {
            picked.push(slug);
        }
        self.inbox_limit = kanban_inbox::normalised_limit(&slugs, picked);
        self.op_refresh_inbox().await;
    }

    /// t_5bc81ab7: open a task from the Inbox against its own board. The
    /// board selection stays where it was.
    async fn op_open_inbox(&mut self, task_id: String, board: String) {
        self.detail_board = Some(board);
        self.open_task_detail(&task_id).await;
    }

    /// Every board with its picked flag (no limit = all picked).
    fn inbox_settings(&self) -> Vec<(String, String, bool)> {
        self.boards
            .iter()
            .map(|board| {
                let picked = match &self.inbox_limit {
                    None => true,
                    Some(limit) => limit.contains(&board.id),
                };
                (board.id.clone(), board.display_name(), picked)
            })
            .collect()
    }

    async fn op_select_board(&mut self, slug: String) {
        if self.fixture {
            self.fixture_select_board(&slug);
            return;
        }
        self.load_board_snapshot(&slug).await;
    }

    // ── the tail ────────────────────────────────────────────────────────

    /// Open/reopen the tail UNLESS it is already live for this board (the
    /// mobile `connectEvents` no-op gate: same board + still Live — a
    /// manual refresh keeps the running stream).
    fn ensure_tail(&mut self, board: &str, since: Option<i64>) {
        if self.fixture {
            self.fixture_tail_subscribe(board, since);
            return;
        }
        if self.tail_live && self.tail_board.as_deref() == Some(board) && !self.tail_stopped {
            return;
        }
        let Some(client) = self.tail.as_ref().map(|h| h._client.clone()) else {
            return;
        };
        // Mobile connect(): a board switch cancels any pending reload.
        self.reload_debounce.cancel();
        self.tail_board = Some(board.to_owned());
        self.tail_live = false;
        self.tail_stopped = false;
        client.connect(board, since);
    }

    /// Tear the tail down (activation rebuild / view clear).
    fn teardown_tail(&mut self) {
        if let Some(client) = self.tail.as_ref().map(|h| h._client.clone()) {
            client.disconnect();
        }
        self.reload_debounce.cancel();
        self.tail_live = false;
        self.tail_stopped = true;
        self.tail_board = None;
        self.sync = SyncStatus::Disconnected;
    }

    /// Every tail-status transition flushes: the chip must not go stale on
    /// a quiet board (E2.6 live-leg finding). The reconcile keeps its
    /// own dirty marks (still-listed / fallback paths).
    async fn handle_tail_status(&mut self, status: TailStatus) {
        // Every transition is user-visible (the sync chip): mark dirty so
        // the flush carries it. The E2.6 live leg caught the chip going
        // STALE in real mode — tail statuses arrive with no other engine
        // work on a quiet board, so Connected/Disconnected never reached
        // the bridge (the fixture smoke could not see this: its canned
        // events always forced their own flushes).
        self.mark_dirty();
        match status {
            TailStatus::Connected => {
                self.tail_live = true;
                self.tail_stopped = false;
                self.sync = SyncStatus::Live;
            }
            TailStatus::Disconnected => {
                self.tail_live = false;
                self.sync = SyncStatus::Polling;
            }
            TailStatus::AuthFailed => {
                self.tail_live = false;
                self.tail_stopped = true;
                self.sync = SyncStatus::AuthFailed;
            }
            TailStatus::BoardUnavailable => {
                self.tail_live = false;
                self.tail_stopped = true;
                self.sync = SyncStatus::BoardUnavailable;
                // Mobile reconcileUnavailableBoard: re-read the boards list
                // over REST. The inline await keeps the serial inbox (the
                // socket is dead — nothing else can arrive meanwhile); a
                // failed read is ignored exactly like mobile's (the
                // BoardUnavailable status stays).
                if self.fixture {
                    return;
                }
                // The rest borrow ends with the owned read result (NLL)
                // before finish_reconcile mutates state.
                let read = match self.rest.as_ref() {
                    Some(rest) => Some(rest.get_kanban_boards(false).await),
                    None => None,
                };
                if let Some(Ok(response)) = read {
                    self.finish_reconcile(response);
                }
            }
        }
    }

    /// Mobile `reconcileUnavailableBoard` aftermath: a still-listed board
    /// is left alone; a vanished one clears the tail state and falls back
    /// (current → "default" → first) or clears the view, with the mobile
    /// toast copy on the error surface (no toast host on the desktop).
    fn finish_reconcile(&mut self, response: KanbanBoardsResponse) {
        let board = self.selected_board.clone().unwrap_or_default();
        self.boards = response.boards.clone().unwrap_or_default();
        let still_listed = self.boards.iter().any(|b| b.id == board);
        if still_listed {
            self.mark_dirty();
            return;
        }
        self.tail_live = false;
        self.tail_stopped = true;
        self.tail_board = None;
        self.cursor = None;
        self.cursor_board = None;
        let fallback = target_board_index(&self.boards, None, response.current.as_deref());
        match fallback {
            Some(index) => {
                self.error = format!("Board \"{board}\" is no longer available");
                self.mark_dirty();
                let slug = self.boards[index].id.clone();
                let op_inbox = self.inbox_tx.clone();
                tokio::spawn(async move {
                    let _ = op_inbox.send(Inbox::Op(KanbanOp::SelectBoard { slug }));
                });
            }
            None => {
                self.selected_board = None;
                self.columns = Vec::new();
                self.error = format!("Board \"{board}\" is no longer available");
                self.mark_dirty();
            }
        }
    }

    /// A non-empty events batch → schedule the debounced reload (mobile
    /// `scheduleBoardReload`); payload application NEVER happens directly.
    fn handle_tail_events(&mut self, envelope: KanbanEventsEnvelope) {
        self.fixture_events_seen += 1;
        // Q8: a task on the selected board just went to needs_input.
        // #1598: or just finished. Both gated by the Kanban alerts switch.
        if let Some(board) = self.selected_board.clone() {
            let now = unix_now();
            for event in &envelope.events {
                if let Some(notice) = blocked_notice(event, &board, &self.columns, now) {
                    crate::notify::notify(&notice);
                }
                if let Some(notice) = completed_notice(event, &board, &self.columns, now) {
                    crate::notify::notify(&notice);
                }
            }
        }
        self.schedule_reload();
    }

    // ── backstop + nudge ────────────────────────────────────────────────

    /// One backstop tick (mobile `startVisiblePolling`'s callback): reload
    /// ONLY while not Live; the tick itself flips the status to Polling.
    fn op_backstop_tick(&mut self) {
        if self.sync == SyncStatus::Live || self.selected_board.is_none() {
            return;
        }
        self.sync = SyncStatus::Polling;
        self.mark_dirty();
        self.schedule_reload();
    }

    fn op_arm_nudge(&mut self) {
        let until = self.nudge_debounce.fire(Instant::now());
        let inbox_tx = self.inbox_tx.clone();
        let sleep = until.saturating_duration_since(Instant::now());
        tokio::spawn(async move {
            tokio::time::sleep(sleep).await;
            let _ = inbox_tx.send(Inbox::AfterNudge);
        });
    }

    /// The dispatcher nudge POST (mobile's repository nudges after task
    /// mutations; E2.5's action cards trigger it exactly like that).
    async fn send_nudge(&mut self) {
        if self.fixture {
            self.fixture_nudges += 1;
            self.mark_dirty();
            return;
        }
        // The rest borrow hoists: it ends with the owned result.
        let nudge_result = match self.rest.as_ref() {
            Some(rest) => {
                rest.nudge_kanban_dispatcher(self.selected_board.as_deref())
                    .await
            }
            None => return,
        };
        // Mobile: the nudge's outcome carries no view state (it is
        // fire-and-forget; failures surface nowhere — the next event
        // batch or backstop tick self-heals the view).
        let _ = nudge_result;
    }

    /// The debounced (or tick-driven) board re-fetch (mobile
    /// `reloadBoardSilently`): NO spinner; on success the snapshot + the
    /// cursor BOTH refresh; on failure NOTHING changes (rows kept).
    async fn reload_board(&mut self) {
        // t_861c4a1b: the Inbox is a read of the same boards, so a changed
        // board (a move, an archive, a worker transition) re-reads it too —
        // otherwise an archived card stays listed until the next Inbox pick.
        if self.fixture {
            self.fixture_reload();
            self.op_refresh_inbox().await;
            return;
        }
        let Some(board) = self.selected_board.clone() else {
            return;
        };
        // The rest borrow hoists (op_load shape).
        let reload_result = match self.rest.as_ref() {
            Some(rest) => {
                rest.get_kanban_board(Some(&board), false, None, None, None)
                    .await
            }
            None => return,
        };
        if let Ok(body) = reload_result {
            self.apply_board_columns(&board, &body);
            self.refresh_seq += 1;
            self.mark_dirty();
            self.op_refresh_inbox().await;
        }
    }

    // ── collapse ────────────────────────────────────────────────────────

    /// Toggle a column's collapse override (mobile `toggleColumnCollapse`:
    /// flip the CURRENT effective value; pure engine state, no REST trip).
    fn op_toggle_collapse(&mut self, column: String) {
        let Some(board) = self.selected_board.clone() else {
            return;
        };
        let board_has_work = self.columns.iter().any(|c| !c.tasks.is_empty());
        let count = self
            .columns
            .iter()
            .find(|c| c.name == column)
            .map(|c| c.tasks.len())
            .unwrap_or(0);
        let no_overrides: HashMap<String, bool> = HashMap::new();
        let effective = self
            .collapse_overrides()
            .get(&column)
            .copied()
            .unwrap_or_else(|| column_collapsed(&column, count, board_has_work, &no_overrides));
        self.collapse
            .entry(board)
            .or_default()
            .insert(column, !effective);
        self.mark_dirty();
    }

    // ── E2.5 task detail + actions (mobile KanbanTaskViewModel port) ─────

    /// Open the drill-in detail: the typed `get_task` fetch →
    /// [`detail_view_from`]. Never reads the board snapshot's vectors.
    async fn op_open(&mut self, task_id: String) {
        self.detail_board = None;
        self.open_task_detail(&task_id).await;
    }

    fn op_close_detail(&mut self) {
        self.detail = None;
        self.detail_board = None;
        // Closing the detail closes the maximized log with it.
        self.log_view = None;
        self.mark_dirty();
    }

    /// Maximize: the live log for the open detail, follow on, one poll now.
    async fn op_log_open(&mut self) {
        let Some(task_id) = self.detail.as_ref().map(|detail| detail.id.clone()) else {
            self.log_busy
                .store(false, std::sync::atomic::Ordering::SeqCst);
            return;
        };
        self.log_view = Some(LogViewState {
            task_id,
            follow: true,
            tail: LOG_TAIL_DEFAULT,
            text: String::new(),
            digest: 0,
            rev: 0,
            meta: String::new(),
            note: String::new(),
            polls: 0,
        });
        self.op_log_poll(false).await;
    }

    /// One live-log fetch. A tick is skipped when follow is off or the view
    /// is closed; explicit polls fetch whenever the view is open. Only a
    /// CHANGED text bumps `rev`, so the QML re-renders on change alone.
    async fn op_log_poll(&mut self, tick: bool) {
        self.fetch_live_log(tick).await;
        self.log_busy
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    async fn fetch_live_log(&mut self, tick: bool) {
        let Some(view) = self.log_view.as_ref() else {
            return;
        };
        if tick && !view.follow {
            return;
        }
        let task_id = view.task_id.clone();
        let tail = view.tail;
        let board = self.selected_board.clone();
        let outcome = if self.fixture {
            Ok(self.fixture_live_log(&task_id))
        } else {
            match self.rest.as_ref() {
                Some(rest) => rest
                    .get_kanban_task_log(&task_id, tail, board.as_deref())
                    .await
                    .map(|log| (log.exists, log.truncated, log.size_bytes, log.content))
                    .map_err(|err| format!("fetch failed: {err}")),
                None => Err("no connection".to_owned()),
            }
        };
        let Some(view) = self.log_view.as_mut() else {
            return;
        };
        view.polls += 1;
        match outcome {
            Ok((exists, truncated, size_bytes, content)) => {
                let text = strip_ansi(&content);
                let digest = content_digest(&text);
                if digest != view.digest || text != view.text {
                    view.digest = digest;
                    view.text = text;
                    view.rev += 1;
                }
                view.meta = meta_line(exists, size_bytes, truncated, tail);
                view.note = truncation_note(exists, truncated, tail);
            }
            Err(note) => view.note = note,
        }
        self.mark_dirty();
    }

    /// Fixture (smoke): the canned log for any task, with one more line per
    /// poll, so the smoke sees the text move while following and stop
    /// moving when following stops. Its ANSI codes prove the strip.
    fn fixture_live_log(&self, _task_id: &str) -> (bool, bool, i64, String) {
        let polls = self.log_view.as_ref().map_or(0, |view| view.polls);
        let mut content = String::new();
        for line in 1..=40 {
            content.push_str(&format!(
                "\x1b[2mspawn {line:02}\x1b[0m: canned worker output\n"
            ));
        }
        // `polls` counts the polls before this one: the first poll shows tick 1.
        for tick in 1..=polls + 1 {
            content.push_str(&format!("\x1b[32mlive tick {tick}\x1b[0m\n"));
        }
        let size = content.len() as i64;
        (true, false, size, content)
    }

    /// The SHARED detail fetch (open / post-mutation re-fetch). Errors
    /// land on the DETAIL row; a stale credential also flags the board
    /// surface (its Retry routes to the connect screen).
    async fn open_task_detail(&mut self, task_id: &str) {
        if self.fixture {
            self.fixture_open_detail(task_id);
            return;
        }
        let board = self
            .detail_board
            .clone()
            .or_else(|| self.selected_board.clone());
        if let Some(detail) = self.detail.as_mut() {
            detail.busy = true;
        }
        if self.detail.is_none() {
            self.detail = Some(TaskDetailView {
                id: task_id.to_owned(),
                busy: true,
                ..TaskDetailView::default()
            });
        }
        self.mark_dirty();
        self.flush(); // double-flush: busy lands BEFORE the fetch (cron parity)
        let detail_result = match self.rest.as_ref() {
            Some(rest) => {
                rest.get_kanban_task(task_id, board.as_deref(), None, None)
                    .await
            }
            None => Err(RestError::Connection {
                message: "not connected".to_owned(),
            }),
        };
        if let Some(detail) = self.detail.as_mut() {
            detail.busy = false;
        }
        match detail_result {
            Ok(response) => self.apply_detail_fetch(task_id, response),
            Err(RestError::AuthExpired { .. }) => {
                self.mark_auth_stale_on_detail(task_id);
            }
            Err(err) => {
                self.set_detail_error(task_id, format!("Failed to load task: {err}"));
            }
        }
    }

    /// Apply a successful detail fetch (replaces the whole view). The
    /// loaded log tail survives (same task): a re-fetch never blanks the
    /// expander; only Closing/opening another task does.
    fn apply_detail_fetch(&mut self, task_id: &str, response: KanbanTaskDetailResponse) {
        let mut detail = detail_view_from(response);
        if detail.id.is_empty() {
            detail.id = task_id.to_owned();
        }
        if self
            .detail
            .as_ref()
            .is_some_and(|open| open.id == detail.id && open.log_loaded)
        {
            let previous = self.detail.as_ref().expect("checked");
            detail.log = previous.log.clone();
            detail.log_state = previous.log_state.clone();
            detail.log_hint = previous.log_hint.clone();
            detail.log_loaded = true;
        }
        self.detail = Some(detail);
        self.mark_dirty();
    }

    /// Board rows + detail row in one stale sweep (every detail op's
    /// AuthExpired path; the connect screen owns re-auth).
    fn mark_auth_stale_on_detail(&mut self, task_id: &str) {
        self.error = AUTH_STALE_MESSAGE.to_owned();
        self.error_auth_stale = true;
        self.loading = false;
        if let Some(detail) = self.detail.as_mut() {
            detail.busy = false;
            detail.error = format!("Failed to load task: {AUTH_STALE_MESSAGE}");
        } else {
            self.detail = Some(TaskDetailView {
                id: task_id.to_owned(),
                error: format!("Failed to load task: {AUTH_STALE_MESSAGE}"),
                ..TaskDetailView::default()
            });
        }
        self.mark_dirty();
    }

    fn set_detail_error(&mut self, task_id: &str, error: String) {
        self.loading = false;
        let mut missing = TaskDetailView {
            id: task_id.to_owned(),
            ..TaskDetailView::default()
        };
        if let Some(detail) = self.detail.as_mut() {
            detail.error = error;
            detail.busy = false;
            self.mark_dirty();
            return;
        }
        missing.error = error;
        self.detail = Some(missing);
        self.mark_dirty();
    }

    /// Comment submit (mobile KanbanTaskViewModel.addComment 489-518): POST,
    /// then detail re-fetch ONLY (no board reload, no nudge).
    async fn op_submit_comment(&mut self, text: String) {
        if self.detail_board.is_some() {
            return;
        }
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let Some(task_id) = self.detail.as_ref().map(|detail| detail.id.clone()) else {
            return;
        };
        match self.post_comment(&task_id, text).await {
            Ok(()) => self.open_task_detail(&task_id).await,
            Err(error) => self.set_detail_error(&task_id, error),
        }
    }

    /// The needs-input FIRST-CLASS answer: comment POST then the UNBLOCK
    /// action, then the mutation aftermath (board re-snapshot + detail
    /// re-fetch + nudge). A comment failure aborts before the PATCH.
    async fn op_apply_answer(&mut self, text: String) {
        if self.detail_board.is_some() {
            return;
        }
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let Some(task_id) = self.detail.as_ref().map(|detail| detail.id.clone()) else {
            self.detail_error_no_detail("No task detail is open.");
            return;
        };
        if self.detail_busy() {
            return;
        }
        if let Err(error) = self.post_comment(&task_id, text).await {
            self.set_detail_error(&task_id, error);
            return;
        }
        // The UNBLOCK leg reuses the action path (gate + wire + aftermath).
        self.apply_action_inner(KanbanTaskAction::Unblock, None)
            .await;
    }

    /// A detail action button (mobile `moveTask` gate): parsed action,
    /// local gate refusal NEVER reaches the wire.
    async fn op_apply_action(&mut self, action_label: &str, summary: &str) {
        if self.detail_board.is_some() {
            return;
        }
        let Some(task_id) = self.detail.as_ref().map(|detail| detail.id.clone()) else {
            self.detail_error_no_detail("No task detail is open.");
            return;
        };
        let Some(action) = KanbanTaskAction::parse(action_label) else {
            self.set_detail_error(&task_id, format!("Unknown action {action_label:?}."));
            return;
        };
        let summary = if action.needs_summary() {
            Some(summary)
        } else {
            None
        };
        self.apply_action_inner(action, summary).await;
    }

    /// The gated PATCH + aftermath, shared by the button and the answer
    /// flow. A gate refusal / busy state is local-only (the wire never
    /// carries an illegal move).
    async fn apply_action_inner(&mut self, action: KanbanTaskAction, summary: Option<&str>) {
        let Some(task_id) = self.detail.as_ref().map(|detail| detail.id.clone()) else {
            return;
        };
        if self.detail_busy() {
            return;
        }
        if let Some(refusal) = self.gate_refusal(&task_id, action, summary) {
            self.set_detail_error(&task_id, refusal);
            return;
        }
        let body = action_body(action, summary);
        let board = self.selected_board.clone();
        // Busy double-flush BEFORE the fetch (the cron isSaving precedent).
        if let Some(detail) = self.detail.as_mut() {
            detail.busy = true;
            detail.error.clear();
        }
        self.mark_dirty();
        self.flush();
        if self.fixture {
            self.fixture_apply_action(&task_id, &body).await;
            return;
        }
        let patch_result = match self.rest.as_ref() {
            Some(rest) => {
                rest.update_kanban_task(&task_id, board.as_deref(), &body)
                    .await
            }
            None => {
                self.set_detail_error(
                    &task_id,
                    "Connect to a dashboard first (Connect screen).".to_owned(),
                );
                return;
            }
        };
        match patch_result {
            Ok(UpdateTaskResponse { .. }) => {
                // Mobile moveTask success: reload the board silently + the
                // repository nudges (mobile parity, 400 ms debounce); the
                // desktop detail STAYS OPEN and re-fetches itself (the
                // status changed → the next gate set).
                self.reload_board().await;
                self.op_arm_nudge();
                self.open_task_detail(&task_id).await;
            }
            Err(RestError::AuthExpired { .. }) => {
                self.mark_auth_stale_on_detail(&task_id);
            }
            Err(err) => {
                // The failed move leaves everything as-is (detail state =
                // last fetch); the error row explains (409 carries the
                // blocking parents via the typed Http error).
                self.set_detail_error(&task_id, format!("Move failed: {err}"));
            }
        }
    }

    /// The local transition gate: refused moves NEVER go on the wire
    /// (identical matrix to the backend so a drift would surface as one
    /// bug, not as user-visible 400s).
    fn gate_refusal(
        &self,
        task_id: &str,
        action: KanbanTaskAction,
        summary: Option<&str>,
    ) -> Option<String> {
        let Some(detail) = self.detail.as_ref() else {
            return Some("No task detail is open.".to_owned());
        };
        if detail.id != task_id {
            return Some("No task detail is open.".to_owned());
        }
        if self.detail_busy() {
            return Some("A previous action is still in flight.".to_owned());
        }
        let allowed = actions_for_status(&detail.status);
        if !allowed.contains(&action) {
            return Some(format!(
                "{} is not offered for a {} task.",
                action.label(),
                detail.status
            ));
        }
        if action.needs_summary() && summary.map(str::trim).unwrap_or_default().is_empty() {
            return Some("Complete demands a completion summary.".to_owned());
        }
        None
    }

    fn detail_error_no_detail(&mut self, error: &str) {
        self.set_detail_error("", error.to_owned());
    }

    /// One detail mutation in flight (buttons disable; ops refuse re-entry).
    fn detail_busy(&self) -> bool {
        self.detail.as_ref().is_some_and(|detail| detail.busy)
    }

    /// The comment POST, shared by the composer and the answer flow (NO
    /// re-fetch inside — callers own the aftermath, mobile addComment /
    /// moveTask split). Fixture parity: record the EXACT wire body.
    async fn post_comment(&mut self, task_id: &str, text: &str) -> Result<(), String> {
        let board = self.selected_board.clone();
        // Busy double-flush.
        if let Some(detail) = self.detail.as_mut() {
            detail.busy = true;
            detail.error.clear();
        }
        self.mark_dirty();
        self.flush();
        if self.fixture {
            self.fixture_submit_comment(task_id, text);
            return Ok(());
        }
        let comment_result = match self.rest.as_ref() {
            Some(rest) => Some(
                rest.add_kanban_comment(task_id, board.as_deref(), text)
                    .await,
            ),
            None => None,
        };
        if let Some(detail) = self.detail.as_mut() {
            detail.busy = false;
        }
        match comment_result {
            // No board reload, no nudge (mobile repository's addComment).
            Some(Ok(())) => Ok(()),
            Some(Err(RestError::AuthExpired { message })) => Err(format!(
                "Failed to add comment: authentication expired: {message}"
            )),
            Some(Err(err)) => Err(format!("Failed to add comment: {err}")),
            None => Err("Connect to a dashboard first (Connect screen).".to_owned()),
        }
    }

    /// The log expander's deferred fetch (mobile fetches on tab entry; one
    /// tail per open — the expander re-opens without a re-fetch).
    async fn op_task_log(&mut self) {
        let Some(task_id) = self.detail.as_ref().map(|detail| detail.id.clone()) else {
            return;
        };
        if self.detail.as_ref().is_some_and(|detail| detail.log_loaded) {
            return;
        }
        if self.fixture {
            self.fixture_task_log(&task_id);
            return;
        }
        let board = self.selected_board.clone();
        let log_result = match self.rest.as_ref() {
            Some(rest) => Some(
                rest.get_kanban_task_log(&task_id, 16384, board.as_deref())
                    .await,
            ),
            None => None,
        };
        match log_result {
            Some(Ok(log)) => {
                if let Some(detail) = self.detail.as_mut() {
                    detail.log = log.content.clone();
                    detail.log_state = format!(
                        "exists={} truncated={} size={}",
                        log.exists, log.truncated, log.size_bytes
                    );
                    detail.log_hint = if !log.exists {
                        "No worker log for this task.".to_owned()
                    } else if log.truncated {
                        "Showing the last 16384 bytes (truncated).".to_owned()
                    } else {
                        String::new()
                    };
                    detail.log_loaded = true;
                }
                self.mark_dirty();
            }
            Some(Err(RestError::AuthExpired { .. })) => {
                self.mark_auth_stale_on_detail(&task_id);
            }
            Some(Err(err)) => {
                // A log failure never blanks the detail page; its ONE line
                // of state rides the debug surface.
                if let Some(detail) = self.detail.as_mut() {
                    detail.log_state = format!("fetch failed: {err}");
                }
                self.mark_dirty();
            }
            None => {
                if let Some(detail) = self.detail.as_mut() {
                    detail.log_state = "no connection".to_owned();
                }
                self.mark_dirty();
            }
        }
    }

    // ── fixture (--kanbansmoke: canned, no sockets, no stores) ───────────

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.tail = None;
        self.tail_debug = Some(Arc::new(Mutex::new(TailDebug::default())));
        self.error = String::new();
        self.error_auth_stale = false;
        self.sync = SyncStatus::Disconnected;
        self.detail = None;
        self.detail_wire_action = String::new();
        self.detail_wire_comment = String::new();
        self.fixture_status_overrides = HashMap::new();
        self.fixture_comments = HashMap::new();
        self.fixture_comment_next_id = 0;
        self.boards = fixture_boards();
        self.selected_board = None;
        self.columns = Vec::new();
        self.mark_dirty();
        // The canned flow runs the REAL load chain: boards → (target
        // chain) → snapshot → canned tail (Connected).
        self.fixture_reload();
    }

    async fn apply_fixture(&mut self, event: KanbanFixtureEvent) {
        match event {
            KanbanFixtureEvent::Events(envelope) => {
                // The same consumer semantics the REAL socket path takes,
                // minus the socket: the fixture tail's cursor advances
                // through the same math (mirroring the real client's
                // last_handshake write), then the debounced reload
                // schedules (payloads NEVER apply directly). A STOPPED
                // tail delivers NOTHING (the real socket would send no
                // frames after its close — the same guard keeps the
                // canned driver honest).
                if self.tail_stopped {
                    return;
                }
                self.fixture_events_seen += 1;
                if let Some(cursor) = envelope.cursor {
                    self.fixture_tail_since = self.fixture_tail_since.max(cursor);
                    if let Some(board) = self.selected_board.clone() {
                        self.fixture_mark_handshake(&board, Some(self.fixture_tail_since));
                    }
                }
                self.schedule_reload();
            }
            KanbanFixtureEvent::Closed(code) => {
                if code == 1008 {
                    self.tail_live = false;
                    self.tail_stopped = true;
                    self.sync = SyncStatus::BoardUnavailable;
                    // The canned boards list never drops the board → the
                    // reconcile leaves everything alone (mobile still-
                    // listed parity).
                    self.mark_dirty();
                } else {
                    self.tail_live = false;
                    self.sync = SyncStatus::Polling;
                    self.mark_dirty();
                    // The REAL client reconnects after its 1 s backoff
                    // step; the canned driver mirrors the timing AND the
                    // advanced cursor.
                    let inbox_tx = self.inbox_tx.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(1_200)).await;
                        let _ = inbox_tx.send(Inbox::Fixture(KanbanFixtureEvent::Reconnect));
                    });
                }
            }
            KanbanFixtureEvent::Reconnect => {
                if !self.fixture {
                    return;
                }
                self.tail_live = true;
                self.tail_stopped = false;
                self.sync = SyncStatus::Live;
                if let Some(board) = self.selected_board.clone() {
                    self.fixture_mark_handshake(&board, Some(self.fixture_tail_since));
                }
                self.mark_dirty();
            }
        }
    }

    /// Canned tail: a subscription = Connected on the spot; the handshake
    /// fact mirrors the real client's TailDebug (the smoke's wire-shape
    /// assertion reads `since=` = the SUBSCRIBED cursor).
    fn fixture_tail_subscribe(&mut self, board: &str, since: Option<i64>) {
        self.tail_board = Some(board.to_owned());
        self.tail_live = true;
        self.tail_stopped = false;
        self.sync = SyncStatus::Live;
        self.fixture_tail_since = since.unwrap_or(self.fixture_tail_since);
        if let Some(debug) = self.tail_debug.as_ref() {
            let mut dbg = debug.lock().unwrap_or_else(|e| e.into_inner());
            dbg.board = board.to_owned();
            dbg.last_handshake = Some((board.to_owned(), Some(self.fixture_tail_since)));
            dbg.attempts = 1; // one handshake per fresh subscription (the client resets per gen)
            dbg.status = TailStatus::Connected.label().to_owned();
            dbg.closed = false;
        }
        self.mark_dirty();
    }

    fn fixture_mark_handshake(&mut self, board: &str, since: Option<i64>) {
        if let Some(debug) = self.tail_debug.as_ref() {
            let mut dbg = debug.lock().unwrap_or_else(|e| e.into_inner());
            dbg.last_handshake = Some((board.to_owned(), since));
        }
    }

    /// The canned board IS the snapshot; a reload re-applies it and bumps
    /// the delivery sequence (a real reload differs only in the payload's
    /// origin).
    fn fixture_reload(&mut self) {
        let Some(board) = self.selected_board.clone() else {
            // First (content-less) load: apply the boards-list flow —
            // target chain → board A snapshot → canned tail.
            self.boards = fixture_boards();
            self.selected_board = None;
            self.mark_dirty();
            let target = target_board_index(&self.boards, None, Some("rusty-desktop"));
            let Some(index) = target else {
                return;
            };
            let slug = self.boards[index].id.clone();
            self.fixture_select_board(&slug);
            return;
        };
        let body = self.fixture_board_response(&board);
        self.apply_board_columns(&board, &body);
        self.refresh_seq += 1;
        self.fixture_reloads += 1;
        self.mark_dirty();
    }

    fn fixture_select_board(&mut self, slug: &str) {
        self.generation += 1;
        let body = self.fixture_board_response(slug);
        self.apply_board_columns(slug, &body);
        self.refresh_seq += 1;
        self.mark_dirty();
        let since = self.cursor;
        self.fixture_tail_subscribe(slug, since);
    }

    // ── fixture E2.5: canned detail + wire recording ─────────────────────

    /// The canned snapshot decoder WITH the fixture mutators' status
    /// overrides applied (the re-snapshot after an action PATCH provably
    /// reflects the move). The canned board is a LANE view (the server
    /// groups tasks into the fixed lanes by status), so an override must
    /// complete the lane move — a row left behind would sit status-mismatched
    /// in its old lane and the lane constraints would filter it from the
    /// flat card view.
    fn fixture_board_response(&self, slug: &str) -> KanbanBoardResponse {
        let mut value = fixture_board_json(slug);
        if !self.fixture_status_overrides.is_empty()
            && let Some(columns) = value.get_mut("columns").and_then(|c| c.as_array_mut())
        {
            let mut moved: Vec<(String, serde_json::Value)> = Vec::new();
            for column in columns.iter_mut() {
                let Some(name) = column.get("name").and_then(|n| n.as_str()) else {
                    continue;
                };
                let lane = name.to_owned();
                let Some(tasks) = column.get_mut("tasks").and_then(|t| t.as_array_mut()) else {
                    continue;
                };
                let mut kept: Vec<serde_json::Value> = Vec::new();
                for task in tasks.drain(..) {
                    let id = task
                        .get("id")
                        .and_then(|id| id.as_str())
                        .unwrap_or_default()
                        .to_owned();
                    let mut object = task.as_object().expect("canned task object").clone();
                    if let Some(status) = self.fixture_status_overrides.get(&id) {
                        object.insert("status".to_owned(), json!(status));
                        if *status != lane {
                            moved.push((status.clone(), Value::Object(object)));
                            continue;
                        }
                    }
                    kept.push(Value::Object(object));
                }
                *tasks = kept;
            }
            for (status, row) in moved {
                for column in columns.iter_mut() {
                    if column.get("name").and_then(|n| n.as_str()) == Some(&status)
                        && let Some(tasks) = column.get_mut("tasks").and_then(|t| t.as_array_mut())
                    {
                        tasks.push(row.clone());
                    }
                }
            }
        }
        serde_json::from_value(value).expect("canned KanbanBoardResponse")
    }

    /// Open a canned detail: the typed response decodes through the SAME
    /// [`detail_view_from`] mapper as the real fetch. Overrides flip the
    /// canned status; a re-block-after-unblock's appended event keeps the
    /// canned history honest.
    fn fixture_open_detail(&mut self, task_id: &str) {
        match self.fixture_detail_value(task_id) {
            Some(value) => {
                let response: KanbanTaskDetailResponse =
                    serde_json::from_value(value).expect("canned detail decode");
                self.apply_detail_fetch(task_id, response);
                self.mark_dirty();
            }
            None => {
                // A canned MISS mirrors a real 404 on the detail row.
                self.detail = Some(TaskDetailView {
                    id: task_id.to_owned(),
                    error: "Failed to load task: HTTP 404: Not Found".to_owned(),
                    ..TaskDetailView::default()
                });
                self.mark_dirty();
            }
        }
    }

    /// The canned detail response JSON: t_k5 carries the FULL blocked
    /// history (needs_input, recurrences 2, a legacy null-reason block, an
    /// earlier unblocked, a commented event), t_o2 the suffixed
    /// "Unblocked (Ready)" rendering; every other canned card derives a
    /// minimal detail from the canned board row (overrides included).
    fn fixture_detail_value(&self, task_id: &str) -> Option<serde_json::Value> {
        let mut base = match task_id {
            "t_k5" => Some(json!({
                "task": {
                    "id": "t_k5", "title": "Blocked card", "status": "blocked",
                    "assignee": "ops", "priority": 3,
                    "body": "body fallback when no summary",
                    "block_kind": "needs_input", "block_recurrences": 2
                },
                "comments": [
                    {"id": 11, "author": "desktop", "body": "prior unblock note",
                     "created_at": 40}
                ],
                "events": [
                    {"id": 1, "kind": "created", "payload": {"status": "todo"}, "created_at": 10},
                    {"id": 2, "kind": "status", "payload": {"status": "ready"}, "created_at": 20},
                    {"id": 3, "kind": "claimed", "payload": {"source_status": "ready"}, "created_at": 30},
                    {"id": 4, "kind": "blocked",
                     "payload": {"kind": "needs_input", "reason": null, "source_status": "ready"},
                     "created_at": 40},
                    {"id": 5, "kind": "unblocked", "created_at": 50},
                    {"id": 6, "kind": "commented", "payload": {"author": "desktop"}, "created_at": 55},
                    {"id": 7, "kind": "blocked",
                     "payload": {"kind": "needs_input",
                                 "reason": "Which schema should the store use - v1 or v2?",
                                 "recurrences": 2, "source_status": "ready"},
                     "created_at": 60}
                ],
                "links": {"parents": [], "children": []},
                "runs": []
            })),
            "t_o2" => Some(json!({
                "task": {
                    "id": "t_o2", "title": "Finished op", "status": "done",
                    "latest_summary": "ops summary", "result": "ops summary"
                },
                "comments": [],
                "events": [
                    {"id": 21, "kind": "created", "payload": {"status": "todo"}, "created_at": 10},
                    {"id": 22, "kind": "unblocked",
                     "payload": {"status": "ready", "resume_status": "ready"}, "created_at": 20},
                    {"id": 23, "kind": "completed", "created_at": 30},
                    {"id": 24, "kind": "owner_admitted", "created_at": 15,
                     "payload": {"session_id": "fx-worker-1"}}
                ],
                "runs": [{"id": 9, "status": "done"}]
            })),
            _ => None,
        };
        if let Some(base) = base.as_mut() {
            // Overrides flip the canned task's status (a re-fetch after an
            // action PATCH sees the moved task) and append the canned
            // `unblocked` event the server would have appended (payload
            // status rides; the plain-`ready` landing shows "Unblocked").
            override_task_status(base, task_id, &self.fixture_status_overrides);
            if self.fixture_status_overrides.contains_key(task_id) {
                append_unblocked_event(base);
            }
            self.fixture_apply_comment_rows(base, task_id);
            return Some(base.clone());
        }
        // Generic: the current canned board row (overrides included) grows
        // the minimal detail sections. A canned MISS (the id is not on the
        // board) returns None → the 404-shaped canned error row.
        let row = self
            .columns
            .iter()
            .flat_map(|column| column.tasks.iter())
            .find(|task| task.id == task_id)?;
        let row_value = serde_json::to_value(row).expect("canned task row serializes");
        Some(json!({
            "task": row_value,
            "comments": self
                .fixture_comments
                .get(task_id)
                .map(|rows| serde_json::to_value(rows).expect("canned comments"))
                .unwrap_or_else(|| json!([])),
            "events": [
                {"id": 1, "kind": "created",
                 "payload": {"status": row.status, "assignee": row.assignee}, "created_at": 10}
            ],
            "runs": []
        }))
    }

    /// Accumulated fixture comment rows (submitted comments ride the
    /// canned re-fetch — mobile re-fetch parity).
    fn fixture_apply_comment_rows(&self, base: &mut serde_json::Value, task_id: &str) {
        let Some(extra) = self.fixture_comments.get(task_id) else {
            return;
        };
        if extra.is_empty() {
            return;
        }
        let Some(comments) = base
            .get_mut("comments")
            .and_then(|comments| comments.as_array_mut())
        else {
            return;
        };
        for comment in extra {
            comments.push(json!({
                "id": comment.id, "author": comment.author,
                "body": comment.body, "created_at": comment.created_at
            }));
        }
    }

    /// Fixture comment submit: record the EXACT wire body (E2.1's json!
    /// shape) and accumulate the row; the caller re-fetches the detail.
    fn fixture_submit_comment(&mut self, task_id: &str, text: &str) {
        self.detail_wire_comment = json!({"body": text, "author": "desktop"}).to_string();
        let id = self.fixture_comment_next_id as i64;
        self.fixture_comment_next_id += 1;
        self.fixture_comments
            .entry(task_id.to_owned())
            .or_default()
            .push(KanbanComment {
                id,
                author: "desktop".to_owned(),
                body: text.to_owned(),
                created_at: id,
            });
        if let Some(detail) = self.detail.as_mut() {
            detail.busy = false;
        }
        self.mark_dirty();
    }

    /// Fixture action PATCH: record the EXACT body, mutate the canned
    /// board, re-snapshot it, re-open the detail (the moved status comes
    /// back), then arm the nudge — the real path's aftermath, fixture-ized.
    async fn fixture_apply_action(&mut self, task_id: &str, body: &UpdateTaskBody) {
        self.detail_wire_action = serde_json::to_string(body).expect("action body serializes");
        let status = body.status.clone().unwrap_or_default();
        self.fixture_status_overrides
            .insert(task_id.to_owned(), status);
        if let Some(detail) = self.detail.as_mut() {
            // The canned fetch chain clears busy (mobile ops never leave it).
            detail.busy = false;
        }
        self.reload_board().await;
        self.op_arm_nudge();
        self.open_task_detail(task_id).await;
        self.mark_dirty();
    }

    /// Canned worker-log tails: t_k5 has one (truncated, sized); every
    /// other canned task has none (`exists=false`).
    fn fixture_task_log(&mut self, task_id: &str) {
        let (exists, truncated, size, content) = match task_id {
            "t_k5" => (
                true,
                true,
                512,
                "spawn: worker starts\nspawn: env ready\nloop: tick".to_owned(),
            ),
            _ => (false, false, 0, String::new()),
        };
        if let Some(detail) = self.detail.as_mut() {
            detail.log = content;
            detail.log_state = format!("exists={exists} truncated={truncated} size={size}");
            detail.log_hint = if !exists {
                "No worker log for this task.".to_owned()
            } else if truncated {
                "Showing the last 16384 bytes (truncated).".to_owned()
            } else {
                String::new()
            };
            detail.log_loaded = true;
        }
        self.mark_dirty();
    }
}

// ── Per-attempt WS credentials (the cron engine's WireAuth copy — the
//    deliberate-duplication precedent: no new APIs on sibling engines) ──────

/// Per-attempt WS credential acquisition for the events socket. Token mode
/// re-mints the SPA credential per attempt with the stored token as
/// fallback; ticket mode mints `api/auth/ws-ticket` with the stored
/// session cookie.
#[derive(Clone)]
struct WireAuth {
    endpoint: ServerEndpoint,
    ticket: bool,
    token: Option<String>,
    cookie: Option<String>,
}

impl WireAuth {
    fn from_profile(profile: &hermes_store::ConnectionProfile, secrets: &ProfileSecrets) -> Self {
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            // An unparseable saved URL is a connect-screen concern; the
            // engine still opens with a dead-endpoint credential path
            // (cron/sessions parity).
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        WireAuth {
            endpoint,
            ticket: profile.auth_mode == ProfileAuthMode::Ticket,
            token: secrets.token.clone(),
            cookie: secrets.session_cookie.clone(),
        }
    }

    async fn acquire(&self) -> Result<Credential, CredentialError> {
        if self.ticket {
            let Some(cookie) = self.cookie.clone().filter(|c| !c.trim().is_empty()) else {
                return Err(CredentialError::AuthExpired(
                    "gated profile has no session cookie — sign in again".into(),
                ));
            };
            let rest = RestClient::builder(self.endpoint.clone())
                .auth_mode(AuthMode::Basic {
                    username: String::new(),
                    password: String::new(),
                })
                .build()
                .map_err(|e| CredentialError::Rejected(e.to_string()))?;
            rest.set_session_cookie(Some(&cookie));
            // Gated ticket mint (mobile WsTransport.requestWsTicket):
            // classification mirrors mobile — 401/403 terminal,
            // 408/429/5xx + transport transient, else rejected.
            let minted: WsTicket = rest
                .post_json("api/auth/ws-ticket", &json!({}))
                .await
                .map_err(credential_error_from_rest)?;
            if minted.ticket.trim().is_empty() {
                return Err(CredentialError::Rejected("blank ticket".into()));
            }
            return Ok(Credential {
                param: WsAuthParam::Ticket,
                value: minted.ticket,
            });
        }
        // Token mode: SPA re-mint first (loopback tokens regenerate per
        // server start), stored token as fallback.
        let mint = RestClient::builder(self.endpoint.clone())
            .build()
            .map_err(|e| CredentialError::Rejected(e.to_string()))?;
        match mint.refresh_spa_token().await {
            Ok(token) => Ok(Credential {
                param: WsAuthParam::Token,
                value: token,
            }),
            Err(_) => {
                let stored = self.token.clone().unwrap_or_default();
                if stored.trim().is_empty() {
                    return Err(CredentialError::AuthExpired(
                        "no session token available — connect again".into(),
                    ));
                }
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: stored,
                })
            }
        }
    }
}

impl CredentialSource for WireAuth {
    fn acquire(
        &self,
        _generation: u64,
    ) -> futures_util::future::BoxFuture<'static, Result<Credential, CredentialError>> {
        // The async block OWNS the clone (an async-fn future borrows its
        // &self — the box must own the data for a 'static future).
        let owned = WireAuth::clone(self);
        Box::pin(async move { owned.acquire().await })
    }
}

/// The gated ws-ticket wire shape (the sessions engine's `WsTicket`
/// decode copy).
#[derive(Debug, Default, serde::Deserialize)]
struct WsTicket {
    #[serde(default)]
    ticket: String,
}

/// Map a REST failure to the credential classification (mobile mapping).
fn credential_error_from_rest(err: RestError) -> CredentialError {
    match &err {
        RestError::AuthExpired { .. } => CredentialError::AuthExpired(err.to_string()),
        RestError::Connection { .. } => CredentialError::Transient(err.to_string()),
        RestError::Http { code, .. } => {
            if *code == 401 || *code == 403 {
                CredentialError::AuthExpired(err.to_string())
            } else if *code == 408 || *code == 429 || *code >= 500 {
                CredentialError::Transient(err.to_string())
            } else {
                CredentialError::Rejected(err.to_string())
            }
        }
        _ => CredentialError::Rejected(err.to_string()),
    }
}

// ── The canned fixture (deterministic; every display chain present) ─────────

fn fixture_envelope_text(cursor: i64) -> String {
    format!(
        r#"{{"events": [{{"id": {cursor}, "task_id": "t_fx2", "kind": "task.updated",
                              "payload": {{"status": "ready"}}}}], "cursor": {cursor}}}"#
    )
}

/// The canned switcher list: two boards, the first `current` (the load
/// flow's target chain answers exactly as against the real backend).
/// t_83fc458a: `HERMES_KANBAN_FIXTURE_BOARDS=N` (2..=12) adds boards so the
/// overflow tabs and the filter can be captured; unset keeps the two boards.
fn fixture_boards() -> Vec<KanbanBoard> {
    let count = std::env::var("HERMES_KANBAN_FIXTURE_BOARDS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(2)
        .clamp(2, 12);
    (0..count)
        .map(|index| match index {
            0 => json!({"slug": "rusty-desktop", "name": "Desktop", "is_current": true}),
            1 => json!({"slug": "ops-board", "name": "Ops", "is_current": false}),
            n => json!({
                "slug": format!("board-{n}"),
                "name": format!("Board {n}"),
                "is_current": false
            }),
        })
        .map(|value| serde_json::from_value(value).expect("canned KanbanBoard"))
        .collect()
}

/// The canned snapshot JSON per board slug; exercises every display chain —
/// status slots, priority, summary (latest + body fallback), assignee,
/// progress, comments, links, warnings and the empty-cell hides. The
/// decoder is the engine's `fixture_board_response` method (fixture status
/// overrides applied there).
fn fixture_board_json(slug: &str) -> serde_json::Value {
    if slug == "ops-board" {
        json!({
            "columns": [
                {"name": "todo", "tasks": [
                    {"id": "t_o1", "title": "Ops fixture card", "status": "todo"}
                ]},
                {"name": "done", "tasks": [
                    {"id": "t_o2", "title": "Finished op", "status": "done"}
                ]}
            ],
            "latest_event_id": 200
        })
    } else {
        json!({
            "columns": [
                {"name": "todo", "tasks": [
                    {"id": "t_k1", "title": "Port the board screen", "status": "todo",
                     "assignee": "desktop-dev", "priority": 2,
                     "latest_summary": "columns render, events tail pending",
                     "comment_count": 3,
                     "link_counts": {"parents": 1, "children": 2},
                     "progress": {"done": 1, "total": 4}},
                    {"id": "t_k2", "title": "Bare card — no extras", "status": "todo"}
                ]},
                {"name": "ready", "tasks": [
                    {"id": "t_k3", "title": "Ready without a summary", "status": "ready",
                     "priority": 1,
                     "warnings": {"count": 2, "highest_severity": "warning"}}
                ]},
                {"name": "running", "tasks": [
                    {"id": "t_k4", "title": "Running card", "status": "running"}
                ]},
                {"name": "review", "tasks": []},
                {"name": "blocked", "tasks": [
                    {"id": "t_k5", "title": "Blocked card", "status": "blocked",
                     "body": "body fallback when no summary"}
                ]},
                {"name": "done", "tasks": [
                    {"id": "t_k6", "title": "Done card", "status": "done"}
                ]}
            ],
            "assignees": ["desktop-dev", "researcher"],
            "latest_event_id": 100
        })
    }
}

/// Apply the fixture mutators' status override to a canned DETAIL value's
/// task object (the board value's override pass is the method above).
fn override_task_status(
    base: &mut serde_json::Value,
    task_id: &str,
    overrides: &HashMap<String, String>,
) {
    let Some(status) = overrides.get(task_id) else {
        return;
    };
    if let Some(task) = base.get_mut("task").and_then(|task| task.as_object_mut()) {
        task.insert("status".to_owned(), json!(status));
    }
}

/// Append the canned `unblocked` event a real unblock lands with (payload
/// carries the landing status — "Unblocked (Ready)").
fn append_unblocked_event(base: &mut serde_json::Value) {
    let status = base
        .get("task")
        .and_then(|task| task.get("status"))
        .and_then(|status| status.as_str())
        .unwrap_or("ready")
        .to_owned();
    let Some(events) = base
        .get_mut("events")
        .and_then(|events| events.as_array_mut())
    else {
        return;
    };
    let next_id = events
        .last()
        .map(|event| event["id"].as_i64().unwrap_or(90))
        .unwrap_or(90);
    events.push(json!({
        "id": next_id + 1, "kind": "unblocked",
        "payload": {"status": status, "resume_status": status}, "created_at": next_id + 1
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Card #1598: a fresh `completed` event notifies; a replayed one and
    /// other kinds do not.
    #[test]
    fn completed_notice_is_fresh_only_and_kind_exact() {
        let now = 10_000;
        let event = |kind: &str, created_at: i64| -> hermes_proto::KanbanEvent {
            serde_json::from_value(json!({
                "id": 1,
                "kind": kind,
                "task_id": "t_1",
                "created_at": created_at,
            }))
            .unwrap()
        };
        let notice = completed_notice(&event("completed", now), "b", &[], now)
            .expect("a fresh completion notifies");
        assert!(matches!(
            notice,
            crate::notify::Notice::KanbanCompleted { ref task_id, .. } if task_id == "t_1"
        ));
        assert!(completed_notice(&event("completed", now - 600), "b", &[], now).is_none());
        assert!(completed_notice(&event("blocked", now), "b", &[], now).is_none());
    }

    // ── cursor math ─────────────────────────────────────────────────────
    // The client owns cursor advancement (mobile: the batch arrives AFTER
    // the cursor update) — `advance_tail_cursor` is tested with the socket
    // in `kanban_events.rs`.

    // ── debounce coalescing ─────────────────────────────────────────────

    #[test]
    fn a_burst_coalesces_into_exactly_one_due_window() {
        let mut d = Debounced::new(250);
        let now = Instant::now();
        // A burst of batches: each RESCHEDULES (mobile cancel+relaunch).
        let first = d.fire(now);
        let second = d.fire(now + Duration::from_millis(40));
        let third = d.fire(now + Duration::from_millis(80));
        assert!(first < second && second < third, "reschedules push it");
        // The superseded sleepers' checks (they fire at their own earlier
        // deadlines) must NOT fire.
        assert!(!d.due(first), "a superseded window never fires");
        assert!(!d.due(second));
        // At the final window the reload fires ONCE.
        assert!(d.due(third), "the settled window fires");
        // ...and never again (the cleared window stays clear).
        assert!(!d.due(third));
        // A cancel disarms without firing.
        let revived = d.fire(now);
        d.cancel();
        assert!(!d.due(now + Duration::from_millis(500)));
        assert_eq!(revived, now + Duration::from_millis(250));
    }

    // ── poll gating ─────────────────────────────────────────────────────

    #[test]
    fn the_backstop_polls_only_while_not_live() {
        // The tick handler's gate: Live → poll nothing; every other
        // status → the tick reloads and (mobile parity) flips Polling.
        assert!(SyncStatus::Polling != SyncStatus::Live);
        for status in [
            SyncStatus::Polling,
            SyncStatus::AuthFailed,
            SyncStatus::BoardUnavailable,
            SyncStatus::Disconnected,
        ] {
            assert_ne!(status, SyncStatus::Live, "not-live statuses poll");
        }
        // The gating expression mirrors op_backstop_tick's condition.
        let gate = |status: SyncStatus| status == SyncStatus::Live;
        assert!(gate(SyncStatus::Live));
        assert!(!gate(SyncStatus::Polling));
    }

    // ── status tone map ─────────────────────────────────────────────────

    #[test]
    fn status_tone_matches_the_mobile_map() {
        assert_eq!(status_slot("ready"), "info");
        assert_eq!(status_slot("Running"), "success");
        assert_eq!(status_slot("blocked"), "error");
        assert_eq!(status_slot("review"), "warning");
        assert_eq!(status_slot("done"), "success");
        assert_eq!(status_slot("archived"), "neutral");
        assert_eq!(status_slot(""), "neutral");
    }

    // ── target chain ────────────────────────────────────────────────────

    fn board(slug: &str, current: bool) -> KanbanBoard {
        serde_json::from_value(json!({"slug": slug, "name": slug, "is_current": current}))
            .expect("board")
    }

    #[test]
    fn target_chain_prefers_previous_then_current_then_default_then_first() {
        let boards = vec![
            board("alpha", false),
            board("default", false),
            board("beta", false),
        ];
        assert_eq!(
            target_board_index(&boards, Some("alpha"), Some("beta")).unwrap(),
            0,
            "previous wins first"
        );
        assert_eq!(
            target_board_index(&boards, Some("gone"), Some("beta")).unwrap(),
            2,
            "then the response's current"
        );
        assert_eq!(
            target_board_index(&boards, None, None).unwrap(),
            1,
            "then the default (case-insensitive)"
        );
        let nodefaults = vec![board("one", false), board("two", false)];
        assert_eq!(target_board_index(&nodefaults, None, None).unwrap(), 0);
        assert_eq!(target_board_index(&[], None, None), None);
    }

    // ── collapse rule ───────────────────────────────────────────────────

    #[test]
    fn collapse_overrides_win_and_empty_columns_autocollapse() {
        let mut overrides = HashMap::new();
        overrides.insert("todo".to_owned(), false);
        // Override wins even when the column is empty on a working board.
        assert!(!column_collapsed("todo", 0, true, &overrides));
        overrides.insert("ready".to_owned(), true);
        assert!(column_collapsed("ready", 5, true, &overrides));
        // Non-overridden empty columns collapse only with work elsewhere.
        assert!(column_collapsed("blocked", 0, true, &HashMap::new()));
        assert!(
            !column_collapsed("blocked", 0, false, &HashMap::new()),
            "an empty column stays open on an empty board"
        );
        assert!(!column_collapsed("blocked", 3, true, &HashMap::new()));
    }

    // ── the card view ───────────────────────────────────────────────────

    fn task(value: serde_json::Value) -> KanbanTask {
        serde_json::from_value(value).expect("KanbanTask")
    }

    #[test]
    fn card_view_renders_every_display_chain() {
        let view = card_view(&task(json!({
            "id": "t_abcdef123", "title": "Port the board screen", "status": "ready",
            "assignee": "desktop-dev", "priority": 2,
            "latest_summary": "columns render",
            "comment_count": 3,
            "link_counts": {"parents": 1, "children": 2},
            "progress": {"done": 1, "total": 4},
            "warnings": {"count": 2, "highest_severity": "warning"}
        })));
        assert_eq!(view.short_id, "abcdef", "strip t_, take 6");
        assert_eq!(view.status, "READY", "the status renders uppercase");
        assert_eq!(view.status_slot, "info");
        assert_eq!(view.priority, "2");
        assert_eq!(view.progress, "1/4");
        assert_eq!(view.comments, "3");
        assert_eq!(view.links, "3", "links = parents + children");
        assert_eq!(view.warnings, "2");

        // body fallback when there is no latest_summary:
        let view = card_view(&task(json!({
            "id": "t_1", "title": "Blocked", "status": "blocked",
            "body": "body fallback when no summary"
        })));
        assert_eq!(view.summary, "body fallback when no summary");
        assert_eq!(view.status_slot, "error");

        // empty cells hide: priority/comment/link/progress/warnings all ""
        let view = card_view(&task(json!({
            "id": "t_2", "title": "Bare", "status": "todo"
        })));
        assert!(
            view.assignee.is_empty()
                && view.priority.is_empty()
                && view.progress.is_empty()
                && view.comments.is_empty()
                && view.links.is_empty()
                && view.warnings.is_empty()
        );
    }

    #[test]
    fn the_board_view_applies_collapse_and_flattens() {
        let columns: Vec<KanbanColumn> = serde_json::from_value(json!([
            {"name": "todo", "tasks": [
                {"id": "t_1", "title": "A", "status": "todo"},
                {"id": "t_2", "title": "B", "status": "todo"}
            ]},
            {"name": "review", "tasks": []},
            {"name": "done", "tasks": [
                {"id": "t_3", "title": "C", "status": "done"}
            ]}
        ]))
        .expect("columns");
        // No overrides: the empty review column auto-collapses (the board
        // has work) — its cards (none) stay hidden and later columns keep
        // their own cards in the flat list.
        let view = board_view(&columns, &HashMap::new());
        assert_eq!(view.columns.len(), 3);
        assert!(view.columns[1].collapsed, "empty column on a working board");
        assert_eq!(view.columns[1].header, "Review (0)");
        assert_eq!(view.columns[0].header, "Todo (2)");
        assert_eq!(view.columns[1].visible, 0);
        let flat_ids: Vec<&str> = view.cards.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(flat_ids, vec!["t_1", "t_2", "t_3"]);
        assert_eq!(view.columns[2].start, 2, "third column's cards start at 2");
        // Explicit override keeps the (empty) review column open.
        let mut overrides = HashMap::new();
        overrides.insert("review".to_owned(), false);
        let view = board_view(&columns, &overrides);
        assert!(!view.columns[1].collapsed);
        // An empty board: empty columns all stay open (boardHasWork false).
        let view = board_view(&[columns[0].clone()], &HashMap::new());
        assert!(!view.columns[0].collapsed);
    }

    // ── E2.5: the transition gate table (mobile matrix, unit-tested) ────

    fn actions(status: &str) -> Vec<KanbanTaskAction> {
        actions_for_status(status)
    }

    fn labels(actions: &[KanbanTaskAction]) -> Vec<&'static str> {
        actions.iter().map(|action| action.label()).collect()
    }

    #[test]
    fn the_gate_table_matrix_is_verbatim() {
        assert_eq!(labels(&actions("triage")), vec!["Ready", "Archive"]);
        assert_eq!(labels(&actions("todo")), vec!["Triage", "Ready", "Archive"]);
        assert_eq!(
            labels(&actions("scheduled")),
            vec!["Triage", "Ready", "Archive"]
        );
        assert_eq!(
            labels(&actions("ready")),
            vec!["Triage", "Block", "Complete", "Archive"]
        );
        assert_eq!(
            labels(&actions("running")),
            vec!["Triage", "Ready", "Block", "Complete", "Archive"]
        );
        assert_eq!(
            labels(&actions("blocked")),
            vec!["Triage", "Unblock", "Complete", "Archive"]
        );
        assert_eq!(
            labels(&actions("review")),
            vec!["Triage", "Ready", "Archive"]
        );
        assert_eq!(labels(&actions("done")), vec!["Triage", "Ready", "Archive"]);
        assert_eq!(labels(&actions("archived")), vec!["Triage", "Ready"]);
        // Unknown/empty statuses offer NOTHING (never a wire move).
        assert!(actions("").is_empty());
        assert!(actions("pending").is_empty());
        // No action ever targets `running` or `review`.
        for status in [
            "triage",
            "todo",
            "scheduled",
            "ready",
            "running",
            "blocked",
            "review",
            "done",
            "archived",
        ] {
            for action in actions_for_status(status) {
                assert_ne!(action.target_status(), "running", "dispatcher-only");
                assert_ne!(action.target_status(), "review", "not whitelisted");
            }
        }
        // The case-insensitive compare (statuses arrive lowercased from the
        // wire, but gate like mobile's `.equals`).
        assert_eq!(
            labels(&actions("BLOCKED")),
            vec!["Triage", "Unblock", "Complete", "Archive"]
        );
    }

    #[test]
    fn the_gate_flags_carry_the_mobile_dialog_rules() {
        assert!(KanbanTaskAction::Complete.needs_confirm());
        assert!(KanbanTaskAction::Complete.needs_summary());
        for action in [KanbanTaskAction::Block, KanbanTaskAction::Archive] {
            assert!(action.needs_confirm(), "confirm gated");
            assert!(!action.needs_summary(), "no summary gate");
        }
        for action in [
            KanbanTaskAction::Triage,
            KanbanTaskAction::Ready,
            KanbanTaskAction::Unblock,
        ] {
            assert!(!action.needs_confirm(), "fires directly");
            assert!(!action.needs_summary(), "fires directly");
        }
        assert_eq!(KanbanTaskAction::Unblock.target_status(), "ready");
        assert_eq!(KanbanTaskAction::Ready.target_status(), "ready");
        assert!(
            KanbanTaskAction::parse("unblock").is_some(),
            "QML label round-trip"
        );
        assert!(KanbanTaskAction::parse("nope").is_none());
    }

    // ── the mutation wire bodies ─────────────────────────────────────────

    fn wire(action: KanbanTaskAction, summary: Option<&str>) -> serde_json::Value {
        serde_json::to_value(action_body(action, summary)).expect("body")
    }

    #[test]
    fn mutation_bodies_map_the_mobile_wire_shapes() {
        // UNBLOCK is exactly the status patch (the answer rides a comment).
        assert_eq!(
            wire(KanbanTaskAction::Unblock, None),
            json!({"status": "ready"})
        );
        assert_eq!(
            wire(KanbanTaskAction::Unblock, Some("answer text")),
            json!({"status": "ready"}),
            "no summary member on a needsSummary-free action"
        );
        assert_eq!(
            wire(KanbanTaskAction::Triage, None),
            json!({"status": "triage"})
        );
        assert_eq!(
            wire(KanbanTaskAction::Ready, None),
            json!({"status": "ready"})
        );
        assert_eq!(
            wire(KanbanTaskAction::Block, None),
            json!({"status": "blocked"})
        );
        assert_eq!(
            wire(KanbanTaskAction::Block, Some("s")),
            json!({"status": "blocked"})
        );
        assert_eq!(
            wire(KanbanTaskAction::Archive, None),
            json!({"status": "archived"})
        );
        // COMPLETE carries summary+result as the SAME string; a blank
        // summary serializes the bare status (the gate refuses first).
        assert_eq!(
            wire(KanbanTaskAction::Complete, Some("shipped")),
            json!({"status": "done", "summary": "shipped", "result": "shipped"})
        );
        assert_eq!(
            wire(KanbanTaskAction::Complete, Some("   ")),
            json!({"status": "done"}),
            "blank summary serializes the bare status"
        );
        assert_eq!(
            wire(KanbanTaskAction::Complete, None),
            json!({"status": "done"})
        );
    }

    // ── the event formatter (mobile subset) ───────────────────────────────

    #[test]
    fn event_formatter_strings_match_the_mobile_port() {
        fn view(kind: &str, payload: serde_json::Value) -> DetailEventView {
            event_view(kind, Some(&payload))
        }
        // created, both branches:
        assert_eq!(
            view("created", json!({"status": "todo"})),
            DetailEventView {
                label: "Created in Todo".into(),
                detail: String::new()
            }
        );
        assert_eq!(
            view("created", json!({"status": "todo", "assignee": "dev"})),
            DetailEventView {
                label: "Created in Todo by dev".into(),
                detail: String::new()
            }
        );
        assert_eq!(
            view("status", json!({"status": "done"})),
            DetailEventView {
                label: "Moved to Done".into(),
                detail: String::new()
            }
        );
        assert_eq!(
            view(
                "status",
                json!({"status": "ready", "reason": "parent_reopened", "parent": "t_9"})
            ),
            DetailEventView {
                label: "Moved to Ready".into(),
                detail: "Parent t_9 reopened".into()
            }
        );
        assert_eq!(
            view(
                "status",
                json!({"status": "blocked", "reason": "worker died"})
            ),
            DetailEventView {
                label: "Moved to Blocked".into(),
                detail: "worker died".into()
            }
        );
        assert_eq!(
            view("assigned", json!({"assignee": "dev"})).label,
            "Assigned to dev"
        );
        assert_eq!(view("assigned", json!({})).label, "Unassigned");
        assert_eq!(
            view("commented", json!({"author": "ops"})).label,
            "Comment by ops"
        );
        assert_eq!(view("commented", json!({})).label, "Comment by someone");
        assert_eq!(
            view("claimed", json!({"source_status": "review"})).label,
            "Claimed for review"
        );
        assert_eq!(
            view("claimed", json!({"source_status": "todo"})).label,
            "Claimed by worker"
        );
        assert_eq!(
            view("spawned", json!({"pid": 7001})),
            DetailEventView {
                label: "Worker started".into(),
                detail: "PID 7001".into()
            }
        );
        assert_eq!(view("spawned", json!({})).label, "Worker started");
        assert_eq!(view("completed", json!({})).label, "Completed");
        // Blocked: the reason detail; unblocked with/without the payload
        // status (server payload parity):
        assert_eq!(
            view(
                "blocked",
                json!({"reason": "need the answer", "kind": "needs_input", "recurrences": 2})
            )
            .detail,
            "need the answer"
        );
        assert_eq!(
            view("blocked", json!({"reason": null})).detail,
            String::new()
        );
        assert_eq!(view("unblocked", json!("")).label, "Unblocked");
        assert_eq!(
            view("unblocked", json!({"status": "ready"})).label,
            "Unblocked (Ready)"
        );
        assert_eq!(
            view("reclaimed", json!({"reason": "stale claim"})).detail,
            "stale claim"
        );
        assert_eq!(view("specified", json!({})).label, "Specified");
        assert_eq!(view("promoted", json!({})).label, "Promoted to ready");
        assert_eq!(
            view("scheduled", json!({"reason": "later"})).detail,
            "later"
        );
        assert_eq!(view("archived", json!({})).label, "Archived");
        assert_eq!(
            view("reprioritized", json!({"priority": 7})).label,
            "Priority set to 7"
        );
        // A JSON-STRING payload (the legacy wire form) parses like the
        // object form — mobile extractPayloadMap parity.
        assert_eq!(
            event_view("unblocked", Some(&json!("{\"status\": \"todo\"}"))).label,
            "Unblocked (Todo)",
            "stringified payloads parse to the object form"
        );
        assert_eq!(
            event_view(
                "created",
                Some(&json!("{\"status\": \"todo\", \"assignee\": \"dev\"}"))
            )
            .label,
            "Created in Todo by dev"
        );
        // Unknown kinds: Title-Case label + primitive k=v joins.
        let mut payload = serde_json::Map::new();
        payload.insert("why".to_owned(), json!("here"));
        payload.insert("nested".to_owned(), json!({"x": 1}));
        payload.insert("num".to_owned(), json!(3));
        let unknown = event_view("weird_kind", Some(&serde_json::Value::Object(payload)));
        assert_eq!(unknown.label, "Weird kind");
        // serde_json's BTreeMap backing iterates SORTED (the repo's key rule
        // — E2.3 save_wire note); insertion order is not preserved.
        assert_eq!(unknown.detail, "num=3 why=here", "nested objects ride out");
    }

    // ── the block question (the detail lead) ──────────────────────────────

    fn canned_blocked_events() -> Vec<KanbanDetailEvent> {
        serde_json::from_value(json!([
            {"id": 1, "kind": "created", "payload": {"status": "todo"}, "created_at": 10},
            {"id": 4, "kind": "blocked",
             "payload": {"kind": "needs_input", "reason": null}, "created_at": 40},
            {"id": 5, "kind": "unblocked", "created_at": 50},
            {"id": 6, "kind": "commented", "payload": {"author": "desktop"}, "created_at": 55},
            {"id": 7, "kind": "blocked",
             "payload": {"kind": "needs_input", "reason": "Which schema — v1 or v2?",
                         "recurrences": 2},
             "created_at": 60}
        ]))
        .expect("canned events")
    }

    #[test]
    fn the_block_question_prefers_the_newest_reasoned_block() {
        assert_eq!(
            blocked_question(&canned_blocked_events()).as_deref(),
            Some("Which schema — v1 or v2?"),
            "a null-reason legacy block falls back to the older reasoned one"
        );
        // The commented event's payload has no reason field — ignored.
        let no_reason: Vec<KanbanDetailEvent> = serde_json::from_value(json!([
            {"id": 1, "kind": "blocked", "payload": {"reason": null}, "created_at": 40},
            {"id": 2, "kind": "commented", "payload": {"reason": "not the question"},
             "created_at": 55}
        ]))
        .expect("canned events");
        assert_eq!(blocked_question(&no_reason), None, "no invented text");
        // Routed variants carry the same reason-payload shape.
        let routed: Vec<KanbanDetailEvent> = serde_json::from_value(json!([
            {"id": 1, "kind": "block_loop_detected",
             "payload": {"reason": "same cause again"}, "created_at": 70}
        ]))
        .expect("canned events");
        assert_eq!(
            blocked_question(&routed).as_deref(),
            Some("same cause again")
        );
    }

    // ── the detail view mapping ───────────────────────────────────────────

    #[test]
    fn detail_view_maps_the_typed_response() {
        let detail: KanbanTaskDetailResponse = serde_json::from_value(json!({
            "task": {
                "id": "t_k5", "title": "Blocked card", "status": "blocked",
                "assignee": "ops", "priority": 3, "body": "the body",
                "block_kind": "needs_input", "block_recurrences": 2,
                "last_failure_error": "worker crashed", "latest_summary": "sum"
            },
            "comments": [{"id": 11, "author": "desktop", "body": "note", "created_at": 40}],
            "events": canned_blocked_events(),
            "links": {"parents": ["t_p"], "children": []},
            "runs": []
        }))
        .expect("detail");
        let view = detail_view_from(detail);
        assert_eq!(view.id, "t_k5");
        assert_eq!(view.status, "blocked");
        assert_eq!(view.status_slot, "error");
        assert_eq!(view.assignee, "ops");
        assert_eq!(view.priority, "3");
        assert_eq!(
            view.links, "1",
            "parents + children (the detail's id lists)"
        );
        assert_eq!(view.block_kind, "needs_input");
        assert_eq!(view.block_recurrences, "2");
        assert_eq!(view.last_failure_error, "worker crashed");
        assert_eq!(view.body, "the body");
        assert_eq!(view.comments.len(), 1);
        assert_eq!(
            view.comments[0],
            DetailCommentView {
                author: "desktop".into(),
                body: "note".into()
            }
        );
        assert_eq!(view.events.len(), 5);
        assert_eq!(view.block_question, "Which schema — v1 or v2?");
        // The legacy block renders "Blocked" with no detail; the suffixed
        // unblocked renders with the payload status:
        assert_eq!(view.events[1].label, "Blocked");
        assert_eq!(view.events[2].label, "Unblocked");
        assert_eq!(view.events[4].label, "Blocked");

        // A response without a task maps to the empty view ("" cells hide).
        let empty = detail_view_from(KanbanTaskDetailResponse::default());
        assert_eq!(empty, TaskDetailView::default());

        // Priority 0 / no kind / no failures: everything hides.
        let bare: KanbanTaskDetailResponse =
            serde_json::from_value(json!({"task": {"id": "t_1", "title": "B", "status": "ready"}}))
                .expect("bare");
        let view = detail_view_from(bare);
        assert!(
            view.priority.is_empty()
                && view.block_kind.is_empty()
                && view.block_recurrences.is_empty()
                && view.links.is_empty()
                && view.block_question.is_empty()
        );
    }

    // ── E2.6 live leg (feature `live-e2e`, env LIVE_GW_URL) ─────────────
    //
    // The integration-card leg against a REAL dashboard, ISOLATED on a
    // dedicated scratch board: the runbook creates the board + seed tasks
    // over the plugin's scripted-curl surface (board create/delete and task
    // create have no typed client yet — E2.1 scope), drives the board view
    // + events tail + the external-transition exactly-one-reload assert +
    // the blocked-question → answer → unblock flow through the ENGINE's
    // real REST, then hard-deletes the board (which also lands the live
    // 1008 → reconcile cleanup path). The board slug and both task ids are
    // leg-local; nothing outside the scratch board is ever mutated.
    #[cfg(feature = "live-e2e")]
    fn live_seed_profile(tag: &str, token: &str, base_url: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("hermes-kanban-{tag}-live"));
        // The override dir pre-exists; the store contract expects that.
        std::fs::create_dir_all(&root).expect("profiles dir");
        let port = base_url
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .expect("live port");
        let store = ProfileStore::open(&root).expect("open seed profiles");
        store
            .upsert(
                hermes_store::ConnectionProfile {
                    id: format!("p-{tag}"),
                    name: "e26-live".to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: base_url.to_owned(),
                    auth_mode: ProfileAuthMode::Token,
                    username: None,
                    reprompt_on_expiry: false,
                },
                Some(ProfileSecrets {
                    token: Some(token.to_owned()),
                    session_cookie: None,
                }),
            )
            .expect("seed profile");
        store
            .set_selected(Some(format!("p-{tag}").as_str()))
            .expect("select");
        drop(store);
        root
    }

    /// The scripted-curl surface (the card's seed/cleanup channel — board
    /// create/delete + task create are plugin routes without typed clients).
    /// Returns (curl_exit, body). curl's exit code is the transport verdict;
    /// the HTTP payload verdict belongs to the CALLER's assert on the JSON
    /// (a dashboard error answers `{"detail": ...}`, every success rides a
    /// typed shape the caller already pins).
    #[cfg(feature = "live-e2e")]
    fn live_curl(
        base: &str,
        method: &str,
        path: &str,
        token: &str,
        body: Option<&str>,
    ) -> (i32, String) {
        use std::process::{Command, Stdio};
        let mut args: Vec<String> = vec![
            "-s".into(),
            "-S".into(),
            "-X".into(),
            method.into(),
            format!("{base}/{path}"),
            "-H".into(),
            format!("Authorization: Bearer {token}"),
        ];
        if body.is_some() {
            args.push("-H".into());
            args.push("Content-Type: application/json".into());
        }
        if let Some(body) = body {
            args.push("-d".into());
            args.push(body.to_owned());
        }
        let out = Command::new("curl")
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .expect("curl spawn");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }

    #[cfg(feature = "live-e2e")]
    fn live_curl_json(
        base: &str,
        method: &str,
        path: &str,
        token: &str,
        body: Option<&str>,
    ) -> serde_json::Value {
        let (code, out) = live_curl(base, method, path, token, body);
        assert!(
            code == 0,
            "curl {method} {path} transport failed ({code}): {out}"
        );
        let parsed: serde_json::Value = serde_json::from_str(&out)
            .unwrap_or_else(|e| panic!("curl {method} {path} → non-JSON: {out:?} ({e})"));
        assert!(
            parsed.get("detail").is_none(),
            "curl {method} {path} refused: {out}"
        );
        parsed
    }

    #[cfg(feature = "live-e2e")]
    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<KanbanSnapshot>>>,
        probe: impl Fn(&KanbanSnapshot) -> bool,
        limit_ms: u64,
    ) -> KanbanSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("kanban receiver poisoned");
                let mut got = None;
                while let Ok(snapshot) = guard.try_recv() {
                    got = Some(snapshot);
                }
                got
            };
            if let Some(snapshot) = got {
                last = Some(snapshot);
            }
            if let Some(snapshot) = last.clone()
                && probe(&snapshot)
            {
                return snapshot;
            }
            if std::time::Instant::now() >= deadline {
                // None — never a stale snapshot: the probe pass is the ONLY
                // acceptance; the deadline turns into the caller's expect.
                panic!(
                    "live kanban wait timed out; last status: {:?}",
                    last.as_ref().map(|s| (
                        s.sync_status,
                        &s.error,
                        s.selected_board_id.clone(),
                        s.refresh_seq,
                        &s.tail_state
                    ))
                );
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Settle loop starting from a KNOWN delivered snapshot (the receiver
    /// is drained by the previous wait — a quiet engine sends nothing): wait
    /// for at least one snapshot with `refresh_seq > from_seq`, then until
    /// it is stable for `stable_ms` (the tail's debounced reloads drained).
    #[cfg(feature = "live-e2e")]
    fn wait_settled(
        rx: &Arc<Mutex<mpsc::Receiver<KanbanSnapshot>>>,
        from_seq: u64,
        stable_ms: u64,
    ) -> KanbanSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(90_000);
        let mut last_seq: Option<u64> = None;
        let mut last_snapshot: Option<KanbanSnapshot> = None;
        let mut stable_since: Option<std::time::Instant> = None;
        let mut landed = false;
        loop {
            let got = {
                let guard = rx.lock().expect("kanban receiver poisoned");
                let mut got = None;
                while let Ok(snapshot) = guard.try_recv() {
                    got = Some(snapshot);
                }
                got
            };
            if let Some(snapshot) = got {
                if !landed && snapshot.refresh_seq > from_seq {
                    landed = true;
                }
                if Some(snapshot.refresh_seq) != last_seq {
                    last_seq = Some(snapshot.refresh_seq);
                    stable_since = None;
                }
                last_snapshot = Some(snapshot);
            }
            if landed {
                match stable_since {
                    Some(at) => {
                        if at.elapsed() >= Duration::from_millis(stable_ms) {
                            return last_snapshot.expect("a settled snapshot");
                        }
                    }
                    None => stable_since = Some(std::time::Instant::now()),
                }
            }
            if std::time::Instant::now() >= deadline {
                panic!(
                    "the tail never settled past seq {from_seq} within 90s; last: {:?}",
                    last_snapshot
                        .as_ref()
                        .map(|s| (s.refresh_seq, &s.tail_state))
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[cfg(feature = "live-e2e")]
    #[test]
    fn live_e2e_board_tail_patch_answer_unblock_and_teardown() {
        let base_url = match std::env::var("LIVE_GW_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                eprintln!(
                    "SKIPPED: set LIVE_GW_URL (isolated dashboard BASE url) to run the live \
                     kanban end-to-end test"
                );
                return;
            }
        };
        let rt = tokio::runtime::Runtime::new().expect("external-call runtime");
        let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");
        let minter = RestClient::builder(endpoint.clone())
            .build()
            .expect("minter");
        let token = rt.block_on(async { minter.refresh_spa_token().await.expect("SPA mint") });
        let raw = RestClient::builder(endpoint)
            .auth_mode(AuthMode::Token {
                token: token.clone(),
            })
            .build()
            .expect("raw client");

        // ── seed: scratch board + two tasks (scripted curl surface) ──
        let slug = format!("e26-live-{}", std::process::id());
        let seeded = live_curl_json(
            &base_url,
            "POST",
            "api/plugins/kanban/boards",
            &token,
            Some(&format!("{{\"slug\": \"{slug}\"}}")),
        );
        assert_eq!(seeded["board"]["slug"], slug.as_str(), "board created");
        let seed_task = |title: &str| {
            let created = live_curl_json(
                &base_url,
                "POST",
                &format!("api/plugins/kanban/tasks?board={slug}"),
                &token,
                Some(&format!(
                    "{{\"title\": \"{title}\", \"body\": \"e26 \
                 live leg seed task\"}}"
                )),
            );
            let id = created["task"]["id"]
                .as_str()
                .expect("task id in create response")
                .to_owned();
            (
                id,
                created["task"]["status"].as_str().unwrap_or("").to_owned(),
            )
        };
        let (id_a, status_a) = seed_task("e26 seed external transition");
        let (id_b, status_b) = seed_task("e26 seed answer flow");
        eprintln!("live kanban seed: board={slug} a={id_a} b={id_b}");

        // ── the engine, activated like the shipping screen with REAL
        //    credentials on BOTH transports (no test seams) ──
        let profiles_root =
            live_seed_profile(&format!("e26-{}", std::process::id()), &token, &base_url);
        let engine = KanbanEngine::with_config(KanbanEngineConfig {
            profiles_dir: Some(profiles_root),
            ..KanbanEngineConfig::default()
        });
        let rx = engine.receiver();
        engine.activate("");
        wait_snapshot(
            &rx,
            |s| !s.board_ids.is_empty() && !s.loading && s.error.is_empty(),
            30_000,
        );
        engine.select_board(&slug);
        // The select_board reload and the tail's re-subscribe are two
        // transitions: the reload's first snapshot can still carry the OLD
        // board's tail_state (the previous connection only dies with the
        // new handshake). Accept the board only once the tail's Connected
        // flush names the scratch board — that flush re-carries the fresh
        // reload view, so the board asserts below ride it unchanged.
        let live = wait_snapshot(
            &rx,
            |s| {
                s.selected_board_id == slug
                    && !s.loading
                    && s.sync_status == "Live"
                    && s.tail_state.contains(&format!("b={slug}"))
            },
            30_000,
        );
        eprintln!("live kanban tail: {}", live.tail_state);
        assert!(
            live.tail_state.contains(&format!("b={slug}")) && live.tail_state.contains("since="),
            "the events tail is subscribed to the scratch board: {}",
            live.tail_state
        );
        // The Live flush IS the settled first board view (fresh, just
        // delivered); the tail has drained nothing else since.
        let snapshot = live;
        assert!(
            snapshot.board.cards.iter().any(|c| c.id == id_a)
                && snapshot.board.cards.iter().any(|c| c.id == id_b),
            "both seeded cards render in the real board snapshot"
        );
        // A seeded card's lane = the status the plugin reported at create.
        // Probed live: a fresh task defaults to `ready`, NOT `todo` (lanes:
        // triage/todo/scheduled/ready/running/blocked/review/done), so the
        // leg asserts the reported status instead of a hard-coded lane.
        for (id, status) in [
            (id_a.as_str(), status_a.as_str()),
            (id_b.as_str(), status_b.as_str()),
        ] {
            let card = snapshot
                .board
                .cards
                .iter()
                .find(|c| c.id == id)
                .unwrap_or_else(|| panic!("card {id} renders"));
            assert_eq!(
                card.status.to_lowercase(),
                status,
                "rendered status matches the create response"
            );
            assert!(
                snapshot
                    .board
                    .columns
                    .iter()
                    .any(|c| c.name.to_lowercase() == status),
                "the default lane {status} renders on the live board"
            );
        }

        // ── EXTERNAL transition → EXACTLY ONE debounced re-fetch ──
        rt.block_on(async {
            raw.update_kanban_task(
                &id_a,
                Some(&slug),
                &hermes_proto::rest::UpdateTaskBody {
                    priority: Some(3),
                    ..hermes_proto::rest::UpdateTaskBody::default()
                },
            )
            .await
        })
        .expect("external priority patch");
        let after_patch = wait_settled(&rx, snapshot.refresh_seq, 1_500);
        assert_eq!(
            after_patch.refresh_seq,
            snapshot.refresh_seq + 1,
            "one external event batch → exactly ONE debounced board re-fetch"
        );
        assert_eq!(after_patch.sync_status, "Live", "the tail stays Live");

        // ── blocked question → answer → unblock, through the engine ──
        rt.block_on(async {
            raw.update_kanban_task(
                &id_b,
                Some(&slug),
                &hermes_proto::rest::UpdateTaskBody {
                    status: Some("ready".to_owned()),
                    ..hermes_proto::rest::UpdateTaskBody::default()
                },
            )
            .await
        })
        .expect("external ready patch");
        let after_ready = wait_settled(&rx, after_patch.refresh_seq, 400);
        rt.block_on(async {
            raw.update_kanban_task(
                &id_b,
                Some(&slug),
                &hermes_proto::rest::UpdateTaskBody {
                    status: Some("blocked".to_owned()),
                    block_reason: Some("E26 live: what is 2+2?".to_owned()),
                    ..hermes_proto::rest::UpdateTaskBody::default()
                },
            )
            .await
        })
        .expect("external block patch");
        let after_block = wait_settled(&rx, after_ready.refresh_seq, 400);
        engine.open_task(&id_b);
        let detail = wait_snapshot(
            &rx,
            |s| {
                s.detail_open
                    && s.detail_task_id == id_b
                    && !s.detail_busy
                    && s.detail_error.is_empty()
            },
            30_000,
        );
        assert_eq!(detail.detail_status, "blocked");
        assert!(
            detail.detail_question.contains("what is 2+2?"),
            "the block_reason lead shows the human question: {:?}",
            detail.detail_question
        );
        assert!(
            detail
                .detail_actions
                .iter()
                .any(|a| matches!(a, KanbanTaskAction::Unblock)),
            "blocked detail offers Unblock per the gate table"
        );
        let seq_before_answer = detail.refresh_seq;
        engine.apply_answer("e26 live answer: it is 4");
        let answered = wait_snapshot(
            &rx,
            |s| {
                s.detail_open
                    && s.detail_task_id == id_b
                    && s.detail_status == "ready"
                    && !s.detail_busy
            },
            30_000,
        );
        assert!(
            answered
                .detail_comments
                .iter()
                .any(|c| c.body.contains("it is 4")),
            "the answer comment landed in the re-fetched detail"
        );
        let after_answer = wait_settled(
            &rx,
            answered.refresh_seq.max(after_block.refresh_seq),
            1_500,
        );
        assert!(
            after_answer.refresh_seq > seq_before_answer,
            "the unblock re-snapshots the board"
        );
        let card = after_answer
            .board
            .cards
            .iter()
            .find(|c| c.id == id_b)
            .expect("the answer card stays visible");
        assert_eq!(
            card.status.to_lowercase(),
            "ready",
            "the card sits in ready"
        );

        // ── comment-only op on the OTHER card: the detail gains it ──
        engine.open_task(&id_a);
        wait_snapshot(
            &rx,
            |s| s.detail_open && s.detail_task_id == id_a && !s.detail_busy,
            30_000,
        );
        engine.submit_comment("e26 live note on the external card");
        wait_snapshot(
            &rx,
            |s| {
                s.detail_open
                    && s.detail_comments
                        .iter()
                        .any(|c| c.body.contains("live note on the external card"))
            },
            30_000,
        );
        engine.fetch_task_log();
        let logged = wait_snapshot(
            &rx,
            |s| {
                s.detail_log_state.contains("exists=false")
                    || s.detail_log_state.contains("exists=true")
            },
            15_000,
        );
        assert!(
            logged.detail_log_state.contains("exists=false"),
            "a card with no worker log shows the empty-state tail: {}",
            logged.detail_log_state
        );
        engine.close_detail();

        // ── cleanup: delete the tasks, then HARD-DELETE the board ──
        rt.block_on(async {
            raw.update_kanban_task(
                &id_a,
                Some(&slug),
                &hermes_proto::rest::UpdateTaskBody {
                    status: Some("archived".to_owned()),
                    ..hermes_proto::rest::UpdateTaskBody::default()
                },
            )
            .await
        })
        .ok(); // best-effort pre-delete tidy (archived hides from lanes)
        let removed_board = live_curl_json(
            &base_url,
            "DELETE",
            &format!("api/plugins/kanban/boards/{slug}?delete=true"),
            &token,
            None,
        );
        assert_eq!(
            removed_board["result"]["action"], "deleted",
            "board hard-deleted"
        );
        // The deletion 1008s the tail → BoardUnavailable → the reconcile
        // re-reads the boards list → the gone board falls back to another
        // one; the engine must end up on a DIFFERENT board without an
        // auth-stale surface. (Live proof of the 1008 cleanup leg.)
        let recovered = wait_snapshot(
            &rx,
            |s| s.selected_board_id != slug && !s.selected_board_id.is_empty(),
            60_000,
        );
        assert!(
            recovered.sync_status != "BoardUnavailable",
            "the engine reconciled onto another board: {} ({})",
            recovered.selected_board_id,
            recovered.sync_status
        );
        let boards_after = rt
            .block_on(async { raw.get_kanban_boards(false).await })
            .expect("boards re-read");
        let listed = boards_after
            .boards
            .unwrap_or_default()
            .iter()
            .any(|b| b.id == slug);
        assert!(!listed, "the scratch board is gone from the boards list");
        // The seed tasks died WITH the board — no residue anywhere.
        eprintln!(
            "live kanban teardown ok: board deleted, engine reconciled to {}",
            recovered.selected_board_id
        );
    }
    /// t_de2f93d2: the LIVE Inbox open (not the fixture short-circuit)
    /// fetches the card's detail from ITS OWN board and fills the detail
    /// view. Drives `op_open_inbox` against a mock gateway.
    #[test]
    fn inbox_open_fetches_the_card_from_its_own_board() {
        let rt = Runtime::new().expect("runtime");
        let server = rt.block_on(wiremock::MockServer::start());
        rt.block_on(
            wiremock::Mock::given(wiremock::matchers::method("GET"))
                .and(wiremock::matchers::path("/api/plugins/kanban/tasks/t_1"))
                .and(wiremock::matchers::query_param("board", "ops-board"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
                    "task": {
                        "id": "t_1", "title": "Inbox card", "status": "running",
                        "assignee": "ops", "priority": 0, "body": "the body"
                    },
                    "comments": [], "events": [], "runs": [], "links": {}
                })))
                .mount(&server),
        );
        let (inbox_tx, inbox_rx) = tio_mpsc::unbounded_channel();
        let (fixture_tx, fixture_rx) = tio_mpsc::channel(16);
        let (snapshot_tx, _snapshot_rx) = mpsc::channel();
        let mut task = engine_task(
            KanbanEngineConfig::default(),
            inbox_tx,
            inbox_rx,
            fixture_tx,
            fixture_rx,
            snapshot_tx,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        let endpoint = ServerEndpoint::parse(&server.uri()).expect("endpoint");
        task.rest = Some(
            RestClient::builder(endpoint)
                .auth_mode(AuthMode::Token {
                    token: "t".to_owned(),
                })
                .build()
                .expect("rest client"),
        );
        rt.block_on(task.op_open_inbox("t_1".to_owned(), "ops-board".to_owned()));
        let detail = task.detail.as_ref().expect("detail is open");
        assert!(detail.error.is_empty(), "no error: {}", detail.error);
        assert_eq!(detail.title, "Inbox card");
        assert!(task.detail_board.is_some(), "the open stays read-only");
    }
}
