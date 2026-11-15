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

use std::collections::BTreeMap;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::rest::{
    AuthMode, CreateCronJobRequest, CronBlueprint, CronBlueprintField, CronJob, DeliveryTarget,
    InstantiateBlueprintRequest, RestClient, RestError, ServerEndpoint, UpdateCronJobRequest,
};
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
        // #1750: minute steps reset each hour — only divisors of 60 describe
        // a uniform interval; anything else keeps the schedule as written.
        && (1..=59).contains(&step)
        && 60 % step == 0
    {
        return Ok(format!("Every {step} minutes"));
    }
    if minute_part == "0"
        && hour_part.starts_with("*/")
        && dom_part == "*"
        && month_part == "*"
        && dow_part == "*"
        && let Ok(step) = hour_part[2..].parse::<i64>()
        // #1750: hour steps reset at midnight — only divisors of 24 are uniform.
        && (1..=23).contains(&step)
        && 24 % step == 0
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
    /// Mobile `isRunInFlight`: the Stop action shows (a run is claimed/running).
    pub can_cancel: bool,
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
        can_cancel: job.is_run_in_flight(),
    }
}

// ── The editor core (E2.3) — mobile `CronJobEditorState` port ────────────────

/// The desktop cron editor state (mobile `ui/cron/CronJobsViewModel.kt`
/// `CronJobEditorState` field-for-field; the semantics bullets live in
/// protocol-notes §"Cron editor"). Qt-free + pure-mutation only — the
/// engine task holds `Option<Self>`; `None` = closed (mobile resets to
/// `CronJobEditorState()` on close).
#[derive(Debug, Clone, PartialEq)]
pub struct CronEditorState {
    pub is_open: bool,
    pub is_new: bool,
    pub job_id: Option<String>,
    /// The edit-open `GET api/cron/jobs/{id}` is in flight.
    pub is_loading: bool,
    pub is_saving: bool,
    // ── form fields ──
    pub name: String,
    pub schedule: String,
    pub prompt: String,
    pub deliver: String,
    /// Newline-joined skills text (mobile parses to one skill per line).
    pub skills: String,
    pub model: String,
    pub provider: String,
    pub base_url: String,
    pub script: String,
    pub workdir: String,
    /// IANA timezone name; blank = inherit (mobile `timezone`).
    pub timezone: String,
    /// Grace window in minutes as typed; blank = default, 0..=1440 else.
    pub grace_minutes: String,
    /// `"default" | "run" | "skip"` — mobile `catch_up` (null / true / false).
    pub catch_up: String,
    /// Mobile default `true` — carried for parity; NO editor UI and NO
    /// wire key ever (traced: the mobile form renders no toggle and the
    /// create/update bodies never carry it).
    pub enabled: bool,
    pub no_agent: bool,
    /// Run continuity: `context_from: ["self"]` (backend cron
    /// self-continuity; recurring jobs).
    pub run_continuity: bool,
    /// `"off" | "script" | "url"` — monitor_script/monitor_url mutually
    /// exclusive on the backend, incompatible with no_agent.
    pub monitor_mode: String,
    pub monitor_script: String,
    pub monitor_url: String,
    // ── blueprint start-from state (new jobs only) ──
    pub blueprints: Vec<CronBlueprint>,
    pub delivery_targets: Vec<DeliveryTarget>,
    pub selected_blueprint_key: Option<String>,
    /// Slot values keyed by field name (seeded from the blueprint
    /// defaults, edited one slot at a time).
    pub blueprint_values: BTreeMap<String, String>,
    /// The load/save failure copy (mobile editorState.toastMessage — the
    /// desktop footer label; cleared by the next field/blueprint change),
    pub error: String,
    /// The validation copy under the schedule field (mobile shows it as
    /// the editor toast; desktop: inline per-field, same copy).
    pub schedule_error: String,
}

impl Default for CronEditorState {
    fn default() -> Self {
        Self {
            is_open: false,
            is_new: false,
            job_id: None,
            is_loading: false,
            is_saving: false,
            name: String::new(),
            schedule: String::new(),
            prompt: String::new(),
            deliver: "local".to_owned(),
            skills: String::new(),
            model: String::new(),
            provider: String::new(),
            base_url: String::new(),
            script: String::new(),
            workdir: String::new(),
            timezone: String::new(),
            grace_minutes: String::new(),
            catch_up: "default".to_owned(),
            enabled: true,
            no_agent: false,
            run_continuity: false,
            monitor_mode: "off".to_owned(),
            monitor_script: String::new(),
            monitor_url: String::new(),
            blueprints: Vec::new(),
            delivery_targets: Vec::new(),
            selected_blueprint_key: None,
            blueprint_values: BTreeMap::new(),
            error: String::new(),
            schedule_error: String::new(),
        }
    }
}

impl CronEditorState {
    /// A fresh NEW-job editor state (mobile `openNewJobDialog`: all
    /// defaults, `isOpen = true, isNew = true`).
    pub fn new_blank() -> Self {
        Self {
            is_open: true,
            is_new: true,
            ..Self::default()
        }
    }

    /// Mobile `selectedBlueprint`.
    pub fn selected_blueprint(&self) -> Option<&CronBlueprint> {
        let key = self.selected_blueprint_key.as_deref()?;
        self.blueprints.iter().find(|b| b.key == key)
    }

    /// Mobile `deliveryOptions` (85-94, verbatim): origin, then the
    /// targets, then `local` appended ONLY when no target is `local`.
    pub fn delivery_options(&self) -> Vec<String> {
        let mut options = vec!["origin".to_owned()];
        options.extend(self.delivery_targets.iter().map(|t| t.id.clone()));
        if !self.delivery_targets.iter().any(|t| t.id == "local") {
            options.push("local".to_owned());
        }
        options
    }

    /// Mobile `DeliverField.displayNames` (909-910): each option's display
    /// name — the target's `name` (blank → its id); `origin` carries the
    /// FIXED `"origin"` mapping (it overrules any target of that id).
    pub fn delivery_names(&self) -> Vec<String> {
        self.delivery_options()
            .into_iter()
            .map(|id| {
                if id == "origin" {
                    return "origin".to_owned();
                }
                self.delivery_targets
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.name.as_deref())
                    .map(|name| {
                        if name.trim().is_empty() {
                            id.clone()
                        } else {
                            name.to_owned()
                        }
                    })
                    .unwrap_or_else(|| id.clone())
            })
            .collect()
    }

    /// Mobile `saveEditor`'s validation gate (459-463): no blueprint and a
    /// blank schedule → the schedule field's error; blueprint mode is
    /// EXEMPT. The only client-side validation there is.
    pub fn validate(&self) -> Option<&'static str> {
        if self.selected_blueprint_key.is_none() && self.schedule.trim().is_empty() {
            return Some("Schedule is required");
        }
        None
    }

    /// Mobile `validatedGrace` (530-544): blank = no value; otherwise a whole
    /// number in 0..=1440. The copy is the editor footer's, not the schedule's.
    pub fn validate_grace(&self) -> Option<&'static str> {
        parse_grace_minutes(&self.grace_minutes).err()
    }

    /// The parsed grace value for the wire (`None` = blank / unset). Only
    /// meaningful after [`CronEditorState::validate_grace`] passed.
    pub fn grace_value(&self) -> Option<i64> {
        parse_grace_minutes(&self.grace_minutes).ok().flatten()
    }
}

const GRACE_ERROR: &str = "Grace window must be a whole number between 0 and 1440 minutes";

/// Blank → `Ok(None)`; `0..=1440` → `Ok(Some(n))`; anything else the copy.
fn parse_grace_minutes(text: &str) -> Result<Option<i64>, &'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<i64>() {
        Ok(minutes) if (0..=1440).contains(&minutes) => Ok(Some(minutes)),
        _ => Err(GRACE_ERROR),
    }
}

/// Mobile `catch_up` ↔ editor choice: `true` → run, `false` → skip, `null` →
/// default.
fn catch_up_choice(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "run",
        Some(false) => "skip",
        None => "default",
    }
}

/// Mobile `catch_up` wire value: `"run"` → true, `"skip"` → false, else null.
fn catch_up_wire(choice: &str) -> Option<bool> {
    match choice {
        "run" => Some(true),
        "skip" => Some(false),
        _ => None,
    }
}

/// Mobile `updateEditorField` → `applyFieldChange` (609-642) + the VM
/// wrapper's `toastMessage = null` (451): the named string fields map 1:1,
/// the monitor pair keeps the exclusivity FIELD rule, unknown names are
/// no-ops. `run_continuity` parses the boolean from the string.
pub fn apply_editor_field(editor: &mut CronEditorState, name: &str, value: &str) {
    match name {
        "name" => editor.name = value.to_owned(),
        "schedule" => editor.schedule = value.to_owned(),
        "prompt" => editor.prompt = value.to_owned(),
        "deliver" => editor.deliver = value.to_owned(),
        "skills" => editor.skills = value.to_owned(),
        "model" => editor.model = value.to_owned(),
        "provider" => editor.provider = value.to_owned(),
        "base_url" => editor.base_url = value.to_owned(),
        "script" => editor.script = value.to_owned(),
        "workdir" => editor.workdir = value.to_owned(),
        "timezone" => editor.timezone = value.to_owned(),
        "grace_minutes" => editor.grace_minutes = value.to_owned(),
        "catch_up" => editor.catch_up = value.to_owned(),
        "run_continuity" => {
            editor.run_continuity = value == "true";
        }
        // Monitor fields are mutually exclusive: entering one clears the
        // other (637-639).
        "monitor_script" => {
            editor.monitor_script = value.to_owned();
            if !value.trim().is_empty() {
                editor.monitor_url.clear();
            }
        }
        "monitor_url" => {
            editor.monitor_url = value.to_owned();
            if !value.trim().is_empty() {
                editor.monitor_script.clear();
            }
        }
        _ => {}
    }
    editor.error.clear();
    editor.schedule_error.clear();
}

/// Mobile `setMonitorMode` (674-691): selecting a source clears the other
/// one; `off` clears both.
pub fn set_editor_monitor_mode(editor: &mut CronEditorState, mode: &str) {
    editor.monitor_mode = mode.to_owned();
    if mode != "script" {
        editor.monitor_script.clear();
    }
    if mode != "url" {
        editor.monitor_url.clear();
    }
}

/// Mobile `toggleNoAgent` (656-672): flipping no_agent ON clears the
/// monitor section (backend `monitor + no_agent` rejection — a stale value
/// must not 400 the save); flipping OFF leaves it.
pub fn toggle_editor_no_agent(editor: &mut CronEditorState) {
    let turning_on = !editor.no_agent;
    editor.no_agent = turning_on;
    if turning_on {
        editor.monitor_mode = "off".to_owned();
        editor.monitor_script.clear();
        editor.monitor_url.clear();
    }
}

/// Mobile `toggleRunContinuity` (644-654 + 449-451's toast clear).
pub fn toggle_editor_run_continuity(editor: &mut CronEditorState) {
    editor.run_continuity = !editor.run_continuity;
    editor.error.clear();
    editor.schedule_error.clear();
}

/// Mobile `selectBlueprint` (412-427): `null` returns to the blank job;
/// a key seeds every slot's `defaultText` (a JsonPrimitive's string
/// content — numbers/bools render their literals, non-primitives "").
pub fn select_editor_blueprint(editor: &mut CronEditorState, key: Option<String>) {
    let blueprint = key
        .as_ref()
        .and_then(|k| editor.blueprints.iter().find(|b| &b.key == k));
    let values = blueprint
        .and_then(|b| b.fields.as_ref())
        .map(|fields| {
            fields
                .iter()
                .map(|f| (f.name.clone(), blueprint_default_text(f)))
                .collect::<BTreeMap<String, String>>()
        })
        .unwrap_or_default();
    editor.selected_blueprint_key = key;
    editor.blueprint_values = values;
    editor.error.clear();
    editor.schedule_error.clear();
}

/// Mobile `updateBlueprintValue` (429-442).
pub fn set_editor_blueprint_value(editor: &mut CronEditorState, name: &str, value: &str) {
    editor
        .blueprint_values
        .insert(name.to_owned(), value.to_owned());
    editor.error.clear();
    editor.schedule_error.clear();
}

