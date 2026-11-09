//! The sessions engine (E1.2) — one tokio task, one inbox channel.
//!
//! Port of the mobile Sessions screen's engine side (`SessionsViewModel.kt`
//! semantics — the trace lives in docs/protocol-notes.md §Sessions screen).
//! It follows the chat engine split: ALL logic lives here (Qt-free); the
//! QObject in `crate::sessions_bridge` only binds engine snapshots to Qt
//! properties and forwards GUI-side commands. Snapshots are cumulative
//! full states; a 33 ms QML pump applies the newest one.
//!
//! Wire contract desktop deltas (recorded in protocol-notes, not drift):
//! * the list rides the typed WS `session.list` (E1.1 `SESSION_LIST`; no
//!   offset/total on the contract — paging = limit windows 50 → 200,
//!   `has_more` = the page cap filled);
//! * search is a client-side filter over the loaded rows (mobile's FTS5
//!   REST search is not in the typed subset);
//! * live status is SNAPSHOT-ONLY: `session.active_list` polls replace the
//!   status map — the mobile WS-event reducer arm cannot arrive on a
//!   dedicated second connection (the gateway routes session-scoped event
//!   frames only to the owning session's transport);
//! * on a failed fetch with no rows the desktop falls back to the T9
//!   `sessions` registry table (mobile's SessionListCacheStore is a
//!   SharedPreferences page cache — not ported).
//!
//! Ownership mirrors `chat_engine.rs`: the WS client is spawned per
//! activate (its OWN connection — the chat engine stays untouched);
//! credentials re-acquire per generation through a local `WireAuth` copy
//! (deliberate duplication: the locked architecture forbids new APIs on
//! `chat_engine.rs` — see the card). The inbox loop is strictly serial,
//! so engine awaits never race the state.

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::methods::SESSION_LIST;
use hermes_proto::params::{SessionListParams, SessionListRow};
use hermes_proto::rest::{AuthMode, RestClient, RestError, ServerEndpoint};
use hermes_proto::ws::{
    CallbackSource, ConnectionStatus, Credential, CredentialError, CredentialSource, WsAuthParam,
    WsClient, WsConfig, WsIncoming,
};
use hermes_store::{
    ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore, SessionRecord, Store,
};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use tokio::sync::broadcast;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;
use crate::live_work::{
    LiveWorkCounts, RosterFetch, background_badge, classify_roster, decode_roster, subagent_badge,
};

/// Page size sent to the gateway (mobile `SessionsViewModel.PAGE_SIZE`:
/// "Matches the desktop sidebar's SIDEBAR_SESSIONS_PAGE_SIZE (50)").
pub const PAGE_SIZE: i64 = 50;
/// The load-more window: the gateway's own default `session.list` limit
/// (the WS contract has no offset — a filled page grows the window instead
/// of shifting it; protocol-notes).
pub const MAX_WINDOW: i64 = 200;
/// Live-status backstop poll (mobile `LIVE_STATUS_POLL_INTERVAL_MS`).
pub const LIVE_STATUS_POLL_INTERVAL: Duration = Duration::from_secs(30);

/// `session.list` / `session.active_list` timeout — plain listing RPCs.
const LIST_TIMEOUT: Duration = Duration::from_secs(20);

const FX_STORED_A: &str = "fx-store-alpha-1";
const FX_STORED_B: &str = "fx-store-beta-2";
const FX_STORED_C: &str = "fx-store-gamma-3";

// ── Pure core — no Qt, no tokio, unit-tested here ────────────────────────────

/// One row as the engine holds its rendered data. `id` is the STORED
/// session id (the WS row id — the chat resume key), `title` carries the
/// display fallback chain already applied.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    /// Whitespace-flattened; empty when it would equal the title (mobile
    /// SessionCard rule — never render the duplicate line).
    pub preview: String,
    /// Epoch seconds (the WS row's `started_at`; gateway default 0 → no
    /// age is rendered).
    pub started_at: f64,
    pub message_count: i64,
    /// Raw gateway source (`desktop`, `tui`, `telegram`, `cron`, …).
    pub source: String,
}

/// The live chip a row may carry (mobile `SessionLiveStatus.WORKING/
/// WAITING`; a missing entry renders no chip).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveStatus {
    Working,
    Waiting,
}

impl LiveStatus {
    /// Chip copy (mobile `sessions_live_status_running`/`…_waiting`).
    pub fn chip(self) -> &'static str {
        match self {
            LiveStatus::Working => "Running",
            LiveStatus::Waiting => "Needs input",
        }
    }

    /// The chip's THEME status slot (semantic status colors only — mobile
    /// `StatusBadgeType.SUCCESS/WARNING`).
    pub fn theme_slot(self) -> &'static str {
        match self {
            LiveStatus::Working => "success",
            LiveStatus::Waiting => "warning",
        }
    }
}

/// SessionsPaging port (`SessionsPaging.kt`), desktop-windowed: a received
/// page that FILLED the requested limit leaves room for a fuller window
/// (the WS result carries no backend total — recorded delta).
pub fn has_more_after_page(received: usize, limit: i64) -> bool {
    limit > 0 && (received as i64) >= limit
}

/// The query as lowercase tokens, whitespace-split (the token split half of
/// mobile `SEARCH_TOKEN_REGEX`; quoted-phrase styling is a server-search
/// view concern with no client analogue).
pub fn query_tokens(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|t| !t.is_empty())
        .collect()
}

/// Is this row in the filtered view? EVERY token must occur (case-
/// insensitive substring) in the row's title OR preview.
pub fn search_matches(title: &str, preview: &str, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let haystack = format!("{}\n{}", title.to_lowercase(), preview.to_lowercase());
    tokens
        .iter()
        .all(|t| haystack.contains(t.to_lowercase().as_str()))
}

/// Display-title fallback chain (mobile `SessionsScreen.displayTitle`,
/// REST-only `display_name` link dropped): non-blank title → preview
/// capped at 80 chars → "Untitled" (`history_untitled` copy).
pub fn display_title(title: Option<&str>, preview: Option<&str>) -> String {
    if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
        return t.to_owned();
    }
    let flat: String = preview
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    if flat.is_empty() {
        return "Untitled".to_owned();
    }
    flat.chars().take(80).collect()
}

/// The preview line: whitespace-flattened (mobile `WhitespaceRun`), and
/// NEVER rendered when it equals the display title.
fn flattened_preview(preview: Option<&str>, title: &str) -> String {
    let Some(p) = preview else {
        return String::new();
    };
    let flat: String = p.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat != title { flat } else { String::new() }
}

/// Map one raw `session.list` row to the rendered row. The E1.1 WS
/// projection is the 9-key row summary — no `cwd`/`last_active`/`model`
/// on this contract (E1.2 maps the row subset from the WS keys).
/// `None` when even the required `id` is missing/blank.
fn row_from_wire(row: SessionListRow) -> Option<SessionRow> {
    let id = row.id.filter(|id| !id.trim().is_empty())?;
    let title = display_title(row.title.as_deref(), row.preview.as_deref());
    let preview = flattened_preview(row.preview.as_deref(), &title);
    Some(SessionRow {
        id: id.trim().to_owned(),
        title,
        preview,
        started_at: row.started_at.unwrap_or(0.0),
        message_count: row.message_count.unwrap_or(0),
        source: row.source.unwrap_or_default(),
    })
}

/// Hinnant's civil date (proleptic Gregorian). The >7-day age bucket
/// renders the UTC calendar date (mobile: local zone — recorded delta;
/// no tz dependency for the MVP).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// SessionAge label (mobile `SessionAge.kt` + `SessionAgeLabels.kt`
/// buckets): <60 s "now", <60 min "%dm", <24 h "%dh", <7 d "%dd", else the
/// calendar date — same-year "Sep 3", older "Sep 3, 2025". A missing or
/// non-positive clock yields "" (nothing rendered).
pub fn age_label(started_at: f64, now: f64) -> String {
    if started_at <= 0.0 {
        return String::new();
    }
    let elapsed = ((now - started_at) as i64).max(0); // future clock floors at 0
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const WEEK: i64 = 7 * DAY;
    if elapsed < MINUTE {
        return "now".to_owned();
    }
    if elapsed < HOUR {
        return format!("{}m", elapsed / MINUTE);
    }
    if elapsed < DAY {
        return format!("{}h", elapsed / HOUR);
    }
    if elapsed < WEEK {
        return format!("{}d", elapsed / DAY);
    }
    let (y, m, d) = civil_from_days(started_at.div_euclid(86_400.0) as i64);
    let (now_y, _, _) = civil_from_days(now.div_euclid(86_400.0) as i64);
    if y == now_y {
        format!("{} {}", MONTH_NAMES[(m - 1) as usize], d)
    } else {
        format!("{} {}, {y}", MONTH_NAMES[(m - 1) as usize], d)
    }
}

