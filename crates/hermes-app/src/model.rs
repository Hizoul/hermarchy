//! The model section engine (E3.6) — one tokio task, one inbox channel,
//! PURE REST (no change-push events exist for the model/profile surface —
//! protocol-notes §"E3.2 … No change-push events").
//!
//! Port of the mobile Model screen's engine side (`ui/model/ModelViewModel.kt`
//! and the dialogs under `ui/model/components/`). The trace and every recorded
//! delta live in docs/protocol-notes.md §"E3.6 settings model section". Same
//! split as `config.rs`: ALL logic lives here (Qt-free); `model_bridge.rs` only
//! binds snapshots to Qt properties and forwards commands.
//!
//! Three things a reader must know before touching this file:
//! - Every REST write is built as a [`WriteCall`] (method + path + body),
//!   so the wire shape is asserted without sockets (`smoke_check`).
//! - The picker has an explicit [`PickerTarget`]; a catalog click means
//!   whatever that target says (main model, the worker profile's model, an
//!   aux task, or a MoA slot). The default target is `Profile`, mobile's
//!   provider-card click.
//! - MoA editing is a DRAFT (`moa_saved` vs `moa_draft`). Preset, slot and
//!   default edits never touch the wire; only Save PUTs the whole config.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, mpsc};

use hermes_proto::methods::{CONFIG_GET, CONFIG_SET};
use hermes_proto::params::{ConfigGetParams, ConfigSetParams};
use hermes_proto::rest::{
    ActiveProfileResponse, AuthMode, AuxiliaryModelsResponse, AuxiliaryTaskAssignment,
    MainModelAssignment, MoaConfigPreset, MoaConfigResponse, MoaModelSlot, ModelAssignmentRequest,
    ModelAssignmentResponse, ModelCapabilities, ModelInfoResponse, ModelOptionsResponse,
    ModelProvider, ProfileInfo, ProfilesResponse, ProviderLimit, RestClient, RestError,
    ServerEndpoint, UpdateProfileModelRequest, UsageWindow, with_model_info_capabilities,
};
use hermes_proto::ws::WsClient;
use hermes_store::{DevicePrefs, ProfileAuthMode, ProfileStore};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

// ── Pure core — no Qt, no tokio, unit-tested here ────────────────────────────

/// One fixed auxiliary task row (mobile `AUX_TASKS`, ModelViewModel.kt:40-48).
pub struct AuxTaskInfo {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
}

/// The six aux tasks, in mobile's order.
pub const AUX_TASKS: [AuxTaskInfo; 6] = [
    AuxTaskInfo {
        key: "vision",
        label: "Vision",
        hint: "image/video analysis",
    },
    AuxTaskInfo {
        key: "session_search",
        label: "Session search",
        hint: "past conversation search",
    },
    AuxTaskInfo {
        key: "summarizer",
        label: "Compression",
        hint: "context compression",
    },
    AuxTaskInfo {
        key: "code_exec",
        label: "Code execution",
        hint: "runtime for code blocks",
    },
    AuxTaskInfo {
        key: "computer_use",
        label: "Computer use",
        hint: "desktop/browser automation",
    },
    AuxTaskInfo {
        key: "web_search",
        label: "Web search",
        hint: "live search queries",
    },
];

/// The reset-all sentinel task (`ModelViewModel.kt:521`).
pub const AUX_RESET_TASK: &str = "__reset__";

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// Mobile `ModelCapabilitySummary` (components/ModelCapabilitySummary.kt):
/// the cue labels in mobile's order, joined with " · ". The reasoning flag
/// reads the `supports_reasoning ?: reasoning` alias
/// ([`ModelCapabilities::reasoning_support`]).
pub fn capability_cues(caps: Option<&ModelCapabilities>) -> String {
    let Some(caps) = caps else {
        return String::new();
    };
    let mut labels: Vec<String> = Vec::new();
    if let Some(tools) = caps.supports_tools {
        labels.push(if tools { "Tools" } else { "No tools" }.to_owned());
    }
    if let Some(vision) = caps.supports_vision {
        labels.push(if vision { "Vision" } else { "No vision" }.to_owned());
    }
    if let Some(reasoning) = caps.reasoning_support() {
        labels.push(
            if reasoning {
                "Reasoning"
            } else {
                "no reasoning"
            }
            .to_owned(),
        );
    }
    if caps.reasoning_support() == Some(true) && caps.can_disable_reasoning == Some(false) {
        labels.push("reasoning always on".to_owned());
    }
    if let Some(ctx) = caps.context_window {
        labels.push(format!("{}K ctx", ctx / 1000));
    }
    if let Some(out) = caps.max_output_tokens {
        labels.push(format!("{}K output", out / 1000));
    }
    if let Some(family) = caps.model_family.as_deref().filter(|f| !blank(f)) {
        labels.push(family.to_owned());
    }
    labels.join(" · ")
}

/// Main assignment label (`ModelScreen.kt:` settings row): `(unset)` when no
/// provider, else `provider · model`.
pub fn main_label(main: &MainModelAssignment) -> String {
    if blank(&main.provider) {
        "(unset)".to_owned()
    } else {
        format!("{} · {}", main.provider, main.model)
    }
}

/// Mobile `AuxTasksDialog` rule: a row with no assignment, a blank provider or
/// the literal `auto` provider uses the main model.
pub fn aux_is_auto(row: Option<&AuxiliaryTaskAssignment>) -> bool {
    match row {
        None => true,
        Some(r) => blank(&r.provider) || r.provider == "auto",
    }
}

/// The aux row's value text: `auto (use main model)` or
/// `provider · model` (`(provider default)` when the model is blank).
pub fn aux_value_label(row: Option<&AuxiliaryTaskAssignment>) -> String {
    match row {
        Some(r) if !aux_is_auto(Some(r)) => {
            let model = if blank(&r.model) {
                "(provider default)"
            } else {
                r.model.as_str()
            };
            format!("{} · {}", r.provider, model)
        }
        _ => "auto (use main model)".to_owned(),
    }
}

/// How many aux rows carry an override (mobile `auxOverrideCount`).
pub fn aux_override_count(tasks: &[AuxiliaryTaskAssignment]) -> usize {
    tasks.iter().filter(|t| !aux_is_auto(Some(t))).count()
}

/// The settings row summary (`ModelScreen.kt` `ModelSettingsSection`):
/// `N override · M auto`, or `6 tasks · all auto` when nothing overrides.
pub fn aux_summary(tasks: &[AuxiliaryTaskAssignment]) -> String {
    let overrides = aux_override_count(tasks);
    if overrides == 0 {
        format!("{} tasks · all auto", AUX_TASKS.len())
    } else {
        format!(
            "{overrides} override · {} auto",
            AUX_TASKS.len().saturating_sub(overrides)
        )
    }
}

/// One catalog row the picker renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogRow {
    pub provider: String,
    pub provider_name: String,
    pub model: String,
    pub cues: String,
    /// Provider usage chip text (empty when healthy) and its level:
    /// `warn`, `info`, or empty.
    pub usage_text: String,
    pub usage_level: String,
}

/// Provider-wide usage status for a picker row (mobile
/// `ModelProvider.usageStatus`, #1576). `now` is epoch seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageStatus {
    /// A provider-wide cooldown is active. `resets_at` is None when the
    /// reset time is missing or unreadable (mobile treats that as limited).
    Limited { resets_at: Option<i64> },
    /// The tightest subscription window has at most 20% left.
    LowQuota {
        percent_left: i64,
        resets_at: Option<i64>,
    },
}

/// Mobile `ProviderUsageStatus` chip: its text and whether it warns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageChip {
    pub text: String,
    pub warn: bool,
}

const LOW_QUOTA_PERCENT: i64 = 20;
const CRITICAL_QUOTA_PERCENT: i64 = 10;

/// Mobile `ProviderLimit.isProviderWide`: a model-scoped limit with a model
/// list does not stop the whole provider.
fn limit_is_provider_wide(limit: &ProviderLimit) -> bool {
    limit.scope.as_deref() != Some("models") || limit.models.as_ref().is_none_or(|m| m.is_empty())
}

/// Provider-wide status, or None when the provider is healthy. Model-scoped
/// limits and windows are ignored; a reset time already past is stale.
pub fn provider_usage_status(provider: &ModelProvider, now: i64) -> Option<UsageStatus> {
    let future_or_unknown = |at: Option<i64>| at.is_none_or(|t| t > now);
    if let Some(limit) = provider
        .limit
        .as_ref()
        .filter(|l| limit_is_provider_wide(l))
    {
        let resets_at = limit.resets_at.as_deref().and_then(parse_rfc3339_epoch);
        if future_or_unknown(resets_at) {
            return Some(UsageStatus::Limited { resets_at });
        }
    }
    let windows = provider.usage.as_ref()?.windows.as_ref()?;
    let tightest = windows
        .iter()
        .filter(|w| w.used_percent.is_some() && w.scope.as_deref() != Some("model"))
        .filter(|w| future_or_unknown(w.resets_at.as_deref().and_then(parse_rfc3339_epoch)))
        .min_by(|a, b| {
            let left = |w: &UsageWindow| 100.0 - w.used_percent.unwrap_or(0.0);
            left(a).total_cmp(&left(b))
        })?;
    let left = (100.0 - tightest.used_percent.unwrap_or(0.0)).clamp(0.0, 100.0);
    let percent_left = left.round() as i64;
    if percent_left > LOW_QUOTA_PERCENT {
        return None;
    }
    Some(UsageStatus::LowQuota {
        percent_left,
        resets_at: tightest.resets_at.as_deref().and_then(parse_rfc3339_epoch),
    })
}

/// The chip for a provider: text plus the warn flag (mobile
/// `ProviderUsageChip`: a limit, or a critical quota, uses the warning colors).
pub fn usage_chip(provider: &ModelProvider, now: i64) -> Option<UsageChip> {
    let status = provider_usage_status(provider, now)?;
    Some(match status {
        UsageStatus::Limited { resets_at } => UsageChip {
            text: match resets_at {
                Some(at) => format!("Rate-limited until {}", format_utc(at)),
                None => "Rate-limited".to_owned(),
            },
            warn: true,
        },
        UsageStatus::LowQuota {
            percent_left,
            resets_at,
        } => UsageChip {
            text: match resets_at {
                Some(at) => format!("{percent_left}% left · resets {}", format_utc(at)),
                None => format!("{percent_left}% left"),
            },
            warn: percent_left <= CRITICAL_QUOTA_PERCENT,
        },
    })
}

