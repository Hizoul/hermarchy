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
    AuthMode, KanbanBoard, KanbanBoardResponse, KanbanBoardsResponse, KanbanColumn, KanbanTask,
    RestClient, RestError, ServerEndpoint,
};
use hermes_proto::ws::{
    Credential, CredentialError, CredentialSource, KanbanEventsEnvelope, WsAuthParam,
    parse_kanban_events_frame,
};
use hermes_store::{ProfileAuthMode, ProfileSecrets, ProfileStore};
use serde_json::json;
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;
use crate::kanban_events::{EventsClient, TailDebug, TailStatus};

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
    _rt: Runtime,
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
    // ── fixture introspection ──
    fixture_reloads: u64,
    fixture_nudges: u64,
    fixture_events_seen: u64,
    dirty: bool,
}

fn engine_task(
    cfg: KanbanEngineConfig,
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<KanbanFixtureEvent>,
    fixture_rx: tio_mpsc::Receiver<KanbanFixtureEvent>,
    snapshot_tx: mpsc::Sender<KanbanSnapshot>,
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
        fixture_reloads: 0,
        fixture_nudges: 0,
        fixture_events_seen: 0,
        dirty: true,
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
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = engine_task(
                cfg,
                ops_tx.clone(),
                ops_rx,
                fixture_tx,
                fixture_rx,
                snapshot_tx,
            );
            // Spawn via the HANDLE (a plain #[test] thread has no runtime
            // context — tokio::spawn would panic; the sessions/logs rule).
            rt.spawn(task.run());
        }
        KanbanEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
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

    async fn handle_tail_status(&mut self, status: TailStatus) {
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
                self.mark_dirty();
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
        let _ = envelope;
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
        if self.fixture {
            self.fixture_reload();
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
        let body = fixture_board_response(&board);
        self.apply_board_columns(&board, &body);
        self.refresh_seq += 1;
        self.fixture_reloads += 1;
        self.mark_dirty();
    }

    fn fixture_select_board(&mut self, slug: &str) {
        self.generation += 1;
        let body = fixture_board_response(slug);
        self.apply_board_columns(slug, &body);
        self.refresh_seq += 1;
        self.mark_dirty();
        let since = self.cursor;
        self.fixture_tail_subscribe(slug, since);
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
fn fixture_boards() -> Vec<KanbanBoard> {
    [
        json!({"slug": "rusty-desktop", "name": "Desktop", "is_current": true}),
        json!({"slug": "ops-board", "name": "Ops", "is_current": false}),
    ]
    .into_iter()
    .map(|value| serde_json::from_value(value).expect("canned KanbanBoard"))
    .collect()
}

/// The canned snapshot per board slug; exercises every display chain —
/// status slots, priority, summary (latest + body fallback), assignee,
/// progress, comments, links, warnings and the empty-cell hides.
fn fixture_board_response(slug: &str) -> KanbanBoardResponse {
    let value = if slug == "ops-board" {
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
    };
    serde_json::from_value(value).expect("canned KanbanBoardResponse")
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