/// Mobile's `sessions_card_message_count` plural: "0 messages",
/// "1 message", "N messages".
pub fn message_count_label(count: i64) -> String {
    match count {
        1 => "1 message".to_owned(),
        n => format!("{n} messages"),
    }
}

/// Live status from a `session.active_list` row (`SessionLiveStatusSource`
/// decoder: `working` → WORKING, `waiting` → WAITING, idle/starting/
/// unknown → no live indicator).
pub fn live_status_from_wire(status: Option<&str>) -> Option<LiveStatus> {
    match status?.trim().to_lowercase().as_str() {
        "working" => Some(LiveStatus::Working),
        "waiting" => Some(LiveStatus::Waiting),
        _ => None,
    }
}

/// Source label map (mobile `SessionCard.sourceLabel`; the desktop renders
/// the label text where mobile shows an icon — recorded delta).
pub fn source_label(source: Option<&str>) -> String {
    let src = match source.map(str::trim) {
        None | Some("") => return "Unknown".to_owned(),
        Some(s) => s.to_lowercase(),
    };
    match src.as_str() {
        "telegram" | "tg" => "Telegram".to_owned(),
        "web" | "dashboard" | "webui" => "Web".to_owned(),
        "api" | "rest" | "api_server" => "API".to_owned(),
        "cli" | "terminal" => "CLI".to_owned(),
        "tui" => "TUI".to_owned(),
        "desktop" => "Desktop".to_owned(),
        "acp" => "ACP".to_owned(),
        "cron" => "Cron".to_owned(),
        "bot_room" => "Bot room".to_owned(),
        _ => capitalize(&src),
    }
}

/// Unknown sources print the raw source id with the first character
/// uppercased, underscores spaced out (mobile unknown-source fallback).
fn capitalize(word: &str) -> String {
    let spaced = word.replace('_', " ");
    let mut chars = spaced.chars();
    let mut out: String = chars
        .next()
        .map_or(String::new(), |c| c.to_uppercase().collect());
    out.push_str(chars.as_str());
    out
}

// ── Snapshot (the bridge-side view) ─────────────────────────────────────────

/// Everything the Sessions bridge renders, in one type. Emitted after every
/// processed inbox message; the pump applies the newest.
#[derive(Debug, Clone)]
pub struct SessionsSnapshot {
    /// The FILTERED view rows (search applied; gateway order kept).
    pub rows: Vec<SessionRow>,
    /// Chip text per row, parallel to `rows` ("" = no chip live).
    pub chips: Vec<&'static str>,
    /// Chip THEME status slot per row, parallel to `rows` ("" = none).
    pub chip_slots: Vec<&'static str>,
    /// Subagent badge per row, parallel to `rows` ("" = no live subagents).
    pub subagents: Vec<String>,
    /// Background-process badge per row, parallel to `rows` ("" = none).
    pub background: Vec<String>,
    /// Age label per row, parallel to `rows` ("" = none).
    pub ages: Vec<String>,
    /// Message-count label per row, parallel to `rows`.
    pub counts: Vec<String>,
    /// Source label per row, parallel to `rows`.
    pub sources: Vec<String>,
    pub search_query: String,
    pub has_more: bool,
    /// A first load from the gateway is in flight (only the empty list
    /// drives the loading state view, mobile parity).
    pub loading: bool,
    /// A load-more fetch is in flight.
    pub loading_more: bool,
    pub gateway_label: &'static str,
    pub error: String,
    /// The failure was a stale credential — the connect screen owns re-auth.
    pub error_auth_stale: bool,
    /// Completed list refreshes (the smoke asserts the sessions.changed →
    /// re-list transition through this counter).
    pub refresh_seq: u64,
}

// ── Engine ops (bridge → engine) ────────────────────────────────────────────

#[derive(Debug)]
pub enum SessionOp {
    /// Attach to a saved connection profile (secrets via the profile
    /// store — never through QML). Empty id = the SELECTED profile.
    Activate { profile_id: String },
    /// Fresh list (screen visit / explicit retry / connected landing).
    Refresh,
    /// Grow the window (50 → 200) and re-fetch.
    ShowMore,
    /// Set the search filter (a pure client-side view change).
    SetSearch { query: String },
    /// Re-render the age labels with a fresh clock (the QML `AGE_TICK_MS`
    /// tick keeps the engine as the single truth).
    TickAges,
    /// --sessionsmoke: canned fixture gateway, in-memory only.
    StartFixture,
}

/// Canned fixture pushes (a forwarder feeds them through the same inbox so
/// the reducer stays serial).
#[derive(Debug)]
pub enum SessionFixtureEvent {
    /// The `sessions.changed` broadcast push.
    Changed,
    /// The `session.active_list` answer, (stored id, status) pairs.
    Active(Vec<(String, String)>),
    /// The `subagent.roster` answer, (stored id, subagents, background).
    Roster(Vec<(String, i64, i64)>),
}

/// Engine inbox: strictly serial on the engine task (no shared locks).
enum Inbox {
    Op(SessionOp),
    /// A WS frame classified by the T5 client, tagged with the client
    /// generation (stale forwarders of replaced clients drop).
    Incoming {
        generation: u64,
        incoming: WsIncoming,
    },
    Status {
        generation: u64,
        status: ConnectionStatus,
    },
    /// The 30 s backstop poll answered (raw result; decoded on the task —
    /// state stays loop-owned).
    ActiveSnapshot(Value),
    /// The `subagent.roster` read answered (classified; decoded on the task).
    RosterSnapshot(RosterFetch),
    /// Canned fixture pushes (generation-free).
    Fixture(SessionFixtureEvent),
}

/// The active connection (loop-owned).
struct ActiveConnection {
    profile_id: String,
    ws: WsClient,
}

/// Per-generation WS credential acquisition — the sessions-engine copy of
/// the chat engine's `WireAuth` (deliberate: the locked architecture allows
/// no new APIs on `chat_engine.rs`; the literal port is documented in
/// protocol-notes). Token mode re-mints the SPA token per generation with
/// the stored token as fallback; ticket mode mints `api/auth/ws-ticket`
/// with the stored session cookie.
#[derive(Clone)]
struct WireAuth {
    endpoint: ServerEndpoint,
    ticket: bool,
    token: Option<String>,
    cookie: Option<String>,
}

