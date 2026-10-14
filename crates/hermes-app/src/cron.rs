//! The cron engine (E2.2) — one tokio task, one inbox channel, REST list +
//! quick actions + the `cron.changed` silent re-list.
//!
//! Port of the mobile CronJobs list half (`CronJobsViewModel.kt` — the trace
//! lives in docs/protocol-notes.md §"Cron screen"). Split per T7/T8/E1.4:
//! ALL logic lives here (Qt-free); the QObject in `crate::cron_bridge` only
//! binds engine snapshots to Qt properties and forwards GUI-side commands.
//!
//! Transports (card lock): the engine owns BOTH per activation — its own
//! `WsClient` (E1.2 sessions-engine precedent: an OWN connection keeps
//! receiving GLOBAL pushes; `cron.changed` is a session-less broadcast)
//! and ONE E2.1 `RestClient` for `api/cron/*`. Re-activation rebuilds both
//! (chat-engine per-activate spawn parity): a fresh SPA mint recovers a
//! stale REST credential on revisit the same way chat's re-activate
//! `connect()` re-acquires per generation (the sessions/logs REST clients
//! hold statics and do not recover — recorded delta).
//!
//! Semantics (mobile parity + the card locks): `cron.changed` → SILENT
//! re-list (no spinner, no view reset — issue #784); quick actions are NOT
//! optimistically applied — a failure keeps the current list and surfaces
//! on `action_error`, a completed action re-lists over REST; delete goes
//! through an engine-held confirm target (one tap must never delete); rows
//! render from the `CronJobDisplayState` + `CronExpressionFormatter` ports.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::rest::{AuthMode, CronJob, RestClient, RestError, ServerEndpoint};
use hermes_proto::ws::{
    CallbackSource, ConnectionStatus, Credential, CredentialError, CredentialSource, WsAuthParam,
    WsClient, WsConfig, WsIncoming,
};
use hermes_store::{ProfileAuthMode, ProfileSecrets, ProfileStore};
use serde_json::json;
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

/// The global change broadcast (`ChangeEvents.CRON`): the engine's own WS
/// connection receives it and SILENTLY re-lists (issue #784 trace).
pub const CRON_CHANGED: &str = "cron.changed";
/// Fixture-mode cadence for the canned change push.
const FIXTURE_PUSH_DELAY: Duration = Duration::from_millis(100);

// ── Pure display core — no Qt, no tokio, unit-tested here ────────────────────

/// UI classification of the gateway's `effective_job_state` values (mobile
/// `ui/cron/CronJobDisplayState.kt` port). Unknown states fall back to Paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CronJobDisplayState {
    Active,
    Paused,
    Completed,
    Error,
}

impl CronJobDisplayState {
    /// Mobile `CronJobDisplayState.from`: "scheduled"/"active" → ACTIVE,
    /// "completed" → COMPLETED, "error" → ERROR, anything else → PAUSED.
    pub fn from(state: Option<&str>) -> Self {
        match state {
            Some("scheduled") | Some("active") => Self::Active,
            Some("completed") => Self::Completed,
            Some("error") => Self::Error,
            _ => Self::Paused,
        }
    }

    /// Mobile `canPause` — only a scheduled job pauses.
    pub fn can_pause(self) -> bool {
        self == Self::Active
    }

    /// Mobile `canResume` — paused AND errored jobs resume (a failed job is
    /// resumable); completed ones get neither action.
    pub fn can_resume(self) -> bool {
        matches!(self, Self::Paused | Self::Error)
    }

    /// Mobile badge copy (`cron_status_*`; ACTIVE reads "Scheduled").
    pub fn badge(self) -> &'static str {
        match self {
            Self::Active => "Scheduled",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Error => "Error",
        }
    }

    /// Mobile `StatusBadgeType` mapping → theme slot name (the QML keys
    /// colors off this; no literals cross the bridge).
    pub fn slot(self) -> &'static str {
        match self {
            Self::Active => "success",
            Self::Paused => "neutral",
            Self::Completed => "info",
            Self::Error => "error",
        }
    }
}

/// Mobile `CronJobsScreen` run-status cell: `blocked_config` "looks like a
/// failure with no reason" → "Blocked (config)"; `no_change` → "No change";
/// other non-empty alias values render raw; "" renders nothing.
pub fn run_status_label(status: &str) -> String {
    match status {
        "blocked_config" => "Blocked (config)".to_owned(),
        "no_change" => "No change".to_owned(),
        other => other.to_owned(),
    }
}

/// Desktop rows carry the job name inline (mobile rows render `job.name`
/// as-is). A gateway row without a name gets a desktop fallback so the row
/// never renders blank (mobile renders an empty Text — a delta).
pub fn display_name(name: &str) -> String {
    if name.is_empty() {
        "(unnamed job)".to_owned()
    } else {
        name.to_owned()
    }
}

/// The missed-fire row cue (mobile "Fire failed" badge —
/// `cron_badge_dispatch_error`): the desktop has no details dialog, so the
/// mobile details-dialog build (`detail (at)`) rides along. Shells shrink
/// for missing detail/at. Empty string = no stamp, no cue.
pub fn fire_error_label(fire_error: Option<&hermes_proto::rest::CronJobFireError>) -> String {
    let Some(err) = fire_error else {
        return String::new();
    };
    let at = err.at.as_deref().unwrap_or("");
    let detail = err.detail.as_deref().unwrap_or("");
    let mut label = String::from("Fire failed");
    if !detail.is_empty() {
        label.push_str(" — ");
        label.push_str(detail);
    }
    if !at.is_empty() {
        label.push_str(&format!(" ({at})"));
    }
    label
}

/// `CronExpressionFormatter` port (mobile `util/CronExpressionFormatter.kt`):
/// five-field cron → human text. Non-5-field input or unparseable patterns
/// return the schedule UNCHANGED; a caught parse error (Kotlin `catch`)
/// → "Raw: <schedule>".
pub fn cron_to_human_readable(schedule: &str) -> String {
    let clean = schedule.split_whitespace().collect::<Vec<_>>().join(" ");
    let parts: Vec<&str> = clean.split(' ').collect();
    if parts.len() != 5 {
        // Kotlin `if (parts.size != 5) return schedule` — a whitespace-only
        // input collapses into one empty token and lands here too.
        return schedule.to_owned();
    }
    let fields = parts.try_into().expect("5 fields checked");
    match cron_parts_to_readable(&fields, schedule) {
        Ok(text) => text,
        // Kotlin catch (out-of-table index, e.g. dow 9 / month 13) → "Raw: ".
        Err(CronFail) => format!("Raw: {schedule}"),
    }
}

/// The mobile try-body as a fallible pure function (Err = the Kotlin catch
/// class; pattern misses fall through to the next step, then to the
/// schedule-unchanged fallback).
struct CronFail;