/// Current time as epoch seconds (the picker's `now`).
pub fn now_epoch_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Parse an RFC 3339 / ISO-8601 offset date-time (`2026-11-07T10:00:00Z`,
/// fractions allowed, `+HH:MM` offsets) to epoch seconds. Mobile
/// `parseInstantOrNull` (OffsetDateTime.parse). None when malformed.
pub fn parse_rfc3339_epoch(text: &str) -> Option<i64> {
    let s = text.trim();
    let b = s.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let num = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = s.get(range)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())
            .flatten()
    };
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut idx = 19;
    if b.get(idx) == Some(&b'.') {
        idx += 1;
        let start = idx;
        while b.get(idx).is_some_and(u8::is_ascii_digit) {
            idx += 1;
        }
        if idx == start {
            return None;
        }
    }
    let offset = match b.get(idx)? {
        b'Z' | b'z' => {
            idx += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            let sign = if *sign == b'-' { -1 } else { 1 };
            if b.get(idx + 3) != Some(&b':') {
                return None;
            }
            let (oh, om) = (num(idx + 1..idx + 3)?, num(idx + 4..idx + 6)?);
            idx += 6;
            sign * (oh * 3600 + om * 60)
        }
        _ => return None,
    };
    if idx != b.len() {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 (proleptic Gregorian; Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `YYYY-MM-DD HH:MM UTC` for an epoch-seconds instant.
pub fn format_utc(epoch: i64) -> String {
    let (year, month, day) = civil_from_days(epoch.div_euclid(86_400));
    let secs = epoch.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        secs / 3600,
        (secs % 3600) / 60
    )
}

/// Mobile `ModelCapabilities.daybreak` on any listed model: the Daybreak
/// switch is offered only when the account's catalog lists the profile for it.
pub fn daybreak_listed(providers: &[ModelProvider]) -> bool {
    providers.iter().any(|provider| {
        provider
            .capabilities
            .as_ref()
            .is_some_and(|map| map.values().any(|caps| caps.daybreak == Some(true)))
    })
}

/// Parse a `config.get` / `config.set` daybreak answer: `{"key", "value"}`
/// where `value` is a JSON boolean (string words are accepted defensively).
/// Anything else is unknown (None), never a guess.
pub fn parse_daybreak_answer(answer: &Value) -> Option<bool> {
    match answer.get("value")? {
        Value::Bool(on) => Some(*on),
        Value::String(word) => match word.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "on" | "yes" => Some(true),
            "false" | "0" | "off" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Mobile `ModelPickerDialog` filter: an optional provider slug (empty =
/// all) and a case-insensitive query. A model shows when the query is blank,
/// or when its provider's name or slug matches (then ALL its models show),
/// or when the model name matches.
pub fn catalog_rows(
    providers: &[ModelProvider],
    provider_filter: &str,
    query: &str,
) -> Vec<CatalogRow> {
    catalog_rows_at(providers, provider_filter, query, now_epoch_secs())
}

/// [`catalog_rows`] at an explicit time (the usage chips are time-dependent).
pub fn catalog_rows_at(
    providers: &[ModelProvider],
    provider_filter: &str,
    query: &str,
    now: i64,
) -> Vec<CatalogRow> {
    let q = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for provider in providers {
        if !provider_filter.is_empty() && provider.slug != provider_filter {
            continue;
        }
        let provider_hit =
            provider.name.to_lowercase().contains(&q) || provider.slug.to_lowercase().contains(&q);
        for model in provider.models.iter().flatten() {
            if !(provider_hit || model.to_lowercase().contains(&q)) {
                continue;
            }
            let caps = provider
                .capabilities
                .as_ref()
                .and_then(|map| map.get(model));
            let chip = usage_chip(provider, now);
            rows.push(CatalogRow {
                provider: provider.slug.clone(),
                provider_name: provider.name.clone(),
                model: model.clone(),
                cues: capability_cues(caps),
                usage_text: chip.as_ref().map(|c| c.text.clone()).unwrap_or_default(),
                usage_level: match chip {
                    Some(UsageChip { warn: true, .. }) => "warn".to_owned(),
                    Some(_) => "info".to_owned(),
                    None => String::new(),
                },
            });
        }
    }
    rows
}

/// `POST api/model/set`, scope `main` (`ModelViewModel.kt:340`), with the
/// confirm-resend flag (`:402`) when `confirm` is set.
pub fn main_request(provider: &str, model: &str, confirm: bool) -> ModelAssignmentRequest {
    ModelAssignmentRequest {
        confirm_expensive_model: if confirm { Some(true) } else { None },
        scope: "main".to_owned(),
        provider: provider.to_owned(),
        model: model.to_owned(),
        base_url: None,
        task: None,
    }
}

/// `POST api/model/set`, scope `auxiliary` for one task (`:478`).
pub fn aux_request(task: &str, provider: &str, model: &str) -> ModelAssignmentRequest {
    ModelAssignmentRequest {
        confirm_expensive_model: None,
        scope: "auxiliary".to_owned(),
        provider: provider.to_owned(),
        model: model.to_owned(),
        base_url: None,
        task: Some(task.to_owned()),
    }
}

/// Reset every aux task to auto (`:518`): the `__reset__` sentinel with
/// REQUIRED empty provider/model strings (they ride the wire as `""`).
pub fn aux_reset_request() -> ModelAssignmentRequest {
    ModelAssignmentRequest {
        confirm_expensive_model: None,
        scope: "auxiliary".to_owned(),
        provider: String::new(),
        model: String::new(),
        base_url: None,
        task: Some(AUX_RESET_TASK.to_owned()),
    }
}

/// Every REST WRITE the section can issue, as data. The engine sends these
/// through the typed client; `smoke_check` asserts method, path and body
/// without a socket.
#[derive(Debug, Clone, PartialEq)]
pub enum WriteCall {
    /// `POST api/model/set` (main, main+confirm, aux, aux reset-all).
    Assignment(ModelAssignmentRequest),
    /// `PUT api/model/moa` — the whole config round-trips.
    SaveMoa(MoaConfigResponse),
    /// `PUT api/profiles/{name}/model` (`ModelViewModel.kt:627`).
    ProfileModel {
        profile: String,
        body: UpdateProfileModelRequest,
    },
}

impl WriteCall {
    /// `(HTTP method, path)` exactly as the typed client sends them.
    pub fn method_path(&self) -> (&'static str, String) {
        match self {
            WriteCall::Assignment(_) => ("POST", "api/model/set".to_owned()),
            WriteCall::SaveMoa(_) => ("PUT", "api/model/moa".to_owned()),
            WriteCall::ProfileModel { profile, .. } => {
                ("PUT", format!("api/profiles/{profile}/model"))
            }
        }
    }

    /// The JSON body, serialized by the same proto structs the client uses
    /// (kotlinx `encodeDefaults = false` parity lives in those types).
    pub fn body(&self) -> Value {
        let value = match self {
            WriteCall::Assignment(req) => serde_json::to_value(req),
            WriteCall::SaveMoa(cfg) => serde_json::to_value(cfg),
            WriteCall::ProfileModel { body, .. } => serde_json::to_value(body),
        };
        value.unwrap_or(Value::Null)
    }
}

/// A MoA slot target inside the selected preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoaSlot {
    Reference(usize),
    Aggregator,
}

/// A model slot as mobile builds it from a picker click (`MoaModelSlot(p, m)`):
/// `enabled` takes the Kotlin default TRUE, reasoning effort stays unset.
pub fn kotlin_slot(provider: &str, model: &str) -> MoaModelSlot {
    MoaModelSlot {
        provider: provider.to_owned(),
        model: model.to_owned(),
        reasoning_effort: None,
        enabled: true,
    }
}

/// A preset with the Kotlin defaults filled in (`loud`, 4096, enabled).
/// `Default::default()` would leave them zeroed, so every built preset goes
/// through here.
pub fn kotlin_preset(
    aggregator: MoaModelSlot,
    reference_models: Vec<MoaModelSlot>,
) -> MoaConfigPreset {
    MoaConfigPreset {
        reference_models,
        aggregator,
        reference_temperature: None,
        aggregator_temperature: None,
        reference_timeout: None,
        degraded_reference_policy: "loud".to_owned(),
        fanout: None,
        max_tokens: 4096,
        enabled: true,
    }
}

/// A whole config with the Kotlin defaults at the top level too.
pub fn kotlin_moa_config(
    default_preset: &str,
    presets: BTreeMap<String, MoaConfigPreset>,
) -> MoaConfigResponse {
    MoaConfigResponse {
        default_preset: default_preset.to_owned(),
        active_preset: String::new(),
        presets,
        reference_models: Vec::new(),
        aggregator: MoaModelSlot::kotlin_default(),
        reference_temperature: None,
        aggregator_temperature: None,
        reference_timeout: None,
        degraded_reference_policy: "loud".to_owned(),
        fanout: None,
        max_tokens: 4096,
        enabled: true,
    }
}

/// The preset names in key order (the BTreeMap order; mobile keeps JSON
/// insertion order — a deterministic desktop delta, protocol-notes).
pub fn moa_preset_names(cfg: &MoaConfigResponse) -> Vec<String> {
    cfg.presets.keys().cloned().collect()
}

/// The seed for a new preset (mobile `MoaConfigDialog` onAddPreset): a copy
/// of the currently selected preset, else a preset built from the top-level
/// config fields (`reference_timeout` and `fanout` are not carried over).
pub fn seed_for_new_preset(
    cfg: &MoaConfigResponse,
    selected: Option<&MoaConfigPreset>,
) -> MoaConfigPreset {
    match selected {
        Some(preset) => preset.clone(),
        None => MoaConfigPreset {
            reference_temperature: cfg.reference_temperature,
            aggregator_temperature: cfg.aggregator_temperature,
            max_tokens: cfg.max_tokens,
            ..kotlin_preset(cfg.aggregator.clone(), cfg.reference_models.clone())
        },
    }
}

/// Add a preset (mobile `onAddPreset`): trimmed non-blank unique name; the
/// default preset is set to it only when none was set.
pub fn moa_add_preset(
    cfg: &mut MoaConfigResponse,
    name: &str,
    seed: MoaConfigPreset,
) -> Result<String, String> {
    let name = name.trim();
    if blank(name) {
        return Err("Preset name is required".to_owned());
    }
    if cfg.presets.contains_key(name) {
        return Err(format!("Preset '{name}' already exists"));
    }
    cfg.presets.insert(name.to_owned(), seed);
    if blank(&cfg.default_preset) {
        cfg.default_preset = name.to_owned();
    }
    Ok(name.to_owned())
}

/// Delete a preset (mobile `onDeletePreset`): refused when it is the last
/// one; the default moves to the first remaining preset when it was the
/// deleted one. Returns the newly selected preset name.
pub fn moa_delete_preset(cfg: &mut MoaConfigResponse, name: &str) -> Result<String, String> {
    if cfg.presets.len() <= 1 {
        return Err("At least one MoA preset must remain".to_owned());
    }
    if cfg.presets.remove(name).is_none() {
        return Err(format!("No MoA preset named '{name}'"));
    }
    let next = cfg.presets.keys().next().cloned().unwrap_or_default();
    if cfg.default_preset == name {
        cfg.default_preset = next.clone();
    }
    Ok(next)
}

/// Set the default preset (mobile `onSetDefault`).
pub fn moa_set_default(cfg: &mut MoaConfigResponse, name: &str) -> Result<(), String> {
    if !cfg.presets.contains_key(name) {
        return Err(format!("No MoA preset named '{name}'"));
    }
    cfg.default_preset = name.to_owned();
    Ok(())
}

/// Append a reference slot that copies the aggregator (mobile
/// `onAddReference`).
pub fn moa_add_reference(preset: &mut MoaConfigPreset) {
    preset.reference_models.push(preset.aggregator.clone());
}

/// Remove one reference slot (mobile `onRemoveReference`): refused when it
/// is the last reference.
pub fn moa_remove_reference(preset: &mut MoaConfigPreset, index: usize) -> Result<(), String> {
    if preset.reference_models.len() <= 1 {
        return Err("A MoA preset needs at least one reference model".to_owned());
    }
    if index >= preset.reference_models.len() {
        return Err(format!("No reference slot #{}", index + 1));
    }
    preset.reference_models.remove(index);
    Ok(())
}

/// Replace one slot with a picker choice (mobile `MoaSlotPicker` onSlotSelected).
pub fn moa_set_slot(
    preset: &mut MoaConfigPreset,
    slot: MoaSlot,
    provider: &str,
    model: &str,
) -> Result<(), String> {
    let new_slot = kotlin_slot(provider, model);
    match slot {
        MoaSlot::Aggregator => preset.aggregator = new_slot,
        MoaSlot::Reference(index) => match preset.reference_models.get_mut(index) {
            Some(existing) => *existing = new_slot,
            None => return Err(format!("No reference slot #{}", index + 1)),
        },
    }
    Ok(())
}

/// Parse an optional temperature/timeout. Blank = unset (`None`, the
/// provider default). Anything else must be a finite number.
pub fn parse_optional_f64(text: &str) -> Result<Option<f64>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    match t.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(Some(v)),
        _ => Err(format!("'{t}' is not a number")),
    }
}

/// Parse `max_tokens`: a whole number above zero (no upper bound is pinned
/// by the contract, so none is invented here).
pub fn parse_max_tokens(text: &str) -> Result<i64, String> {
    let t = text.trim();
    match t.parse::<i64>() {
        Ok(v) if v > 0 => Ok(v),
        _ => Err(format!(
            "max tokens must be a positive whole number, got '{t}'"
        )),
    }
}

/// Apply one preset-level field edit. Invalid numeric text is refused and the
/// preset is left untouched (the editor keeps the text, the draft stays valid).
/// A blank policy resets to the Kotlin default `loud`; a blank fanout is unset.
pub fn moa_set_field(preset: &mut MoaConfigPreset, field: &str, text: &str) -> Result<(), String> {
    match field {
        "reference_temperature" => preset.reference_temperature = parse_optional_f64(text)?,
        "aggregator_temperature" => preset.aggregator_temperature = parse_optional_f64(text)?,
        "reference_timeout" => preset.reference_timeout = parse_optional_f64(text)?,
        "max_tokens" => preset.max_tokens = parse_max_tokens(text)?,
        "degraded_reference_policy" => {
            preset.degraded_reference_policy = if blank(text) {
                "loud".to_owned()
            } else {
                text.trim().to_owned()
            };
        }
        "fanout" => {
            preset.fanout = if blank(text) {
                None
            } else {
                Some(text.trim().to_owned())
            };
        }
        other => return Err(format!("unknown MoA field '{other}'")),
    }
    Ok(())
}

/// The picker's target (the explicit state the QML arrows point at).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerTarget {
    Main,
    Profile,
    Auxiliary(String),
    MoaReference(usize),
    MoaAggregator,
}