impl WireAuth {
    fn from_profile(profile: &ConnectionProfile, secrets: &ProfileSecrets) -> WireAuth {
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            // An unparseable saved URL is a connect-screen concern; the
            // engine still opens with a dead-endpoint credential path
            // (chat-engine parity).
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
            // Gated ticket mint (mobile WsTransport.requestWsTicket): the
            // fresh cookie in the jar; classification mirrors mobile —
            // 401/403 terminal, 408/429/5xx + transport transient, else
            // rejected (no auto retry loop anywhere).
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

/// The gated ws-ticket wire shape (T5's `WsTicketResponse` decode, local).
#[derive(Debug, Default, serde::Deserialize)]
struct WsTicket {
    #[serde(default)]
    ticket: String,
    /// Kept for wire-shape parity; the mint re-runs per generation.
    #[serde(default)]
    #[allow(dead_code)]
    ttl_seconds: Option<i64>,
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

/// Test/config seams: store dirs (hermetic), fixture keep-open, an
/// injected credential + ws config (the live-e2e / engine-test path).
#[derive(Default)]
pub struct SessionsEngineConfig {
    /// Store directory override (tests: a fresh temp dir). `None` = the
    /// XDG-managed default.
    pub store_dir: Option<std::path::PathBuf>,
    /// Profiles dir override (tests).
    pub profiles_dir: Option<std::path::PathBuf>,
    /// Fixture mode keeps its opened store instead of dropping both
    /// handles (persistence-adjacent tests; `--sessionsmoke` is in-memory).
    pub fixture_persist: bool,
    /// WS config override + credential — BOTH must be set for the seam to
    /// engage (the chat engine's `test_seam` shape).
    pub ws_config: Option<WsConfig>,
    pub credential: Option<Box<dyn CredentialSource>>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct SessionsEngine {
    rx: Arc<Mutex<mpsc::Receiver<SessionsSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<Inbox>,
    _rt: Runtime,
}

impl SessionsEngine {
    /// Test/config variant: fixture mode, store-dir overrides, injected
    /// credential seam.
    pub fn with_config(cfg: SessionsEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let (fixture_tx, fixture_rx) = tio_mpsc::channel(64);
        let rt = Runtime::new().expect("tokio runtime for the sessions engine");
        // Hermetic --selftest: no engine task (chat-engine parity — no
        // sockets, no config-dir side effects under that smoke).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = engine_task(
                cfg,
                ops_tx.clone(),
                ops_rx,
                fixture_tx,
                fixture_rx,
                snapshot_tx,
            );
            rt.spawn(task.run());
        }
        SessionsEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    /// Drained by the bridge pump on the GUI thread.
    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<SessionsSnapshot>>> {
        self.rx.clone()
    }

    pub fn activate(&self, profile_id: &str) {
        let _ = self.ops.send(Inbox::Op(SessionOp::Activate {
            profile_id: profile_id.to_owned(),
        }));
    }

    pub fn refresh(&self) {
        let _ = self.ops.send(Inbox::Op(SessionOp::Refresh));
    }

    pub fn show_more(&self) {
        let _ = self.ops.send(Inbox::Op(SessionOp::ShowMore));
    }

    pub fn set_search(&self, query: &str) {
        let _ = self.ops.send(Inbox::Op(SessionOp::SetSearch {
            query: query.to_owned(),
        }));
    }

    pub fn tick_ages(&self) {
        let _ = self.ops.send(Inbox::Op(SessionOp::TickAges));
    }

    pub fn start_fixture(&self) {
        let _ = self.ops.send(Inbox::Op(SessionOp::StartFixture));
    }
}

/// Build the engine task with the inbox it consumes.
fn engine_task(
    cfg: SessionsEngineConfig,
    ops_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<SessionFixtureEvent>,
    fixture_rx: tio_mpsc::Receiver<SessionFixtureEvent>,
    snapshot_tx: mpsc::Sender<SessionsSnapshot>,
) -> EngineTask {
    EngineTask {
        fixture: false,
        cfg,
        inbox_tx: ops_tx,
        inbox,
        fixture_tx,
        fixture_rx: Some(fixture_rx),
        snapshot_tx,
        generation: 0,
        connection: None,
        store: None,
        profiles: None,
        registry: Vec::new(),
        rows: Vec::new(),
        live: HashMap::new(),
        roster: HashMap::new(),
        roster_supported: true,
        search_query: String::new(),
        limit: PAGE_SIZE,
        has_more: false,
        loading: false,
        loading_more: false,
        gateway_label: "disconnected",
        changed_queued: false,
        refresh_seq: 0,
        error: String::new(),
        error_auth_stale: false,
        dirty: true,
    }
}

/// The engine task. Mutates loop-owned state serially through the inbox.
struct EngineTask {
    fixture: bool,
    cfg: SessionsEngineConfig,
    /// Self-directed ops (coalesced relists) loop through the same inbox.
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<SessionFixtureEvent>,
    /// Drained by one forwarder into the inbox (chat fixture pattern) so
    /// the reducer stays serially applied.
    fixture_rx: Option<tio_mpsc::Receiver<SessionFixtureEvent>>,
    snapshot_tx: mpsc::Sender<SessionsSnapshot>,
    /// Generation of the CURRENT ACTIVE profile; forwarders of replaced
    /// clients are dropped by tagging.
    generation: u64,
    connection: Option<ActiveConnection>,
    /// T9 registry handles (offline fallback + seen-registry upserts).
    store: Option<Store>,
    profiles: Option<ProfileStore>,
    /// Last-good registry mirror (title dedupe for the upserts).
    registry: Vec<(String, String)>,
    // ── list state ──
    rows: Vec<SessionRow>,
    /// Live chips keyed by the STORED id (snapshot replace; no event arm).
    live: HashMap<String, LiveStatus>,
    /// Live subagent/background counts keyed by the STORED id (#387; snapshot
    /// replace — a conversation that empties is absent, so its badge clears).
    roster: HashMap<String, LiveWorkCounts>,
    /// False once the gateway answered -32601 for `subagent.roster` on this
    /// connection: stop asking until the next connect (mobile parity).
    roster_supported: bool,
    search_query: String,
    limit: i64,
    has_more: bool,
    loading: bool,
    loading_more: bool,
    gateway_label: &'static str,
    /// A `sessions.changed` relist is already queued (serial-inbox
    /// coalescing of a broadcast storm).
    changed_queued: bool,
    /// Completed list refreshes (bridge `refreshSeq`).
    refresh_seq: u64,
    error: String,
    error_auth_stale: bool,
    dirty: bool,
}

fn now_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl EngineTask {
    fn ws(&self) -> Option<&WsClient> {
        self.connection.as_ref().map(|c| &c.ws)
    }

    /// Whether a gateway call may be attempted (fixture mode answers
    /// in-memory; the real path needs the wired connection).
    fn can_fetch(&self) -> bool {
        self.fixture || self.connection.is_some()
    }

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
        while let Some(msg) = self.inbox.recv().await {
            match msg {
                Inbox::Op(op) => self.handle_op(op).await,
                Inbox::Incoming {
                    generation,
                    incoming,
                } => {
                    if generation == self.generation {
                        self.handle_incoming(incoming).await;
                    }
                }
                Inbox::Status { generation, status } => {
                    if generation == self.generation {
                        self.handle_status(status).await;
                    }
                }
                Inbox::ActiveSnapshot(raw) => self.apply_active_snapshot(&raw),
                Inbox::RosterSnapshot(reply) => self.apply_roster(reply),
                Inbox::Fixture(event) => self.apply_fixture(event),
            }
            self.flush();
        }
        // The engine handle dropped; no snapshot consumer left.
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Apply the newest state: the filtered view + parallel per-row arrays
    /// (the pump applies the latest snapshot — intermediate ones collapse).
    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let tokens = query_tokens(&self.search_query);
        let now = now_secs();
        let rows: Vec<SessionRow> = self
            .rows
            .iter()
            .filter(|r| search_matches(&r.title, &r.preview, &tokens))
            .cloned()
            .collect();
        let mut chips = Vec::with_capacity(rows.len());
        let mut chip_slots = Vec::with_capacity(rows.len());
        let mut ages = Vec::with_capacity(rows.len());
        let mut counts = Vec::with_capacity(rows.len());
        let mut sources = Vec::with_capacity(rows.len());
        let mut subagents = Vec::with_capacity(rows.len());
        let mut background = Vec::with_capacity(rows.len());
        for row in &rows {
            let live = self.live.get(&row.id).copied();
            chips.push(live.map(LiveStatus::chip).unwrap_or(""));
            chip_slots.push(live.map(LiveStatus::theme_slot).unwrap_or(""));
            let work = self.roster.get(&row.id).copied().unwrap_or_default();
            subagents.push(subagent_badge(work.subagents));
            background.push(background_badge(work.background));
            ages.push(age_label(row.started_at, now));
            counts.push(message_count_label(row.message_count));
            sources.push(
                (!row.source.is_empty())
                    .then_some(row.source.as_str())
                    .map_or_else(|| source_label(None), |s| source_label(Some(s))),
            );
        }
        let snapshot = SessionsSnapshot {
            rows,
            chips,
            chip_slots,
            subagents,
            background,
            ages,
            counts,
            sources,
            search_query: self.search_query.clone(),
            has_more: self.has_more,
            loading: self.loading,
            loading_more: self.loading_more,
            gateway_label: self.gateway_label,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            refresh_seq: self.refresh_seq,
        };
        let _ = self.snapshot_tx.send(snapshot);
    }

    // ── ops ───────────────────────────────────────────────────────────────

    async fn handle_op(&mut self, op: SessionOp) {
        match op {
            SessionOp::Activate { profile_id } => self.op_activate(profile_id).await,
            SessionOp::Refresh => {
                self.changed_queued = false;
                self.op_refresh().await;
            }
            SessionOp::ShowMore => self.op_show_more().await,
            SessionOp::SetSearch { query } => {
                self.search_query = query;
                self.mark_dirty();
            }
            SessionOp::TickAges => self.mark_dirty(),
            SessionOp::StartFixture => self.start_fixture(),
        }
    }

    /// Open-or-reuse the stores; a failure surfaces in the error field
    /// (the screen stays usable once the stores open).
    fn open_stores(&mut self) -> Option<String> {
        if self.store.is_none() {
            let opened = match &self.cfg.store_dir {
                Some(dir) => Store::open(dir.join("chat.db")),
                None => Store::open_default(),
            };
            match opened {
                Ok(store) => self.store = Some(store),
                Err(e) => return Some(format!("sessions store unavailable: {e}")),
            }
        }
        if self.profiles.is_none() {
            let opened = match &self.cfg.profiles_dir {
                Some(dir) => ProfileStore::open(dir),
                None => ProfileStore::open_default(),
            };
            match opened {
                Ok(profiles) => self.profiles = Some(profiles),
                Err(e) => return Some(format!("profile store unavailable: {e}")),
            }
        }
        None
    }

    /// Attach to a saved connection profile (secrets via the profile
    /// store). Production: the profile MUST exist. With BOTH injected
    /// seams (credential + ws config) the profile store is skipped
    /// (live-e2e / engine-test path, chat-engine parity).
    async fn op_activate(&mut self, profile_id: String) {
        let test_seam = self.cfg.credential.is_some() && self.cfg.ws_config.is_some();
        if test_seam {
            // Both stores open from the OVERRIDDEN dirs on the seam too
            // (the engine-test path needs the registry fallback; chat
            // activate parity).
            if let Some(error) = self.open_stores() {
                self.error = error;
                self.mark_dirty();
                return;
            }
            let credential = self.cfg.credential.take().expect("seam checked");
            let ws_config = self.cfg.ws_config.take().expect("seam checked");
            self.wire_connection(credential, ws_config, profile_id);
            return;
        }
        if let Some(error) = self.open_stores() {
            self.error = error;
            self.mark_dirty();
            return;
        }
        if let Some(active) = &self.connection
            && active.profile_id == profile_id
        {
            // Re-activate: the explicit connect() is also the AUTH_EXPIRED
            // way back in (mobile connect() parity).
            active.ws.connect();
            self.mark_dirty();
            return;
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
            self.mark_dirty();
            return;
        };
        let secrets = profiles.secrets_for(&profile.id);
        let auth = WireAuth::from_profile(&profile, &secrets);
        let ws_config = WsConfig::new(auth.endpoint.to_string());
        let credential: Box<dyn CredentialSource> =
            Box::new(CallbackSource::new(move |_generation| {
                let auth = auth.clone();
                Box::pin(async move { auth.acquire().await })
            }));
        self.wire_connection(credential, ws_config, profile_id);
    }

    /// Spawn the ws client + its (status + event) forwarders; the fresh
    /// generation's first explicit connect opens the socket
    /// (`wire_profile` shape mirror, chat_engine.rs).
    fn wire_connection(
        &mut self,
        credential: Box<dyn CredentialSource>,
        ws_config: WsConfig,
        profile_id: String,
    ) {
        let generation = self.generation + 1;
        self.generation = generation;
        // A connection switch resets to the initial window.
        self.limit = PAGE_SIZE;
        let ws = WsClient::spawn_boxed(ws_config, credential);
        ws.connect();
        let mut status_rx = ws.subscribe_status();
        let status_inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            loop {
                if status_rx.changed().await.is_err() {
                    break;
                }
                let status = *status_rx.borrow();
                if status_inbox
                    .send(Inbox::Status { generation, status })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut events_rx = ws.subscribe_events();
        let events_inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(incoming) => {
                        if events_inbox
                            .send(Inbox::Incoming {
                                generation,
                                incoming,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        self.connection = Some(ActiveConnection { profile_id, ws });
        self.gateway_label = "connecting";
        self.mark_dirty();
        // The list loads when the connection lands (the status handler);
        // the screen's own visit-refresh covers a re-visit while connected.
    }

    /// Fresh list (screen visit / retry / connected landing). The serial
    /// inbox means in-flight fetches never overlap — a queued duplicate
    /// simply refetches after the current one.
    async fn op_refresh(&mut self) {
        if !self.can_fetch() {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.mark_dirty();
            return;
        }
        if self.fixture {
            self.fixture_relist();
            return;
        }
        // Listing RPCs are poll-style: a disconnected socket fails the
        // fetch FAST instead of queueing-then-timing-out (mobile's
        // REST-on-dead-network class of behaviour; the queued path is for
        // real sends only).
        if !matches!(
            self.ws().map(|ws| ws.status()),
            Some(ConnectionStatus::Connected)
        ) {
            self.fail_refresh("not connected");
            return;
        }
        if self.rows.is_empty() {
            self.loading = true;
        }
        self.mark_dirty();
        let limit = self.limit;
        if let Some(report) = self.fetch_list(limit).await {
            self.error = report;
        }
        self.loading = false;
        self.refresh_seq += 1;
        self.mark_dirty();
        // The live chips ride along (mobile refreshLiveStatuses on load).
        self.refresh_active_status().await;
        self.refresh_roster().await;
    }

    /// One failed refresh: report + (empty view →) registry fallback.
    fn fail_refresh(&mut self, reason: &str) {
        self.error = format!("Failed to load sessions: {reason}");
        if self.rows.is_empty() {
            self.load_registry_fallback();
            self.has_more = false;
        }
        self.loading = false;
        self.loading_more = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    /// Grow the window (50 → 200) and re-fetch; a failed grow keeps the
    /// current window and rows (mobile last-good rule).
    async fn op_show_more(&mut self) {
        if !self.can_fetch() {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.mark_dirty();
            return;
        }
        if self.fixture {
            self.fixture_relist();
            return;
        }
        if self.loading_more || self.limit >= MAX_WINDOW {
            return;
        }
        // Fail fast while disconnected (op_refresh rationale).
        if !matches!(
            self.ws().map(|ws| ws.status()),
            Some(ConnectionStatus::Connected)
        ) {
            self.fail_refresh("not connected");
            return;
        }
        self.loading_more = true;
        self.mark_dirty();
        let limit = MAX_WINDOW;
        let before = self.limit;
        let failure = self.fetch_list(limit).await;
        self.loading_more = false;
        match failure {
            Some(report) => {
                self.limit = before;
                self.error = report;
            }
            None => {
                self.limit = limit;
            }
        }
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    /// The typed `session.list` fetch. Returns Some(error report) on any
    /// failure; None on success. A failure with an EMPTY view keeps the
    /// error surface + falls back to the T9 registry (offline fallback);
    /// a refresh failure with kept rows only sets the report.
    async fn fetch_list(&mut self, limit: i64) -> Option<String> {
        let Some(ws) = self.ws().cloned() else {
            return Some("Connect to a dashboard first (Connect screen).".to_owned());
        };
        let result = ws
            .call_typed(
                &SESSION_LIST,
                SessionListParams {
                    title: None,
                    limit: Some(limit),
                    include_hidden: None,
                },
            )
            .await;
        match result {
            Ok(list) => {
                // Recent-first order is the gateway's; dedupe defensively
                // (a repeated row id is a gateway repetition, keep first).
                let mut seen: Vec<String> = Vec::new();
                let mapped: Vec<SessionRow> = list
                    .sessions
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(row_from_wire)
                    .filter(|r| {
                        if seen.contains(&r.id) {
                            false
                        } else {
                            seen.push(r.id.clone());
                            true
                        }
                    })
                    .collect();
                self.has_more = has_more_after_page(mapped.len(), limit);
                self.error = String::new();
                self.error_auth_stale = false;
                self.sync_registry(&mapped);
                self.rows = mapped;
                None
            }
            Err(err) => {
                let report = format!("Failed to load sessions: {err}");
                if self.rows.is_empty() {
                    self.load_registry_fallback();
                    self.has_more = false;
                    self.loading = false;
                }
                Some(report)
            }
        }
    }

    /// Upsert gateway rows into the T9 registry (the offline fallback
    /// source). Rows already registered with the same title are skipped;
    /// a DETACHED std thread does the writes (store-actor serialization +
    /// fire-and-forget shape; the tokio runtime context of a plain test
    /// must not be required — chat `run_writes` parity but thread-side).
    /// Fixture mode has no store handle.
    fn sync_registry(&mut self, rows: &[SessionRow]) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let mut records = Vec::new();
        for row in rows {
            if self
                .registry
                .iter()
                .any(|(id, title)| *id == row.id && *title == row.title)
            {
                continue;
            }
            self.registry.push((row.id.clone(), row.title.clone()));
            records.push(SessionRecord {
                session_id: row.id.clone(),
                title: row.title.clone(),
                created_at: now_ms(),
                updated_at: now_ms(),
            });
        }
        if records.is_empty() {
            return;
        }
        std::thread::spawn(move || {
            let _ = run_registry_upserts(store, records);
        });
    }

    /// Registry fallback rows: the T9 sessions table (most-recently-UPDATED
    /// first), zero message counts, no source. `created_at` (epoch ms)
    /// feeds the age; titles render through the same fallback chain.
    fn load_registry_fallback(&mut self) {
        let Some(store) = self.store.clone() else {
            return;
        };
        // Blocking store call on the engine task — acceptable here: the
        // store handle hops to its owner thread and the registry query is
        // a small indexed read; the fallback only ever runs with the
        // gateway already failing, mobile cache-first class of behaviour.
        let records = match store.list_sessions() {
            Ok(records) => records,
            Err(e) => {
                self.error = format!("offline session list also failed: {e}");
                return;
            }
        };
        self.registry = records
            .iter()
            .map(|r| (r.session_id.clone(), r.title.clone()))
            .collect();
        self.rows = records
            .into_iter()
            .map(|r| {
                let title = display_title(
                    (!r.title.trim().is_empty()).then_some(r.title.as_str()),
                    None,
                );
                SessionRow {
                    id: r.session_id,
                    title,
                    preview: String::new(),
                    started_at: (r.created_at as f64) / 1000.0,
                    message_count: 0,
                    source: String::new(),
                }
            })
            .collect();
    }

    // ── live status (snapshot-only) ───────────────────────────────────────

    /// `session.active_list` call, awaited inline (serial task). Failures
    /// keep the last good chips (mobile fetchActiveSessionsSnapshot null
    /// → keep state); auth staleness surfaces through the STATUS watch.
    async fn refresh_active_status(&mut self) {
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        if let Ok(raw) = ws
            .call_with_timeout("session.active_list", json!({}), LIST_TIMEOUT)
            .await
        {
            self.apply_active_snapshot(&raw);
        }
    }

    /// `subagent.roster` read, awaited inline (serial task). Mobile
    /// `fetchLiveWorkRoster` parity: a failure keeps the last good badges;
    /// a missing method stops the asks on this connection.
    async fn refresh_roster(&mut self) {
        if !self.roster_supported {
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        let reply = classify_roster(
            ws.call_with_timeout("subagent.roster", json!({}), LIST_TIMEOUT)
                .await,
        );
        self.apply_roster(reply);
    }

    /// Reducer for one roster reply. `Ok` with a malformed body keeps the
    /// last good counts (unknown, not zero); a valid reply REPLACES the map.
    fn apply_roster(&mut self, reply: RosterFetch) {
        match reply {
            RosterFetch::Ok(raw) => {
                if let Some(next) = decode_roster(&raw)
                    && next != self.roster
                {
                    self.roster = next;
                    self.mark_dirty();
                }
            }
            RosterFetch::Unsupported => {
                self.roster_supported = false;
                if !self.roster.is_empty() {
                    self.roster.clear();
                    self.mark_dirty();
                }
            }
            RosterFetch::Failed => {}
        }
    }

    /// Decoder port (`SessionLiveStatusSource.decodeSnapshot`): `id` =
    /// runtime, `session_key` = STORED id (the rows' key), `working`/
    /// `waiting` map; the map REPLACES wholesale (mobile `applySnapshot`
    /// parity — snapshot is the source of chip truth).
    fn apply_active_snapshot(&mut self, raw: &Value) {
        let Some(rows) = raw.get("sessions").and_then(Value::as_array) else {
            return;
        };
        let mut next = HashMap::new();
        for row in rows {
            let Some(stored) = row
                .get("session_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(status) = live_status_from_wire(row.get("status").and_then(Value::as_str))
            else {
                continue;
            };
            next.insert(stored.to_owned(), status);
        }
        if next != self.live {
            self.live = next;
            self.mark_dirty();
        }
    }

    // ── status + incoming ─────────────────────────────────────────────────

    async fn handle_status(&mut self, status: ConnectionStatus) {
        self.gateway_label = match status {
            ConnectionStatus::Disconnected => "disconnected",
            ConnectionStatus::Connecting => "connecting",
            ConnectionStatus::Connected => "connected",
            ConnectionStatus::Reconnecting => "reconnecting",
            ConnectionStatus::AuthExpired => "auth_expired",
        };
        match status {
            ConnectionStatus::Connected => {
                // Landing: load + arm the backstop poll (mobile tracking
                // loops: connected rehydrates, non-connected clears).
                self.error = String::new();
                self.error_auth_stale = false;
                self.roster_supported = true;
                self.spawn_status_poll();
                self.op_refresh().await;
            }
            ConnectionStatus::AuthExpired => {
                // T4's typed stale message; the connect screen owns re-auth.
                self.error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
                self.live.clear();
                self.roster.clear();
                self.loading = false;
                self.loading_more = false;
            }
            ConnectionStatus::Disconnected => {
                // A dead connection drops the chips instantly (mobile
                // non-connected clears the tracking state).
                self.live.clear();
                self.roster.clear();
                self.loading = false;
                self.loading_more = false;
            }
            _ => {}
        }
        self.mark_dirty();
    }

    async fn handle_incoming(&mut self, incoming: WsIncoming) {
        match incoming {
            WsIncoming::Event { envelope, .. } => self.on_envelope(envelope).await,
            WsIncoming::RpcError { error, .. } => {
                // Listing failures surface through the fetch path; a stray
                // error frame from another call is a class-only report.
                if error.code == 4000 || error.code == 4001 {
                    self.error = format!("rpc error {}: {}", error.code, error.message);
                    self.mark_dirty();
                }
            }
            WsIncoming::RpcResult { .. } | WsIncoming::Unknown { .. } => {}
            WsIncoming::ServerRequest { .. } => {
                // The sessions engine never ANSWERS server→client requests
                // (chat screen territory; chat bridge parity).
            }
        }
    }

    async fn on_envelope(&mut self, envelope: EventEnvelope) {
        match envelope.event_type.as_deref() {
            Some("sessions.changed") => {
                // SILENT refresh (no spinner, no filter reset — mobile
                // issue #784 trace) + chips refresh (mobile ChangeEventHub
                // SESSIONS arm). Serial coalescing: one queued relist is
                // enough for a broadcast storm.
                if self.changed_queued {
                    return;
                }
                self.changed_queued = true;
                let _ = self.inbox_tx.send(Inbox::Op(SessionOp::Refresh));
            }
            _ => {
                // gateway.ready etc. surface via the T5 client's own
                // handling; session-scoped events never reach THIS
                // connection (owning-transport routing, protocol-notes).
            }
        }
    }

    /// The 30 s live-status backstop (mobile tracking-loop parity; desktop
    /// delta: connected-only, no visibility gate — no Android lifecycle).
    /// Result decodes on the engine task through `ActiveSnapshot`.
    fn spawn_status_poll(&mut self) {
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        let inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(LIVE_STATUS_POLL_INTERVAL);
            // Two ticks within one interval's slack? MissedTickBehavior::Delay
            // keeps 30 s spacing after a slow snapshot.
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.tick().await; // interval's immediate first tick
            // Per-connection: a -32601 roster answer ends the asks for good.
            let mut roster_supported = true;
            loop {
                ticker.tick().await;
                if !matches!(ws.status(), ConnectionStatus::Connected) {
                    continue;
                }
                if let Ok(raw) = ws
                    .call_with_timeout("session.active_list", json!({}), LIST_TIMEOUT)
                    .await
                {
                    let _ = inbox.send(Inbox::ActiveSnapshot(raw));
                }
                if roster_supported {
                    let reply = classify_roster(
                        ws.call_with_timeout("subagent.roster", json!({}), LIST_TIMEOUT)
                            .await,
                    );
                    if reply == RosterFetch::Unsupported {
                        roster_supported = false;
                    }
                    let _ = inbox.send(Inbox::RosterSnapshot(reply));
                }
            }
        });
    }

    // ── fixture (--sessionsmoke: canned, no sockets, no stores) ──────────

    fn apply_fixture(&mut self, event: SessionFixtureEvent) {
        match event {
            SessionFixtureEvent::Changed => self.fixture_relist(),
            SessionFixtureEvent::Active(pairs) => {
                let mut next = HashMap::new();
                for (stored, status) in pairs {
                    if let Some(status) = live_status_from_wire(Some(status.as_str())) {
                        next.insert(stored.to_owned(), status);
                    }
                }
                self.live = next;
                self.mark_dirty();
            }
            SessionFixtureEvent::Roster(rows) => {
                let next: HashMap<String, LiveWorkCounts> = rows
                    .into_iter()
                    .map(|(stored, subagents, background)| {
                        (
                            stored,
                            LiveWorkCounts {
                                subagents,
                                background,
                            },
                        )
                    })
                    .filter(|(_, c)| !c.is_empty())
                    .collect();
                self.roster = next;
                self.mark_dirty();
            }
        }
    }

    /// Fixture relist: the canned rows ARE the list; every push (Changed /
    /// explicit Refresh) re-applies the same canned list with a fresh
    /// refresh_seq (the smoke waits on it).
    fn fixture_relist(&mut self) {
        if self.rows.is_empty() {
            self.rows = fixture_rows();
        }
        self.has_more = has_more_after_page(self.rows.len(), self.limit);
        self.loading = false;
        self.loading_more = false;
        self.gateway_label = "connected";
        self.error = String::new();
        self.error_auth_stale = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    fn start_fixture(&mut self) {
        self.fixture = true;
        // In-memory by default (no sockets, no stores); the fixture_persist
        // seam keeps the OPEN store for persistence-adjacent tests.
        if self.cfg.fixture_persist {
            if let Some(error) = self.open_stores() {
                self.error = error;
                self.mark_dirty();
                return;
            }
        } else {
            self.store = None;
            self.profiles = None;
            self.registry.clear();
        }
        self.rows = fixture_rows();
        self.limit = PAGE_SIZE;
        self.has_more = has_more_after_page(self.rows.len(), self.limit);
        self.live.clear();
        self.roster.clear();
        self.gateway_label = "connected";
        self.error = String::new();
        self.error_auth_stale = false;
        self.refresh_seq += 1;
        self.mark_dirty();
        // Canned pushes, like gateway traffic arriving later: a
        // `sessions.changed` broadcast, then a live-status snapshot.
        let tx = self.fixture_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = tx.send(SessionFixtureEvent::Changed).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = tx
                .send(SessionFixtureEvent::Active(vec![
                    (FX_STORED_B.to_owned(), "working".into()),
                    (FX_STORED_C.to_owned(), "waiting".into()),
                ]))
                .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            // Alpha runs two subagents and a background process; gamma
            // only a background process (live work without a chip).
            let _ = tx
                .send(SessionFixtureEvent::Roster(vec![
                    (FX_STORED_A.to_owned(), 2, 1),
                    (FX_STORED_C.to_owned(), 0, 1),
                ]))
                .await;
        });
    }
}

/// One registry upsert batch (shared by the detached-thread path and its
/// test).
fn run_registry_upserts(
    store: Store,
    records: Vec<SessionRecord>,
) -> Result<(), hermes_store::StoreError> {
    for record in records {
        store.upsert_session(record)?;
    }
    Ok(())
}

// ── The canned fixture list (deterministic stored ids, recent-first) ────────

fn fixture_rows() -> Vec<SessionRow> {
    let now = now_secs();
    vec![
        SessionRow {
            id: FX_STORED_A.to_owned(),
            title: "Check the store layer".to_owned(),
            preview: "the alpha session talks to the gateway".into(),
            // 5 min old — ages outside the <60 s "now" bucket stay stable
            // across the smoke's minute boundary.
            started_at: now - 300.0,
            message_count: 12,
            source: "desktop".into(),
        },
        SessionRow {
            id: FX_STORED_B.to_owned(),
            title: "Beta migration".to_owned(),
            preview: String::new(),
            started_at: now - 5400.0,
            message_count: 1,
            source: "tui".into(),
        },
        SessionRow {
            id: FX_STORED_C.to_owned(),
            title: "Bot room runs".to_owned(),
            preview: "a telegram bot session".into(),
            started_at: now - 1.5 * 86_400.0,
            message_count: 3,
            source: "bot_room".into(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // ── pure core ──────────────────────────────────────────────────────

    #[test]
    fn paging_has_more_fills_the_window() {
        assert!(has_more_after_page(50, PAGE_SIZE));
        assert!(
            has_more_after_page(51, PAGE_SIZE),
            "over-delivery still caps"
        );
        assert!(!has_more_after_page(49, PAGE_SIZE));
        assert!(!has_more_after_page(0, PAGE_SIZE));
        assert!(!has_more_after_page(0, 0), "a zero limit can never page");
        assert!(has_more_after_page(200, MAX_WINDOW));
        assert!(!has_more_after_page(199, MAX_WINDOW));
    }

    #[test]
    fn search_filter_requires_every_token() {
        // Mobile parity anchors: one token (the common case), case-
        // insensitively matched across title AND preview.
        assert!(search_matches(
            "Check the store layer",
            "the alpha session",
            &["store".into()]
        ));
        assert!(search_matches(
            "Check the store layer",
            "the alpha session",
            &["ALPHA".into()]
        ));
        assert!(!search_matches(
            "Check the store layer",
            "the alpha session",
            &["telegram".into()]
        ));
        // Multi-token AND (desktop filter semantics — mobile's server FTS
        // ANDs tokens too).
        assert!(search_matches(
            "Check the store layer",
            "the alpha session talks to the gateway",
            &["alpha".into(), "STORE".into()],
        ));
        assert!(!search_matches(
            "Check the store layer",
            "the alpha session talks to the gateway",
            &["alpha".into(), "telegram".into()],
        ));
        // Empty / blank queries never filter.
        assert!(search_matches("", "", &[]));
        assert!(query_tokens("  \t ").is_empty());
        assert_eq!(query_tokens("Alpha  Beta"), vec!["alpha", "beta"]);
    }

    #[test]
    fn age_label_buckets_match_mobile() {
        // Fixed clock (UTC, mobile buckets — now/minutes/hours/days/date).
        let now = 1_700_000_000.0; // 2023-11-14T22:13:20Z
        assert_eq!(age_label(0.0, now), "", "no clock renders nothing");
        assert_eq!(age_label(now, now), "now");
        assert_eq!(age_label(now - 59.0, now), "now");
        assert_eq!(age_label(now - 60.0, now), "1m");
        assert_eq!(age_label(now - 300.0, now), "5m");
        assert_eq!(age_label(now - 3600.0, now), "1h");
        assert_eq!(age_label(now - 5400.0, now), "1h", "90 min floors to 1h");
        assert_eq!(age_label(now - 2.5 * 86_400.0, now), "2d");
        // Same calendar year → "Oct 11" (mobile MMMd skeleton).
        assert_eq!(age_label(1_697_000_000.0, now), "Oct 11");
        // Older year → the full date (mobile yMMMd skeleton).
        assert_eq!(age_label(1_660_000_000.0, now), "Aug 8, 2022");
        // A future clock floors at zero → "now" (mobile clamp parity).
        assert_eq!(age_label(now + 30.0, now), "now");
    }

    #[test]
    fn civil_dates_anchor_epoch_and_known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_675), (2023, 11, 14));
        assert_eq!(civil_from_days(19_212), (2022, 8, 8));
        assert_eq!(civil_from_days(365), (1971, 1, 1)); // one plain year
        assert_eq!(civil_from_days(366), (1971, 1, 2));
        assert_eq!(civil_from_days(730), (1972, 1, 1)); // two plain years
        assert_eq!(civil_from_days(731), (1972, 1, 2));
    }

    #[test]
    fn message_count_label_plurals() {
        assert_eq!(message_count_label(0), "0 messages");
        assert_eq!(message_count_label(1), "1 message");
        assert_eq!(message_count_label(12), "12 messages");
    }

    #[test]
    fn live_status_decode_follows_mobile() {
        assert_eq!(
            live_status_from_wire(Some("working")),
            Some(LiveStatus::Working)
        );
        assert_eq!(
            live_status_from_wire(Some("WORKING")),
            Some(LiveStatus::Working)
        );
        assert_eq!(
            live_status_from_wire(Some("waiting")),
            Some(LiveStatus::Waiting)
        );
        assert_eq!(live_status_from_wire(Some("idle")), None);
        assert_eq!(live_status_from_wire(Some("starting")), None);
        assert_eq!(live_status_from_wire(None), None);
        assert_eq!(live_status_from_wire(Some("  ")), None);
    }

    #[test]
    fn source_label_map_follows_mobile() {
        assert_eq!(source_label(None), "Unknown");
        assert_eq!(source_label(Some("")), "Unknown");
        assert_eq!(source_label(Some("telegram")), "Telegram");
        assert_eq!(source_label(Some("tg")), "Telegram");
        assert_eq!(source_label(Some("webui")), "Web");
        assert_eq!(source_label(Some("api_server")), "API");
        assert_eq!(source_label(Some("cli")), "CLI");
        assert_eq!(source_label(Some("tui")), "TUI");
        assert_eq!(source_label(Some("desktop")), "Desktop");
        assert_eq!(source_label(Some("acp")), "ACP");
        assert_eq!(source_label(Some("cron")), "Cron");
        assert_eq!(source_label(Some("bot_room")), "Bot room");
        assert_eq!(source_label(Some("scheduler_mode")), "Scheduler mode");
    }

    #[test]
    fn display_title_chain_applies_fallbacks() {
        assert_eq!(display_title(Some("Named"), Some("preview text")), "Named");
        assert_eq!(
            display_title(Some("  "), Some("preview text")),
            "preview text"
        );
        let long: String = "x".repeat(120);
        let capped = display_title(Some("  "), Some(&long));
        assert_eq!(capped.chars().count(), 80, "preview-capped fallback");
        assert_eq!(display_title(Some("  "), None), "Untitled");
        assert_eq!(display_title(None, Some("   ")), "Untitled");
    }

    #[test]
    fn row_from_wire_maps_the_e1_1_projection() {
        // Only `id` is required on the contract; gateway defaults fill the
        // rest (title ""/preview ""/started 0/count 0/source "").
        let row =
            row_from_wire(serde_json::from_value(json!({"id": "stored-1"})).expect("fixture row"))
                .expect("row");
        assert_eq!(row.id, "stored-1");
        assert_eq!(row.title, "Untitled", "blank title falls back");
        assert_eq!(row.preview, "");
        assert_eq!(row.started_at, 0.0);
        assert_eq!(row.message_count, 0);
        assert_eq!(row.source, "");
        // A preview equal to the title renders no second line
        // (mobile SessionCard rule), whitespace runs flatten.
        let row = row_from_wire(
            serde_json::from_value(json!({
                "id": "stored-2",
                "title": "Same line",
                "preview": "Same\n\tline",
                "started_at": 1700000000.0,
                "message_count": 3,
                "source": "desktop",
            }))
            .expect("fixture row"),
        )
        .expect("row");
        assert_eq!(row.title, "Same line");
        assert_eq!(row.preview, "", "duplicate preview suppressed");
        assert_eq!(row.source, "desktop");
        // A blank id drops the row.
        assert!(
            row_from_wire(serde_json::from_value(json!({"id": "  "})).expect("fixture row"))
                .is_none()
        );
    }

    // ── engine (plain #[test] — the engine owns its runtime; dropping it
    //    inside a tokio test context is illegal, chat-engine parity) ──────

    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<SessionsSnapshot>>>,
        probe: impl Fn(&SessionsSnapshot) -> bool,
        limit_ms: u64,
    ) -> SessionsSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("sessions receiver poisoned");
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
            assert!(
                std::time::Instant::now() < deadline,
                "sessions snapshot condition not met within {limit_ms}ms\n last: {last:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn temp_root(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "hermes-sessions-test-{tag}-{seq}-{}",
            std::process::id()
        ));
        // The override dirs pre-exist (Store::open's contract; chat tests
        // create them the same way).
        std::fs::create_dir_all(dir.join("store")).expect("store dir");
        std::fs::create_dir_all(dir.join("profiles")).expect("profiles dir");
        dir
    }

    #[test]
    fn fixture_rows_render_in_memory() {
        let engine = SessionsEngine::with_config(SessionsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let snap = wait_snapshot(&rx, |s| s.rows.len() == 3 && s.refresh_seq >= 1, 5_000);
        assert_eq!(snap.gateway_label, "connected");
        assert_eq!(snap.error, "");
        assert_eq!(snap.search_query, "");
        assert!(!snap.has_more, "3 canned rows < the 50 window");
        let ids: Vec<&str> = snap.rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![FX_STORED_A, FX_STORED_B, FX_STORED_C],
            "rows carry the STORED ids, gateway order"
        );
        assert_eq!(snap.counts, vec!["12 messages", "1 message", "3 messages"]);
        assert_eq!(
            snap.sources,
            vec!["Desktop", "TUI", "Bot room"],
            "source label map renders text chips"
        );
        assert_eq!(snap.ages[0], "5m", "5-min age bucket");
        assert_eq!(snap.ages[1], "1h");
        assert_eq!(snap.ages[2], "1d");
        assert!(
            snap.chips.iter().all(|c| c.is_empty()),
            "no chips before a live snapshot lands"
        );
    }

    #[test]
    fn fixture_roster_badges_render_and_clear() {
        let engine = SessionsEngine::with_config(SessionsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let snap = wait_snapshot(&rx, |s| !s.background.iter().all(|b| b.is_empty()), 5_000);
        let idx = |id: &str| {
            snap.rows
                .iter()
                .position(|r| r.id == id)
                .expect("fixture row")
        };
        assert_eq!(snap.subagents[idx(FX_STORED_A)], "2 subagents running");
        assert_eq!(
            snap.background[idx(FX_STORED_A)],
            "1 background process running"
        );
        assert_eq!(
            snap.subagents[idx(FX_STORED_C)],
            "",
            "no subagents, no badge"
        );
        assert_eq!(
            snap.background[idx(FX_STORED_C)],
            "1 background process running"
        );
        assert_eq!(snap.subagents[idx(FX_STORED_B)], "");
        assert_eq!(snap.background[idx(FX_STORED_B)], "");
    }

    #[test]
    fn fixture_search_filters_deterministically() {
        let engine = SessionsEngine::with_config(SessionsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 3, 5_000);
        // Single token over title.
        engine.set_search("layer");
        let snap = wait_snapshot(&rx, |s| s.rows.len() == 1, 2_000);
        assert_eq!(snap.rows[0].id, FX_STORED_A);
        assert_eq!(snap.search_query, "layer");
        // Multi-token AND across title + preview.
        engine.set_search("bot session");
        let snap = wait_snapshot(&rx, |s| s.rows.len() == 1, 2_000);
        assert_eq!(snap.rows[0].id, FX_STORED_C);
        engine.set_search("bot layer");
        let snap = wait_snapshot(&rx, |s| s.rows.is_empty() && s.refresh_seq >= 2, 2_000);
        assert!(snap.rows.is_empty(), "no row contains both tokens");
        // Blank query restores the full (unfiltered) view.
        engine.set_search("   ");
        let snap = wait_snapshot(&rx, |s| s.rows.len() == 3, 2_000);
        assert_eq!(snap.search_query, "   ");
        assert!(snap.chips.iter().all(|c| c.is_empty()));
    }

    #[test]
    fn fixture_changed_push_relists_silently() {
        let engine = SessionsEngine::with_config(SessionsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 3 && s.refresh_seq >= 1, 5_000);
        // Search FIRST (mobile #784: the silent relist keeps the view state
        // — no filter reset, no spinner).
        engine.set_search("bot");
        let snap = wait_snapshot(&rx, |s| s.rows.len() == 1, 2_000);
        assert_eq!(snap.rows[0].id, FX_STORED_C);
        // The canned sessions.changed push lands ~100 ms after start; its
        // relist re-applies the FULL canned list and bumps refresh_seq —
        // while the STILL-ACTIVE filter keeps the view at the one row.
        let snap = wait_snapshot(&rx, |s| s.refresh_seq >= 2 && !s.loading, 4_000);
        assert_eq!(snap.rows.len(), 1, "active filter survives the relist");
        assert_eq!(snap.search_query, "bot");
        // The live snapshot's chips landed with it (canned Active push).
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .zip(s.chips.iter())
                    .any(|(r, c)| r.id == FX_STORED_C && *c == "Needs input")
            },
            4_000,
        );
        assert_eq!(snap.chip_slots[snap.rows.len() - 1], "warning");
    }

    #[test]
    fn fixture_show_more_keeps_the_window_state() {
        let engine = SessionsEngine::with_config(SessionsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 3, 5_000);
        engine.show_more();
        let snap = wait_snapshot(&rx, |s| s.refresh_seq >= 2, 4_000);
        assert_eq!(snap.rows.len(), 3);
        assert!(!snap.loading_more);
        assert!(!snap.has_more, "3 canned rows stay below every window");
    }

    #[test]
    fn refresh_without_a_connection_fails_with_the_connect_copy() {
        let engine = SessionsEngine::with_config(SessionsEngineConfig::default());
        let rx = engine.receiver();
        engine.refresh();
        let snap = wait_snapshot(&rx, |s| !s.error.is_empty(), 2_000);
        assert_eq!(snap.error, "Connect to a dashboard first (Connect screen).");
        assert!(snap.rows.is_empty());
        assert!(!snap.error_auth_stale);
    }

    #[test]
    fn failing_fetch_falls_back_to_the_registry() {
        let root = temp_root("fallback");
        // Seed the T9 registry directly (the offline fallback source).
        let store = Store::open(root.join("store").join("chat.db")).expect("open seed store");
        store
            .upsert_session(SessionRecord {
                session_id: "stored-seed-1".to_owned(),
                title: "Seeded conversation".to_owned(),
                created_at: 1_700_000_000_000,
                updated_at: 1_700_000_001_000,
            })
            .expect("seed");
        // Drop BEFORE the engine opens the same db (owner-thread handover).
        drop(store);

        // The failing credential seam: every handshake dies, so a refresh
        // never sees a connected socket — the empty view falls back to
        // the registry (the ws seam is set too: BOTH seams skip the
        // profile store, hermetic).
        let engine = SessionsEngine::with_config(SessionsEngineConfig {
            store_dir: Some(root.join("store")),
            profiles_dir: Some(root.join("profiles")),
            credential: Some(Box::new(CallbackSource::new(|_generation| {
                Box::pin(async { Err(CredentialError::Transient("closed for tests".into())) })
            }))),
            ws_config: Some(WsConfig::new("http://127.0.0.1:1".to_owned())),
            ..SessionsEngineConfig::default()
        });
        let rx = engine.receiver();
        // Visit-activation + an explicit refresh (the screen's Component.
        // onCompleted shape): the fetch fails fast on the dead socket.
        engine.activate("");
        engine.refresh();
        let snap = wait_snapshot(&rx, |s| !s.rows.is_empty() && !s.error.is_empty(), 5_000);
        assert_eq!(snap.rows.len(), 1, "registry fallback row");
        assert_eq!(snap.rows[0].id, "stored-seed-1");
        assert_eq!(snap.rows[0].title, "Seeded conversation");
        assert!(!snap.has_more);
        assert!(snap.error.starts_with("Failed to load sessions"));
    }

    #[test]
    fn sync_registry_upserts_seen_rows() {
        let root = temp_root("sync");
        let dir = root.join("store");
        let seed_store = Store::open(dir.join("chat.db")).expect("open seed store");
        drop(seed_store);

        let task = engine_task(
            SessionsEngineConfig {
                store_dir: Some(dir.clone()),
                profiles_dir: Some(root.join("profiles")),
                ..SessionsEngineConfig::default()
            },
            tio_mpsc::unbounded_channel().0,
            tio_mpsc::unbounded_channel().1,
            tio_mpsc::channel(1).0,
            tio_mpsc::channel(1).1,
            mpsc::channel().0,
        );
        let mut task = task;
        // Production path opens both stores.
        assert!(task.open_stores().is_none());
        let rows = vec![
            SessionRow {
                id: "stored-x".to_owned(),
                title: "X row".to_owned(),
                preview: String::new(),
                started_at: 0.0,
                message_count: 1,
                source: String::new(),
            },
            SessionRow {
                id: "stored-y".to_owned(),
                title: "Y row".to_owned(),
                preview: String::new(),
                started_at: 0.0,
                message_count: 0,
                source: String::new(),
            },
        ];
        task.sync_registry(&rows);
        // Let the store job flush.
        std::thread::sleep(Duration::from_millis(200));
        let reopened = Store::open(dir.join("chat.db")).expect("reopen");
        let records = reopened.list_sessions().expect("registry");
        let mut ids: Vec<&str> = records.iter().map(|r| r.session_id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec!["stored-x", "stored-y"]);
        // Idempotent: the same ids+titles produce no writes.
        task.sync_registry(&rows);
        assert_eq!(task.registry.len(), 2);
    }

    // ── E1.5 live leg (feature `live-e2e`, env LIVE_GW_URL) ─────────────

    #[cfg(feature = "live-e2e")]
    use crate::chat::EngineConfig;
    #[cfg(feature = "live-e2e")]
    use crate::chat_engine::ChatEngine;

    /// A REAL per-generation credential: SPA re-mint (mobile
    /// `DashboardSessionTokenRefresher` parity — loopback dashboards
    /// regenerate the token per server start; statics get stale).
    #[cfg(feature = "live-e2e")]
    fn spa_credential(endpoint: ServerEndpoint) -> Box<dyn CredentialSource> {
        Box::new(CallbackSource::new(move |_generation| {
            let endpoint = endpoint.clone();
            Box::pin(async move {
                let rest = RestClient::builder(endpoint)
                    .build()
                    .map_err(|e| CredentialError::Rejected(e.to_string()))?;
                let token = rest
                    .refresh_spa_token()
                    .await
                    .map_err(credential_error_from_rest)?;
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: token,
                })
            })
        }))
    }