fn cron_parts_to_readable(parts: &[&str; 5], schedule: &str) -> Result<String, CronFail> {
    let [minute_part, hour_part, dom_part, month_part, dow_part] = *parts;
    let hours_list = parse_field(hour_part, 0, 23);
    let minutes_list = parse_field(minute_part, 0, 59);

    // 1. simple shortcuts (mobile parseSimpleShortcuts).
    if minute_part.starts_with("*/")
        && hour_part == "*"
        && dom_part == "*"
        && month_part == "*"
        && dow_part == "*"
        && let Ok(step) = minute_part[2..].parse::<i64>()
    {
        return Ok(format!("Every {step} minutes"));
    }
    if minute_part == "0"
        && hour_part.starts_with("*/")
        && dom_part == "*"
        && month_part == "*"
        && dow_part == "*"
        && let Ok(step) = hour_part[2..].parse::<i64>()
    {
        return Ok(format!("Every {step} hours"));
    }
    if minute_part == "0"
        && hour_part == "0"
        && dom_part == "*"
        && month_part == "*"
        && dow_part == "*"
    {
        return Ok("Every day at midnight".to_owned());
    }

    // 2. day-of-month (± month).
    if dom_part != "*" && month_part != "*" && dow_part == "*" {
        let doms = parse_field(dom_part, 1, 31);
        let months = parse_field(month_part, 1, 12);
        if doms.len() == 1 && months.len() == 1 && hours_list.len() == 1 && minutes_list.len() == 1
        {
            let time = format_time(hours_list[0], minutes_list[0]);
            let month = month_name(months[0])?;
            let dom = format_ordinal(doms[0]);
            return Ok(if time == "midnight" {
                format!("On {month} {dom} at midnight")
            } else {
                format!("On {month} {dom} at {time}")
            });
        }
    }
    if dom_part != "*" && month_part == "*" && dow_part == "*" {
        let doms = parse_field(dom_part, 1, 31);
        if doms.len() == 1 && hours_list.len() == 1 && minutes_list.len() == 1 {
            let time = format_time(hours_list[0], minutes_list[0]);
            let dom = format_ordinal(doms[0]);
            return Ok(format!("On the {dom} of every month at {time}"));
        }
    }

    // 3. days-of-week.
    if dow_part != "*"
        && dom_part == "*"
        && month_part == "*"
        && hours_list.len() == 1
        && minutes_list.len() == 1
    {
        let time = format_time(hours_list[0], minutes_list[0]);
        if dow_part.contains('-') {
            let bounds: Vec<&str> = dow_part.split('-').collect();
            if bounds.len() == 2 {
                let start = bounds[0].parse::<usize>().unwrap_or(usize::MAX);
                let end = bounds[1].parse::<usize>().unwrap_or(usize::MAX);
                // Kotlin: `start in 0..7 && end in 0..7` → named range else
                // falls through (a non-numeric bound parses as MAX here and
                // drops out of range the same way).
                if let (Some(start), Some(end)) = (dow_name_checked(start), dow_name_checked(end)) {
                    return Ok(format!("At {time} {start} through {end}"));
                }
            }
        }
        let dows = parse_field(dow_part, 0, 7);
        if dows.len() == 1 {
            // Kotlin INDEXES the 8-name table (`dowNames[dows[0]]`) — a dow
            // value beyond 7 throws there → catch → "Raw: " on the desktop.
            let name = dow_name_checked(dows[0].max(0) as usize).ok_or(CronFail)?;
            return Ok(format!("Every {name} at {time}"));
        }
    }

    // 4. general day (all three wildcards).
    if dom_part == "*"
        && month_part == "*"
        && dow_part == "*"
        && !hours_list.is_empty()
        && minutes_list.len() == 1
    {
        let times: Vec<String> = hours_list
            .iter()
            .map(|h| format_time(*h, minutes_list[0]))
            .collect();
        let desc = if times.len() > 1 {
            let (last, rest) = times.split_last().expect("len > 1");
            format!("{} and {}", rest.join(", "), last)
        } else {
            times[0].clone()
        };
        return Ok(format!("At {desc} every day"));
    }

    // Fallback: the schedule as-is.
    Ok(schedule.to_owned())
}

/// `dowNames` (8 entries — Sunday at BOTH 0 and 7); an out-of-range index
/// is the Kotlin catch class → Err.
fn dow_name_checked(index: usize) -> Option<&'static str> {
    const DOW_NAMES: [&str; 8] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    DOW_NAMES.get(index).copied()
}

/// `monthNames` — index 1-12 carries the months; index 0 is Kotlin's own
/// empty-string slot (renders an empty month label, no throw); anything
/// beyond 12 indexes past the 13-entry list → Kotlin catch class → Err.
fn month_name(index: i64) -> Result<&'static str, CronFail> {
    const MONTH_NAMES: [&str; 13] = [
        "",
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    if (0..13).contains(&index) {
        Ok(MONTH_NAMES[index as usize])
    } else {
        Err(CronFail)
    }
}

fn format_time(h: i64, m: i64) -> String {
    if h == 0 && m == 0 {
        return "midnight".to_owned();
    }
    format!("{h:02}:{m:02}")
}

fn format_ordinal(d: i64) -> String {
    if (11..=13).contains(&(d % 100)) {
        format!("{d}th")
    } else {
        match d % 10 {
            1 => format!("{d}st"),
            2 => format!("{d}nd"),
            3 => format!("{d}rd"),
            _ => format!("{d}th"),
        }
    }
}

/// Mobile `parseField`: `*` expands to the (min..max) range ONLY; comma
/// lists recurse (distinct + sorted); `a-b` ranges expand (a > b → the
/// EMPTY range, Kotlin parity); a bare integer returns itself; anything
/// else is empty. The min/max NEVER bound parsed values (a parsed value
/// outside them survives — what the formatter's catch class exists for).
fn parse_field(field: &str, min: i64, max: i64) -> Vec<i64> {
    if field == "*" {
        return (min..=max).collect();
    }
    if field.contains(',') {
        let mut out: Vec<i64> = field
            .split(',')
            .flat_map(|part| parse_field(part, min, max))
            .collect();
        out.sort_unstable();
        out.dedup();
        return out;
    }
    if field.contains('-') {
        let parts: Vec<&str> = field.split('-').collect();
        if parts.len() == 2 {
            // Kotlin: a non-parsing bound → return emptyList() outright.
            let (Ok(start), Ok(end)) = (parts[0].parse::<i64>(), parts[1].parse::<i64>()) else {
                return Vec::new();
            };
            return (start..=end).collect();
        }
    }
    field.parse::<i64>().map(|n| vec![n]).unwrap_or_default()
}

/// The bridge-side view of one row (flush-computed; the bridge fans these
/// into the parallel QStringList properties).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronRowView {
    pub id: String,
    pub name: String,
    pub badge: &'static str,
    pub slot: &'static str,
    pub schedule_human: String,
    pub schedule_raw: String,
    /// Non-empty run-status cell (mobile special copy for the two sentinel
    /// statuses; "" = no cell).
    pub run: String,
    /// Non-empty next-run alias.
    pub next: String,
    /// The missed-fire cue ("" = no stamp).
    pub fire: String,
    pub can_pause: bool,
    pub can_resume: bool,
}

/// One row's display state (the card's locked row-display fields over the
/// E2.1 `CronJob` accessor port).
pub fn row_view(job: &CronJob) -> CronRowView {
    let state = CronJobDisplayState::from(job.state.as_deref());
    let schedule_text = job.schedule_text();
    let run_alias = job.last_run_status_view();
    CronRowView {
        id: job.id.clone(),
        name: display_name(&job.name),
        badge: state.badge(),
        slot: state.slot(),
        schedule_human: cron_to_human_readable(&schedule_text),
        schedule_raw: schedule_text,
        // The run cell hides entirely when the alias is empty.
        run: if run_alias.is_empty() {
            String::new()
        } else {
            run_status_label(&run_alias)
        },
        next: job.next_run_time(),
        fire: fire_error_label(job.last_fire_error.as_ref()),
        can_pause: state.can_pause(),
        can_resume: state.can_resume(),
    }
}

// ── Engine ───────────────────────────────────────────────────────────────────