impl PickerTarget {
    /// Parse the QML-facing key: `main`, `profile`, `aux:<task>` (a known
    /// task only), `moa-ref:<index>`, `moa-agg`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "main" => Some(Self::Main),
            "profile" => Some(Self::Profile),
            "moa-agg" => Some(Self::MoaAggregator),
            _ => {
                if let Some(task) = raw.strip_prefix("aux:") {
                    AUX_TASKS
                        .iter()
                        .any(|t| t.key == task)
                        .then(|| Self::Auxiliary(task.to_owned()))
                } else if let Some(index) = raw.strip_prefix("moa-ref:") {
                    index.parse::<usize>().ok().map(Self::MoaReference)
                } else {
                    None
                }
            }
        }
    }

    /// The key a snapshot carries back to QML (round-trips through `parse`).
    pub fn key(&self) -> String {
        match self {
            Self::Main => "main".to_owned(),
            Self::Profile => "profile".to_owned(),
            Self::Auxiliary(task) => format!("aux:{task}"),
            Self::MoaReference(index) => format!("moa-ref:{index}"),
            Self::MoaAggregator => "moa-agg".to_owned(),
        }
    }

    /// The human label shown above the picker.
    pub fn label(&self) -> String {
        match self {
            Self::Main => "Main model".to_owned(),
            Self::Profile => "Worker profile model".to_owned(),
            Self::Auxiliary(task) => {
                let label = AUX_TASKS
                    .iter()
                    .find(|t| t.key == task)
                    .map_or(task.as_str(), |t| t.label);
                format!("Auxiliary: {label}")
            }
            Self::MoaReference(index) => format!("MoA reference #{}", index + 1),
            Self::MoaAggregator => "MoA aggregator".to_owned(),
        }
    }
}