    /// The chat-side pump for the live leg: drain + probe WITHOUT a deadline
    /// assert (`None` past the limit — live legs drive explicit triggers in
    /// their own loops).
    #[cfg(feature = "live-e2e")]
    fn try_chat_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<crate::chat::ChatSnapshot>>>,
        probe: impl Fn(&crate::chat::ChatSnapshot) -> bool,
        limit_ms: u64,
    ) -> Option<crate::chat::ChatSnapshot> {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("chat receiver poisoned");
                let mut drained = None;
                while let Ok(snapshot) = guard.try_recv() {
                    drained = Some(snapshot);
                }
                drained
            };
            if let Some(snapshot) = got {
                last = Some(snapshot);
            }
            if let Some(snapshot) = last.clone()
                && probe(&snapshot)
            {
                return Some(snapshot);
            }
            if std::time::Instant::now() >= deadline {
                // NONE — never a stale snapshot: the probe pass is the ONLY
                // acceptance (a deadline hit turns into the caller's expect).
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// LIVE sessions leg: a real gateway list, `sessions.changed` arriving
    /// and re-listing after real turns, and open → the chat engine resumes
    /// the CHOSEN session via `session.resume`. The E1.2 surface's
    /// engine-level live-e2e leg, added by the integration card.
    #[cfg(feature = "live-e2e")]
    #[test]
    fn live_e2e_sessions_list_changed_open_resumes() {
        let base_url = match std::env::var("LIVE_GW_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                eprintln!(
                    "SKIPPED: set LIVE_GW_URL (dashboard BASE url) to run the live sessions \
                     end-to-end test"
                );
                return;
            }
        };
        let dir = temp_root("live-e2e-sessions");
        // The chat engine rides its OWN override dirs (distinct from the
        // sessions engine's): Store::open's contract — override dirs exist.
        std::fs::create_dir_all(dir.join("chat-store")).expect("chat store dir");
        std::fs::create_dir_all(dir.join("chat-profiles")).expect("chat profiles dir");
        let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");

        let sessions_engine = SessionsEngine::with_config(SessionsEngineConfig {
            store_dir: Some(dir.join("store")),
            profiles_dir: Some(dir.join("profiles")),
            ws_config: Some(WsConfig::new(base_url.clone())),
            credential: Some(spa_credential(endpoint.clone())),
            ..SessionsEngineConfig::default()
        });
        let chat_engine = ChatEngine::with_config(EngineConfig {
            credential: Some(spa_credential(endpoint)),
            ws_config: Some(WsConfig::new(base_url.clone())),
            store_dir: Some(dir.join("chat-store")),
            profiles_dir: Some(dir.join("chat-profiles")),
            ..EngineConfig::default()
        });
        let chat_rx = chat_engine.receiver();
        let sessions_rx = sessions_engine.receiver();
        sessions_engine.activate("live-e2e");

        // The connected landing fetched the first REAL list (no spinner
        // left; a fresh instance may legitimately show zero rows here).
        let landed = wait_snapshot(
            &sessions_rx,
            |s| s.gateway_label == "connected" && !s.loading && s.refresh_seq >= 1,
            30_000,
        );
        assert_eq!(landed.error, "");
        assert_eq!(landed.gateway_label, "connected");
        let before: Vec<String> = landed.rows.iter().map(|r| r.id.clone()).collect();

        chat_engine.activate("live-e2e");
        try_chat_snapshot(&chat_rx, |s| s.can_submit, 30_000).expect("chat connected");
        chat_engine.send("Reply with exactly: alpha", false);
        let turn_a = try_chat_snapshot(
            &chat_rx,
            |s| {
                !s.turning
                    && s.rows.iter().any(|r| {
                        r.kind == "agent" && r.status.is_empty() && r.text.contains("alpha")
                    })
            },
            120_000,
        )
        .expect("turn A streamed and sealed");
        let stored_a = turn_a.stored_id.clone();
        if stored_a.is_empty() {
            panic!(
                "turn A bound no session — gateway: {} error: {:?} auth_stale: {} rows: {:?}",
                turn_a.gateway_label,
                turn_a.error,
                turn_a.error_auth_stale,
                turn_a
                    .rows
                    .iter()
                    .map(|r| (
                        r.kind,
                        r.status,
                        r.text.chars().take(60).collect::<String>()
                    ))
                    .collect::<Vec<_>>()
            );
        }
        assert!(!stored_a.is_empty(), "turn A bound a session");

        // `sessions.changed` (a real turn created a session) → the silent
        // re-list: the counter advances past the landing fetch AND the new
        // stored id renders.
        let listed = wait_snapshot(
            &sessions_rx,
            |s| s.refresh_seq > landed.refresh_seq && s.rows.iter().any(|r| r.id == stored_a),
            60_000,
        );
        assert!(
            listed.rows.iter().any(|r| r.id == stored_a),
            "sessions.changed re-listed the just-created session"
        );

        chat_engine.new_session();
        chat_engine.send("Reply with exactly: beta", false);
        let turn_b = try_chat_snapshot(
            &chat_rx,
            |s| {
                !s.turning
                    && s.rows.iter().any(|r| {
                        r.kind == "agent" && r.status.is_empty() && r.text.contains("beta")
                    })
            },
            120_000,
        )
        .expect("turn B streamed and sealed");
        let stored_b = turn_b.stored_id.clone();
        assert!(
            !stored_b.is_empty() && stored_b != stored_a,
            "the second turn bound a DIFFERENT session"
        );

        // Open → resume the CHOSEN session: switching off the current
        // binding restores THAT session's history from the gateway.
        chat_engine.resume_session(&stored_a);
        let resumed = try_chat_snapshot(
            &chat_rx,
            |s| s.stored_id == stored_a && !s.turning && s.rows.iter().any(|r| r.kind == "user"),
            60_000,
        )
        .expect("resume landed");
        assert!(
            resumed
                .rows
                .iter()
                .any(|r| r.kind == "user" && r.text.contains("alpha")),
            "the resumed transcript carries the chosen session's history"
        );
        assert!(
            !resumed.rows.iter().any(|r| r.text.contains("beta")),
            "the latest turn's session must not leak into the chosen one"
        );

        // The registry re-listed BOTH created sessions.
        let final_list = wait_snapshot(
            &sessions_rx,
            |s| s.rows.iter().any(|r| r.id == stored_a) && s.rows.iter().any(|r| r.id == stored_b),
            60_000,
        );
        // Page-cap aware growth: `session.list` is most-recent-first with a
        // 50-row window (contract: "stored sessions, most recent first").
        // On a FULL page the two oldest pre-existing rows rotate out as the
        // two created sessions land at the head — counting `before + 2`
        // rows flakes on any long-lived dashboard (2026-10-14 live run, 95
        // accumulated test sessions). The window must hold at least
        // min(before + 2, PAGE_SIZE) rows either way.
        assert!(
            final_list.rows.len() >= (before.len() + 2).min(PAGE_SIZE as usize),
            "the list window holds min(before+2, PAGE_SIZE) rows: actual={} before={} page={}",
            final_list.rows.len(),
            before.len(),
            PAGE_SIZE
        );
    }
}