/// Engine ops (GUI → engine, fire-and-forget over the inbox).
pub enum CronOp {
    /// Attach to a saved connection profile (secrets via the profile
    /// store — never through QML). Empty id = the SELECTED profile.
    Activate {
        profile_id: String,
    },
    /// Fresh list (screen visit / explicit retry / manual refresh).
    Refresh,
    Pause {
        id: String,
    },
    Resume {
        id: String,
    },
    Trigger {
        id: String,
    },
    /// Arm the delete-confirm target (mobile `requestDeleteJob`).
    RequestDelete {
        id: String,
    },
    /// Run the armed delete and disarm the target (`confirmDeleteJob`).
    ConfirmDelete,
    /// Disarm without deleting (mobile `dismissDeleteDialog`).
    CancelDelete,
    /// --cronsmoke: canned in-memory jobs, no sockets, no stores.
    StartFixture,
    /// Fixtured stand-in for the global `cron.changed` broadcast (the
    /// smoke drives the silent-relist leg deterministically).
    DebugChanged,
}

enum Inbox {
    Op(CronOp),
    /// A ws frame from the engine's own connection (generation-tagged).
    Incoming {
        generation: u64,
        incoming: WsIncoming,
    },
    /// The connection status of the current generation.
    Status {
        generation: u64,
        status: ConnectionStatus,
    },
    /// Canned fixture drives (the stand-in for real gateway traffic).
    Fixture(CronFixtureEvent),
}

enum CronFixtureEvent {
    /// The stand-in `cron.changed` broadcast → silent re-list.
    Changed,
}

/// The engine's one snapshot (the bridge's props mirror it).
#[derive(Debug, Clone)]
pub struct CronSnapshot {
    pub rows: Vec<CronRowView>,
    /// A first load is in flight (only the empty view drives the spinner).
    pub loading: bool,
    /// The LIST-load failure surface (mobile errorMessage class).
    pub error: String,
    /// The failure was a stale credential — the Connect screen owns re-auth.
    pub error_auth_stale: bool,
    /// The last FAILED action's report (mobile toast copy without the
    /// toast; cleared by the next successful/started action).
    pub action_error: String,
    /// The armed delete target ("" = none).
    pub delete_target_id: String,
    pub delete_target_name: String,
    /// Completed list deliveries (re-lists after actions included).
    pub refresh_seq: u64,
}

#[derive(Default)]
pub struct CronEngineConfig {
    /// Profiles dir override (tests). `None` = the XDG-managed default.
    pub profiles_dir: Option<std::path::PathBuf>,
    /// WS config override + credential — BOTH must be set for the seam to
    /// engage (chat/sessions engine-test shape): the ws side uses the
    /// seam, the REST side still builds from the profile store.
    pub ws_config: Option<WsConfig>,
    pub credential: Option<Box<dyn CredentialSource>>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct CronEngine {
    rx: Arc<Mutex<mpsc::Receiver<CronSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<Inbox>,
    _rt: Runtime,
}

impl CronEngine {
    /// Test/config variant: profiles-dir + ws-seam overrides, hermetic
    /// under --selftest.
    pub fn with_config(cfg: CronEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let (fixture_tx, fixture_rx) = tio_mpsc::channel(16);
        let rt = Runtime::new().expect("tokio runtime for the cron engine");
        // Hermetic --selftest: no engine task (sessions parity — no
        // sockets, no config-dir side effects; nothing then answers ops).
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
            // context — tokio::spawn would panic; sessions/logs rule).
            rt.spawn(task.run());
        }
        CronEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    /// Drained by the bridge pump on the GUI thread.
    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<CronSnapshot>>> {
        self.rx.clone()
    }

    pub fn activate(&self, profile_id: &str) {
        let _ = self.ops.send(Inbox::Op(CronOp::Activate {
            profile_id: profile_id.to_owned(),
        }));
    }

    pub fn refresh(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::Refresh));
    }

    pub fn pause(&self, id: &str) {
        let _ = self
            .ops
            .send(Inbox::Op(CronOp::Pause { id: id.to_owned() }));
    }

    pub fn resume(&self, id: &str) {
        let _ = self
            .ops
            .send(Inbox::Op(CronOp::Resume { id: id.to_owned() }));
    }

    pub fn trigger(&self, id: &str) {
        let _ = self
            .ops
            .send(Inbox::Op(CronOp::Trigger { id: id.to_owned() }));
    }

    pub fn request_delete(&self, id: &str) {
        let _ = self
            .ops
            .send(Inbox::Op(CronOp::RequestDelete { id: id.to_owned() }));
    }

    pub fn confirm_delete(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::ConfirmDelete));
    }

    pub fn cancel_delete(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::CancelDelete));
    }

    pub fn start_fixture(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::StartFixture));
    }

    /// Fixture-only probe (debug invokable parity with the shell's
    /// debugMatchAction); a no-op in real mode.
    pub fn debug_push_changed(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::DebugChanged));
    }
}

/// Build the engine task with the inbox it consumes (sessions shape).
fn engine_task(
    cfg: CronEngineConfig,
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<CronFixtureEvent>,
    fixture_rx: tio_mpsc::Receiver<CronFixtureEvent>,
    snapshot_tx: mpsc::Sender<CronSnapshot>,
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
        connection: None,
        rest: None,
        profiles: None,
        wired_profile_id: None,
        rows: Vec::new(),
        delete_target: None,
        changed_queued: false,
        loading: false,
        error: String::new(),
        error_auth_stale: false,
        action_error: String::new(),
        refresh_seq: 0,
        dirty: true,
    }
}

/// The active WS (loop-owned). The engine never calls over the socket —
/// only `cron.changed` + status arrive — but the handle is held for the
/// connection's LIFETIME (dropping it tears the client down).
struct ActiveConnection {
    _ws: WsClient,
}

/// Per-generation WS credential acquisition — the cron engine's copy of
/// the sessions engine's `WireAuth` (deliberate duplication: the locked
/// architecture allows no new APIs on the sibling engines — sessions
/// parity). Token mode re-mints the SPA token per generation with the
/// stored token as fallback; ticket mode mints `api/auth/ws-ticket` with
/// the stored session cookie.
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
            // (chat/sessions parity).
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

/// The gated ws-ticket wire shape (sessions' `WsTicket` decode, local).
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