/// Mobile `CronBlueprintField.defaultText`: `(default as? JsonPrimitive)?
/// .content orEmpty` — a value that is a JSON primitive yields its string
/// representation (string content, number/bool literals); anything else
/// yields "".
fn blueprint_default_text(field: &CronBlueprintField) -> String {
    match field.default.as_ref() {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Mobile `parseLines` (603-608): skills text → trimmed non-empty lines.
pub fn parse_editor_lines(text: &str) -> Vec<String> {
    text.split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Mobile `extractScheduleString` (594-601): primitive → its content;
/// object → `["value"]` first, FALLBACK `job.scheduleText` (the editor
/// restores the RAW schedule the job carries — value key over the display
/// alias).
fn extract_schedule_string(job: &CronJob) -> String {
    match job.schedule.as_ref() {
        Some(serde_json::Value::String(content)) => content.clone(),
        Some(serde_json::Value::Object(map)) => map
            .get("value")
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| job.schedule_text()),
        _ => job.schedule_text(),
    }
}

/// The edit-open prefill (mobile `openEditJobDialog` success arm 357-387).
fn prefill_editor_from_job(editor: &mut CronEditorState, job: &CronJob) {
    editor.is_loading = false;
    editor.name = job.name.clone();
    editor.schedule = extract_schedule_string(job);
    editor.prompt = job.prompt.clone().unwrap_or_default();
    editor.deliver = job.deliver.clone().unwrap_or_else(|| "local".to_owned());
    editor.skills = job.skills.clone().unwrap_or_default().join("\n");
    editor.model = job.model.clone().unwrap_or_default();
    editor.provider = job.provider.clone().unwrap_or_default();
    editor.base_url = job.base_url.clone().unwrap_or_default();
    editor.script = job.script.clone().unwrap_or_default();
    editor.workdir = job.workdir.clone().unwrap_or_default();
    editor.timezone = job.timezone.clone().unwrap_or_default();
    editor.grace_minutes = job
        .grace_minutes
        .map(|minutes| minutes.to_string())
        .unwrap_or_default();
    editor.catch_up = catch_up_choice(job.catch_up).to_owned();
    editor.enabled = job.enabled.unwrap_or(true);
    editor.no_agent = job.no_agent.unwrap_or(false);
    editor.run_continuity = job
        .context_from
        .as_ref()
        .is_some_and(|sources| sources.iter().any(|s| s == "self"));
    // Mobile monitor-mode detection (378-382): script non-blank → "script",
    // else url non-blank → "url", else "off" (null/blank = unset).
    let script_blank = job
        .monitor_script
        .as_ref()
        .is_some_and(|s| s.trim().is_empty())
        || job.monitor_script.is_none();
    let url_blank = job
        .monitor_url
        .as_ref()
        .is_some_and(|s| s.trim().is_empty())
        || job.monitor_url.is_none();
    editor.monitor_mode = if !script_blank {
        "script"
    } else if !url_blank {
        "url"
    } else {
        "off"
    }
    .to_owned();
    editor.monitor_script = job.monitor_script.clone().unwrap_or_default();
    editor.monitor_url = job.monitor_url.clone().unwrap_or_default();
}

/// Mobile `hasChanges` (391-396) — the discard-confirm gate. Note the
/// mobile quirk the port keeps: any pre-filled EDIT (a non-empty name is
/// enough) is always "dirty".
fn editor_is_dirty(editor: &CronEditorState) -> bool {
    !editor.name.is_empty()
        || !editor.schedule.is_empty()
        || !editor.prompt.is_empty()
        || !editor.skills.is_empty()
        || !editor.monitor_script.is_empty()
        || !editor.monitor_url.is_empty()
        || editor.monitor_mode != "off"
}

/// Mobile `saveEditor`'s PUT updates map (481-499, exact key set — see
/// protocol-notes): `name` only when non-empty; `schedule/prompt/deliver`
/// ALWAYS; `skills` ALWAYS the parsed array; blank model/provider/
/// base_url/script/workdir/monitor pair → explicit NULL (clears);
/// `context_from` `["self"]` on / null off. Values stay untrimmed except
/// where traced.
fn editor_updates_map(editor: &CronEditorState) -> serde_json::Map<String, serde_json::Value> {
    use serde_json::Value;
    let blank_null = |text: &str| {
        if text.trim().is_empty() {
            Value::Null
        } else {
            serde_json::json!(text)
        }
    };
    let mut updates = serde_json::Map::new();
    if !editor.name.is_empty() {
        updates.insert("name".into(), serde_json::json!(editor.name));
    }
    updates.insert("schedule".into(), serde_json::json!(editor.schedule));
    updates.insert("prompt".into(), serde_json::json!(editor.prompt));
    updates.insert("deliver".into(), serde_json::json!(editor.deliver));
    updates.insert(
        "skills".into(),
        serde_json::json!(parse_editor_lines(&editor.skills)),
    );
    updates.insert("model".into(), blank_null(&editor.model));
    updates.insert("provider".into(), blank_null(&editor.provider));
    updates.insert("base_url".into(), blank_null(&editor.base_url));
    updates.insert("script".into(), blank_null(&editor.script));
    updates.insert("workdir".into(), blank_null(&editor.workdir));
    updates.insert("timezone".into(), blank_null(&editor.timezone));
    updates.insert(
        "grace_minutes".into(),
        editor
            .grace_value()
            .map_or(Value::Null, |minutes| serde_json::json!(minutes)),
    );
    updates.insert(
        "catch_up".into(),
        catch_up_wire(&editor.catch_up).map_or(Value::Null, |on| serde_json::json!(on)),
    );
    updates.insert("no_agent".into(), serde_json::json!(editor.no_agent));
    updates.insert(
        "context_from".into(),
        if editor.run_continuity {
            serde_json::json!(["self"])
        } else {
            Value::Null
        },
    );
    updates.insert("monitor_script".into(), blank_null(&editor.monitor_script));
    updates.insert("monitor_url".into(), blank_null(&editor.monitor_url));
    updates
}

/// Mobile `editorMonitorUpdates` (693-702): the follow-up create PUT's
/// monitor fields — the non-blank sources, TRIMMED.
fn editor_monitor_updates(editor: &CronEditorState) -> serde_json::Map<String, serde_json::Value> {
    let mut updates = serde_json::Map::new();
    if !editor.monitor_script.trim().is_empty() {
        updates.insert(
            "monitor_script".into(),
            serde_json::json!(editor.monitor_script.trim()),
        );
    }
    if !editor.monitor_url.trim().is_empty() {
        updates.insert(
            "monitor_url".into(),
            serde_json::json!(editor.monitor_url.trim()),
        );
    }
    updates
}

/// The mobile create body (542-563 + `encodeDefaults = false`): the
/// request struct's member DEFAULTS are omitted from the wire — name/
/// prompt when empty, deliver when `"local"`, skills ALWAYS (an empty
/// array is non-default), monitor pair when non-blank (untrimmed — the
/// follow-up PUT carries the trimmed set), context_from only when on.
fn editor_create_request(editor: &CronEditorState) -> CreateCronJobRequest {
    let trimmed_some = |text: &str| (!text.trim().is_empty()).then(|| text.to_owned());
    CreateCronJobRequest {
        name: (!editor.name.is_empty()).then(|| editor.name.clone()),
        schedule: editor.schedule.clone(),
        prompt: (!editor.prompt.is_empty()).then(|| editor.prompt.clone()),
        deliver: (editor.deliver != "local").then(|| editor.deliver.clone()),
        skills: Some(parse_editor_lines(&editor.skills)),
        model: trimmed_some(&editor.model),
        provider: trimmed_some(&editor.provider),
        base_url: trimmed_some(&editor.base_url),
        script: trimmed_some(&editor.script),
        context_from: editor.run_continuity.then(|| vec!["self".to_owned()]),
        enabled_toolsets: None,
        workdir: trimmed_some(&editor.workdir),
        no_agent: editor.no_agent.then_some(true),
        repeat: None,
        timezone: trimmed_some(&editor.timezone),
        grace_minutes: editor.grace_value(),
        catch_up: catch_up_wire(&editor.catch_up),
        monitor_script: trimmed_some(&editor.monitor_script),
        monitor_url: trimmed_some(&editor.monitor_url),
    }
}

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
    /// Mobile `stopCronJob`: cancel the job's in-flight run (no-op report
    /// when nothing is running).
    Cancel {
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
    // ── the editor (E2.3) ──
    /// Mobile `openNewJobDialog` — a fresh blank editor + blueprints +
    /// delivery targets loads.
    OpenEditorNew,
    /// Mobile `openEditJobDialog` — open on a job and prefill from
    /// `GET api/cron/jobs/{id}`.
    OpenEditorEdit {
        id: String,
    },
    /// Mobile `closeEditor` — reset to the default (closed) state.
    CloseEditor,
    /// Mobile `selectBlueprint` (None back to the blank job).
    SelectBlueprint {
        key: Option<String>,
    },
    /// Mobile `updateBlueprintValue`.
    SetBlueprintValue {
        name: String,
        value: String,
    },
    /// Mobile `updateEditorField` (+ `applyFieldChange`'s monitor rules).
    SetEditorField {
        name: String,
        value: String,
    },
    /// Mobile `setMonitorMode`.
    SetMonitorMode {
        mode: String,
    },
    /// Mobile `toggleNoAgent` (monitor section clears when turning on).
    ToggleNoAgent,
    /// Mobile `toggleRunContinuity`.
    ToggleRunContinuity,
    /// Validate + dispatch the save (instantiate / create(+monitor PUT) /
    /// PUT updates), then close + re-list on success; failure keeps the
    /// editor open with the copy and never re-lists.
    SaveEditor,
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

/// The editor's QML view data (the pump's mirror of `CronEditorState` —
/// parallel slot arrays for the blueprint form; None-state maps to all
/// defaults in the bridge).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditorSnapshot {
    pub is_open: bool,
    pub is_new: bool,
    pub job_id: String,
    pub loading: bool,
    pub saving: bool,
    /// Mobile `hasChanges` — the discard-confirm gate.
    pub dirty: bool,
    pub name: String,
    pub schedule: String,
    pub prompt: String,
    pub deliver: String,
    pub skills: String,
    pub model: String,
    pub provider: String,
    pub base_url: String,
    pub script: String,
    pub workdir: String,
    pub timezone: String,
    pub grace_minutes: String,
    pub catch_up: String,
    pub enabled: bool,
    pub no_agent: bool,
    pub run_continuity: bool,
    pub monitor_mode: String,
    pub monitor_script: String,
    pub monitor_url: String,
    pub schedule_error: String,
    pub error: String,
    pub blueprint_keys: Vec<String>,
    pub blueprint_titles: Vec<String>,
    pub blueprint_description: String,
    pub selected_blueprint_key: String,
    // The SELECTED blueprint's slot fields (blank-mode: all empty).
    pub slot_names: Vec<String>,
    pub slot_labels: Vec<String>,
    pub slot_types: Vec<String>,
    /// The slot's options joined with `\n` ("" when none); the QML
    /// ComboBox splits.
    pub slot_options: Vec<String>,
    pub slot_helps: Vec<String>,
    pub slot_values: Vec<String>,
    pub delivery_options: Vec<String>,
    pub delivery_names: Vec<String>,
}

/// Build the editor's QML view (pump-side). The slot arrays come from the
/// SELECTED blueprint's fields (blank-mode editor: all six empty); values
/// read the blueprint_values map.
fn editor_snapshot(editor: &CronEditorState) -> EditorSnapshot {
    let slot_fields = editor
        .selected_blueprint()
        .and_then(|b| b.fields.as_ref())
        .map(|fields| {
            (
                fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
                fields
                    .iter()
                    .map(|f| f.label.clone().unwrap_or_default())
                    .collect::<Vec<_>>(),
                fields
                    .iter()
                    .map(|f| f.field_type.clone().unwrap_or_else(|| "text".to_owned()))
                    .collect::<Vec<_>>(),
                fields
                    .iter()
                    .map(|f| f.options.clone().unwrap_or_default().join("\n"))
                    .collect::<Vec<_>>(),
                fields
                    .iter()
                    .map(|f| f.help.clone().unwrap_or_default())
                    .collect::<Vec<_>>(),
            )
        })
        .unwrap_or_default();
    let (slot_names, slot_labels, slot_types, slot_options, slot_helps) = slot_fields;
    let slot_values = slot_names
        .iter()
        .map(|name| {
            editor
                .blueprint_values
                .get(name)
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    EditorSnapshot {
        is_open: editor.is_open,
        is_new: editor.is_new,
        job_id: editor.job_id.clone().unwrap_or_default(),
        loading: editor.is_loading,
        saving: editor.is_saving,
        dirty: editor_is_dirty(editor),
        name: editor.name.clone(),
        schedule: editor.schedule.clone(),
        prompt: editor.prompt.clone(),
        deliver: editor.deliver.clone(),
        skills: editor.skills.clone(),
        model: editor.model.clone(),
        provider: editor.provider.clone(),
        base_url: editor.base_url.clone(),
        script: editor.script.clone(),
        workdir: editor.workdir.clone(),
        timezone: editor.timezone.clone(),
        grace_minutes: editor.grace_minutes.clone(),
        catch_up: editor.catch_up.clone(),
        enabled: editor.enabled,
        no_agent: editor.no_agent,
        run_continuity: editor.run_continuity,
        monitor_mode: editor.monitor_mode.clone(),
        monitor_script: editor.monitor_script.clone(),
        monitor_url: editor.monitor_url.clone(),
        schedule_error: editor.schedule_error.clone(),
        error: editor.error.clone(),
        blueprint_keys: editor.blueprints.iter().map(|b| b.key.clone()).collect(),
        blueprint_titles: editor
            .blueprints
            .iter()
            .map(|b| b.title.clone().unwrap_or_default())
            .collect(),
        blueprint_description: editor
            .selected_blueprint()
            .and_then(|b| b.description.clone())
            .unwrap_or_default(),
        selected_blueprint_key: editor.selected_blueprint_key.clone().unwrap_or_default(),
        slot_names,
        slot_labels,
        slot_types,
        slot_options,
        slot_helps,
        slot_values,
        delivery_options: editor.delivery_options(),
        delivery_names: editor.delivery_names(),
    }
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
    /// The last successful action's notice (mobile stop toasts: "Stop
    /// requested…" / "No run… in flight"); cleared by the next action.
    pub action_notice: String,
    /// The armed delete target ("" = none).
    pub delete_target_id: String,
    pub delete_target_name: String,
    /// Completed list deliveries (re-lists after actions included).
    pub refresh_seq: u64,
    /// The editor state, snapshot as QML data (None = closed; every
    /// field resets in the pump). E2.3.
    pub editor: Option<EditorSnapshot>,
    /// --cronsmoke only: the JSON body of the LAST save-shaped REST call
    /// (create POST / updates PUT / instantiate POST) — the smoke's
    /// exact-body assert. Empty in real mode (the wire tests prove the
    /// real bodies via wiremock captured bodies).
    pub save_wire: String,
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

    /// Mobile `stopCronJob` — cancel the in-flight run of a job.
    pub fn cancel(&self, id: &str) {
        let _ = self
            .ops
            .send(Inbox::Op(CronOp::Cancel { id: id.to_owned() }));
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

    // ── the editor ops (E2.3) ──

    pub fn open_editor_new(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::OpenEditorNew));
    }

    pub fn open_editor_edit(&self, id: &str) {
        let _ = self
            .ops
            .send(Inbox::Op(CronOp::OpenEditorEdit { id: id.to_owned() }));
    }

    pub fn close_editor(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::CloseEditor));
    }

    pub fn select_blueprint(&self, key: Option<String>) {
        let _ = self.ops.send(Inbox::Op(CronOp::SelectBlueprint { key }));
    }

    pub fn set_blueprint_value(&self, name: &str, value: &str) {
        let _ = self.ops.send(Inbox::Op(CronOp::SetBlueprintValue {
            name: name.to_owned(),
            value: value.to_owned(),
        }));
    }

    pub fn set_editor_field(&self, name: &str, value: &str) {
        let _ = self.ops.send(Inbox::Op(CronOp::SetEditorField {
            name: name.to_owned(),
            value: value.to_owned(),
        }));
    }

    pub fn set_monitor_mode(&self, mode: &str) {
        let _ = self.ops.send(Inbox::Op(CronOp::SetMonitorMode {
            mode: mode.to_owned(),
        }));
    }

    pub fn toggle_no_agent(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::ToggleNoAgent));
    }

    pub fn toggle_run_continuity(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::ToggleRunContinuity));
    }

    pub fn save_editor(&self) {
        let _ = self.ops.send(Inbox::Op(CronOp::SaveEditor));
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
        action_notice: String::new(),
        refresh_seq: 0,
        dirty: true,
        editor: None,
        fixture_save_wire: None,
        fixture_created: 0,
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
    action_notice: String,
    refresh_seq: u64,
    dirty: bool,
    // ── the editor (E2.3; None = closed) ──
    editor: Option<CronEditorState>,
    /// The fixture's save-wire log (fixture mode only; real bodies go
    /// through the wiremock captures).
    fixture_save_wire: Option<serde_json::Value>,
    /// The canned create/instantiate id counter.
    fixture_created: u64,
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
            action_notice: self.action_notice.clone(),
            delete_target_id: self.delete_target.clone().unwrap_or_default(),
            delete_target_name: self
                .rows
                .iter()
                .find(|j| Some(j.id.as_str()) == self.delete_target.as_deref())
                .map(|j| display_name(&j.name))
                .unwrap_or_default(),
            refresh_seq: self.refresh_seq,
            editor: self.editor.as_ref().map(editor_snapshot),
            save_wire: self
                .fixture_save_wire
                .as_ref()
                .map(|body| body.to_string())
                .unwrap_or_default(),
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
            CronOp::Cancel { id } => self.op_cancel(id).await,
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
            CronOp::OpenEditorNew => self.op_open_editor(None).await,
            CronOp::OpenEditorEdit { id } => self.op_open_editor(Some(id)).await,
            CronOp::CloseEditor => {
                // Mobile closeEditor: reset to the default (closed) state,
                // whatever was loading/saving.
                self.editor = None;
                self.mark_dirty();
            }
            CronOp::SelectBlueprint { key } => {
                if let Some(editor) = self.editor.as_mut() {
                    select_editor_blueprint(editor, key);
                    self.mark_dirty();
                }
            }
            CronOp::SetBlueprintValue { name, value } => {
                if let Some(editor) = self.editor.as_mut() {
                    set_editor_blueprint_value(editor, &name, &value);
                    self.mark_dirty();
                }
            }
            CronOp::SetEditorField { name, value } => {
                if let Some(editor) = self.editor.as_mut() {
                    apply_editor_field(editor, &name, &value);
                    self.mark_dirty();
                }
            }
            CronOp::SetMonitorMode { mode } => {
                if let Some(editor) = self.editor.as_mut() {
                    set_editor_monitor_mode(editor, &mode);
                    self.mark_dirty();
                }
            }
            CronOp::ToggleNoAgent => {
                if let Some(editor) = self.editor.as_mut() {
                    toggle_editor_no_agent(editor);
                    self.mark_dirty();
                }
            }
            CronOp::ToggleRunContinuity => {
                if let Some(editor) = self.editor.as_mut() {
                    toggle_editor_run_continuity(editor);
                    self.mark_dirty();
                }
            }
            CronOp::SaveEditor => self.op_save().await,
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
        self.action_notice = String::new();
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

    /// Mobile `stopCronJob` (the success/failure arms, `CronJobsViewModel`):
    /// `cancelled` → "Stop requested"; otherwise the server's `detail` (or the
    /// "nothing to stop" copy). Both successes re-list. A failure keeps the
    /// rows and surfaces "Failed to stop job: …".
    async fn op_cancel(&mut self, id: String) {
        self.action_notice = String::new();
        if self.fixture {
            self.fixture_cancel(&id);
            return;
        }
        let result = match self.rest.as_ref() {
            Some(rest) => rest.cancel_cron_job(&id).await,
            None => {
                self.action_error = "Failed to stop job: not connected".to_owned();
                self.mark_dirty();
                return;
            }
        };
        match result {
            Ok(outcome) => {
                self.action_error = String::new();
                self.action_notice = if outcome.cancelled {
                    "Stop requested for running job".to_owned()
                } else {
                    outcome
                        .detail
                        .filter(|d| !d.trim().is_empty())
                        .unwrap_or_else(|| "No run of this job is in flight".to_owned())
                };
                self.op_refresh().await;
            }
            Err(RestError::AuthExpired { .. }) => {
                self.action_error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
                self.mark_dirty();
            }
            Err(err) => {
                self.action_error = format!("Failed to stop job: {err}");
                self.mark_dirty();
            }
        }
    }

    // ── the editor ops (E2.3) ────────────────────────────────────────────

    /// Mobile `openNewJobDialog` / `openEditJobDialog` (281-293 / 337-406).
    /// The open is synchronous-with-its-fetches (the serial inbox resolves
    /// before the next op runs): open → delivery targets (silent failure) →
    /// blueprints on NEW (failure = editor copy) or the job fetch + prefill
    /// on EDIT (failure = editor copy, editor STAYS open).
    async fn op_open_editor(&mut self, id: Option<String>) {
        if self.fixture {
            self.fixture_open_editor(id);
            return;
        }
        let mut editor = CronEditorState::new_blank();
        if let Some(id) = id {
            editor.is_new = false;
            editor.job_id = Some(id);
            editor.is_loading = true;
        }
        self.editor = Some(editor);
        self.mark_dirty();
        if self.rest.is_none() {
            // No transport: mirror the list arm's copy on the EDITOR
            // surface (open stays, the form stays blank — the save
            // validation owns it; the list keeps its own error surface).
            if let Some(editor) = self.editor.as_mut() {
                editor.is_loading = false;
                editor.error = "Connect to a dashboard first (Connect screen).".to_owned();
            }
            self.mark_dirty();
            return;
        }
        // loadDeliveryTargets — silently failing (mobile 322-335): the
        // picker falls back to origin/local. (Every rest borrow ends at
        // its statement — the editor writes then mutate freely.)
        let targets = self
            .rest
            .as_ref()
            .expect("rest checked")
            .get_cron_delivery_targets()
            .await;
        if let (Ok(response), Some(editor)) = (targets, self.editor.as_mut()) {
            editor.delivery_targets = response.targets.unwrap_or_default();
        }
        // The new-job arm loads blueprints (291); the edit arm fetches the
        // job and prefills (349-404). A failure keeps the editor open with
        // the copy (mobile 309-317 / 390-403).
        let job_id = self.editor.as_ref().and_then(|e| e.job_id.clone());
        match job_id {
            None => {
                let blueprints = self
                    .rest
                    .as_ref()
                    .expect("rest checked")
                    .get_cron_blueprints()
                    .await;
                if let Some(editor) = self.editor.as_mut() {
                    match blueprints {
                        Ok(response) => {
                            editor.blueprints = response.blueprints.unwrap_or_default();
                        }
                        Err(err) => {
                            editor.error = format!("Failed to load blueprints: {err}");
                        }
                    }
                }
            }
            Some(job_id) => {
                let job = self
                    .rest
                    .as_ref()
                    .expect("rest checked")
                    .get_cron_job(&job_id)
                    .await;
                if let Some(editor) = self.editor.as_mut() {
                    match job {
                        Ok(job) => prefill_editor_from_job(editor, &job),
                        Err(err) => {
                            editor.is_loading = false;
                            editor.error = format!("Failed to load job: {err}");
                        }
                    }
                }
            }
        }
        if let Some(editor) = self.editor.as_mut() {
            editor.is_loading = false;
        }
        self.mark_dirty();
    }

    /// Mobile `saveEditor` (458-526): validate → mark saving → dispatch —
    /// blueprint-instantiate / create(+ monitor follow-up PUT + rollback) /
    /// PUT updates — then close + re-list on success; a failure keeps the
    /// editor open (isSaving false + the copy) and never re-lists.
    async fn op_save(&mut self) {
        let Some(mut work) = self.editor.clone() else {
            return;
        };
        if !work.is_open {
            return;
        }
        // The validation gate (459-463) — nothing leaves the process on a
        // blank schedule without a blueprint.
        if let Some(message) = work.validate() {
            work.schedule_error = message.to_owned();
            self.editor = Some(work);
            self.mark_dirty();
            return;
        }
        // Mobile validatedGrace: a bad grace window blocks the save (footer copy).
        if let Some(message) = work.validate_grace() {
            work.error = message.to_owned();
            self.editor = Some(work);
            self.mark_dirty();
            return;
        }
        work.is_saving = true;
        work.error.clear();
        self.editor = Some(work.clone());
        self.mark_dirty();
        // Mid-save flush: the Save affordance greys out before the flight
        // (the pump collapses the rest — the locked bridge pattern).
        self.flush();

        if self.fixture {
            self.fixture_save(work);
            return;
        }

        if self.rest.is_none() {
            self.save_failed(work, "not connected".to_owned());
            return;
        }
        if work.is_new && work.selected_blueprint_key.is_some() {
            // Mobile saveEditor's blueprint arm (469-477): instantiate the
            // blueprint with the FULL slot map.
            let request = InstantiateBlueprintRequest {
                blueprint: work.selected_blueprint_key.clone().expect("checked"),
                values: work
                    .blueprint_values
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
            };
            let result = self
                .rest
                .as_ref()
                .expect("rest checked")
                .instantiate_cron_blueprint(request)
                .await;
            self.save_finished(work, result).await;
            return;
        }
        if work.is_new {
            // The create-with-monitor sequence (createNewJobWithMonitor
            // 532-581): POST (monitor fields dropped server-side) → the
            // non-blank monitor fields ride a follow-up PUT of the created
            // id; a failed PUT DELETES the just-created job (rollback).
            let request = editor_create_request(&work);
            let created = self
                .rest
                .as_ref()
                .expect("rest checked")
                .create_cron_job(request)
                .await;
            let created_job = match created {
                Ok(job) => job,
                Err(err) => {
                    self.save_failed(work, err.to_string());
                    return;
                }
            };
            let monitor_updates = editor_monitor_updates(&work);
            if monitor_updates.is_empty() {
                self.editor_saved(work).await;
                return;
            }
            let apply = self
                .rest
                .as_ref()
                .expect("rest checked")
                .update_cron_job(
                    &created_job.id,
                    UpdateCronJobRequest {
                        updates: monitor_updates,
                    },
                )
                .await;
            match apply {
                Ok(_) => self.editor_saved(work).await,
                Err(err) => {
                    // Roll back — a half-configured job is worse than none.
                    if let Some(rest) = self.rest.as_ref() {
                        let _ = rest.delete_cron_job(&created_job.id).await;
                    }
                    self.save_failed(work, err.to_string());
                }
            }
            return;
        }
        // The edit arm (478-505): PUT the exact updates map.
        let Some(job_id) = work.job_id.clone() else {
            self.save_failed(work, "no job open".to_owned());
            return;
        };
        let request = UpdateCronJobRequest {
            updates: editor_updates_map(&work),
        };
        let result = self
            .rest
            .as_ref()
            .expect("rest checked")
            .update_cron_job(&job_id, request)
            .await;
        self.save_finished(work, result).await;
    }

    /// A save-shaped Result<CronJob, RestError> resolves into
    /// close+re-list or the editor failure state (mobile 507-524).
    async fn save_finished(&mut self, work: CronEditorState, result: Result<CronJob, RestError>) {
        match result {
            Ok(_) => self.editor_saved(work).await,
            Err(err) => self.save_failed(work, err.to_string()),
        }
    }

    /// The success leg (507-511): close the editor, then one fresh
    /// re-list (the E2.2 op — no parallel writer). Same shape as a
    /// completed quick action.
    async fn editor_saved(&mut self, _work: CronEditorState) {
        self.editor = None;
        self.mark_dirty();
        self.op_refresh().await;
    }

    /// The failure leg (513-523): editor stays open, isSaving false,
    /// failure copy, the row list untouched (no re-list ever).
    fn save_failed(&mut self, mut editor: CronEditorState, message: String) {
        editor.is_saving = false;
        editor.error = format!("Failed to save: {message}");
        self.editor = Some(editor);
        self.mark_dirty();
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
        self.editor = None;
        self.fixture_save_wire = None;
        self.fixture_created = 0;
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

    /// Canned cancel: a job whose id carries `running` has a run in flight
    /// (the fixture's list flags it); the rest answer "nothing to stop".
    fn fixture_cancel(&mut self, id: &str) {
        if id.starts_with("fx-fail") {
            self.action_error = "Failed to stop job: canned failure".to_owned();
            self.mark_dirty();
            return;
        }
        let running = self.rows.iter().any(|j| j.id == id && j.is_run_in_flight());
        self.action_error = String::new();
        self.action_notice = if running {
            "Stop requested for running job".to_owned()
        } else {
            "No run of this job is in flight".to_owned()
        };
        self.fixture_relist();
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

    // ── the fixture editor (E2.3 — canned, in-memory; the smoke asserts
    // the exact SAVE bodies through the save_wire log) ──

    /// The fixture open: canned blueprints/targets on NEW (the mobile
    /// ViewModel test's data), a canned prefilled edit, canned failures
    /// per the fx-fail id convention.
    fn fixture_open_editor(&mut self, id: Option<String>) {
        let mut editor = CronEditorState::new_blank();
        match id {
            None => {
                editor.blueprints = fixture_blueprints();
                editor.delivery_targets = fixture_delivery_targets();
            }
            Some(job_id) => {
                editor.is_new = false;
                editor.job_id = Some(job_id.clone());
                editor.delivery_targets = fixture_delivery_targets();
                if let Some(job) = self.rows.iter().find(|j| j.id == job_id) {
                    prefill_editor_from_job(&mut editor, job);
                } else {
                    // Any other id (fx-fail included) = the canned GET
                    // failure: the editor stays open, form blank.
                    editor.error = "Failed to load job: canned failure".to_owned();
                }
            }
        }
        self.editor = Some(editor);
        self.mark_dirty();
    }

    /// The fixture save: record the exact would-be body in the save-wire
    /// log, then apply the canned outcome (create/instantiate APPEND rows,
    /// a PUT updates the canned row, failures keep everything).
    fn fixture_save(&mut self, work: CronEditorState) {
        if work.is_new && work.selected_blueprint_key.is_some() {
            let key = work.selected_blueprint_key.clone().expect("checked");
            let body = serde_json::json!({
                "blueprint": key.clone(),
                "values": serde_json::Value::Object(
                    work.blueprint_values
                        .iter()
                        .map(|(k, v)| (k.clone(), serde_json::json!(v.clone())))
                        .collect(),
                ),
            });
            self.fixture_save_wire = Some(body);
            let title = work
                .selected_blueprint()
                .and_then(|b| b.title.clone())
                .unwrap_or_else(|| key.clone());
            let created = fixture_created_job(
                serde_json::json!({
                    "id": "fx-brief",
                    "name": title,
                    "schedule": "0 8 * * *",
                    "state": "scheduled"
                }),
                self.fixture_created,
            );
            self.fixture_created += 1;
            self.rows.push(created);
            self.editor = None;
            self.mark_dirty();
            self.fixture_relist();
            return;
        }
        if work.is_new {
            // The canned monitor PUT is a silent success (the smoke asserts
            // the POST body; the wire tests pin the real follow-up PUT).
            let request = editor_create_request(&work);
            let body = serde_json::to_value(&request).expect("canned create body");
            self.fixture_save_wire = Some(body);
            let created = fixture_created_job(
                serde_json::json!({
                    "id": "fx-created",
                    "name": work.name.clone(),
                    "schedule": work.schedule.clone(),
                    "state": "scheduled"
                }),
                self.fixture_created,
            );
            self.fixture_created += 1;
            self.rows.push(created);
            self.editor = None;
            self.mark_dirty();
            self.fixture_relist();
            return;
        }
        // The edit arm: record the exact updates map, then the canned PUT
        // outcome — fx-fail ids fail (editor stays open, no list change),
        // everything else applies + re-lists.
        let id = work.job_id.clone().unwrap_or_default();
        let updates = editor_updates_map(&work);
        self.fixture_save_wire =
            Some(serde_json::json!({"updates": serde_json::Value::Object(updates.clone())}));
        let mut editor = work;
        editor.is_saving = false;
        if id.starts_with("fx-fail") {
            editor.error = "Failed to save: canned failure".to_owned();
            self.editor = Some(editor);
            self.mark_dirty();
            return;
        }
        if let Some(job) = self.rows.iter_mut().find(|j| j.id == id) {
            fixture_apply_updates(job, &updates);
        }
        self.editor = None;
        self.mark_dirty();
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
            "repeat": {"times": 100, "completed": 3},
            "context_from": ["self"],
            "monitor_script": "check.sh"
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

/// The canned CREATION body→row (create / instantiate append): a scheduled
/// job whose display chain is the saved values.
fn fixture_created_job(value: serde_json::Value, seq: u64) -> CronJob {
    let mut value = value;
    // A deterministic unique-id suffix (the smoke's per-run counter).
    if let Some(obj) = value.as_object_mut()
        && let Some(id) = obj
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
    {
        obj.insert("id".into(), serde_json::json!(format!("{id}-{seq}")));
    }
    serde_json::from_value(value).expect("canned created CronJob")
}

/// The canned blueprint catalog (mobile `CronJobsViewModelTest`'s
/// `morningBrief` — one time slot + one delivery enum slot).
fn fixture_blueprints() -> Vec<CronBlueprint> {
    [serde_json::json!({
        "key": "morning-brief",
        "title": "Morning briefing",
        "description": "A short daily briefing.",
        "category": "digest",
        "tags": ["daily"],
        "schedule": "0 8 * * *",
        "schedule_human": "Every day at 08:00",
        "command": "brief",
        "app_url": "",
        "fields": [
            {
                "name": "time",
                "type": "time",
                "label": "What time?",
                "default": "08:00",
                "help": "24h local time, e.g. 08:00",
                "strict": true
            },
            {
                "name": "deliver",
                "type": "enum",
                "label": "Where to deliver?",
                "default": "origin",
                "options": ["origin", "local", "telegram"],
                "strict": false
            }
        ]
    })]
    .into_iter()
    .map(|value| serde_json::from_value(value).expect("canned blueprint"))
    .collect()
}

/// The canned delivery targets (mobile test data) → options
/// `origin, local, telegram`.
fn fixture_delivery_targets() -> Vec<DeliveryTarget> {
    [
        serde_json::json!({
            "id": "local",
            "name": "Local (save only)",
            "home_target_set": true
        }),
        serde_json::json!({
            "id": "telegram",
            "name": "Telegram",
            "home_target_set": true
        }),
    ]
    .into_iter()
    .map(|value| serde_json::from_value(value).expect("canned target"))
    .collect()
}

/// The canned PUT apply (fixture edit-save success): the known editor keys
/// land on the row; unknown keys skip (the backend map is open); explicit
/// nulls CLEAR (mobile semantics for the model/provider/... / monitor
/// sets), context_from nulls clear the continuity.
fn fixture_apply_updates(job: &mut CronJob, updates: &serde_json::Map<String, serde_json::Value>) {
    let text = |value: Option<&serde_json::Value>| {
        value
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
    };
    for (key, value) in updates {
        match key.as_str() {
            "name" => {
                if let Some(name) = value.as_str() {
                    job.name = name.to_owned();
                }
            }
            "schedule" => {
                if let Some(schedule) = value.as_str() {
                    job.schedule = Some(serde_json::json!(schedule));
                }
            }
            "prompt" => job.prompt = text(Some(value)),
            "deliver" => job.deliver = text(Some(value)),
            "skills" => {
                job.skills = value.as_array().map(|lines| {
                    lines
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                });
            }
            "model" => job.model = text(Some(value)),
            "provider" => job.provider = text(Some(value)),
            "base_url" => job.base_url = text(Some(value)),
            "script" => job.script = text(Some(value)),
            "workdir" => job.workdir = text(Some(value)),
            "timezone" => job.timezone = text(Some(value)),
            "grace_minutes" => job.grace_minutes = value.as_i64(),
            "catch_up" => job.catch_up = value.as_bool(),
            "no_agent" => job.no_agent = value.as_bool(),
            "context_from" => {
                job.context_from = value.as_array().map(|list| {
                    list.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                });
            }
            "monitor_script" => job.monitor_script = text(Some(value)),
            "monitor_url" => job.monitor_url = text(Some(value)),
            // Unknown keys skip (open map — server-tolerant parity).
            _ => {}
        }
    }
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

    /// #1750 / mobile 219294e9: step intervals only read as "Every N" when
    /// the step divides the period (60 minutes, 24 hours). Others keep the
    /// schedule as written instead of a misleading "Every N" label.
    #[test]
    fn formatter_step_intervals_only_when_uniform() {
        assert_eq!(cron_to_human_readable("*/20 * * * *"), "Every 20 minutes");
        assert_eq!(cron_to_human_readable("0 */6 * * *"), "Every 6 hours");
        assert_ne!(cron_to_human_readable("*/7 * * * *"), "Every 7 minutes");
        assert_ne!(cron_to_human_readable("0 */7 * * *"), "Every 7 hours");
        assert_ne!(cron_to_human_readable("*/59 * * * *"), "Every 59 minutes");
        assert_ne!(cron_to_human_readable("0 */5 * * *"), "Every 5 hours");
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

    /// Mobile `stopCronJob` over the wire: POST `cancel` on the exact path,
    /// the server's `detail` surfaces as the notice, and the list re-reads.
    #[test]
    fn wire_cancel_posts_to_the_cancel_path_and_surfaces_the_detail() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server =
            rt.block_on(async {
                let server = wiremock::MockServer::start().await;
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                    .and(wiremock::matchers::path("/"))
                    .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                        r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-1";</script>"#,
                    ))
                    .expect(1)
                    .mount(&server)
                    .await;
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                .and(wiremock::matchers::path("/api/cron/jobs"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([
                    {"id": "j1", "name": "Nowcast", "schedule": "0 9 * * 1", "state": "scheduled"}
                ])))
                .expect(2)
                .mount(&server)
                .await;
                wiremock::Mock::given(wiremock::matchers::method("POST"))
                    .and(wiremock::matchers::path("/api/cron/jobs/j1/cancel"))
                    .and(wiremock::matchers::header(
                        "authorization",
                        "Bearer spa-tok-1",
                    ))
                    .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(
                        serde_json::json!({
                            "cancelled": false,
                            "detail": "No run is in flight"
                        }),
                    ))
                    .expect(1)
                    .mount(&server)
                    .await;
                server
            });

        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("cancel", "stored-fallback", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        let _ = wait_snapshot(&rx, |s| s.rows.len() == 1 && s.refresh_seq >= 1, 5_000);

        engine.cancel("j1");
        let snap = wait_snapshot(
            &rx,
            |s| s.refresh_seq >= 2 && s.action_notice == "No run is in flight",
            8_000,
        );
        assert!(snap.action_error.is_empty());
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

    // ── the editor core (E2.3) ───────────────────────────────────────────

    fn target(id: &str, name: &str) -> DeliveryTarget {
        serde_json::from_value(serde_json::json!({"id": id, "name": name})).expect("target")
    }

    fn field(default: Option<serde_json::Value>) -> hermes_proto::rest::CronBlueprintField {
        hermes_proto::rest::CronBlueprintField {
            name: "f".to_owned(),
            field_type: None,
            label: None,
            default,
            options: None,
            optional: None,
            strict: None,
            help: None,
        }
    }

    #[test]
    fn editor_defaults_match_mobile_state() {
        let closed = CronEditorState::default();
        assert!(!closed.is_open && !closed.is_new);
        assert_eq!(closed.deliver, "local");
        assert!(closed.enabled);
        assert!(!closed.no_agent);
        assert!(!closed.run_continuity);
        assert_eq!(closed.monitor_mode, "off");
        assert!(closed.blueprints.is_empty() && closed.delivery_targets.is_empty());

        let fresh = CronEditorState::new_blank();
        assert!(fresh.is_open && fresh.is_new && fresh.job_id.is_none());
        assert!(!fresh.is_loading && !fresh.is_saving);
    }

    #[test]
    fn delivery_options_port_the_ordering_rule_verbatim() {
        let mut editor = CronEditorState::new_blank();
        editor.delivery_targets = fixture_delivery_targets();
        // origin first, then the targets, local already present.
        assert_eq!(
            editor.delivery_options(),
            vec!["origin", "local", "telegram"]
        );
        // A feed WITHOUT local appends local LAST.
        editor.delivery_targets = vec![target("telegram", "Telegram")];
        assert_eq!(
            editor.delivery_options(),
            vec!["origin", "telegram", "local"]
        );
        // An empty feed → origin, local.
        editor.delivery_targets.clear();
        assert_eq!(editor.delivery_options(), vec!["origin", "local"]);
    }

    #[test]
    fn delivery_display_names_map_targets_and_fixed_origin() {
        let mut editor = CronEditorState::new_blank();
        editor.delivery_targets =
            vec![target("local", "Local (save only)"), target("telegram", "")];
        assert_eq!(
            editor.delivery_names(),
            vec!["origin", "Local (save only)", "telegram"]
        );
    }

    #[test]
    fn blueprint_default_text_is_the_primitive_content() {
        assert_eq!(
            blueprint_default_text(&field(Some(json!("08:00")))),
            "08:00"
        );
        assert_eq!(blueprint_default_text(&field(Some(json!(3)))), "3");
        assert_eq!(blueprint_default_text(&field(Some(json!(true)))), "true");
        // Objects / nulls / missing → "".
        assert_eq!(blueprint_default_text(&field(Some(json!({"a": 1})))), "");
        assert_eq!(blueprint_default_text(&field(Some(json!(null)))), "");
        assert_eq!(blueprint_default_text(&field(None)), "");
    }

    #[test]
    fn select_blueprint_seeds_and_null_returns_to_blank() {
        let mut editor = CronEditorState::new_blank();
        editor.blueprints = fixture_blueprints();
        select_editor_blueprint(&mut editor, Some("morning-brief".into()));
        assert_eq!(
            editor.selected_blueprint_key.as_deref(),
            Some("morning-brief")
        );
        assert_eq!(
            editor.blueprint_values.get("time").map(String::as_str),
            Some("08:00")
        );
        assert_eq!(
            editor.blueprint_values.get("deliver").map(String::as_str),
            Some("origin")
        );
        assert_eq!(
            editor
                .selected_blueprint()
                .and_then(|b| b.title.clone())
                .as_deref(),
            Some("Morning briefing")
        );
        // A slot edit overrides the seed (mobile updateBlueprintValue).
        set_editor_blueprint_value(&mut editor, "time", "09:30");
        assert_eq!(
            editor.blueprint_values.get("time").map(String::as_str),
            Some("09:30")
        );
        // selectBlueprint(null) returns to the blank job.
        select_editor_blueprint(&mut editor, None);
        assert!(editor.selected_blueprint_key.is_none());
        assert!(editor.blueprint_values.is_empty());
    }

    #[test]
    fn validate_requires_a_schedule_without_a_blueprint() {
        let mut editor = CronEditorState::new_blank();
        assert_eq!(editor.validate(), Some("Schedule is required"));
        editor.schedule = "   ".to_owned(); // blank = whitespace too (isBlank)
        assert_eq!(editor.validate(), Some("Schedule is required"));
        editor.schedule = "0 9 * * *".to_owned();
        assert!(editor.validate().is_none());
        // Blueprint mode is EXEMPT even with a blank schedule.
        editor.schedule.clear();
        editor.blueprints = fixture_blueprints();
        select_editor_blueprint(&mut editor, Some("morning-brief".into()));
        assert!(editor.validate().is_none());
    }

    #[test]
    fn monitor_field_change_enforces_exclusivity() {
        let mut editor = CronEditorState::new_blank();
        set_editor_monitor_mode(&mut editor, "script");
        apply_editor_field(&mut editor, "monitor_script", "check.sh");
        apply_editor_field(&mut editor, "monitor_url", "https://c"); // entering ONE clears the other (637-639)
        assert_eq!(editor.monitor_url, "https://c");
        assert_eq!(editor.monitor_script, "");
        apply_editor_field(&mut editor, "monitor_script", "check.sh");
        assert_eq!(editor.monitor_script, "check.sh");
        assert_eq!(editor.monitor_url, "");
        // Erasing to blank does NOT clear the other side (637: only
        // NON-blank input clears).
        apply_editor_field(&mut editor, "monitor_url", "");
        assert_eq!(editor.monitor_script, "check.sh");
        assert_eq!(editor.monitor_url, "");
    }

    #[test]
    fn set_monitor_mode_switches_and_off_clears_both() {
        let mut editor = CronEditorState::new_blank();
        set_editor_monitor_mode(&mut editor, "script");
        apply_editor_field(&mut editor, "monitor_script", "check.sh");
        // Switch to url: the script source clears (mobile test parity).
        set_editor_monitor_mode(&mut editor, "url");
        assert_eq!(editor.monitor_script, "");
        apply_editor_field(&mut editor, "monitor_url", "https://c");
        // Off clears BOTH.
        set_editor_monitor_mode(&mut editor, "off");
        assert_eq!(editor.monitor_mode, "off");
        assert_eq!(editor.monitor_script, "");
        assert_eq!(editor.monitor_url, "");
    }

    #[test]
    fn toggle_no_agent_clears_the_monitor_section() {
        let mut editor = CronEditorState::new_blank();
        set_editor_monitor_mode(&mut editor, "script");
        apply_editor_field(&mut editor, "monitor_script", "check.sh");
        toggle_editor_no_agent(&mut editor);
        assert!(editor.no_agent);
        assert_eq!(editor.monitor_mode, "off");
        assert_eq!(editor.monitor_script, "");
        assert_eq!(editor.monitor_url, "");
        // Flipping OFF leaves the monitor section as-is (old false branch).
        set_editor_monitor_mode(&mut editor, "script");
        toggle_editor_no_agent(&mut editor);
        assert!(!editor.no_agent);
        assert_eq!(editor.monitor_mode, "script");
    }

    #[test]
    fn run_continuity_field_and_toggle_parse_booleans() {
        let mut editor = CronEditorState::new_blank();
        apply_editor_field(&mut editor, "run_continuity", "true");
        assert!(editor.run_continuity);
        apply_editor_field(&mut editor, "run_continuity", "junk");
        assert!(!editor.run_continuity);
        toggle_editor_run_continuity(&mut editor);
        assert!(editor.run_continuity);
    }

    #[test]
    fn extract_restores_the_schedule_value_chain() {
        let job_of =
            |value: serde_json::Value| serde_json::from_value::<CronJob>(value).expect("CronJob");
        // Primitive schedule → its content.
        let job = job_of(json!({"id": "j", "name": "n", "schedule": "0 9 * * 1"}));
        assert_eq!(extract_schedule_string(&job), "0 9 * * 1");
        // Object with a "value" key → the RAW value first (594-598).
        let job = job_of(json!({
            "id": "j", "name": "n", "schedule": {"value": "0 9 * * 1", "display": "every day"}
        }));
        assert_eq!(extract_schedule_string(&job), "0 9 * * 1");
        // Object without value → the scheduleText chain (display →
        // schedule_display → "").
        let job = job_of(json!({
            "id": "j", "name": "n", "schedule": {"display": "every day"}, "schedule_display": "legacy"
        }));
        assert_eq!(extract_schedule_string(&job), "every day");
        let job = job_of(json!({"id": "j", "name": "n", "schedule_display": "legacy"}));
        assert_eq!(extract_schedule_string(&job), "legacy");
        let job = job_of(json!({"id": "j", "name": "n"}));
        assert_eq!(extract_schedule_string(&job), "");
    }

    #[test]
    fn prefill_matches_mobile_open_edit() {
        let job: CronJob = serde_json::from_value(json!({
            "id": "j6", "name": "Monitored",
            "schedule": {"value": "0 9 * * 1", "display": "Mondays"},
            "prompt": "Hello", "deliver": "telegram:42",
            "skills": ["a", "b"], "model": "m1", "provider": "openrouter",
            "base_url": "https://x", "script": "s.sh", "workdir": "/w",
            "enabled": false, "no_agent": true,
            "context_from": ["self"],
            "monitor_url": "https://c/status"
        }))
        .expect("job");
        let mut editor = CronEditorState::new_blank();
        editor.is_new = false;
        editor.job_id = Some("j6".into());
        prefill_editor_from_job(&mut editor, &job);
        assert_eq!(editor.name, "Monitored");
        assert_eq!(editor.schedule, "0 9 * * 1");
        assert_eq!(editor.prompt, "Hello");
        assert_eq!(editor.deliver, "telegram:42");
        assert_eq!(editor.skills, "a\nb");
        assert_eq!(editor.model, "m1");
        assert!(!editor.enabled, "mobile enabled ?: true keeps the FALSE");
        assert!(editor.no_agent);
        assert!(editor.run_continuity);
        assert_eq!(editor.monitor_mode, "url");
        assert_eq!(editor.monitor_script, "");
        assert_eq!(editor.monitor_url, "https://c/status");
        // Absent editors fields fall back to the mobile defaults.
        let bare: CronJob = serde_json::from_value(json!({"id": "k", "name": "x"})).expect("job");
        let mut editor = CronEditorState::new_blank();
        prefill_editor_from_job(&mut editor, &bare);
        assert!(editor.enabled && !editor.no_agent);
        assert_eq!(editor.deliver, "local");
        assert_eq!(editor.monitor_mode, "off");
        assert!(!editor.run_continuity);
    }

    #[test]
    fn updates_map_rides_the_mobile_key_set() {
        use serde_json::Value;
        // A blank-name blank-everything editor → schedule/prompt/deliver/
        // skills + the cleared-with-null set; NO name key.
        let mut editor = CronEditorState::default();
        let map = editor_updates_map(&editor);
        assert!(!map.contains_key("name"));
        assert_eq!(map.get("schedule"), Some(&json!("")));
        assert_eq!(map.get("prompt"), Some(&json!("")));
        assert_eq!(map.get("deliver"), Some(&json!("local")));
        assert_eq!(map.get("skills"), Some(&json!([])));
        assert_eq!(map.get("model"), Some(&Value::Null));
        assert_eq!(map.get("provider"), Some(&Value::Null));
        assert_eq!(map.get("base_url"), Some(&Value::Null));
        assert_eq!(map.get("script"), Some(&Value::Null));
        assert_eq!(map.get("workdir"), Some(&Value::Null));
        assert_eq!(map.get("timezone"), Some(&Value::Null));
        assert_eq!(map.get("grace_minutes"), Some(&Value::Null));
        assert_eq!(map.get("catch_up"), Some(&Value::Null));
        assert_eq!(map.get("no_agent"), Some(&json!(false)));
        assert_eq!(map.get("context_from"), Some(&Value::Null));
        assert_eq!(map.get("monitor_script"), Some(&Value::Null));
        assert_eq!(map.get("monitor_url"), Some(&Value::Null));
        assert_eq!(map.len(), 16, "mobile sends NO enabled/repeat key");

        // A filled editor: name rides; continuity on → ["self"]; skills
        // parse per line (trim + skip empties); enabled stays absent.
        editor.name = "  ".to_owned(); // whitespace is NOT empty (isNotEmpty)
        editor.schedule = "0 9 * * *".to_owned();
        editor.model = "  ".to_owned(); // blank → null (ifBlank)
        editor.skills = " one \n\ntwo".to_owned();
        editor.run_continuity = true;
        editor.monitor_script = "watch.sh".to_owned();
        let map = editor_updates_map(&editor);
        assert_eq!(map.get("name"), Some(&json!("  ")));
        assert_eq!(map.get("model"), Some(&Value::Null));
        assert_eq!(map.get("skills"), Some(&json!(["one", "two"])));
        assert_eq!(map.get("context_from"), Some(&json!(["self"])));
        assert_eq!(map.get("monitor_script"), Some(&json!("watch.sh")));
    }

    /// Mobile v0.22.6 missed-run policy: timezone / grace / catch_up ride the
    /// PUT map and the create body; a blank grace or "default" catch-up is
    /// null; grace outside 0..=1440 or non-numeric blocks the save.
    #[test]
    fn missed_run_policy_maps_to_the_wire() {
        let editor = CronEditorState {
            timezone: "Europe/Amsterdam".to_owned(),
            grace_minutes: "15".to_owned(),
            catch_up: "skip".to_owned(),
            ..CronEditorState::default()
        };
        let map = editor_updates_map(&editor);
        assert_eq!(map.get("timezone"), Some(&json!("Europe/Amsterdam")));
        assert_eq!(map.get("grace_minutes"), Some(&json!(15)));
        assert_eq!(map.get("catch_up"), Some(&json!(false)));
        let wire = serde_json::to_value(editor_create_request(&editor)).unwrap();
        assert_eq!(wire["timezone"], json!("Europe/Amsterdam"));
        assert_eq!(wire["grace_minutes"], json!(15));
        assert_eq!(wire["catch_up"], json!(false));

        let blank = CronEditorState::default();
        assert_eq!(
            editor_updates_map(&blank).get("grace_minutes"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(
            editor_updates_map(&blank).get("catch_up"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(
            editor_updates_map(&blank).get("timezone"),
            Some(&serde_json::Value::Null)
        );

        let run = CronEditorState {
            catch_up: "run".to_owned(),
            ..CronEditorState::default()
        };
        assert_eq!(editor_updates_map(&run).get("catch_up"), Some(&json!(true)));

        for bad in ["-1", "1441", "1.5", "soon"] {
            let e = CronEditorState {
                grace_minutes: bad.to_owned(),
                ..CronEditorState::default()
            };
            assert!(e.validate_grace().is_some(), "{bad} must block the save");
        }
        for ok in ["0", "1440", " 30 "] {
            let e = CronEditorState {
                grace_minutes: ok.to_owned(),
                ..CronEditorState::default()
            };
            assert!(e.validate_grace().is_none(), "{ok} must pass");
        }
    }

    #[test]
    fn create_request_rides_mobile_encode_defaults() {
        let request = editor_create_request(&CronEditorState::default());
        let wire = serde_json::to_value(&request).unwrap();
        // schedule always; empty name/prompt omitted; deliver == "local"
        // omitted; skills ALWAYS (an empty array is non-default);
        // everything else omitted.
        assert_eq!(wire, json!({"schedule": "", "skills": []}));

        let editor = CronEditorState {
            name: "Watch job".to_owned(),
            schedule: "every 10m".to_owned(),
            prompt: "Summarize".to_owned(),
            deliver: "telegram:7".to_owned(), // ≠ local → rides
            no_agent: true,
            run_continuity: true,
            monitor_script: " watch.sh ".to_owned(), // untrimmed on create
            ..CronEditorState::default()
        };
        let wire = serde_json::to_value(editor_create_request(&editor)).unwrap();
        assert_eq!(
            wire,
            json!({
                "name": "Watch job",
                "schedule": "every 10m",
                "prompt": "Summarize",
                "deliver": "telegram:7",
                "skills": [],
                "no_agent": true,
                "context_from": ["self"],
                "monitor_script": " watch.sh "
            })
        );
    }

    #[test]
    fn editor_monitor_updates_trim_and_skip_blank() {
        let mut editor = CronEditorState::new_blank();
        editor.monitor_script = " check.sh ".to_owned();
        let updates = editor_monitor_updates(&editor);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates.get("monitor_script"), Some(&json!("check.sh")));
        editor.monitor_script = "  ".to_owned();
        let updates = editor_monitor_updates(&editor);
        assert!(updates.is_empty(), "blank sources skip the follow-up PUT");
    }

    #[test]
    fn editor_dirty_predicate_is_mobile_has_changes() {
        let editor = CronEditorState::default();
        assert!(!editor_is_dirty(&editor));
        let editor = CronEditorState {
            name: "x".to_owned(),
            ..CronEditorState::default()
        };
        assert!(editor_is_dirty(&editor));
        let mut editor = CronEditorState::default();
        set_editor_monitor_mode(&mut editor, "script"); // mode ≠ off → dirty
        assert!(editor_is_dirty(&editor));
        // A pre-filled EDIT is ALWAYS dirty (a non-empty name suffices).
        let job: CronJob = serde_json::from_value(json!({"id": "j", "name": "n"})).expect("job");
        let mut editor = CronEditorState::default();
        prefill_editor_from_job(&mut editor, &job);
        assert!(editor_is_dirty(&editor));
    }

    #[test]
    fn parse_editor_lines_mirror_kotlin_parse_lines() {
        assert_eq!(
            parse_editor_lines(" one \n\ntwo\nthird "),
            vec!["one", "two", "third"]
        );
        assert!(parse_editor_lines("").is_empty());
    }

    // ── the editor + fixture (engine-level; the QML smoke mirrors these) ──

    fn editor_of(snap: &CronSnapshot) -> EditorSnapshot {
        snap.editor
            .clone()
            .expect("the fixture editor must be open")
    }

    #[test]
    fn fixture_editor_open_serves_the_canned_catalog() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);
        engine.open_editor_new();
        let snap = wait_snapshot(&rx, |s| s.editor.as_ref().is_some_and(|e| e.is_open), 5_000);
        let editor = editor_of(&snap);
        assert!(editor.is_new && !editor.loading);
        assert_eq!(editor.blueprint_keys, vec!["morning-brief"]);
        assert_eq!(editor.blueprint_titles, vec!["Morning briefing"]);
        assert_eq!(
            editor.delivery_options,
            vec![
                String::from("origin"),
                "local".to_owned(),
                "telegram".to_owned()
            ]
        );
        assert_eq!(
            editor.delivery_names,
            vec![
                "origin".to_owned(),
                "Local (save only)".to_owned(),
                "Telegram".to_owned()
            ]
        );
        assert!(
            !editor.dirty,
            "a blank editor is not dirty (mobile hasChanges)"
        );
        assert_eq!(editor.error, "");
        // Close is the mobile reset: the snapshot's editor is None.
        engine.close_editor();
        wait_snapshot(&rx, |s| s.editor.is_none(), 5_000);
    }

    #[test]
    fn fixture_editor_validation_gate_sends_nothing() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let before =
            wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000).refresh_seq;
        engine.open_editor_new();
        wait_snapshot(&rx, |s| s.editor.as_ref().is_some_and(|e| e.is_open), 5_000);
        // Blank + no blueprint → the schedule field's error, NOTHING sent.
        engine.save_editor();
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.schedule_error == "Schedule is required")
            },
            5_000,
        );
        assert_eq!(snapshot_save_wire(&snap), "");
        assert!(!editor_of(&snap).saving);
        assert_quiet(&rx, before, 250);
    }

    fn snapshot_save_wire(snap: &CronSnapshot) -> String {
        snap.save_wire.clone()
    }

    #[test]
    fn fixture_editor_create_records_the_exact_post_body() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);
        engine.open_editor_new();
        wait_snapshot(&rx, |s| s.editor.as_ref().is_some_and(|e| e.is_open), 5_000);
        engine.set_editor_field("name", "Test job");
        engine.set_editor_field("schedule", "0 9 * * *");
        engine.set_editor_field("prompt", "Say hi");
        engine.save_editor();
        // ONE serial reduction per op: the close + save-wire + appended row
        // ride the SAME flush message, so the probe checks all three (a
        // split wait would chase row state no later op ever re-sends).
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor.is_none()
                    && !s.save_wire.is_empty()
                    && s.rows.iter().any(|r| r.name == "Test job")
            },
            5_000,
        );
        // The EXACT mobile create body (encodeDefaults: name/prompt/deliver
        // defaults omitted; skills ALWAYS).
        assert_eq!(
            snap.save_wire,
            json!({"name": "Test job", "schedule": "0 9 * * *", "prompt": "Say hi", "skills": []})
                .to_string()
        );
        assert_eq!(snap.error, "");
    }

    #[test]
    fn fixture_editor_instantiate_uses_the_blueprint_slots() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);
        engine.open_editor_new();
        engine.select_blueprint(Some("morning-brief".to_owned()));
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.selected_blueprint_key == "morning-brief")
            },
            5_000,
        );
        let editor = editor_of(&snap);
        // The slots mirror the blueprint's fields + seeded values.
        assert_eq!(editor.slot_names, vec!["time", "deliver"]);
        assert_eq!(editor.slot_types, vec!["time", "enum"]);
        assert_eq!(editor.slot_options, vec!["", "origin\nlocal\ntelegram"]);
        assert_eq!(editor.slot_helps, vec!["24h local time, e.g. 08:00", ""]);
        assert_eq!(editor.slot_values, vec!["08:00", "origin"]);
        assert_eq!(editor.blueprint_description, "A short daily briefing.");
        engine.set_blueprint_value("time", "09:30");
        engine.save_editor();
        // ONE serial reduction per op (the same flush message carries the
        // close, the wire, and the appended row — see the create leg).
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor.is_none()
                    && !s.save_wire.is_empty()
                    && s.rows.iter().any(|r| r.name == "Morning briefing")
            },
            5_000,
        );
        // The EXACT instantiate body: full slot map (seeded + edited).
        assert_eq!(
            snap.save_wire,
            json!({"blueprint": "morning-brief",
                   "values": {"deliver": "origin", "time": "09:30"}})
            .to_string()
        );
        assert_eq!(snap.error, "");
    }

    #[test]
    fn fixture_editor_edit_prefills_and_puts_the_exact_updates() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);
        engine.open_editor_edit("fx-nowcast");
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.is_open && !e.is_new && !e.loading)
            },
            5_000,
        );
        let editor = editor_of(&snap);
        // The mobile prefill chain (extract value/display, mode detect,
        // skills join, continuity read).
        assert_eq!(editor.job_id, "fx-nowcast");
        assert_eq!(editor.name, "Nowcast");
        assert_eq!(editor.schedule, "every 5min");
        assert_eq!(editor.deliver, "local");
        assert!(editor.run_continuity);
        assert_eq!(editor.monitor_mode, "script");
        assert_eq!(editor.monitor_script, "check.sh");
        assert!(
            editor.dirty,
            "a prefilled edit is always dirty (mobile quirk)"
        );
        // Rename + wipe the monitor source.
        engine.set_editor_field("name", "Nowcast v2");
        engine.set_editor_field("monitor_script", "");
        engine.save_editor();
        let snap = wait_snapshot(
            &rx,
            |s| s.editor.is_none() && s.rows.iter().any(|r| r.name == "Nowcast v2"),
            5_000,
        );
        assert_eq!(snap.error, "");
        // The EXACT PUT updates map (name renamed; monitor cleared to null;
        // continuity rides ["self"]).
        let expected: serde_json::Value = serde_json::from_value(json!({
            "updates": {
                "name": "Nowcast v2",
                "schedule": "every 5min",
                "prompt": "",
                "deliver": "local",
                "skills": [],
                "model": null,
                "provider": null,
                "base_url": null,
                "script": null,
                "workdir": null,
                "timezone": null,
                "grace_minutes": null,
                "catch_up": null,
                "no_agent": false,
                "context_from": ["self"],
                "monitor_script": null,
                "monitor_url": null
            }
        }))
        .unwrap();
        let sent: serde_json::Value = serde_json::from_str(&snap.save_wire).expect("wire json");
        assert_eq!(sent, expected);
    }

    #[test]
    fn fixture_editor_failed_save_keeps_the_editor_and_rows() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);
        // The canned GET failure: this id is in the fx-fail family (a later
        // save fails too) but NOT a canned row, so the open hits the
        // not-found arm — the editor stays OPEN with the copy.
        engine.open_editor_edit("fx-fail-missing");
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.error == "Failed to load job: canned failure")
            },
            5_000,
        );
        assert!(!editor_of(&snap).is_new);
        engine.set_editor_field("name", "X");
        engine.set_editor_field("schedule", "0 9 * * *");
        engine.save_editor();
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.error == "Failed to save: canned failure")
            },
            5_000,
        );
        let editor = editor_of(&snap);
        assert!(editor.is_open, "a failed save keeps the editor open");
        assert!(!editor.saving);
        assert_eq!(snap.rows.len(), 7, "the failed save kept the list");
        assert!(
            snap.rows.iter().any(|r| r.id.contains("fx-fail")),
            "the failing job's row survives"
        );
        assert_quiet(&rx, snap.refresh_seq, 250);
        // The mobile-failure close still works.
        engine.close_editor();
        wait_snapshot(&rx, |s| s.editor.is_none(), 5_000);
    }

    #[test]
    fn fixture_editor_monitor_toggles_keep_the_invariants() {
        let engine = CronEngine::with_config(CronEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.rows.len() == 7 && s.refresh_seq >= 2, 5_000);
        engine.open_editor_new();
        wait_snapshot(&rx, |s| s.editor.as_ref().is_some_and(|e| e.is_open), 5_000);
        engine.set_monitor_mode("script");
        engine.set_editor_field("monitor_script", "check.sh");
        engine.set_monitor_mode("url"); // switching clears the script source
        wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.monitor_mode == "url" && e.monitor_script.is_empty())
            },
            5_000,
        );
        // no_agent ON clears the section (the backend rejection guard).
        engine.toggle_no_agent();
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.no_agent && e.monitor_mode == "off")
            },
            5_000,
        );
        assert_eq!(snapshot_save_wire(&snap), "", "no save happened here");
        engine.close_editor();
        wait_snapshot(&rx, |s| s.editor.is_none(), 5_000);
    }

    // ── the editor's wire path (wiremock: exact bodies + outcomes) ───────

    async fn build_editor_mocks() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-1";</script>"#),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .expect(2)
            .mount(&server)
            .await;
        server
    }

    async fn build_editor_create_mocks() -> wiremock::MockServer {
        let server = build_editor_mocks().await;
        // The editor data (blueprints + targets) rides the REAL shapes.
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/blueprints"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "blueprints": [{
                        "key": "morning-brief", "title": "Morning briefing",
                        "fields": [
                            {"name": "time", "type": "time", "default": "08:00"},
                            {"name": "deliver", "type": "enum",
                             "options": ["origin", "local", "telegram"], "default": "origin"}
                        ]
                    }]
                })),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/delivery-targets"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "targets": [
                        {"id": "local", "name": "Local (save only)", "home_target_set": true},
                        {"id": "telegram", "name": "Telegram", "home_target_set": true}
                    ]
                })),
            )
            .expect(1)
            .mount(&server)
            .await;
        // The create POST: the EXACT mobile body (encodeDefaults shape) —
        // name/prompt ride; deliver == local omitted; skills [] rides;
        // no_agent true rides; monitor pair rides (the backend drops them,
        // the request still CARRIES them).
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer spa-tok-1",
            ))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "name": "Watch job",
                "schedule": "every 10m",
                "prompt": "Summarize",
                "skills": [],
                "monitor_script": "watch.sh"
            })))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "j-new", "name": "Watch job"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        // The follow-up monitor PUT of the created id (the TRIMMED set).
        wiremock::Mock::given(wiremock::matchers::method("PUT"))
            .and(wiremock::matchers::path("/api/cron/jobs/j-new"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer spa-tok-1",
            ))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "updates": {"monitor_script": "watch.sh"}
            })))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "j-new", "name": "Watch job"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[test]
    fn wire_editor_create_carries_the_mobile_field_set_then_relists() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(build_editor_create_mocks());
        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("editor", "stored-fallback", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        wait_snapshot(&rx, |s| s.rows.is_empty() && s.refresh_seq >= 1, 5_000);
        engine.open_editor_new();
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.is_open && e.blueprint_keys.len() == 1)
            },
            5_000,
        );
        let editor = editor_of(&snap);
        // The REAL delivery options order (targets landed).
        assert_eq!(
            editor.delivery_options,
            vec![
                "origin".to_owned(),
                "local".to_owned(),
                "telegram".to_owned()
            ]
        );
        engine.set_editor_field("name", "Watch job");
        engine.set_editor_field("schedule", "every 10m");
        engine.set_editor_field("prompt", "Summarize");
        engine.set_editor_field("monitor_script", "watch.sh");
        // A create-with-monitor sequence: the POST rides the mobile body
        // (the monitor pair included), then the follow-up PUT applies the
        // TRIMMED monitor set (createNewJobWithMonitor parity).
        engine.save_editor();
        let snap = wait_snapshot(&rx, |s| s.editor.is_none() && s.refresh_seq >= 2, 8_000);
        assert_eq!(snap.error, "");
        rt.block_on(server.verify());
    }

    async fn build_editor_edit_mocks() -> wiremock::MockServer {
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
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .expect(2)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs/j7"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": "j7", "name": "Monitored",
                    "schedule": "every 10m",
                    "monitor_url": "https://c/status",
                    "context_from": ["self"]
                })),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/delivery-targets"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(json!({"targets": []})),
            )
            .expect(1)
            .mount(&server)
            .await;
        // The edit PUT: the EXACT updates map (monitor cleared to null —
        // the user erased it; continuity rides [["self"]]).
        wiremock::Mock::given(wiremock::matchers::method("PUT"))
            .and(wiremock::matchers::path("/api/cron/jobs/j7"))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "updates": {
                    "name": "Renamed",
                    "schedule": "every 10m",
                    "prompt": "",
                    "deliver": "local",
                    "skills": [],
                    "model": null,
                    "provider": null,
                    "base_url": null,
                    "script": null,
                    "workdir": null,
                    "timezone": null,
                    "grace_minutes": null,
                    "catch_up": null,
                    "no_agent": false,
                    "context_from": ["self"],
                    "monitor_script": null,
                    "monitor_url": null
                }
            })))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "j7", "name": "Renamed"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[test]
    fn wire_editor_edit_sends_the_exact_updates_map_and_relists() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(build_editor_edit_mocks());
        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("edit", "stored-fallback", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        wait_snapshot(&rx, |s| s.rows.is_empty() && s.refresh_seq >= 1, 5_000);
        engine.open_editor_edit("j7");
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.is_open && !e.loading && e.name == "Monitored")
            },
            5_000,
        );
        // The prefill read the wire job: url-monitor mode + continuity.
        let editor = editor_of(&snap);
        assert_eq!(editor.monitor_mode, "url");
        assert_eq!(editor.monitor_url, "https://c/status");
        assert!(editor.run_continuity);
        // Erase the monitor source + rename, save: the PUT rides the exact
        // map (monitor_url null — the erase; monitor_script null — absent).
        engine.set_editor_field("monitor_url", "");
        engine.set_editor_field("name", "Renamed");
        engine.save_editor();
        let snap = wait_snapshot(&rx, |s| s.editor.is_none() && s.refresh_seq >= 2, 8_000);
        assert_eq!(snap.error, "");
        rt.block_on(server.verify());
    }

    async fn build_editor_instantiate_mocks() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-3";</script>"#),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .expect(2)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/blueprints"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "blueprints": [{
                        "key": "morning-brief", "title": "Morning briefing",
                        "fields": [{"name": "time", "type": "time", "default": "08:00"}]
                    }]
                })),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/delivery-targets"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(json!({"targets": []})),
            )
            .expect(1)
            .mount(&server)
            .await;
        // The instantiate POST: the exact body (full slot map).
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/cron/blueprints/instantiate"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer spa-tok-3",
            ))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "blueprint": "morning-brief",
                "values": {"time": "09:30"}
            })))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({"id": "j-brief", "name": "Morning briefing"}),
                ),
            )
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[test]
    fn wire_blueprint_instantiate_rides_the_exact_endpoint() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(build_editor_instantiate_mocks());
        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("inst", "stored-fallback", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        wait_snapshot(&rx, |s| s.rows.is_empty() && s.refresh_seq >= 1, 5_000);
        engine.open_editor_new();
        wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.is_open && e.blueprint_keys.len() == 1)
            },
            5_000,
        );
        engine.select_blueprint(Some("morning-brief".to_owned()));
        engine.set_blueprint_value("time", "09:30");
        engine.save_editor();
        let snap = wait_snapshot(&rx, |s| s.editor.is_none() && s.refresh_seq >= 2, 8_000);
        assert_eq!(snap.error, "");
        rt.block_on(server.verify());
    }

    /// The monitor rollback mocks: POST ok, the monitor PUT answers 400,
    /// the rollback DELETE is expected (mobile
    /// `monitor update failure rolls back the created job` at wire level).
    async fn build_monitor_rollback_mocks() -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-4";</script>"#),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/api/cron/delivery-targets"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(json!({"targets": []})),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/api/cron/jobs"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"id": "j-mon", "name": "Watch job"})),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("PUT"))
            .and(wiremock::matchers::path("/api/cron/jobs/j-mon"))
            .respond_with(
                wiremock::ResponseTemplate::new(400).set_body_json(serde_json::json!({
                    "detail": "monitor_script and monitor_url are mutually exclusive"
                })),
            )
            .expect(1)
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("DELETE"))
            .and(wiremock::matchers::path("/api/cron/jobs/j-mon"))
            .respond_with(wiremock::ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    #[test]
    fn wire_monitor_put_failure_rolls_back_the_create() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(build_monitor_rollback_mocks());
        let (ws_config, credential) = dead_ws_seam();
        let root = seed_mock_profile("rollback", "stored-fallback", &server.uri());
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config,
            credential,
        });
        let rx = engine.receiver();
        engine.activate("");
        wait_snapshot(&rx, |s| s.rows.is_empty() && s.refresh_seq >= 1, 5_000);
        engine.open_editor_new();
        wait_snapshot(&rx, |s| s.editor.as_ref().is_some_and(|e| e.is_open), 5_000);
        engine.set_editor_field("name", "Watch job");
        engine.set_editor_field("schedule", "every 10m");
        engine.set_editor_field("monitor_url", "https://c/status");
        engine.save_editor();
        // The PUT failed → the editor STAYS open with the copy; the
        // rollback DELETE rode the wire; NO re-list (rows stay empty).
        let snap = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.error.contains("mutually exclusive"))
            },
            8_000,
        );
        assert!(editor_of(&snap).is_open, "a failed save keeps the editor");
        assert!(!editor_of(&snap).saving);
        assert!(
            snap.rows.is_empty(),
            "the failed save never re-listed: {}",
            snap.rows.len()
        );
        rt.block_on(server.verify());
    }

    // ── E2.6 live leg (feature `live-e2e`, env LIVE_GW_URL) ─────────────
    //
    // The integration-card leg against a REAL dashboard: the editor's
    // create/update/blueprint paths ride real POST/PUT round-trips, an
    // EXTERNAL change (a second, separately-minted REST client pausing the
    // seeded job) drives `cron.changed` → the silent re-list, and cleanup
    // deletes every seeded job through the engine's confirm-gated delete.
    // Every REST write also broadcasts `cron.changed`, so re-list counters
    // are asserted RELATIVELY (captured before, grown after) — the
    // coalescing rule itself is wiremock-proven. The trigger quick action
    // is deliberately NOT fired live (it starts a real agent turn on the
    // operator's machine); its wire shape stays wiremock-covered.
    #[cfg(feature = "live-e2e")]
    fn live_spa_credential(endpoint: ServerEndpoint) -> Box<dyn CredentialSource> {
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

    #[cfg(feature = "live-e2e")]
    fn live_gated_base_url() -> Option<(String, ServerEndpoint)> {
        let base_url = match std::env::var("LIVE_GW_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                eprintln!(
                    "SKIPPED: set LIVE_GW_URL (isolated dashboard BASE url) to run the live \
                     cron end-to-end test"
                );
                return None;
            }
        };
        let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");
        Some((base_url, endpoint))
    }

    #[cfg(feature = "live-e2e")]
    #[test]
    fn live_e2e_editor_roundtrip_external_changed_and_cleanup() {
        let Some((base_url, endpoint)) = live_gated_base_url() else {
            return;
        };
        // A manual runtime for the test's OWN external REST calls (the
        // engine owns its runtime; a tokio test context is illegal next to
        // it — sessions/logs/cron rule).
        let rt = tokio::runtime::Runtime::new().expect("external-call runtime");
        let tag = format!("e26-live-{}", std::process::id());
        // Token profile at the live base URL: the REST side SPA-mints first
        // (the seeded stored token is a fallback only), the WS side rides
        // the per-generation live mint.
        let root = seed_mock_profile(&tag, "stored-fallback", &base_url);
        let engine = CronEngine::with_config(CronEngineConfig {
            profiles_dir: Some(root),
            ws_config: Some(WsConfig::new(base_url.clone())),
            credential: Some(live_spa_credential(endpoint.clone())),
        });
        let rx = engine.receiver();
        engine.activate("");
        let landed = wait_snapshot(&rx, |s| s.refresh_seq >= 1 && !s.loading, 30_000);
        assert_eq!(landed.error, "", "the live list landed without error");
        let ids_before: std::collections::HashSet<String> =
            landed.rows.iter().map(|r| r.id.clone()).collect();
        let baseline_other = landed
            .rows
            .iter()
            .filter(|r| !r.name.starts_with(&tag))
            .count();

        // A separate, independently-minted REST client drives the EXTERNAL
        // changes below (engine → its own transports; external → this one).
        let mint_token = |rt: &tokio::runtime::Runtime| {
            let minter = RestClient::builder(endpoint.clone())
                .build()
                .expect("minter");
            rt.block_on(async { minter.refresh_spa_token().await.expect("SPA mint") })
        };
        let external = RestClient::builder(endpoint.clone())
            .auth_mode(AuthMode::Token {
                token: mint_token(&rt),
            })
            .build()
            .expect("external client");

        // 1) Editor CREATE through the real POST.
        let job_name = format!("{tag}-create");
        engine.open_editor_new();
        wait_snapshot(
            &rx,
            |s| s.editor.as_ref().is_some_and(|e| e.is_open && !e.loading),
            30_000,
        );
        engine.set_editor_field("name", &job_name);
        // Far in the future so the seeded job never fires during the leg.
        engine.set_editor_field("schedule", "0 5 1 1 *");
        engine.set_editor_field("prompt", "e26 live leg: no-op prompt");
        engine.save_editor();
        let after_create = wait_snapshot(
            &rx,
            |s| {
                s.editor.is_none()
                    && s.error.is_empty()
                    && s.rows
                        .iter()
                        .any(|r| r.name == job_name && !ids_before.contains(&r.id))
            },
            30_000,
        );
        assert_eq!(after_create.error, "");
        let row = after_create
            .rows
            .iter()
            .find(|r| r.name == job_name)
            .expect("created job renders");
        assert_eq!(row.badge, "Scheduled", "a fresh scheduled job is ACTIVE");
        assert!(row.can_pause && !row.can_resume);
        let job_id = row.id.clone();

        // 2) Re-open shows the SAVED shape (the GET round-trip).
        engine.open_editor_edit(&job_id);
        let reopened = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.is_open && !e.loading && e.job_id == job_id)
            },
            30_000,
        );
        let editor = reopened.editor.as_ref().expect("editor open");
        assert_eq!(editor.name, job_name, "saved name round-trips");
        assert_eq!(editor.schedule, "0 5 1 1 *", "saved schedule round-trips");
        assert!(editor.prompt.contains("e26 live leg"));

        // 3) Editor UPDATE through the real PUT; re-open proves it stuck.
        engine.set_editor_field("schedule", "30 6 1 1 *");
        engine.save_editor();
        wait_snapshot(&rx, |s| s.editor.is_none(), 30_000);
        engine.open_editor_edit(&job_id);
        let re2 = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.is_open && !e.loading && e.schedule == "30 6 1 1 *")
            },
            30_000,
        );
        assert_eq!(
            re2.editor.as_ref().expect("editor re-open").schedule,
            "30 6 1 1 *",
            "the updated schedule persisted server-side"
        );
        engine.close_editor();

        // 4) Blueprint instantiate through the real POST.
        engine.open_editor_new();
        let editor_new = wait_snapshot(
            &rx,
            |s| {
                s.editor
                    .as_ref()
                    .is_some_and(|e| e.is_open && !e.loading && !e.blueprint_keys.is_empty())
            },
            30_000,
        );
        let editor = editor_new.editor.as_ref().expect("editor open");
        assert!(
            editor.blueprint_keys.iter().any(|k| k == "morning-brief"),
            "the live dashboard ships the morning-brief blueprint"
        );
        engine.select_blueprint(Some("morning-brief".to_owned()));
        let selected = wait_snapshot(
            &rx,
            |s| {
                s.editor.as_ref().is_some_and(|e| {
                    e.selected_blueprint_key == "morning-brief" && !e.slot_names.is_empty()
                })
            },
            30_000,
        );
        let editor = selected.editor.as_ref().expect("blueprint selected");
        for (i, slot) in editor.slot_names.iter().enumerate() {
            let value = if slot == "time" {
                "20:00".to_owned()
            } else {
                editor.slot_options[i]
                    .split('\n')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            };
            engine.set_blueprint_value(slot, &value);
        }
        engine.save_editor();
        let bp_after = wait_snapshot(
            &rx,
            |s| s.editor.is_none() && s.rows.iter().any(|r| !ids_before.contains(&r.id)),
            40_000,
        );
        assert_eq!(bp_after.error, "", "the instantiate save surfaced no error");
        let bp_id = bp_after
            .rows
            .iter()
            .find(|r| !ids_before.contains(&r.id))
            .expect("the instantiated job renders")
            .id
            .clone();

        // 5) EXTERNAL change (a separate REST client pauses the seeded job)
        // → the gateway broadcasts cron.changed → the SILENT re-list (no
        // loader, rows update in place). The engine is quiet between legs:
        // sequence and rows come from the snapshot the instantiate leg
        // already delivered (wait_snapshot accepts only NEW snapshots — an
        // idle engine delivers none).
        let seq_before = bp_after.refresh_seq;
        rt.block_on(async { external.pause_cron_job(&job_id).await })
            .expect("external pause");
        let paused = wait_snapshot(
            &rx,
            |s| {
                s.refresh_seq > seq_before
                    && !s.loading
                    && s.rows
                        .iter()
                        .any(|r| r.id == job_id && r.badge == "Paused" && r.can_resume)
            },
            30_000,
        );
        assert_eq!(paused.error, "");
        assert_eq!(
            paused.action_error, "",
            "the changed push never surfaces as an action error"
        );

        // 6) CLEANUP through the engine's confirm-gated delete; the store
        // must end with exactly the baseline set (no e26 residue). The last
        // delete's re-list is the final list — the follow-up cron.changed
        // silent re-lists carry the identical set.
        let mut after_last = None;
        for id in [&bp_id, &job_id] {
            engine.request_delete(id);
            engine.confirm_delete();
            after_last = Some(wait_snapshot(
                &rx,
                |s| !s.rows.iter().any(|r| r.id == *id),
                30_000,
            ));
        }
        let final_snap = after_last.expect("the last delete re-listed");
        assert_eq!(
            final_snap
                .rows
                .iter()
                .filter(|r| r.name.starts_with(&tag))
                .count(),
            0,
            "no seeded row survives cleanup"
        );
        let leftover = rt
            .block_on(async { external.get_cron_jobs().await })
            .expect("final jobs read")
            .iter()
            .filter(|j| j.name.starts_with(&tag))
            .map(|j| j.id.clone())
            .collect::<Vec<String>>();
        assert!(
            leftover.is_empty(),
            "the server store held seeded jobs after cleanup: {leftover:?}"
        );
        // Exactly the baseline set remains (cap-unaware: the cron list has
        // no window caps).
        assert_eq!(final_snap.rows.len(), baseline_other);
    }
}