/// Mobile `shortModelName` (ModelScreen.kt:933): the last `/` segment.
pub fn short_model_name(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

fn fmt_tokens(value: Option<i64>) -> String {
    match value {
        None => "unknown".to_owned(),
        Some(0) => "unset".to_owned(),
        Some(n) if n >= 1000 => format!("{}K", n / 1000),
        Some(n) => n.to_string(),
    }
}

fn fmt_opt_f64(value: Option<f64>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

fn slot_label(slot: &MoaModelSlot) -> String {
    format!("{} · {}", slot.provider, slot.model)
}

// ── Rendered snapshot ────────────────────────────────────────────────────────

/// Everything the Model bridge renders, in one type.
#[derive(Debug, Clone, Default)]
pub struct ModelSnapshot {
    // ── active model info (card step 3) ──
    pub info_model: String,
    pub info_context: String,
    pub info_capabilities: String,
    // ── worker profile + main model ──
    pub profile_name: String,
    pub profile_model: String,
    pub main_line: String,
    pub main_provider: String,
    pub main_model: String,
    // ── auxiliary (six fixed rows, mobile AUX_TASKS order) ──
    pub aux_keys: Vec<String>,
    pub aux_labels: Vec<String>,
    pub aux_hints: Vec<String>,
    pub aux_values: Vec<String>,
    pub aux_auto: Vec<bool>,
    pub aux_summary: String,
    // ── MoA: summary from the SAVED config, editor from the DRAFT ──
    pub moa_present: bool,
    pub moa_summary: String,
    pub moa_dirty: bool,
    pub moa_presets: Vec<String>,
    pub moa_selected: String,
    pub moa_default: String,
    pub moa_enabled: bool,
    pub moa_ref_rows: Vec<String>,
    pub moa_aggregator: String,
    pub moa_reference_temperature: String,
    pub moa_aggregator_temperature: String,
    pub moa_reference_timeout: String,
    pub moa_max_tokens: String,
    pub moa_degraded_policy: String,
    pub moa_fanout: String,
    // ── catalog + picker ──
    pub provider_slugs: Vec<String>,
    pub provider_names: Vec<String>,
    pub picker_target_key: String,
    pub picker_target_label: String,
    pub picker_provider: String,
    pub picker_query: String,
    pub picker_rows: Vec<CatalogRow>,
    pub confirm_required: bool,
    /// Daybreak (#420): the catalog lists the profile for it (show the switch),
    /// and the profile's current value from `config.get`.
    pub daybreak_listed: bool,
    pub daybreak_enabled: bool,
    pub confirm_message: String,
    // ── flags, errors, pump proof ──
    pub loading: bool,
    pub catalog_loading: bool,
    pub busy: bool,
    pub error: String,
    pub error_auth_stale: bool,
    pub toast: String,
    pub refresh_seq: u64,
    /// The most recent write issued as `"METHOD path"` (no bodies, no
    /// secrets) — the smoke's exact-call proof.
    pub last_write_call: String,
}

// ── Engine ops (bridge → engine) ─────────────────────────────────────────────

#[derive(Debug)]
pub enum ModelOp {
    /// Attach to a saved connection profile (empty id = the selected one).
    Activate {
        profile_id: String,
    },
    /// Full load (screen visit / manual refresh). `force_catalog` refetches
    /// the provider catalog (mobile `loadAll(refresh = true)`).
    Load {
        force_catalog: bool,
    },
    /// Point the picker at a target (`PickerTarget::parse` key).
    OpenPicker {
        target: String,
    },
    /// Back to the default `profile` target.
    ClosePicker,
    SetPickerProvider {
        slug: String,
    },
    SetPickerQuery {
        query: String,
    },
    /// A catalog click: dispatch on the current picker target.
    Pick {
        provider: String,
        model: String,
    },
    /// Resend the expensive main-model assignment with the confirm flag.
    ConfirmExpensive,
    DismissExpensive,
    /// Reset all aux tasks to auto.
    ResetAux,
    MoaSelectPreset {
        name: String,
    },
    MoaSetDefault,
    MoaAddPreset {
        name: String,
    },
    MoaDeletePreset,
    MoaSetEnabled {
        enabled: bool,
    },
    MoaAddReference,
    MoaRemoveReference {
        index: usize,
    },
    /// Preset field edit: `reference_temperature`, `aggregator_temperature`,
    /// `reference_timeout`, `max_tokens`, `degraded_reference_policy`, `fanout`.
    MoaSetField {
        field: String,
        text: String,
    },
    /// Throw the draft away (back to the saved config).
    MoaDiscard,
    /// PUT the whole config.
    MoaSave,
    /// Daybreak switch (`config.set` key `daybreak`, profile-wide).
    SetDaybreak {
        on: bool,
    },
}

#[derive(Default)]
pub struct ModelEngineConfig {
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct ModelEngine {
    rx: Arc<Mutex<mpsc::Receiver<ModelSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<ModelOp>,
    _rt: Runtime,
}

impl ModelEngine {
    pub fn with_config(cfg: ModelEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the model engine");
        // Hermetic --selftest: no engine task (config/logs parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask::new(cfg, ops_rx, snapshot_tx);
            rt.spawn(task.run());
        }
        ModelEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<ModelSnapshot>>> {
        self.rx.clone()
    }

    fn send(&self, op: ModelOp) {
        let _ = self.ops.send(op);
    }

    pub fn activate(&self, profile_id: &str) {
        self.send(ModelOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn load(&self, force_catalog: bool) {
        self.send(ModelOp::Load { force_catalog });
    }

    pub fn open_picker(&self, target: &str) {
        self.send(ModelOp::OpenPicker {
            target: target.to_owned(),
        });
    }

    pub fn close_picker(&self) {
        self.send(ModelOp::ClosePicker);
    }

    pub fn set_picker_provider(&self, slug: &str) {
        self.send(ModelOp::SetPickerProvider {
            slug: slug.to_owned(),
        });
    }

    pub fn set_picker_query(&self, query: &str) {
        self.send(ModelOp::SetPickerQuery {
            query: query.to_owned(),
        });
    }

    pub fn pick(&self, provider: &str, model: &str) {
        self.send(ModelOp::Pick {
            provider: provider.to_owned(),
            model: model.to_owned(),
        });
    }

    pub fn confirm_expensive(&self) {
        self.send(ModelOp::ConfirmExpensive);
    }

    pub fn dismiss_expensive(&self) {
        self.send(ModelOp::DismissExpensive);
    }

    pub fn reset_aux(&self) {
        self.send(ModelOp::ResetAux);
    }

    pub fn moa_select_preset(&self, name: &str) {
        self.send(ModelOp::MoaSelectPreset {
            name: name.to_owned(),
        });
    }

    pub fn moa_set_default(&self) {
        self.send(ModelOp::MoaSetDefault);
    }

    pub fn moa_add_preset(&self, name: &str) {
        self.send(ModelOp::MoaAddPreset {
            name: name.to_owned(),
        });
    }

    pub fn moa_delete_preset(&self) {
        self.send(ModelOp::MoaDeletePreset);
    }

    pub fn moa_set_enabled(&self, enabled: bool) {
        self.send(ModelOp::MoaSetEnabled { enabled });
    }

    pub fn moa_add_reference(&self) {
        self.send(ModelOp::MoaAddReference);
    }

    pub fn moa_remove_reference(&self, index: usize) {
        self.send(ModelOp::MoaRemoveReference { index });
    }

    pub fn moa_set_field(&self, field: &str, text: &str) {
        self.send(ModelOp::MoaSetField {
            field: field.to_owned(),
            text: text.to_owned(),
        });
    }

    pub fn moa_discard(&self) {
        self.send(ModelOp::MoaDiscard);
    }

    pub fn moa_save(&self) {
        self.send(ModelOp::MoaSave);
    }

    pub fn set_daybreak(&self, on: bool) {
        self.send(ModelOp::SetDaybreak { on });
    }

    /// --settingssmoke only: canned fixture REST, in-memory (no sockets).
    pub fn start_fixture(&self) {
        self.send(ModelOp::Activate {
            profile_id: FIXTURE_SENTINEL.to_owned(),
        });
    }
}

/// Activation id the fixture arms with (never a real profile id).
const FIXTURE_SENTINEL: &str = "__fixture__";

/// The engine task; mutates loop-owned state serially through the inbox.
struct EngineTask {
    fixture: bool,
    cfg: ModelEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<ModelOp>,
    snapshot_tx: mpsc::Sender<ModelSnapshot>,
    profiles: Option<ProfileStore>,
    rest: Option<RestClient>,
    wired_profile_id: Option<String>,
    /// The gateway WS for Daybreak (same profile and secrets as REST).
    ws: Option<WsClient>,
    /// The profile's confirmed `daybreak` value (`config.get` / `config.set`).
    daybreak_enabled: bool,
    // ── loaded state ──
    providers: Vec<ModelProvider>,
    info: Option<ModelInfoResponse>,
    active_profile: String,
    profile_row: Option<ProfileInfo>,
    main: MainModelAssignment,
    aux: Vec<AuxiliaryTaskAssignment>,
    moa_saved: Option<MoaConfigResponse>,
    moa_draft: Option<MoaConfigResponse>,
    moa_selected: String,
    // ── picker + confirm ──
    picker_target: PickerTarget,
    picker_provider: String,
    picker_query: String,
    pending_confirm: Option<(String, String)>,
    confirm_message: String,
    // ── flags ──
    loaded: bool,
    loading: bool,
    catalog_loading: bool,
    busy: bool,
    error: String,
    error_auth_stale: bool,
    toast: String,
    refresh_seq: u64,
    last_write_call: String,
    dirty: bool,
}

impl EngineTask {
    fn new(
        cfg: ModelEngineConfig,
        inbox: tio_mpsc::UnboundedReceiver<ModelOp>,
        snapshot_tx: mpsc::Sender<ModelSnapshot>,
    ) -> Self {
        EngineTask {
            fixture: false,
            cfg,
            inbox,
            snapshot_tx,
            profiles: None,
            rest: None,
            wired_profile_id: None,
            ws: None,
            daybreak_enabled: false,
            providers: Vec::new(),
            info: None,
            active_profile: String::new(),
            profile_row: None,
            main: MainModelAssignment::default(),
            aux: Vec::new(),
            moa_saved: None,
            moa_draft: None,
            moa_selected: String::new(),
            picker_target: PickerTarget::Profile,
            picker_provider: String::new(),
            picker_query: String::new(),
            pending_confirm: None,
            confirm_message: String::new(),
            loaded: false,
            loading: false,
            catalog_loading: false,
            busy: false,
            error: String::new(),
            error_auth_stale: false,
            toast: String::new(),
            refresh_seq: 0,
            last_write_call: String::new(),
            dirty: true,
        }
    }

    async fn run(mut self) {
        while let Some(op) = self.inbox.recv().await {
            self.handle_op(op).await;
            self.flush();
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let _ = self.snapshot_tx.send(self.snapshot());
    }

    fn rest_ref(&self) -> Result<&RestClient, RestError> {
        self.rest.as_ref().ok_or_else(|| RestError::Connection {
            message: "not connected".into(),
        })
    }

    /// Record a failure: typed auth-expiry keeps the re-login copy, anything
    /// else reads `"<prefix>: <error>"`. The first error of an action wins.
    fn fail(&mut self, prefix: &str, err: &RestError) {
        if let RestError::AuthExpired { .. } = err {
            self.error = AUTH_STALE_MESSAGE.to_owned();
            self.error_auth_stale = true;
        } else {
            self.error = format!("{prefix}: {err}");
            self.error_auth_stale = false;
        }
        self.mark_dirty();
    }

    fn moa_is_dirty(&self) -> bool {
        self.moa_draft != self.moa_saved
    }

    /// Keep `moa_selected` pointing at a real preset of the draft.
    fn ensure_selected_preset(&mut self) {
        let Some(draft) = self.moa_draft.as_ref() else {
            self.moa_selected.clear();
            return;
        };
        if draft.presets.contains_key(&self.moa_selected) {
            return;
        }
        self.moa_selected = if draft.presets.contains_key(&draft.default_preset) {
            draft.default_preset.clone()
        } else {
            draft.presets.keys().next().cloned().unwrap_or_default()
        };
    }

    fn selected_preset(&self) -> Option<&MoaConfigPreset> {
        self.moa_draft
            .as_ref()
            .and_then(|draft| draft.presets.get(&self.moa_selected))
    }

    async fn handle_op(&mut self, op: ModelOp) {
        match op {
            ModelOp::Activate { profile_id } => self.op_activate(profile_id).await,
            ModelOp::Load { force_catalog } => self.op_load(force_catalog).await,
            ModelOp::OpenPicker { target } => self.op_open_picker(&target),
            ModelOp::ClosePicker => {
                self.picker_target = PickerTarget::Profile;
                self.mark_dirty();
            }
            ModelOp::SetPickerProvider { slug } => {
                self.picker_provider = slug;
                self.mark_dirty();
            }
            ModelOp::SetPickerQuery { query } => {
                self.picker_query = query;
                self.mark_dirty();
            }
            ModelOp::Pick { provider, model } => self.op_pick(provider, model).await,
            ModelOp::ConfirmExpensive => {
                if let Some((provider, model)) = self.pending_confirm.take() {
                    self.confirm_message.clear();
                    self.op_set_main(provider, model, true).await;
                }
                self.mark_dirty();
            }
            ModelOp::DismissExpensive => {
                self.pending_confirm = None;
                self.confirm_message.clear();
                self.mark_dirty();
            }
            ModelOp::ResetAux => self.op_reset_aux().await,
            ModelOp::MoaSelectPreset { name } => {
                if self.selected_preset_name_exists(&name) {
                    self.moa_selected = name;
                }
                self.mark_dirty();
            }
            ModelOp::MoaSetDefault => {
                self.moa_edit(|cfg, selected| {
                    moa_set_default(cfg, selected)?;
                    Ok(())
                });
            }
            ModelOp::MoaAddPreset { name } => self.op_moa_add_preset(&name),
            ModelOp::MoaDeletePreset => {
                let selected = self.moa_selected.clone();
                let mut next = None;
                self.moa_edit(|cfg, _| {
                    next = Some(moa_delete_preset(cfg, &selected)?);
                    Ok(())
                });
                if let Some(next) = next {
                    self.moa_selected = next;
                }
            }
            ModelOp::MoaSetEnabled { enabled } => {
                self.moa_edit_preset(|preset| {
                    preset.enabled = enabled;
                    Ok(())
                });
            }
            ModelOp::MoaAddReference => {
                self.moa_edit_preset(|preset| {
                    moa_add_reference(preset);
                    Ok(())
                });
            }
            ModelOp::MoaRemoveReference { index } => {
                self.moa_edit_preset(|preset| moa_remove_reference(preset, index));
            }
            ModelOp::MoaSetField { field, text } => {
                self.moa_edit_preset(|preset| moa_set_field(preset, &field, &text));
            }
            ModelOp::MoaDiscard => {
                self.moa_draft = self.moa_saved.clone();
                self.moa_selected.clear();
                self.ensure_selected_preset();
                self.error.clear();
                self.mark_dirty();
            }
            ModelOp::MoaSave => self.op_moa_save().await,
            ModelOp::SetDaybreak { on } => self.op_set_daybreak(on).await,
        }
    }

    fn selected_preset_name_exists(&self, name: &str) -> bool {
        self.moa_draft
            .as_ref()
            .is_some_and(|draft| draft.presets.contains_key(name))
    }

    /// Run a draft edit against the whole config; a failure surfaces inline
    /// and leaves the draft as it was.
    fn moa_edit(&mut self, edit: impl FnOnce(&mut MoaConfigResponse, &str) -> Result<(), String>) {
        let selected = self.moa_selected.clone();
        let Some(draft) = self.moa_draft.as_mut() else {
            self.error = "MoA config is not loaded yet.".to_owned();
            self.mark_dirty();
            return;
        };
        let mut trial = draft.clone();
        match edit(&mut trial, &selected) {
            Ok(()) => {
                *draft = trial;
                self.error.clear();
            }
            Err(message) => self.error = message,
        }
        self.ensure_selected_preset();
        self.mark_dirty();
    }

    /// Run a draft edit against the selected preset.
    fn moa_edit_preset(&mut self, edit: impl FnOnce(&mut MoaConfigPreset) -> Result<(), String>) {
        self.moa_edit(|cfg, selected| match cfg.presets.get_mut(selected) {
            Some(preset) => edit(preset),
            None => Err("No MoA preset is selected".to_owned()),
        });
    }

    fn op_moa_add_preset(&mut self, name: &str) {
        let seed = {
            let selected = self.selected_preset().cloned();
            match self.moa_draft.as_ref() {
                Some(cfg) => seed_for_new_preset(cfg, selected.as_ref()),
                None => {
                    self.error = "MoA config is not loaded yet.".to_owned();
                    self.mark_dirty();
                    return;
                }
            }
        };
        let mut added = None;
        self.moa_edit(|cfg, _| {
            added = Some(moa_add_preset(cfg, name, seed)?);
            Ok(())
        });
        if let Some(added) = added {
            self.moa_selected = added;
            self.mark_dirty();
        }
    }

    fn op_open_picker(&mut self, raw: &str) {
        let Some(target) = PickerTarget::parse(raw) else {
            self.error = format!("Unknown model picker target '{raw}'");
            self.mark_dirty();
            return;
        };
        // MoA targets need a loaded draft and, for a reference, a real slot.
        let slot_count = self.selected_preset().map(|p| p.reference_models.len());
        let problem = match (&target, slot_count) {
            (PickerTarget::MoaReference(_) | PickerTarget::MoaAggregator, None) => {
                Some("MoA config is not loaded yet.".to_owned())
            }
            (PickerTarget::MoaReference(index), Some(count)) if *index >= count => {
                Some(format!("No reference slot #{}", index + 1))
            }
            _ => None,
        };
        if let Some(problem) = problem {
            self.error = problem;
            self.mark_dirty();
            return;
        }
        self.error.clear();
        self.picker_target = target;
        self.mark_dirty();
    }

    async fn op_pick(&mut self, provider: String, model: String) {
        if blank(&provider) || blank(&model) {
            self.error = "Pick a provider and a model.".to_owned();
            self.mark_dirty();
            return;
        }
        match self.picker_target.clone() {
            PickerTarget::Main => self.op_set_main(provider, model, false).await,
            PickerTarget::Profile => self.op_set_profile(provider, model).await,
            PickerTarget::Auxiliary(task) => self.op_set_aux(task, provider, model).await,
            PickerTarget::MoaReference(index) => {
                self.moa_pick_slot(MoaSlot::Reference(index), &provider, &model)
            }
            PickerTarget::MoaAggregator => {
                self.moa_pick_slot(MoaSlot::Aggregator, &provider, &model)
            }
        }
    }

    fn moa_pick_slot(&mut self, slot: MoaSlot, provider: &str, model: &str) {
        self.moa_edit_preset(|preset| moa_set_slot(preset, slot, provider, model));
        if self.error.is_empty() {
            self.picker_target = PickerTarget::Profile;
        }
        self.mark_dirty();
    }

    // ── activation (config.rs op_activate, verbatim shape) ────────────────

    async fn op_activate(&mut self, profile_id: String) {
        if profile_id == FIXTURE_SENTINEL {
            self.start_fixture();
            return;
        }
        if self.fixture {
            self.mark_dirty();
            return;
        }
        if self.rest.is_some() && self.wired_profile_id.as_deref() == Some(profile_id.as_str()) {
            self.mark_dirty();
            return;
        }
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
            self.mark_dirty();
            return;
        };
        let secrets = profiles.secrets_for(&profile.id);
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        let client = match profile.auth_mode {
            ProfileAuthMode::Ticket => {
                match secrets.session_cookie.filter(|c| !c.trim().is_empty()) {
                    Some(cookie) => {
                        let rest = RestClient::builder(endpoint)
                            .auth_mode(AuthMode::Basic {
                                username: String::new(),
                                password: String::new(),
                            })
                            .build();
                        match rest {
                            Ok(rest) => {
                                rest.set_session_cookie(Some(cookie.as_str()));
                                rest
                            }
                            Err(e) => {
                                self.fail_activate(format!("rest client unavailable: {e}"));
                                return;
                            }
                        }
                    }
                    None => {
                        self.error = "gated profile has no session cookie — sign in again".into();
                        self.error_auth_stale = true;
                        self.mark_dirty();
                        return;
                    }
                }
            }
            ProfileAuthMode::Token => {
                let token = match RestClient::builder(endpoint.clone()).build() {
                    Ok(minter) => match minter.refresh_spa_token().await {
                        Ok(token) => token,
                        Err(_) => secrets.token.unwrap_or_default(),
                    },
                    Err(_) => secrets.token.unwrap_or_default(),
                };
                if token.trim().is_empty() {
                    self.error = AUTH_STALE_MESSAGE.to_owned();
                    self.error_auth_stale = true;
                    self.mark_dirty();
                    return;
                }
                match RestClient::builder(endpoint)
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
        self.rest = Some(client);
        self.wire_ws(&profile.id).await;
        self.wired_profile_id = Some(profile.id);
        self.error = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    fn fail_activate(&mut self, reason: String) {
        self.error = reason;
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    // ── reads (fixture-aware; every read is a GET) ───────────────────────

    async fn fetch_info(&self) -> Result<ModelInfoResponse, RestError> {
        if self.fixture {
            return Ok(fixture_info());
        }
        self.rest_ref()?.get_model_info(None).await
    }

    async fn fetch_options(&self, refresh: bool) -> Result<ModelOptionsResponse, RestError> {
        if self.fixture {
            return Ok(fixture_options());
        }
        self.rest_ref()?.get_model_options(refresh, false).await
    }

    async fn fetch_moa(&self) -> Result<MoaConfigResponse, RestError> {
        if self.fixture {
            return Ok(fixture_moa());
        }
        self.rest_ref()?.get_moa_models().await
    }

    async fn fetch_aux(&self) -> Result<AuxiliaryModelsResponse, RestError> {
        if self.fixture {
            return Ok(fixture_aux());
        }
        self.rest_ref()?.get_auxiliary_models().await
    }

    async fn fetch_profiles(&self) -> Result<ProfilesResponse, RestError> {
        if self.fixture {
            return Ok(fixture_profiles());
        }
        self.rest_ref()?.get_profiles().await
    }

    /// The profile THIS device is scoped to (mobile #1764): a device-local
    /// pick for the wired connection wins; the server's sticky active profile
    /// is only the fallback for a device that never picked one.
    async fn fetch_active_profile(&self) -> Result<ActiveProfileResponse, RestError> {
        if self.fixture {
            return Ok(fixture_active_profile());
        }
        if self.wired_profile_id.is_some()
            && let Some(name) = self.device_active_profile()
        {
            return Ok(ActiveProfileResponse {
                active: name,
                current: None,
            });
        }
        self.rest_ref()?.get_active_profile().await
    }

    /// Device-local active profile for the wired connection, if the device set one.
    fn device_active_profile(&self) -> Option<String> {
        let opened = match &self.cfg.profiles_dir {
            Some(dir) => DevicePrefs::open(dir),
            None => DevicePrefs::open_default(),
        };
        opened
            .ok()?
            .active_profile(self.wired_profile_id.as_deref())
    }

    /// The main + aux + profile re-list every action ends with (mobile
    /// `loadQuick`). A failed aux read clears the rows (mobile parity) and
    /// surfaces the error; a failed profile read keeps the last row.
    async fn reload_quick(&mut self) {
        match self.fetch_active_profile().await {
            Ok(active) => self.active_profile = active.active,
            Err(e) => self.fail("Failed to fetch active profile", &e),
        }
        if !self.active_profile.is_empty() {
            let active = self.active_profile.clone();
            match self.fetch_profiles().await {
                Ok(profiles) => {
                    let row = profiles.profiles.into_iter().find(|p| p.name == active);
                    if row.is_some() {
                        self.profile_row = row;
                    }
                }
                Err(e) => self.fail("Failed to load profiles", &e),
            }
        }
        match self.fetch_aux().await {
            Ok(aux) => {
                self.main = aux.main;
                self.aux = aux.tasks;
            }
            Err(e) => {
                self.main = MainModelAssignment::default();
                self.aux = Vec::new();
                self.fail("Failed to load auxiliary models", &e);
            }
        }
        self.mark_dirty();
    }

    /// The full load (mobile `loadAll`): profile, profiles, aux, moa, info,
    /// then the catalog. Reads only — no write call can run from here.
    async fn op_load(&mut self, force_catalog: bool) {
        if self.rest.is_none() && !self.fixture {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.mark_dirty();
            return;
        }
        self.error.clear();
        self.error_auth_stale = false;
        self.loading = !self.loaded;
        self.catalog_loading = true;
        self.mark_dirty();

        self.reload_quick().await;

        match self.fetch_moa().await {
            Ok(cfg) => self.apply_moa_loaded(cfg),
            Err(e) => self.fail("Failed to load MoA config", &e),
        }
        // Info only enriches capabilities (mobile renders nothing from it),
        // so a failed info read leaves the header blank rather than erroring.
        self.info = self.fetch_info().await.ok();
        match self.fetch_options(force_catalog).await {
            Ok(options) => self.providers = options.providers,
            Err(e) => self.fail("Failed to load model options", &e),
        }
        if daybreak_listed(&self.providers) {
            self.sync_daybreak().await;
        }

        self.loaded = true;
        self.loading = false;
        self.catalog_loading = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    /// The gateway WS for Daybreak, wired from the same profile as the REST
    /// client (the analytics lane's wiring). Replaces any earlier socket; a
    /// wiring failure leaves Daybreak unavailable, never the picker.
    async fn wire_ws(&mut self, profile_id: &str) {
        if let Some(old) = self.ws.take() {
            old.disconnect(true);
        }
        self.daybreak_enabled = false;
        let Some(profiles) = self.profiles.as_ref() else {
            return;
        };
        if let Ok(wired) = crate::analytics::wire_rest(profiles, profile_id).await {
            let ws = WsClient::spawn_boxed(wired.ws, wired.credential);
            ws.connect();
            self.ws = Some(ws);
        }
    }

    /// Read the profile's Daybreak value. An unknown answer or a failed read
    /// keeps the last confirmed value (no fallback write).
    async fn sync_daybreak(&mut self) {
        let Some(ws) = self.ws.clone() else {
            return;
        };
        let params = serde_json::to_value(ConfigGetParams {
            key: DAYBREAK_KEY.into(),
            session_id: None,
            cwd: None,
        })
        .unwrap_or(Value::Null);
        if let Ok(answer) = ws
            .call_with_options(CONFIG_GET.name, params, DAYBREAK_TIMEOUT, true)
            .await
            && let Some(on) = parse_daybreak_answer(&answer)
        {
            self.daybreak_enabled = on;
        }
        self.mark_dirty();
    }

    /// Set the profile-wide Daybreak value (`config.set`). Only offered where the
    /// catalog lists Daybreak. A refusal keeps the confirmed value and says why.
    async fn op_set_daybreak(&mut self, on: bool) {
        if !daybreak_listed(&self.providers) {
            return;
        }
        let Some(ws) = self.ws.clone() else {
            self.error = "Daybreak needs a live gateway connection.".to_owned();
            self.mark_dirty();
            return;
        };
        let params = serde_json::to_value(ConfigSetParams {
            key: DAYBREAK_KEY.into(),
            value: on.to_string(),
            session_id: None,
            scope: None,
            confirm_expensive_model: None,
        })
        .unwrap_or(Value::Null);
        match ws
            .call_with_options(CONFIG_SET.name, params, DAYBREAK_TIMEOUT, true)
            .await
        {
            Ok(answer)
                if answer
                    .get("key")
                    .and_then(Value::as_str)
                    .is_none_or(|k| k == DAYBREAK_KEY)
                    && parse_daybreak_answer(&answer).is_some() =>
            {
                self.daybreak_enabled = parse_daybreak_answer(&answer).unwrap_or(false);
                self.error.clear();
            }
            Ok(_) => {
                self.error = "Could not change Daybreak: invalid config.set response".to_owned();
            }
            Err(e) => {
                self.error = format!("Could not change Daybreak: {e}");
            }
        }
        self.mark_dirty();
    }

    /// Replace the saved MoA config. A draft with unsaved edits survives a
    /// background reload (the editor keeps the user's work).
    fn apply_moa_loaded(&mut self, cfg: MoaConfigResponse) {
        let keep_draft = self.moa_draft.is_some() && self.moa_is_dirty();
        self.moa_saved = Some(cfg.clone());
        if !keep_draft {
            self.moa_draft = Some(cfg);
        }
        self.ensure_selected_preset();
    }

    // ── writes (each builds a WriteCall; the fixture records, never persists) ──

    async fn send_assignment(
        &mut self,
        req: &ModelAssignmentRequest,
    ) -> Result<ModelAssignmentResponse, RestError> {
        self.last_write_call = "POST api/model/set".to_owned();
        if self.fixture {
            return Ok(fixture_assignment(req));
        }
        self.rest_ref()?.set_model_assignment(req).await
    }

    async fn op_set_main(&mut self, provider: String, model: String, confirm: bool) {
        self.busy = true;
        self.mark_dirty();
        let req = main_request(&provider, &model, confirm);
        match self.send_assignment(&req).await {
            Ok(resp) => {
                if !confirm && resp.confirm_required == Some(true) {
                    self.confirm_message = resp
                        .confirm_message
                        .filter(|m| !blank(m))
                        .unwrap_or_else(|| "This model is expensive. Continue?".to_owned());
                    self.pending_confirm = Some((provider, model));
                } else {
                    self.pending_confirm = None;
                    self.confirm_message.clear();
                    self.toast = format!("Main model set to {provider} / {model}");
                    self.picker_target = PickerTarget::Profile;
                    self.reload_quick().await;
                }
            }
            Err(e) => self.fail("Failed to set main model", &e),
        }
        self.busy = false;
        self.mark_dirty();
    }

    async fn op_set_aux(&mut self, task: String, provider: String, model: String) {
        self.busy = true;
        self.mark_dirty();
        let req = aux_request(&task, &provider, &model);
        match self.send_assignment(&req).await {
            Ok(_) => {
                self.toast = format!("Aux task '{task}' set to {provider} / {model}");
                self.picker_target = PickerTarget::Profile;
                self.reload_quick().await;
            }
            Err(e) => self.fail("Failed to set aux task", &e),
        }
        self.busy = false;
        self.mark_dirty();
    }

    async fn op_reset_aux(&mut self) {
        self.busy = true;
        self.mark_dirty();
        match self.send_assignment(&aux_reset_request()).await {
            Ok(_) => {
                self.toast = "All auxiliary tasks reset to auto".to_owned();
                self.reload_quick().await;
            }
            Err(e) => self.fail("Failed to reset aux tasks", &e),
        }
        self.busy = false;
        self.mark_dirty();
    }

    async fn op_set_profile(&mut self, provider: String, model: String) {
        if self.active_profile.is_empty() {
            match self.fetch_active_profile().await {
                Ok(active) => self.active_profile = active.active,
                Err(e) => {
                    self.fail("Failed to fetch active profile", &e);
                    return;
                }
            }
        }
        let profile = self.active_profile.clone();
        let body = UpdateProfileModelRequest {
            provider: provider.clone(),
            model: model.clone(),
        };
        let call = WriteCall::ProfileModel {
            profile: profile.clone(),
            body: body.clone(),
        };
        let (method, path) = call.method_path();
        self.last_write_call = format!("{method} {path}");
        let result = if self.fixture {
            Ok(())
        } else {
            match self.rest_ref() {
                Ok(rest) => rest.update_profile_model(&profile, &body).await,
                Err(e) => Err(e),
            }
        };
        match result {
            Ok(()) => {
                self.toast = format!("Successfully set profile model to {model}");
                self.reload_quick().await;
            }
            Err(e) => self.fail("Failed to set profile model", &e),
        }
        self.mark_dirty();
    }

    async fn op_moa_save(&mut self) {
        let Some(draft) = self.moa_draft.clone() else {
            self.error = "MoA config is not loaded yet.".to_owned();
            self.mark_dirty();
            return;
        };
        self.busy = true;
        self.mark_dirty();
        self.last_write_call = "PUT api/model/moa".to_owned();
        let result = if self.fixture {
            Ok(draft)
        } else {
            match self.rest_ref() {
                Ok(rest) => rest.save_moa_models(&draft).await,
                Err(e) => Err(e),
            }
        };
        match result {
            Ok(saved) => {
                self.moa_saved = Some(saved.clone());
                self.moa_draft = Some(saved);
                self.ensure_selected_preset();
                self.error.clear();
                self.toast = "MOA config saved".to_owned();
            }
            Err(e) => self.fail("Failed to save MOA config", &e),
        }
        self.busy = false;
        self.mark_dirty();
    }

    // ── snapshot ─────────────────────────────────────────────────────────

    fn snapshot(&self) -> ModelSnapshot {
        let providers = with_model_info_capabilities(&self.providers, self.info.as_ref());
        let mut snap = ModelSnapshot {
            info_model: "(unavailable)".to_owned(),
            info_context: String::new(),
            info_capabilities: String::new(),
            profile_name: self.active_profile.clone(),
            profile_model: match &self.profile_row {
                Some(row) => format!(
                    "{} · {}",
                    row.provider
                        .as_deref()
                        .filter(|p| !blank(p))
                        .unwrap_or("(unset)"),
                    row.model
                        .as_deref()
                        .filter(|m| !blank(m))
                        .unwrap_or("(unset)"),
                ),
                None => "(unset)".to_owned(),
            },
            main_line: main_label(&self.main),
            main_provider: self.main.provider.clone(),
            main_model: self.main.model.clone(),
            aux_summary: aux_summary(&self.aux),
            ..ModelSnapshot::default()
        };

        if let Some(info) = &self.info {
            snap.info_model = format!(
                "{} · {}",
                info.provider
                    .as_deref()
                    .filter(|p| !blank(p))
                    .unwrap_or("(unknown)"),
                info.model
                    .as_deref()
                    .filter(|m| !blank(m))
                    .unwrap_or("(unknown)"),
            );
            snap.info_context = format!(
                "Effective context: {} (auto {}, config {})",
                fmt_tokens(info.effective_context_length),
                fmt_tokens(info.auto_context_length),
                fmt_tokens(info.config_context_length),
            );
            snap.info_capabilities = capability_cues(info.capabilities.as_ref());
        }

        for task in &AUX_TASKS {
            let row = self.aux.iter().find(|a| a.task == task.key);
            snap.aux_keys.push(task.key.to_owned());
            snap.aux_labels.push(task.label.to_owned());
            snap.aux_hints.push(task.hint.to_owned());
            snap.aux_values.push(aux_value_label(row));
            snap.aux_auto.push(aux_is_auto(row));
        }

        if let Some(saved) = &self.moa_saved {
            snap.moa_present = true;
            snap.moa_summary = format!(
                "{} ref · {}/{}",
                saved.reference_models.len(),
                saved.aggregator.provider,
                short_model_name(&saved.aggregator.model),
            );
        }
        snap.moa_dirty = self.moa_is_dirty();
        if let Some(draft) = &self.moa_draft {
            snap.moa_presets = moa_preset_names(draft);
            snap.moa_selected = self.moa_selected.clone();
            snap.moa_default = draft.default_preset.clone();
            if let Some(preset) = self.selected_preset() {
                snap.moa_enabled = preset.enabled;
                snap.moa_ref_rows = preset.reference_models.iter().map(slot_label).collect();
                snap.moa_aggregator = slot_label(&preset.aggregator);
                snap.moa_reference_temperature = fmt_opt_f64(preset.reference_temperature);
                snap.moa_aggregator_temperature = fmt_opt_f64(preset.aggregator_temperature);
                snap.moa_reference_timeout = fmt_opt_f64(preset.reference_timeout);
                snap.moa_max_tokens = preset.max_tokens.to_string();
                snap.moa_degraded_policy = preset.degraded_reference_policy.clone();
                snap.moa_fanout = preset.fanout.clone().unwrap_or_default();
            }
        }

        snap.provider_slugs = providers.iter().map(|p| p.slug.clone()).collect();
        snap.provider_names = providers.iter().map(|p| p.name.clone()).collect();
        snap.picker_target_key = self.picker_target.key();
        snap.picker_target_label = self.picker_target.label();
        snap.picker_provider = self.picker_provider.clone();
        snap.picker_query = self.picker_query.clone();
        snap.picker_rows = catalog_rows(&providers, &self.picker_provider, &self.picker_query);
        snap.daybreak_listed = daybreak_listed(&providers);
        snap.daybreak_enabled = self.daybreak_enabled;
        snap.confirm_required = self.pending_confirm.is_some();
        snap.confirm_message = self.confirm_message.clone();
        snap.loading = self.loading;
        snap.catalog_loading = self.catalog_loading;
        snap.busy = self.busy;
        snap.error = self.error.clone();
        snap.error_auth_stale = self.error_auth_stale;
        snap.toast = self.toast.clone();
        snap.refresh_seq = self.refresh_seq;
        snap.last_write_call = self.last_write_call.clone();
        snap
    }

    // ── fixture (--settingssmoke: canned, no sockets, no stores) ─────────

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.mark_dirty();
    }
}

// ── The canned fixture surface (deterministic, no sockets) ──────────────────

/// The profile-wide Daybreak config key (mobile `DAYBREAK_CONFIG_KEY`).
const DAYBREAK_KEY: &str = "daybreak";
/// Daybreak reads and writes are small config calls, not turns.
const DAYBREAK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

fn fixture_info() -> ModelInfoResponse {
    serde_json::from_value(serde_json::json!({
        "model": "claude-sonnet-5",
        "provider": "anthropic",
        "auto_context_length": 200000,
        "config_context_length": 0,
        "effective_context_length": 200000,
        "capabilities": {"supports_tools": true, "context_window": 200000}
    }))
    .expect("fixture model info")
}

fn fixture_options() -> ModelOptionsResponse {
    serde_json::from_value(serde_json::json!({
        "providers": [
            {
                "slug": "anthropic",
                "name": "Anthropic",
                "is_current": true,
                "models": ["claude-sonnet-5", "claude-opus-5"],
                "capabilities": {
                    "claude-sonnet-5": {
                        "supports_tools": true,
                        "supports_vision": true,
                        "reasoning": true,
                        "can_disable_reasoning": true,
                        "context_window": 200000
                    },
                    "claude-opus-5": {
                        "supports_tools": true,
                        "supports_vision": true,
                        "reasoning": true,
                        "can_disable_reasoning": false,
                        "context_window": 200000,
                        "max_output_tokens": 128000,
                        "daybreak": true
                    }
                }
            },
            {
                "slug": "openai",
                "name": "OpenAI",
                "models": ["gpt-5"],
                "capabilities": {
                    "gpt-5": {"supports_tools": true, "supports_vision": false, "context_window": 400000}
                }
            }
        ]
    }))
    .expect("fixture model options")
}

fn fixture_aux() -> AuxiliaryModelsResponse {
    serde_json::from_value(serde_json::json!({
        "tasks": [{"task": "vision", "provider": "openai", "model": "gpt-5"}],
        "main": {"provider": "anthropic", "model": "claude-sonnet-5"}
    }))
    .expect("fixture aux")
}

fn fixture_moa() -> MoaConfigResponse {
    let mut presets = BTreeMap::new();
    presets.insert(
        "default".to_owned(),
        MoaConfigPreset {
            reference_temperature: Some(0.6),
            ..kotlin_preset(
                kotlin_slot("openai", "gpt-5"),
                vec![kotlin_slot("anthropic", "claude-sonnet-5")],
            )
        },
    );
    kotlin_moa_config("default", presets)
}

fn fixture_profiles() -> ProfilesResponse {
    serde_json::from_value(serde_json::json!({
        "profiles": [{"name": "default", "model": "claude-sonnet-5", "provider": "anthropic"}]
    }))
    .expect("fixture profiles")
}

fn fixture_active_profile() -> ActiveProfileResponse {
    serde_json::from_value(serde_json::json!({"active": "default"}))
        .expect("fixture active profile")
}

/// Canned write results: the expensive `claude-opus-5` main assignment asks
/// for confirmation until the confirm flag rides; everything else succeeds.
fn fixture_assignment(req: &ModelAssignmentRequest) -> ModelAssignmentResponse {
    if req.scope == "main"
        && req.model == "claude-opus-5"
        && req.confirm_expensive_model != Some(true)
    {
        return ModelAssignmentResponse {
            confirm_required: Some(true),
            confirm_message: Some("claude-opus-5 is expensive per call. Continue?".to_owned()),
            ..ModelAssignmentResponse::default()
        };
    }
    ModelAssignmentResponse {
        ok: true,
        ..ModelAssignmentResponse::default()
    }
}

/// `--settingssmoke` pure leg (card step 4): asserts the exact REST method,
/// path and JSON body of every write the section can issue, plus the
/// Kotlin-default omission rules on the MoA PUT body. No socket, no store.
pub fn smoke_check() -> Result<(), String> {
    let expect = |call: WriteCall, method: &str, path: &str, body: Value| -> Result<(), String> {
        let (got_method, got_path) = call.method_path();
        if got_method != method || got_path != path {
            return Err(format!("{got_method} {got_path} != {method} {path}"));
        }
        let got = call.body();
        if got != body {
            return Err(format!("{method} {path} body {got} != {body}"));
        }
        Ok(())
    };

    expect(
        WriteCall::Assignment(main_request("anthropic", "claude-sonnet-5", false)),
        "POST",
        "api/model/set",
        serde_json::json!({"scope": "main", "provider": "anthropic", "model": "claude-sonnet-5"}),
    )?;
    expect(
        WriteCall::Assignment(main_request("anthropic", "claude-opus-5", true)),
        "POST",
        "api/model/set",
        serde_json::json!({
            "confirm_expensive_model": true,
            "scope": "main",
            "provider": "anthropic",
            "model": "claude-opus-5"
        }),
    )?;
    expect(
        WriteCall::Assignment(aux_request("vision", "openai", "gpt-5")),
        "POST",
        "api/model/set",
        serde_json::json!({"scope": "auxiliary", "task": "vision", "provider": "openai", "model": "gpt-5"}),
    )?;
    expect(
        WriteCall::Assignment(aux_reset_request()),
        "POST",
        "api/model/set",
        serde_json::json!({"scope": "auxiliary", "task": "__reset__", "provider": "", "model": ""}),
    )?;
    expect(
        WriteCall::ProfileModel {
            profile: "default".to_owned(),
            body: UpdateProfileModelRequest {
                provider: "openai".to_owned(),
                model: "gpt-5".to_owned(),
            },
        },
        "PUT",
        "api/profiles/default/model",
        serde_json::json!({"provider": "openai", "model": "gpt-5"}),
    )?;
    // MoA: Kotlin defaults (loud, 4096, enabled) ride NO body; the set
    // temperature and the disabled flag do.
    let mut preset = kotlin_preset(
        kotlin_slot("openai", "gpt-5"),
        vec![kotlin_slot("anthropic", "claude-sonnet-5")],
    );
    preset.reference_temperature = Some(0.6);
    let mut disabled = preset.clone();
    disabled.enabled = false;
    let mut presets = BTreeMap::new();
    presets.insert("default".to_owned(), preset);
    presets.insert("cheap".to_owned(), disabled);
    expect(
        WriteCall::SaveMoa(kotlin_moa_config("default", presets)),
        "PUT",
        "api/model/moa",
        serde_json::json!({
            "default_preset": "default",
            "presets": {
                "cheap": {
                    "reference_models": [{"provider": "anthropic", "model": "claude-sonnet-5"}],
                    "aggregator": {"provider": "openai", "model": "gpt-5"},
                    "reference_temperature": 0.6,
                    "enabled": false
                },
                "default": {
                    "reference_models": [{"provider": "anthropic", "model": "claude-sonnet-5"}],
                    "aggregator": {"provider": "openai", "model": "gpt-5"},
                    "reference_temperature": 0.6
                }
            }
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn caps(json: Value) -> ModelCapabilities {
        serde_json::from_value(json).expect("caps")
    }

    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<ModelSnapshot>>>,
        pred: impl Fn(&ModelSnapshot) -> bool,
    ) -> Option<ModelSnapshot> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut last = None;
        while std::time::Instant::now() < deadline {
            let guard = rx.lock().expect("receiver");
            while let Ok(snap) = guard.try_recv() {
                last = Some(snap);
            }
            drop(guard);
            if last.as_ref().is_some_and(&pred) {
                return last;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        last
    }

    #[test]
    fn reasoning_cue_follows_the_supports_reasoning_alias() {
        // The newer `supports_reasoning` spelling wins over the legacy flag.
        let c = caps(serde_json::json!({"supports_reasoning": false, "reasoning": true}));
        assert_eq!(c.reasoning_support(), Some(false));
        assert_eq!(capability_cues(Some(&c)), "no reasoning");
        // The legacy flag is the fallback when the newer one is absent.
        let legacy = caps(serde_json::json!({"reasoning": true, "can_disable_reasoning": false}));
        assert_eq!(
            capability_cues(Some(&legacy)),
            "Reasoning · reasoning always on"
        );
    }

    #[test]
    fn capability_cues_render_context_output_and_family() {
        let c = caps(serde_json::json!({
            "supports_tools": false,
            "supports_vision": true,
            "context_window": 200000,
            "max_output_tokens": 128000,
            "model_family": "claude"
        }));
        assert_eq!(
            capability_cues(Some(&c)),
            "No tools · Vision · 200K ctx · 128K output · claude"
        );
        assert_eq!(capability_cues(None), "");
    }

    #[test]
    fn catalog_filter_by_provider_and_query() {
        let options = fixture_options();
        assert_eq!(catalog_rows(&options.providers, "", "").len(), 3);
        // Provider-scoped.
        let only_openai = catalog_rows(&options.providers, "openai", "");
        assert_eq!(only_openai.len(), 1);
        assert_eq!(only_openai[0].model, "gpt-5");
        // A provider-name match keeps all its models; a model match narrows.
        assert_eq!(catalog_rows(&options.providers, "", "anthropic").len(), 2);
        let opus = catalog_rows(&options.providers, "", "OPUS");
        assert_eq!(opus.len(), 1);
        assert_eq!(opus[0].model, "claude-opus-5");
        assert!(opus[0].cues.contains("200K ctx"));
    }

    #[test]
    fn aux_rules_match_mobile_auto_and_override_counts() {
        let tasks: Vec<AuxiliaryTaskAssignment> = serde_json::from_value(serde_json::json!([
            {"task": "vision", "provider": "openai", "model": "gpt-5"},
            {"task": "summarizer", "provider": "auto", "model": ""},
            {"task": "web_search", "provider": "anthropic", "model": ""}
        ]))
        .expect("aux rows");
        assert!(!aux_is_auto(Some(&tasks[0])));
        assert!(
            aux_is_auto(Some(&tasks[1])),
            "the literal auto provider is auto"
        );
        assert!(aux_is_auto(None));
        assert_eq!(aux_value_label(Some(&tasks[0])), "openai · gpt-5");
        assert_eq!(
            aux_value_label(Some(&tasks[2])),
            "anthropic · (provider default)"
        );
        assert_eq!(aux_summary(&tasks), "2 override · 4 auto");
        assert_eq!(aux_summary(&[]), "6 tasks · all auto");
    }

    #[test]
    fn picker_target_keys_round_trip_and_reject_unknowns() {
        for raw in ["main", "profile", "moa-agg", "aux:vision", "moa-ref:2"] {
            let target = PickerTarget::parse(raw).expect(raw);
            assert_eq!(target.key(), raw);
        }
        assert_eq!(PickerTarget::parse("aux:not-a-task"), None);
        assert_eq!(PickerTarget::parse("moa-ref:x"), None);
        assert_eq!(PickerTarget::parse("chat"), None);
        assert_eq!(
            PickerTarget::Auxiliary("vision".into()).label(),
            "Auxiliary: Vision"
        );
        assert_eq!(PickerTarget::MoaReference(0).label(), "MoA reference #1");
    }

    #[test]
    fn assignment_request_building_omits_unset_optionals() {
        let plain = serde_json::to_value(main_request("a", "b", false)).expect("json");
        assert!(plain.get("confirm_expensive_model").is_none());
        let confirmed = serde_json::to_value(main_request("a", "b", true)).expect("json");
        assert_eq!(confirmed["confirm_expensive_model"], Value::Bool(true));
        let aux = serde_json::to_value(aux_request("vision", "a", "b")).expect("json");
        assert_eq!(aux["task"], "vision");
        assert!(aux.get("base_url").is_none());
    }

    #[test]
    fn moa_defaults_come_from_the_kotlin_decode_rules() {
        // Only the required aggregator present: the Kotlin defaults fill in.
        let preset: MoaConfigPreset = serde_json::from_value(
            serde_json::json!({"aggregator": {"provider": "a", "model": "b"}}),
        )
        .expect("preset");
        assert_eq!(preset.degraded_reference_policy, "loud");
        assert_eq!(preset.max_tokens, 4096);
        assert!(preset.enabled);
        let slot = kotlin_slot("a", "b");
        assert!(
            slot.enabled,
            "a picker-built slot is enabled (Kotlin default)"
        );
    }

    #[test]
    fn moa_preset_and_slot_edits_follow_mobile_rules() {
        let mut presets = BTreeMap::new();
        presets.insert(
            "default".to_owned(),
            kotlin_preset(kotlin_slot("o", "g"), vec![kotlin_slot("a", "m")]),
        );
        let mut cfg = kotlin_moa_config("default", presets);

        // Duplicate and blank names are refused.
        let seed = seed_for_new_preset(&cfg, cfg.presets.get("default"));
        assert!(moa_add_preset(&mut cfg, "default", seed.clone()).is_err());
        assert!(moa_add_preset(&mut cfg, "  ", seed.clone()).is_err());
        assert_eq!(
            moa_add_preset(&mut cfg, "fast", seed).as_deref(),
            Ok("fast")
        );

        // Deleting the default moves the default to the first remaining preset.
        assert_eq!(
            moa_delete_preset(&mut cfg, "default").as_deref(),
            Ok("fast")
        );
        assert_eq!(cfg.default_preset, "fast");
        assert!(
            moa_delete_preset(&mut cfg, "fast").is_err(),
            "the last preset stays"
        );

        // Reference slots: the last one is kept, the aggregator copies in.
        let preset = cfg.presets.get_mut("fast").expect("fast");
        assert!(moa_remove_reference(preset, 0).is_err());
        moa_add_reference(preset);
        assert_eq!(preset.reference_models.len(), 2);
        assert_eq!(preset.reference_models[1], preset.aggregator);
        assert!(moa_remove_reference(preset, 1).is_ok());
        moa_set_slot(preset, MoaSlot::Reference(0), "x", "y").expect("slot");
        assert_eq!(preset.reference_models[0].provider, "x");
        assert!(moa_set_slot(preset, MoaSlot::Reference(9), "x", "y").is_err());
    }

    #[test]
    fn moa_numeric_inputs_refuse_garbage_and_keep_the_preset() {
        let mut preset = kotlin_preset(kotlin_slot("o", "g"), vec![kotlin_slot("a", "m")]);
        assert!(moa_set_field(&mut preset, "reference_temperature", "hot").is_err());
        assert_eq!(
            preset.reference_temperature, None,
            "a refused edit changes nothing"
        );
        moa_set_field(&mut preset, "reference_temperature", " 0.4 ").expect("temp");
        assert_eq!(preset.reference_temperature, Some(0.4));
        moa_set_field(&mut preset, "reference_temperature", "").expect("blank unsets");
        assert_eq!(preset.reference_temperature, None);
        assert!(moa_set_field(&mut preset, "max_tokens", "0").is_err());
        assert!(moa_set_field(&mut preset, "max_tokens", "").is_err());
        moa_set_field(&mut preset, "max_tokens", "2048").expect("tokens");
        assert_eq!(preset.max_tokens, 2048);
        moa_set_field(&mut preset, "degraded_reference_policy", "  ").expect("policy");
        assert_eq!(preset.degraded_reference_policy, "loud");
        moa_set_field(&mut preset, "fanout", "").expect("fanout");
        assert_eq!(preset.fanout, None);
        assert!(moa_set_field(&mut preset, "nope", "1").is_err());
    }

    #[test]
    fn short_model_name_takes_the_last_path_segment() {
        assert_eq!(short_model_name("openrouter/anthropic/claude"), "claude");
        assert_eq!(short_model_name("gpt-5"), "gpt-5");
    }

    #[test]
    fn fixture_load_is_reads_only_then_pick_writes_exactly_once() {
        let engine = ModelEngine::with_config(ModelEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.load(false);
        let loaded = wait_snapshot(&rx, |s| s.refresh_seq >= 1).expect("loaded snapshot");
        assert_eq!(loaded.main_line, "anthropic · claude-sonnet-5");
        assert_eq!(loaded.aux_summary, "1 override · 5 auto");
        assert_eq!(loaded.provider_slugs, vec!["anthropic", "openai"]);
        assert_eq!(loaded.profile_name, "default");
        assert_eq!(loaded.profile_model, "anthropic · claude-sonnet-5");
        assert!(loaded.moa_present);
        assert_eq!(loaded.last_write_call, "", "load issues no write");

        engine.open_picker("main");
        engine.pick("anthropic", "claude-opus-5");
        let asked = wait_snapshot(&rx, |s| s.confirm_required).expect("confirm");
        assert_eq!(asked.picker_target_key, "main");
        assert_eq!(asked.last_write_call, "POST api/model/set");
        engine.confirm_expensive();
        let done = wait_snapshot(&rx, |s| s.toast.starts_with("Main model set")).expect("done");
        assert_eq!(done.toast, "Main model set to anthropic / claude-opus-5");
        assert!(!done.confirm_required);
        assert_eq!(
            done.picker_target_key, "profile",
            "the picker returns to profile"
        );
    }

    #[test]
    fn fixture_moa_draft_edits_stay_local_until_save() {
        let engine = ModelEngine::with_config(ModelEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.load(false);
        wait_snapshot(&rx, |s| s.refresh_seq >= 1).expect("loaded");

        engine.moa_add_reference();
        engine.moa_set_field("reference_timeout", "soon");
        let refused = wait_snapshot(&rx, |s| !s.error.is_empty()).expect("refused");
        assert!(refused.error.contains("not a number"), "{}", refused.error);
        assert_eq!(
            refused.last_write_call, "",
            "draft edits never touch the wire"
        );
        assert!(refused.moa_dirty);
        assert_eq!(refused.moa_ref_rows.len(), 2);

        engine.moa_save();
        let saved = wait_snapshot(&rx, |s| s.toast == "MOA config saved").expect("saved");
        assert_eq!(saved.last_write_call, "PUT api/model/moa");
        assert!(!saved.moa_dirty);
    }

    // ── provider usage + Daybreak (mobile #1576, #1773) ──────────────────

    use hermes_proto::rest::ProviderUsage;

    const NOON_2026_11_07: i64 = 1_794_045_600 + 2 * 3600; // 12:00Z

    fn provider_with(usage: Option<ProviderUsage>, limit: Option<ProviderLimit>) -> ModelProvider {
        ModelProvider {
            slug: "p".into(),
            name: "Provider".into(),
            usage,
            limit,
            ..ModelProvider::default()
        }
    }

    fn window(used: f64, resets: Option<&str>, scope: Option<&str>) -> UsageWindow {
        UsageWindow {
            label: None,
            used_percent: Some(used),
            resets_at: resets.map(str::to_owned),
            scope: scope.map(str::to_owned),
        }
    }

    #[test]
    fn rfc3339_parses_offsets_fractions_and_rejects_garbage() {
        let utc_10 = 1_794_045_600;
        assert_eq!(parse_rfc3339_epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_epoch("2024-02-29T00:00:00Z"),
            Some(1_709_164_800)
        );
        assert_eq!(parse_rfc3339_epoch("2026-11-07T10:00:00Z"), Some(utc_10));
        assert_eq!(
            parse_rfc3339_epoch("2026-11-07T12:00:00+02:00"),
            Some(utc_10)
        );
        assert_eq!(
            parse_rfc3339_epoch("2026-11-07T10:00:00.250Z"),
            Some(utc_10)
        );
        assert_eq!(
            parse_rfc3339_epoch("2026-11-07T09:30:00-00:30"),
            Some(utc_10)
        );
        assert_eq!(
            parse_rfc3339_epoch("2026-13-07T10:00:00Z"),
            None,
            "month 13"
        );
        assert_eq!(
            parse_rfc3339_epoch("2026-02-29T10:00:00Z"),
            None,
            "no leap day"
        );
        assert_eq!(
            parse_rfc3339_epoch("2026-11-07T10:00:00"),
            None,
            "no offset"
        );
        assert_eq!(
            parse_rfc3339_epoch("2026-11-07T10:00:00.Z"),
            None,
            "empty fraction"
        );
        assert_eq!(parse_rfc3339_epoch("not a time"), None);
        assert_eq!(parse_rfc3339_epoch(""), None);
    }

    #[test]
    fn format_utc_round_trips_the_instant() {
        assert_eq!(format_utc(1_794_045_600), "2026-11-07 10:00 UTC");
        assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc(-1), "1969-12-31 23:59 UTC");
    }

    #[test]
    fn a_provider_wide_cooldown_is_limited_until_it_passes() {
        let future = Some(ProviderLimit {
            resets_at: Some("2026-11-07T13:00:00Z".into()),
            ..ProviderLimit::default()
        });
        let p = provider_with(None, future);
        assert_eq!(
            provider_usage_status(&p, NOON_2026_11_07),
            Some(UsageStatus::Limited {
                resets_at: Some(1_794_045_600 + 3 * 3600)
            })
        );
        let chip = usage_chip(&p, NOON_2026_11_07).expect("chip");
        assert_eq!(chip.text, "Rate-limited until 2026-11-07 13:00 UTC");
        assert!(chip.warn);
        // Past the reset time the cooldown is stale.
        assert_eq!(provider_usage_status(&p, 1_794_045_600 + 4 * 3600), None);
    }

    #[test]
    fn a_cooldown_with_an_unreadable_reset_stays_limited() {
        let p = provider_with(
            None,
            Some(ProviderLimit {
                resets_at: Some("soon-ish".into()),
                ..ProviderLimit::default()
            }),
        );
        assert_eq!(
            provider_usage_status(&p, NOON_2026_11_07),
            Some(UsageStatus::Limited { resets_at: None })
        );
        assert_eq!(usage_chip(&p, 0).expect("chip").text, "Rate-limited");
    }

    #[test]
    fn model_scoped_limits_do_not_stop_the_provider() {
        let mut models = BTreeMap::new();
        models.insert("gpt-x".to_owned(), "2026-11-07T13:00:00Z".to_owned());
        let p = provider_with(
            None,
            Some(ProviderLimit {
                resets_at: Some("2026-11-07T13:00:00Z".into()),
                scope: Some("models".into()),
                models: Some(models),
            }),
        );
        assert_eq!(provider_usage_status(&p, NOON_2026_11_07), None);
    }

    #[test]
    fn low_quota_uses_the_tightest_window_and_warns_when_critical() {
        let usage = ProviderUsage {
            windows: Some(vec![
                window(40.0, None, None),
                window(85.0, Some("2026-11-07T15:00:00Z"), None),
                window(95.0, None, Some("model")),
            ]),
        };
        let p = provider_with(Some(usage), None);
        assert_eq!(
            provider_usage_status(&p, NOON_2026_11_07),
            Some(UsageStatus::LowQuota {
                percent_left: 15,
                resets_at: Some(1_794_045_600 + 5 * 3600),
            })
        );
        let chip = usage_chip(&p, NOON_2026_11_07).expect("chip");
        assert_eq!(chip.text, "15% left · resets 2026-11-07 15:00 UTC");
        assert!(!chip.warn, "15% is low but not critical");

        let critical = provider_with(
            Some(ProviderUsage {
                windows: Some(vec![window(93.0, None, None)]),
            }),
            None,
        );
        let chip = usage_chip(&critical, NOON_2026_11_07).expect("chip");
        assert_eq!(chip.text, "7% left");
        assert!(chip.warn);
    }

    #[test]
    fn healthy_or_stale_windows_show_no_chip() {
        let usage = ProviderUsage {
            windows: Some(vec![
                window(50.0, None, None),
                window(99.0, Some("2026-11-07T09:00:00Z"), None),
            ]),
        };
        let p = provider_with(Some(usage), None);
        assert_eq!(provider_usage_status(&p, NOON_2026_11_07), None);
        assert_eq!(usage_chip(&p, NOON_2026_11_07), None);
    }

    #[test]
    fn catalog_rows_carry_the_provider_chip_and_its_level() {
        let mut caps = BTreeMap::new();
        caps.insert("m1".to_owned(), ModelCapabilities::default());
        let p = ModelProvider {
            slug: "p".into(),
            name: "Provider".into(),
            models: Some(vec!["m1".into()]),
            capabilities: Some(caps),
            usage: Some(ProviderUsage {
                windows: Some(vec![window(95.0, None, None)]),
            }),
            ..ModelProvider::default()
        };
        let rows = catalog_rows_at(&[p], "", "", NOON_2026_11_07);
        assert_eq!(rows[0].usage_text, "5% left");
        assert_eq!(rows[0].usage_level, "warn");
        let healthy = catalog_rows_at(
            &[ModelProvider {
                slug: "q".into(),
                name: "Q".into(),
                models: Some(vec!["m".into()]),
                ..ModelProvider::default()
            }],
            "",
            "",
            NOON_2026_11_07,
        );
        assert_eq!(healthy[0].usage_text, "");
        assert_eq!(healthy[0].usage_level, "");
    }

    #[test]
    fn daybreak_is_offered_only_when_a_listed_model_advertises_it() {
        let mut caps = BTreeMap::new();
        caps.insert(
            "codex".to_owned(),
            ModelCapabilities {
                daybreak: Some(true),
                ..ModelCapabilities::default()
            },
        );
        let listed = ModelProvider {
            slug: "openai-codex".into(),
            name: "Codex".into(),
            capabilities: Some(caps),
            ..ModelProvider::default()
        };
        assert!(daybreak_listed(std::slice::from_ref(&listed)));
        let mut off = listed.clone();
        off.capabilities.as_mut().expect("caps").insert(
            "codex".into(),
            ModelCapabilities {
                daybreak: Some(false),
                ..ModelCapabilities::default()
            },
        );
        assert!(!daybreak_listed(&[off]), "daybreak=false is not offered");
        assert!(!daybreak_listed(&[ModelProvider::default()]));
        assert!(!daybreak_listed(&[]));
    }

    #[test]
    fn daybreak_answers_parse_booleans_and_words_and_reject_the_rest() {
        assert_eq!(
            parse_daybreak_answer(&serde_json::json!({"value": true})),
            Some(true)
        );
        assert_eq!(
            parse_daybreak_answer(&serde_json::json!({"value": "off"})),
            Some(false)
        );
        assert_eq!(
            parse_daybreak_answer(&serde_json::json!({"value": " YES "})),
            Some(true)
        );
        assert_eq!(
            parse_daybreak_answer(&serde_json::json!({"value": 3})),
            None
        );
        assert_eq!(
            parse_daybreak_answer(&serde_json::json!({"value": "maybe"})),
            None
        );
        assert_eq!(parse_daybreak_answer(&serde_json::json!({})), None);
    }
}