/// The engine task; mutates loop-owned state serially through the inbox.
struct EngineTask {
    fixture: bool,
    cfg: CronEngineConfig,
    /// Self-directed ops (coalesced relists) loop through the same inbox.
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<CronFixtureEvent>,
    /// Drained by one forwarder into the inbox (sessions fixture pattern).
    fixture_rx: Option<tio_mpsc::Receiver<CronFixtureEvent>>,
    snapshot_tx: mpsc::Sender<CronSnapshot>,
    /// Generation of the CURRENT ACTIVE connection; forwarders of replaced
    /// clients are dropped by tagging.
    generation: u64,
    connection: Option<ActiveConnection>,
    /// The wired REST client (`api/cron/*`; loop-owned; no ws calls).
    rest: Option<RestClient>,
    /// Which saved profile the transports were built from.
    wired_profile_id: Option<String>,
    profiles: Option<ProfileStore>,
    // ── list state ──
    rows: Vec<CronJob>,
    /// The armed delete target id ("" = none, mobile deleteTarget).
    delete_target: Option<String>,
    /// A `cron.changed` relist is already queued (serial-inbox coalescing).
    changed_queued: bool,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    action_error: String,
    refresh_seq: u64,
    dirty: bool,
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
                Inbox::Fixture(event) => self.apply_fixture(event),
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
        let snapshot = CronSnapshot {
            rows: self.rows.iter().map(row_view).collect(),
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            action_error: self.action_error.clone(),
            delete_target_id: self.delete_target.clone().unwrap_or_default(),
            delete_target_name: self
                .rows
                .iter()
                .find(|j| Some(j.id.as_str()) == self.delete_target.as_deref())
                .map(|j| display_name(&j.name))
                .unwrap_or_default(),
            refresh_seq: self.refresh_seq,
        };
        let _ = self.snapshot_tx.send(snapshot);
    }

    async fn handle_op(&mut self, op: CronOp) {
        match op {
            CronOp::Activate { profile_id } => self.op_activate(profile_id).await,
            CronOp::Refresh => {
                // Processing a real refresh clears the coalescing flag — a
                // push queued DURING this refresh queues one more (sessions
                // parity: the silent relist never swallows a later change).
                self.changed_queued = false;
                self.op_refresh().await;
            }
            CronOp::Pause { id } => self.op_action("pause", id).await,
            CronOp::Resume { id } => self.op_action("resume", id).await,
            CronOp::Trigger { id } => self.op_action("trigger", id).await,
            CronOp::RequestDelete { id } => {
                // Mobile requestDeleteJob: arm the target (the dialog
                // opens; NOTHING deletes). A re-request replaces the target.
                self.delete_target = Some(id);
                self.mark_dirty();
            }
            CronOp::ConfirmDelete => {
                // Mobile confirmDeleteJob: `target ?: return` — confirming
                // with no armed target is a no-op (one tap never deletes).
                let Some(id) = self.delete_target.take() else {
                    return;
                };
                self.mark_dirty();
                self.op_action("delete", id).await;
            }
            CronOp::CancelDelete => {
                // Mobile dismissDeleteDialog: disarm only.
                if self.delete_target.is_some() {
                    self.delete_target = None;
                    self.mark_dirty();
                }
            }
            CronOp::StartFixture => self.start_fixture(),
            CronOp::DebugChanged => {
                // Fixture only; the real broadcast arrives via the ws.
                if self.fixture {
                    self.apply_fixture(CronFixtureEvent::Changed);
                }
            }
        }
    }

    /// Attach to a saved connection profile (logs arm: open the store,
    /// resolve profile + secrets, build the REST client; then the ws with
    /// the per-generation credential). Activation REBUILDS both transports
    /// (chat per-activate precedent — a fresh SPA mint recovers stale
    /// credentials on revisit). The credential seam (test/live path) skips
    /// the store for the WS side ONLY.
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
            self.connection = None;
            self.rest = None;
            self.wired_profile_id = None;
            self.mark_dirty();
            return;
        };
        let secrets = profiles.secrets_for(&profile.id);
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            // An unparseable saved URL is a connect-screen concern; every
            // fetch then fails with its typed error (sessions parity).
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        // ── the REST client (logs-engine activation arm) ──
        let rest = match profile.auth_mode {
            ProfileAuthMode::Ticket => {
                // Gated mode: the cookie is the sole credential (no
                // Authorization header ever — issue #470). (Cloned: the
                // secrets feed the WireAuth clone below.)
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
                        self.connection = None;
                        self.rest = None;
                        self.mark_dirty();
                        return;
                    }
                }
            }
            ProfileAuthMode::Token => {
                // Token mode: SPA-mint first (loopback tokens regenerate per
                // server start), stored token fallback (WireAuth.acquire
                // parity); BOTH missing → the fetch's typed 401 owns the
                // stale surface. (Cloned: `secrets` feeds the WireAuth
                // clone below.)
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
                    self.connection = None;
                    self.rest = None;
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
        // ── the ws client (sessions wire arm: own connection for the
        // global `cron.changed` broadcasts) ──
        let generation = self.generation;
        let ws_connection = if self.cfg.credential.is_some() && self.cfg.ws_config.is_some() {
            let credential = self.cfg.credential.take().expect("seam checked");
            let ws_config = self.cfg.ws_config.take().expect("seam checked");
            Some(self.wire_connection(credential, ws_config, generation))
        } else {
            let auth = WireAuth::from_profile(&profile, &secrets);
            let ws_config = WsConfig::new(auth.endpoint.to_string());
            let credential: Box<dyn CredentialSource> =
                Box::new(CallbackSource::new(move |_generation| {
                    let auth = auth.clone();
                    Box::pin(async move { auth.acquire().await })
                }));
            Some(self.wire_connection(credential, ws_config, generation))
        };
        self.connection = ws_connection;
        self.rest = Some(rest);
        self.wired_profile_id = Some(profile.id);
        self.error = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
        // The list loads immediately (REST does not wait for the ws).
        self.op_refresh().await;
    }

    /// One failed activation: report class-only (no secrets ever).
    fn fail_activate(&mut self, reason: String) {
        self.error = reason;
        self.error_auth_stale = false;
        self.connection = None;
        self.rest = None;
        self.mark_dirty();
    }

    /// Spawn the ws client + its (status + event) forwarders into the
    /// inbox (sessions `wire_connection` shape; the cron engine only
    /// LISTENS — `cron.changed` and the auth status).
    fn wire_connection(
        &mut self,
        credential: Box<dyn CredentialSource>,
        ws_config: WsConfig,
        generation: u64,
    ) -> ActiveConnection {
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
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        ActiveConnection { _ws: ws }
    }

    /// Connection status of the engine's own ws — only two states act:
    /// the REST list does not need the socket; the auth expiry and the
    /// connected landing do (sessions parity).
    async fn handle_status(&mut self, status: ConnectionStatus) {
        match status {
            ConnectionStatus::AuthExpired => {
                // T4's typed stale message; the connect screen owns re-auth.
                self.error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
                self.loading = false;
                self.mark_dirty();
            }
            ConnectionStatus::Connected => {
                // Landing refresh — the ws handshake finishing means the
                // dashboard is reachable; the REST list refreshes silently.
                if self.rows.is_empty() {
                    self.loading = true;
                }
                self.changed_queued = false;
                self.mark_dirty();
                self.op_refresh().await;
            }
            // Disconnected / Connecting / Reconnecting: the REST list stays
            // last-good; the error surfaces own the transport story.
            _ => {}
        }
    }

    /// One frame from the engine's own ws. Only `cron.changed` acts.
    async fn handle_incoming(&mut self, incoming: WsIncoming) {
        match incoming {
            WsIncoming::Event { envelope, .. } => self.on_envelope(envelope).await,
            WsIncoming::RpcError { error, .. } => {
                // The engine never CALLS over the ws; stray error frames
                // carry nothing this screen surfaces (list errors ride the
                // REST fetch path; no secrets ever logged).
                let _ = error;
            }
            WsIncoming::RpcResult { .. } | WsIncoming::Unknown { .. } => {}
            WsIncoming::ServerRequest { .. } => {
                // Not answered here (chat screen territory).
            }
        }
    }

    async fn on_envelope(&mut self, envelope: EventEnvelope) {
        if envelope.event_type.as_deref() == Some(CRON_CHANGED) {
            // SILENT relist, coalesced (a broadcast storm queues ONE —
            // issue #784: no spinner, no view reset).
            if self.changed_queued {
                return;
            }
            self.changed_queued = true;
            let _ = self.inbox_tx.send(Inbox::Op(CronOp::Refresh));
        }
    }

    /// Fresh list (screen visit / retry / manual refresh / the change
    /// push / an action's completion). The serial inbox never overlaps
    /// fetches; a queued duplicate refetches after the current one.
    async fn op_refresh(&mut self) {
        if self.rest.is_none() && !self.fixture {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.mark_dirty();
            return;
        }
        if self.rows.is_empty() {
            self.loading = true;
        }
        self.mark_dirty();
        if self.fixture {
            self.fixture_relist();
            return;
        }
        let result = match self.rest.as_ref() {
            Some(rest) => rest.get_cron_jobs().await,
            None => return,
        };
        match result {
            Ok(jobs) => self.apply_jobs(jobs),
            Err(RestError::AuthExpired { .. }) => {
                // T4's typed stale message; the connect screen owns re-auth.
                self.error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
            }
            Err(err) => {
                // Rows are KEPT (never wiped); an empty view shows the
                // error surface (mobile no-cache-error parity).
                self.error = format!("Failed to load cron jobs: {err}");
                self.error_auth_stale = false;
            }
        }
        self.loading = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    /// Apply a decoded list: the wire order kept as-is; a successful fetch
    /// clears the LIST error (the ACTION error is its own surface).
    fn apply_jobs(&mut self, jobs: Vec<CronJob>) {
        self.rows = jobs;
        self.error = String::new();
        self.error_auth_stale = false;
    }

    /// One quick action. CARD LOCK: no optimistic mutation — on failure the
    /// rows stay and `action_error` surfaces; on success the engine
    /// re-lists over REST (kill→refresh ordering, E1.3).
    async fn op_action(&mut self, verb: &str, id: String) {
        if self.fixture {
            self.fixture_action(verb, id);
            return;
        }
        // The rest borrow ends before any state application (op_refresh's
        // hoist shape — the result is owned once the call resolves).
        let result = match self.rest.as_ref() {
            Some(rest) => match verb {
                "pause" => rest.pause_cron_job(&id).await,
                "resume" => rest.resume_cron_job(&id).await,
                "trigger" => rest.trigger_cron_job(&id).await,
                _ => rest.delete_cron_job(&id).await,
            },
            None => {
                self.action_error = format!("Failed to {verb} cron job: not connected");
                self.mark_dirty();
                return;
            }
        };
        match result {
            Ok(()) => {
                // Completed action → silent re-list (rows exist → no
                // spinner; the fresh list reports the change).
                self.action_error = String::new();
                self.op_refresh().await;
            }
            Err(RestError::AuthExpired { .. }) => {
                self.action_error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
                self.mark_dirty();
            }
            Err(err) => {
                // Rows KEPT; mobile toast copy without the toast.
                self.action_error = format!("Failed to {verb} cron job: {err}");
                self.mark_dirty();
            }
        }
    }

    // ── fixture (--cronsmoke: canned, no sockets, no stores) ─────────────

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.connection = None;
        self.error = String::new();
        self.error_auth_stale = false;
        self.action_error = String::new();
        self.rows = fixture_rows();
        self.mark_dirty();
        self.fixture_relist();
        // Canned pushes, like gateway traffic arriving later: ONE
        // `cron.changed` broadcast → silent re-list (sessions pattern).
        let tx = self.fixture_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(FIXTURE_PUSH_DELAY).await;
            let _ = tx.send(CronFixtureEvent::Changed).await;
        });
    }

    fn apply_fixture(&mut self, event: CronFixtureEvent) {
        match event {
            CronFixtureEvent::Changed => {
                // SILENT relist (no loading flag, nothing reset beyond the
                // canned truth itself — issue #784 parity).
                self.fixture_relist();
            }
        }
    }

    /// The canned list IS the list; completed actions mutate the CANNED
    /// state (pause/resume flip the job state, delete removes) so the
    /// re-list provably reflects the action.
    fn fixture_relist(&mut self) {
        self.loading = false;
        self.error = String::new();
        self.error_auth_stale = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    fn fixture_action(&mut self, verb: &str, id: String) {
        // Canned-fail: the `fx-fail…` ids answer every action with a
        // failure (rows KEPT, actionError surfaces).
        if id.starts_with("fx-fail") {
            self.action_error = format!("Failed to {verb} cron job: canned failure");
            self.mark_dirty();
            return;
        }
        match verb {
            "pause" => {
                if let Some(job) = self.rows.iter_mut().find(|j| j.id == id) {
                    job.state = Some("paused".into());
                }
            }
            "resume" => {
                if let Some(job) = self.rows.iter_mut().find(|j| j.id == id) {
                    job.state = Some("scheduled".into());
                }
            }
            "trigger" => {
                // Mobile trigger: no local change; the re-list carries it.
            }
            "delete" => {
                // The confirmed target's row leaves the CANNED list.
                self.rows.retain(|j| j.id != id);
            }
            other => {
                self.action_error = format!("Failed to {other} cron job: unknown action");
                self.mark_dirty();
                return;
            }
        }
        self.action_error = String::new();
        self.fixture_relist();
    }
}

// ── The canned fixture list (deterministic; every display chain present) ─────

fn fixture_rows() -> Vec<CronJob> {
    [
        serde_json::json!({
            "id": "fx-nowcast", "name": "Nowcast",
            "schedule": {"display": "every 5min"},
            "state": "active",
            "last_run_status": "exited",
            "next_run": "2026-10-15T09:00+02:00",
            "last_run_at": "2026-10-15T08:55+02:00",
            "repeat": {"times": 100, "completed": 3}
        }),
        serde_json::json!({
            "id": "fx-legacy", "name": "Legacy job",
            "schedule_display": "Every day at noon",
            "state": "scheduled",
            "last_status": "exited",
            "next_run_at": "2026-10-15T12:00+02:00"
        }),
        serde_json::json!({
            "id": "fx-cron", "name": "Weekly report",
            "schedule": "0 9 * * 1",
            "state": "active"
        }),
        serde_json::json!({
            "id": "fx-paused", "name": "Paused job",
            "schedule": "*/10 * * * *",
            "state": "paused",
            "last_fire_error": {"at": "2026-10-15T08:00+02:00", "detail": "gateway unreachable"},
            "last_delivery_error": "the 08:00 fire missed the gateway"
        }),
        serde_json::json!({
            "id": "fx-blocked", "name": "Blocked job",
            "schedule": "30 6 * * saturday",
            "state": "active",
            "last_run_status": "blocked_config",
            "last_error": "no delivery target configured"
        }),
        serde_json::json!({
            "id": "fx-done", "name": "One-shot",
            "schedule": "0 8 14 10 *",
            "state": "completed",
            "last_run_status": "no_change"
        }),
        serde_json::json!({
            "id": "fx-fail", "name": "Failing actions",
            "schedule": "0 0 * * *",
            "state": "active"
        }),
    ]
    .into_iter()
    .map(|value| serde_json::from_value(value).expect("canned CronJob"))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── pure core: display state ────────────────────────────────────────

    #[test]
    fn display_state_matches_mobile_mapping() {
        // scheduled/active → Active; completed → Completed; error → Error;
        // anything else (missing, paused, unknown) → Paused fallback.
        assert_eq!(
            CronJobDisplayState::from(Some("scheduled")),
            CronJobDisplayState::Active
        );
        assert_eq!(
            CronJobDisplayState::from(Some("active")),
            CronJobDisplayState::Active
        );
        assert_eq!(
            CronJobDisplayState::from(Some("completed")),
            CronJobDisplayState::Completed
        );
        assert_eq!(
            CronJobDisplayState::from(Some("error")),
            CronJobDisplayState::Error
        );
        assert_eq!(
            CronJobDisplayState::from(Some("paused")),
            CronJobDisplayState::Paused,
            "unknown states fall back to PAUSED"
        );
        assert_eq!(
            CronJobDisplayState::from(Some("wat")),
            CronJobDisplayState::Paused
        );
        assert_eq!(CronJobDisplayState::from(None), CronJobDisplayState::Paused);
    }

    #[test]
    fn display_state_action_gates() {
        let active = CronJobDisplayState::from(Some("scheduled"));
        let paused = CronJobDisplayState::from(Some("paused"));
        let error = CronJobDisplayState::from(Some("error"));
        let done = CronJobDisplayState::from(Some("completed"));
        assert!(active.can_pause() && !active.can_resume());
        assert!(!paused.can_pause() && paused.can_resume());
        assert!(
            error.can_resume(),
            "an errored job resumes (mobile canResume)"
        );
        assert!(
            !done.can_pause() && !done.can_resume(),
            "completed gets neither"
        );
    }

    #[test]
    fn badge_and_slot_map_mobile_copy() {
        assert_eq!(
            (
                CronJobDisplayState::Active.badge(),
                CronJobDisplayState::Active.slot()
            ),
            ("Scheduled", "success")
        );
        assert_eq!(
            (
                CronJobDisplayState::Paused.badge(),
                CronJobDisplayState::Paused.slot()
            ),
            ("Paused", "neutral")
        );
        assert_eq!(
            (
                CronJobDisplayState::Completed.badge(),
                CronJobDisplayState::Completed.slot()
            ),
            ("Completed", "info")
        );
        assert_eq!(
            (
                CronJobDisplayState::Error.badge(),
                CronJobDisplayState::Error.slot()
            ),
            ("Error", "error")
        );
    }

    // ── pure core: row views ────────────────────────────────────────────

    fn job(value: serde_json::Value) -> CronJob {
        serde_json::from_value(value).expect("CronJob")
    }

    #[test]
    fn schedule_alias_chains_resolve_in_row_views() {
        // Object schedule's display wins over schedule_display (the proto
        // chains re-pinned one level up the row view).
        let view = row_view(&job(serde_json::json!({
            "id": "j1", "name": "Nowcast",
            "schedule": {"display": "every 5m"}, "schedule_display": "legacy",
        })));
        assert_eq!(view.schedule_raw, "every 5m");
        // Primitive cron → the formatter feeds the human line.
        let view = row_view(&job(serde_json::json!({
            "id": "j2", "name": "n", "schedule": "0 9 * * 1",
        })));
        assert_eq!(view.schedule_raw, "0 9 * * 1");
        assert_eq!(view.schedule_human, "Every Monday at 09:00");
        // No schedule at all → empty raw, human falls back to "".
        let view = row_view(&job(serde_json::json!({"id": "j3", "name": "n"})));
        assert_eq!(view.schedule_raw, "");
        assert_eq!(view.schedule_human, "");
    }

    #[test]
    fn last_run_alias_and_next_run_alias_resolved() {
        let view = row_view(&job(serde_json::json!({
            "id": "j1", "name": "n", "last_status": "exited", "next_run_at": "T1",
        })));
        assert_eq!(view.run, "exited");
        assert_eq!(view.next, "T1");
        // The sentinel run statuses render with their special copy.
        let view = row_view(&job(serde_json::json!({
            "id": "j2", "name": "n", "last_run_status": "blocked_config",
        })));
        assert_eq!(view.run, "Blocked (config)");
        let view = row_view(&job(serde_json::json!({
            "id": "j3", "name": "n", "last_run_status": "no_change",
        })));
        assert_eq!(view.run, "No change");
        // Empty aliases hide their cells.
        let view = row_view(&job(serde_json::json!({"id": "j4", "name": "n"})));
        assert_eq!(view.run, "");
        assert_eq!(view.next, "");
    }

    #[test]
    fn fire_error_stamp_becomes_the_row_cue() {
        let view = row_view(&job(serde_json::json!({
            "id": "j1", "name": "n",
            "last_fire_error": {"at": "2026-10-15T08:00+02:00", "detail": "gateway down"},
        })));
        assert_eq!(
            view.fire,
            "Fire failed — gateway down (2026-10-15T08:00+02:00)"
        );
        // Detail-only / at-only / empty stamp still cue ("Fire failed").
        let view = row_view(&job(serde_json::json!({
            "id": "j2", "name": "n", "last_fire_error": {"detail": "loopback"},
        })));
        assert_eq!(view.fire, "Fire failed — loopback");
        let view = row_view(&job(serde_json::json!({
            "id": "j3", "name": "n", "last_fire_error": {"at": "T9"},
        })));
        assert_eq!(view.fire, "Fire failed (T9)");
        let view = row_view(&job(serde_json::json!({
            "id": "j4", "name": "n", "last_fire_error": {},
        })));
        assert_eq!(view.fire, "Fire failed");
        // Absent stamp → no cue.
        let view = row_view(&job(serde_json::json!({"id": "j5", "name": "n"})));
        assert_eq!(view.fire, "");
    }

    #[test]
    fn empty_name_gets_the_desktop_fallback() {
        let view = row_view(&job(serde_json::json!({"id": "j1", "name": ""})));
        assert_eq!(view.name, "(unnamed job)");
        assert_eq!(display_name("Nowcast"), "Nowcast");
    }

    // ── pure core: the formatter port ───────────────────────────────────

    #[test]
    fn formatter_shortcut_table() {
        assert_eq!(cron_to_human_readable("*/5 * * * *"), "Every 5 minutes");
        assert_eq!(cron_to_human_readable("0 */3 * * *"), "Every 3 hours");
        assert_eq!(cron_to_human_readable("0 0 * * *"), "Every day at midnight");
    }

    #[test]
    fn formatter_day_of_month_and_month() {
        assert_eq!(cron_to_human_readable("0 9 1 7 *"), "On July 1st at 09:00");
        // The midnight special copy.
        assert_eq!(
            cron_to_human_readable("0 0 21 3 *"),
            "On March 21st at midnight"
        );
        // The 11-13 ordinal class + the 1st/2nd/3rd/th classes.
        assert_eq!(
            cron_to_human_readable("30 8 11 10 *"),
            "On October 11th at 08:30"
        );
        assert_eq!(cron_to_human_readable("15 7 2 5 *"), "On May 2nd at 07:15");
        assert_eq!(
            cron_to_human_readable("45 23 3 1 *"),
            "On January 3rd at 23:45"
        );
        assert_eq!(
            cron_to_human_readable("0 4 12 11 *"),
            "On November 12th at 04:00"
        );
        assert_eq!(
            cron_to_human_readable("5 6 13 1 *"),
            "On January 13th at 06:05"
        );
        assert_eq!(
            cron_to_human_readable("10 1 30 2 *"),
            "On February 30th at 01:10"
        );
        // DOM only (month/dow wildcards).
        assert_eq!(
            cron_to_human_readable("0 8 1 * *"),
            "On the 1st of every month at 08:00"
        );
        assert_eq!(
            cron_to_human_readable("30 6 4 * *"),
            "On the 4th of every month at 06:30"
        );
    }

    #[test]
    fn formatter_day_of_week() {
        assert_eq!(cron_to_human_readable("0 9 * * 1"), "Every Monday at 09:00");
        // Sunday at BOTH 0 and 7 (the 8-name table).
        assert_eq!(cron_to_human_readable("0 9 * * 0"), "Every Sunday at 09:00");
        assert_eq!(cron_to_human_readable("0 9 * * 7"), "Every Sunday at 09:00");
        // A named range.
        assert_eq!(
            cron_to_human_readable("30 7 * * 1-5"),
            "At 07:30 Monday through Friday"
        );
        assert_eq!(
            cron_to_human_readable("0 5 * * 6-0"),
            "At 05:00 Saturday through Sunday"
        );
    }

    #[test]
    fn formatter_general_day_lists() {
        assert_eq!(
            cron_to_human_readable("0 8,12 * * *"),
            "At 08:00 and 12:00 every day"
        );
        assert_eq!(
            cron_to_human_readable("0 8,12,18 * * *"),
            "At 08:00, 12:00 and 18:00 every day"
        );
        assert_eq!(cron_to_human_readable("0 9 * * *"), "At 09:00 every day");
    }

    #[test]
    fn formatter_fallbacks() {
        // Not five fields → unchanged.
        assert_eq!(cron_to_human_readable("hello world"), "hello world");
        assert_eq!(cron_to_human_readable(""), "");
        assert_eq!(cron_to_human_readable("* * * *"), "* * * *");
        assert_eq!(cron_to_human_readable("@daily"), "@daily");
        // Letters where numbers belong → empty lists → pattern misses →
        // the raw schedule (mobile renders "mon" literally too).
        assert_eq!(cron_to_human_readable("0 9 * * mon"), "0 9 * * mon");
        assert_eq!(cron_to_human_readable("30 x * * *"), "30 x * * *");
        assert_eq!(cron_to_human_readable("x 30 * * *"), "x 30 * * *");
        // Whitespace collapse doesn't change the parse.
        assert_eq!(cron_to_human_readable("*/5   * * * *"), "Every 5 minutes");
        // Out-of-table dow index → the Kotlin catch class → "Raw: ".
        assert_eq!(cron_to_human_readable("0 9 * * 9"), "Raw: 0 9 * * 9");
        // Out-of-table month (beyond the 13-entry list; dow wildcard per
        // the pattern's gate) → "Raw: ".
        assert_eq!(cron_to_human_readable("0 9 5 13 *"), "Raw: 0 9 5 13 *");
    }

    // ── engine (plain #[test] — the engine owns its runtime) ────────────

    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<CronSnapshot>>>,
        probe: impl Fn(&CronSnapshot) -> bool,
        limit_ms: u64,
    ) -> CronSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("cron receiver poisoned");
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
                "cron snapshot condition not met within {limit_ms}ms\n last: {last:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A drain window that PASSES when no NEW snapshot with refresh_seq
    /// above `before` arrives (the no-op assertions need stillness, not a
    /// probe match).
    fn assert_quiet(rx: &Arc<Mutex<mpsc::Receiver<CronSnapshot>>>, before: u64, settle_ms: u64) {
        std::thread::sleep(Duration::from_millis(settle_ms));
        let guard = rx.lock().expect("cron receiver poisoned");
        while let Ok(snapshot) = guard.try_recv() {
            assert_eq!(
                snapshot.refresh_seq, before,
                "the quiet window must run no re-list"
            );
        }
    }

    #[test]
    fn fixture_renders_the_canned_list() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let snap = wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 1, 5_000);
        assert_eq!(snap.error, "");
        assert!(!snap.loading);
        assert_eq!(snap.rows[0].name, "Nowcast");
        assert_eq!(snap.rows[0].badge, "Scheduled");
        assert_eq!(snap.rows[0].schedule_raw, "every 5min");
        assert_eq!(snap.rows[1].schedule_raw, "Every day at noon");
        assert_eq!(snap.rows[2].schedule_human, "Every Monday at 09:00");
        // The paused row carries the fire cue + its action gates.
        let paused = &snap.rows[3];
        assert_eq!(paused.badge, "Paused");
        assert!(paused.can_resume && !paused.can_pause);
        assert!(paused.fire.starts_with("Fire failed — "), "{}", paused.fire);
        // Sentinel run statuses + completed row.
        assert_eq!(snap.rows[4].run, "Blocked (config)");
        assert_eq!(snap.rows[5].run, "No change");
        assert_eq!(snap.rows[5].badge, "Completed");
        assert_eq!(snap.rows[5].slot, "info");
    }

    #[test]
    fn fixture_pause_resume_and_confirm_gated_delete() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        // The start push (the stand-in `cron.changed`) lands ~100 ms in —
        // CONSUME it before the action legs so the later quiet asserts
        // cannot race it (refresh_seq: initial relist + the push = 2).
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);

        // PAUSE the weekly job: the canned state flips → the re-list shows
        // a Paused row, no error.
        engine.pause("fx-cron");
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.id == "fx-cron" && r.badge == "Paused")
            },
            5_000,
        );
        assert!(snap.action_error.is_empty());

        // RESUME it back: badge reads Scheduled again.
        engine.resume("fx-cron");
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.id == "fx-cron" && r.badge == "Scheduled")
            },
            5_000,
        );
        assert!(snap.action_error.is_empty());

        // DELETE is CONFIRM-GATED: the request only ARMS the target;
        // nothing left the list.
        engine.request_delete("fx-cron");
        let snap = wait_snapshot(&rx, |s| !s.delete_target_id.is_empty(), 5_000);
        assert_eq!(snap.delete_target_id, "fx-cron");
        assert_eq!(snap.delete_target_name, "Weekly report");
        assert!(snap.rows.iter().any(|r| r.id == "fx-cron"), "arms only");

        // Cancel: disarms, the row stays.
        engine.cancel_delete();
        let snap = wait_snapshot(&rx, |s| s.delete_target_id.is_empty(), 5_000);
        assert!(snap.rows.iter().any(|r| r.id == "fx-cron"));

        // The cycle again — confirm THIS time: the row leaves.
        engine.request_delete("fx-cron");
        wait_snapshot(&rx, |s| !s.delete_target_id.is_empty(), 5_000);
        engine.confirm_delete();
        let snap = wait_snapshot(
            &rx,
            |s| s.delete_target_id.is_empty() && !s.rows.iter().any(|r| r.id == "fx-cron"),
            5_000,
        );
        assert_eq!(snap.rows.len(), 6, "the confirmed delete removed the row");

        // Trigger bumps the seq without a local change.
        let before = snap.refresh_seq;
        engine.trigger("fx-nowcast");
        let snap = wait_snapshot(&rx, |s| s.refresh_seq > before, 5_000);
        assert!(snap.rows.iter().any(|r| r.id == "fx-nowcast"));
        assert!(snap.action_error.is_empty());

        // Confirm with NO armed target is the mobile no-op: no re-list.
        let before = snap.refresh_seq;
        engine.confirm_delete();
        assert_quiet(&rx, before, 250);
    }

    #[test]
    fn fixture_failed_action_keeps_rows_and_surfaces_the_error() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);
        // The canned-fail id fails pause: rows stay, the error surfaces.
        engine.pause("fx-fail-1");
        let snap = wait_snapshot(&rx, |s| !s.action_error.is_empty(), 5_000);
        assert_eq!(
            snap.action_error,
            "Failed to pause cron job: canned failure"
        );
        assert_eq!(snap.rows.len(), 7, "the failed action kept the list");
        assert!(
            snap.rows.iter().any(|r| r.id == "fx-fail"),
            "the failing job's row survives"
        );
        // The next SUCCESSFUL action clears the surface (resume an ACTIVE
        // canned job — the fx-fail ids fail on purpose).
        engine.resume("fx-cron");
        let snap = wait_snapshot(&rx, |s| s.action_error.is_empty(), 5_000);
        assert_eq!(snap.action_error, "");
        assert_eq!(snap.rows.len(), 7);
    }

    #[test]
    fn fixture_changed_push_relists_silently_and_keeps_mutations() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        // The START push lands ~100 ms in: the silent re-list runs (no
        // loading flag ever set, rows intact).
        let snap = wait_snapshot(&rx, |s| s.refresh_seq >= 2 && !s.loading, 5_000);
        assert_eq!(snap.rows.len(), 7);
        assert_eq!(snap.error, "");
        // Mutate one row, then drive a FURTHER push (the debug stand-in for
        // the global broadcast): the re-list keeps the mutation and stays
        // silent — the mobile #784 semantics, not a reset-to-stale.
        engine.pause("fx-legacy");
        wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.id == "fx-legacy" && r.badge == "Paused")
            },
            5_000,
        );
        engine.debug_push_changed();
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.refresh_seq >= 4
                    && s.rows
                        .iter()
                        .any(|r| r.id == "fx-legacy" && r.badge == "Paused")
            },
            5_000,
        );
        assert!(!snap.loading);
        assert_eq!(snap.action_error, "");
    }

    #[test]
    fn refresh_without_a_connection_fails_with_the_connect_copy() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.refresh();
        let snapshot = wait_snapshot(&rx, |s| !s.error.is_empty(), 2_000);
        assert_eq!(
            snapshot.error,
            "Connect to a dashboard first (Connect screen)."
        );
        assert!(snapshot.rows.is_empty());
        assert!(!snapshot.error_auth_stale);
    }

    #[test]
    fn action_without_a_connection_surfaces_the_error() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.trigger("j1");
        let snapshot = wait_snapshot(&rx, |s| !s.action_error.is_empty(), 2_000);
        assert_eq!(
            snapshot.action_error,
            "Failed to trigger cron job: not connected"
        );
        assert_eq!(snapshot.error, "");
    }

    // ── the wire path (wiremock: EXACT REST paths + methods + relists) ──

    fn temp_profiles(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "hermes-cron-test-{tag}-{seq}-{}",
            std::process::id()
        ));
        // The override dir pre-exists; the store contract expects that.
        std::fs::create_dir_all(&dir).expect("profiles dir");
        dir
    }

    fn seed_mock_profile(tag: &str, token: &str, uri: &str) -> std::path::PathBuf {
        let port = uri
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .expect("mock port");
        let root = temp_profiles(tag);
        let store = ProfileStore::open(&root).expect("open seed profiles");
        store
            .upsert(
                hermes_store::ConnectionProfile {
                    id: format!("p-{tag}"),
                    name: "mock".to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: uri.to_owned(),
                    auth_mode: ProfileAuthMode::Token,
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

    /// The wire tests' ws side: an instantly-failing credential + a dead
    /// ws endpoint — acquire makes NO network call, so the mocks see ONLY
    /// the REST traffic the test counts.
    fn dead_ws_seam() -> (Option<WsConfig>, Option<Box<dyn CredentialSource>>) {
        // Box<dyn CredentialSource> via the annotation (sessions shape); the
        // closure boxes its future itself (CallbackSource::new contract).
        let credential: Box<dyn CredentialSource> =
            Box::new(CallbackSource::new(move |_generation| {
                Box::pin(async move {
                    Err::<Credential, CredentialError>(CredentialError::Rejected("nope".into()))
                })
            }));
        (
            Some(WsConfig::new("http://127.0.0.1:1".to_owned())),
            Some(credential),
        )
    }

    /// The actions test's mock dashboard (async setup; the runtime rides
    /// the plain #[test]'s manual runtime, sessions rule — the ENGINE owns
    /// its own runtime, a tokio test context would conflict).
    async fn build_actions_mocks() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        // The activation mint (REST client side).
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-1";</script>"#),
            )
            .expect(1)
            .mount(&server)
            .await;
        // The list: initial refresh + one re-list per completed action
        // (confirm/pause/resume/trigger = 4) = 5 GETs.
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer spa-tok-1",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([
                    {"id": "j1", "name": "Nowcast", "schedule": "0 9 * * 1",
                     "state": "scheduled"},
                    {"id": "j2", "name": "Legacy", "schedule_display": "Daily",
                     "state": "paused"}
                ])),
            )
            .expect(5)
            .mount(&server)
            .await;
        // The four quick actions — EXACT path + method per the E2.1 table
        // (pause/resume/trigger post, delete deletes).
        for (method, path) in [
            ("POST", "/api/cron/jobs/j1/pause"),
            ("POST", "/api/cron/jobs/j2/resume"),
            ("POST", "/api/cron/jobs/j1/trigger"),
            ("DELETE", "/api/cron/jobs/j2"),
        ] {
            wiremock::Mock::given(wiremock::matchers::method(method))
                .and(wiremock::matchers::path(path))
                .and(wiremock::matchers::header(
                    "authorization",
                    "Bearer spa-tok-1",
                ))
                .respond_with(wiremock::ResponseTemplate::new(204))
                .expect(1)
                .mount(&server)
                .await;
        }
        server
    }

    #[test]
    fn wire_actions_ride_the_exact_paths_and_relists() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(build_actions_mocks());

        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("wire", "stored-fallback", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        let snap = wait_snapshot(&rx, |s| s.rows.len() == 2 && s.refresh_seq >= 1, 5_000);
        assert_eq!(snap.rows[0].id, "j1");
        assert_eq!(snap.rows[0].badge, "Scheduled");
        assert_eq!(snap.rows[1].badge, "Paused");

        // The confirm-gated delete + the three ungate actions, riding the
        // exact paths above, each followed by a re-list (4 × GET).
        engine.request_delete("j2");
        engine.confirm_delete();
        engine.pause("j1");
        engine.resume("j2");
        engine.trigger("j1");
        let snap = wait_snapshot(
            &rx,
            |s| s.refresh_seq >= 5 && s.action_error.is_empty() && s.delete_target_id.is_empty(),
            8_000,
        );
        assert_eq!(snap.rows.len(), 2, "the canned response stands in for all");
        rt.block_on(server.verify());
    }

    /// The failed-delete mock: one list deliver, one 500 delete.
    async fn build_fail_mocks() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-2";</script>"#),
            )
            .expect(1)
            .mount(&server)
            .await;
        // ONE list deliver only: a FAILED action keeps the current list
        // and does NOT re-list.
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([
                    {"id": "j1", "name": "Nowcast", "schedule": "0 9 * * 1"}
                ])),
            )
            .expect(1)
            .mount(&server)
            .await;
        // The delete answers 500.
        wiremock::Mock::given(wiremock::matchers::method("DELETE"))
            .and(wiremock::matchers::path("/api/cron/jobs/j1"))
            .respond_with(
                wiremock::ResponseTemplate::new(500)
                    .set_body_json(serde_json::json!({"detail": "disk full"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[test]
    fn wire_failed_delete_keeps_rows_and_surfaces_the_error() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(build_fail_mocks());

        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("fail", "stored-fallback", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        wait_snapshot(&rx, |s| s.rows.len() == 1 && s.refresh_seq >= 1, 5_000);
        engine.request_delete("j1");
        engine.confirm_delete();
        // The failure surfaces with the mobile copy; the ROW SURVIVES.
        let snap = wait_snapshot(&rx, |s| !s.action_error.is_empty(), 5_000);
        assert_eq!(
            snap.action_error,
            "Failed to delete cron job: HTTP 500: disk full"
        );
        assert_eq!(snap.rows.len(), 1, "the failed delete kept the row");
        // A quiet window: no further re-list fired off the failure.
        assert_quiet(&rx, snap.refresh_seq, 250);
        rt.block_on(server.verify());
    }

    /// The stale-token mock: a marker-less root + a 401 list.
    async fn build_stale_mocks() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_string("<html>plain</html>"),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .respond_with(wiremock::ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[test]
    fn wire_stale_token_list_surfaces_the_connect_route() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(build_stale_mocks());
        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("stale", "stale-fx", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        let snap = wait_snapshot(&rx, |s| s.error_auth_stale, 5_000);
        assert_eq!(snap.error, AUTH_STALE_MESSAGE.to_owned());
        assert!(snap.rows.is_empty(), "an empty view keeps the error");
        rt.block_on(server.verify());
    }

    // Fixture mode answers everything in memory — an ACTIVATE is a no-op
    // and never consults the profile store.
    #[test]
    fn fixture_mode_activation_is_a_noop() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.activate("p-anything");
        engine.refresh();
        let snap = wait_snapshot(
            &rx,
            |s| s.rows.len() == 7 && s.refresh_seq >= 1 && s.error.is_empty(),
            5_000,
        );
        assert!(
            !snap.error.contains("No saved connection profile"),
            "fixture mode never consults the profile store: {:?}",
            snap.error
        );
    }
}
